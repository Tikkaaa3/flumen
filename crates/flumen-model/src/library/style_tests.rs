//! Box backgrounds, gradients, frames, and labels written on a shape.

use super::fixture::*;
use super::*;
use crate::connection::Tint;
use crate::edit::{LookChange, NewShape, ObjectIds, Paste, PastedBox, PastedShape};
use crate::export::json_canvas;
use crate::ink::{InkAnchor, InkColor};
use crate::shape::{Fill, Gradient, GradientDir, Look, ShapeKind};
use crate::tag::TagColor;
use crate::textbox::{BoxFill, BoxFillChange};
use crate::{InsertBy, MarkSet, ShapeId};

const NOW: Timestamp = Timestamp::from_millis(9000);
const LATER: Timestamp = Timestamp::from_millis(9400);

fn two_boxes() -> Lib {
    canvas_with(&[&[(P, "one")], &[(P, "two")]])
}

fn edit(lib: &mut Lib, edit: Edit) -> Selected {
    lib.edit(space_id(), Selected::Nothing, edit, NOW)
        .expect("the edit applies")
}

fn fill_of(lib: &Lib, n: u8) -> Option<BoxFill> {
    doc(lib).textbox(bx(n)).unwrap().fill()
}

fn set_fill(lib: &mut Lib, boxes: &[u8], change: BoxFillChange) {
    let boxes = boxes.iter().map(|n| bx(*n)).collect();
    edit(lib, Edit::SetBoxFill { boxes, change });
}

fn shape(kind: ShapeKind, at: [f32; 2], size: [f32; 2], title: &str) -> NewShape {
    NewShape {
        kind,
        anchor: InkAnchor::Canvas { origin: [0., 0.] },
        at,
        size,
        angle: 0.,
        look: match kind {
            ShapeKind::Frame => Look::frame(),
            _ => Look::default(),
        },
        title: title.into(),
    }
}

fn add(lib: &mut Lib, new: NewShape) -> ShapeId {
    let Selected::Objects { shapes, .. } = edit(lib, Edit::AddShape(new)) else {
        panic!("a new shape is picked");
    };
    shapes.into_iter().next().unwrap()
}

const TEAL: Tint = Tint::Tag(TagColor::Teal);
const PINK: Tint = Tint::Tag(TagColor::Pink);

#[test]
fn a_box_background_is_set_run_into_a_second_colour_undone_and_redone() {
    let mut lib = two_boxes();
    set_fill(&mut lib, &[1, 2], BoxFillChange::Color(Some(TEAL)));
    assert_eq!(fill_of(&lib, 1), Some(BoxFill::solid(TEAL)));
    assert_eq!(
        fill_of(&lib, 2),
        Some(BoxFill::solid(TEAL)),
        "every box named"
    );

    set_fill(
        &mut lib,
        &[1],
        BoxFillChange::Gradient(Some(GradientDir::Right)),
    );
    let gradient = fill_of(&lib, 1).unwrap().gradient.unwrap();
    assert_eq!(gradient.1, GradientDir::Right);
    assert_ne!(gradient.0, TEAL, "a new gradient runs into another colour");

    set_fill(&mut lib, &[1], BoxFillChange::To(PINK));
    assert_eq!(
        fill_of(&lib, 1).unwrap().gradient,
        Some((PINK, GradientDir::Right))
    );
    // Another colour keeps the gradient.
    set_fill(&mut lib, &[1], BoxFillChange::Color(Some(PINK)));
    assert_eq!(
        fill_of(&lib, 1),
        Some(BoxFill {
            color: PINK,
            gradient: Some((PINK, GradientDir::Right))
        })
    );

    lib.undo(space_id(), NOW);
    lib.undo(space_id(), NOW);
    let undone = fill_of(&lib, 1).unwrap();
    assert_eq!(undone.color, TEAL);
    assert_eq!(undone.gradient.map(|g| g.1), Some(GradientDir::Right));
    assert_ne!(undone.gradient.map(|g| g.0), Some(PINK));
    lib.undo(space_id(), NOW);
    assert_eq!(fill_of(&lib, 1), Some(BoxFill::solid(TEAL)));
    lib.redo(space_id(), NOW);
    assert_eq!(
        fill_of(&lib, 1).unwrap().gradient.map(|g| g.1),
        Some(GradientDir::Right)
    );

    set_fill(&mut lib, &[1], BoxFillChange::Color(None));
    assert_eq!(fill_of(&lib, 1), None);
    lib.undo(space_id(), NOW);
    assert!(fill_of(&lib, 1).is_some());
}

