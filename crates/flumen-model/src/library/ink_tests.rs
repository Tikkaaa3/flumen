use super::fixture::*;
use super::*;
use crate::{
    DeleteBy, InkAnchor, InkColor, InkWidth, InsertBy, Mark, MarkSet, MarkSpan, StrokeCut,
    StrokePlacement,
};

type Ink = Vec<(StrokeId, InkAnchor)>;

/// Undo brings back `before` and redo brings back `after`, both exactly.
fn undo_and_redo_restore(lib: &mut Lib, before: &Ink, after: &Ink) {
    lib.undo(space_id(), Timestamp::from_millis(10_000))
        .unwrap();
    assert_eq!(&ink(lib), before, "undo restores every stroke");
    lib.redo(space_id(), Timestamp::from_millis(11_000))
        .unwrap();
    assert_eq!(&ink(lib), after, "redo restores every stroke");
}

#[test]
fn typing_at_or_before_an_anchor_moves_it_and_after_leaves_it() {
    let anchors = [text_ink(id(1), 6), text_ink(id(1), 2), margin_ink(id(1), 0)];
    let mut lib = lib_with_ink(&[(P, "hello world")], &anchors);
    let before = ink(&lib);

    type_text(&mut lib, at(1, 6), "big ", InsertBy::Typing);

    let after = vec![
        (sid(1), text_ink(id(1), 10)),
        (sid(2), text_ink(id(1), 2)),
        (sid(3), margin_ink(id(1), 0)),
    ];
    assert_eq!(ink(&lib), after, "the circle on 'w' follows it");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "hello big world"),
            Change::Stroke(stroke(1, text_ink(id(1), 10))),
            touched()
        ]],
        "the moved stroke joins the block's batch, and the others aren't written"
    );
    undo_and_redo_restore(&mut lib, &before, &after);
}

#[test]
fn deleting_inside_a_block_moves_its_ink_to_the_deletion_point() {
    let anchors = [1, 3, 5, 7].map(|at| text_ink(id(1), at));
    let mut lib = lib_with_ink(&[(P, "abcdefgh")], &anchors);
    let before = ink(&lib);

    delete(&mut lib, at(1, 3), at(1, 6), DeleteBy::Selection);

    let after = vec![
        (sid(1), text_ink(id(1), 1)),
        (sid(2), text_ink(id(1), 3)),
        (sid(3), text_ink(id(1), 3)),
        (sid(4), text_ink(id(1), 4)),
    ];
    assert_eq!(
        ink(&lib),
        after,
        "'d' and 'f' were deleted, so their ink sits where they were, and 'h' shifts back"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "abcgh"),
            Change::Stroke(stroke(3, text_ink(id(1), 3))),
            Change::Stroke(stroke(4, text_ink(id(1), 4))),
            touched()
        ]],
        "only the strokes that moved are written"
    );
    undo_and_redo_restore(&mut lib, &before, &after);
}

#[test]
fn deleting_a_circled_word_keeps_the_circle_and_one_undo_brings_both_back() {
    let mut lib = lib_with_ink(&[(P, "keep this word")], &[text_ink(id(1), 10)]);

    delete(&mut lib, at(1, 5), at(1, 14), DeleteBy::Selection);

    assert_eq!(blocks(&lib), vec![(P, "keep ".to_owned())]);
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(1), 5))],
        "the stroke stays, at the deletion point"
    );
    lib.undo(space_id(), Timestamp::from_millis(5000)).unwrap();
    assert_eq!(
        (blocks(&lib), ink(&lib)),
        (
            vec![(P, "keep this word".to_owned())],
            vec![(sid(1), text_ink(id(1), 10))]
        ),
        "one undo restores the word and the circle on it"
    );
}

