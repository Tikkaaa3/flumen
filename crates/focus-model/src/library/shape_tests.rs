//! Shapes, drawn lines, and the edits that act on picks of them.

use super::fixture::*;
use super::*;
use crate::connection::{BoxSide, End, EndAt, Head, LineStyle, Tint};
use crate::edit::{
    LayerItem, LinePlacement, LookChange, NewLine, NewShape, ObjectIds, Paste, PastedBox,
    PastedLine, PastedShape, PastedStroke, Reorder, ShapePlacement, StrokePlacement,
};
use crate::ink::{InkAnchor, InkColor, InkWidth, PenKind, StrokeLook};
use crate::shape::{Dash, Fill, Look, Rough, ShapeKind};
use crate::{DeleteBy, InsertBy, ShapeId};

fn lib() -> Lib {
    lib_with(&[(P, "one"), (P, "two")])
}

fn on_text(n: u8, at: u32) -> InkAnchor {
    text_ink(id(n), at)
}

fn edit(lib: &mut Lib, edit: Edit) -> Selected {
    apply_at(lib, caret(at(1, 0)), edit).expect("the edit applies")
}

fn new_shape(anchor: InkAnchor) -> NewShape {
    NewShape {
        kind: ShapeKind::Rectangle,
        anchor,
        at: [10., 20.],
        size: [100., 50.],
        angle: 0.,
        look: Look::default(),
        title: String::new(),
    }
}

fn add_shape(lib: &mut Lib, anchor: InkAnchor) -> ShapeId {
    let picked = edit(lib, Edit::AddShape(new_shape(anchor)));
    let Selected::Objects { shapes, .. } = picked else {
        panic!("a new shape is picked");
    };
    shapes.into_iter().next().unwrap()
}

fn free(at: [f32; 2], head: Head) -> End {
    End {
        at: EndAt::Free { at },
        head,
    }
}

fn add_line(lib: &mut Lib, anchor: InkAnchor, from: End, to: End) -> ConnectionId {
    let new = NewLine {
        anchor,
        from,
        to,
        line: LineStyle::Straight,
        look: Look::default(),
        bend: None,
    };
    let picked = edit(lib, Edit::AddLine(new));
    let Selected::Objects { lines, .. } = picked else {
        panic!("a new line is picked");
    };
    lines.into_iter().next().unwrap()
}

#[test]
fn on_a_canvas_shapes_and_lines_sit_on_the_canvas_never_in_a_box() {
    let mut lib = canvas_with(&[&[(P, "ab")]]);
    let in_box = on_text(1, 1);
    let on_canvas = InkAnchor::Canvas { origin: [0., 0.] };

    let refused = apply_at(&mut lib, caret(at(1, 0)), Edit::AddShape(new_shape(in_box)));
    assert!(refused.is_none(), "a shape can't ride a box's text");
    let line = NewLine {
        anchor: in_box,
        from: free([0., 0.], Head::None),
        to: free([50., 0.], Head::Arrow),
        line: LineStyle::Straight,
        look: Look::default(),
        bend: None,
    };
    assert!(apply_at(&mut lib, caret(at(1, 0)), Edit::AddLine(line)).is_none());
    let far = NewLine {
        anchor: on_canvas,
        from: free([0., 0.], Head::None),
        to: free([1e10, 0.], Head::Arrow),
        line: LineStyle::Straight,
        look: Look::default(),
        bend: None,
    };
    assert!(
        apply_at(&mut lib, caret(at(1, 0)), Edit::AddLine(far)).is_none(),
        "a free end far past the canvas is refused"
    );

    // A stored row anchored in a box is dropped on load, so removing the box
    // has nothing but ink to carry.
    let stored = |n: u8, anchor| {
        Shape::from_stored(
            ShapeId::from_bytes(&[n; 16]).unwrap(),
            space_id(),
            ShapeKind::Rectangle,
            anchor,
            [10., 20.],
            [100., 50.],
            0.,
            Look::default(),
            u64::from(n),
            None,
        )
        .unwrap()
    };
    let loaded = doc(&lib)
        .clone()
        .with_shapes(vec![stored(0x51, in_box), stored(0x52, on_canvas)]);
    assert!(
        loaded
            .shape(ShapeId::from_bytes(&[0x51; 16]).unwrap())
            .is_none()
    );
    assert!(
        loaded
            .shape(ShapeId::from_bytes(&[0x52; 16]).unwrap())
            .is_some()
    );

    add_shape(&mut lib, on_canvas);
}

