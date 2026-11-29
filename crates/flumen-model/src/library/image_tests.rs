use std::collections::BTreeSet;
use std::num::NonZeroU32;

use super::fixture::*;
use super::*;
use crate::{
    BlockKind, DeleteBy, Image, ImageAt, ImageFit, ImageHash, ImageWidth, InkAnchor, InkColor,
    InkWidth, InsertBy, Mark, MarkSet, MarkSpan, Marks, NewImage, OrderKey, Point, Selection,
};

fn file(n: u8) -> Image {
    Image {
        hash: ImageHash::from_bytes([n; 32]),
        size: crate::PixelSize {
            width: NonZeroU32::new(640).unwrap(),
            height: NonZeroU32::new(480).unwrap(),
        },
    }
}

fn shown(n: u8, width: u16) -> BlockKind {
    BlockKind::Image {
        image: file(n),
        fit: ImageFit::Own(ImageWidth::from_stored(width).unwrap()),
    }
}

fn picture() -> BlockKind {
    shown(0xab, 320)
}

fn boxed_image(n: u8) -> BlockKind {
    BlockKind::Image {
        image: file(n),
        fit: ImageFit::Box,
    }
}

fn new_image(n: u8, width: f32) -> NewImage {
    NewImage {
        image: file(n),
        width,
    }
}

fn drawn(n: u8, anchor: InkAnchor, points: Vec<[f32; 2]>) -> Stroke {
    Stroke::from_stored(
        sid(n),
        space_id(),
        anchor,
        InkWidth::Medium,
        InkColor::Ink,
        u64::from(n) - 1,
        points,
    )
    .unwrap()
}

fn picked(boxes: &[BoxId]) -> Selected {
    Selected::Objects {
        boxes: boxes.iter().copied().collect(),
        strokes: BTreeSet::new(),
        shapes: Default::default(),
        lines: Default::default(),
    }
}

fn selection(anchor: Point, head: Point) -> Selected {
    Selected::Text(Selection { anchor, head })
}

fn delete_selection(lib: &mut Lib, anchor: Point, head: Point) -> Option<Selected> {
    let edit = Edit::Delete {
        range: range(lib, anchor, head),
        by: DeleteBy::Selection,
    };
    apply_at(lib, selection(anchor, head), edit)
}

fn delete_char(lib: &mut Lib, from: Point, to: Point) -> Option<Selected> {
    let edit = Edit::Delete {
        range: range(lib, from, to),
        by: DeleteBy::Char,
    };
    apply_at(lib, caret(from), edit)
}

fn land(lib: &mut Lib, point: Point, width: f32) -> Option<Selected> {
    let edit = Edit::AddImages {
        images: vec![new_image(1, width)],
        at: ImageAt::Text(range(lib, point, point)),
    };
    apply_at(lib, caret(point), edit)
}

type State = (Vec<Block>, Vec<Stroke>, Vec<TextBox>);

fn state(lib: &Lib) -> State {
    let doc = doc(lib);
    (
        doc.iter().map(|(block, _)| block.clone()).collect(),
        doc.strokes().cloned().collect(),
        doc.boxes().cloned().collect(),
    )
}

fn one_step(lib: &mut Lib, before: &State, was: Selected, after: &State, is: Selected) {
    let t = Timestamp::from_millis;
    assert_eq!(
        lib.undo(space_id(), t(10_000)),
        Some(was),
        "undo's selection"
    );
    assert_eq!(&state(lib), before, "one undo brings everything back");
    assert_eq!(
        lib.redo(space_id(), t(11_000)),
        Some(is),
        "redo's selection"
    );
    assert_eq!(&state(lib), after, "redo brings back the same records");
}

#[test]
fn typing_composing_or_pasting_on_a_picked_image_starts_a_paragraph_after_it() {
    let cases: [(&str, InsertBy, &[&str]); 3] = [
        ("x", InsertBy::Typing, &["x"]),
        ("か", InsertBy::Composition, &["か"]),
        ("a\nb", InsertBy::Paste, &["a", "b"]),
    ];
    for (text, by, lines) in cases {
        let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "cd")]);
        let before = state(&lib);

        let after = type_text(&mut lib, at(2, 0), text, by);

        let new: Vec<BlockId> = (0..lines.len()).map(|n| id_at(&lib, 2 + n)).collect();
        let end = Point {
            block: new[new.len() - 1],
            offset: lines[lines.len() - 1].len() as u32,
        };
        assert_eq!(
            after,
            Some(caret(end)),
            "{by:?}: the caret follows the text"
        );
        let mut expected = vec![(P, "ab".to_owned()), (picture(), String::new())];
        expected.extend(lines.iter().map(|line| (P, line.to_string())));
        expected.push((P, "cd".to_owned()));
        assert_eq!(blocks(&lib), expected, "{by:?}: the image takes no text");
        let mut batch: Vec<Change> = new
            .iter()
            .zip(lines.iter())
            .zip(1u8..)
            .map(|((id, line), n)| made(*id, &[0x20 + n], P, line))
            .collect();
        batch.push(touched());
        assert_eq!(recorded(&mut lib), vec![batch], "{by:?}: the new lines");
        let edited = state(&lib);
        one_step(&mut lib, &before, caret(at(2, 0)), &edited, caret(end));
    }
}