#[test]
fn a_box_with_no_background_takes_no_gradient() {
    let mut lib = two_boxes();
    set_fill(
        &mut lib,
        &[1],
        BoxFillChange::Gradient(Some(GradientDir::Down)),
    );
    set_fill(&mut lib, &[1], BoxFillChange::To(PINK));
    assert_eq!(fill_of(&lib, 1), None);
    let unknown = Edit::SetBoxFill {
        boxes: vec![bx(9)],
        change: BoxFillChange::Color(Some(TEAL)),
    };
    assert_eq!(lib.edit(space_id(), Selected::Nothing, unknown, NOW), None);
}

#[test]
fn a_shapes_gradient_shows_only_with_a_solid_fill_and_undoes() {
    let mut lib = two_boxes();
    let id = add(
        &mut lib,
        shape(ShapeKind::Rectangle, [0., 300.], [120., 80.], ""),
    );
    let objects = ObjectIds {
        shapes: vec![id],
        ..ObjectIds::default()
    };
    let look = |lib: &Lib| doc(lib).shape(id).unwrap().look();
    let set = |lib: &mut Lib, change| {
        edit(
            lib,
            Edit::SetLook {
                objects: objects.clone(),
                change,
            },
        );
    };
    set(&mut lib, LookChange::Gradient(Some(GradientDir::DownRight)));
    assert_eq!(
        look(&lib).gradient.map(|g| g.dir),
        Some(GradientDir::DownRight)
    );
    assert_eq!(
        look(&lib).shown_gradient(),
        None,
        "no fill shows no gradient"
    );

    set(&mut lib, LookChange::Fill(Fill::Solid));
    let blue = InkColor::Tint(Tint::Tag(TagColor::Pink));
    set(&mut lib, LookChange::GradientTo(blue));
    assert_eq!(
        look(&lib).shown_gradient(),
        Some(Gradient {
            to: blue,
            dir: GradientDir::DownRight
        })
    );

    lib.undo(space_id(), NOW);
    assert_ne!(look(&lib).gradient.map(|g| g.to), Some(blue));
    lib.redo(space_id(), NOW);
    assert_eq!(look(&lib).gradient.map(|g| g.to), Some(blue));
    set(&mut lib, LookChange::Gradient(None));
    assert_eq!(look(&lib).gradient, None);
    lib.undo(space_id(), NOW);
    assert!(look(&lib).gradient.is_some());

    // A pasted style carries the gradient.
    let other = add(
        &mut lib,
        shape(ShapeKind::Ellipse, [200., 300.], [80., 80.], ""),
    );
    let all = look(&lib);
    let objects = ObjectIds {
        shapes: vec![other],
        ..ObjectIds::default()
    };
    edit(
        &mut lib,
        Edit::SetLook {
            objects,
            change: LookChange::All(all),
        },
    );
    assert_eq!(
        doc(&lib).shape(other).unwrap().look().gradient,
        all.gradient
    );
}

#[test]
fn a_frame_keeps_a_clean_title_that_undoes_and_redoes() {
    let mut lib = two_boxes();
    let frame = add(
        &mut lib,
        shape(ShapeKind::Frame, [-40., -40.], [600., 400.], "Plan"),
    );
    assert_eq!(doc(&lib).shape(frame).unwrap().title(), "Plan");

    let title = |lib: &Lib| doc(lib).shape(frame).unwrap().title().to_owned();
    edit(
        &mut lib,
        Edit::SetFrameTitle {
            id: frame,
            title: "  Big\nplan \t".into(),
        },
    );
    assert_eq!(title(&lib), "Big plan", "one line, trimmed");
    let same = Edit::SetFrameTitle {
        id: frame,
        title: "Big plan ".into(),
    };
    assert_eq!(
        lib.edit(space_id(), Selected::Nothing, same, NOW),
        None,
        "the same title changes nothing"
    );
    lib.undo(space_id(), NOW);
    assert_eq!(title(&lib), "Plan");
    lib.redo(space_id(), NOW);
    assert_eq!(title(&lib), "Big plan");

    // Only a frame has a title.
    let rect = add(
        &mut lib,
        shape(ShapeKind::Rectangle, [0., 500.], [50., 50.], "x"),
    );
    assert_eq!(doc(&lib).shape(rect).unwrap().title(), "");
    let titled = Edit::SetFrameTitle {
        id: rect,
        title: "No".into(),
    };
    assert_eq!(lib.edit(space_id(), Selected::Nothing, titled, NOW), None);
}

