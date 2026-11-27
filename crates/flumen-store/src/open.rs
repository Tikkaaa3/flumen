use std::path::Path;
use std::time::Duration;

use flumen_model::{Layout, Snapshot, SpaceId};
use rusqlite::{Connection, ErrorCode};

use crate::OpenError;
use crate::migrate::{MIGRATIONS, migrate};
use crate::rows::{load, load_document, warm};

pub(crate) fn open_and_load(path: &Path) -> Result<(Connection, Snapshot), OpenError> {
    let mut conn = open(path)?;
    migrate(&mut conn, MIGRATIONS)?;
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
            snapshot.open_document = Some(
                load_document(&conn, space, layout)
                    .map_err(|reason| OpenError::Corrupt { reason })?,
            );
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
/// load's, and the search's.
const STATEMENT_CACHE: usize = 72;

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
