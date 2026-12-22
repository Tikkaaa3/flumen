use std::path::Path;
use std::time::Duration;

use flumen_model::{ImageHash, Layout, Library, PdfSeen, SpaceId, Timestamp};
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
    let db = dir.path().join("flumen.db");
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
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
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
    let db = dir.path().join("flumen.db");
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
    let data = dir.path().join("Flumen");
    std::fs::create_dir_all(&data).unwrap();
    let (writer, mut library) = open(&data.join("flumen.db"));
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

#[test]
fn a_pdfs_marks_and_save_state_are_written_and_read_back_with_its_drawn_marks() {
    use flumen_model::{Edit, InkAnchor, InkColor, InkWidth, Markup, MarkupKind, Selected};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("flumen.db");
    let (writer, mut library) = open(&db);
    let id = library
        .add_pdf(seen(r"C:\Papers\Marked.pdf", 3), false, t(1100))
        .id();
    library
        .edit(
            id,
            Selected::Nothing,
            Edit::AddStroke {
                anchor: InkAnchor::Canvas {
                    origin: [120., 900.],
                },
                width: InkWidth::Bold,
                color: InkColor::Custom([0x10, 0x20, 0x30]),
                points: vec![[0., 0.], [40., 12.5]],
            },
            t(1200),
        )
        .unwrap();
    let markup = Markup::new(
        2,
        MarkupKind::Strike,
        [0xd9, 0x30, 0x25],
        vec![[72., 100.5, 300., 114.], [72., 116., 180.25, 130.]],
        "struck words".into(),
    )
    .unwrap();
    library.add_markups(id, vec![markup]);
    library.drop_foreign(id, "0:5:400.0,600.0,500.0,700.0".into());
    library.drop_foreign(id, "1:15:1.0,2.0,3.0,4.0".into());
    writer.flush(Duration::from_secs(5)).unwrap();
    let marks = library.pdf_marks(id).unwrap().clone();
    let stroke = library
        .document(id)
        .unwrap()
        .strokes()
        .next()
        .unwrap()
        .clone();
    drop((writer, library));

    let (writer, snapshot) = crate::start(db.clone()).wait().unwrap();
    assert_eq!(snapshot.pdf_marks, vec![marks.clone()]);
    assert!(marks.is_behind() && marks.dropped().len() == 2);
    let document = block_on(writer.load_document(id, Layout::Pdf))
        .expect("a PDF note's document of marks loads");
    assert_eq!(document.strokes().next(), Some(&stroke));
    drop(writer);

    // A save clears what the file now has.
    let (writer, mut library) = open(&db);
    library.pdf_saved(id, seen(r"C:\Papers\Marked.pdf", 4));
    writer.flush(Duration::from_secs(5)).unwrap();
    drop((writer, library));
    let (writer, snapshot) = crate::start(db).wait().unwrap();
    drop(writer);
    let marks = &snapshot.pdf_marks[0];
    assert!(!marks.is_behind() && marks.dropped().is_empty());
    assert_eq!(marks.base(), Some(ImageHash::from_bytes([4; 32])));
    assert_eq!(marks.markups().len(), 1);
}

fn id_of<K>(n: u8) -> flumen_model::Id<K> {
    let mut bytes = [n; 16];
    bytes[6] = 0x70 | (n & 0x0f);
    bytes[8] = 0x80 | (n & 0x3f);
    flumen_model::Id::from_bytes(&bytes).unwrap()
}

