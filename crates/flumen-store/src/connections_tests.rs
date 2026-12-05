//! Connections and borders through the real file: saved, loaded again, and
//! what a damaged row costs.

use std::time::Duration;

use flumen_model::{
    BoxSide, ConnectionChange, Dash, Edit, End, EndAt, Fill, Head, InkAnchor, InkColor, InkWidth,
    InsertBy, Layout, Library, LineStyle, Look, MarkSet, NewLine, NewShape, ObjectIds, PenKind,
    Rough, Selected, ShapeKind, SpaceId, StrokeLook, TagColor, Timestamp, Tint,
};
use rusqlite::{Connection, params};

const SAVE: Duration = Duration::from_secs(5);

fn add_box(library: &mut Library<crate::Writer>, space: SpaceId, x: f32, text: &str) {
    let edit = Edit::AddBox {
        origin: [x, 40.],
        text: text.into(),
        kind: flumen_model::BlockKind::Paragraph,
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    };
    library
        .edit(space, Selected::Nothing, edit, Timestamp::now())
        .expect("the box is added");
}

/// A note space of two boxes joined by one connection with every setting
/// changed, and a border on the first box, in a file that is closed again.
fn seeded(path: &std::path::Path) -> SpaceId {
    let (writer, snapshot) = crate::start(path.to_owned()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Canvas, Timestamp::now());
    add_box(&mut library, space, 0., "one");
    add_box(&mut library, space, 500., "two");
    let mut boxes: Vec<_> = library.document(space).unwrap().boxes().collect();
    boxes.sort_by_key(|textbox| textbox.seq());
    let (a, b) = (boxes[0].id(), boxes[1].id());
    let now = Timestamp::now();
    let edit = Edit::AddConnection {
        from: (a, BoxSide::Bottom),
        to: (b, BoxSide::Top),
    };
    let Some(Selected::Connection(id)) = library.edit(space, Selected::Nothing, edit, now) else {
        panic!("the connection is added");
    };
    for change in [
        ConnectionChange::Tint(Tint::Tag(TagColor::Purple)),
        ConnectionChange::Heads {
            from: Head::Arrow,
            to: Head::Arrow,
        },
        ConnectionChange::Label("depends on".into()),
    ] {
        let edit = Edit::ChangeConnection { id, change };
        library.edit(space, Selected::Connection(id), edit, now);
    }
    let border = Some(Tint::Tag(TagColor::Green));
    library.edit(
        space,
        Selected::Nothing,
        Edit::SetBorder { id: a, border },
        now,
    );
    writer.flush(SAVE).unwrap();
    space
}

/// Polls the load on this thread until the writer answers.
fn load_note(writer: &crate::Writer, space: SpaceId) -> flumen_model::Document {
    let load = writer.load_document(space, Layout::Canvas);
    let mut load = std::pin::pin!(load);
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    loop {
        if let std::task::Poll::Ready(document) = load.as_mut().poll(&mut cx) {
            return document.expect("the note loads");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn reopen(path: &std::path::Path, space: SpaceId) -> flumen_model::Document {
    let (writer, _) = crate::start(path.to_owned()).wait().unwrap();
    load_note(&writer, space)
}

#[test]
fn a_connection_and_a_border_come_back_as_they_were_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let space = seeded(&path);

    let document = reopen(&path, space);
    let [connection] = &document.connections().collect::<Vec<_>>()[..] else {
        panic!("one connection comes back");
    };
    let (from, to) = (connection.from(), connection.to());
    assert_eq!(
        (from.side(), from.head),
        (Some(BoxSide::Bottom), Head::Arrow)
    );
    assert_eq!((to.side(), to.head), (Some(BoxSide::Top), Head::Arrow));
    assert_eq!(connection.tint(), Tint::Tag(TagColor::Purple));
    assert_eq!(connection.label(), "depends on");
    let border = document.textbox(from.textbox().unwrap()).unwrap().border();
    assert_eq!(border, Some(Tint::Tag(TagColor::Green)));
    assert_eq!(
        document.textbox(to.textbox().unwrap()).unwrap().border(),
        None
    );
}

#[test]
fn an_exact_border_comes_back_exactly_and_keeps_the_nearest_palette_colour_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let space = seeded(&path);
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    library.attach_document(load_note(&writer, space), Timestamp::now());
    let id = library
        .document(space)
        .unwrap()
        .boxes()
        .next()
        .unwrap()
        .id();
    let border = Some(Tint::Hex([0xff, 0x88, 0x00]));
    library.edit(
        space,
        Selected::Nothing,
        Edit::SetBorder { id, border },
        Timestamp::now(),
    );
    writer.flush(SAVE).unwrap();
    drop((library, writer));

    assert_eq!(reopen(&path, space).textbox(id).unwrap().border(), border);
    let (palette, exact): (Option<String>, Option<String>) = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT border, border_hex FROM textbox WHERE id = ?1",
            params![id.to_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        palette.as_deref(),
        Some("orange"),
        "what a Flumen from before shows"
    );
    assert_eq!(exact.as_deref(), Some("#ff8800"));
}

#[test]
fn a_locked_box_and_line_come_back_locked_and_unlocking_clears_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let space = seeded(&path);
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let document = load_note(&writer, space);
    library.attach_document(document, Timestamp::now());
    let note = library.document(space).unwrap();
    let line = note.connections().next().unwrap().id();
    let textbox = note.connections().next().unwrap().from().textbox().unwrap();
    let objects = ObjectIds {
        boxes: vec![textbox],
        lines: vec![line],
        ..ObjectIds::default()
    };
    let lock = |locked| Edit::LockObjects {
        objects: objects.clone(),
        locked,
    };
    library.edit(space, Selected::Nothing, lock(true), Timestamp::now());
    writer.flush(SAVE).unwrap();
    drop((library, writer));

    let document = reopen(&path, space);
    assert!(document.textbox(textbox).unwrap().locked());
    assert!(document.connection(line).unwrap().locked());
    let other = document.boxes().find(|b| b.id() != textbox).unwrap();
    assert!(!other.locked(), "only what was locked");

    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    library.attach_document(load_note(&writer, space), Timestamp::now());
    library.edit(space, Selected::Nothing, lock(false), Timestamp::now());
    writer.flush(SAVE).unwrap();
    drop((library, writer));
    let rows: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM locked", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0, "an unlocked object has no row");
    assert!(!reopen(&path, space).textbox(textbox).unwrap().locked());
}

