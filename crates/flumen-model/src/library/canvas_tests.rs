use super::fixture::*;
use super::*;
use crate::{
    BlockKind, BoxSide, DeleteBy, InkAnchor, InkColor, InkWidth, InsertBy, Mark, MarkSet, Marker,
    Point, Selection, StrokeCut, StrokeOrigin, StrokePlacement, Viewport,
};

#[test]
fn new_blocks_join_the_box_of_the_block_they_split_from() {
    let mut lib = canvas_with(&[&[(P, "ab")], &[(P, "cd")]]);

    enter(&mut lib, at(1, 1));
    enter(&mut lib, at(2, 0));
    let edit = Edit::Insert {
        range: range(&lib, at(2, 2), at(2, 2)),
        text: "x\ny".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    };
    apply_at(&mut lib, caret(at(2, 2)), edit);
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(1, 0)),
        kind: BlockKind::Code(crate::CodeLang::Plain),
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    let (one, two) = (Some(bx(1)), Some(bx(2)));
    assert_eq!(
        boxed_blocks(&lib),
        vec![
            (one, "a".to_owned()),
            (one, "b".to_owned()),
            (two, String::new()),
            (two, "cdx".to_owned()),
            (two, "y".to_owned()),
        ],
        "Enter mid-text, Enter at a box's start, and a pasted line break stay in their boxes"
    );

    for _ in 0..4 {
        lib.undo(space_id(), Timestamp::from_millis(9000));
    }
    assert_eq!(
        boxed_blocks(&lib),
        vec![(one, "ab".to_owned()), (two, "cd".to_owned())],
        "undo restores both boxes' runs"
    );
}

#[test]
fn each_box_numbers_its_list_from_one() {
    let lib = canvas_with(&[
        &[(BlockKind::Numbered, "a"), (BlockKind::Numbered, "b")],
        &[(BlockKind::Numbered, "c")],
    ]);

    assert_eq!(
        lib.document(space_id()).unwrap().markers(),
        vec![
            Marker::Number(1, 0),
            Marker::Number(2, 0),
            Marker::Number(1, 0)
        ],
        "a list in the next box starts again at 1"
    );
}

#[test]
fn code_lines_that_become_blocks_stay_in_their_box() {
    let mut lib = canvas_with(&[&[(P, "a")], &[(CODE, "x\ny")], &[(P, "z")]]);

    let edit = Edit::SetKind {
        range: range(&lib, at(2, 0), at(2, 0)),
        kind: BULLET,
    };
    apply_at(&mut lib, caret(at(2, 0)), edit);

    assert_eq!(
        boxed_blocks(&lib),
        vec![
            (Some(bx(1)), "a".to_owned()),
            (Some(bx(2)), "x".to_owned()),
            (Some(bx(2)), "y".to_owned()),
            (Some(bx(3)), "z".to_owned()),
        ],
        "the second line is a new block of box 2, keyed before box 3"
    );
    let new = id_at(&lib, 2);
    let written: Vec<Option<BoxId>> = recorded(&mut lib)[0]
        .iter()
        .filter_map(|change| match change {
            Change::Block(block) if block.id() == new => Some(block.textbox()),
            _ => None,
        })
        .collect();
    assert_eq!(
        written,
        vec![Some(bx(2))],
        "the new block is written with its box"
    );
}

fn canvas_ink(x: f32, y: f32) -> InkAnchor {
    InkAnchor::Canvas { origin: [x, y] }
}

#[test]
fn text_edits_move_text_ink_on_a_canvas_and_never_canvas_ink() {
    let mut lib = canvas_with_ink(
        &[&[(P, "hello")]],
        &[canvas_ink(5.0, -3.0), text_ink(id(1), 2)],
    );
    let before = ink(&lib);

    type_text(&mut lib, at(1, 0), "xx", InsertBy::Typing);
    enter(&mut lib, at(1, 3));

    let tail = id_at(&lib, 1);
    let after = vec![(sid(1), canvas_ink(5.0, -3.0)), (sid(2), text_ink(tail, 1))];
    assert_eq!(
        ink(&lib),
        after,
        "the 'l' moved right, then into the new block, and the canvas stroke stayed"
    );
    assert_eq!(
        doc(&lib).strokes_in(id(1)).count() + doc(&lib).strokes_in(tail).count(),
        1,
        "only the text stroke is in a block"
    );
    lib.undo(space_id(), Timestamp::from_millis(9000));
    lib.undo(space_id(), Timestamp::from_millis(9100));
    assert_eq!(ink(&lib), before, "undo puts both back");
}

#[test]
fn a_canvas_takes_canvas_and_text_ink_but_no_margin_ink() {
    let mut lib = canvas_with(&[&[(P, "ab")]]);
    let add = |anchor| Edit::AddStroke {
        anchor,
        width: InkWidth::Fine,
        color: InkColor::Green,
        points: vec![[0.0, 0.0], [1.0, 1.0]],
    };

    let kept = apply_at(&mut lib, caret(at(1, 1)), add(canvas_ink(-40.5, 12.0)));
    apply_at(&mut lib, caret(at(1, 1)), add(text_ink(id(1), 1)));
    let rejected = [
        add(margin_ink(id(1), 0)),
        add(canvas_ink(f32::NAN, 0.0)),
        add(canvas_ink(0.0, f32::INFINITY)),
    ];
    for edit in rejected {
        assert_eq!(
            apply_at(&mut lib, caret(at(1, 1)), edit.clone()),
            None,
            "{edit:?}"
        );
    }

    assert_eq!(kept, Some(caret(at(1, 1))), "the caret stays");
    let anchors: Vec<InkAnchor> = doc(&lib).strokes().map(Stroke::anchor).collect();
    assert_eq!(anchors.len(), 2, "two strokes were added: {anchors:?}");
    assert!(
        anchors.contains(&canvas_ink(-40.5, 12.0)) && anchors.contains(&text_ink(id(1), 1)),
        "a canvas stroke and a text stroke: {anchors:?}"
    );

    let mut pages = lib_with(&[(P, "ab")]);
    assert_eq!(
        apply_at(&mut pages, caret(at(1, 0)), add(canvas_ink(1.0, 1.0))),
        None,
        "Pages takes no canvas ink"
    );
    assert_eq!(recorded(&mut pages), Vec::<Vec<Change>>::new());
}

fn picked(boxes: &[BoxId], strokes: &[StrokeId]) -> Selected {
    Selected::Objects {
        boxes: boxes.iter().copied().collect(),
        strokes: strokes.iter().copied().collect(),
        shapes: Default::default(),
        lines: Default::default(),
    }
}

#[test]
fn an_empty_canvas_takes_ink_without_a_caret_and_undo_leaves_none() {
    let mut lib = canvas_with(&[]);
    let edit = Edit::AddStroke {
        anchor: canvas_ink(10.0, 20.0),
        width: InkWidth::Bold,
        color: InkColor::Blue,
        points: vec![[0.0, 0.0]],
    };

    assert_eq!(
        apply_at(&mut lib, Selected::Nothing, edit),
        Some(Selected::Nothing),
        "a stroke needs no caret"
    );
    assert_eq!(doc(&lib).strokes().len(), 1);
    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(5000)),
        Some(Selected::Nothing),
        "undo of a step with no caret leaves no caret"
    );
    assert_eq!(
        lib.redo(space_id(), Timestamp::from_millis(6000)),
        Some(Selected::Nothing),
        "and so does redo"
    );
}