#[test]
fn a_shape_follows_its_character_through_edits_and_undo() {
    let mut lib = lib();
    let anchor = on_text(2, 2);
    let shape = add_shape(&mut lib, anchor);
    assert_eq!(doc(&lib).shapes_in(super::fixture::id(2)).count(), 1);

    // Typing before the character carries the shape along.
    type_text(&mut lib, at(2, 0), "ab", InsertBy::Paste);
    assert_eq!(doc(&lib).shape(shape).unwrap().anchor(), on_text(2, 4));

    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).shape(shape).unwrap().anchor(), on_text(2, 2));
    lib.undo(space_id(), NOW);
    assert!(doc(&lib).shape(shape).is_none(), "the shape is undone");
    lib.redo(space_id(), NOW);
    assert_eq!(doc(&lib).shape(shape).unwrap().at(), [10., 20.]);
}

#[test]
fn deleting_the_text_under_a_shape_keeps_the_shape() {
    let mut lib = lib();
    let anchor = on_text(2, 1);
    let shape = add_shape(&mut lib, anchor);
    delete(&mut lib, at(1, 1), at(2, 3), DeleteBy::Selection);
    assert_eq!(
        doc(&lib).shape(shape).unwrap().anchor(),
        on_text(1, 1),
        "it lands where the text went"
    );
}

#[test]
fn a_line_on_a_shape_goes_with_the_shape_and_returns_with_undo() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let shape = add_shape(&mut lib, anchor);
    let from = End {
        at: EndAt::Shape {
            shape,
            side: BoxSide::Right,
        },
        head: Head::None,
    };
    let line = add_line(&mut lib, anchor, from, free([300., 40.], Head::Arrow));
    assert!(doc(&lib).connection(line).unwrap().touches_shape(shape));

    let removed = Edit::RemoveDrawn {
        shapes: vec![shape],
        lines: vec![],
    };
    edit(&mut lib, removed);
    assert!(doc(&lib).shape(shape).is_none());
    assert!(doc(&lib).connection(line).is_none(), "the line goes too");

    lib.undo(space_id(), NOW);
    assert!(doc(&lib).shape(shape).is_some());
    assert!(doc(&lib).connection(line).is_some(), "one undo brings both");
}

#[test]
fn a_line_cannot_hold_one_shape_at_both_ends() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let shape = add_shape(&mut lib, anchor);
    let end = End {
        at: EndAt::Shape {
            shape,
            side: BoxSide::Top,
        },
        head: Head::None,
    };
    let new = NewLine {
        anchor,
        from: end,
        to: end,
        line: LineStyle::Straight,
        look: Look::default(),
        bend: None,
    };
    assert_eq!(
        apply_at(&mut lib, caret(at(1, 0)), Edit::AddLine(new)),
        None
    );
    assert_eq!(doc(&lib).connections().count(), 0);
}

#[test]
fn placing_objects_is_one_step_and_a_line_keeps_its_arrowheads() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let shape = add_shape(&mut lib, anchor);
    let line = add_line(
        &mut lib,
        anchor,
        free([0., 0.], Head::None),
        free([50., 0.], Head::Arrow),
    );
    let placed = Edit::PlaceObjects {
        boxes: vec![],
        strokes: vec![],
        shapes: vec![ShapePlacement {
            id: shape,
            anchor,
            at: [30., 30.],
            size: [40., 60.],
            angle: 1.5,
        }],
        lines: vec![LinePlacement {
            id: line,
            anchor,
            from: EndAt::Free { at: [5., 5.] },
            to: EndAt::Shape {
                shape,
                side: BoxSide::Left,
            },
            bend: None,
        }],
    };
    edit(&mut lib, placed);
    let moved = doc(&lib).shape(shape).unwrap();
    assert_eq!(
        (moved.at(), moved.size(), moved.angle()),
        ([30., 30.], [40., 60.], 1.5)
    );
    let joined = doc(&lib).connection(line).unwrap();
    assert_eq!(joined.to().head, Head::Arrow, "the arrowhead stays");
    assert_eq!(joined.to().shape(), Some(shape));

    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).shape(shape).unwrap().at(), [10., 20.]);
    assert_eq!(doc(&lib).connection(line).unwrap().to().shape(), None);
}