#[test]
fn a_frame_goes_only_on_a_note_spaces_canvas() {
    let mut lib = lib_with(&[(P, "page")]);
    let refused = apply_at(
        &mut lib,
        caret(at(1, 0)),
        Edit::AddShape(shape(ShapeKind::Frame, [0., 0.], [100., 100.], "F")),
    );
    assert!(refused.is_none());
}

#[test]
fn a_paste_copies_a_frames_title_and_a_boxs_background_and_border() {
    let mut lib = two_boxes();
    let frame = add(
        &mut lib,
        shape(ShapeKind::Frame, [0., 0.], [300., 200.], "Copy me"),
    );
    set_fill(&mut lib, &[1], BoxFillChange::Color(Some(PINK)));
    edit(
        &mut lib,
        Edit::SetBorder {
            id: bx(1),
            border: Some(TEAL),
        },
    );
    let paste = Paste {
        boxes: vec![PastedBox {
            source: bx(1),
            origin: [500., 0.],
            group: None,
            order: 0,
        }],
        shapes: vec![PastedShape {
            source: frame,
            shape: shape(ShapeKind::Frame, [500., 0.], [300., 200.], "Copy me"),
            group: None,
            order: 1,
        }],
        ..Paste::default()
    };
    let Selected::Objects { boxes, shapes, .. } = edit(&mut lib, Edit::PasteObjects(paste)) else {
        panic!("the copies are picked");
    };
    let copy = doc(&lib).textbox(*boxes.first().unwrap()).unwrap();
    assert_eq!(copy.fill(), Some(BoxFill::solid(PINK)));
    assert_eq!(copy.border(), Some(TEAL));
    let framed = doc(&lib).shape(*shapes.first().unwrap()).unwrap();
    assert_eq!(
        (framed.kind(), framed.title()),
        (ShapeKind::Frame, "Copy me")
    );
}

fn type_label(lib: &mut Lib, shape: ShapeId, text: &str) -> Selected {
    let new = Edit::AddLabel {
        shape,
        text: text.into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Typing,
    };
    lib.edit(space_id(), Selected::Nothing, new, NOW)
        .expect("the label starts")
}

#[test]
fn a_label_typed_on_a_shape_is_grouped_with_it_and_centred_in_one_step() {
    let mut lib = two_boxes();
    let diamond = add(
        &mut lib,
        shape(ShapeKind::Diamond, [100., 400.], [200., 120.], ""),
    );
    let boxes_before = doc(&lib).boxes().count();
    let Selected::Text(caret_at) = type_label(&mut lib, diamond, "Ok?") else {
        panic!("the caret is in the label");
    };
    let label = shape_label(doc(&lib), diamond).expect("the shape has its label");
    assert_eq!(label_shape(doc(&lib), label), Some(diamond));
    assert_eq!(
        doc(&lib).block(caret_at.head.block).unwrap().textbox(),
        Some(label)
    );
    let group = doc(&lib).shape(diamond).unwrap().group();
    assert!(group.is_some());
    assert_eq!(doc(&lib).textbox(label).unwrap().group(), group);

    // The view measures the label and has it centred on the shape.
    let measure = |_: &Document, _: BoxId| [40., 20.];
    assert!(lib.centre_label(space_id(), label, &measure, LATER));
    let placed = doc(&lib).textbox(label).unwrap();
    assert_eq!(
        placed.origin(),
        [100. + (200. - 40.) / 2., 400. + (120. - 20.) / 2.]
    );
    assert_eq!(placed.width(), 42.);
    assert!(
        !lib.centre_label(space_id(), label, &measure, LATER),
        "a centred label stays"
    );

    // One undo takes back the label and its centring, and the group.
    lib.undo(space_id(), LATER);
    assert_eq!(doc(&lib).boxes().count(), boxes_before);
    assert_eq!(doc(&lib).shape(diamond).unwrap().group(), None);
    lib.redo(space_id(), LATER);
    assert_eq!(
        doc(&lib).textbox(label).unwrap().origin(),
        [180., 450.],
        "redo brings the centred label back"
    );
}