#[test]
fn enter_on_a_picked_image_starts_an_empty_paragraph_after_it() {
    let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "cd")]);
    let before = state(&lib);

    let after = enter(&mut lib, at(2, 0));

    let new = Point {
        block: id_at(&lib, 2),
        offset: 0,
    };
    assert_eq!(after, Some(caret(new)), "the caret starts the paragraph");
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "ab".into()),
            (picture(), String::new()),
            (P, String::new()),
            (P, "cd".into())
        ]
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![made(new.block, &[0x21], P, ""), touched()]]
    );
    let edited = state(&lib);
    one_step(&mut lib, &before, caret(at(2, 0)), &edited, caret(new));
}

#[test]
fn enter_on_a_picked_first_image_starts_the_paragraph_before_it_and_keeps_the_pick() {
    let mut lib = lib_with(&[(picture(), ""), (P, "cd")]);
    let before = state(&lib);

    let after = enter(&mut lib, at(1, 0));

    assert_eq!(after, Some(caret(at(1, 0))), "the image stays picked");
    assert_eq!(
        blocks(&lib),
        vec![
            (P, String::new()),
            (picture(), String::new()),
            (P, "cd".into())
        ],
        "a line above the image to write on"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![made(id_at(&lib, 0), &[0x08], P, ""), touched()]]
    );
    let edited = state(&lib);
    one_step(&mut lib, &before, caret(at(1, 0)), &edited, caret(at(1, 0)));
}

#[test]
fn backspace_or_delete_on_a_picked_image_removes_it_and_its_ink_lands_as_a_removed_blocks_does() {
    let lines: &[(BlockKind, &str)] = &[(P, "ab"), (picture(), ""), (P, "cd")];
    let on_image = [text_ink(id(2), 0), margin_ink(id(2), 0)];
    let shape = lib_with(lines);
    let cases = [
        (
            "Backspace",
            Edit::BackspaceAtStart { block: id(2) },
            at(1, 2),
        ),
        (
            "Delete",
            Edit::Delete {
                range: range(&shape, at(2, 0), at(3, 0)),
                by: DeleteBy::Char,
            },
            at(3, 0),
        ),
    ];
    for (key, edit, landing) in cases {
        let mut lib = lib_with_ink(lines, &on_image);
        let before = state(&lib);

        let after = apply_at(&mut lib, caret(at(2, 0)), edit);

        assert_eq!(after, Some(caret(landing)), "{key}: where the caret goes");
        assert_eq!(
            blocks(&lib),
            vec![(P, "ab".into()), (P, "cd".into())],
            "{key}: the image goes and nothing merges"
        );
        assert_eq!(
            recorded(&mut lib),
            vec![vec![
                removed(id(2)),
                Change::Stroke(stroke(1, text_ink(id(1), 2))),
                Change::Stroke(stroke(2, margin_ink(id(1), 2))),
                touched()
            ]],
            "{key}: its ink goes to the end of the block before"
        );
        let edited = state(&lib);
        one_step(&mut lib, &before, caret(at(2, 0)), &edited, caret(landing));
    }

    let mut lib = lib_with_ink(&[(P, "ab"), (picture(), "")], &[text_ink(id(2), 0)]);
    let edit = Edit::Delete {
        range: range(&lib, at(2, 0), at(2, 0)),
        by: DeleteBy::Char,
    };
    assert_eq!(
        apply_at(&mut lib, caret(at(2, 0)), edit),
        Some(caret(at(1, 2))),
        "Delete on a last image, which has nothing after it to reach"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(2)),
            Change::Stroke(stroke(1, text_ink(id(1), 2))),
            touched()
        ]]
    );
}

#[test]
fn an_only_image_that_goes_leaves_an_empty_paragraph() {
    for delete in [false, true] {
        let mut lib = lib_with_ink(&[(picture(), "")], &[text_ink(id(1), 0)]);
        let before = state(&lib);
        let edit = if delete {
            Edit::Delete {
                range: range(&lib, at(1, 0), at(1, 0)),
                by: DeleteBy::Char,
            }
        } else {
            Edit::BackspaceAtStart { block: id(1) }
        };

        let after = apply_at(&mut lib, caret(at(1, 0)), edit);

        let new = Point {
            block: id_at(&lib, 0),
            offset: 0,
        };
        assert_eq!(after, Some(caret(new)), "delete {delete}");
        assert_eq!(blocks(&lib), vec![(P, String::new())], "delete {delete}");
        assert_eq!(
            recorded(&mut lib),
            vec![vec![
                made(new.block, &[0x11], P, ""),
                removed(id(1)),
                Change::Stroke(stroke(1, text_ink(new.block, 0))),
                touched()
            ]],
            "delete {delete}: the ink lands on the new paragraph"
        );
        let edited = state(&lib);
        one_step(&mut lib, &before, caret(at(1, 0)), &edited, caret(new));
    }
}