#[test]
fn text_edits_need_a_text_selection() {
    let mut lib = canvas_with(&[&[(P, "ab")]]);
    let point = at(1, 1);
    let text_edits = [
        Edit::Insert {
            range: range(&lib, point, point),
            text: "x".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        },
        Edit::Break {
            range: range(&lib, point, point),
        },
        Edit::BackspaceAtStart { block: id(1) },
    ];
    for edit in text_edits {
        for at in [Selected::Nothing, picked(&[bx(1)], &[])] {
            assert_eq!(apply_at(&mut lib, at, edit.clone()), None, "{edit:?}");
        }
    }
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is saved"
    );
    assert_eq!(boxed_blocks(&lib), vec![(Some(bx(1)), "ab".to_owned())]);
}

#[test]
fn a_picked_boxs_checkbox_ticks_without_a_caret_and_the_pick_stays() {
    let check = BlockKind::Check { done: false };
    let mut lib = canvas_with(&[&[(check, "todo")]]);
    let pick = picked(&[bx(1)], &[]);
    let after = apply_at(&mut lib, pick.clone(), Edit::ToggleDone { block: id(1) });
    assert_eq!(after, Some(pick.clone()), "the pick stays, with no caret");
    assert_eq!(
        doc(&lib).block(id(1)).unwrap().kind(),
        BlockKind::Check { done: true },
        "it is ticked"
    );
    lib.undo(space_id(), Timestamp::from_millis(5000));
    assert_eq!(
        doc(&lib).block(id(1)).unwrap().kind(),
        check,
        "one undo unticks it"
    );
}

#[test]
fn undo_and_redo_restore_an_object_pick() {
    let mut lib = canvas_with_ink(
        &[&[(P, "ab")]],
        &[canvas_ink(0.0, 0.0), canvas_ink(9.0, 9.0)],
    );
    let pick = picked(&[], &[sid(1), sid(2)]);

    let after = apply_at(
        &mut lib,
        pick.clone(),
        Edit::RemoveStrokes { ids: vec![sid(1)] },
    );

    assert_eq!(
        after,
        Some(picked(&[], &[sid(2)])),
        "the removed stroke leaves the pick"
    );
    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(5000)),
        Some(pick),
        "undo picks both again"
    );
    assert_eq!(
        lib.redo(space_id(), Timestamp::from_millis(6000)),
        Some(picked(&[], &[sid(2)])),
        "redo returns the pick after the step"
    );
    let after = apply_at(
        &mut lib,
        picked(&[], &[sid(2)]),
        Edit::RemoveStrokes { ids: vec![sid(2)] },
    );
    assert_eq!(after, Some(Selected::Nothing), "an emptied pick is nothing");
}

#[test]
fn a_cut_canvas_stroke_and_a_cut_stroke_on_box_text_keep_their_anchors() {
    let text = InkAnchor::Text {
        block: id(1),
        at: 1,
    };
    let mut lib = canvas_with_ink(&[&[(P, "ab")]], &[canvas_ink(-40.0, 7.5), text]);
    let edit = Edit::CutStrokes {
        cuts: vec![
            StrokeCut {
                id: sid(1),
                pieces: vec![vec![[0.0, 0.0], [0.5, 0.25]], vec![[1.5, 0.75], [2.0, 1.0]]],
            },
            StrokeCut {
                id: sid(2),
                pieces: vec![vec![[1.25, 0.625], [2.0, 1.0]]],
            },
        ],
    };

    apply_at(&mut lib, Selected::Nothing, edit);

    let mut ink: Vec<(u64, InkAnchor, Vec<[f32; 2]>)> = doc(&lib)
        .strokes()
        .map(|s| (s.seq(), s.anchor(), s.points().to_vec()))
        .collect();
    ink.sort_by(|a, b| (a.0, a.2[0][0]).partial_cmp(&(b.0, b.2[0][0])).unwrap());
    assert_eq!(
        ink,
        vec![
            (0, canvas_ink(-40.0, 7.5), vec![[0.0, 0.0], [0.5, 0.25]]),
            (0, canvas_ink(-40.0, 7.5), vec![[1.5, 0.75], [2.0, 1.0]]),
            (1, text, vec![[1.25, 0.625], [2.0, 1.0]]),
        ]
    );
    lib.undo(space_id(), Timestamp::from_millis(5000));
    assert_eq!(
        doc(&lib).strokes().cloned().collect::<Vec<_>>(),
        vec![stroke(1, canvas_ink(-40.0, 7.5)), stroke(2, text)],
        "undo puts both back as they were stored"
    );
}

#[test]
fn ranges_that_cross_a_boxs_edge_change_nothing() {
    let mut lib = canvas_with(&[&[(P, "ab"), (P, "cd")], &[(P, "ef")]]);
    let across = range(&lib, at(2, 1), at(3, 1));
    let forward_delete_at_the_end = range(&lib, at(2, 2), at(3, 0));
    let rejected = [
        Edit::Delete {
            range: across,
            by: DeleteBy::Selection,
        },
        Edit::Delete {
            range: forward_delete_at_the_end,
            by: DeleteBy::Char,
        },
        Edit::Insert {
            range: across,
            text: "x".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        Edit::Break { range: across },
        Edit::SetKind {
            range: across,
            kind: BULLET,
        },
        Edit::ToggleMark {
            range: across,
            mark: Mark::Bold,
        },
    ];
    for edit in rejected {
        assert_eq!(
            apply_at(&mut lib, caret(at(3, 1)), edit.clone()),
            None,
            "{edit:?}"
        );
    }
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is saved"
    );

    delete(&mut lib, at(1, 1), at(2, 1), DeleteBy::Selection);
    assert_eq!(
        boxed_blocks(&lib),
        vec![
            (Some(bx(1)), "ad".to_owned()),
            (Some(bx(2)), "ef".to_owned())
        ],
        "a range inside one box still deletes across its blocks"
    );
}

#[test]
fn backspace_at_a_boxs_start_never_merges_into_the_box_before() {
    let mut lib = canvas_with(&[&[(P, "ab")], &[(P, "cd"), (P, "ef")], &[(BULLET, "gh")]]);

    assert_eq!(
        backspace_at_start(&mut lib, 2),
        Some(caret(at(2, 0))),
        "the caret stays"
    );
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "a paragraph at a box's start is left alone"
    );
    backspace_at_start(&mut lib, 4);
    backspace_at_start(&mut lib, 3);

    assert_eq!(
        doc(&lib)
            .iter()
            .map(|(b, _)| (b.textbox(), b.kind(), b.text().to_owned()))
            .collect::<Vec<_>>(),
        vec![
            (Some(bx(1)), P, "ab".to_owned()),
            (Some(bx(2)), P, "cdef".to_owned()),
            (Some(bx(3)), P, "gh".to_owned()),
        ],
        "a bullet at a box's start becomes a paragraph, and blocks inside a box still merge"
    );
}

