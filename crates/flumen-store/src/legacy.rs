//! The database file's name from before the app was renamed from Focus:
//! `focus.db`, with its `-wal` and `-shm` beside it. The app renames them to
//! `flumen.db` once, before the store opens.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The database in a data folder.
pub const DB_FILE: &str = "flumen.db";
/// The database's name before the rename.
pub const LEGACY_DB_FILE: &str = "focus.db";
/// The files SQLite keeps beside a database.
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// What [`database_path`] did with an old `focus.db`.
#[derive(Debug, PartialEq, Eq)]
pub enum Renamed {
    /// No old database, or `flumen.db` is already there.
    Nothing,
    /// `focus.db` and its files are `flumen.db` now.
    Renamed,
    /// The old files couldn't be renamed, so this run opens `focus.db` where
    /// it is, and the next start tries again.
    Kept { error: String },
}

/// The database to open in `data_dir`: `flumen.db`, renamed from an old
/// `focus.db` (its `-wal`, `-shm`, and `-journal` first) when only that is
/// there. A rename that fails partway puts back what it moved, so the old
/// files stay together and are opened where they are.
pub fn database_path(data_dir: &Path) -> (PathBuf, Renamed) {
    let db = data_dir.join(DB_FILE);
    let old = data_dir.join(LEGACY_DB_FILE);
    if db.exists() || !old.is_file() {
        return (db, Renamed::Nothing);
    }
    match rename_all(data_dir) {
        Ok(()) => (db, Renamed::Renamed),
        Err(error) => (
            old,
            Renamed::Kept {
                error: error.to_string(),
            },
        ),
    }
}

fn rename_all(data_dir: &Path) -> io::Result<()> {
    let pairs: Vec<(PathBuf, PathBuf)> = SIDECARS
        .iter()
        .map(|suffix| {
            (
                data_dir.join(format!("{LEGACY_DB_FILE}{suffix}")),
                data_dir.join(format!("{DB_FILE}{suffix}")),
            )
        })
        .chain(std::iter::once((
            data_dir.join(LEGACY_DB_FILE),
            data_dir.join(DB_FILE),
        )))
        .collect();
    let mut moved: Vec<&(PathBuf, PathBuf)> = Vec::new();
    for pair in &pairs {
        let (from, to) = pair;
        // A stale sidecar under the new name would be read with the old
        // database; with no `flumen.db` it belongs to nothing.
        if to.exists()
            && let Err(error) = fs::remove_file(to)
        {
            undo(&moved);
            return Err(error);
        }
        if !from.exists() {
            continue;
        }
        if let Err(error) = fs::rename(from, to) {
            undo(&moved);
            return Err(error);
        }
        moved.push(pair);
    }
    Ok(())
}

fn undo(moved: &[&(PathBuf, PathBuf)]) {
    for (from, to) in moved.iter().rev() {
        let _ = fs::rename(to, from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_database_and_its_files_take_the_new_name() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert_eq!(database_path(d), (d.join(DB_FILE), Renamed::Nothing));

        fs::write(d.join("focus.db"), b"db").unwrap();
        fs::write(d.join("focus.db-wal"), b"wal").unwrap();
        fs::write(d.join("focus.db-shm"), b"shm").unwrap();
        assert_eq!(database_path(d), (d.join(DB_FILE), Renamed::Renamed));
        assert_eq!(fs::read(d.join("flumen.db")).unwrap(), b"db");
        assert_eq!(fs::read(d.join("flumen.db-wal")).unwrap(), b"wal");
        assert_eq!(fs::read(d.join("flumen.db-shm")).unwrap(), b"shm");
        for old in ["focus.db", "focus.db-wal", "focus.db-shm"] {
            assert!(!d.join(old).exists(), "{old} is gone");
        }

        // Once flumen.db is there, an old file beside it is left alone.
        fs::write(d.join("focus.db"), b"other").unwrap();
        assert_eq!(database_path(d), (d.join(DB_FILE), Renamed::Nothing));
        assert_eq!(fs::read(d.join("flumen.db")).unwrap(), b"db");
        assert!(d.join("focus.db").exists());
    }

    #[test]
    fn a_rename_that_fails_puts_back_what_it_moved_and_opens_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        fs::write(d.join("focus.db-wal"), b"wal").unwrap();
        // An old Focus holding its database open without delete sharing.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(d.join("focus.db"))
                .unwrap();
            let (path, renamed) = database_path(d);
            assert_eq!(path, d.join("focus.db"));
            assert!(matches!(renamed, Renamed::Kept { .. }), "{renamed:?}");
            assert_eq!(
                fs::read(d.join("focus.db-wal")).unwrap(),
                b"wal",
                "the moved -wal came back to the old name"
            );
            assert!(!d.join("flumen.db-wal").exists());
            drop(held);
            assert_eq!(database_path(d), (d.join(DB_FILE), Renamed::Renamed));
            assert_eq!(fs::read(d.join("flumen.db-wal")).unwrap(), b"wal");
        }
    }
}
