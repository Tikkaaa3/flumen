use std::path::Path;
use std::time::Duration;

use focus_model::{ImageHash, Layout, Library, PdfSeen, SpaceId, Timestamp};
use rusqlite::Connection;

use crate::search_tests::block_on::block_on;
use crate::{Hit, HitAt, Writer};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open(path: &Path) -> (Writer, Library<Writer>) {
    let (writer, snapshot) = crate::start(path.to_owned()).wait().unwrap();
    let library = Library::open(snapshot, writer.clone(), t(1000));
    (writer, library)
}

fn seen(path: &str, byte: u8) -> PdfSeen {
    PdfSeen {
        path: path.into(),
        hash: ImageHash::from_bytes([byte; 32]),
        size: 4096 + u64::from(byte),
        modified: Some(1_700_000_000_000 + i64::from(byte)),
        pages: 12,
    }
}

fn count(db: &Path, sql: &str, space: SpaceId) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row(sql, [space.to_bytes()], |row| row.get(0))
        .unwrap()
}

fn pages_found(writer: &Writer, query: &str) -> Vec<(SpaceId, u32)> {
    block_on(writer.search(query, 20))
        .unwrap()
        .into_iter()
        .filter_map(|hit| match hit {
            Hit::Space {
                space,
                at: HitAt::Page(page),
                ..
            } => Some((space, page)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_linked_pdfs_record_is_written_and_read_back_as_a_pdf_note() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("focus.db");
    let (writer, mut library) = open(&db);
    let linked = library
        .add_pdf(seen(r"C:\Papers\Attention.pdf", 1), false, t(1100))
        .id();
    let kept = library
        .add_pdf(seen(r"C:\Papers\Kept.pdf", 2), true, t(1200))
        .id();
    writer.flush(Duration::from_secs(5)).unwrap();
    let records: Vec<_> = [linked, kept]
        .map(|id| library.pdf(id).unwrap().clone())
        .into();
    drop((writer, library));

    let (writer, snapshot) = crate::start(db.clone()).wait().unwrap();
    drop(writer);
    let mut loaded = snapshot.pdfs.clone();
    loaded.sort_by_key(|pdf| records.iter().position(|r| r.space() == pdf.space()));
    assert_eq!(loaded, records, "path, hash, size, time, pages, and kept");
    let space = snapshot.spaces.iter().find(|s| s.id() == linked).unwrap();
    assert_eq!(space.layout(), Layout::Pdf);
    assert_eq!(space.title().map(|t| t.as_str()), Some("Attention"));
    assert_eq!(
        count(&db, "SELECT count(*) FROM block WHERE space = ?1", linked),
        0,
        "a PDF note has no block rows"
    );
}

#[test]
fn a_pdfs_text_is_found_by_page_until_it_goes_to_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("focus.db"));
    let id = library.add_pdf(seen(r"C:\a.pdf", 3), false, t(1100)).id();
    library.index_pdf_text(
        id,
        vec![
            "An opening page".into(),
            "Transformers attend to every token".into(),
            "The end".into(),
        ],
    );
    assert_eq!(pages_found(&writer, "transform"), vec![(id, 1)]);
    assert_eq!(pages_found(&writer, "every token"), vec![(id, 1)]);
    library.index_pdf_text(id, vec!["Replaced text".into()]);
    assert!(pages_found(&writer, "transform").is_empty(), "reindexed");
    assert_eq!(pages_found(&writer, "replaced"), vec![(id, 0)]);
    library.trash_space(id, t(1200));
    assert!(
        pages_found(&writer, "replaced").is_empty(),
        "the Trash is left out"
    );
}

#[test]
fn deleting_a_pdf_for_good_removes_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("focus.db");
    let (writer, mut library) = open(&db);
    let id = library.add_pdf(seen(r"C:\a.pdf", 4), true, t(1100)).id();
    let task = library.add_task("Read the paper", None, t(1100)).unwrap();
    library.link_task(task, id);
    library.index_pdf_text(id, vec!["words here".into()]);
    library.trash_space(id, t(1200));
    writer.flush(Duration::from_secs(5)).unwrap();
    assert!(library.pdf(id).is_some());

    assert_eq!(
        library.delete_pdf_for_good(id),
        Ok(Some(ImageHash::from_bytes([4; 32])))
    );
    writer.flush(Duration::from_secs(5)).unwrap();
    assert!(pages_found(&writer, "words").is_empty());
    drop((writer, library));
    for table in [
        "space WHERE id",
        "pdf WHERE space",
        "pdf_page WHERE space",
        "link WHERE space",
    ] {
        assert_eq!(
            count(&db, &format!("SELECT count(*) FROM {table} = ?1"), id),
            0,
            "{table}"
        );
    }
}

#[test]
fn a_backup_holds_the_kept_copies_and_restores_them() {
    let _exclusive = crate::test_lock::exclusive();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("Focus");
    std::fs::create_dir_all(&data).unwrap();
    let (writer, mut library) = open(&data.join("focus.db"));
    let bytes = b"%PDF-1.4 kept bytes".to_vec();
    let hash = crate::hash_bytes(&bytes);
    let copies = crate::PdfStore::new(data.join("pdfs"));
    copies.put(hash, &bytes).unwrap();
    let mut kept = seen(r"C:\a.pdf", 0);
    kept.hash = hash;
    library.add_pdf(kept, true, t(1100));
    library.add_pdf(seen(r"C:\linked.pdf", 9), false, t(1100));
    let zip = dir.path().join("backup.zip");
    writer.backup(&data, &zip, t(2000)).unwrap();
    drop((writer, library));

    let restored = dir.path().join("Restored");
    crate::prepare_restore(&zip, &restored).unwrap();
    crate::finish_pending_restore(&restored).unwrap();
    assert_eq!(
        std::fs::read(restored.join("pdfs").join(hash.to_hex())).unwrap(),
        bytes,
        "the kept copy comes back byte for byte"
    );
    assert_eq!(
        std::fs::read_dir(restored.join("pdfs")).unwrap().count(),
        1,
        "a linked PDF's file is never in a backup"
    );
}