#[test]
fn enter_moves_the_ink_after_the_split_into_the_new_block() {
    let anchors = [2, 5, 8].map(|at| text_ink(id(1), at));
    let mut lib = lib_with_ink(&[(P, "Hello world")], &anchors);
    let before = ink(&lib);

    enter(&mut lib, at(1, 5));

    let new = id_at(&lib, 1);
    let after = vec![
        (sid(1), text_ink(id(1), 2)),
        (sid(2), text_ink(new, 0)),
        (sid(3), text_ink(new, 3)),
    ];
    assert_eq!(
        ink(&lib),
        after,
        "the space and the 'r' move to the new block"
    );
    let in_block = |lib: &Lib, block| -> Vec<StrokeId> {
        let mut ids: Vec<StrokeId> = doc(lib).strokes_in(block).map(|s| s.id()).collect();
        ids.sort();
        ids
    };
    assert_eq!(in_block(&lib, id(1)), vec![sid(1)]);
    assert_eq!(
        in_block(&lib, new),
        vec![sid(2), sid(3)],
        "the block index follows"
    );
    undo_and_redo_restore(&mut lib, &before, &after);
    assert_eq!(in_block(&lib, new), vec![sid(2), sid(3)]);
}

#[test]
fn a_merge_moves_the_lower_blocks_ink_past_the_seam() {
    let anchors = [text_ink(id(2), 0), margin_ink(id(2), 3), text_ink(id(1), 1)];
    let mut lib = lib_with_ink(&[(H1, "Head"), (P, "line")], &anchors);
    let before = ink(&lib);

    backspace_at_start(&mut lib, 2);

    let after = vec![
        (sid(1), text_ink(id(1), 4)),
        (sid(2), margin_ink(id(1), 7)),
        (sid(3), text_ink(id(1), 1)),
    ];
    assert_eq!(ink(&lib), after, "\"line\" starts at 4 in \"Headline\"");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(2)),
            changed(id(1), &[0x10], H1, "Headline"),
            Change::Stroke(stroke(1, text_ink(id(1), 4))),
            Change::Stroke(stroke(2, margin_ink(id(1), 7))),
            touched()
        ]],
        "the removed block and its moved strokes are one batch"
    );
    undo_and_redo_restore(&mut lib, &before, &after);
}

#[test]
fn a_cross_block_delete_sends_its_ink_to_the_deletion_point() {
    let anchors = [
        text_ink(id(1), 1),
        text_ink(id(1), 3),
        text_ink(id(2), 2),
        margin_ink(id(3), 1),
        text_ink(id(3), 4),
    ];
    let mut lib = lib_with_ink(&[(P, "Hello"), (H1, "middle"), (BULLET, "world")], &anchors);
    let before = ink(&lib);

    delete(&mut lib, at(1, 2), at(3, 3), DeleteBy::Selection);

    assert_eq!(blocks(&lib), vec![(P, "Held".to_owned())]);
    let after = vec![
        (sid(1), text_ink(id(1), 1)),
        (sid(2), text_ink(id(1), 2)),
        (sid(3), text_ink(id(1), 2)),
        (sid(4), margin_ink(id(1), 2)),
        (sid(5), text_ink(id(1), 3)),
    ];
    assert_eq!(
        ink(&lib),
        after,
        "ink in the range and in the removed block lands at 2, and the 'd' of the kept tail is at 3"
    );
    undo_and_redo_restore(&mut lib, &before, &after);
}

#[test]
fn kind_and_mark_changes_move_no_ink() {
    let mut lib = lib_with_ink(
        &[(P, "abc"), (P, "def")],
        &[text_ink(id(1), 1), margin_ink(id(2), 2)],
    );
    let before = ink(&lib);

    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(2, 1)),
        kind: H1,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    let edit = Edit::ToggleMark {
        range: range(&lib, at(1, 0), at(2, 3)),
        mark: Mark::Bold,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    assert_eq!(ink(&lib), before, "every anchor stays");
    let bold = [MarkSpan {
        start: 0,
        end: 3,
        mark: Mark::Bold,
    }];
    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![
                changed(id(1), &[0x10], H1, "abc"),
                changed(id(2), &[0x20], H1, "def"),
                touched()
            ],
            vec![
                Change::Block(block(id(1), &[0x10], H1, "abc", &bold)),
                Change::Block(block(id(2), &[0x20], H1, "def", &bold)),
            ],
        ],
        "neither batch writes a stroke"
    );
}

