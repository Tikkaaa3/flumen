//! A Focus 1.0 data folder and a 1.0 backup, both made by 1.0's own store
//! (scripts/v1-data), open in Flumen with every Inbox capture as a scratch
//! note, and a Flumen folder made from them backs up and restores whole.

#![allow(clippy::unwrap_used)]

#[path = "support/block_on.rs"]
mod block_on;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use flumen_model::{BlockKind, Document, InkAnchor, Layout, Snapshot, SpaceId, Timestamp};
use flumen_store::{
    Renamed, Writer, database_path, finish_pending_restore, prepare_restore, read_backup_info,
    start,
};
use rusqlite::{Connection, params};

use block_on::block_on;

/// Backup and restore take one process-wide job slot each.
static JOBS: Mutex<()> = Mutex::new(());

/// The times 1.0's maker wrote, from 1,763,000,000,000 ms on.
const T0: i64 = 1_763_000_000_000;
const IMAGE: &str = "6f105fe652858f75c1ed285effe7114f7894673ffdd7e0a2b6fa2f470e5c876d";

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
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

/// Each Inbox block's text in the 1.0 file, in order.
fn inbox_texts_in_1_0() -> Vec<String> {
    let conn = Connection::open(data().join("focus-1.0").join("focus.db")).unwrap();
    let mut stmt = conn
        .prepare("SELECT text FROM block WHERE space = ?1 AND kind <> 'image' ORDER BY ord, id")
        .unwrap();
    stmt.query_map(params![SpaceId::INBOX.to_bytes()], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn load(writer: &Writer, space: SpaceId) -> Document {
    block_on(writer.load_document(space, Layout::Pages)).unwrap()
}

/// What a Flumen file made from the Focus 1.0 one must hold.
fn check(writer: &Writer, snapshot: &Snapshot, data_dir: &Path, when: &str) {
    let scratch = snapshot
        .tags
        .iter()
        .find(|tag| tag.name().as_str() == "scratch")
        .unwrap_or_else(|| panic!("{when}: the scratch tag exists"))
        .id();
    let mut notes: Vec<(i64, String, SpaceId)> = snapshot
        .spaces
        .iter()
        .filter(|space| space.tags().contains(&scratch))
        .map(|space| {
            assert!(space.auto_title() && space.is_active(), "{when}");
            assert_eq!(space.layout(), Layout::Pages, "{when}");
            let title = space.title().map(|t| t.as_str().to_owned()).unwrap();
            (space.created_at().as_millis() - T0, title, space.id())
        })
        .collect();
    notes.sort();
    let titles: Vec<(i64, &str)> = notes
        .iter()
        .map(|(at, title, _)| (*at, title.as_str()))
        .collect();
    assert_eq!(
        titles,
        vec![
            (100_000, "Buy stamps"),
            (200_000, "Trip plan"),
            (300_000, "Sketch this"),
            (
                400_000,
                "A first line much longer than any note name may be, so the"
            ),
            // The draft takes the Inbox's last change, the last capture.
            (400_000, "half a thought"),
        ],
        "{when}: one note per capture and one for the draft"
    );
    let note = |title: &str| notes.iter().find(|n| n.1 == title).unwrap().2;

    // Every Inbox line of the 1.0 file is in exactly one note.
    let mut found: Vec<String> = vec![];
    for (_, _, space) in &notes {
        found.extend(
            load(writer, *space)
                .iter()
                .map(|(b, _)| b.text().to_owned()),
        );
    }
    for text in inbox_texts_in_1_0().into_iter().filter(|t| !t.is_empty()) {
        assert_eq!(
            found.iter().filter(|got| **got == text).count(),
            1,
            "{when}: the capture {text:?} came out once"
        );
    }

    let sketch = note("Sketch this");
    let document = load(writer, sketch);
    let kinds: Vec<bool> = document.iter().map(|(b, _)| b.kind().is_image()).collect();
    assert_eq!(
        kinds,
        vec![false, true],
        "{when}: the image comes with its capture"
    );
    assert!(
        matches!(
            document.get(1).map(|b| b.kind()),
            Some(BlockKind::Image { image, .. }) if image.hash.to_hex() == IMAGE
        ),
        "{when}"
    );
    assert!(
        data_dir.join("images").join(IMAGE).is_file(),
        "{when}: the image file is there"
    );
    let anchors: Vec<(usize, u32)> = document
        .strokes()
        .map(|s| match s.anchor() {
            InkAnchor::Text { block, at } => (document.index_of(block).unwrap(), at),
            other => panic!("{when}: {other:?}"),
        })
        .collect();
    assert_eq!(anchors.len(), 2, "{when}: both strokes come along");
    assert!(
        anchors.contains(&(0, 3)) && anchors.contains(&(1, 0)),
        "{when}: {anchors:?}"
    );
    let trip = load(writer, note("Trip plan"));
    let times: Vec<Option<i64>> = trip
        .iter()
        .map(|(b, _)| b.created_at().map(Timestamp::as_millis))
        .collect();
    assert_eq!(
        times,
        vec![Some(T0 + 200_000); 2],
        "{when}: the capture keeps its time"
    );

    let filed = snapshot
        .spaces
        .iter()
        .find(|space| space.title().map(|t| t.as_str()) == Some("Filed"))
        .unwrap_or_else(|| panic!("{when}: the note a capture was moved to"));
    assert!(
        filed.tags().is_empty(),
        "{when}: other notes are left alone"
    );
    assert_eq!(
        load(writer, filed.id())
            .iter()
            .map(|(b, _)| b.text().to_owned())
            .collect::<Vec<_>>(),
        vec!["File me later".to_owned()],
        "{when}"
    );

    let inbox = load(writer, SpaceId::INBOX);
    assert_eq!(
        inbox.iter().map(|(b, _)| b.text()).collect::<Vec<_>>(),
        vec![""],
        "{when}: the Inbox is left empty"
    );
    assert_eq!(
        snapshot.capture_draft, "",
        "{when}: the draft is a note now"
    );
    assert_eq!(
        snapshot.spaces.len(),
        notes.len() + 2,
        "{when}: the notes, Filed, and the Inbox"
    );
}

#[test]
fn a_1_0_data_folder_opens_with_every_capture_as_a_note_and_backs_up_whole() {
    let _jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("Flumen");
    copy_dir(&data().join("focus-1.0"), &dir);

    let (db, renamed) = database_path(&dir);
    assert_eq!(renamed, Renamed::Renamed, "focus.db becomes flumen.db");
    let (writer, snapshot) = start(db.clone()).wait().expect("2.0 opens a 1.0 folder");
    check(&writer, &snapshot, &dir, "1.0 folder");
    assert_eq!(
        writer.remove_unused_images(&dir).0,
        0,
        "the launch's cleanup keeps the moved image"
    );

    // A Flumen backup of the upgraded folder restores whole.
    let zip = temp.path().join("v42.zip");
    writer
        .backup(&dir, &zip, Timestamp::from_millis(T0 + 900_000))
        .expect("2.0 backs up the upgraded folder");
    drop(writer);
    let info = read_backup_info(&zip).unwrap();
    assert_eq!(info.schema, 44);
    let restored = temp.path().join("Restored");
    prepare_restore(&zip, &restored).unwrap();
    assert!(finish_pending_restore(&restored).unwrap().is_some());
    let (writer, snapshot) = start(restored.join("flumen.db")).wait().unwrap();
    check(&writer, &snapshot, &restored, "restored v42 backup");
}

#[test]
fn a_1_0_backup_restores_into_2_0_with_every_capture_as_a_note() {
    let _jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let zip = data().join("focus-1.0-backup.zip");
    let info = read_backup_info(&zip).unwrap();
    assert_eq!(info.schema, 11, "1.0 wrote it at its last schema");

    let restored = temp.path().join("Flumen");
    prepare_restore(&zip, &restored).expect("2.0 takes a 1.0 backup");
    assert!(finish_pending_restore(&restored).unwrap().is_some());
    let (writer, snapshot) = start(restored.join("flumen.db"))
        .wait()
        .expect("the restored 1.0 file opens");
    check(&writer, &snapshot, &restored, "restored 1.0 backup");
}