fn add_box(
    lib: &mut Lib,
    origin: [f32; 2],
    text: &str,
    by: InsertBy,
    now: i64,
) -> Option<Selected> {
    let edit = Edit::AddBox {
        origin,
        text: text.into(),
        kind: BlockKind::Paragraph,
        marks: MarkSet::EMPTY,
        by,
    };
    lib.edit(
        space_id(),
        Selected::Nothing,
        edit,
        Timestamp::from_millis(now),
    )
}

/// Types `text` at `from` one character at a time, 100 ms apart from `now`.
fn type_on(lib: &mut Lib, from: Point, text: &str, now: i64) -> Point {
    let mut caret = from;
    for (i, c) in text.chars().enumerate() {
        let edit = Edit::Insert {
            range: range(lib, caret, caret),
            text: c.to_string(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        };
        let at = Selected::Text(Selection::caret(caret));
        let now = Timestamp::from_millis(now + 100 * i as i64);
        caret = lib
            .edit(space_id(), at, edit, now)
            .unwrap()
            .text()
            .unwrap()
            .head;
    }
    caret
}

#[test]
fn add_box_honors_preselected_kind_and_marks() {
    let mut lib = canvas_with(&[]);
    let edit = Edit::AddBox {
        origin: [40., 60.],
        text: "Title".into(),
        kind: BlockKind::Heading(crate::HeadingLevel::One),
        marks: MarkSet::EMPTY.with(crate::Mark::Bold, true),
        by: InsertBy::Typing,
    };
    assert!(
        lib.edit(
            space_id(),
            Selected::Nothing,
            edit,
            Timestamp::from_millis(2)
        )
        .is_some()
    );
    let doc = lib.document(space_id()).unwrap();
    let block = doc.get(0).unwrap();
    assert_eq!(block.kind(), BlockKind::Heading(crate::HeadingLevel::One));
    assert_eq!(block.text(), "Title");
    assert!(block.marks().covers(0..5, crate::Mark::Bold));
}

#[test]
fn the_first_character_makes_a_box_and_its_word_is_one_step() {
    let mut lib = canvas_with(&[&[(P, "old")]]);

    let after = add_box(&mut lib, [250.5, -40.0], "h", InsertBy::Typing, 1000);

    let new = id_at(&lib, 1);
    assert_eq!(
        after,
        Some(caret(Point {
            block: new,
            offset: 1
        })),
        "the caret follows the h"
    );
    let added = doc(&lib).block(new).unwrap().textbox().unwrap();
    let textbox = doc(&lib).textbox(added).unwrap().clone();
    assert_eq!(
        (textbox.origin(), textbox.width(), textbox.seq()),
        ([250.5, -40.0], 320.0, 1),
        "320 wide at the click, above the stored box"
    );
    let block = doc(&lib).block(new).unwrap().clone();
    assert_eq!(block.order().as_bytes(), &[0x11], "keyed after every block");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::TextBox(textbox),
            Change::Block(block),
            canvas_touched()
        ]],
        "the box, its block, and the Space are one batch"
    );

    type_on(
        &mut lib,
        Point {
            block: new,
            offset: 1,
        },
        "ello",
        1100,
    );
    assert_eq!(boxed_blocks(&lib)[1], (Some(added), "hello".to_owned()));
    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(9000)),
        Some(Selected::Nothing),
        "one undo takes the whole word and its box, back to no caret"
    );
    assert_eq!(boxed_blocks(&lib), vec![(Some(bx(1)), "old".to_owned())]);
    assert_eq!(doc(&lib).boxes().len(), 1, "the new box is gone");
    lib.redo(space_id(), Timestamp::from_millis(9100));
    assert_eq!(
        boxed_blocks(&lib)[1],
        (Some(added), "hello".to_owned()),
        "redo brings back the same box and block"
    );
}

#[test]
fn a_composition_or_a_paste_can_start_a_box() {
    let mut lib = canvas_with(&[]);

    let composed = add_box(&mut lib, [0.0, 0.0], "k", InsertBy::Composition, 1000).unwrap();
    let head = composed.text().unwrap().head;
    let start = Point { offset: 0, ..head };
    let edit = Edit::Insert {
        range: range(&lib, start, head),
        text: "か".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::CompositionUpdate,
    };
    apply_at(&mut lib, composed, edit);
    add_box(&mut lib, [0.0, 500.0], "one\ntwo", InsertBy::Paste, 2000);

    let first = Some(doc(&lib).get(0).unwrap().textbox().unwrap());
    let second = Some(doc(&lib).get(1).unwrap().textbox().unwrap());
    assert_eq!(
        boxed_blocks(&lib),
        vec![
            (first, "か".to_owned()),
            (second, "one".to_owned()),
            (second, "two".to_owned()),
        ],
        "a pasted line break makes a second block in the same box"
    );
    lib.undo(space_id(), Timestamp::from_millis(9000));
    lib.undo(space_id(), Timestamp::from_millis(9100));
    assert_eq!(
        (doc(&lib).iter().len(), doc(&lib).boxes().len()),
        (0, 0),
        "the composition joined its box's step"
    );
}

#[test]
fn a_box_needs_a_canvas_a_place_and_some_text() {
    let mut lib = canvas_with(&[]);
    let rejected = [
        ([f32::NAN, 0.0], "a", InsertBy::Typing),
        ([0.0, f32::INFINITY], "a", InsertBy::Typing),
        ([0.0, 0.0], "", InsertBy::Paste),
        ([0.0, 0.0], "\u{7}", InsertBy::Typing),
        ([0.0, 0.0], "a", InsertBy::CompositionUpdate),
    ];
    for (origin, text, by) in rejected {
        assert_eq!(
            add_box(&mut lib, origin, text, by, 1000),
            None,
            "{origin:?} {text:?} {by:?}"
        );
    }
    let mut pages = lib_with(&[(P, "a")]);
    assert_eq!(
        add_box(&mut pages, [0.0, 0.0], "a", InsertBy::Typing, 1000),
        None,
        "Pages has no boxes"
    );
    assert_eq!(
        (recorded(&mut lib), recorded(&mut pages)),
        (vec![], vec![]),
        "nothing is saved"
    );
}