#[test]
fn backspace_at_the_start_of_a_paragraph_after_an_image_picks_it_and_an_empty_one_goes() {
    let mut lib = lib_with_ink(
        &[(P, "ab"), (picture(), ""), (P, "")],
        &[margin_ink(id(3), 0)],
    );
    let before = state(&lib);

    assert_eq!(
        backspace_at_start(&mut lib, 3),
        Some(caret(at(2, 0))),
        "the image is picked"
    );
    assert_eq!(
        blocks(&lib),
        vec![(P, "ab".into()), (picture(), String::new())],
        "the empty paragraph goes"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(3)),
            Change::Stroke(stroke(1, margin_ink(id(2), 0))),
            touched()
        ]],
        "its ink lands on the image"
    );
    let edited = state(&lib);
    one_step(&mut lib, &before, caret(at(3, 0)), &edited, caret(at(2, 0)));

    let mut lib = lib_with(&[(picture(), ""), (P, "cd")]);
    let before = state(&lib);
    assert_eq!(
        backspace_at_start(&mut lib, 2),
        Some(caret(at(1, 0))),
        "the image is picked"
    );
    assert_eq!(state(&lib), before, "nothing merges into the image");
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new(), "no batch");
    assert_eq!(
        lib.undo(space_id(), Timestamp::from_millis(10_000)),
        None,
        "and no undo step"
    );

    let mut lib = lib_with(&[(picture(), ""), (H1, "cd")]);
    assert_eq!(backspace_at_start(&mut lib, 2), Some(caret(at(2, 0))));
    assert_eq!(
        blocks(&lib)[1],
        (P, "cd".to_owned()),
        "a heading first becomes a paragraph, as at the start of the document"
    );
}

#[test]
fn delete_at_the_end_of_the_block_before_an_image_picks_it() {
    for text in ["ab", ""] {
        let mut lib = lib_with(&[(P, text), (picture(), "")]);
        let before = state(&lib);
        let end = at(1, text.len() as u32);

        assert_eq!(
            delete_char(&mut lib, end, at(2, 0)),
            Some(caret(at(2, 0))),
            "{text:?}: the image is picked"
        );
        assert_eq!(state(&lib), before, "{text:?}: nothing merges into it");
        assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new(), "{text:?}");
    }
}

#[test]
fn text_over_a_selection_that_ends_on_an_image_goes_where_the_selection_began() {
    let cases: [(&str, InsertBy, &str); 2] = [
        ("x", InsertBy::Typing, "abx"),
        ("か", InsertBy::Composition, "abか"),
    ];
    for (text, by, line) in cases {
        let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "cd")]);
        let edit = Edit::Insert {
            range: range(&lib, at(1, 2), at(2, 0)),
            text: text.into(),
            marks: MarkSet::EMPTY,
            by,
        };
        assert_eq!(
            apply_at(&mut lib, selection(at(1, 2), at(2, 0)), edit),
            Some(caret(at(1, line.len() as u32))),
            "{by:?}: the caret follows the text"
        );
        assert_eq!(
            blocks(&lib),
            vec![
                (P, line.to_owned()),
                (picture(), String::new()),
                (P, "cd".into())
            ],
            "{by:?}: the text joins the line the selection began on"
        );
    }

    let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "cd")]);
    let edit = Edit::Break {
        range: range(&lib, at(1, 2), at(2, 0)),
    };
    let after = apply_at(&mut lib, selection(at(1, 2), at(2, 0)), edit);
    let new = Point {
        block: id_at(&lib, 1),
        offset: 0,
    };
    assert_eq!(after, Some(caret(new)));
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "ab".into()),
            (P, String::new()),
            (picture(), String::new()),
            (P, "cd".into())
        ],
        "Enter starts a line where the selection began"
    );

    let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "cd")]);
    let before = state(&lib);
    assert_eq!(
        delete_selection(&mut lib, at(1, 2), at(2, 0)),
        Some(caret(at(2, 0))),
        "Delete over it removes nothing and picks the image"
    );
    assert_eq!(state(&lib), before);
}