#[test]
fn code_lines_that_become_blocks_take_their_ink() {
    let mut lib = lib_with_ink(
        &[(P, "a"), (CODE, "x\nyz")],
        &[text_ink(id(2), 3), text_ink(id(2), 1)],
    );
    let before = ink(&lib);

    let edit = Edit::SetKind {
        range: range(&lib, at(2, 0), at(2, 0)),
        kind: BULLET,
    };
    apply_at(&mut lib, caret(at(2, 0)), edit);

    let line = id_at(&lib, 2);
    let after = vec![(sid(1), text_ink(line, 1)), (sid(2), text_ink(id(2), 1))];
    assert_eq!(
        ink(&lib),
        after,
        "the 'z' moves to its line's block, and ink on the line break stays at the end of \"x\""
    );
    undo_and_redo_restore(&mut lib, &before, &after);

    let mut lib = lib_with_ink(
        &[(P, "ab"), (CODE, "x\ny")],
        &[text_ink(id(2), 0), text_ink(id(2), 2)],
    );
    delete(&mut lib, at(1, 2), at(2, 0), DeleteBy::Char);
    assert_eq!(
        ink(&lib),
        vec![
            (sid(1), text_ink(id(1), 2)),
            (sid(2), text_ink(id_at(&lib, 1), 0))
        ],
        "merged code lines take their ink to the blocks they become"
    );
}

#[test]
fn a_markdown_shortcut_moves_ink_like_any_delete() {
    let mut lib = lib_with_ink(&[(P, "x")], &[text_ink(id(1), 0)]);

    type_text(&mut lib, at(1, 0), "#", InsertBy::Typing);
    type_text(&mut lib, at(1, 1), " ", InsertBy::Typing);

    assert_eq!(blocks(&lib), vec![(H1, "x".to_owned())]);
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(1), 0))],
        "the prefix is gone, so the 'x' and its ink are back at 0"
    );
    lib.undo(space_id(), Timestamp::from_millis(5000)).unwrap();
    assert_eq!(
        (blocks(&lib), ink(&lib)),
        (
            vec![(P, "# x".to_owned())],
            vec![(sid(1), text_ink(id(1), 2))]
        ),
        "undoing the shortcut leaves the literal prefix with the ink after it"
    );
}

#[test]
fn a_new_stroke_paints_above_the_others_and_undo_keeps_the_caret() {
    let mut lib = lib_with_ink(&[(P, "ab")], &[text_ink(id(1), 0), text_ink(id(1), 2)]);
    let before = ink(&lib);

    let edit = Edit::AddStroke {
        anchor: margin_ink(id(1), 1),
        width: InkWidth::Bold,
        color: InkColor::Red,
        points: vec![[-4.0, 2.5]],
    };
    let selection = apply_at(&mut lib, caret(at(1, 1)), edit);

    assert_eq!(selection, Some(caret(at(1, 1))), "the caret stays");
    let added: Vec<Stroke> = doc(&lib)
        .strokes()
        .filter(|s| ![sid(1), sid(2)].contains(&s.id()))
        .cloned()
        .collect();
    let [new] = &added[..] else {
        panic!("one stroke was added, got {added:?}");
    };
    assert_eq!(
        (
            new.anchor(),
            new.width(),
            new.color(),
            new.seq(),
            new.points()
        ),
        (
            margin_ink(id(1), 1),
            InkWidth::Bold,
            InkColor::Red,
            2,
            &[[-4.0, 2.5]][..]
        ),
        "seq 2 is above the stored 0 and 1"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![Change::Stroke(new.clone()), touched()]],
        "the stroke and the Space are one batch"
    );
    let after = ink(&lib);

    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(5000)),
        Some(caret(at(1, 1))),
        "undo returns the selection from before the stroke"
    );
    assert_eq!(ink(&lib), before, "the stroke is gone");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::StrokeRemoved {
                space: space_id(),
                id: new.id()
            },
            Change::Space(space_at(5000))
        ]],
        "undo persists the removal"
    );
    lib.redo(space_id(), Timestamp::from_millis(6000));
    assert_eq!(ink(&lib), after, "redo brings back the same stroke id");
}

