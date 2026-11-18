//! Connections and borders through the real file: saved, loaded again, and
//! what a damaged row costs.

use std::time::Duration;

use focus_model::{
    BoxSide, ConnectionChange, Edit, Head, InsertBy, Layout, Library, MarkSet, Selected, SpaceId,
    TagColor, Timestamp, Tint,
};
use rusqlite::{Connection, params};

const SAVE: Duration = Duration::from_secs(5);

fn add_box(library: &mut Library<crate::Writer>, space: SpaceId, x: f32, text: &str) {
    let edit = Edit::AddBox {
        origin: [x, 40.],
        text: text.into(),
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
fn reopen(path: &std::path::Path, space: SpaceId) -> focus_model::Document {
    let (writer, _) = crate::start(path.to_owned()).wait().unwrap();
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

#[test]
fn a_connection_and_a_border_come_back_as_they_were_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let space = seeded(&path);

    let document = reopen(&path, space);
    let [connection] = &document.connections().collect::<Vec<_>>()[..] else {
        panic!("one connection comes back");
    };
    let (from, to) = (connection.from(), connection.to());
    assert_eq!((from.side, from.head), (BoxSide::Bottom, Head::Arrow));
    assert_eq!((to.side, to.head), (BoxSide::Top, Head::Arrow));
    assert_eq!(connection.tint(), Tint::Tag(TagColor::Purple));
    assert_eq!(connection.label(), "depends on");
    let border = document.textbox(from.textbox).unwrap().border();
    assert_eq!(border, Some(Tint::Tag(TagColor::Green)));
    assert_eq!(document.textbox(to.textbox).unwrap().border(), None);
}

#[test]
fn a_stored_connection_naming_a_missing_box_is_dropped_and_the_note_still_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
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
    let path = dir.path().join("focus.db");
    let space = seeded(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute("UPDATE connection SET line = 'squiggle'", [])
        .unwrap();
    drop(conn);

    let document = reopen(&path, space);
    assert_eq!(document.connections().len(), 0);
    assert_eq!(document.boxes().len(), 2, "the note opens without it");
}