#[test]
fn a_resize_clamps_the_width_and_undo_restores_it() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let resize = |lib: &mut Lib, id, width| {
        apply_at(
            lib,
            Selected::Nothing,
            Edit::ResizeBox {
                id,
                width,
                height: None,
            },
        )
    };

    resize(&mut lib, bx(1), 1000.5);
    resize(&mut lib, bx(1), 20.0);
    let narrow = doc(&lib).textbox(bx(1)).unwrap().width();
    resize(&mut lib, bx(1), 99_999.0);
    let wide = doc(&lib).textbox(bx(1)).unwrap().width();

    assert_eq!((narrow, wide), (80.0, 1600.0), "clamped to 80 and 1,600");
    let mut widths = vec![];
    for now in [5000, 5100, 5200] {
        lib.undo(space_id(), Timestamp::from_millis(now));
        widths.push(doc(&lib).textbox(bx(1)).unwrap().width());
    }
    assert_eq!(widths, vec![80.0, 1000.5, 320.0], "each resize is a step");
    recorded(&mut lib);
    assert_eq!(
        resize(&mut lib, bx(1), f32::NAN),
        None,
        "a width that isn't a number"
    );
    assert_eq!(resize(&mut lib, bx(9), 400.0), None, "a missing box");
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn a_tables_widening_is_one_undo_step_with_the_typing() {
    // The editor widens a table's box after typing in a cell, through
    // `fit_box`, which joins the typing's step.
    let table = BlockKind::Table(crate::Table::new(2, true));
    let mut lib = canvas_with(&[&[(table, "a	b")]]);
    let before = doc(&lib).textbox(bx(1)).unwrap().width();
    type_on(&mut lib, at(1, 1), "xyz", 1000);
    assert!(lib.fit_box(
        space_id(),
        bx(1),
        before + 200.,
        Timestamp::from_millis(1400)
    ));
    assert_eq!(doc(&lib).textbox(bx(1)).unwrap().width(), before + 200.);
    lib.undo(space_id(), Timestamp::from_millis(5000));
    assert_eq!(blocks(&lib), vec![(table, "a	b".into())]);
    assert_eq!(
        doc(&lib).textbox(bx(1)).unwrap().width(),
        before,
        "one undo takes back the text and the widening"
    );
    lib.redo(space_id(), Timestamp::from_millis(6000));
    assert_eq!(doc(&lib).textbox(bx(1)).unwrap().width(), before + 200.);
}

#[test]
fn a_resize_keeps_a_least_height_that_a_copy_keeps_and_undo_restores() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let resize = |lib: &mut Lib, height| {
        let edit = Edit::ResizeBox {
            id: bx(1),
            width: 300.,
            height,
        };
        apply_at(lib, Selected::Nothing, edit)
    };
    let least = |lib: &Lib| doc(lib).textbox(bx(1)).unwrap().min_height();

    resize(&mut lib, Some(Some(140.)));
    assert_eq!(least(&lib), Some(140.), "a corner drag keeps the height");
    resize(&mut lib, None);
    assert_eq!(least(&lib), Some(140.), "a width alone leaves it");
    resize(&mut lib, Some(Some(99_999.)));
    assert_eq!(least(&lib), Some(TextBox::MAX_HEIGHT), "kept within reach");
    assert_eq!(
        resize(&mut lib, Some(Some(-4.))),
        None,
        "a height below nothing is refused"
    );
    resize(&mut lib, Some(None));
    assert_eq!(least(&lib), None, "none lets the text set it again");
    lib.undo(space_id(), Timestamp::from_millis(5000));
    assert_eq!(
        least(&lib),
        Some(TextBox::MAX_HEIGHT),
        "undo brings it back"
    );

    let copy = crate::Paste {
        boxes: vec![crate::PastedBox {
            source: bx(1),
            origin: [0., 400.],
            group: None,
            order: 0,
        }],
        strokes: vec![],
        shapes: vec![],
        lines: vec![],
    };
    apply_at(&mut lib, Selected::Nothing, Edit::PasteObjects(copy));
    let heights: Vec<Option<f32>> = doc(&lib).boxes().map(TextBox::min_height).collect();
    assert_eq!(
        heights,
        vec![Some(TextBox::MAX_HEIGHT); 2],
        "a pasted copy keeps it"
    );
}

#[test]
fn a_line_let_go_on_empty_canvas_makes_a_joined_box_as_one_step() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let join = |kind| Edit::AddJoinedBox {
        from: crate::EndAt::Box {
            textbox: bx(1),
            side: BoxSide::Right,
        },
        origin: [500., 0.],
        kind,
        side: BoxSide::Left,
    };

    let after = apply_at(&mut lib, Selected::Nothing, join(BlockKind::Card));
    let new = doc(&lib)
        .boxes()
        .map(TextBox::id)
        .find(|id| *id != bx(1))
        .unwrap();
    let first = doc(&lib).box_blocks(new).unwrap().start;
    let block = doc(&lib).get(first).unwrap();
    assert_eq!(
        (block.kind(), block.text()),
        (BlockKind::Card, "\n"),
        "an empty card"
    );
    assert_eq!(
        after,
        Some(caret(Point {
            block: block.id(),
            offset: 0
        })),
        "the caret goes into it"
    );
    let line = doc(&lib).connections().next().unwrap();
    assert_eq!(
        (line.from().at, line.to().at),
        (
            crate::EndAt::Box {
                textbox: bx(1),
                side: BoxSide::Right
            },
            crate::EndAt::Box {
                textbox: new,
                side: BoxSide::Left
            }
        ),
        "joined from where the line was pulled"
    );
    lib.undo(space_id(), Timestamp::from_millis(5000));
    assert_eq!(
        (doc(&lib).boxes().count(), doc(&lib).connections().count()),
        (1, 0),
        "one undo takes the box and its line"
    );

    let refused = Edit::AddJoinedBox {
        from: crate::EndAt::Free { at: [0., 0.] },
        origin: [500., 0.],
        kind: P,
        side: BoxSide::Left,
    };
    assert_eq!(
        apply_at(&mut lib, Selected::Nothing, refused),
        None,
        "it joins something"
    );
    assert_eq!(
        apply_at(&mut lib, Selected::Nothing, join(CODE)),
        None,
        "a box or a flashcard"
    );
}

fn kept(n: u8, origin: [f32; 2]) -> StrokeOrigin {
    StrokeOrigin { id: sid(n), origin }
}

#[test]
fn removing_a_box_pins_its_unpicked_ink_to_the_canvas_in_one_step() {
    let anchors = [
        text_ink(id(1), 3),
        text_ink(id(1), 8),
        canvas_ink(1.0, 1.0),
        text_ink(id(2), 0),
    ];
    let mut lib = canvas_with_ink(&[&[(P, "circled word")], &[(P, "other")]], &anchors);
    let before = ink(&lib);
    let pick = picked(&[bx(1)], &[sid(2)]);

    let after = apply_at(
        &mut lib,
        pick.clone(),
        Edit::RemoveObjects {
            boxes: vec![bx(1)],
            strokes: vec![sid(2)],
            kept: vec![kept(1, [140.5, 12.0])],
        },
    );

    assert_eq!(after, Some(Selected::Nothing), "nothing is left to pick");
    let pinned = vec![
        (sid(1), canvas_ink(140.5, 12.0)),
        (sid(3), canvas_ink(1.0, 1.0)),
        (sid(4), text_ink(id(2), 0)),
    ];
    assert_eq!(
        ink(&lib),
        pinned,
        "the unpicked circle stays where it showed"
    );
    assert_eq!(
        boxed_blocks(&lib),
        vec![(Some(bx(2)), "other".to_owned())],
        "the box and its text are gone"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::StrokeRemoved {
                space: space_id(),
                id: sid(2)
            },
            Change::Stroke(stroke(1, canvas_ink(140.5, 12.0))),
            Change::BlockRemoved {
                space: space_id(),
                id: id(1)
            },
            Change::TextBoxRemoved {
                space: space_id(),
                id: bx(1)
            },
            canvas_touched(),
        ]],
        "the conversion keeps the stroke's points and is in the removal's batch"
    );

    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(5000)),
        Some(pick),
        "undo picks the box and the stroke again"
    );
    assert_eq!(ink(&lib), before, "and puts the circle back on its text");
    assert_eq!(
        boxed_blocks(&lib)[0],
        (Some(bx(1)), "circled word".to_owned())
    );
    lib.redo(space_id(), Timestamp::from_millis(6000));
    assert_eq!(ink(&lib), pinned, "redo pins it again");
}

