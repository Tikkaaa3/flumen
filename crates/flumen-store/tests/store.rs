#![allow(clippy::unwrap_used)]

#[path = "support/block_on.rs"]
mod block_on;
#[path = "support/open_note.rs"]
mod open_note;
#[path = "support/sample.rs"]
mod sample;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use flumen_model::{
    Block, BlockKind, CaptureFrom, Captured, Companion, DeleteBy, Document, Edit, Hotkey,
    IconOffset, InkAnchor, InkColor, InkWidth, InsertBy, Layout, Library, Lifecycle, Mark, MarkSet,
    MonitorKey, MoveError, Page, Point, Selected, Selection, Space, SpaceId, Stroke, StrokeCut,
    StrokeOrigin, TextBox, Timestamp, UiState, Viewport,
};
use flumen_store::{LoadError, OpenError, start};
use rusqlite::Connection;

use block_on::block_on;
use open_note::start_and_load_open_note;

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
    let path = dir.path().join("Flumen").join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());

    let t = Timestamp::from_millis;
    let notes = library.create_space(Layout::Pages, t(1_000));
    let board = library.create_space(Layout::Canvas, t(2_000));
    let draft = library.create_space(Layout::Pages, t(3_000));
    library.rename_space(notes, "Notes", t(4_000));
    library.trash_space(board, t(5_000));
    library.restore_space(board, t(6_000));
    library.trash_space(draft, t(7_000));
    library.open_space(notes, t(8_000));
    library.navigate(Page::Focus);
    writer.flush(Duration::from_secs(2)).unwrap();
    let mut before: Vec<Space> = library
        .active()
        .chain(library.trashed())
        .chain(library.space(SpaceId::INBOX))
        .cloned()
        .collect();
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
            (Layout::Pages, None, true),
        ],
        "layouts, titles, and Trash state are the ones written, and the Inbox sorts last"
    );
    let draft_space = after.iter().find(|s| s.id() == draft).unwrap();
    assert_eq!(
        draft_space.lifecycle(),
        Lifecycle::Trashed { at: t(7_000) },
        "the trash time is kept"
    );
    let opened: Vec<Option<Timestamp>> = after.iter().map(Space::opened_at).collect();
    assert_eq!(
        opened,
        vec![Some(t(8_000)), None, None, None],
        "only the Space that was opened has the time it was"
    );
    assert_eq!(
        reopened.ui,
        UiState::new(Page::Focus, Some(notes)),
        "the page and open Space are restored"
    );
}

#[test]
fn the_capture_draft_survives_a_restart_apart_from_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    assert_eq!(snapshot.capture_draft, "", "a new file has no draft");
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());

    library.set_capture_draft("buy");
    library.set_capture_draft("buy milk\nand 🥖 ");
    library.navigate(Page::Tasks);
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (writer, reopened) = start(path.clone()).wait().unwrap();
    assert_eq!(
        (reopened.capture_draft.as_str(), reopened.ui.page()),
        ("buy milk\nand 🥖 ", Page::Tasks),
        "the last draft comes back as typed, and so does the page"
    );
    let mut library = Library::open(reopened, writer.clone(), Timestamp::now());
    library.navigate(Page::Focus);
    library.set_capture_draft("");
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (_, cleared) = start(path).wait().unwrap();
    assert_eq!(
        (cleared.capture_draft.as_str(), cleared.ui.page()),
        ("", Page::Focus),
        "a cleared draft stays cleared"
    );
}

#[test]
fn the_companion_and_the_icon_places_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    assert_eq!(
        (snapshot.companion, snapshot.icon_places.len()),
        (Companion::DEFAULT, 0),
        "a new file has the companion on and no places"
    );
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let t = Timestamp::from_millis;
    let monitor = |name: &str| MonitorKey::new(name).unwrap();
    let offset = |x, y| IconOffset::new(x, y).unwrap();
    let (one, two) = (r"\\.\DISPLAY1", r"\\.\DISPLAY2");

    let changed = Companion::new(false, false, Hotkey::parse("Ctrl+Shift+Win+F12").unwrap());
    library.set_companion(changed);
    library.place_icon(monitor(two), offset(32767, 0), t(1_000));
    library.place_icon(monitor(one), offset(10, 20), t(2_000));
    library.place_icon(monitor(one), offset(300, 400), t(3_000));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (_, reopened) = start(path).wait().unwrap();
    assert_eq!(
        (
            reopened.companion.enabled(),
            reopened.companion.icon_shown(),
            reopened.companion.hotkey().to_string()
        ),
        (false, false, "Ctrl+Shift+Win+F12".into()),
        "the companion comes back field by field"
    );
    let places: Vec<(&str, u16, u16, i64)> = reopened
        .icon_places
        .iter()
        .map(|place| {
            let at = place.offset();
            let placed_at = place.placed_at().as_millis();
            (place.monitor().as_str(), at.x(), at.y(), placed_at)
        })
        .collect();
    assert_eq!(
        places,
        vec![(one, 300, 400, 3_000), (two, 32767, 0, 1_000)],
        "both monitors in key order, and two drags on one monitor in one autosave \
         window keep the last"
    );
}

#[test]
fn a_bad_companion_row_or_icon_place_is_corrupt() {
    let cases = [
        (
            "UPDATE companion SET hotkey = 'Shift+K'",
            r#"companion: hotkey "Shift+K" is not a hotkey"#,
        ),
        ("DELETE FROM companion", "companion: there is no row"),
        (
            "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES ('DISPLAY' || char(10), 1, 2, 3)",
            "icon_place \"DISPLAY\\n\": the monitor is not a monitor key",
        ),
    ];
    for (damage, reason) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        drop(start(path.clone()).wait().unwrap());
        Connection::open(&path)
            .unwrap()
            .execute_batch(damage)
            .unwrap();

        assert_eq!(
            start(path).wait().map(|_| ()),
            Err(OpenError::Corrupt {
                reason: reason.into()
            }),
            "{damage}"
        );
    }
}