#[test]
fn a_stored_connection_naming_a_missing_box_is_dropped_and_the_note_still_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let space = seeded(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO connection (id, space, from_box, from_side, from_head, to_box, to_side,
             to_head, color, label, line, seq)
         SELECT ?1, space, ?2, from_side, from_head, to_box, to_side, to_head, color, label, line, 9
         FROM connection",
        params![[7u8; 16], [8u8; 16]],
    )
    .unwrap();
    drop(conn);

    let document = reopen(&path, space);
    assert_eq!(document.connections().len(), 1, "the loose row is left out");
    assert_eq!(document.boxes().len(), 2);
}

#[test]
fn a_stored_connection_with_a_line_this_build_cannot_draw_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let space = seeded(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute("UPDATE connection SET line = 'squiggle'", [])
        .unwrap();
    drop(conn);

    let document = reopen(&path, space);
    assert_eq!(document.connections().len(), 0);
    assert_eq!(document.boxes().len(), 2, "the note opens without it");
}

#[test]
fn every_setting_of_a_drawing_comes_back_as_it_was_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Canvas, Timestamp::now());
    let now = Timestamp::now();
    add_box(&mut library, space, 0., "one");
    let textbox = library
        .document(space)
        .unwrap()
        .boxes()
        .next()
        .unwrap()
        .id();
    let anchor = InkAnchor::Canvas { origin: [10., 20.] };
    let custom = InkColor::Custom([0x12, 0xab, 0xef]);
    let look = Look {
        stroke: custom,
        fill: Fill::Cross,
        fill_color: InkColor::Tint(Tint::Tag(TagColor::Teal)),
        width: InkWidth::Bold,
        dash: Dash::Dashed,
        rough: Rough::Full,
        round: true,
        opacity: 55,
        gradient: None,
    };
    let shape = NewShape {
        kind: ShapeKind::Diamond,
        anchor,
        at: [1., 2.],
        size: [30., 40.],
        angle: 0.75,
        look,
        title: String::new(),
    };
    let Some(Selected::Objects { shapes, .. }) =
        library.edit(space, Selected::Nothing, Edit::AddShape(shape), now)
    else {
        panic!("the shape is added");
    };
    let shape = *shapes.iter().next().unwrap();
    let line = NewLine {
        anchor,
        from: End {
            at: EndAt::Shape {
                shape,
                side: BoxSide::Left,
            },
            head: Head::Arrow,
        },
        to: End {
            at: EndAt::Free { at: [100., -5.5] },
            head: Head::None,
        },
        line: LineStyle::Elbow,
        look: Look {
            rough: Rough::Some,
            ..look
        },
        bend: Some([12.5, -30.]),
    };
    let Some(Selected::Objects { lines, .. }) =
        library.edit(space, Selected::Nothing, Edit::AddLine(line), now)
    else {
        panic!("the line is added");
    };
    let line = *lines.iter().next().unwrap();
    let ink = Edit::AddInk {
        anchor,
        width: InkWidth::Fine,
        color: custom,
        points: vec![[0., 0.], [4., 4.], [8., 0.]],
        look: StrokeLook {
            pen: PenKind::Highlighter,
            opacity: 40,
            pace: vec![1., 0.5, 1.25],
            group: None,
        },
    };
    library.edit(space, Selected::Nothing, ink, now);
    let stroke = library
        .document(space)
        .unwrap()
        .strokes()
        .next()
        .unwrap()
        .id();
    let objects = ObjectIds {
        boxes: vec![textbox],
        strokes: vec![stroke],
        shapes: vec![shape],
        lines: vec![line],
    };
    library.edit(
        space,
        Selected::Nothing,
        Edit::GroupObjects { objects },
        now,
    );
    let group = library
        .document(space)
        .unwrap()
        .shape(shape)
        .unwrap()
        .group();
    assert!(group.is_some());
    writer.flush(SAVE).unwrap();
    drop(library);
    drop(writer);

    let document = reopen(&path, space);
    let stored = document.shape(shape).expect("the shape comes back");
    assert_eq!(stored.kind(), ShapeKind::Diamond);
    assert_eq!(
        (stored.at(), stored.size(), stored.angle()),
        ([1., 2.], [30., 40.], 0.75)
    );
    assert_eq!(stored.anchor(), anchor);
    assert_eq!(stored.look(), look);
    assert_eq!(stored.group(), group);
    let drawn = document.connection(line).expect("the line comes back");
    assert_eq!(drawn.from().shape(), Some(shape));
    assert_eq!(drawn.from().side(), Some(BoxSide::Left));
    assert_eq!(drawn.from().head, Head::Arrow);
    assert_eq!(drawn.to().at, EndAt::Free { at: [100., -5.5] });
    assert_eq!(drawn.line(), LineStyle::Elbow);
    assert_eq!(drawn.bend(), Some([12.5, -30.]));
    assert_eq!(drawn.look().stroke, custom);
    assert_eq!(drawn.look().rough, Rough::Some);
    assert_eq!(drawn.look().dash, Dash::Dashed);
    assert_eq!(drawn.look().width, InkWidth::Bold);
    assert_eq!(drawn.look().opacity, 55);
    assert_eq!(drawn.group(), group);
    let ink = document.stroke(stroke).expect("the stroke comes back");
    assert_eq!(
        (ink.pen(), ink.opacity(), ink.color()),
        (PenKind::Highlighter, 40, custom)
    );
    assert_eq!(ink.look().pace, vec![1., 0.5, 1.25]);
    assert_eq!(ink.group(), group);
    assert_eq!(document.textbox(textbox).unwrap().group(), group);
}