#[test]
fn a_shape_too_small_or_not_finite_is_refused() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let tiny = NewShape {
        size: [0., 10.],
        ..new_shape(anchor)
    };
    assert_eq!(
        apply_at(&mut lib, caret(at(1, 0)), Edit::AddShape(tiny)),
        None
    );
    let wild = NewShape {
        at: [f32::NAN, 0.],
        ..new_shape(anchor)
    };
    assert_eq!(
        apply_at(&mut lib, caret(at(1, 0)), Edit::AddShape(wild)),
        None
    );
    assert_eq!(doc(&lib).shapes().count(), 0);
}

#[test]
fn set_look_gives_each_object_the_settings_it_has() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let shape = add_shape(&mut lib, anchor);
    let line = add_line(
        &mut lib,
        anchor,
        free([0., 0.], Head::None),
        free([50., 0.], Head::Arrow),
    );
    edit(
        &mut lib,
        Edit::AddInk {
            anchor,
            width: InkWidth::Fine,
            color: InkColor::Ink,
            points: vec![[0., 0.], [5., 5.]],
            look: StrokeLook {
                pen: PenKind::Highlighter,
                opacity: 40,
                ..StrokeLook::default()
            },
        },
    );
    let stroke = doc(&lib).strokes().next().unwrap().id();
    let objects = ObjectIds {
        strokes: vec![stroke],
        shapes: vec![shape],
        lines: vec![line],
        ..ObjectIds::default()
    };
    let custom = InkColor::Custom([0x12, 0x34, 0x56]);
    for change in [
        LookChange::Stroke(custom),
        LookChange::Fill(Fill::Hatch),
        LookChange::Width(InkWidth::Bold),
        LookChange::Dash(Dash::Dotted),
        LookChange::Rough(Rough::Full),
        LookChange::Round(true),
        LookChange::Opacity(60),
        LookChange::Line(LineStyle::Elbow),
        LookChange::Heads {
            from: Head::Arrow,
            to: Head::None,
        },
    ] {
        edit(
            &mut lib,
            Edit::SetLook {
                objects: objects.clone(),
                change,
            },
        );
    }
    let look = doc(&lib).shape(shape).unwrap().look();
    assert_eq!(look.stroke, custom);
    assert_eq!(
        (look.fill, look.dash, look.rough),
        (Fill::Hatch, Dash::Dotted, Rough::Full)
    );
    assert!(look.round);
    assert_eq!((look.width, look.opacity), (InkWidth::Bold, 60));

    let drawn = doc(&lib).connection(line).unwrap();
    assert_eq!(drawn.look().stroke, custom);
    assert_eq!(drawn.line(), LineStyle::Elbow);
    assert_eq!(
        (drawn.from().head, drawn.to().head),
        (Head::Arrow, Head::None)
    );

    let ink = doc(&lib).stroke(stroke).unwrap();
    assert_eq!(
        (ink.color(), ink.width(), ink.opacity()),
        (custom, InkWidth::Bold, 60)
    );
    assert_eq!(ink.pen(), PenKind::Highlighter, "the pen stays");
}

#[test]
fn a_step_forward_passes_the_next_thing_and_back_undoes_it() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let a = add_shape(&mut lib, anchor);
    let b = add_shape(&mut lib, anchor);
    let c = add_shape(&mut lib, anchor);
    let seq = |lib: &Lib, id| doc(lib).shape(id).unwrap().seq();
    let order = |lib: &Lib| {
        let mut all = [a, b, c];
        all.sort_by_key(|id| seq(lib, *id));
        all
    };
    assert_eq!(order(&lib), [a, b, c]);
    let forward = Edit::Reorder {
        objects: ObjectIds {
            shapes: vec![a],
            ..ObjectIds::default()
        },
        dir: Reorder::Forward,
    };
    edit(&mut lib, forward);
    assert_eq!(order(&lib), [b, a, c]);
    let back = Edit::Reorder {
        objects: ObjectIds {
            shapes: vec![c],
            ..ObjectIds::default()
        },
        dir: Reorder::Backward,
    };
    edit(&mut lib, back);
    assert_eq!(order(&lib), [b, c, a]);
    lib.undo(space_id(), NOW);
    assert_eq!(order(&lib), [b, a, c]);

    // A new shape still lands on top of whatever was reordered.
    let d = add_shape(&mut lib, anchor);
    assert!(seq(&lib, d) > seq(&lib, a).max(seq(&lib, c)));
}