#[test]
fn a_second_instance_is_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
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
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let id = library.create_space(Layout::Pages, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    let error = conn
        .execute(
            "UPDATE space SET layout = 'canvas' WHERE id = ?1",
            [id.to_bytes()],
        )
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "space.layout is fixed at creation",
        "the trigger aborts the update"
    );
    let layout: String = conn
        .query_row(
            "SELECT layout FROM space WHERE id = ?1",
            [id.to_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(layout, "pages", "the stored layout is unchanged");
}

#[test]
fn a_file_whose_inbox_row_is_gone_or_wrong_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    drop(start(path.clone()).wait().unwrap());
    let inbox = SpaceId::INBOX;
    let cases = [
        (
            "UPDATE space SET layout = 'canvas'",
            format!("space {inbox}: the Inbox is trashed, a canvas, starred, or tagged"),
        ),
        (
            "DROP TRIGGER inbox_stays; UPDATE space SET trashed_at = 5",
            format!("space {inbox}: the Inbox is trashed, a canvas, starred, or tagged"),
        ),
        (
            "DROP TRIGGER inbox_unstarred; UPDATE space SET favorite = 1",
            format!("space {inbox}: the Inbox is trashed, a canvas, starred, or tagged"),
        ),
        (
            "DROP TRIGGER inbox_untagged;
             INSERT INTO tag (id, name, created_at) VALUES (X'01010101010101010101010101010101', 'a', 0);
             INSERT INTO space_tag (space, tag) SELECT id, X'01010101010101010101010101010101' FROM space",
            format!("space {inbox}: the Inbox is trashed, a canvas, starred, or tagged"),
        ),
        (
            "DROP TRIGGER inbox_kept; DELETE FROM space",
            "space: the Inbox has no row".to_owned(),
        ),
    ];
    for (damage, reason) in cases {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DROP TRIGGER IF EXISTS space_layout_is_fixed")
            .unwrap();
        conn.execute_batch(damage).unwrap();
        drop(conn);

        assert_eq!(
            start(path.clone()).wait().map(|_| ()),
            Err(OpenError::Corrupt { reason }),
            "{damage}"
        );

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "UPDATE space SET layout = 'pages', trashed_at = NULL, favorite = 0;
             DELETE FROM space_tag;
             DELETE FROM tag;",
        )
        .unwrap();
    }
}

#[test]
fn the_inbox_is_read_once_when_it_is_the_open_space() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    assert_eq!(
        (
            snapshot.open_document.as_ref().map(Document::space),
            snapshot.inbox_document.as_ref().map(Document::space)
        ),
        (None, Some(SpaceId::INBOX)),
        "with nothing open, the Inbox's document still loads"
    );
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    assert!(
        !library.needs_document(SpaceId::INBOX),
        "and is in memory from the start"
    );
    library.open_space(SpaceId::INBOX, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (_, reopened) = start(path).wait().unwrap();
    assert_eq!(
        (
            reopened.open_document.as_ref().map(Document::space),
            reopened.inbox_document.as_ref().map(Document::space)
        ),
        (Some(SpaceId::INBOX), None),
        "as the open Space it is the open document, and isn't read again"
    );
}

#[test]
fn a_damaged_inbox_does_not_stop_the_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let notes = library.create_space(Layout::Pages, Timestamp::now());
    library.rename_space(notes, "Notes", Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO block (id, space, ord, kind, done, text, marks)
         VALUES (X'000000000000000000000000000000b1', ?1, X'80', 'p', 0, 'x', 'b0-99')",
        [SpaceId::INBOX.to_bytes()],
    )
    .unwrap();
    drop(conn);
    let reason = "block 00000000-0000-0000-0000-0000000000b1: marks: \
                  OutOfRange(MarkSpan { start: 0, end: 99, mark: Bold })";

    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    assert_eq!(
        (
            snapshot.inbox_document.is_none(),
            snapshot.open_document.as_ref().map(Document::space),
            summary(&snapshot.spaces)
        ),
        (
            true,
            Some(notes),
            vec![
                (Layout::Pages, None, true),
                (Layout::Pages, Some("Notes".to_owned()), true)
            ]
        ),
        "the file opens with everything but the Inbox's document"
    );
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    assert!(
        library.needs_document(SpaceId::INBOX),
        "the Inbox's document isn't in memory"
    );
    assert_eq!(
        block_on(writer.load_document(SpaceId::INBOX, Layout::Pages)),
        Err(LoadError::Corrupt {
            reason: reason.into()
        }),
        "loading it reports the row, as for any Space"
    );
    library.open_space(SpaceId::INBOX, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (_, snapshot) = start(path).wait().unwrap();
    assert_eq!(
        (
            snapshot.ui.open_space(),
            snapshot.open_document.is_none(),
            snapshot.inbox_document.is_none()
        ),
        (Some(SpaceId::INBOX), true, true),
        "nor does a damaged Inbox that is the open Space"
    );
}

fn blocks_of(document: &Document) -> Vec<Block> {
    document.iter().map(|(block, _)| block.clone()).collect()
}

#[test]
fn a_twenty_page_document_comes_back_field_by_field() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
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
    let loaded = block_on(writer.load_document(space, Layout::Pages)).unwrap();
    assert_eq!(
        blocks_of(&loaded),
        written,
        "load_document reads the same blocks"
    );
}

