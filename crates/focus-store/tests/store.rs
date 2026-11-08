#[path = "support/block_on.rs"]
mod block_on;
#[path = "support/sample.rs"]
mod sample;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use focus_model::{
    Block, BlockKind, DeleteBy, Document, Edit, InkAnchor, InkColor, InkWidth, InsertBy, Layout,
    Library, Lifecycle, Mark, MarkSet, Page, Point, Selection, Space, Stroke, Timestamp, UiState,
};
use focus_store::{LoadError, OpenError, start};
use rusqlite::Connection;

use block_on::block_on;

fn summary(spaces: &[Space]) -> Vec<(Layout, Option<String>, bool)> {
    spaces
        .iter()
        .map(|s| {
            let title = s.title().map(|t| t.as_str().to_owned());
            (s.layout(), title, s.is_active())
        })
        .collect()
}

#[test]
fn spaces_and_session_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Focus").join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());

    let t = Timestamp::from_millis;
    let notes = library.create_space(Layout::Pages, t(1_000));
    let board = library.create_space(Layout::Canvas, t(2_000));
    let draft = library.create_space(Layout::Pages, t(3_000));
    library.rename_space(notes, "Notes", t(4_000));
    library.trash_space(board, t(5_000));
    library.restore_space(board, t(6_000));
    library.trash_space(draft, t(7_000));
    library.open_space(notes);
    library.navigate(Page::Focus);
    writer.flush(Duration::from_secs(2)).unwrap();
    let mut before: Vec<Space> = library.active().chain(library.trashed()).cloned().collect();
    drop((library, writer));

    let (_, reopened) = start(path).wait().unwrap();

    let mut after = reopened.spaces.clone();
    before.sort_by_key(Space::id);
    after.sort_by_key(Space::id);
    assert_eq!(after, before, "every Space comes back field by field");
    assert_eq!(
        summary(&after),
        vec![
            (Layout::Pages, Some("Notes".to_owned()), true),
            (Layout::Canvas, None, true),
            (Layout::Pages, None, false),
        ],
        "layouts, titles, and Trash state are the ones written"
    );
    let draft_space = after.iter().find(|s| s.id() == draft).unwrap();
    assert_eq!(
        draft_space.lifecycle(),
        Lifecycle::Trashed { at: t(7_000) },
        "the trash time is kept"
    );
    assert_eq!(
        reopened.ui,
        UiState::new(Page::Focus, Some(notes)),
        "the page and open Space are restored"
    );
}

#[test]
fn a_second_instance_is_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (first, _) = start(path.clone()).wait().unwrap();

    let began = Instant::now();
    let second = start(path.clone()).wait().map(|_| ());
    let waited = began.elapsed();

    assert_eq!(second, Err(OpenError::InUse), "the second open is refused");
    assert!(
        waited < Duration::from_secs(1),
        "the refusal doesn't wait on a busy timeout, took {waited:?}"
    );
    drop(first);
    assert!(
        start(path).wait().is_ok(),
        "the file opens again once the first instance is gone"
    );
}

#[test]
fn the_database_refuses_a_layout_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());
    library.create_space(Layout::Pages, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    let error = conn
        .execute("UPDATE space SET layout = 'canvas'", [])
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "space.layout is fixed at creation",
        "the trigger aborts the update"
    );
    let layout: String = conn
        .query_row("SELECT layout FROM space", [], |row| row.get(0))
        .unwrap();
    assert_eq!(layout, "pages", "the stored layout is unchanged");
}

fn blocks_of(document: &Document) -> Vec<Block> {
    document.iter().map(|(block, _)| block.clone()).collect()
}