#[test]
fn grouping_marks_every_member_and_ungrouping_clears_them() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let a = add_shape(&mut lib, anchor);
    let b = add_shape(&mut lib, anchor);
    let objects = ObjectIds {
        shapes: vec![a, b],
        ..ObjectIds::default()
    };
    edit(
        &mut lib,
        Edit::GroupObjects {
            objects: objects.clone(),
        },
    );
    let group = doc(&lib).shape(a).unwrap().group();
    assert!(group.is_some());
    assert_eq!(doc(&lib).shape(b).unwrap().group(), group);
    edit(&mut lib, Edit::UngroupObjects { objects });
    assert_eq!(doc(&lib).shape(a).unwrap().group(), None);
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).shape(b).unwrap().group(), group);
}

#[test]
fn locking_marks_what_is_named_and_undo_unlocks_it() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let a = add_shape(&mut lib, anchor);
    let b = add_shape(&mut lib, anchor);
    let objects = ObjectIds {
        shapes: vec![a],
        ..ObjectIds::default()
    };
    edit(
        &mut lib,
        Edit::LockObjects {
            objects: objects.clone(),
            locked: true,
        },
    );
    assert!(doc(&lib).shape(a).unwrap().locked());
    assert!(!doc(&lib).shape(b).unwrap().locked(), "only what is named");
    lib.undo(space_id(), NOW);
    assert!(!doc(&lib).shape(a).unwrap().locked());
    lib.redo(space_id(), NOW);
    assert!(doc(&lib).shape(a).unwrap().locked());
    edit(
        &mut lib,
        Edit::LockObjects {
            objects,
            locked: false,
        },
    );
    assert!(!doc(&lib).shape(a).unwrap().locked());
}

#[test]
fn a_paste_copies_a_shape_with_its_arrow_onto_the_copy_and_keeps_the_group_apart() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let shape = add_shape(&mut lib, anchor);
    let end = End {
        at: EndAt::Shape {
            shape,
            side: BoxSide::Top,
        },
        head: Head::Arrow,
    };
    let paste = Paste {
        boxes: vec![],
        strokes: vec![PastedStroke {
            anchor,
            width: InkWidth::Medium,
            color: InkColor::Blue,
            points: vec![[1., 1.], [2., 2.]],
            look: StrokeLook::default(),
            group: Some(7),
            order: 0,
        }],
        shapes: vec![PastedShape {
            source: shape,
            shape: new_shape(anchor),
            group: Some(7),
            order: 1,
        }],
        lines: vec![PastedLine {
            line: NewLine {
                anchor,
                from: free([0., 0.], Head::None),
                to: end,
                line: LineStyle::Straight,
                look: Look::default(),
                bend: None,
            },
            group: None,
            order: 2,
        }],
    };
    let picked = edit(&mut lib, Edit::PasteObjects(paste));
    let Selected::Objects {
        strokes,
        shapes,
        lines,
        ..
    } = picked
    else {
        panic!("the copies are picked");
    };
    assert_eq!((strokes.len(), shapes.len(), lines.len()), (1, 1, 1));
    let copy = *shapes.iter().next().unwrap();
    assert_ne!(copy, shape);
    let line = doc(&lib).connection(*lines.iter().next().unwrap()).unwrap();
    assert_eq!(line.to().shape(), Some(copy), "the arrow lands on the copy");
    let stroke = doc(&lib).stroke(*strokes.iter().next().unwrap()).unwrap();
    assert!(stroke.group().is_some());
    assert_eq!(stroke.group(), doc(&lib).shape(copy).unwrap().group());
    assert_eq!(doc(&lib).shape(shape).unwrap().group(), None);

    lib.undo(space_id(), NOW);
    assert_eq!(
        doc(&lib).shapes().count(),
        1,
        "one undo takes all of it back"
    );
}