#[test]
fn a_shape_with_a_label_or_a_frame_takes_no_new_label() {
    let mut lib = two_boxes();
    let rect = add(
        &mut lib,
        shape(ShapeKind::Rectangle, [100., 400.], [200., 120.], ""),
    );
    type_label(&mut lib, rect, "A");
    let again = Edit::AddLabel {
        shape: rect,
        text: "B".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Typing,
    };
    assert_eq!(lib.edit(space_id(), Selected::Nothing, again, NOW), None);
    let frame = add(
        &mut lib,
        shape(ShapeKind::Frame, [0., 0.], [400., 300.], "F"),
    );
    let framed = Edit::AddLabel {
        shape: frame,
        text: "B".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Typing,
    };
    assert_eq!(lib.edit(space_id(), Selected::Nothing, framed, NOW), None);
    assert_eq!(
        shape_label(doc(&lib), frame),
        None,
        "a frame has a title instead"
    );
}

#[test]
fn json_canvas_writes_a_frame_as_a_group_and_a_background_as_a_nodes_colour() {
    let mut lib = two_boxes();
    let frame = add(
        &mut lib,
        shape(ShapeKind::Frame, [-20., -20.], [500., 300.], "Ideas"),
    );
    set_fill(
        &mut lib,
        &[1],
        BoxFillChange::Color(Some(Tint::Tag(TagColor::Red))),
    );
    set_fill(
        &mut lib,
        &[1],
        BoxFillChange::Gradient(Some(GradientDir::Down)),
    );
    let (json, _) = json_canvas(doc(&lib), "note", |_| None::<&str>);
    let group = format!(
        "{{\"id\":\"{}\",\"type\":\"group\",\"x\":-20,\"y\":-20,\"width\":500,\"height\":300,\"label\":\"Ideas\"}}",
        frame.to_string().replace('-', "")
    );
    let nodes = json.find("\"nodes\"").unwrap();
    let first = json[nodes..].find('{').unwrap() + nodes;
    assert!(
        json[first..].starts_with(&group),
        "the group comes first, under the rest: {json}"
    );
    let boxed = json.find("\"text\":\"one\"").unwrap();
    let line_end = json[boxed..].find(['\n']).unwrap() + boxed;
    assert!(
        json[boxed..line_end].contains("\"color\":\"1\""),
        "a gradient gives its first colour: {json}"
    );
    assert!(
        !json.contains("\"shapes\""),
        "a frame is not one of the drawn shapes"
    );
}

#[test]
fn json_canvas_writes_an_exact_border_as_its_hex() {
    let mut lib = two_boxes();
    let border = Some(Tint::Hex([0xff, 0x88, 0x00]));
    apply_at(
        &mut lib,
        Selected::Nothing,
        Edit::SetBorder { id: bx(1), border },
    );
    assert_eq!(doc(&lib).textbox(bx(1)).unwrap().border(), border);
    let (json, _) = json_canvas(doc(&lib), "note", |_| None::<&str>);
    let boxed = json.find("\"text\":\"one\"").unwrap();
    let line_end = json[boxed..].find(['\n']).unwrap() + boxed;
    assert!(
        json[boxed..line_end].contains("\"color\":\"#ff8800\""),
        "{json}"
    );
}

#[test]
fn json_canvas_writes_a_least_height_with_its_frame() {
    let mut lib = two_boxes();
    let edit = Edit::ResizeBox {
        id: bx(1),
        width: 300.,
        height: Some(Some(276.)),
    };
    apply_at(&mut lib, Selected::Nothing, edit);
    let (json, _) = json_canvas(doc(&lib), "note", |_| None::<&str>);
    let boxed = json.find("\"text\":\"one\"").unwrap();
    let line_end = json[boxed..].find(['\n']).unwrap() + boxed;
    assert!(
        json[boxed..line_end].contains("\"width\":300,\"height\":300"),
        "276 and the card's 12 above and below: {json}"
    );
}