#[test]
fn a_range_over_an_image_removes_it_whole_and_text_never_merges_into_or_out_of_it() {
    let mut lib = lib_with_ink(
        &[(P, "ab"), (picture(), ""), (P, "cd")],
        &[text_ink(id(2), 0)],
    );
    let before = state(&lib);
    assert_eq!(
        delete_selection(&mut lib, at(1, 1), at(3, 1)),
        Some(caret(at(1, 1)))
    );
    assert_eq!(
        blocks(&lib),
        vec![(P, "ad".into())],
        "the image goes whole, and the text on either side joins"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(2)),
            Change::Stroke(stroke(1, text_ink(id(1), 1))),
            removed(id(3)),
            changed(id(1), &[0x10], P, "ad"),
            touched()
        ]],
        "the image's ink lands where the range started"
    );
    let edited = state(&lib);
    one_step(
        &mut lib,
        &before,
        selection(at(1, 1), at(3, 1)),
        &edited,
        caret(at(1, 1)),
    );

    let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "hello")]);
    assert_eq!(
        delete_selection(&mut lib, at(2, 0), at(3, 2)),
        Some(caret(at(3, 0))),
        "a range that starts on an image starts at the next text"
    );
    assert_eq!(
        blocks(&lib),
        vec![(P, "ab".into()), (P, "llo".into())],
        "no text merges across where the image was"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(2)),
            changed(id(3), &[0x30], P, "llo"),
            touched()
        ]]
    );

    let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "cd")]);
    assert_eq!(
        delete_selection(&mut lib, at(1, 1), at(2, 0)),
        Some(caret(at(1, 1)))
    );
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "a".into()),
            (picture(), String::new()),
            (P, "cd".into())
        ],
        "a range that ends on an image stops before it"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], P, "a"), touched()]]
    );

    let mut lib = lib_with(&[
        (P, "ab"),
        (shown(1, 320), ""),
        (shown(2, 320), ""),
        (P, "cd"),
    ]);
    let before = state(&lib);
    assert_eq!(
        delete_selection(&mut lib, at(2, 0), at(3, 0)),
        Some(caret(at(3, 0))),
        "a range of images alone picks the image it ends on"
    );
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "ab".into()),
            (shown(2, 320), String::new()),
            (P, "cd".into())
        ]
    );
    assert_eq!(recorded(&mut lib), vec![vec![removed(id(2)), touched()]]);
    let edited = state(&lib);
    one_step(
        &mut lib,
        &before,
        selection(at(2, 0), at(3, 0)),
        &edited,
        caret(at(3, 0)),
    );
}

#[test]
fn a_range_to_the_end_of_the_document_covers_a_last_image() {
    let mut lib = lib_with_ink(&[(P, "ab"), (picture(), "")], &[text_ink(id(2), 0)]);
    let before = state(&lib);
    assert_eq!(
        delete_selection(&mut lib, at(1, 0), at(2, 0)),
        Some(caret(at(1, 0))),
        "Ctrl+A then Delete"
    );
    assert_eq!(blocks(&lib), vec![(P, String::new())], "the image goes too");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(2)),
            Change::Stroke(stroke(1, text_ink(id(1), 0))),
            changed(id(1), &[0x10], P, ""),
            touched()
        ]]
    );
    let edited = state(&lib);
    one_step(
        &mut lib,
        &before,
        selection(at(1, 0), at(2, 0)),
        &edited,
        caret(at(1, 0)),
    );

    let mut lib = lib_with(&[(P, "ab"), (picture(), "")]);
    let edit = Edit::Insert {
        range: range(&lib, at(1, 1), at(2, 0)),
        text: "x".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Typing,
    };
    assert_eq!(
        apply_at(&mut lib, selection(at(1, 1), at(2, 0)), edit),
        Some(caret(at(1, 2)))
    );
    assert_eq!(
        blocks(&lib),
        vec![(P, "ax".into())],
        "Shift+End to the end, then typing, replaces the image too"
    );

    let mut lib = lib_with(&[(shown(1, 320), ""), (shown(2, 320), "")]);
    let after = delete_selection(&mut lib, at(1, 0), at(2, 0));
    let new = Point {
        block: id_at(&lib, 0),
        offset: 0,
    };
    assert_eq!(
        (after, blocks(&lib)),
        (Some(caret(new)), vec![(P, String::new())]),
        "a document of images alone leaves an empty paragraph"
    );
}