#[test]
fn a_stored_empty_block_that_gets_text_is_stored_again_with_its_new_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let t = Timestamp::from_millis;
    let space = library.create_space(Layout::Pages, t(1_000));
    let first = library.document(space).unwrap().start().unwrap();
    let range = library
        .document(space)
        .unwrap()
        .range(first, first)
        .unwrap();
    let second = library
        .edit(
            space,
            Selection::caret(first).into(),
            Edit::Break { range },
            t(2_000),
        )
        .and_then(|after| after.text())
        .unwrap()
        .head;
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let stored_times = |path: &std::path::Path| -> Vec<Option<i64>> {
        Connection::open(path)
            .unwrap()
            .prepare("SELECT created_at FROM block ORDER BY ord")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        stored_times(&path),
        vec![None, Some(2_000)],
        "the placeholder has no time, and the Enter's line is inserted with its own"
    );

    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    for (at, now) in [(second, 63_000), (first, 64_000)] {
        let range = library.document(space).unwrap().range(at, at).unwrap();
        library
            .edit(
                space,
                Selection::caret(at).into(),
                Edit::Insert {
                    range,
                    text: "typed later".into(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Typing,
                },
                t(now),
            )
            .unwrap();
    }
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    assert_eq!(
        stored_times(&path),
        vec![Some(64_000), Some(63_000)],
        "each row's update carries the time its text began"
    );
    let (_, reopened) = start(path).wait().unwrap();
    let loaded: Vec<(String, Option<Timestamp>)> = reopened
        .open_document
        .unwrap()
        .iter()
        .map(|(b, _)| (b.text().to_owned(), b.created_at()))
        .collect();
    assert_eq!(
        loaded,
        vec![
            ("typed later".to_owned(), Some(t(64_000))),
            ("typed later".to_owned(), Some(t(63_000)))
        ],
        "and the times load"
    );
}

#[test]
fn a_corrupt_kind_or_marks_value_names_the_block() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let doc = library.document(pages).unwrap();
    let start_point = doc.start().unwrap();
    let range = doc.range(start_point, start_point).unwrap();
    library.edit(
        pages,
        Selection::caret(start_point).into(),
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
            format!("block {id}: unknown kind \"quote\" with lang None and done false"),
        ),
    ];
    for (damage, reason) in cases {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(damage).unwrap();
        drop(conn);

        let (writer, _) = start(path.clone()).wait().unwrap();
        assert_eq!(
            block_on(writer.load_document(pages, Layout::Pages)),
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
            start_and_load_open_note(path.clone()),
            Err(OpenError::Corrupt { reason }),
            "{damage}, loaded as the open note"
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
    let repaired = block_on(writer.load_document(pages, Layout::Pages)).unwrap();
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
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let doc = library.document(pages).unwrap();
    let start_point = doc.start().unwrap();
    let range = doc.range(start_point, start_point).unwrap();
    library.edit(
        pages,
        Selection::caret(start_point).into(),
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
    let id = flumen_model::StrokeId::from_bytes(&stroke).unwrap();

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
            start_and_load_open_note(path.clone()),
            Err(OpenError::Corrupt { reason }),
            "{damage}, loaded as the open note"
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
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Pages, Timestamp::now());
    sample::write_document(&mut library, space, 2);
    let edit = |library: &mut Library<_>, at: Point, edit: Edit| {
        library
            .edit(space, Selection::caret(at).into(), edit, Timestamp::now())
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
                .position(|b| Some(b.id()) == s.anchor().point().map(|at| at.block))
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
    let loaded = block_on(writer.load_document(space, Layout::Pages)).unwrap();
    assert_eq!(
        strokes_of(&loaded),
        ink,
        "load_document reads the same strokes"
    );
}

#[test]
fn the_pieces_of_a_cut_stroke_come_back_sharing_its_seq() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Canvas, Timestamp::now());
    let edit = |library: &mut Library<_>, edit: Edit| {
        library
            .edit(space, Selected::Nothing, edit, Timestamp::now())
            .unwrap();
    };
    for origin in [[10.0, 20.0], [-300.5, 4.25]] {
        let edit_add = Edit::AddStroke {
            anchor: InkAnchor::Canvas { origin },
            width: InkWidth::Fine,
            color: InkColor::Blue,
            points: vec![[0.0, 0.0], [50.0, 0.0], [100.0, 0.0]],
        };
        edit(&mut library, edit_add);
    }
    let first = library
        .document(space)
        .unwrap()
        .strokes()
        .find(|s| s.seq() == 0)
        .unwrap()
        .id();
    edit(
        &mut library,
        Edit::CutStrokes {
            cuts: vec![StrokeCut {
                id: first,
                pieces: vec![
                    vec![[0.0, 0.0], [44.0, 0.0]],
                    vec![[56.0, 0.0], [100.0, 0.0]],
                ],
            }],
        },
    );
    writer.flush(Duration::from_secs(2)).unwrap();
    let written = strokes_of(library.document(space).unwrap());
    drop((library, writer));

    let mut seqs: Vec<u64> = written.iter().map(Stroke::seq).collect();
    seqs.sort_unstable();
    assert_eq!(seqs, vec![0, 0, 1], "two pieces share the cut stroke's seq");
    assert!(
        written.iter().all(|s| s.id() != first),
        "the cut stroke is gone"
    );
    let (writer, reopened) = start(path).wait().unwrap();
    assert_eq!(
        reopened.open_document.as_ref().map(strokes_of),
        Some(written.clone()),
        "the startup snapshot has both pieces and the other stroke"
    );
    let loaded = block_on(writer.load_document(space, Layout::Canvas)).unwrap();
    assert_eq!(strokes_of(&loaded), written, "load_document reads the same");
}

