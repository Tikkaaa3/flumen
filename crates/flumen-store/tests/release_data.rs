//! A data folder with one of everything, and a backup of it, both made by a
//! public release's own code (scripts/release-data), open here with every
//! row, picture and PDF as that release left them.
//!
//! Each `flumen-<release>` folder in `tests/data`, with its
//! `flumen-<release>-backup.zip`, is one release.

#![allow(clippy::unwrap_used)]

#[path = "support/block_on.rs"]
mod block_on;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flumen_model::{Library, Timestamp};
use flumen_store::{finish_pending_restore, prepare_restore, read_backup_info, start};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};

use block_on::block_on;

/// A little after the maker's last write, so nothing in the Trash is old
/// enough to go.
const OPENED: i64 = 1_790_000_200_000;

/// How far to move the kept note versions so that the newest was made now.
/// Flumen thins the versions older than a day by the PC's own clock, so with
/// their real times the oldest would go, as they should.
fn versions_behind(db: &Path) -> i64 {
    let conn = Connection::open(db).unwrap();
    let newest: i64 = conn
        .query_row("SELECT max(at) FROM note_version", [], |row| row.get(0))
        .unwrap();
    Timestamp::now().as_millis() - newest
}

fn move_versions(db: &Path, by: i64) {
    let conn = Connection::open(db).unwrap();
    let moved = conn
        .execute("UPDATE note_version SET at = at + ?1", [by])
        .unwrap();
    assert!(moved > 0, "the release kept versions");
}

/// Every table's rows, written out and in order.
type Rows = BTreeMap<String, Vec<String>>;