#[test]
fn a_boxs_text_look_and_border_change_as_one_step_for_every_box_named() {
    use crate::textbox::{BoxLookChange, BoxText, TextAlign, TextSize};
    let mut lib = two_boxes();
    let look = |lib: &Lib, n: u8| doc(lib).textbox(bx(n)).unwrap().text();
    assert_eq!(
        look(&lib, 1),
        BoxText::default(),
        "a box starts as Pages text"
    );
    let set = |lib: &mut Lib, change| {
        edit(
            lib,
            Edit::SetBoxLook {
                boxes: vec![bx(1), bx(2)],
                change,
            },
        );
    };
    set(&mut lib, BoxLookChange::TextSize(TextSize::Huge));
    set(&mut lib, BoxLookChange::TextColor(PINK));
    set(&mut lib, BoxLookChange::TextAlign(TextAlign::Centre));
    set(&mut lib, BoxLookChange::Border(Some(TEAL)));
    set(&mut lib, BoxLookChange::Frame(crate::BoxFrame::Plain));
    let frame = |lib: &Lib, n: u8| doc(lib).textbox(bx(n)).unwrap().frame();
    assert_eq!(frame(&lib, 2), crate::BoxFrame::Plain);
    lib.undo(space_id(), NOW);
    assert_eq!(
        frame(&lib, 2),
        crate::BoxFrame::Card,
        "a box starts as a card"
    );
    lib.redo(space_id(), NOW);
    let want = BoxText {
        color: PINK,
        size: TextSize::Huge,
        align: TextAlign::Centre,
    };
    for n in [1, 2] {
        assert_eq!(look(&lib, n), want);
        assert_eq!(doc(&lib).textbox(bx(n)).unwrap().border(), Some(TEAL));
    }
    lib.undo(space_id(), NOW);
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).textbox(bx(2)).unwrap().border(), None);
    lib.undo(space_id(), NOW);
    assert_eq!(look(&lib, 1).align, TextAlign::Left, "one step per change");
    assert_eq!(look(&lib, 2).color, PINK);
    lib.redo(space_id(), NOW);
    assert_eq!(look(&lib, 2), want);

    let unknown = Edit::SetBoxLook {
        boxes: vec![bx(1), bx(9)],
        change: BoxLookChange::TextSize(TextSize::Small),
    };
    assert!(
        apply_at(&mut lib, Selected::Nothing, unknown).is_none(),
        "a box the note lacks refuses the whole change"
    );
    let none = Edit::SetBoxLook {
        boxes: vec![],
        change: BoxLookChange::TextSize(TextSize::Small),
    };
    assert!(apply_at(&mut lib, Selected::Nothing, none).is_none());

    let paste = Paste {
        boxes: vec![PastedBox {
            source: bx(1),
            origin: [500., 0.],
            group: None,
            order: 0,
        }],
        ..Paste::default()
    };
    let Selected::Objects { boxes, .. } = edit(&mut lib, Edit::PasteObjects(paste)) else {
        panic!("the copy is picked");
    };
    let copy = doc(&lib).textbox(*boxes.first().unwrap()).unwrap();
    assert_eq!(copy.text(), want, "a copy keeps the look of its text");
    assert_eq!(copy.frame(), crate::BoxFrame::Card, "and its frame");
}

#[test]
fn text_sizes_and_alignments_keep_their_stored_names() {
    use crate::textbox::{TextAlign, TextSize};
    for size in TextSize::ALL {
        assert_eq!(TextSize::from_key(size.key()), Some(size));
    }
    for align in TextAlign::ALL {
        assert_eq!(TextAlign::from_key(align.key()), Some(align));
    }
    assert_eq!(TextSize::default().scale(), 1., "medium is Pages' size");
    let scales: Vec<f32> = TextSize::ALL.into_iter().map(TextSize::scale).collect();
    assert!(
        scales.windows(2).all(|w| w[0] < w[1]),
        "the sizes grow in order"
    );
}