#[test]
fn card_schedules_survive_a_restart_and_clean_up_on_delete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Pages, Timestamp::now());
    let imported = library
        .import_cards(
            space,
            vec![
                (
                    "What is FSRS?\nSpaced repetition".into(),
                    flumen_model::Marks::plain(31),
                ),
                (
                    "The {{c1::mitochondria}} powers cells.".into(),
                    flumen_model::Marks::plain(38),
                ),
            ],
            Timestamp::now(),
        )
        .unwrap();
    assert_eq!(imported, 2);

    let items = flumen_model::Review::card_items(space, library.document(space).unwrap());
    assert_eq!(items.len(), 2);
    let (plain, cloze) = (items[0], items[1]);
    assert_eq!((plain.cloze, cloze.cloze), (0, 1));
    let today = flumen_model::Day::from_days(20_500);
    let first = flumen_model::Sight::First;
    let s0 = library
        .grade_card(plain, flumen_model::Grade::Good, first, today)
        .and_then(|step| step.wrote)
        .unwrap();
    let s1 = library
        .grade_card(cloze, flumen_model::Grade::Again, first, today)
        .and_then(|step| step.wrote)
        .unwrap();
    assert!(library.set_card_suspended(space, plain.block, true));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (writer, reopened) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(reopened, writer.clone(), Timestamp::now());
    assert_eq!(library.card_schedule(plain.block, 0), Some(&s0));
    assert_eq!(library.card_schedule(cloze.block, 1), Some(&s1));
    assert!(library.card_suspended(plain.block));
    assert_eq!(
        library.card_status(cloze, today),
        flumen_model::CardStatus::Due
    );
    assert_eq!(
        library.card_status(plain, today),
        flumen_model::CardStatus::Suspended
    );

    // Deleting the space permanently removes its card rows via cascade.
    library.trash_space(space, Timestamp::now());
    library
        .delete_space_for_good(space, Timestamp::now())
        .unwrap();
    assert!(library.card_schedule(plain.block, 0).is_none());
    assert!(!library.card_suspended(plain.block));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (_writer, after_delete) = start(path).wait().unwrap();
    assert!(after_delete.card_schedules.is_empty());
    assert!(after_delete.card_suspended.is_empty());
}

/// Boxes, blocks, and strokes, as a reopened canvas compares them.
fn canvas_of(document: &Document) -> (Vec<TextBox>, Vec<Block>, Vec<Stroke>) {
    (
        document.boxes().cloned().collect(),
        blocks_of(document),
        strokes_of(document),
    )
}

#[test]
fn a_canvas_whose_box_was_removed_comes_back_with_its_ink_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Canvas, Timestamp::now());
    let add_box = |library: &mut Library<_>, origin, text: &str| {
        let edit = Edit::AddBox {
            origin,
            text: text.into(),
            kind: BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        };
        library
            .edit(space, Selected::Nothing, edit, Timestamp::now())
            .and_then(|after| after.text())
            .unwrap()
            .head
    };
    let kept = add_box(&mut library, [-300.0, 20.5], "stays\nhere");
    let gone = add_box(&mut library, [900.0, 4000.0], "circled");
    for (anchor, color) in [
        (
            InkAnchor::Text {
                block: gone.block,
                at: 2,
            },
            InkColor::Red,
        ),
        (
            InkAnchor::Text {
                block: kept.block,
                at: 1,
            },
            InkColor::Blue,
        ),
        (
            InkAnchor::Canvas {
                origin: [-12.0, 7.25],
            },
            InkColor::Green,
        ),
    ] {
        let edit = Edit::AddStroke {
            anchor,
            width: InkWidth::Bold,
            color,
            points: vec![[0.5, -1.0], [3.0, 2.0]],
        };
        library
            .edit(space, Selected::Nothing, edit, Timestamp::now())
            .unwrap();
    }
    let document = library.document(space).unwrap();
    let doomed = document.block(gone.block).unwrap().textbox().unwrap();
    let circle = document
        .strokes()
        .find(|s| s.color() == InkColor::Red)
        .unwrap()
        .id();
    let edit = Edit::RemoveObjects {
        boxes: vec![doomed],
        strokes: vec![],
        kept: vec![StrokeOrigin {
            id: circle,
            origin: [905.5, 4010.0],
        }],
    };
    library
        .edit(space, Selected::Nothing, edit, Timestamp::now())
        .unwrap();
    assert_eq!(
        writer.flush(Duration::from_secs(2)),
        Ok(()),
        "the box, its block, and the pinned stroke commit together"
    );
    let written = canvas_of(library.document(space).unwrap());
    drop((library, writer));

    assert_eq!(
        (written.0.len(), written.1.len(), written.2.len()),
        (1, 2, 3),
        "one box of two blocks and all three strokes"
    );
    assert_eq!(
        written
            .2
            .iter()
            .find(|s| s.id() == circle)
            .unwrap()
            .anchor(),
        InkAnchor::Canvas {
            origin: [905.5, 4010.0]
        },
        "the circle is pinned"
    );
    let (writer, reopened) = start(path).wait().unwrap();
    assert_eq!(
        reopened.open_document.as_ref().map(canvas_of),
        Some(written.clone()),
        "the open canvas is in the startup snapshot"
    );
    let loaded = block_on(writer.load_document(space, Layout::Canvas)).unwrap();
    assert_eq!(
        canvas_of(&loaded),
        written,
        "load_document reads the same canvas"
    );
}