#[test]
fn many_edits_are_one_undo_step_and_the_pick_is_the_one_asked_for() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    let shape = add_shape(&mut lib, anchor);
    edit(
        &mut lib,
        Edit::AddInk {
            anchor,
            width: InkWidth::Fine,
            color: InkColor::Ink,
            points: vec![[0., 0.], [5., 5.]],
            look: StrokeLook::default(),
        },
    );
    let stroke = doc(&lib).strokes().next().unwrap().id();
    let picked = Selected::Objects {
        boxes: Default::default(),
        strokes: [stroke].into(),
        shapes: [shape].into(),
        lines: Default::default(),
    };
    let done = edit(
        &mut lib,
        Edit::Many {
            edits: vec![
                Edit::ReplaceStrokes {
                    strokes: vec![StrokePlacement {
                        id: stroke,
                        anchor,
                        points: vec![[9., 9.]],
                    }],
                },
                Edit::SetLook {
                    objects: ObjectIds {
                        shapes: vec![shape],
                        ..ObjectIds::default()
                    },
                    change: LookChange::Fill(Fill::Solid),
                },
            ],
            selected: picked.clone(),
        },
    );
    assert_eq!(done, picked);
    assert_eq!(doc(&lib).stroke(stroke).unwrap().points(), &[[9., 9.]]);
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).shape(shape).unwrap().look().fill, Fill::None);
    assert_eq!(doc(&lib).stroke(stroke).unwrap().points().len(), 2);
}

#[test]
fn a_cut_of_a_speed_varied_stroke_keeps_the_widths_it_had() {
    let mut lib = lib();
    let anchor = on_text(1, 0);
    edit(
        &mut lib,
        Edit::AddInk {
            anchor,
            width: InkWidth::Medium,
            color: InkColor::Ink,
            points: vec![[0., 0.], [100., 0.]],
            look: StrokeLook {
                pace: vec![1., 2.],
                ..StrokeLook::default()
            },
        },
    );
    let cut = doc(&lib).strokes().next().unwrap().id();
    edit(
        &mut lib,
        Edit::CutStrokes {
            cuts: vec![crate::edit::StrokeCut {
                id: cut,
                pieces: vec![vec![[50., 0.], [100., 0.]]],
            }],
        },
    );
    let piece = doc(&lib).strokes().next().unwrap();
    let pace = &piece.look().pace;
    assert!(
        (pace[0] - 1.5).abs() < 1e-5,
        "halfway is half as wide again: {pace:?}"
    );
    assert!((pace[1] - 2.).abs() < 1e-5);
}

#[test]
fn colour_keys_round_trip_and_the_old_words_keep_their_meaning() {
    for color in [
        InkColor::Ink,
        InkColor::Red,
        InkColor::Blue,
        InkColor::Green,
        InkColor::Tint(Tint::Text),
        InkColor::Tint(Tint::Tag(crate::tag::TagColor::Teal)),
        InkColor::Custom([0xab, 0xcd, 0xef]),
    ] {
        assert_eq!(InkColor::from_key(&color.key()), Some(color));
    }
    assert_eq!(InkColor::from_key("red"), Some(InkColor::Red));
    assert_eq!(
        InkColor::from_key("#ABCDEF"),
        Some(InkColor::Custom([0xab, 0xcd, 0xef]))
    );
    assert_eq!(
        InkColor::from_key("abcdef"),
        None,
        "a stored custom has its #"
    );
    assert_eq!(InkColor::from_key("mauve"), None);
    assert_eq!(crate::ink::parse_hex("abcdef"), Some([0xab, 0xcd, 0xef]));
    assert_eq!(crate::ink::parse_hex("#abc"), None);
}