#[test]
fn the_first_stroke_in_a_new_space_writes_its_empty_paragraph() {
    let mut lib = lib_with(&[]);
    let space = lib.create_space(Layout::Pages, Timestamp::from_millis(1000));
    let start = lib.document(space).unwrap().start().unwrap();
    recorded(&mut lib);

    let edit = Edit::AddStroke {
        anchor: text_ink(start.block, 0),
        width: InkWidth::Fine,
        color: InkColor::Ink,
        points: vec![[0.0, 0.0]],
    };
    lib.edit(space, caret(start), edit, Timestamp::from_millis(2000));

    let batch = recorded(&mut lib);
    let kinds: Vec<&str> = batch[0]
        .iter()
        .map(|change| match change {
            Change::Stroke(_) => "stroke",
            Change::Block(block) if block.id() == start.block => "paragraph",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        ["stroke", "paragraph", "other"],
        "the block the stroke names is stored in the same batch"
    );
}

#[test]
fn removing_strokes_is_one_step() {
    let anchors = [0, 1, 2].map(|at| text_ink(id(1), at));
    let mut lib = lib_with_ink(&[(P, "abc")], &anchors);
    let before = ink(&lib);

    let edit = Edit::RemoveStrokes {
        ids: vec![sid(1), sid(3)],
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    assert_eq!(ink(&lib), vec![(sid(2), text_ink(id(1), 1))]);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::StrokeRemoved {
                space: space_id(),
                id: sid(1)
            },
            Change::StrokeRemoved {
                space: space_id(),
                id: sid(3)
            },
            touched()
        ]]
    );
    lib.undo(space_id(), Timestamp::from_millis(5000));
    assert_eq!(ink(&lib), before, "one undo brings both back");
}

/// Every stroke as seq, anchor, and points, in paint order and then by
/// first point, which tells pieces of one stroke apart.
fn painted(lib: &Lib) -> Vec<(u64, InkAnchor, Vec<[f32; 2]>)> {
    let mut strokes: Vec<_> = doc(lib)
        .strokes()
        .map(|s| (s.seq(), s.anchor(), s.points().to_vec()))
        .collect();
    strokes.sort_by(|a, b| (a.0, a.2[0][0]).partial_cmp(&(b.0, b.2[0][0])).unwrap());
    strokes
}