#[test]
fn a_markup_id_another_note_holds_is_taken_afresh_and_saving_goes_on() {
    use flumen_model::{Markup, MarkupId, MarkupKind};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("flumen.db");
    let (writer, mut library) = open(&db);
    let a = library.add_pdf(seen(r"C:\a.pdf", 1), false, t(1100)).id();
    let b = library
        .add_pdf(seen(r"C:\a copy.pdf", 1), false, t(1200))
        .id();
    let mk = |id: MarkupId| {
        Markup::from_stored(
            id,
            0,
            MarkupKind::Highlight,
            [1, 2, 3],
            vec![[1., 1., 5., 5.]],
            "x".into(),
        )
        .unwrap()
    };
    let same: MarkupId = id_of(9);
    library.add_markups(a, vec![mk(same)]);
    writer
        .flush(Duration::from_secs(5))
        .expect("first flush fine");
    // The annotated copy of the file, opened as a second note, takes its
    // marks, which hold note a's ids, one of them twice.
    let doc = flumen_model::Document::pdf(b, None, vec![], vec![], vec![]).unwrap();
    assert!(library.take_file_marks(
        b,
        doc,
        vec![mk(same), mk(same)],
        ImageHash::from_bytes([1; 32])
    ));
    let r = writer.flush(Duration::from_secs(5));
    // An unrelated edit afterwards.
    library.add_markups(a, vec![mk(id_of(10))]);
    let r2 = writer.flush(Duration::from_secs(3));
    assert!(
        r.is_ok() && r2.is_ok(),
        "the writer is jammed: {r:?} / {r2:?}"
    );
    let taken = library.pdf_marks(b).unwrap().markups();
    assert_eq!(taken.len(), 1, "a repeated markup is taken once");
    assert_ne!(taken[0].id(), same, "and with a fresh id");
    drop((writer, library));
    assert_eq!(
        count(&db, "SELECT count(*) FROM pdf_markup WHERE space = ?1", a),
        2
    );
    assert_eq!(
        count(&db, "SELECT count(*) FROM pdf_markup WHERE space = ?1", b),
        1
    );
}

#[test]
fn a_stroke_id_another_note_holds_stays_with_each_note() {
    use flumen_model::{InkAnchor, InkColor, InkWidth, Stroke};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("flumen.db");
    let (writer, mut library) = open(&db);
    let a = library.add_pdf(seen(r"C:\a.pdf", 1), false, t(1100)).id();
    let b = library
        .add_pdf(seen(r"C:\a copy.pdf", 1), false, t(1200))
        .id();
    let stroke = |space| {
        Stroke::from_stored(
            id_of(2),
            space,
            InkAnchor::Canvas { origin: [10., 10.] },
            InkWidth::Bold,
            InkColor::Red,
            1,
            vec![[0., 0.], [5., 5.]],
        )
        .unwrap()
    };
    let da = flumen_model::Document::pdf(a, None, vec![], vec![], vec![stroke(a)]).unwrap();
    assert!(library.take_file_marks(a, da, vec![], ImageHash::from_bytes([1; 32])));
    writer.flush(Duration::from_secs(5)).unwrap();
    let db_b = flumen_model::Document::pdf(b, None, vec![], vec![], vec![stroke(b)]).unwrap();
    assert!(library.take_file_marks(b, db_b, vec![], ImageHash::from_bytes([1; 32])));
    writer.flush(Duration::from_secs(5)).unwrap();
    drop((writer, library));
    let na = count(&db, "SELECT count(*) FROM stroke WHERE space = ?1", a);
    let nb = count(&db, "SELECT count(*) FROM stroke WHERE space = ?1", b);
    assert_eq!(
        nb, 1,
        "note b's taken stroke is stored for note b (a has {na})"
    );
    assert_eq!(na, 1, "and note a keeps its own");
}

/// Opening a PDF note reads its file, and the view records the page count
/// and the pages' text before it asks for the note's document. Those rows
/// name the note while still waiting for the autosave window, so the load
/// once broke the writer's "nothing pending for a space it loads" assert
/// (a panic on opening a PDF note, once). The load commits them first.
#[test]
fn opening_a_pdf_note_loads_after_its_page_count_and_text_are_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("flumen.db");
    let (writer, mut library) = open(&db);
    let id = library
        .add_pdf(seen(r"C:\Papers\Opened.pdf", 7), false, t(1100))
        .id();
    writer.flush(Duration::from_secs(5)).unwrap();
    drop((writer, library));

    // A later session: the note's document isn't in memory yet.
    let (writer, mut library) = open(&db);
    assert!(library.document(id).is_none());
    let mut reread = seen(r"C:\Papers\Opened.pdf", 7);
    reread.pages = 13;
    assert!(library.pdf_seen(id, reread));
    library.index_pdf_text(id, vec!["first page".into(), "second page".into()]);
    let document = writer
        .load_document_within(id, Layout::Pdf, Duration::from_secs(2))
        .expect("the load answers")
        .expect("the PDF note's marks load");
    assert_eq!(document.layout(), Layout::Pdf);
    // The writer holds the file while it runs, so the rows are read once
    // it has gone.
    drop((writer, library));
    assert_eq!(
        count(&db, "SELECT count(*) FROM pdf_page WHERE space = ?1", id),
        2
    );
    assert_eq!(count(&db, "SELECT pages FROM pdf WHERE space = ?1", id), 13);
}