#[test]
fn a_removal_must_place_exactly_the_ink_that_would_be_left() {
    let anchors = [text_ink(id(1), 0), text_ink(id(1), 1), text_ink(id(2), 0)];
    let mut lib = canvas_with_ink(&[&[(P, "ab")], &[(P, "cd")]], &anchors);
    let remove = |strokes: Vec<StrokeId>, kept: Vec<StrokeOrigin>| Edit::RemoveObjects {
        boxes: vec![bx(1)],
        strokes,
        kept,
    };
    let rejected = [
        remove(vec![], vec![kept(1, [0.0, 0.0])]),
        remove(
            vec![],
            vec![
                kept(1, [0.0, 0.0]),
                kept(2, [0.0, 0.0]),
                kept(3, [0.0, 0.0]),
            ],
        ),
        remove(vec![sid(1)], vec![kept(1, [0.0, 0.0]), kept(2, [0.0, 0.0])]),
        remove(
            vec![],
            vec![
                kept(1, [0.0, 0.0]),
                kept(1, [0.0, 0.0]),
                kept(2, [0.0, 0.0]),
            ],
        ),
        remove(vec![], vec![kept(1, [f32::NAN, 0.0]), kept(2, [0.0, 0.0])]),
        Edit::RemoveObjects {
            boxes: vec![bx(9)],
            strokes: vec![],
            kept: vec![],
        },
    ];
    for edit in rejected {
        assert_eq!(
            apply_at(&mut lib, Selected::Nothing, edit.clone()),
            None,
            "{edit:?}"
        );
    }
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is saved"
    );

    apply_at(
        &mut lib,
        Selected::Nothing,
        remove(vec![sid(1), sid(2)], vec![]),
    );
    assert_eq!(
        ink(&lib),
        vec![(sid(3), text_ink(id(2), 0))],
        "with all its ink picked, a box needs no origins"
    );
}

fn place(n: u8, anchor: InkAnchor, points: Vec<[f32; 2]>) -> StrokePlacement {
    StrokePlacement {
        id: sid(n),
        anchor,
        points,
    }
}

#[test]
fn a_group_move_moves_every_picked_thing_exactly_once() {
    let anchors = [
        text_ink(id(1), 1),
        canvas_ink(5.0, 5.0),
        text_ink(id(2), 0),
        text_ink(id(2), 2),
    ];
    let mut lib = canvas_with_ink(&[&[(P, "one")], &[(P, "two")]], &anchors);
    let before = ink(&lib);
    let pick = picked(&[bx(1)], &[sid(1), sid(2), sid(3)]);

    let after = apply_at(
        &mut lib,
        pick.clone(),
        Edit::MoveObjects {
            by: [10.0, -20.0],
            boxes: vec![bx(1), bx(1)],
            strokes: vec![sid(1), sid(2), sid(3), sid(2)],
            placed: vec![place(3, text_ink(id(1), 2), vec![[1.0, 1.0]])],
        },
    );

    assert_eq!(after, Some(pick.clone()), "the moved things stay picked");
    assert_eq!(
        doc(&lib).textbox(bx(1)).unwrap().origin(),
        [110.0, -20.0],
        "the box moves once"
    );
    assert_eq!(
        doc(&lib).textbox(bx(2)).unwrap().origin(),
        [200.0, 0.0],
        "the unpicked box stays"
    );
    let moved = vec![
        (sid(1), text_ink(id(1), 1)),
        (sid(2), canvas_ink(15.0, -15.0)),
        (sid(3), text_ink(id(1), 2)),
        (sid(4), text_ink(id(2), 2)),
    ];
    assert_eq!(
        ink(&lib),
        moved,
        "ink on the box rides along, canvas ink moves once, and ink on the staying box is anchored again"
    );
    let placed = Stroke::from_stored(
        sid(3),
        space_id(),
        text_ink(id(1), 2),
        InkWidth::Medium,
        InkColor::Ink,
        2,
        vec![[1.0, 1.0]],
    )
    .unwrap();
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::TextBox(
                TextBox::from_stored(bx(1), space_id(), [110.0, -20.0], 320.0, 0).unwrap()
            ),
            Change::Stroke(stroke(2, canvas_ink(15.0, -15.0))),
            Change::Stroke(placed),
            canvas_touched(),
        ]],
        "the rider isn't written, since nothing about it changed"
    );

    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(5000)),
        Some(pick),
        "undo leaves the group picked"
    );
    assert_eq!(ink(&lib), before);
    assert_eq!(doc(&lib).textbox(bx(1)).unwrap().origin(), [100.0, 0.0]);
}

#[test]
fn a_group_move_must_anchor_again_exactly_the_strokes_left_on_staying_text() {
    let anchors = [text_ink(id(1), 1), canvas_ink(5.0, 5.0), text_ink(id(2), 0)];
    let mut lib = canvas_with_ink(&[&[(P, "one")], &[(P, "two")]], &anchors);
    let moving = |by: [f32; 2], placed: Vec<StrokePlacement>| Edit::MoveObjects {
        by,
        boxes: vec![bx(1)],
        strokes: vec![sid(1), sid(2), sid(3)],
        placed,
    };
    let again = |n| place(n, canvas_ink(0.0, 0.0), vec![[0.0, 0.0]]);
    let rejected = [
        moving([1.0, 1.0], vec![]),
        moving([1.0, 1.0], vec![again(3), again(1)]),
        moving([1.0, 1.0], vec![again(3), again(2)]),
        moving([1.0, 1.0], vec![again(3), again(3)]),
        moving(
            [1.0, 1.0],
            vec![place(3, margin_ink(id(2), 0), vec![[0.0, 0.0]])],
        ),
        moving([1.0, 1.0], vec![place(3, canvas_ink(0.0, 0.0), vec![])]),
        moving([f32::NAN, 1.0], vec![again(3)]),
    ];
    for edit in rejected {
        assert_eq!(
            apply_at(&mut lib, Selected::Nothing, edit.clone()),
            None,
            "{edit:?}"
        );
    }
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is saved"
    );

    apply_at(
        &mut lib,
        Selected::Nothing,
        moving([1.0, 1.0], vec![again(3)]),
    );
    assert_eq!(
        ink(&lib)[2],
        (sid(3), canvas_ink(0.0, 0.0)),
        "a stroke moved off text can land on the canvas"
    );
}

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