#[test]
fn cutting_a_stroke_leaves_its_pieces_in_its_place_as_one_step() {
    let mut lib = lib_with_ink(&[(P, "abc")], &[text_ink(id(1), 1), text_ink(id(1), 2)]);
    let first = doc(&lib).stroke(sid(1)).unwrap().clone();
    let before = painted(&lib);

    let edit = Edit::CutStrokes {
        cuts: vec![
            StrokeCut {
                id: sid(9),
                pieces: vec![vec![[0.0, 0.0], [1.0, 1.0]]],
            },
            StrokeCut {
                id: sid(1),
                pieces: vec![vec![[0.0, 0.0], [0.5, 0.25]], vec![[1.5, 0.75], [2.0, 1.0]]],
            },
        ],
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    let after = vec![
        (0, text_ink(id(1), 1), vec![[0.0, 0.0], [0.5, 0.25]]),
        (0, text_ink(id(1), 1), vec![[1.5, 0.75], [2.0, 1.0]]),
        (1, text_ink(id(1), 2), vec![[0.0, 0.0], [2.0, 1.0]]),
    ];
    assert_eq!(
        painted(&lib),
        after,
        "both pieces keep stroke 1's anchor and seq, and the missing stroke 9 is passed over"
    );
    let kept = seq_zero(
        lib.document(space_id())
            .unwrap()
            .strokes()
            .cloned()
            .collect(),
    );
    assert_eq!(
        kept.iter()
            .map(|s| (s.width(), s.color(), s.id() == sid(1)))
            .collect::<Vec<_>>(),
        vec![(InkWidth::Medium, InkColor::Ink, false); 2],
        "with its width and colour, as new strokes"
    );
    let batch = recorded(&mut lib);
    assert_eq!(batch.len(), 1, "one batch");
    assert_eq!(
        batch[0][0],
        Change::StrokeRemoved {
            space: space_id(),
            id: sid(1)
        }
    );
    let written = batch[0][1..3]
        .iter()
        .map(|c| match c {
            Change::Stroke(s) => s.clone(),
            other => panic!("not a stroke: {other:?}"),
        })
        .collect();
    assert_eq!(
        seq_zero(written),
        kept,
        "the pieces are written as they are"
    );
    assert_eq!(batch[0][3..], [touched()]);

    lib.undo(space_id(), Timestamp::from_millis(10_000))
        .unwrap();
    assert_eq!(
        painted(&lib),
        before,
        "one undo brings the stroke back whole"
    );
    assert_eq!(
        doc(&lib).stroke(sid(1)),
        Some(&first),
        "with its own id and points"
    );
    lib.redo(space_id(), Timestamp::from_millis(11_000))
        .unwrap();
    assert_eq!(painted(&lib), after, "redo cuts it again");
    assert_eq!(
        seq_zero(doc(&lib).strokes().cloned().collect()),
        kept,
        "into the same pieces, ids and all"
    );
}

/// The strokes of seq 0, by first point.
fn seq_zero(strokes: Vec<Stroke>) -> Vec<Stroke> {
    let mut strokes: Vec<Stroke> = strokes.into_iter().filter(|s| s.seq() == 0).collect();
    strokes.sort_by(|a, b| a.points()[0][0].total_cmp(&b.points()[0][0]));
    strokes
}

#[test]
fn a_cut_with_no_pieces_erases_whole_and_one_naming_only_missing_strokes_is_no_step() {
    let mut lib = lib_with_ink(&[(P, "abc")], &[text_ink(id(1), 1), text_ink(id(1), 2)]);
    let cut = |id, pieces| Edit::CutStrokes {
        cuts: vec![StrokeCut { id, pieces }],
    };

    assert_eq!(
        apply_at(
            &mut lib,
            caret(at(1, 0)),
            cut(sid(1), vec![vec![[0.0, f32::NAN]]])
        ),
        None,
        "a piece that isn't finite"
    );
    assert_eq!(
        apply_at(&mut lib, caret(at(1, 0)), cut(sid(1), vec![vec![]])),
        None,
        "a piece of no points"
    );
    apply_at(&mut lib, caret(at(1, 0)), cut(sid(9), vec![]));
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is saved for those"
    );
    apply_at(&mut lib, caret(at(1, 0)), cut(sid(2), vec![]));
    assert_eq!(ink(&lib), vec![(sid(1), text_ink(id(1), 1))]);
    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(10_000)),
        Some(caret(at(1, 0))),
        "the whole erase was the only step"
    );
    assert_eq!(lib.undo(space_id(), Timestamp::from_millis(11_000)), None);
}

#[test]
fn replacing_strokes_gives_them_new_anchors_and_points() {
    let mut lib = lib_with_ink(&[(P, "ab"), (P, "cd")], &[text_ink(id(1), 0)]);

    let edit = Edit::ReplaceStrokes {
        strokes: vec![StrokePlacement {
            id: sid(1),
            anchor: margin_ink(id(2), 1),
            points: vec![[5.0, 6.0], [7.0, 8.0]],
        }],
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    let placed = Stroke::from_stored(
        sid(1),
        space_id(),
        margin_ink(id(2), 1),
        InkWidth::Medium,
        InkColor::Ink,
        0,
        vec![[5.0, 6.0], [7.0, 8.0]],
    )
    .unwrap();
    assert_eq!(
        recorded(&mut lib),
        vec![vec![Change::Stroke(placed), touched()]],
        "width, colour, and seq are kept"
    );
    type_text(&mut lib, at(2, 0), "x", InsertBy::Typing);
    assert_eq!(
        ink(&lib),
        vec![(sid(1), margin_ink(id(2), 2))],
        "the moved stroke follows its new block"
    );
}

#[test]
fn stroke_edits_that_name_missing_things_or_bad_points_change_nothing() {
    let mut lib = lib_with_ink(&[(P, "a\u{e9}")], &[text_ink(id(1), 0)]);
    let rejected = [
        Edit::AddStroke {
            anchor: text_ink(id(1), 0),
            width: InkWidth::Fine,
            color: InkColor::Blue,
            points: vec![[0.0, f32::NAN]],
        },
        Edit::AddStroke {
            anchor: text_ink(id(9), 0),
            width: InkWidth::Fine,
            color: InkColor::Blue,
            points: vec![[0.0, 0.0]],
        },
        Edit::RemoveStrokes {
            ids: vec![sid(1), sid(9)],
        },
        Edit::ReplaceStrokes {
            strokes: vec![StrokePlacement {
                id: sid(1),
                anchor: text_ink(id(1), 1),
                points: vec![],
            }],
        },
    ];
    for edit in rejected {
        assert_eq!(
            apply_at(&mut lib, caret(at(1, 0)), edit.clone()),
            None,
            "{edit:?}"
        );
    }
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is saved"
    );

    let edit = Edit::ReplaceStrokes {
        strokes: vec![StrokePlacement {
            id: sid(1),
            anchor: text_ink(id(1), 2),
            points: vec![[1.0, 1.0]],
        }],
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(1), 1))],
        "an offset inside the accented letter floors to its start"
    );
}

