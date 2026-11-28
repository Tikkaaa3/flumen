//! Box backgrounds, gradients, the look of a box's text, and frames
//! through the real file: saved, loaded again, and taken away again.

use std::time::Duration;

use flumen_model::{
    BoxFill, BoxFillChange, BoxLookChange, BoxText, Edit, Fill, Gradient, GradientDir, InkAnchor,
    InkColor, InsertBy, Layout, Library, Look, LookChange, MarkSet, NewShape, ObjectIds, Selected,
    ShapeId, ShapeKind, SpaceId, TagColor, TextAlign, TextSize, Timestamp, Tint,
};
use rusqlite::Connection;

const SAVE: Duration = Duration::from_secs(5);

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

fn add_shape(
    library: &mut Library<crate::Writer>,
    space: SpaceId,
    kind: ShapeKind,
    title: &str,
) -> ShapeId {
    let edit = Edit::AddShape(NewShape {
        kind,
        anchor: InkAnchor::Canvas { origin: [0., 0.] },
        at: [10., 20.],
        size: [300., 200.],
        angle: 0.,
        look: Look::frame(),
        title: title.into(),
    });
    let Some(Selected::Objects { shapes, .. }) =
        library.edit(space, Selected::Nothing, edit, Timestamp::now())
    else {
        panic!("the shape is added");
    };
    shapes.into_iter().next().unwrap()
}

#[test]
fn a_background_a_gradient_and_a_frame_come_back_as_they_were_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Canvas, Timestamp::now());
    let now = Timestamp::now();
    for x in [0., 500.] {
        let edit = Edit::AddBox {
            origin: [x, 40.],
            text: "box".into(),
            kind: flumen_model::BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        };
        library.edit(space, Selected::Nothing, edit, now).unwrap();
    }
    let mut boxes: Vec<_> = library.document(space).unwrap().boxes().collect();
    boxes.sort_by_key(|textbox| textbox.seq());
    let (a, b) = (boxes[0].id(), boxes[1].id());
    let teal = Tint::Tag(TagColor::Teal);
    let pink = Tint::Tag(TagColor::Pink);
    for (boxes, change) in [
        (vec![a, b], BoxFillChange::Color(Some(teal))),
        (vec![a], BoxFillChange::Gradient(Some(GradientDir::UpRight))),
        (vec![a], BoxFillChange::To(pink)),
    ] {
        let edit = Edit::SetBoxFill { boxes, change };
        library.edit(space, Selected::Nothing, edit, now).unwrap();
    }
    for change in [
        BoxLookChange::TextColor(pink),
        BoxLookChange::TextSize(TextSize::Huge),
        BoxLookChange::TextAlign(TextAlign::Right),
        BoxLookChange::Frame(flumen_model::BoxFrame::Plain),
    ] {
        let edit = Edit::SetBoxLook {
            boxes: vec![a],
            change,
        };
        library.edit(space, Selected::Nothing, edit, now).unwrap();
    }
    let edit = Edit::ResizeBox {
        id: a,
        width: 300.,
        height: Some(Some(144.5)),
    };
    library.edit(space, Selected::Nothing, edit, now).unwrap();

    let frame = add_shape(&mut library, space, ShapeKind::Frame, "Plan");
    let rect = add_shape(&mut library, space, ShapeKind::Rectangle, "");
    let custom = InkColor::Custom([20, 120, 220]);
    let objects = ObjectIds {
        shapes: vec![rect],
        ..ObjectIds::default()
    };
    for change in [
        LookChange::Fill(Fill::Solid),
        LookChange::Gradient(Some(GradientDir::DownRight)),
        LookChange::GradientTo(custom),
    ] {
        let edit = Edit::SetLook {
            objects: objects.clone(),
            change,
        };
        library.edit(space, Selected::Nothing, edit, now).unwrap();
    }
    writer.flush(SAVE).unwrap();
    drop((library, writer));

    let document = reopen(&path, space);
    assert_eq!(
        document.textbox(a).unwrap().fill(),
        Some(BoxFill {
            color: teal,
            gradient: Some((pink, GradientDir::UpRight)),
        })
    );
    assert_eq!(
        document.textbox(b).unwrap().fill(),
        Some(BoxFill::solid(teal))
    );
    assert_eq!(
        document.textbox(a).unwrap().text(),
        BoxText {
            color: pink,
            size: TextSize::Huge,
            align: TextAlign::Right,
        }
    );
    assert_eq!(document.textbox(b).unwrap().text(), BoxText::default());
    assert_eq!(
        [a, b].map(|id| document.textbox(id).unwrap().frame()),
        [flumen_model::BoxFrame::Plain, flumen_model::BoxFrame::Card],
        "a box is a card until it is set plain"
    );
    assert_eq!(
        [a, b].map(|id| document.textbox(id).unwrap().min_height()),
        [Some(144.5), None],
        "a least height is kept, and a box has none until one is set"
    );
    let framed = document.shape(frame).unwrap();
    assert_eq!((framed.kind(), framed.title()), (ShapeKind::Frame, "Plan"));
    let look = document.shape(rect).unwrap().look();
    assert_eq!(
        look.gradient,
        Some(Gradient {
            to: custom,
            dir: GradientDir::DownRight,
        })
    );
    assert_eq!(document.shape(rect).unwrap().title(), "");

    // Taking the background away removes its row.
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    library.attach_document(document, Timestamp::now());
    let edit = Edit::SetBoxFill {
        boxes: vec![a],
        change: BoxFillChange::Color(None),
    };
    library
        .edit(space, Selected::Nothing, edit, Timestamp::now())
        .unwrap();
    writer.flush(SAVE).unwrap();
    drop((library, writer));
    let rows: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM textbox_fill", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1, "only the second box keeps a background");
}

#[test]
fn a_damaged_gradient_or_frame_row_leaves_the_rest_of_the_note() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Canvas, Timestamp::now());
    let frame = add_shape(&mut library, space, ShapeKind::Frame, "Plan");
    let rect = add_shape(&mut library, space, ShapeKind::Rectangle, "");
    writer.flush(SAVE).unwrap();
    drop((library, writer));
    // A colour the app doesn't know drops only that one shape.
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE shape SET gradient = 'down', gradient_to = 'no-such' WHERE kind = 'rectangle'",
            [],
        )
        .unwrap();
    let document = reopen(&path, space);
    assert!(document.shape(rect).is_none());
    assert_eq!(document.shape(frame).unwrap().title(), "Plan");
}