#[test]
fn a_new_box_takes_the_text_tool_look_in_the_step_that_starts_it() {
    use crate::BlockKind;
    use crate::textbox::{BoxText, TextAlign, TextSize};
    let mut lib = two_boxes();
    let edit = Edit::AddBox {
        origin: [300., 300.],
        text: "new".into(),
        kind: BlockKind::Paragraph,
        marks: MarkSet::EMPTY,
        by: InsertBy::Typing,
    };
    lib.edit(space_id(), Selected::Nothing, edit, NOW).unwrap();
    let id = doc(&lib)
        .boxes()
        .map(|textbox| textbox.id())
        .find(|id| *id != bx(1) && *id != bx(2))
        .expect("a third box");
    let text = BoxText {
        color: PINK,
        size: TextSize::Huge,
        align: TextAlign::Centre,
    };
    let fill = Some(BoxFill::solid(TEAL));
    let plain = crate::BoxFrame::Plain;
    assert!(lib.style_new_box(space_id(), id, (text, plain), fill, Some(PINK), NOW));
    let textbox = doc(&lib).textbox(id).unwrap();
    assert_eq!(textbox.text(), text);
    assert_eq!(
        textbox.frame(),
        plain,
        "a new box takes the frame last chosen"
    );
    assert_eq!(textbox.fill(), fill);
    assert_eq!(textbox.border(), Some(PINK));

    lib.undo(space_id(), LATER);
    assert!(
        doc(&lib).textbox(id).is_none(),
        "one undo takes the box away with its look"
    );
    assert!(
        !lib.style_new_box(space_id(), id, (text, plain), fill, None, LATER),
        "a box the note lacks is refused"
    );
}

#[test]
fn a_box_is_padded_as_a_card_unless_plain_or_holding_a_card_or_code_alone() {
    use crate::textbox::{BoxFrame, BoxHolds, BoxLookChange, CARD_PAD, PLAIN_PAD};
    let card = BlockKind::Card;
    let mut lib = canvas_with(&[
        &[(P, "text")],
        &[
            (
                card, "Q
A",
            ),
            (P, ""),
        ],
        &[(CODE, "x")],
        &[(P, "one"), (CODE, "x")],
    ]);
    let holds = |lib: &Lib, n: u8| doc(lib).box_holds(bx(n));
    assert_eq!(
        [1, 2, 3, 4].map(|n| holds(&lib, n)),
        [
            BoxHolds::Text,
            BoxHolds::Card,
            BoxHolds::Code,
            BoxHolds::Text
        ],
        "a spare line after a card takes no room"
    );
    let pad = |lib: &Lib, n: u8| doc(lib).box_pad(bx(n));
    assert_eq!(pad(&lib, 1), CARD_PAD, "every box starts as a card");
    assert_eq!(pad(&lib, 2), [0., 0.], "a lone flashcard is its own frame");
    assert_eq!(pad(&lib, 3), [PLAIN_PAD; 2], "code alone paints plain");
    assert_eq!(pad(&lib, 4), CARD_PAD);
    edit(
        &mut lib,
        Edit::SetBoxLook {
            boxes: vec![bx(1)],
            change: BoxLookChange::Frame(BoxFrame::Plain),
        },
    );
    assert_eq!(pad(&lib, 1), [PLAIN_PAD; 2]);
    // A least height keeps the frame's height through a change of frame.
    edit(
        &mut lib,
        Edit::ResizeBox {
            id: bx(4),
            width: 300.,
            height: Some(Some(100.)),
        },
    );
    edit(
        &mut lib,
        Edit::SetBoxLook {
            boxes: vec![bx(4)],
            change: BoxLookChange::Frame(BoxFrame::Plain),
        },
    );
    let least = |lib: &Lib, n: u8| doc(lib).textbox(bx(n)).unwrap().min_height();
    assert_eq!(
        least(&lib, 4),
        Some(100. + 2. * (CARD_PAD[1] - PLAIN_PAD)),
        "card to plain: the text's least height grows by the padding lost"
    );
    edit(
        &mut lib,
        Edit::SetBoxLook {
            boxes: vec![bx(4)],
            change: BoxLookChange::Frame(BoxFrame::Card),
        },
    );
    assert_eq!(least(&lib, 4), Some(100.), "and back");
    let paste = Paste {
        boxes: vec![PastedBox {
            source: bx(1),
            origin: [900., 0.],
            group: None,
            order: 0,
        }],
        ..Paste::default()
    };
    let Selected::Objects { boxes, .. } = edit(&mut lib, Edit::PasteObjects(paste)) else {
        panic!("the copy is picked");
    };
    let copy = doc(&lib).textbox(*boxes.first().unwrap()).unwrap();
    assert_eq!(copy.frame(), BoxFrame::Plain, "a copy keeps its frame");
    assert_eq!(
        BoxFrame::Card.painted(BoxHolds::Text, true),
        BoxFrame::Plain,
        "a box on a PDF paints plain"
    );
}