#[test]
fn strokes_and_text_share_one_history() {
    let mut lib = lib_with(&[(P, "")]);
    let typing = |lib: &mut Lib, at_offset: u32, text: &str, now: i64| {
        let point = at(1, at_offset);
        let edit = Edit::Insert {
            range: range(lib, point, point),
            text: text.into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        };
        lib.edit(space_id(), caret(point), edit, Timestamp::from_millis(now));
    };
    typing(&mut lib, 0, "a", 1000);
    let edit = Edit::AddStroke {
        anchor: text_ink(id(1), 0),
        width: InkWidth::Fine,
        color: InkColor::Green,
        points: vec![[1.0, 2.0]],
    };
    lib.edit(
        space_id(),
        caret(at(1, 1)),
        edit,
        Timestamp::from_millis(1100),
    );
    typing(&mut lib, 1, "b", 1200);

    let undo = |lib: &mut Lib, now| {
        let selection = lib.undo(space_id(), Timestamp::from_millis(now));
        (
            selection,
            blocks(lib)[0].1.clone(),
            doc(lib).strokes().len(),
        )
    };
    assert_eq!(
        undo(&mut lib, 5000),
        (Some(caret(at(1, 1))), "a".to_owned(), 1),
        "the stroke ended the typing step, so \"b\" is its own"
    );
    assert_eq!(
        undo(&mut lib, 5100),
        (Some(caret(at(1, 1))), "a".to_owned(), 0),
        "then the stroke"
    );
    assert_eq!(
        undo(&mut lib, 5200),
        (Some(caret(at(1, 0))), String::new(), 0),
        "then the typing"
    );
}

#[test]
fn the_ink_revision_changes_with_every_stroke_and_only_then() {
    let mut lib = lib_with_ink(&[(P, "ab"), (P, "cd")], &[text_ink(id(1), 1)]);
    let mut revs = vec![doc(&lib).ink_rev()];
    let mut step = |lib: &mut Lib, what: &str, changes: bool| {
        let rev = doc(lib).ink_rev();
        assert_eq!(
            rev != *revs.last().unwrap(),
            changes,
            "{what} {} the ink revision",
            if changes { "changes" } else { "keeps" }
        );
        revs.push(rev);
    };

    type_text(&mut lib, at(2, 0), "x", InsertBy::Typing);
    step(&mut lib, "typing in a block without ink", false);
    type_text(&mut lib, at(1, 0), "y", InsertBy::Typing);
    step(&mut lib, "typing before an anchor", true);
    let edit = Edit::AddStroke {
        anchor: text_ink(id(2), 0),
        width: InkWidth::Fine,
        color: InkColor::Ink,
        points: vec![[0.0, 0.0]],
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    step(&mut lib, "a new stroke", true);
    let edit = Edit::RemoveStrokes { ids: vec![sid(1)] };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    step(&mut lib, "erasing", true);
    lib.undo(space_id(), Timestamp::from_millis(9000));
    step(&mut lib, "undoing the erase", true);
    let edit = Edit::ToggleMark {
        range: range(&lib, at(2, 0), at(2, 1)),
        mark: Mark::Bold,
    };
    apply_at(&mut lib, caret(at(2, 0)), edit);
    step(&mut lib, "a mark", false);
}