/// Backspaces the one character of block `n` at `now`.
fn empty_block(lib: &mut Lib, n: u8, now: i64) {
    let edit = Edit::Delete {
        range: range(lib, at(n, 0), at(n, 1)),
        by: DeleteBy::Char,
    };
    lib.edit(space_id(), caret(at(n, 1)), edit, t(now)).unwrap();
}

fn leave(lib: &mut Lib, n: u8, kept: Vec<StrokeOrigin>, now: i64) -> Option<Selected> {
    let edit = Edit::RemoveEmptyBox { id: bx(n), kept };
    lib.edit(space_id(), caret(at(1, 0)), edit, t(now))
}

fn draw_elsewhere(lib: &mut Lib, now: i64) {
    let edit = Edit::AddStroke {
        anchor: canvas_ink(-500.0, 0.0),
        width: InkWidth::Fine,
        color: InkColor::Ink,
        points: vec![[0.0, 0.0]],
    };
    lib.edit(space_id(), Selected::Nothing, edit, t(now))
        .unwrap();
}

#[test]
fn an_empty_box_left_right_after_emptying_it_goes_in_the_same_step() {
    let mut lib = canvas_with(&[&[(P, "ab")], &[(P, "x")]]);
    empty_block(&mut lib, 2, 1000);

    assert_eq!(
        leave(&mut lib, 2, vec![], 1500),
        Some(caret(at(1, 0))),
        "the caret is where it went"
    );
    assert_eq!(doc(&lib).boxes().len(), 1, "the empty box is gone");

    assert_eq!(
        lib.undo(space_id(), t(5000)),
        Some(caret(at(2, 1))),
        "one undo brings back the box, its x, and the caret after it"
    );
    assert_eq!(boxed_blocks(&lib)[1], (Some(bx(2)), "x".to_owned()));
    assert_eq!(lib.undo(space_id(), t(5100)), None, "it was one step");
    assert_eq!(
        lib.redo(space_id(), t(6000)),
        Some(caret(at(1, 0))),
        "redo empties and removes it together"
    );
    assert_eq!(doc(&lib).boxes().len(), 1);
}

#[test]
fn an_empty_box_left_after_a_later_step_goes_in_a_step_of_its_own() {
    for undo_the_later_step in [false, true] {
        let mut lib = canvas_with(&[&[(P, "ab")], &[(P, "x")]]);
        empty_block(&mut lib, 2, 1000);
        draw_elsewhere(&mut lib, 2000);
        if undo_the_later_step {
            lib.undo(space_id(), t(2500));
        }

        leave(&mut lib, 2, vec![], 3000);

        lib.undo(space_id(), t(5000));
        assert_eq!(
            boxed_blocks(&lib)[1],
            (Some(bx(2)), String::new()),
            "undo first brings back the empty box (undid the later step: {undo_the_later_step})"
        );
        if !undo_the_later_step {
            lib.undo(space_id(), t(5100));
        }
        lib.undo(space_id(), t(5200));
        assert_eq!(
            (boxed_blocks(&lib)[1].1.as_str(), doc(&lib).strokes().len()),
            ("x", 0),
            "then the steps before it, one by one"
        );
    }
}

#[test]
fn an_empty_box_pins_its_ink_and_only_an_empty_box_goes() {
    let mut lib = canvas_with_ink(&[&[(P, "ab")], &[(P, "x")]], &[text_ink(id(2), 1)]);
    assert_eq!(
        leave(&mut lib, 2, vec![kept(1, [0.0, 0.0])], 900),
        None,
        "a box with text stays"
    );
    empty_block(&mut lib, 2, 1000);
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(2), 0))],
        "the ink moved to the deletion point"
    );
    assert_eq!(
        leave(&mut lib, 2, vec![], 1500),
        None,
        "its ink needs an origin"
    );
    assert_eq!(leave(&mut lib, 1, vec![], 1500), None, "box 1 isn't empty");

    leave(&mut lib, 2, vec![kept(1, [212.0, 3.5])], 1600);

    assert_eq!(
        ink(&lib),
        vec![(sid(1), canvas_ink(212.0, 3.5))],
        "it stays where it showed"
    );
    lib.undo(space_id(), t(5000));
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(2), 1))],
        "one undo puts it back on the x"
    );
}

#[test]
fn the_view_saves_outside_history_and_leaves_updated_at_alone() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let view = Viewport::new([-40.0, -40.0], 1.25).unwrap();

    lib.set_view(space_id(), view);
    lib.set_view(space_id(), view);

    assert_eq!(
        recorded(&mut lib),
        vec![vec![Change::View {
            space: space_id(),
            view
        }]],
        "one batch with only the view, and none when it didn't change"
    );
    assert_eq!(doc(&lib).view(), Some(view));
    assert_eq!(
        lib.space(space_id()).unwrap().updated_at(),
        t(0),
        "viewing isn't editing"
    );
    assert_eq!(
        lib.undo(space_id(), t(5000)),
        None,
        "and isn't an undo step"
    );

    let mut pages = lib_with(&[(P, "a")]);
    pages.set_view(space_id(), view);
    assert_eq!(
        (recorded(&mut pages), doc(&pages).view()),
        (vec![], None),
        "Pages keeps no view"
    );
}

#[test]
fn the_revisions_change_with_what_they_cover_and_only_then() {
    let mut lib = canvas_with_ink(
        &[&[(P, "ab")], &[(P, "cd")]],
        &[text_ink(id(1), 1), canvas_ink(5.0, 5.0)],
    );
    let revs = |lib: &Lib| {
        let doc = doc(lib);
        (doc.rev(), doc.ink_rev_in(id(1)), doc.ink_rev_in(id(2)))
    };
    let mut last = revs(&lib);
    assert_eq!(
        (last.1.is_some(), last.2),
        (true, None),
        "only block 1 holds ink"
    );
    let mut step = |lib: &Lib, what: &str, changed: (bool, bool, bool)| {
        let now = revs(lib);
        assert_eq!(
            (now.0 != last.0, now.1 != last.1, now.2 != last.2),
            changed,
            "{what}: the document, block 1's ink, block 2's ink"
        );
        last = now;
    };

    lib.set_view(space_id(), Viewport::new([3.0, 4.0], 0.5).unwrap());
    step(&lib, "a new view", (false, false, false));
    type_text(&mut lib, at(2, 0), "x", InsertBy::Typing);
    step(&lib, "typing in a block without ink", (true, false, false));
    let by = [10.0, 0.0];
    let edit = Edit::MoveObjects {
        by,
        boxes: vec![bx(2)],
        strokes: vec![],
        placed: vec![],
    };
    apply_at(&mut lib, Selected::Nothing, edit);
    step(&lib, "moving a box", (true, false, false));
    let edit = Edit::MoveObjects {
        by,
        boxes: vec![],
        strokes: vec![sid(2)],
        placed: vec![],
    };
    apply_at(&mut lib, Selected::Nothing, edit);
    step(&lib, "moving a canvas stroke", (true, false, false));
    type_text(&mut lib, at(1, 0), "y", InsertBy::Typing);
    step(&lib, "typing before an anchor", (true, true, false));
    let edit = Edit::AddStroke {
        anchor: text_ink(id(2), 0),
        width: InkWidth::Fine,
        color: InkColor::Ink,
        points: vec![[0.0, 0.0]],
    };
    apply_at(&mut lib, Selected::Nothing, edit);
    step(&lib, "a stroke on block 2", (true, false, true));
    apply_at(
        &mut lib,
        Selected::Nothing,
        Edit::RemoveStrokes { ids: vec![sid(1)] },
    );
    step(&lib, "erasing block 1's stroke", (true, true, false));
    assert_eq!(doc(&lib).ink_rev_in(id(1)), None, "block 1 holds no ink");
    lib.undo(space_id(), t(9000));
    step(&lib, "undoing the erase", (true, true, false));
}