#[test]
fn captures_and_what_was_done_with_them_come_back_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let t = Timestamp::from_millis;
    let mut library = Library::open(snapshot, writer.clone(), t(0));
    let notes = library.create_space(Layout::Pages, t(1_000));
    let board = library.create_space(Layout::Canvas, t(2_000));
    library
        .edit(
            board,
            Selected::Nothing,
            Edit::AddBox {
                origin: [40.0, -10.0],
                text: "already here".into(),
                kind: BlockKind::Paragraph,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            t(3_000),
        )
        .unwrap();
    library.set_capture_draft("half typed");
    library.close_space();
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    // A new session with no Space open, so neither target's document is in
    // memory.
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), t(4_000));
    let texts = [
        "keep me",
        "to the notes\nin two lines",
        "to the board",
        "a task",
        "gone",
    ];
    for (text, now) in texts
        .into_iter()
        .zip([10_000, 11_000, 12_000, 13_000, 14_000])
    {
        assert_eq!(
            library.capture(text, CaptureFrom::Draft, t(now)),
            Captured::Saved
        );
    }
    let first_of = |library: &Library<_>, text: &str| {
        library
            .document(SpaceId::INBOX)
            .unwrap()
            .iter()
            .find(|(block, _)| block.text() == text)
            .map(|(block, _)| block.id())
            .unwrap()
    };
    let gone = first_of(&library, "gone");
    library
        .edit(
            SpaceId::INBOX,
            Selected::Nothing,
            Edit::AddStroke {
                anchor: InkAnchor::Text { block: gone, at: 2 },
                width: InkWidth::Fine,
                color: InkColor::Red,
                points: vec![[1.0, 2.0], [3.0, 4.0]],
            },
            t(15_000),
        )
        .unwrap();
    for (text, space, layout) in [
        ("in two lines", notes, Layout::Pages),
        ("to the board", board, Layout::Canvas),
    ] {
        let block = first_of(&library, text);
        assert_eq!(
            library.move_capture(block, space, t(16_000)),
            Err(MoveError::NeedsDocument(space)),
            "{text}: the target loads first"
        );
        let document = block_on(writer.load_document(space, layout)).unwrap();
        library.attach_document(document, t(16_000));
        assert_eq!(
            library.move_capture(block, space, t(17_000)),
            Ok(()),
            "{text}"
        );
    }
    let task = library
        .capture_to_task(first_of(&library, "a task"), t(18_000))
        .unwrap()
        .task();
    assert!(library.delete_capture(gone, t(19_000)));
    assert_eq!(
        writer.flush(Duration::from_secs(2)),
        Ok(()),
        "every batch commits, the one that moves ink off a removed block too"
    );
    let memory = |space| {
        let document = library.document(space).unwrap();
        (canvas_of(document), document.captures())
    };
    let (inbox, pages, canvas) = (memory(SpaceId::INBOX), memory(notes), memory(board));
    drop((library, writer));

    let lines = |(_, blocks, _): &(Vec<TextBox>, Vec<Block>, Vec<Stroke>)| -> Vec<(String, i64)> {
        blocks
            .iter()
            .map(|b| {
                (
                    b.text().to_owned(),
                    b.created_at().map_or(-1, Timestamp::as_millis),
                )
            })
            .collect()
    };
    assert_eq!(
        (lines(&inbox.0), lines(&pages.0), lines(&canvas.0)),
        (
            vec![("keep me".to_owned(), 10_000)],
            vec![
                ("to the notes".to_owned(), 11_000),
                ("in two lines".to_owned(), 11_000)
            ],
            vec![
                ("already here".to_owned(), 3_000),
                ("to the board".to_owned(), 12_000)
            ],
        ),
        "what memory holds: one capture kept, one in each target with its time, two gone"
    );
    assert_eq!(
        canvas
            .0
            .0
            .iter()
            .map(|b| (b.origin(), b.width()))
            .collect::<Vec<_>>(),
        vec![([40.0, -10.0], 320.0), ([408.0, -10.0], 320.0)],
        "the moved capture's box is 48 right of the box that was there, level with it"
    );

    let (writer, reopened) = start(path).wait().unwrap();
    let stored = |document: &Document| (canvas_of(document), document.captures());
    assert_eq!(
        reopened.inbox_document.as_ref().map(stored),
        Some(inbox),
        "the Inbox comes back field by field, the stroke on the block that stayed"
    );
    assert_eq!(
        (
            stored(&block_on(writer.load_document(notes, Layout::Pages)).unwrap()),
            stored(&block_on(writer.load_document(board, Layout::Canvas)).unwrap())
        ),
        (pages, canvas),
        "and so do both targets"
    );
    assert_eq!(
        (
            reopened.capture_draft.as_str(),
            reopened
                .tasks
                .iter()
                .map(|task| (task.id(), task.title()))
                .collect::<Vec<_>>()
        ),
        ("", vec![(task, "a task")]),
        "the first capture cleared the draft, and the task is stored"
    );
}

#[test]
fn a_canvas_view_comes_back_and_never_moves_updated_at() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Canvas, Timestamp::from_millis(1_000));
    for (x, zoom) in [(10.0, 0.5), (-2500.25, 0.125), (-2500.25, 3.0)] {
        library.set_view(space, Viewport::new([x, 77.5], zoom).unwrap());
    }
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (writer, reopened) = start(path).wait().unwrap();
    let view = reopened.open_document.as_ref().and_then(Document::view);
    assert_eq!(
        view.map(|v| (v.corner(), v.zoom())),
        Some(([-2500.25, 77.5], 3.0)),
        "the startup snapshot has the last view"
    );
    assert_eq!(
        reopened
            .spaces
            .iter()
            .find(|s| s.id() == space)
            .map(Space::updated_at),
        Some(Timestamp::from_millis(1_000)),
        "viewing left updated_at at creation"
    );
    let loaded = block_on(writer.load_document(space, Layout::Canvas)).unwrap();
    assert_eq!(loaded.view(), view, "load_document reads the same view");
}

