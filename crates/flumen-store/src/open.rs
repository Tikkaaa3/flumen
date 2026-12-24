use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;
use std::time::Duration;

use flumen_model::{Layout, Snapshot, SpaceId, TagId, TagKey, TagName};
use rusqlite::{Connection, ErrorCode, params};

use crate::OpenError;
use crate::migrate::{MIGRATIONS, migrate};
use crate::rows::{load, load_document, warm};

pub(crate) fn open_and_load(path: &Path) -> Result<(Connection, Snapshot), OpenError> {
    let mut conn = open(path)?;
    // A native update may need to be rolled back. Include committed WAL
    // pages in a separate SQLite snapshot before changing the schema.
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql_error)?;
    if version > 0 && (version as usize) < MIGRATIONS.len() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let backup = path.with_file_name(format!("before-update-v{version}-{stamp}.sqlite3"));
        let target = backup.to_str().ok_or_else(|| OpenError::Io {
            reason: "The backup path is not valid Unicode".into(),
        })?;
        conn.execute("VACUUM INTO ?1", [target])
            .map_err(sql_error)?;
    }
    migrate(&mut conn, MIGRATIONS)?;
    let tabs = path.with_file_name(TABS_FILE);
    merge_folded_tags(&mut conn, &tabs).map_err(sql_error)?;
    let mut snapshot = load(&conn)?;
    // GPUI spends about 105 ms on setup meanwhile, so the first frame can
    // show the open document's text.
    let open = snapshot.ui.open_space().and_then(|id| {
        snapshot
            .spaces
            .iter()
            .find(|s| s.id() == id && s.is_active() && s.layout() != Layout::Pdf)
            .map(|s| (id, s.layout()))
    });
    // A capture never waits for a load, so the Inbox's document is read on
    // every launch. Rows of it that don't parse must not stop the launch:
    // any other Space with a bad document fails only when it is opened.
    let inbox = load_document(&conn, SpaceId::INBOX, Layout::Pages).ok();
    match open {
        Some((space, _)) if space == SpaceId::INBOX => snapshot.open_document = inbox,
        Some((space, layout)) => {
            // A bad row in the note left open doesn't stop the launch
            // either: the note isn't loaded here, so it loads as it shows
            // and its page says why it can't.
            snapshot.open_document = match load_document(&conn, space, layout) {
                Ok(document) => Some(document),
                Err(reason) => {
                    eprintln!("flumen: the note left open didn't load: {reason}");
                    None
                }
            };
            snapshot.inbox_document = inbox;
        }
        None => snapshot.inbox_document = inbox,
    }
    // A run that was killed left its WAL behind, and one that is killed
    // before its first idle second never copies it in. Without this, runs
    // that are each killed early would only add to it. Here, before the
    // first change can arrive, no save waits behind it.
    checkpoint(&conn).map_err(sql_error)?;
    warm(&conn).map_err(sql_error)?;
    Ok((conn, snapshot))
}

/// Makes tags whose names now share a key one tag. Keys were once only lower
/// case, so `Straße` and `STRASSE` could be two tags; case folding gives them
/// one key, and load refuses two tags with one key. The oldest keeps its
/// name, and its colour or else theirs, and every Space that carried any of
/// them carries it. SQLite's `lower` folds ASCII only, so this runs here
/// rather than as a migration. A file with no such names is only read.
///
/// Saved filters in `tabs` name tags by id, and would drop a merged one, so
/// they're pointed at the tag that stays first. That file is rewritten
/// before the merge commits: a kill between the two leaves filters naming a
/// tag that still exists.
pub(crate) fn merge_folded_tags(conn: &mut Connection, tabs: &Path) -> rusqlite::Result<()> {
    let mut merges: Vec<(Vec<u8>, Vec<u8>)> = vec![];
    {
        let mut stmt = conn.prepare("SELECT id, name FROM tag ORDER BY created_at, id")?;
        let mut rows = stmt.query([])?;
        let mut kept: HashMap<TagKey, Vec<u8>> = HashMap::new();
        while let Some(row) = rows.next()? {
            let id: Vec<u8> = row.get(0)?;
            // A name that isn't one is load's to report.
            let Ok(name) = TagName::from_stored(row.get_ref(1)?.as_str()?) else {
                continue;
            };
            match kept.entry(name.key()) {
                Entry::Occupied(keep) => merges.push((keep.get().clone(), id)),
                Entry::Vacant(slot) => {
                    slot.insert(id);
                }
            }
        }
    }
    if merges.is_empty() {
        return Ok(());
    }
    point_saved_filters(tabs, &merges);
    let tx = conn.transaction()?;
    for (keep, merged) in &merges {
        tx.execute(
            "INSERT OR IGNORE INTO space_tag (space, tag)
             SELECT space, ?1 FROM space_tag WHERE tag = ?2",
            params![keep, merged],
        )?;
        tx.execute(
            "UPDATE tag SET color = coalesce(color, (SELECT color FROM tag WHERE id = ?2))
             WHERE id = ?1",
            params![keep, merged],
        )?;
        tx.execute("DELETE FROM tag WHERE id = ?1", [merged])?;
    }
    tx.commit()
}