#[test]
fn a_twenty_page_document_comes_back_field_by_field() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());
    let space = library.create_space(Layout::Pages, Timestamp::now());
    sample::write_document(&mut library, space, 20);
    writer.flush(Duration::from_secs(5)).unwrap();
    let written = blocks_of(library.document(space).unwrap());
    drop((library, writer));

    let chars: usize = written.iter().map(|b| b.text().chars().count()).sum();
    let kinds: BTreeSet<String> = written.iter().map(|b| format!("{:?}", b.kind())).collect();
    let marks: BTreeSet<Mark> = written
        .iter()
        .flat_map(|b| b.marks().spans())
        .map(|span| span.mark)
        .collect();
    assert_eq!(written.len(), 200, "ten blocks a page");
    assert_eq!(chars, 61_402, "about 61,000 characters");
    assert_eq!(
        kinds.len(),
        9,
        "every kind, checked and unchecked: {kinds:?}"
    );
    assert_eq!(marks.len(), 3, "every mark");
    assert!(
        written
            .iter()
            .any(|b| b.text().contains('😀') && b.text().contains('漢')),
        "emoji and CJK"
    );

    let (writer, reopened) = start(path).wait().unwrap();
    assert_eq!(
        reopened.open_document.as_ref().map(blocks_of),
        Some(written.clone()),
        "the open document is in the startup snapshot"
    );
    let loaded = block_on(writer.load_document(space)).unwrap();
    assert_eq!(
        blocks_of(&loaded),
        written,
        "load_document reads the same blocks"
    );
}

#[test]
fn a_corrupt_kind_or_marks_value_names_the_block() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let doc = library.document(pages).unwrap();
    let start_point = doc.start();
    let range = doc.range(start_point, start_point).unwrap();
    library.edit(
        pages,
        Selection::caret(start_point),
        Edit::Insert {
            range,
            text: "hello".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        },
        Timestamp::now(),
    );
    library.create_space(Layout::Canvas, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let id = start_point.block;

    let cases = [
        (
            "UPDATE block SET marks = 'b0-99'",
            format!("block {id}: marks: OutOfRange(MarkSpan {{ start: 0, end: 99, mark: Bold }})"),
        ),
        (
            "UPDATE block SET marks = 'x1-2'",
            format!("block {id}: marks \"x1-2\" don't parse"),
        ),
        (
            "PRAGMA ignore_check_constraints = ON; UPDATE block SET kind = 'quote'",
            format!("block {id}: unknown kind \"quote\" with done false"),
        ),
    ];
    for (damage, reason) in cases {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(damage).unwrap();
        drop(conn);

        let (writer, _) = start(path.clone()).wait().unwrap();
        assert_eq!(
            block_on(writer.load_document(pages)),
            Err(LoadError::Corrupt {
                reason: reason.clone()
            }),
            "{damage}"
        );
        drop(writer);

        let conn = Connection::open(&path).unwrap();
        conn.execute("UPDATE ui_state SET open_space = ?1", [pages.to_bytes()])
            .unwrap();
        drop(conn);
        assert_eq!(
            start(path.clone()).wait().map(|_| ()),
            Err(OpenError::Corrupt { reason }),
            "{damage}, prefetched at startup"
        );

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "UPDATE block SET kind = 'p', marks = ''; UPDATE ui_state SET open_space = NULL",
        )
        .unwrap();
    }
    let (writer, snapshot) = start(path).wait().unwrap();
    assert_eq!(
        snapshot.open_document, None,
        "nothing open, nothing prefetched"
    );
    let repaired = block_on(writer.load_document(pages)).unwrap();
    assert_eq!(
        repaired
            .iter()
            .map(|(b, _)| (b.kind(), b.text().to_owned()))
            .collect::<Vec<_>>(),
        vec![(BlockKind::Paragraph, "hello".to_owned())],
        "the repaired row loads"
    );
}