/// A note card to a new page titled "Plan" and a link card, made in the
/// fixture's note space, with the page's id.
fn with_cards() -> (Lib, SpaceId) {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let plan = lib
        .create_named_page("Plan", Timestamp::from_millis(10))
        .unwrap();
    let cards = [
        crate::NewCard::Note {
            target: plan,
            title: String::new(),
        },
        crate::NewCard::Link {
            title: "Docs".into(),
            url: crate::WebUrl::parse("https://example.com/docs").unwrap(),
        },
    ];
    for (n, card) in cards.into_iter().enumerate() {
        let edit = Edit::AddCard {
            card,
            origin: [400., n as f32 * 200.],
            width: 280.,
            height: Some(120.),
            from: None,
        };
        assert!(apply_at(&mut lib, Selected::Nothing, edit).is_some());
    }
    (lib, plan)
}

/// The block alone in each box after box 1, in the boxes' order.
fn card_blocks(lib: &Lib) -> Vec<crate::Block> {
    let mut boxes: Vec<&TextBox> = doc(lib).boxes().filter(|b| b.id() != bx(1)).collect();
    boxes.sort_by_key(|b| b.seq());
    boxes
        .into_iter()
        .map(|b| {
            let run = doc(lib).box_blocks(b.id()).unwrap();
            assert_eq!(run.len(), 1, "a card sits alone in its box");
            doc(lib).get(run.start).unwrap().clone()
        })
        .collect()
}

#[test]
fn a_note_card_and_a_link_card_sit_alone_take_the_title_and_are_one_step_each() {
    let (mut lib, plan) = with_cards();
    let cards = card_blocks(&lib);
    assert_eq!(cards[0].kind(), BlockKind::NoteCard { target: plan });
    assert_eq!(
        (cards[0].text(), cards[0].card_title()),
        ("", Some("Plan")),
        "a note card holds no text and keeps the note's title"
    );
    assert_eq!(
        (cards[1].kind(), cards[1].text(), cards[1].url()),
        (
            BlockKind::LinkCard,
            "Docs",
            Some("https://example.com/docs")
        )
    );
    let least: Vec<Option<f32>> = {
        let mut boxes: Vec<&TextBox> = doc(&lib).boxes().filter(|b| b.id() != bx(1)).collect();
        boxes.sort_by_key(|b| b.seq());
        boxes.into_iter().map(TextBox::min_height).collect()
    };
    assert_eq!(least, vec![Some(120.); 2], "each keeps its least height");

    // A card can't show its own note, and lives only on a note space.
    let own = Edit::AddCard {
        card: crate::NewCard::Note {
            target: space_id(),
            title: String::new(),
        },
        origin: [0., 600.],
        width: 280.,
        height: None,
        from: None,
    };
    assert_eq!(apply_at(&mut lib, Selected::Nothing, own), None);

    lib.undo(space_id(), Timestamp::from_millis(9000));
    assert_eq!(card_blocks(&lib).len(), 1, "one undo takes the link card");
    lib.redo(space_id(), Timestamp::from_millis(9001));
    assert_eq!(card_blocks(&lib), cards, "redo brings it back as it was");
}

#[test]
fn a_copied_card_keeps_its_note_and_address_and_set_card_changes_what_it_shows() {
    let (mut lib, plan) = with_cards();
    let ids: Vec<BoxId> = {
        let mut boxes: Vec<&TextBox> = doc(&lib).boxes().filter(|b| b.id() != bx(1)).collect();
        boxes.sort_by_key(|b| b.seq());
        boxes.into_iter().map(TextBox::id).collect()
    };
    let copy = crate::Paste {
        boxes: ids
            .iter()
            .enumerate()
            .map(|(n, id)| crate::PastedBox {
                source: *id,
                origin: [900., n as f32 * 200.],
                group: None,
                order: n as u64,
            })
            .collect(),
        strokes: vec![],
        shapes: vec![],
        lines: vec![],
    };
    apply_at(&mut lib, Selected::Nothing, Edit::PasteObjects(copy));
    let cards = card_blocks(&lib);
    assert_eq!(cards.len(), 4);
    for (copy, source) in cards[2..].iter().zip(&cards[..2]) {
        assert_eq!(
            (copy.kind(), copy.text(), copy.aside()),
            (source.kind(), source.text(), source.aside()),
            "a pasted card shows what its source shows"
        );
        assert_ne!(copy.id(), source.id());
    }

    let other = lib
        .create_named_page("Other", Timestamp::from_millis(20))
        .unwrap();
    let to_other = Edit::SetCard {
        id: ids[0],
        card: crate::NewCard::Note {
            target: other,
            title: String::new(),
        },
    };
    assert!(apply_at(&mut lib, Selected::Nothing, to_other).is_some());
    let shown = &card_blocks(&lib)[0];
    assert_eq!(
        (shown.kind(), shown.card_title()),
        (BlockKind::NoteCard { target: other }, Some("Other"))
    );
    let wrong = Edit::SetCard {
        id: ids[0],
        card: crate::NewCard::Link {
            title: String::new(),
            url: crate::WebUrl::parse("https://example.com").unwrap(),
        },
    };
    assert_eq!(
        apply_at(&mut lib, Selected::Nothing, wrong),
        None,
        "a note card stays a note card"
    );
    lib.undo(space_id(), Timestamp::from_millis(9000));
    assert_eq!(
        card_blocks(&lib)[0].kind(),
        BlockKind::NoteCard { target: plan },
        "undo shows the first note again"
    );
}

#[test]
fn a_note_card_counts_in_linked_from_and_follows_its_notes_title() {
    let (mut lib, plan) = with_cards();
    let from: Vec<SpaceId> = lib.linked_from(plan).iter().map(|l| l.space).collect();
    assert_eq!(from, vec![space_id()], "the card counts as a link");

    lib.rename_space(plan, "Plan B", Timestamp::from_millis(30));
    assert_eq!(
        card_blocks(&lib)[0].card_title(),
        Some("Plan B"),
        "the title it would show once its note is gone follows the note"
    );
}