/// A view keeps what it derives from the ink and the note until their
/// revisions change, so the first change to a note with no blocks, as a
/// new PDF's marks and an empty note space are, must change them too. It
/// once got the value the note opened with, and the first stroke showed
/// only once a second was drawn.
#[test]
fn the_first_mark_on_an_empty_note_changes_its_revisions() {
    let on_canvas = InkAnchor::Canvas { origin: [0., 0.] };
    let stroke = || Edit::AddStroke {
        anchor: on_canvas,
        width: InkWidth::Fine,
        color: InkColor::Ink,
        points: vec![[0., 0.], [40., 10.]],
    };
    let mut lib = canvas_with(&[]);
    let (ink, rev) = (doc(&lib).ink_rev(), doc(&lib).rev());
    apply_at(&mut lib, Selected::Nothing, stroke()).expect("the stroke applies");
    assert_ne!(doc(&lib).ink_rev(), ink, "the first stroke changes the ink");
    assert_ne!(doc(&lib).rev(), rev, "and the note");

    let mut lib = canvas_with(&[]);
    let rev = doc(&lib).rev();
    apply_at(
        &mut lib,
        Selected::Nothing,
        Edit::AddShape(new_shape(on_canvas)),
    )
    .expect("the shape applies");
    assert_ne!(doc(&lib).rev(), rev, "the first shape changes the note");

    let mut lib = canvas_with(&[]);
    let rev = doc(&lib).rev();
    let line = NewLine {
        anchor: on_canvas,
        from: free([0., 0.], Head::None),
        to: free([50., 0.], Head::Arrow),
        line: LineStyle::Straight,
        look: Look::default(),
        bend: None,
    };
    apply_at(&mut lib, Selected::Nothing, Edit::AddLine(line)).expect("the line applies");
    assert_ne!(doc(&lib).rev(), rev, "the first line changes the note");
}

#[test]
fn boxes_and_drawings_share_one_paint_order_the_newest_on_top() {
    let mut lib = canvas_with(&[&[(P, "a")], &[(P, "b")]]);
    let band = add_shape(&mut lib, InkAnchor::Canvas { origin: [0., 0.] });
    let boxed = |lib: &Lib, n| doc(lib).textbox(bx(n)).unwrap().seq();
    let shape = |lib: &Lib| doc(lib).shape(band).unwrap().seq();
    let reorder = |shapes: Vec<ShapeId>, boxes: Vec<BoxId>, dir| Edit::Reorder {
        objects: ObjectIds {
            shapes,
            boxes,
            ..ObjectIds::default()
        },
        dir,
    };
    assert!(
        shape(&lib) > boxed(&lib, 2),
        "a new shape paints over the boxes before it"
    );

    edit(&mut lib, reorder(vec![band], vec![], Reorder::ToBack));
    assert!(
        shape(&lib) < boxed(&lib, 1),
        "sent to the back it goes under every box"
    );
    edit(&mut lib, reorder(vec![band], vec![], Reorder::Forward));
    assert!(
        boxed(&lib, 1) < shape(&lib) && shape(&lib) < boxed(&lib, 2),
        "one step up passes one box"
    );
    edit(&mut lib, reorder(vec![], vec![bx(1)], Reorder::ToFront));
    assert!(
        boxed(&lib, 1) > shape(&lib).max(boxed(&lib, 2)),
        "a box brought to the front goes over the shape"
    );
    edit(&mut lib, reorder(vec![], vec![bx(1)], Reorder::Backward));
    assert!(
        shape(&lib) < boxed(&lib, 1) && boxed(&lib, 1) < boxed(&lib, 2),
        "one step down passes the nearest thing, the other box"
    );
    lib.undo(space_id(), NOW);
    assert!(boxed(&lib, 1) > boxed(&lib, 2), "undo puts it back on top");
}

#[test]
fn a_paste_stacks_its_copies_as_their_sources_were_above_everything() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let canvas = InkAnchor::Canvas { origin: [0., 0.] };
    let band = add_shape(&mut lib, canvas);
    let top = doc(&lib).shape(band).unwrap().seq();
    // The box's source sat over the shape's, though boxes are copied first.
    let paste = Paste {
        boxes: vec![PastedBox {
            source: bx(1),
            origin: [600., 0.],
            group: None,
            order: 9,
        }],
        shapes: vec![PastedShape {
            source: band,
            shape: new_shape(canvas),
            group: None,
            order: 3,
        }],
        ..Paste::default()
    };
    let Selected::Objects { boxes, shapes, .. } = edit(&mut lib, Edit::PasteObjects(paste)) else {
        panic!("the copies are picked");
    };
    let copied_box = doc(&lib).textbox(*boxes.first().unwrap()).unwrap().seq();
    let copied_shape = doc(&lib).shape(*shapes.first().unwrap()).unwrap().seq();
    assert!(
        copied_shape > top,
        "the copies land over everything already there"
    );
    assert!(
        copied_box > copied_shape,
        "and keep their sources' order among themselves"
    );
}