#[test]
fn a_corrupt_stroke_row_names_the_stroke() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let doc = library.document(pages).unwrap();
    let start_point = doc.start();
    let range = doc.range(start_point, start_point).unwrap();
    library.edit(
        pages,
        Selection::caret(start_point),
        Edit::Insert {
            range,
            text: "é".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        },
        Timestamp::now(),
    );
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let stroke = [0x5e; 16];
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points)
         VALUES (?1, ?2, ?3, 'text', 0, 'fine', 'ink', 0, X'0000803F00000040')",
        rusqlite::params![stroke, pages.to_bytes(), start_point.block.to_bytes()],
    )
    .unwrap();
    drop(conn);
    let id = focus_model::StrokeId::from_bytes(&stroke).unwrap();

    let cases = [
        (
            "PRAGMA ignore_check_constraints = ON; UPDATE stroke SET width = 'huge'",
            format!("stroke {id}: unknown width \"huge\""),
        ),
        (
            "UPDATE stroke SET points = X'0000C07F00000000'",
            format!("stroke {id}: PointNotFinite"),
        ),
        (
            "UPDATE stroke SET at = 1",
            format!("document {pages}: StrokeOffText({id})"),
        ),
    ];
    for (damage, reason) in cases {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(damage).unwrap();
        drop(conn);

        assert_eq!(
            start(path.clone()).wait().map(|_| ()),
            Err(OpenError::Corrupt { reason }),
            "{damage}, prefetched at startup"
        );

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "UPDATE stroke SET width = 'fine', at = 0, points = X'0000803F00000040'",
        )
        .unwrap();
    }
    let (_, snapshot) = start(path).wait().unwrap();
    assert_eq!(
        snapshot
            .open_document
            .unwrap()
            .strokes()
            .map(|s| (s.anchor(), s.points().to_vec()))
            .collect::<Vec<_>>(),
        vec![(
            InkAnchor::Text {
                block: start_point.block,
                at: 0
            },
            vec![[1.0, 2.0]]
        )],
        "the repaired row loads"
    );
}

fn strokes_of(document: &Document) -> Vec<Stroke> {
    document.strokes().cloned().collect()
}

#[test]
fn ink_moved_by_edits_comes_back_field_by_field() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());
    let space = library.create_space(Layout::Pages, Timestamp::now());
    sample::write_document(&mut library, space, 2);
    let edit = |library: &mut Library<_>, at: Point, edit: Edit| {
        library
            .edit(space, Selection::caret(at), edit, Timestamp::now())
            .unwrap();
    };
    let point = |library: &Library<_>, ix: usize, offset: u32| Point {
        block: library.document(space).unwrap().get(ix).unwrap().id(),
        offset,
    };
    let widths = InkWidth::ALL.into_iter().cycle();
    let colors = InkColor::ALL.into_iter().cycle();
    for ((ix, width), color) in (0..20).zip(widths).zip(colors) {
        let at = point(&library, ix, 4);
        let anchor = if ix % 2 == 0 {
            InkAnchor::Text {
                block: at.block,
                at: at.offset,
            }
        } else {
            InkAnchor::Margin {
                block: at.block,
                at: 0,
            }
        };
        let points = (0..12)
            .map(|n| [n as f32 * 1.25 - 3.0, ix as f32 * -0.5])
            .collect();
        edit(
            &mut library,
            at,
            Edit::AddStroke {
                anchor,
                width,
                color,
                points,
            },
        );
    }
    let at = point(&library, 2, 0);
    let range = library.document(space).unwrap().range(at, at).unwrap();
    edit(
        &mut library,
        at,
        Edit::Insert {
            range,
            text: "moved ".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        },
    );
    let merged = point(&library, 6, 0);
    edit(
        &mut library,
        merged,
        Edit::BackspaceAtStart {
            block: merged.block,
        },
    );
    let (from, to) = (point(&library, 7, 2), point(&library, 9, 1));
    let range = library.document(space).unwrap().range(from, to).unwrap();
    edit(
        &mut library,
        to,
        Edit::Delete {
            range,
            by: DeleteBy::Selection,
        },
    );
    writer.flush(Duration::from_secs(5)).unwrap();
    let document = library.document(space).unwrap();
    let (written, ink) = (blocks_of(document), strokes_of(document));
    drop((library, writer));

    let anchors: BTreeSet<usize> = ink
        .iter()
        .map(|s| {
            written
                .iter()
                .position(|b| b.id() == s.anchor().point().block)
                .unwrap()
        })
        .collect();
    assert_eq!(ink.len(), 20, "no edit deleted a stroke");
    assert_eq!(
        anchors.len(),
        17,
        "the merge and the delete moved strokes onto other blocks: {anchors:?}"
    );

    let (writer, reopened) = start(path).wait().unwrap();
    let prefetched = reopened.open_document.unwrap();
    assert_eq!(
        (blocks_of(&prefetched), strokes_of(&prefetched)),
        (written.clone(), ink.clone()),
        "the startup snapshot has the blocks and the ink"
    );
    let loaded = block_on(writer.load_document(space)).unwrap();
    assert_eq!(
        strokes_of(&loaded),
        ink,
        "load_document reads the same strokes"
    );
}