#[test]
fn kinds_marks_and_done_over_a_span_skip_images() {
    let mut lib = lib_with(&[(P, "ab"), (picture(), ""), (P, "cd")]);
    let span = selection(at(1, 0), at(3, 2));
    let whole = range(&lib, at(1, 0), at(3, 2));
    let before = state(&lib);

    apply_at(
        &mut lib,
        span.clone(),
        Edit::SetKind {
            range: whole,
            kind: H1,
        },
    );
    assert_eq!(
        blocks(&lib),
        vec![
            (H1, "ab".into()),
            (picture(), String::new()),
            (H1, "cd".into())
        ],
        "a kind skips the image"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], H1, "ab"),
            changed(id(3), &[0x30], H1, "cd"),
            touched()
        ]]
    );
    let edited = state(&lib);
    one_step(&mut lib, &before, span.clone(), &edited, span.clone());
    recorded(&mut lib);

    let bold = |n: u8, text: &str| {
        let spans = [MarkSpan {
            start: 0,
            end: 2,
            mark: Mark::Bold,
        }];
        Change::Block(block(id(n), &[n * 0x10], H1, text, &spans))
    };
    let mark = Edit::ToggleMark {
        range: whole,
        mark: Mark::Bold,
    };
    apply_at(&mut lib, span.clone(), mark.clone());
    assert_eq!(
        recorded(&mut lib),
        vec![vec![bold(1, "ab"), bold(3, "cd")]],
        "a mark skips the image"
    );
    apply_at(&mut lib, span.clone(), mark);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], H1, "ab"),
            changed(id(3), &[0x30], H1, "cd")
        ]],
        "the text alone is all marked, so a second toggle removes the mark"
    );

    let before = state(&lib);
    assert_eq!(
        apply_at(&mut lib, caret(at(2, 0)), Edit::ToggleDone { block: id(2) }),
        Some(caret(at(2, 0))),
        "done on an image does nothing"
    );
    let to_image = Edit::SetKind {
        range: range(&lib, at(1, 0), at(1, 0)),
        kind: picture(),
    };
    assert_eq!(
        apply_at(&mut lib, caret(at(1, 0)), to_image),
        None,
        "nothing becomes an image"
    );
    assert_eq!(state(&lib), before);
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn no_text_range_reaches_into_an_image_box() {
    let mut lib = canvas_with(&[&[(boxed_image(1), "")], &[(P, "ab")]]);
    let on_image = range(&lib, at(1, 0), at(1, 0));
    let typed = |text: &str, by| Edit::Insert {
        range: on_image,
        text: text.into(),
        marks: MarkSet::EMPTY,
        by,
    };
    let refused = [
        typed("x", InsertBy::Typing),
        typed("x", InsertBy::Composition),
        typed("x\ny", InsertBy::Paste),
        Edit::Delete {
            range: on_image,
            by: DeleteBy::Char,
        },
        Edit::Break { range: on_image },
        Edit::BackspaceAtStart { block: id(1) },
        Edit::SetKind {
            range: on_image,
            kind: H1,
        },
        Edit::ToggleMark {
            range: on_image,
            mark: Mark::Bold,
        },
        Edit::AddImages {
            images: vec![new_image(2, 100.0)],
            at: ImageAt::Text(on_image),
        },
    ];
    for edit in refused {
        assert_eq!(
            apply_at(&mut lib, caret(at(1, 0)), edit.clone()),
            None,
            "{edit:?}"
        );
    }
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new(), "no batch");
    assert_eq!(
        type_text(&mut lib, at(2, 2), "c", InsertBy::Typing),
        Some(caret(at(2, 3))),
        "the text box beside it still takes text"
    );
    assert_eq!(
        boxed_blocks(&lib),
        vec![(Some(bx(1)), String::new()), (Some(bx(2)), "abc".into())]
    );
}

#[test]
fn canvas_images_get_a_box_each_above_every_box_and_come_in_picked() {
    let mut lib = canvas_with(&[&[(P, "old")]]);
    let before = state(&lib);
    let edit = Edit::AddImages {
        images: vec![new_image(1, 4.0), new_image(2, 2000.0)],
        at: ImageAt::Canvas(vec![[10.0, 20.0], [10.0, 524.0]]),
    };

    let after = apply_at(&mut lib, Selected::Nothing, edit);

    let (first, second) = (id_at(&lib, 1), id_at(&lib, 2));
    let in_box = |id| doc(&lib).block(id).unwrap().textbox().unwrap();
    let (a, b) = (in_box(first), in_box(second));
    assert_eq!(after, Some(picked(&[a, b])), "both new boxes are picked");
    let made_box = |id, origin, width, seq| {
        Change::TextBox(TextBox::from_stored(id, space_id(), origin, width, seq).unwrap())
    };
    let image_in = |id, order: u8, n, textbox| {
        let block = Block::from_stored(
            id,
            space_id(),
            Some(textbox),
            OrderKey::from_bytes(vec![order]).unwrap(),
            boxed_image(n),
            String::new(),
            Marks::default(),
            Some(NOW),
        );
        Change::Block(block.unwrap())
    };
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            made_box(a, [10.0, 20.0], 16.0, 1),
            image_in(first, 0x11, 1, a),
            made_box(b, [10.0, 524.0], 1600.0, 2),
            image_in(second, 0x12, 2, b),
            canvas_touched(),
        ]],
        "one batch: each box at its place, kept to 16..=1600, above the stored box"
    );
    let edited = state(&lib);
    one_step(
        &mut lib,
        &before,
        Selected::Nothing,
        &edited,
        picked(&[a, b]),
    );
}

