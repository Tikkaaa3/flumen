use std::path::Path;
use std::time::Duration;

use focus_model::Snapshot;
use rusqlite::{Connection, ErrorCode};

use crate::OpenError;
use crate::migrate::{MIGRATIONS, migrate};
use crate::rows::{load, load_document};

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
            .find(|s| s.id() == id && s.is_active())
            .map(|s| (id, s.layout()))
    });
    if let Some((space, layout)) = open {
        snapshot.open_document = Some(
            load_document(&conn, space, layout).map_err(|reason| OpenError::Corrupt { reason })?,
        );
    }
    // The first write of a session creates the WAL file. In the crash test
    // that took 2 to 100 ms against under 1 ms for later commits, which
    // pushed the first autosave past its window. Writing once here, while
    // GPUI starts up, keeps that cost out of the first save.
    conn.pragma_update(None, "user_version", MIGRATIONS.len() as u32)
        .map_err(sql_error)?;
    Ok((conn, snapshot))
}

/// Opens the file with the production pragmas. With exclusive locking, a
/// second Focus process fails its first read with `SQLITE_BUSY`, so two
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
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(sql_error)?;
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