fn releases() -> Vec<(String, PathBuf, PathBuf)> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut found: Vec<(String, PathBuf, PathBuf)> = std::fs::read_dir(&data)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            let zip = data.join(format!("{name}-backup.zip"));
            name.starts_with("flumen-")
                .then(|| (name, entry.path(), zip))
        })
        .collect();
    found.sort();
    assert!(
        found.iter().any(|(name, ..)| name == "flumen-1.0.0"),
        "the first release's data is here"
    );
    found
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn rows(db: &Path) -> Rows {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    // The search index is a virtual table over its own storage tables, which
    // SQLite may arrange as it likes. A search below reads it.
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM pragma_table_list
             WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    tables
        .into_iter()
        .map(|table| {
            let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let names: Vec<String> = stmt.column_names().iter().map(|n| n.to_string()).collect();
            let mut found = vec![];
            let mut cursor = stmt.query([]).unwrap();
            while let Some(row) = cursor.next().unwrap() {
                let cells: Vec<String> = names
                    .iter()
                    .enumerate()
                    .map(|(n, name)| match row.get_ref(n).unwrap() {
                        ValueRef::Null => format!("{name}=null"),
                        ValueRef::Integer(v) => format!("{name}={v}"),
                        ValueRef::Real(v) => format!("{name}={v:?}"),
                        ValueRef::Text(v) => format!("{name}={:?}", String::from_utf8_lossy(v)),
                        ValueRef::Blob(v) => {
                            let hex: String = v.iter().map(|b| format!("{b:02x}")).collect();
                            format!("{name}=x{hex}")
                        }
                    })
                    .collect();
                found.push(cells.join(" "));
            }
            found.sort();
            (table, found)
        })
        .collect()
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    ["images", "pdfs"]
        .into_iter()
        .flat_map(|kind| {
            std::fs::read_dir(dir.join(kind))
                .unwrap()
                .map(move |entry| {
                    let entry = entry.unwrap();
                    let name = entry.file_name().into_string().unwrap();
                    (
                        format!("{kind}/{name}"),
                        std::fs::read(entry.path()).unwrap(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Opens `dir` twice as a launch does, reads every note, and holds each
/// table and file against what the release left.
fn opens_unchanged(dir: &Path, kept: &Rows, kept_files: &BTreeMap<String, Vec<u8>>, when: &str) {
    for launch in 1..=2 {
        let when = format!("{when}, launch {launch}");
        let (writer, snapshot) = start(dir.join("flumen.db"))
            .wait()
            .unwrap_or_else(|error| panic!("{when}: {error:?}"));
        let notes: Vec<_> = snapshot
            .spaces
            .iter()
            .map(|space| (space.id(), space.layout()))
            .collect();
        let mut library = Library::open(
            snapshot,
            writer.clone(),
            Timestamp::from_millis(OPENED + launch * 1000),
        );
        for (id, layout) in notes {
            let document = block_on(writer.load_document(id, layout))
                .unwrap_or_else(|error| panic!("{when}: a note doesn't load: {error:?}"));
            if library.needs_document(id) {
                library.attach_document(document, Timestamp::from_millis(OPENED));
            }
        }
        writer.flush(Duration::from_secs(30)).unwrap();
        drop(library);
        drop(writer);
        let now = rows(&dir.join("flumen.db"));
        assert_eq!(
            now.keys().collect::<Vec<_>>(),
            kept.keys().collect::<Vec<_>>(),
            "{when}: the same tables"
        );
        for (table, before) in kept {
            let now = without_added(table, &now[table]);
            assert_eq!(&now, before, "{when}: the table {table}");
        }
        assert_eq!(&files(dir), kept_files, "{when}: the pictures and PDFs");
    }
}

#[test]
fn a_release_s_data_folder_and_backup_open_with_nothing_changed() {
    for (name, folder, zip) in releases() {
        // Even a read leaves SQLite's -wal and -shm beside a file, so the
        // release's own folder is only copied from.
        let temp = tempfile::tempdir().unwrap();
        let release = temp.path().join("release");
        copy_dir(&folder, &release);
        let behind = versions_behind(&release.join("flumen.db"));
        move_versions(&release.join("flumen.db"), behind);
        let kept = rows(&release.join("flumen.db"));
        let kept_files = files(&release);
        // A table that came out empty would compare as well as a full one.
        let empty: Vec<&str> = kept
            .iter()
            .filter(|(_, rows)| rows.is_empty())
            .map(|(table, _)| table.as_str())
            .collect();
        assert_eq!(empty, NOT_MADE, "{name}: the tables the maker leaves empty");

        let opened = temp.path().join("opened");
        copy_dir(&folder, &opened);
        move_versions(&opened.join("flumen.db"), behind);
        opens_unchanged(&opened, &kept, &kept_files, &format!("{name}'s folder"));

        read_backup_info(&zip).unwrap();
        let restored = temp.path().join("restored");
        prepare_restore(&zip, &restored).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        assert!(finish_pending_restore(&restored).unwrap().is_some());
        move_versions(&restored.join("flumen.db"), behind);
        opens_unchanged(&restored, &kept, &kept_files, &format!("{name}'s backup"));

        let mut left: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["flumen.db", "images", "pdfs"],
            "{name}: no file left"
        );
    }
}

/// The columns added since the first release, at the end of their tables,
/// which hold nothing in a row that release wrote.
const ADDED: &[(&str, &str)] = &[
    ("card_cloze_schedule", " last_grade=null"),
    ("prefs", " playlist=null playlist_with_sessions=0"),
];

/// `rows` of `table` less its added columns. One that isn't empty stays, so
/// the row won't match the release's.
fn without_added(table: &str, rows: &[String]) -> Vec<String> {
    let added = ADDED.iter().filter(|(of, _)| *of == table);
    let mut rows = rows.to_vec();
    for (_, column) in added {
        for row in &mut rows {
            if let Some(kept) = row.strip_suffix(column) {
                *row = kept.to_owned();
            }
        }
    }
    rows
}

/// Only a Google sign-in fills these, which a made-up library has none of.
const NOT_MADE: &[&str] = &["google_account", "task_event"];