#[test]
fn cards_go_out_as_links_and_file_and_link_nodes() {
    let (lib, plan) = with_cards();
    let titles = |id: SpaceId| (id == plan).then(|| "Plan".to_owned());
    let (md, _) = crate::export::vault_markdown(doc(&lib), "files", &titles, |_| "png");
    assert!(md.contains("[[Plan]]"), "{md}");
    assert!(md.contains("[Docs](https://example.com/docs)"), "{md}");

    let (json, _) = crate::export::json_canvas(doc(&lib), "Board", |_| "png");
    assert!(json.contains(r#""type":"file","file":"Plan.md""#), "{json}");
    assert!(
        json.contains(r#""type":"link","url":"https://example.com/docs","title":"Docs""#),
        "a link node keeps its card's title beside the address: {json}"
    );

    let files = |id: SpaceId| (id == plan).then(|| "Work/Plan.md".to_owned());
    let (json, _) = crate::export::vault_canvas(doc(&lib), "files", &titles, &files, |_| "png");
    assert!(
        json.contains(r#""file":"Work/Plan.md""#),
        "Export all names the file: {json}"
    );
}

#[test]
fn a_note_card_whose_title_holds_brackets_or_a_bar_goes_out_and_comes_back_linked() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let titles = ["[Draft] Plan", "Plans | ideas", r"C:\notes [old]"];
    let mut targets = vec![];
    for (n, title) in titles.iter().enumerate() {
        let target = lib
            .create_named_page(title, Timestamp::from_millis(10 + n as i64))
            .unwrap();
        targets.push(target);
        let edit = Edit::AddCard {
            card: crate::NewCard::Note {
                target,
                title: String::new(),
            },
            origin: [400., n as f32 * 200.],
            width: 280.,
            height: None,
            from: None,
        };
        assert!(apply_at(&mut lib, Selected::Nothing, edit).is_some());
    }
    for (title, target) in titles.iter().zip(&targets) {
        // Single export: the title the card keeps; Export all: its link name.
        let names = |id: SpaceId| (id == *target).then(|| (*title).to_owned());
        let (single, _) = crate::export::markdown(doc(&lib), "Board", vec![], |_| "png");
        let (all, _) = crate::export::vault_markdown(doc(&lib), "files", &names, |_| "png");
        for md in [single, all] {
            let mut blocks = crate::parse_markdown(&md);
            let resolve = |name: &str| (name == *title).then_some(*target);
            crate::link_note_titles(&mut blocks, &resolve);
            let linked = blocks.iter().any(|block| {
                block.text == *title
                    && block
                        .marks
                        .links()
                        .iter()
                        .any(|link| link.target == crate::LinkTarget::Note(*target))
            });
            assert!(
                linked,
                "{title:?} comes back as a link to its note from:\n{md}"
            );
        }
    }
}

#[test]
fn a_canvas_file_names_a_note_cards_note_as_its_title_reads_and_an_import_finds_it() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let titles = ["[Draft] Plan", "Plans | ideas"];
    let targets: Vec<SpaceId> = titles
        .iter()
        .enumerate()
        .map(|(n, title)| {
            let target = lib
                .create_named_page(title, Timestamp::from_millis(10 + n as i64))
                .unwrap();
            let edit = Edit::AddCard {
                card: crate::NewCard::Note {
                    target,
                    title: String::new(),
                },
                origin: [400., n as f32 * 200.],
                width: 280.,
                height: None,
                from: None,
            };
            assert!(apply_at(&mut lib, Selected::Nothing, edit).is_some());
            target
        })
        .collect();
    let (json, _) = crate::export::json_canvas(doc(&lib), "Board", |_| "png");
    for title in titles {
        assert!(json.contains(&format!(r#""file":"{title}.md""#)), "{json}");
    }
    // An import names each by the file's name without its extension.
    let nodes = titles
        .iter()
        .enumerate()
        .map(|(n, title)| crate::CanvasNodeSpec {
            key: None,
            x: 0.,
            y: n as f32 * 200.,
            width: 280.,
            height: None,
            border: None,
            markdown: String::new(),
            layer: None,
            image: None,
            alt: String::new(),
            fill: None,
            card: Some(crate::NodeCard::Named((*title).to_owned())),
        })
        .collect();
    let spec = crate::CanvasSpec {
        nodes,
        ..crate::CanvasSpec::default()
    };
    let measure = |_: &crate::Document, _| [0., 0.];
    let made = lib
        .import_canvas_file(
            Some("Back"),
            spec,
            &[],
            &measure,
            Timestamp::from_millis(50),
        )
        .unwrap();
    let back = lib.document(made).unwrap();
    let shown: Vec<Option<SpaceId>> = back
        .iter()
        .map(|(block, _)| block.kind().card_target())
        .collect();
    assert_eq!(shown, targets.iter().copied().map(Some).collect::<Vec<_>>());
}

#[test]
fn a_callout_never_shares_a_card_box_and_a_card_never_turns_into_one() {
    let target = SpaceId::from_bytes(&[9; 16]).unwrap();
    let callout = BlockKind::Callout(crate::Callout::new(crate::CalloutLook::Note));
    for card in [BlockKind::NoteCard { target }, BlockKind::LinkCard] {
        let card_text = if card == BlockKind::LinkCard {
            "Docs"
        } else {
            ""
        };
        let blocks = vec![
            boxed(id(1), &[0x10], card, card_text, bx(1)),
            boxed(id(2), &[0x20], callout, "Note\nbody", bx(1)),
        ];
        let loaded = Document::canvas(space_id(), None, vec![stored_box(1)], blocks, vec![]);
        assert_eq!(
            loaded.map(|_| ()),
            Err(crate::DocumentError::ImageNotAlone(bx(1))),
            "a callout and a {card:?} can't share a box"
        );
    }
    // A callout picked with a card around it leaves the card as it is.
    let (mut lib, plan) = with_cards();
    let kinds = |lib: &Lib| {
        card_blocks(lib)
            .iter()
            .map(|b| b.kind())
            .collect::<Vec<_>>()
    };
    let before = kinds(&lib);
    assert_eq!(before[0], BlockKind::NoteCard { target: plan });
    let first = doc(&lib).box_blocks(bx(1)).unwrap().start;
    let at = Point {
        block: doc(&lib).get(first).unwrap().id(),
        offset: 0,
    };
    let edit = Edit::SetKind {
        range: range(&lib, at, at),
        kind: callout,
    };
    apply_at(&mut lib, caret(at), edit);
    assert_eq!(kinds(&lib), before, "the cards keep their kinds");
}

#[test]
fn orbit_fit_to_text_resets_reserved_height_in_one_undoable_step() {
    let mut lib = canvas_with(&[&[(P, "a")]]);
    let size = |lib: &Lib| {
        let b = doc(lib).textbox(bx(1)).unwrap();
        (b.width(), b.min_height(), b.fixed_width())
    };
    apply_at(
        &mut lib,
        Selected::Nothing,
        Edit::ResizeBox {
            id: bx(1),
            width: 228.,
            height: Some(Some(180.)),
        },
    );
    assert_eq!(size(&lib), (228., Some(180.), Some(true)));
    apply_at(
        &mut lib,
        Selected::Nothing,
        Edit::FitTextBox {
            id: bx(1),
            width: 16.,
        },
    );
    assert_eq!(size(&lib), (16., None, Some(false)));
    lib.undo(space_id(), t(5000));
    assert_eq!(size(&lib), (228., Some(180.), Some(true)));
    lib.redo(space_id(), t(5100));
    assert_eq!(size(&lib), (16., None, Some(false)));
}