#[test]
fn added_images_need_a_place_each_and_a_finite_width() {
    let mut canvas = canvas_with(&[]);
    let mut pages = lib_with(&[(P, "ab")]);
    let here = range(&pages, at(1, 1), at(1, 1));
    let on_canvas = |origins: Vec<[f32; 2]>, widths: &[f32]| Edit::AddImages {
        images: widths
            .iter()
            .zip(1u8..)
            .map(|(w, n)| new_image(n, *w))
            .collect(),
        at: ImageAt::Canvas(origins),
    };
    let on_pages = |widths: &[f32]| Edit::AddImages {
        images: widths
            .iter()
            .zip(1u8..)
            .map(|(w, n)| new_image(n, *w))
            .collect(),
        at: ImageAt::Text(here),
    };
    let refused_on_canvas = [
        on_canvas(vec![], &[]),
        on_canvas(vec![[0.0, 0.0]], &[100.0, 100.0]),
        on_canvas(vec![[0.0, 0.0], [0.0, 9.0]], &[100.0]),
        on_canvas(vec![[f32::NAN, 0.0]], &[100.0]),
        on_canvas(vec![[0.0, 0.0]], &[f32::INFINITY]),
    ];
    for edit in refused_on_canvas {
        let added = apply_at(&mut canvas, Selected::Nothing, edit.clone());
        assert_eq!(added, None, "{edit:?}");
    }
    let refused_on_pages = [
        on_pages(&[]),
        on_pages(&[f32::NAN]),
        on_canvas(vec![[0.0, 0.0]], &[100.0]),
    ];
    for edit in refused_on_pages {
        let added = apply_at(&mut pages, caret(at(1, 1)), edit.clone());
        assert_eq!(added, None, "{edit:?}");
    }
    assert_eq!(
        apply_at(&mut pages, Selected::Nothing, on_pages(&[100.0])),
        None,
        "on Pages images land at a caret"
    );
    assert_eq!(
        (recorded(&mut canvas), recorded(&mut pages)),
        (vec![], vec![]),
        "nothing is saved"
    );
}

#[test]
fn resizing_an_image_box_keeps_an_images_range_and_scales_the_ink_on_it() {
    let anchors = [
        text_ink(id(1), 0),
        text_ink(id(2), 1),
        InkAnchor::Canvas { origin: [5.0, 5.0] },
    ];
    let mut lib = canvas_with_ink(&[&[(boxed_image(1), "")], &[(P, "ab")]], &anchors);
    let start = state(&lib);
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

    resize(&mut lib, bx(1), 640.0);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::TextBox(
                TextBox::from_stored(bx(1), space_id(), [100.0, 0.0], 640.0, 0).unwrap()
            ),
            Change::Stroke(drawn(1, text_ink(id(1), 0), vec![[0.0, 0.0], [4.0, 2.0]])),
            canvas_touched(),
        ]],
        "the ink on the image doubles with it at the same pen width, and no other ink moves"
    );
    let doubled = state(&lib);

    resize(&mut lib, bx(1), 4.0);
    resize(&mut lib, bx(2), 4.0);
    let width = |lib: &Lib, n| doc(lib).textbox(bx(n)).unwrap().width();
    assert_eq!(
        (width(&lib, 1), width(&lib, 2)),
        (16.0, 80.0),
        "an image box goes down to 16 and a text box to 80"
    );

    let t = Timestamp::from_millis;
    lib.undo(space_id(), t(10_000));
    lib.undo(space_id(), t(10_100));
    assert_eq!(
        state(&lib),
        doubled,
        "undo brings back the width and the ink"
    );
    lib.undo(space_id(), t(10_200));
    assert_eq!(state(&lib), start, "each resize is one step");
    lib.redo(space_id(), t(11_000));
    assert_eq!(state(&lib), doubled, "redo scales the ink again");
}

#[test]
fn resizing_a_pages_image_scales_the_ink_drawn_over_it_and_not_its_margin_ink() {
    let anchors = [text_ink(id(1), 0), margin_ink(id(1), 0), text_ink(id(2), 1)];
    let mut lib = lib_with_ink(&[(shown(1, 320), ""), (P, "ab")], &anchors);
    let before = state(&lib);
    let resize = |lib: &mut Lib, block, width| {
        apply_at(lib, caret(at(1, 0)), Edit::ResizeImage { block, width })
    };

    assert_eq!(
        resize(&mut lib, id(1), 640.4),
        Some(caret(at(1, 0))),
        "the image stays picked"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], shown(1, 640), ""),
            Change::Stroke(drawn(1, text_ink(id(1), 0), vec![[0.0, 0.0], [4.0, 2.0]])),
            touched(),
        ]],
        "rounded to whole units, and only the ink drawn over it doubles, at the same pen width"
    );
    let doubled = state(&lib);
    one_step(
        &mut lib,
        &before,
        caret(at(1, 0)),
        &doubled,
        caret(at(1, 0)),
    );

    let kind = |lib: &Lib| doc(lib).get(0).unwrap().kind();
    resize(&mut lib, id(1), 99_999.0);
    assert_eq!(kind(&lib), shown(1, 1600));
    resize(&mut lib, id(1), 2.0);
    assert_eq!(kind(&lib), shown(1, 16));
    recorded(&mut lib);
    for (block, width) in [(id(2), 100.0), (id(1), f32::NAN), (id(9), 100.0)] {
        assert_eq!(resize(&mut lib, block, width), None, "{block:?} {width}");
    }
    let mut canvas = canvas_with(&[&[(boxed_image(1), "")]]);
    let edit = Edit::ResizeImage {
        block: id(1),
        width: 100.0,
    };
    assert_eq!(
        apply_at(&mut canvas, Selected::Nothing, edit),
        None,
        "an image box resizes as a box"
    );
    assert_eq!(
        (recorded(&mut lib), recorded(&mut canvas)),
        (vec![], vec![])
    );
}