#[test]
fn list_depth_quotes_and_links_come_back_and_a_bad_row_is_corrupt() {
    use flumen_model::{LinkTarget, WebUrl};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let start_point = library.document(pages).unwrap().start().unwrap();
    let edit = |library: &mut Library<flumen_store::Writer>, at: Point, edit: Edit| {
        library.edit(pages, Selection::caret(at).into(), edit, Timestamp::now())
    };
    let range = |library: &Library<flumen_store::Writer>, a: Point, b: Point| {
        library.document(pages).unwrap().range(a, b).unwrap()
    };
    let r = range(&library, start_point, start_point);
    edit(
        &mut library,
        start_point,
        Edit::Insert {
            range: r,
            text: "one\ntwo see docs\nwise words".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
    );
    let ids: Vec<_> = library
        .document(pages)
        .unwrap()
        .iter()
        .map(|(b, _)| b.id())
        .collect();
    let at = |n: usize, offset: u32| Point {
        block: ids[n],
        offset,
    };
    let r = range(&library, at(0, 0), at(1, 0));
    edit(
        &mut library,
        at(0, 0),
        Edit::SetKind {
            range: r,
            kind: BlockKind::Bulleted,
        },
    );
    let r = range(&library, at(1, 0), at(1, 0));
    edit(
        &mut library,
        at(1, 0),
        Edit::Indent {
            range: r,
            out: false,
        },
    );
    let r = range(&library, at(1, 8), at(1, 12));
    let url = LinkTarget::Web(WebUrl::parse("https://x.test/a?b=c").unwrap());
    edit(
        &mut library,
        at(1, 8),
        Edit::SetLink {
            range: r,
            link: Some(url),
        },
    );
    let r = range(&library, at(2, 0), at(2, 0));
    edit(
        &mut library,
        at(2, 0),
        Edit::SetKind {
            range: r,
            kind: BlockKind::Quote,
        },
    );
    writer.flush(Duration::from_secs(2)).unwrap();
    let written = blocks_of(library.document(pages).unwrap());
    assert_eq!(
        written
            .iter()
            .map(|b| (b.kind(), b.depth(), b.marks().links().len()))
            .collect::<Vec<_>>(),
        vec![
            (BlockKind::Bulleted, 0, 0),
            (BlockKind::Bulleted, 1, 1),
            (BlockKind::Quote, 0, 0)
        ]
    );
    drop((library, writer));

    let (writer, _) = start(path.clone()).wait().unwrap();
    let loaded = block_on(writer.load_document(pages, Layout::Pages)).unwrap();
    assert_eq!(
        blocks_of(&loaded),
        written,
        "depth, the link, and the quote"
    );
    drop(writer);
    let conn = Connection::open(&path).unwrap();
    let marks: String = conn
        .query_row(
            "SELECT marks FROM block WHERE id = ?1",
            [ids[1].to_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(marks, "l8-12:https://x.test/a?b=c", "readable in the shell");
    drop(conn);

    let (one, three) = (ids[0].to_bytes(), ids[2].to_bytes());
    let cases = [
        (
            "INSERT INTO block_depth (block, depth) VALUES (?1, 1)",
            three,
            format!("block {}: depth 1 on a Quote", ids[2]),
        ),
        (
            "INSERT INTO block_quote (block) VALUES (?1)",
            one,
            format!("block {}: a quote row on a Bulleted", ids[0]),
        ),
        (
            "UPDATE block SET marks = 'l0-3:ftp://x.test' WHERE id = ?1",
            one,
            format!("block {}: marks \"l0-3:ftp://x.test\" don't parse", ids[0]),
        ),
    ];
    for (damage, id, reason) in cases {
        let conn = Connection::open(&path).unwrap();
        conn.execute("SAVEPOINT damage", []).unwrap();
        conn.execute(damage, [id]).unwrap();
        conn.execute("RELEASE damage", []).unwrap();
        drop(conn);
        assert_eq!(
            start_and_load_open_note(path.clone()),
            Err(OpenError::Corrupt { reason }),
            "{damage}, loaded as the open note"
        );
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "DELETE FROM block_depth WHERE depth = 1 AND block NOT IN (SELECT id FROM block WHERE kind = 'bullet');
             DELETE FROM block_quote WHERE block IN (SELECT id FROM block WHERE kind = 'bullet');
             UPDATE block SET marks = '' WHERE marks LIKE '%ftp%';",
        )
        .unwrap();
    }
}

#[test]
fn a_divider_comes_back_and_a_divider_row_on_another_kind_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let first = library.document(pages).unwrap().start().unwrap();
    let range = |library: &Library<flumen_store::Writer>, a: Point, b: Point| {
        library.document(pages).unwrap().range(a, b).unwrap()
    };
    let r = range(&library, first, first);
    let edit = Edit::Insert {
        range: r,
        text: "x\n---".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    };
    library.edit(
        pages,
        Selection::caret(first).into(),
        edit,
        Timestamp::now(),
    );
    let ids: Vec<_> = library
        .document(pages)
        .unwrap()
        .iter()
        .map(|(b, _)| b.id())
        .collect();
    let end = Point {
        block: ids[1],
        offset: 3,
    };
    let r = range(&library, end, end);
    let edit = Edit::Break { range: r };
    library.edit(pages, Selection::caret(end).into(), edit, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    let written = blocks_of(library.document(pages).unwrap());
    assert_eq!(
        written.iter().map(|b| b.kind()).collect::<Vec<_>>(),
        vec![
            BlockKind::Paragraph,
            BlockKind::Divider,
            BlockKind::Paragraph
        ]
    );
    drop((library, writer));
    let (writer, _) = start(path.clone()).wait().unwrap();
    let loaded = block_on(writer.load_document(pages, Layout::Pages)).unwrap();
    assert_eq!(blocks_of(&loaded), written, "the divider");
    drop(writer);

    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE block SET kind = 'h1' WHERE id = ?1",
        [ids[1].to_bytes()],
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        start_and_load_open_note(path.clone()),
        Err(OpenError::Corrupt {
            reason: format!("block {}: a divider row on a Heading(One)", ids[1])
        }),
        "read at startup as the open note"
    );
}

#[test]
fn a_callout_comes_back_with_its_look_name_and_fold_and_a_bad_row_is_corrupt() {
    use flumen_model::{Callout, CalloutLook};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let first = library.document(pages).unwrap().start().unwrap();
    let range = |library: &Library<flumen_store::Writer>, a: Point, b: Point| {
        library.document(pages).unwrap().range(a, b).unwrap()
    };
    let r = range(&library, first, first);
    let edit = Edit::Insert {
        range: r,
        text: "Title\nBody".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    };
    library.edit(
        pages,
        Selection::caret(first).into(),
        edit,
        Timestamp::now(),
    );
    let ids: Vec<_> = library
        .document(pages)
        .unwrap()
        .iter()
        .map(|(b, _)| b.id())
        .collect();
    let end = Point {
        block: ids[1],
        offset: 4,
    };
    let r = range(&library, first, end);
    let kind = BlockKind::Callout(Callout::of_type("success", false));
    let edit = Edit::SetKind { range: r, kind };
    library.edit(
        pages,
        Selection::caret(first).into(),
        edit,
        Timestamp::now(),
    );
    let edit = Edit::ToggleFold { block: ids[0] };
    library.edit(
        pages,
        Selection::caret(first).into(),
        edit,
        Timestamp::now(),
    );
    writer.flush(Duration::from_secs(2)).unwrap();
    let written = blocks_of(library.document(pages).unwrap());
    assert_eq!(written.len(), 1, "the lines join one callout");
    assert_eq!(written[0].text(), "Title\nBody");
    let callout = written[0].kind().callout().unwrap();
    assert_eq!(
        (callout.look, callout.folded, callout.type_name()),
        (CalloutLook::Tip, true, "success")
    );
    drop((library, writer));
    let (writer, _) = start(path.clone()).wait().unwrap();
    let loaded = block_on(writer.load_document(pages, Layout::Pages)).unwrap();
    assert_eq!(blocks_of(&loaded), written, "the callout");
    drop(writer);

    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE block SET kind = 'h1' WHERE id = ?1",
        [ids[0].to_bytes()],
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        start_and_load_open_note(path.clone()),
        Err(OpenError::Corrupt {
            reason: format!("block {}: a callout row on a Heading(One)", ids[0])
        }),
        "read at startup as the open note"
    );
}