#[test]
fn a_targeted_step_lands_just_above_or_under_what_it_names() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let canvas = InkAnchor::Canvas { origin: [0., 0.] };
    let (a, b, c) = (
        add_shape(&mut lib, canvas),
        add_shape(&mut lib, canvas),
        add_shape(&mut lib, canvas),
    );
    let order = |lib: &Lib| {
        let mut all = vec![
            (doc(lib).textbox(bx(1)).unwrap().seq(), "box"),
            (doc(lib).shape(a).unwrap().seq(), "a"),
            (doc(lib).shape(b).unwrap().seq(), "b"),
            (doc(lib).shape(c).unwrap().seq(), "c"),
        ];
        all.sort();
        all.into_iter().map(|(_, name)| name).collect::<Vec<_>>()
    };
    let step = |dir| Edit::Reorder {
        objects: ObjectIds {
            shapes: vec![a],
            ..ObjectIds::default()
        },
        dir,
    };
    assert_eq!(order(&lib), ["box", "a", "b", "c"]);
    edit(&mut lib, step(Reorder::Above(LayerItem::Shape(c))));
    assert_eq!(
        order(&lib),
        ["box", "b", "c", "a"],
        "past b, straight over c"
    );
    edit(&mut lib, step(Reorder::Below(LayerItem::Box(bx(1)))));
    assert_eq!(order(&lib), ["a", "box", "b", "c"], "under the box");
    edit(&mut lib, step(Reorder::Above(LayerItem::Shape(a))));
    assert_eq!(
        order(&lib),
        ["a", "box", "b", "c"],
        "naming itself moves nothing"
    );
}

#[test]
fn a_bend_is_one_step_a_place_carries_it_and_a_paste_copies_it() {
    let mut lib = canvas_with(&[&[(P, "ab")]]);
    let anchor = InkAnchor::Canvas { origin: [0., 0.] };
    let line = add_line(
        &mut lib,
        anchor,
        free([0., 0.], Head::None),
        free([100., 0.], Head::Arrow),
    );
    assert_eq!(doc(&lib).connection(line).unwrap().bend(), None);

    let bend = |bend| Edit::BendLine { id: line, bend };
    edit(&mut lib, bend(Some([0., 40.])));
    assert_eq!(doc(&lib).connection(line).unwrap().bend(), Some([0., 40.]));
    for wild in [[f32::NAN, 0.], [0., f32::INFINITY], [1e10, 0.]] {
        assert!(
            apply_at(&mut lib, caret(at(1, 0)), bend(Some(wild))).is_none(),
            "a bend that isn't finite or is out of reach is refused"
        );
    }
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).connection(line).unwrap().bend(), None);
    lib.redo(space_id(), NOW);
    assert_eq!(doc(&lib).connection(line).unwrap().bend(), Some([0., 40.]));

    let placed = Edit::PlaceObjects {
        boxes: vec![],
        strokes: vec![],
        shapes: vec![],
        lines: vec![LinePlacement {
            id: line,
            anchor,
            from: EndAt::Free { at: [0., 0.] },
            to: EndAt::Free { at: [0., 100.] },
            bend: Some([-40., 0.]),
        }],
    };
    edit(&mut lib, placed);
    assert_eq!(doc(&lib).connection(line).unwrap().bend(), Some([-40., 0.]));
    edit(&mut lib, bend(None));
    assert_eq!(doc(&lib).connection(line).unwrap().bend(), None);

    let paste = Paste {
        lines: vec![PastedLine {
            line: NewLine {
                anchor,
                from: free([0., 0.], Head::None),
                to: free([60., 0.], Head::None),
                line: LineStyle::Curve,
                look: Look::default(),
                bend: Some([0., -20.]),
            },
            group: None,
            order: 0,
        }],
        ..Paste::default()
    };
    let Selected::Objects { lines, .. } = edit(&mut lib, Edit::PasteObjects(paste)) else {
        panic!("the copy is picked");
    };
    let copy = doc(&lib).connection(*lines.first().unwrap()).unwrap();
    assert_eq!(copy.bend(), Some([0., -20.]));
}