#[test]
fn pasted_images_replace_a_selection_and_the_line_splits_around_them() {
    let mut lib = lib_with(&[(P, "hello world")]);
    let before = state(&lib);
    let selected = selection(at(1, 2), at(1, 8));
    let edit = Edit::AddImages {
        images: vec![new_image(1, 320.0), new_image(2, 700.0)],
        at: ImageAt::Text(range(&lib, at(1, 2), at(1, 8))),
    };

    let after = apply_at(&mut lib, selected.clone(), edit);

    let (first, second, rest) = (id_at(&lib, 1), id_at(&lib, 2), id_at(&lib, 3));
    let start = Point {
        block: rest,
        offset: 0,
    };
    assert_eq!(after, Some(caret(start)), "typing goes on after the images");
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "he".into()),
            (shown(1, 320), String::new()),
            (shown(2, 700), String::new()),
            (P, "rld".into())
        ]
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "he"),
            made(rest, &[0x11], P, "rld"),
            made(first, &[0x10, 0x80], shown(1, 320), ""),
            made(second, &[0x10, 0x81], shown(2, 700), ""),
            touched(),
        ]],
        "one batch"
    );
    let edited = state(&lib);
    one_step(&mut lib, &before, selected, &edited, caret(start));
}

#[test]
fn images_land_before_a_line_at_its_start_and_after_a_code_block_a_card_or_a_picked_image() {
    let mut lib = lib_with(&[(P, "ab")]);
    assert_eq!(
        land(&mut lib, at(1, 0), 320.0),
        Some(caret(at(1, 0))),
        "the caret stays at the start of the line"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            made(id_at(&lib, 0), &[0x08], shown(1, 320), ""),
            touched()
        ]],
        "the image goes before the line"
    );

    let after_it: [(BlockKind, &str, u32); 3] = [
        (CODE, "x\ny", 1),
        (BlockKind::Card, "q\na", 3),
        (shown(9, 320), "", 0),
    ];
    for (kind, text, offset) in after_it {
        let mut lib = lib_with(&[(kind, text), (P, "cd")]);
        let before = state(&lib);

        let after = land(&mut lib, at(1, offset), 4000.0);

        let new = Point {
            block: id_at(&lib, 1),
            offset: 0,
        };
        assert_eq!(after, Some(caret(new)), "{kind:?}: the new image is picked");
        assert_eq!(
            recorded(&mut lib),
            vec![vec![
                made(new.block, &[0x11], shown(1, 1600), ""),
                touched()
            ]],
            "{kind:?}: the image goes after it, kept to 1,600 wide"
        );
        let edited = state(&lib);
        one_step(&mut lib, &before, caret(at(1, offset)), &edited, caret(new));
    }
}

#[test]
fn copied_text_leaves_images_out() {
    let lib = lib_with(&[(P, "ab"), (picture(), ""), (picture(), ""), (P, "cd")]);
    let copied = |a, b| doc(&lib).text_in(range(&lib, a, b));

    assert_eq!(
        copied(at(1, 1), at(4, 1)),
        "b\nc",
        "no blank line for an image"
    );
    assert_eq!(
        copied(at(2, 0), at(4, 2)),
        "cd",
        "a span that starts on one"
    );
    assert_eq!(copied(at(1, 0), at(3, 0)), "ab", "a span that ends on one");
    assert_eq!(copied(at(2, 0), at(3, 0)), "", "an image alone has no text");
}