/// The app's tabs file, beside the database, which holds saved filters.
const TABS_FILE: &str = "tabs.json";

/// Points the saved filters in `tabs` at each merged tag's kept tag. A tag
/// id is a UUID, so its text names that tag and nothing else. A file that
/// can't be read or written keeps its filters as they were: the app then
/// drops the merged tag from them, as it would without this.
fn point_saved_filters(tabs: &Path, merges: &[(Vec<u8>, Vec<u8>)]) {
    let Ok(text) = std::fs::read_to_string(tabs) else {
        return;
    };
    let mut out = text.clone();
    for (keep, merged) in merges {
        let (Some(keep), Some(merged)) = (TagId::from_bytes(keep), TagId::from_bytes(merged))
        else {
            continue;
        };
        out = out.replace(&merged.to_string(), &keep.to_string());
    }
    if out != text
        && let Err(e) = crate::export::write_atomic(tabs, out.as_bytes())
    {
        eprintln!("flumen: couldn't point saved filters at merged tags: {e}");
    }
}

/// Copies the WAL into the database file, so the WAL starts over and stays
/// short, and then writes once. The first write of a session, and the
/// first after a checkpoint that emptied the WAL, starts the WAL file and
/// syncs its header. In the crash test that took 2 to 100 ms against under
/// 1 ms for later commits, which pushed the first autosave past its
/// window. Writing here, while GPUI starts up or the writer is idle, keeps
/// that cost out of the next save.
pub(crate) fn checkpoint(conn: &Connection) -> rusqlite::Result<()> {
    conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
    conn.pragma_update(None, "user_version", MIGRATIONS.len() as u32)
}

/// The WAL size, in pages, past which a commit checkpoints it. The search
/// index writes about 7 pages on each keystroke commit, where the rows alone
/// wrote about 1, so SQLite's default of 1,000 pages put a checkpoint of a
/// few milliseconds in about 2% of keystroke commits and past the 1 ms p99
/// budget. At 4,000 pages a checkpoint lands about as often as it did before
/// the index, and the WAL stays under 16 MB.
pub(crate) const WAL_AUTOCHECKPOINT_PAGES: u32 = 4_000;

/// Room for every statement the writer runs: the commit's, the document
/// load's, and the search's, CJK term lookups included.
const STATEMENT_CACHE: usize = 80;

/// Opens the file with the production pragmas. With exclusive locking, a
/// second Flumen process fails its first read with `SQLITE_BUSY`, so two
/// processes can't overwrite each other's saves.
pub(crate) fn open(path: &Path) -> Result<Connection, OpenError> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| OpenError::Io {
            reason: format!("{}: {e}", folder.display()),
        })?;
    }
    let conn = Connection::open(path).map_err(sql_error)?;
    // rusqlite starts every connection with a 5 s busy timeout. Clear it
    // first so a second instance fails at once instead of waiting.
    conn.busy_timeout(Duration::ZERO).map_err(sql_error)?;
    conn.pragma_update(None, "locking_mode", "EXCLUSIVE")
        .map_err(sql_error)?;
    let journal: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
        .map_err(sql_error)?;
    if !journal.eq_ignore_ascii_case("wal") {
        return Err(OpenError::Io {
            reason: format!("journal_mode is {journal}, not wal"),
        });
    }
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(sql_error)?;
    // On a Mac a plain sync can leave the bytes in the drive's own cache,
    // where a power cut loses them out of order and can damage the file.
    // These have every sync empty that cache, as each does on Windows.
    #[cfg(target_os = "macos")]
    for pragma in ["fullfsync", "checkpoint_fullfsync"] {
        conn.pragma_update(None, pragma, "ON").map_err(sql_error)?;
    }
    conn.pragma_update(None, "wal_autocheckpoint", WAL_AUTOCHECKPOINT_PAGES)
        .map_err(sql_error)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(sql_error)?;
    // A REPLACE that deletes a row fires its delete triggers only with this
    // on, and the search triggers need that to drop the old row's words.
    conn.pragma_update(None, "recursive_triggers", "ON")
        .map_err(sql_error)?;
    // rusqlite's default of 16 is fewer than the statements one commit path
    // runs, so it would compile some again on every save.
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
    Ok(conn)
}

/// While opening, a SQL or constraint error means the file's shape or data
/// doesn't match what this version expects.
pub(crate) fn sql_error(error: rusqlite::Error) -> OpenError {
    match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => OpenError::InUse,
        Some(
            ErrorCode::NotADatabase
            | ErrorCode::DatabaseCorrupt
            | ErrorCode::ConstraintViolation
            | ErrorCode::Unknown,
        ) => OpenError::Corrupt {
            reason: error.to_string(),
        },
        _ => OpenError::Io {
            reason: error.to_string(),
        },
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn each_sync_empties_the_drives_cache_on_a_mac() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("flumen.db")).unwrap();
        for pragma in ["fullfsync", "checkpoint_fullfsync"] {
            let on: bool = conn
                .pragma_query_value(None, pragma, |row| row.get(0))
                .unwrap();
            assert!(on, "{pragma}");
        }
    }
}