/// A version 14 file's connections keep their boxes, sides, arrowheads, and
/// colours through migration 16.
#[test]
fn an_old_connection_keeps_its_colour_word_through_the_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let mut conn = Connection::open(&path).unwrap();
    crate::migrate::migrate(&mut conn, &crate::migrate::MIGRATIONS[..14]).unwrap();
    let (space, a, b) = ([1u8; 16], [2u8; 16], [3u8; 16]);
    conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    conn.execute(
        "INSERT INTO space (id, layout, created_at, updated_at) VALUES (?1, 'canvas', 0, 0)",
        params![space],
    )
    .unwrap();
    for (n, id) in [(0, a), (1, b)] {
        conn.execute(
            "INSERT INTO textbox (id, space, x, y, width, seq) VALUES (?1, ?2, 0.0, 0.0, 200.0, ?3)",
            params![id, space, n],
        )
        .unwrap();
    }
    for (n, color) in [(1u8, "text"), (2, "purple")] {
        conn.execute(
            "INSERT INTO connection (id, space, from_box, from_side, from_head, to_box, to_side,
                 to_head, color, label, line, seq)
             VALUES (?1, ?2, ?3, 'right', 'none', ?4, 'left', 'arrow', ?5, 'why', 'curve', ?6)",
            params![[n; 16], space, a, b, color, i64::from(n)],
        )
        .unwrap();
    }
    crate::migrate::migrate(&mut conn, crate::migrate::MIGRATIONS).unwrap();
    let colors: Vec<String> = conn
        .prepare("SELECT color FROM connection ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(colors, ["text", "tag-purple"]);
    let (width, rough, x): (String, String, f64) = conn
        .query_row(
            "SELECT width, rough, x FROM connection ORDER BY seq LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!((width.as_str(), rough.as_str(), x), ("fine", "none", 0.0));
}
