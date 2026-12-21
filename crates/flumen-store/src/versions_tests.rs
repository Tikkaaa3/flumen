//! Note history through the storage thread: what it keeps, when, and what
//! comes back.

use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake};
use std::thread;
use std::time::{Duration, Instant};

use flumen_model::{Layout, Library, Marks, Snapshot, SpaceId, Timestamp};
use rusqlite::{Connection, params};

use crate::{VersionInfo, Writer};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open(path: &Path) -> (Writer, Snapshot) {
    crate::start(path.to_owned()).wait().unwrap()
}

struct Unpark(thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let waker = Arc::new(Unpark(thread::current())).into();
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    let give_up = Instant::now() + Duration::from_secs(10);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        assert!(
            Instant::now() < give_up,
            "the storage thread never answered"
        );
        thread::park_timeout(Duration::from_millis(10));
    }
}

fn versions(writer: &Writer, note: SpaceId) -> Vec<VersionInfo> {
    block_on(writer.versions(note)).unwrap()
}

fn lines(library: &Library<Writer>, note: SpaceId) -> Vec<String> {
    library
        .document(note)
        .unwrap()
        .iter()
        .map(|(block, _)| block.text().to_string())
        .collect()
}

fn card(text: &str) -> (String, Marks) {
    (text.into(), Marks::from_spans(text, &[]).unwrap())
}

#[test]
fn a_note_keeps_a_version_only_when_it_changed_and_restores_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let note = library.save_scratch("call Ann\nback", t(1000)).unwrap();

    writer.keep_version(note);
    writer.keep_version(note);
    let first = versions(&writer, note);
    assert_eq!(first.len(), 1, "an unchanged note keeps no second copy");

    library
        .import_cards(note, vec![card("Q?")], t(2000))
        .unwrap();
    writer.keep_version(note);
    let both = versions(&writer, note);
    assert_eq!(both.len(), 2);
    assert_eq!(both[1].id, first[0].id, "newest first");

    let old = block_on(writer.read_version(note, first[0].id, Layout::Pages)).unwrap();
    let old_lines: Vec<String> = old.iter().map(|(b, _)| b.text().to_string()).collect();
    assert_eq!(old_lines, ["call Ann", "back"]);
    assert_eq!(lines(&library, note).len(), 3);

    assert!(library.restore_version(note, &old, t(3000)));
    assert_eq!(lines(&library, note), ["call Ann", "back"]);
    // The restore kept the note as it was first, which the import's
    // version already holds, and the restored note is a version of its
    // own once it is kept.
    assert_eq!(versions(&writer, note).len(), 2);
    writer.keep_version(note);
    assert_eq!(versions(&writer, note).len(), 3);

    // A wrong note's version is refused.
    let other = library.save_scratch("other", t(4000)).unwrap();
    assert!(block_on(writer.read_version(other, first[0].id, Layout::Pages)).is_err());
}

#[test]
fn an_idle_note_a_closed_writer_and_a_first_change_each_keep_a_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let note = {
        let (writer, snapshot) = open(&path);
        writer.set_version_idle(Duration::from_millis(50));
        let mut library = Library::open(snapshot, writer.clone(), t(1000));
        let note = library.save_scratch("draft", t(1000)).unwrap();
        // Idle past the window: kept by the writer itself.
        let until = Instant::now() + Duration::from_secs(5);
        while versions(&writer, note).is_empty() {
            assert!(Instant::now() < until, "the idle note got no version");
            thread::sleep(Duration::from_millis(20));
        }
        writer.set_version_idle(Duration::from_secs(3600));
        library
            .import_cards(note, vec![card("one")], t(2000))
            .unwrap();
        // Dropping the last writer keeps a version of every changed note.
        drop(library);
        drop(writer);
        note
    };
    let (writer, snapshot) = open(&path);
    assert_eq!(versions(&writer, note).len(), 2);
    drop(writer);

    // A change made outside history, as before note history: the first change of
    // the next session keeps what the file held first.
    let conn = Connection::open(&path).unwrap();
    conn.execute("DELETE FROM note_version", []).unwrap();
    drop(conn);
    let (writer, snapshot2) = open(&path);
    drop(snapshot);
    let mut library = Library::open(snapshot2, writer.clone(), t(5000));
    let loaded = block_on(writer.load_document(note, Layout::Pages)).unwrap();
    library.attach_document(loaded, t(5000));
    library
        .import_cards(note, vec![card("two")], t(5001))
        .unwrap();
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 1, "the note as it was before the change");
    let before = block_on(writer.read_version(note, kept[0].id, Layout::Pages)).unwrap();
    assert_eq!(before.iter().len(), 2, "draft and its first card");
}

#[test]
fn a_version_keeps_its_images_and_goes_with_its_note_for_good() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let note = {
        let (writer, snapshot) = open(&path);
        let mut library = Library::open(snapshot, writer.clone(), t(1000));
        let note = library.save_scratch("pic", t(1000)).unwrap();
        writer.keep_version(note);
        assert_eq!(versions(&writer, note).len(), 1);
        note
    };
    let hash = "ab".repeat(32);
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO note_version_image (version, image) SELECT version, ?1 FROM note_version",
        params![hash],
    )
    .unwrap();
    drop(conn);
    let images = dir.path().join("images");
    std::fs::create_dir_all(&images).unwrap();
    std::fs::write(images.join(&hash), b"png").unwrap();
    std::fs::write(images.join("cd".repeat(32)), b"png").unwrap();

    let (writer, snapshot) = open(&path);
    let (removed, _) = writer.remove_unused_images(dir.path());
    assert_eq!(removed, 1, "only the image nothing names");
    assert!(images.join(&hash).exists(), "a version's image stays");

    let mut library = Library::open(snapshot, writer.clone(), t(2000));
    library.trash_space(note, t(2001));
    assert_eq!(versions(&writer, note).len(), 1, "the Trash keeps history");
    library.delete_space_for_good(note, t(2002)).unwrap();
    drop(library);
    drop(writer);
    let conn = Connection::open(&path).unwrap();
    let left: i64 = conn
        .query_row("SELECT count(*) FROM note_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0, "deleted for good, its history goes");
}

#[test]
fn a_version_keeps_other_names_and_details_and_a_restore_brings_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let note = library.save_scratch("trip", t(1000)).unwrap();
    library.set_space_names(note, &["Holiday"]).unwrap();
    library
        .set_space_details(note, &[("status", "draft")])
        .unwrap();
    writer.keep_version(note);
    let first = versions(&writer, note);
    assert_eq!(first.len(), 1);

    // A change to the names alone is a change a version keeps.
    library.set_space_names(note, &["Summer trip"]).unwrap();
    library.set_space_details(note, &[]).unwrap();
    writer.keep_version(note);
    assert_eq!(versions(&writer, note).len(), 2);

    let (old, card) = block_on(writer.read_version_card(note, first[0].id, Layout::Pages)).unwrap();
    let card = card.expect("the version holds the card");
    assert_eq!(card.names, Some(vec!["Holiday".to_owned()]));
    assert_eq!(
        card.details,
        Some(vec![("status".to_owned(), "draft".to_owned())])
    );
    assert!(library.restore_version(note, &old, t(3000)));
    library.restore_card(note, &card, "ai", t(3000));
    let space = library.space(note).unwrap();
    assert_eq!(
        space.names().iter().map(|n| n.as_str()).collect::<Vec<_>>(),
        ["Holiday"]
    );
    assert_eq!(space.details().len(), 1);
}