#[test]
fn note_cards_and_link_cards_come_back_count_as_links_and_a_card_row_on_another_kind_is_corrupt() {
    use flumen_model::{NewCard, StoredNoteLink, WebUrl};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let plan = library.create_named_page("Plan", Timestamp::now()).unwrap();
    let board = library.create_space(Layout::Canvas, Timestamp::now());
    let cards = [
        NewCard::Note {
            target: plan,
            title: String::new(),
        },
        NewCard::Link {
            title: "Docs".into(),
            url: WebUrl::parse("https://example.com/docs").unwrap(),
        },
    ];
    for (n, card) in cards.into_iter().enumerate() {
        let made = library.edit(
            board,
            Selected::Nothing,
            Edit::AddCard {
                card,
                origin: [0., n as f32 * 200.],
                width: 280.,
                height: Some(120.),
                from: None,
            },
            Timestamp::now(),
        );
        assert!(made.is_some(), "card {n} is made");
    }
    // A card can't show its own note, and a note that isn't there is none.
    let nowhere = SpaceId::from_bytes(&[7u8; 16]).unwrap();
    for target in [board, nowhere] {
        let own = Edit::AddCard {
            card: NewCard::Note {
                target,
                title: String::new(),
            },
            origin: [400., 0.],
            width: 280.,
            height: None,
            from: None,
        };
        let refused = library.edit(board, Selected::Nothing, own, Timestamp::now());
        assert!(refused.is_none(), "a card to {target} is refused");
    }
    library.open_space(plan, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    let written = blocks_of(library.document(board).unwrap());
    assert_eq!(
        written.iter().map(|b| b.kind()).collect::<Vec<_>>(),
        vec![BlockKind::NoteCard { target: plan }, BlockKind::LinkCard]
    );
    assert_eq!(written[0].card_title(), Some("Plan"));
    assert_eq!(written[1].text(), "Docs");
    assert_eq!(written[1].url(), Some("https://example.com/docs"));
    let ids: Vec<_> = written.iter().map(Block::id).collect();
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    let rows: i64 = conn
        .query_row(
            "SELECT count(*) FROM note_link WHERE target = ?1 AND block = ?2",
            [plan.to_bytes(), ids[0].to_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "a note card counts as a link");
    drop(conn);

    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    assert_eq!(
        snapshot.note_links,
        vec![StoredNoteLink {
            target: plan,
            space: board,
            block: ids[0],
            line: String::new(),
        }]
    );
    let loaded = block_on(writer.load_document(board, Layout::Canvas)).unwrap();
    assert_eq!(blocks_of(&loaded), written, "both cards");
    let library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let from: Vec<SpaceId> = library.linked_from(plan).iter().map(|l| l.space).collect();
    assert_eq!(
        from,
        vec![board],
        "Linked from counts the card before its note loads"
    );
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE block SET kind = 'h1' WHERE id = ?1",
        [ids[1].to_bytes()],
    )
    .unwrap();
    drop(conn);
    let (writer, _) = start(path.clone()).wait().unwrap();
    assert_eq!(
        block_on(writer.load_document(board, Layout::Canvas)).map(|_| ()),
        Err(LoadError::Corrupt {
            reason: format!("block {}: a card row on a Heading(One)", ids[1])
        })
    );
}

#[test]
fn a_note_link_comes_back_counts_in_linked_from_and_a_bad_token_is_corrupt() {
    use flumen_model::{LinkTarget, StoredNoteLink};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let plan = library.create_named_page("Plan", Timestamp::now()).unwrap();
    let source = library.create_space(Layout::Pages, Timestamp::now());
    let start_point = library.document(source).unwrap().start().unwrap();
    let range = library
        .document(source)
        .unwrap()
        .range(start_point, start_point)
        .unwrap();
    library.edit(
        source,
        Selection::caret(start_point).into(),
        Edit::InsertLink {
            range,
            text: "Plan".into(),
            link: LinkTarget::Note(plan),
        },
        Timestamp::now(),
    );
    // Somewhere else, so the note isn't the open one and loads on demand.
    library.open_space(plan, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    let block = library
        .document(source)
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .0
        .id();
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    let marks: String = conn
        .query_row(
            "SELECT marks FROM block WHERE id = ?1",
            [block.to_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    let hex: String = plan.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(marks, format!("n0-4:{hex}"), "readable in the shell");
    let rows: i64 = conn
        .query_row(
            "SELECT count(*) FROM note_link WHERE target = ?1",
            [plan.to_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "the index holds the link");
    drop(conn);

    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    assert_eq!(
        snapshot.note_links,
        vec![StoredNoteLink {
            target: plan,
            space: source,
            block,
            line: "Plan".into(),
        }]
    );
    let loaded = block_on(writer.load_document(source, Layout::Pages)).unwrap();
    let links = loaded.iter().next().unwrap().0.marks().links().to_vec();
    assert_eq!(links[0].target, LinkTarget::Note(plan));

    // Taking the link off takes its row out of the index.
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    library.attach_document(loaded, Timestamp::now());
    let range = library
        .document(source)
        .unwrap()
        .range(Point { block, offset: 0 }, Point { block, offset: 4 })
        .unwrap();
    library.edit(
        source,
        Selection::caret(Point { block, offset: 0 }).into(),
        Edit::SetLink { range, link: None },
        Timestamp::now(),
    );
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let conn = Connection::open(&path).unwrap();
    let rows: i64 = conn
        .query_row("SELECT count(*) FROM note_link", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    drop(conn);

    // A note token that isn't 32 lowercase hex digits doesn't parse, and
    // neither does a web address in one, so the note reads as damaged.
    for bad in [
        "n0-4:not-an-id",
        "n0-4:https://x.test",
        "l0-4:0123456789abcdef0123456789abcdef",
    ] {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE block SET marks = ?1 WHERE id = ?2",
            rusqlite::params![bad, block.to_bytes()],
        )
        .unwrap();
        drop(conn);
        let (writer, _) = start(path.clone()).wait().unwrap();
        assert_eq!(
            block_on(writer.load_document(source, Layout::Pages)).map(|_| ()),
            Err(LoadError::Corrupt {
                reason: format!("block {block}: marks {bad:?} don't parse"),
            }),
            "{bad}"
        );
        drop(writer);
    }
}

#[test]
fn a_table_comes_back_with_its_columns_and_a_bad_row_is_corrupt() {
    use flumen_model::{ColAlign, Table, TableOp};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let pages = library.create_space(Layout::Pages, Timestamp::now());
    let first = library.document(pages).unwrap().start().unwrap();
    let r = library
        .document(pages)
        .unwrap()
        .range(first, first)
        .unwrap();
    let edit = Edit::Insert {
        range: r,
        text: "a\tb\nc\td".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    };
    library.edit(
        pages,
        Selection::caret(first).into(),
        edit,
        Timestamp::now(),
    );
    let id = library
        .document(pages)
        .unwrap()
        .iter()
        .next()
        .unwrap()
        .0
        .id();
    let at = flumen_model::Point {
        block: id,
        offset: 2,
    };
    let edit = Edit::Table {
        at,
        op: TableOp::StepAlign,
    };
    library.edit(pages, Selection::caret(at).into(), edit, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    let written = blocks_of(library.document(pages).unwrap());
    assert_eq!(written.len(), 1, "one table");
    assert_eq!(written[0].text(), "a\tb\nc\td");
    let table = written[0].kind().table().unwrap();
    assert_eq!(
        (table.cols(), table.header, table.align(1)),
        (2, true, ColAlign::Center)
    );
    drop((library, writer));
    let (writer, _) = start(path.clone()).wait().unwrap();
    let loaded = block_on(writer.load_document(pages, Layout::Pages)).unwrap();
    assert_eq!(blocks_of(&loaded), written, "the table");
    drop(writer);
    assert_eq!(Table::from_stored(2, true, "-c"), Some(table));

    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE block SET kind = 'h2' WHERE id = ?1",
        [id.to_bytes()],
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        start_and_load_open_note(path.clone()),
        Err(OpenError::Corrupt {
            reason: format!("block {id}: a table row on a Heading(Two)")
        }),
        "read at startup as the open note"
    );
}

#[test]
fn a_table_a_callout_a_note_card_and_a_link_card_in_one_note_all_come_back() {
    use flumen_model::{Callout, CalloutLook, NewCard, Table, WebUrl};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let plan = library.create_named_page("Plan", Timestamp::now()).unwrap();
    let board = library.create_space(Layout::Canvas, Timestamp::now());
    let boxes = [
        (BlockKind::Table(Table::new(2, true)), "a\tb\nc\td"),
        (
            BlockKind::Callout(Callout::new(CalloutLook::Tip)),
            "Mind\nthe gap",
        ),
    ];
    for (n, (kind, text)) in boxes.into_iter().enumerate() {
        let edit = Edit::AddBox {
            origin: [600., n as f32 * 200.],
            text: text.into(),
            kind,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        };
        assert!(
            library
                .edit(board, Selected::Nothing, edit, Timestamp::now())
                .is_some()
        );
    }
    let cards = [
        NewCard::Note {
            target: plan,
            title: String::new(),
        },
        NewCard::Link {
            title: "Docs".into(),
            url: WebUrl::parse("https://example.com/docs").unwrap(),
        },
    ];
    for (n, card) in cards.into_iter().enumerate() {
        let edit = Edit::AddCard {
            card,
            origin: [0., n as f32 * 200.],
            width: 280.,
            height: None,
            from: None,
        };
        assert!(
            library
                .edit(board, Selected::Nothing, edit, Timestamp::now())
                .is_some()
        );
    }
    library.open_space(board, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    let written = blocks_of(library.document(board).unwrap());
    let mut kinds: Vec<&str> = written
        .iter()
        .map(|b| match b.kind() {
            BlockKind::Table(_) => "table",
            BlockKind::Callout(_) => "callout",
            BlockKind::NoteCard { .. } => "note card",
            BlockKind::LinkCard => "link card",
            _ => "other",
        })
        .collect();
    kinds.sort();
    assert_eq!(kinds, vec!["callout", "link card", "note card", "table"]);
    drop((library, writer));
    let (writer, _) = start(path.clone()).wait().unwrap();
    let loaded = block_on(writer.load_document(board, Layout::Canvas)).unwrap();
    assert_eq!(
        blocks_of(&loaded),
        written,
        "every kind loads as it was written"
    );
}