#[test]
fn the_ime_text_over_any_range_is_as_long_as_its_utf16_offsets_say() {
    let lib = lib_with(&[(P, "ab"), (picture(), ""), (picture(), ""), (P, "cé")]);
    let doc = doc(&lib);
    let points: Vec<Point> = [
        (1, 0),
        (1, 1),
        (1, 2),
        (2, 0),
        (3, 0),
        (4, 0),
        (4, 1),
        (4, 3),
    ]
    .into_iter()
    .map(|(block, offset)| at(block, offset))
    .collect();
    for &a in &points {
        for &b in &points {
            let r = range(&lib, a, b);
            let told = doc.ime_text_in(r).encode_utf16().count();
            let counted = doc.to_utf16(r.end()) - doc.to_utf16(r.start());
            assert_eq!(told, counted, "{a:?}..{b:?}");
        }
    }
    let all = range(&lib, at(1, 0), at(4, 3));
    assert_eq!(
        doc.ime_text_in(all),
        "ab\n\n\ncé",
        "each image an empty line"
    );
    assert_eq!(doc.ime_text_in(all).encode_utf16().count(), doc.utf16_len());
    assert_eq!(
        doc.from_utf16(3),
        Some(at(2, 0)),
        "the first image's offset"
    );
    assert_eq!(doc.from_utf16(4), Some(at(3, 0)), "the second's");
}

#[test]
fn a_box_holding_an_image_is_not_empty() {
    let mut lib = canvas_with(&[&[(boxed_image(1), "")], &[(P, "")]]);
    let leave = |lib: &mut Lib, n: u8| {
        let edit = Edit::RemoveEmptyBox {
            id: bx(n),
            kept: vec![],
        };
        apply_at(lib, Selected::Nothing, edit)
    };

    assert_eq!(leave(&mut lib, 1), None, "the image box stays");
    assert!(leave(&mut lib, 2).is_some(), "the empty text box goes");
    assert_eq!(
        doc(&lib).boxes().map(|b| b.id()).collect::<Vec<_>>(),
        vec![bx(1)]
    );
}

/// The blocks' ids, in document order.
fn order_of(lib: &Lib) -> Vec<BlockId> {
    doc(lib).iter().map(|(block, _)| block.id()).collect()
}

#[test]
fn moving_a_pages_image_keeps_its_ink_and_every_other_block_as_it_was() {
    let anchors = [
        text_ink(id(2), 0),
        margin_ink(id(2), 0),
        text_ink(id(3), 1),
        margin_ink(id(1), 0),
    ];
    let mut lib = lib_with_ink(
        &[(P, "one"), (picture(), ""), (P, "two"), (P, "three")],
        &anchors,
    );
    let before = state(&lib);
    let ink_before = ink(&lib);
    let move_to = |lib: &mut Lib, block, before| {
        apply_at(lib, caret(at(2, 0)), Edit::MoveImage { block, before })
    };

    assert_eq!(
        move_to(&mut lib, id(2), Some(id(4))),
        Some(caret(at(2, 0))),
        "the moved image stays picked"
    );
    assert_eq!(order_of(&lib), vec![id(1), id(3), id(2), id(4)]);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(2), &[0x31], picture(), ""), touched()]],
        "only the image is written, with a key between its new neighbours"
    );
    assert_eq!(
        ink(&lib),
        ink_before,
        "every stroke keeps its anchor: the image's ink goes with it, the rest stays with its text"
    );
    let moved = state(&lib);
    one_step(&mut lib, &before, caret(at(2, 0)), &moved, caret(at(2, 0)));

    move_to(&mut lib, id(2), None).expect("to the end");
    assert_eq!(order_of(&lib), vec![id(1), id(3), id(4), id(2)]);
    move_to(&mut lib, id(2), Some(id(1))).expect("to the start");
    assert_eq!(order_of(&lib), vec![id(2), id(1), id(3), id(4)]);
    assert_eq!(ink(&lib), ink_before, "and still no stroke moved");
    let t = Timestamp::from_millis;
    lib.undo(space_id(), t(20_000));
    lib.undo(space_id(), t(20_100));
    assert_eq!(order_of(&lib), vec![id(1), id(3), id(2), id(4)]);
    recorded(&mut lib);

    for (block, to, why) in [
        (id(2), Some(id(4)), "where it is already, before block 4"),
        (id(2), Some(id(2)), "before itself"),
        (id(3), Some(id(1)), "a paragraph"),
        (id(9), None, "a block that isn't there"),
        (id(2), Some(id(9)), "before a block that isn't there"),
    ] {
        assert_eq!(move_to(&mut lib, block, to), None, "{why}");
    }
    let mut last = lib_with(&[(P, "one"), (picture(), "")]);
    assert_eq!(
        apply_at(
            &mut last,
            caret(at(1, 0)),
            Edit::MoveImage {
                block: id(2),
                before: None
            }
        ),
        None,
        "the last block, to the end"
    );
    let mut canvas = canvas_with(&[&[(boxed_image(1), "")], &[(P, "x")]]);
    let edit = Edit::MoveImage {
        block: id(1),
        before: Some(id(2)),
    };
    assert_eq!(
        apply_at(&mut canvas, Selected::Nothing, edit),
        None,
        "an image box moves as a box"
    );
    assert_eq!(
        (recorded(&mut lib), recorded(&mut canvas)),
        (vec![], vec![])
    );
}
