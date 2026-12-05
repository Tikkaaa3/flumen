use super::fixture::*;
use super::*;
use crate::{
    BlockKind, DeleteBy, HeadingLevel, InsertBy, Mark, MarkSet, MarkSpan, Point, Selection,
};

#[test]
fn typing_persists_the_block_and_the_space() {
    let mut lib = lib_with(&[(P, "helo")]);

    let selection = type_text(&mut lib, at(1, 3), "l", InsertBy::Typing);

    assert_eq!(
        selection,
        Some(caret(at(1, 4))),
        "the caret follows the text"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], P, "hello"), touched()]],
        "one batch with the block and the Space"
    );
}

#[test]
fn pasting_the_same_text_over_a_selection_collapses_it_and_saves_nothing() {
    let mut lib = lib_with(&[(P, "abc")]);
    let selected = Selection {
        anchor: at(1, 1),
        head: at(1, 2),
    };

    let edit = Edit::Insert {
        range: range(&lib, at(1, 1), at(1, 2)),
        text: "b".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    };
    let selection = apply_at(&mut lib, selected, edit);

    assert_eq!(
        selection,
        Some(caret(at(1, 2))),
        "the caret lands after the pasted text"
    );
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new(), "no batch");
    assert_eq!(lib.undo(space_id(), NOW), None, "no undo step");
}

#[test]
fn typed_text_takes_the_marks_it_is_given() {
    let mut lib = lib_with(&[(P, "ab")]);
    let bold = MarkSet::EMPTY.with(Mark::Bold, true);

    let edit = Edit::Insert {
        range: range(&lib, at(1, 1), at(1, 1)),
        text: "XY".into(),
        marks: bold,
        by: InsertBy::Typing,
    };
    apply_at(&mut lib, caret(at(1, 1)), edit);

    let spans = [MarkSpan {
        start: 1,
        end: 3,
        mark: Mark::Bold,
    }];
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Block(block(id(1), &[0x10], P, "aXYb", &spans)),
            touched()
        ]],
        "the inserted bytes are bold"
    );
}

#[test]
fn enter_in_the_middle_keeps_the_id_on_the_first_part() {
    let mut lib = lib_with(&[(P, "Hello world"), (P, "next")]);

    let selection = enter(&mut lib, at(1, 5));

    let new = id_at(&lib, 1);
    assert_eq!(
        selection,
        Some(caret(Point {
            block: new,
            offset: 0
        })),
        "the caret starts the new block"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "Hello"),
            made(new, &[0x11], P, " world"),
            touched()
        ]],
        "the first part keeps id 1, the tail gets a key between its neighbours"
    );
}

#[test]
fn enter_at_the_start_inserts_the_empty_block_before() {
    let mut lib = lib_with(&[(P, "Hello")]);

    let selection = enter(&mut lib, at(1, 0));

    let new = id_at(&lib, 0);
    assert_eq!(
        selection,
        Some(caret(at(1, 0))),
        "the caret stays with the text"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![made(new, &[0x08], P, ""), touched()]],
        "only the new block is written, and the text keeps id 1"
    );
}

#[test]
fn enter_continues_lists_and_checklists() {
    let mut lib = lib_with(&[(BULLET, "a"), (BlockKind::Check { done: true }, "b")]);

    enter(&mut lib, at(1, 1));
    let bullet = id_at(&lib, 1);
    enter(&mut lib, at(2, 1));
    let check = id_at(&lib, 3);

    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![made(bullet, &[0x11], BULLET, ""), touched()],
            vec![made(check, &[0x21], BlockKind::Check { done: false }, "")],
        ],
        "a bullet continues, and a new checklist item is not done"
    );
}

#[test]
fn enter_in_a_heading_makes_a_paragraph() {
    let mut lib = lib_with(&[(H1, "Title")]);

    enter(&mut lib, at(1, 2));

    let new = id_at(&lib, 1);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], H1, "Ti"),
            made(new, &[0x11], P, "tle"),
            touched()
        ]],
        "the tail is a paragraph"
    );
}

#[test]
fn enter_on_an_empty_item_or_heading_makes_it_a_paragraph() {
    for kind in [
        BULLET,
        BlockKind::Numbered,
        BlockKind::Check { done: true },
        H1,
        BlockKind::Card,
    ] {
        let mut lib = lib_with(&[(kind, "")]);

        let selection = enter(&mut lib, at(1, 0));

        assert_eq!(
            selection,
            Some(caret(at(1, 0))),
            "{kind:?}: the caret stays"
        );
        assert_eq!(
            recorded(&mut lib),
            vec![vec![changed(id(1), &[0x10], P, ""), touched()]],
            "{kind:?} becomes a paragraph and no block is added"
        );
    }
}

#[test]
fn enter_in_code_adds_a_line_and_twice_at_the_end_leaves_it() {
    let mut lib = lib_with(&[(CODE, "ab")]);

    let selection = enter(&mut lib, at(1, 1));

    assert_eq!(selection, Some(caret(at(1, 2))), "after the line break");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], CODE, "a\nb"), touched()]],
        "the code block gains a line"
    );

    enter(&mut lib, at(1, 3));
    let selection = enter(&mut lib, at(1, 4));

    let new = id_at(&lib, 1);
    assert_eq!(
        selection,
        Some(caret(Point {
            block: new,
            offset: 0
        })),
        "the caret is in a new paragraph"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![changed(id(1), &[0x10], CODE, "a\nb\n")],
            vec![
                changed(id(1), &[0x10], CODE, "a\nb"),
                made(new, &[0x11], P, "")
            ],
        ],
        "Enter on the empty last line removes it and starts a paragraph"
    );
}

#[test]
fn backspace_at_the_start_of_a_list_item_makes_a_paragraph() {
    let mut lib = lib_with(&[(P, "x"), (BULLET, "item")]);

    let selection = backspace_at_start(&mut lib, 2);

    assert_eq!(selection, Some(caret(at(2, 0))), "the caret stays");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(2), &[0x20], P, "item"), touched()]],
        "the item becomes a paragraph"
    );
}

#[test]
fn backspace_at_the_start_of_a_paragraph_merges_into_the_block_above() {
    let mut lib = lib_with(&[(H1, "Head"), (P, "line")]);

    let selection = backspace_at_start(&mut lib, 2);

    assert_eq!(
        selection,
        Some(caret(at(1, 4))),
        "the caret sits at the seam"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(2)),
            changed(id(1), &[0x10], H1, "Headline"),
            touched()
        ]],
        "the block above keeps its id and kind"
    );
    let mut first = lib_with(&[(P, "only")]);
    assert_eq!(
        backspace_at_start(&mut first, 1),
        Some(caret(at(1, 0))),
        "nothing above the first block, so the caret stays"
    );
    assert_eq!(
        recorded(&mut first),
        Vec::<Vec<Change>>::new(),
        "nothing is recorded"
    );
}

#[test]
fn backspace_at_the_start_of_code_splits_its_lines_into_paragraphs() {
    let mut lib = lib_with(&[(CODE, "x\ny"), (P, "after")]);

    backspace_at_start(&mut lib, 1);

    let new = id_at(&lib, 1);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "x"),
            made(new, &[0x11], P, "y"),
            touched()
        ]],
        "each line is its own paragraph"
    );
}

#[test]
fn ctrl_enter_toggles_done_on_a_checklist_item_only() {
    let mut lib = lib_with(&[(BlockKind::Check { done: false }, "milk"), (P, "text")]);

    let selection = apply_at(&mut lib, caret(at(1, 2)), Edit::ToggleDone { block: id(1) });

    assert_eq!(selection, Some(caret(at(1, 2))), "the selection is kept");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], BlockKind::Check { done: true }, "milk"),
            touched()
        ]],
        "the item is done"
    );
    assert_eq!(
        apply_at(&mut lib, caret(at(2, 0)), Edit::ToggleDone { block: id(2) }),
        Some(caret(at(2, 0))),
        "a paragraph has nothing to toggle"
    );
}

#[test]
fn set_kind_converts_every_touched_block_and_splits_code_lines() {
    let mut lib = lib_with(&[(P, "a"), (CODE, "x\nyz"), (P, "b"), (P, "c")]);
    let selection = Selection {
        anchor: at(1, 0),
        head: at(2, 4),
    };

    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(3, 0)),
        kind: BULLET,
    };
    let after = apply_at(&mut lib, selection, edit);

    let line = id_at(&lib, 2);
    assert_eq!(
        after,
        Some(Selected::Text(Selection {
            anchor: at(1, 0),
            head: Point {
                block: line,
                offset: 2
            }
        })),
        "a point on the code's second line moves to that line's block"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], BULLET, "a"),
            changed(id(2), &[0x20], BULLET, "x"),
            made(line, &[0x21], BULLET, "yz"),
            changed(id(3), &[0x30], BULLET, "b"),
            touched()
        ]],
        "block 4 is untouched"
    );
}

#[test]
fn set_kind_to_code_clears_marks_and_joins_nothing() {
    let spans = [MarkSpan {
        start: 0,
        end: 2,
        mark: Mark::Italic,
    }];
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            ui: UiState::new(Page::Spaces, Some(space_id())),
            open_document: Some(
                Document::pages(
                    space_id(),
                    vec![
                        block(id(1), &[0x10], P, "ab", &spans),
                        block(id(2), &[0x20], P, "cd", &[]),
                    ],
                    vec![],
                )
                .unwrap(),
            ),
            ..Snapshot::default()
        },
        vec![],
        Timestamp::from_millis(0),
    );

    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(2, 1)),
        kind: CODE,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], CODE, "ab"),
            changed(id(2), &[0x20], CODE, "cd"),
            touched()
        ]],
        "two code blocks, no marks"
    );
}

#[test]
fn set_kind_to_code_over_several_blocks_keeps_each_code_language() {
    let rust = BlockKind::Code(crate::CodeLang::Rust);
    let python = BlockKind::Code(crate::CodeLang::Python);
    let mut lib = lib_with(&[(rust, "fn"), (P, "mid"), (python, "def")]);

    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(3, 1)),
        kind: rust,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(2), &[0x20], rust, "mid"), touched()]],
        "the paragraph becomes code, and the Python block stays Python"
    );

    let edit = Edit::SetKind {
        range: range(&lib, at(3, 0), at(3, 0)),
        kind: rust,
    };
    apply_at(&mut lib, caret(at(3, 0)), edit);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(3), &[0x30], rust, "def")]],
        "one block alone takes the language asked for"
    );
}

#[test]
fn toggle_mark_adds_unless_everything_has_it_and_skips_code() {
    let mut lib = lib_with(&[(P, "abc"), (CODE, "x"), (P, "def")]);
    let toggle = |lib: &Lib| Edit::ToggleMark {
        range: range(lib, at(1, 1), at(3, 2)),
        mark: Mark::Bold,
    };
    let bold = |start, end| MarkSpan {
        start,
        end,
        mark: Mark::Bold,
    };

    let edit = toggle(&lib);
    apply_at(&mut lib, caret(at(1, 1)), edit);
    let edit = toggle(&lib);
    apply_at(&mut lib, caret(at(1, 1)), edit);

    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![
                Change::Block(block(id(1), &[0x10], P, "abc", &[bold(1, 3)])),
                Change::Block(block(id(3), &[0x30], P, "def", &[bold(0, 2)])),
                touched()
            ],
            vec![
                changed(id(1), &[0x10], P, "abc"),
                changed(id(3), &[0x30], P, "def")
            ],
        ],
        "on across both paragraphs, then off, and the code block never changes"
    );
}

#[test]
fn a_range_with_no_markable_text_is_not_marked() {
    let lib = lib_with(&[(P, ""), (CODE, "x"), (P, ""), (P, "ab")]);
    let marked = |a, b| doc(&lib).marked(range(&lib, a, b), Mark::Bold);

    assert!(!marked(at(2, 0), at(2, 1)), "inside a code block");
    assert!(!marked(at(1, 0), at(3, 0)), "over empty lines and code");
}

#[test]
fn a_cross_block_delete_keeps_the_first_block() {
    let mut lib = lib_with(&[(P, "Hello"), (H1, "middle"), (BULLET, "world")]);

    let selection = delete(&mut lib, at(1, 2), at(3, 3), DeleteBy::Selection);

    assert_eq!(
        selection,
        Some(caret(at(1, 2))),
        "the caret is at the start"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(3)),
            changed(id(1), &[0x10], P, "Held"),
            removed(id(2)),
            touched()
        ]],
        "the first block keeps its id and kind and takes the tail"
    );
}

#[test]
fn deleting_into_a_code_block_places_its_lines() {
    let mut lib = lib_with(&[(P, "ab"), (CODE, "x\ny")]);

    delete(&mut lib, at(1, 2), at(2, 0), DeleteBy::Char);

    let new = id_at(&lib, 1);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            removed(id(2)),
            changed(id(1), &[0x10], P, "abx"),
            made(new, &[0x11], P, "y"),
            touched()
        ]],
        "the merged code text is split at its line breaks"
    );
}

#[test]
fn paste_keeps_the_block_it_lands_in_and_continues_its_kind() {
    let mut lib = lib_with(&[(BULLET, "ac")]);

    let selection = type_text(&mut lib, at(1, 1), "x\r\ny\0\rz", InsertBy::Paste);

    let (second, third) = (id_at(&lib, 1), id_at(&lib, 2));
    assert_eq!(
        selection,
        Some(caret(Point {
            block: third,
            offset: 1
        })),
        "the caret is after the pasted text"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], BULLET, "ax"),
            made(second, &[0x11], BULLET, "y"),
            made(third, &[0x12], BULLET, "zc"),
            touched()
        ]],
        "line breaks are normalized, NUL is dropped, and each line is a bullet"
    );
}

#[test]
fn paste_into_code_keeps_line_breaks_and_drops_marks() {
    let mut lib = lib_with(&[(CODE, "")]);

    let edit = Edit::Insert {
        range: range(&lib, at(1, 0), at(1, 0)),
        text: "a\nb".into(),
        marks: MarkSet::EMPTY.with(Mark::Bold, true),
        by: InsertBy::Paste,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    assert_eq!(
        recorded(&mut lib),
        vec![vec![made(id(1), &[0x10], CODE, "a\nb"), touched()]],
        "one code block with two lines"
    );
}

#[test]
fn markdown_shortcuts_are_a_second_batch() {
    let mut lib = lib_with(&[(P, "#")]);

    let selection = type_text(&mut lib, at(1, 1), " ", InsertBy::Typing);

    assert_eq!(
        selection,
        Some(caret(at(1, 0))),
        "the caret starts the heading"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![changed(id(1), &[0x10], P, "# "), touched()],
            vec![changed(id(1), &[0x10], H1, "")],
        ],
        "the typed space, then the conversion"
    );
}

#[test]
fn every_markdown_prefix_converts_a_paragraph() {
    let cases = [
        ("#", " ", H1),
        ("##", " ", BlockKind::Heading(HeadingLevel::Two)),
        ("###", " ", BlockKind::Heading(HeadingLevel::Three)),
        ("-", " ", BULLET),
        ("1.", " ", BlockKind::Numbered),
        ("[]", " ", BlockKind::Check { done: false }),
        ("[ ]", " ", BlockKind::Check { done: false }),
        ("``", "`", CODE),
        ("??", " ", BlockKind::Card),
    ];
    for (before, typed, kind) in cases {
        let mut lib = lib_with(&[(P, &format!("{before}rest"))]);

        type_text(
            &mut lib,
            at(1, before.len() as u32),
            typed,
            InsertBy::Typing,
        );

        // A card shows its answer line from the start.
        let text = if kind == BlockKind::Card {
            "rest\n"
        } else {
            "rest"
        };
        assert_eq!(
            blocks(&lib),
            vec![(kind, text.to_owned())],
            "{before}{typed} makes {kind:?}"
        );
    }
}

#[test]
fn shortcuts_need_typing_in_a_paragraph_after_exactly_the_prefix() {
    let cases: [(BlockKind, &str, &str, InsertBy); 4] = [
        (P, "#", " ", InsertBy::Paste),
        (P, "#", " ", InsertBy::Composition),
        (BULLET, "#", " ", InsertBy::Typing),
        (P, "a#", " ", InsertBy::Typing),
    ];
    for (kind, before, typed, by) in cases {
        let mut lib = lib_with(&[(kind, before)]);

        type_text(&mut lib, at(1, before.len() as u32), typed, by);

        assert_eq!(
            blocks(&lib),
            vec![(kind, format!("{before}{typed}"))],
            "{by:?} of {typed:?} after {before:?} in {kind:?} stays literal"
        );
        assert_eq!(recorded(&mut lib).len(), 1, "{by:?} records one batch");
    }
}

#[test]
fn a_new_pages_space_writes_its_empty_paragraph_on_the_first_edit() {
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![],
            ui: UiState::new(Page::Spaces, None),
            open_document: None,
            ..Snapshot::default()
        },
        vec![],
        Timestamp::from_millis(0),
    );
    let space = lib.create_space(Layout::Pages, Timestamp::from_millis(10));
    let batches = recorded(&mut lib);
    assert_eq!(batches.len(), 1, "one batch for the create");
    assert!(
        batches[0]
            .iter()
            .all(|c| matches!(c, Change::Space(_) | Change::Ui(_))),
        "creating writes no block: {batches:?}"
    );

    let doc = lib.document(space).unwrap();
    let placeholder = doc.start().unwrap();
    let range = doc.range(placeholder, placeholder).unwrap();
    lib.edit(space, caret(placeholder), Edit::Break { range }, NOW);

    let doc = lib.document(space).unwrap();
    let new = doc.get(1).unwrap().clone();
    let first = doc.get(0).unwrap().clone();
    assert_eq!(first.id(), placeholder.block, "the placeholder stays first");
    let space_record = lib.space(space).unwrap().clone();
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Block(new),
            Change::Block(first),
            Change::Space(space_record)
        ]],
        "Enter leaves the placeholder unchanged and still writes it"
    );
}

fn insert_at(lib: &mut Lib, from: Point, to: Point, text: &str, by: InsertBy, now: i64) {
    let edit = Edit::Insert {
        range: range(lib, from, to),
        text: text.into(),
        marks: MarkSet::EMPTY,
        by,
    };
    lib.edit(space_id(), caret(to), edit, Timestamp::from_millis(now))
        .unwrap();
}

#[test]
fn a_block_takes_the_time_its_text_began_and_keeps_it() {
    let mut lib = lib_with(&[(P, "")]);
    assert_eq!(times(&lib), [None], "a stored block has no time");

    insert_at(&mut lib, at(1, 0), at(1, 0), " ", InsertBy::Typing, 1000);
    assert_eq!(times(&lib), [None], "a space is no text");

    insert_at(&mut lib, at(1, 1), at(1, 1), "a", InsertBy::Typing, 2000);
    assert_eq!(times(&lib), [Some(2000)], "its first character");

    insert_at(&mut lib, at(1, 2), at(1, 2), "b", InsertBy::Typing, 3000);
    let whole = range(&lib, at(1, 0), at(1, 3));
    lib.edit(
        space_id(),
        caret(at(1, 3)),
        Edit::SetKind {
            range: whole,
            kind: BULLET,
        },
        Timestamp::from_millis(4000),
    )
    .unwrap();
    insert_at(&mut lib, at(1, 0), at(1, 3), "new", InsertBy::Paste, 5000);
    assert_eq!(
        (blocks(&lib), times(&lib)),
        (vec![(BULLET, "new".to_owned())], vec![Some(2000)]),
        "more text, another kind, and text typed over all of it keep the time"
    );

    insert_at(&mut lib, at(1, 0), at(1, 3), "", InsertBy::Paste, 6000);
    assert_eq!(times(&lib), [Some(2000)], "emptying it keeps the time");
    insert_at(
        &mut lib,
        at(1, 0),
        at(1, 0),
        "again",
        InsertBy::Typing,
        7000,
    );
    assert_eq!(times(&lib), [Some(7000)], "text after empty is a new start");
}

#[test]
fn a_line_opened_with_enter_carries_the_time_it_was_typed_into() {
    let mut lib = lib_with(&[(P, "first")]);
    let edit = Edit::Break {
        range: range(&lib, at(1, 5), at(1, 5)),
    };
    let after = lib
        .edit(
            space_id(),
            caret(at(1, 5)),
            edit,
            Timestamp::from_millis(1000),
        )
        .and_then(|after| after.text())
        .unwrap()
        .head;
    assert_eq!(
        times(&lib),
        [None, Some(1000)],
        "the new line is made by the Enter"
    );

    insert_at(&mut lib, after, after, "second", InsertBy::Typing, 61_000);

    assert_eq!(
        times(&lib),
        [None, Some(61_000)],
        "and takes the minute its text began"
    );
}

#[test]
fn a_paste_gives_every_block_it_makes_and_fills_one_time() {
    let mut lib = lib_with(&[(P, "kept"), (P, "")]);

    insert_at(
        &mut lib,
        at(2, 0),
        at(2, 0),
        "x\ny\nz",
        InsertBy::Paste,
        3000,
    );

    assert_eq!(
        (blocks(&lib), times(&lib)),
        (
            vec![
                (P, "kept".to_owned()),
                (P, "x".to_owned()),
                (P, "y".to_owned()),
                (P, "z".to_owned())
            ],
            vec![None, Some(3000), Some(3000), Some(3000)]
        ),
        "onto an empty line, all three lines share the paste's time"
    );

    insert_at(&mut lib, at(1, 4), at(1, 4), " a\nb", InsertBy::Paste, 4000);

    assert_eq!(
        (blocks(&lib)[..2].to_vec(), times(&lib)[..2].to_vec()),
        (
            vec![(P, "kept a".to_owned()), (P, "b".to_owned())],
            vec![None, Some(4000)]
        ),
        "into a line with text, the first line joins it and keeps its time"
    );
}

#[test]
fn undo_and_redo_restore_a_block_with_the_time_it_had() {
    let mut lib = lib_with(&[(P, "")]);
    insert_at(&mut lib, at(1, 0), at(1, 0), "a", InsertBy::Paste, 1000);

    lib.undo(space_id(), Timestamp::from_millis(2000));
    assert_eq!(
        (blocks(&lib), times(&lib)),
        (vec![(P, String::new())], vec![None]),
        "undo brings back the empty block with no time"
    );

    lib.redo(space_id(), Timestamp::from_millis(3000));
    assert_eq!(
        (blocks(&lib), times(&lib)),
        (vec![(P, "a".to_owned())], vec![Some(1000)]),
        "redo brings back the text with the time of the paste, not of the redo"
    );
}

#[test]
fn edits_to_missing_blocks_or_trashed_spaces_change_nothing() {
    let mut lib = lib_with(&[(P, "a")]);
    let stale = Point {
        block: id(9),
        offset: 0,
    };
    let valid = range(&lib, at(1, 0), at(1, 0));

    assert_eq!(
        apply_at(&mut lib, caret(stale), Edit::Break { range: valid }),
        None,
        "a selection in a missing block"
    );
    assert_eq!(
        apply_at(
            &mut lib,
            caret(at(1, 0)),
            Edit::BackspaceAtStart { block: id(9) }
        ),
        None,
        "an edit naming a missing block"
    );
    lib.trash_space(space_id(), NOW);
    recorded(&mut lib);
    assert_eq!(
        enter(&mut lib, at(1, 0)),
        None,
        "a trashed Space is read-only"
    );
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is recorded"
    );
    assert_eq!(enter(&mut lib, at(1, 0)), None, "still read-only");
}

#[test]
fn documents_attach_once_and_only_to_a_space_of_their_layout() {
    let mut lib = lib_with(&[(P, "in memory")]);
    let pages = space_id();
    let canvas = lib.create_space(Layout::Canvas, NOW);
    let new_pages = lib.create_space(Layout::Pages, NOW);

    assert!(
        !lib.needs_document(pages),
        "the snapshot's document is in memory"
    );
    assert!(
        !lib.needs_document(canvas),
        "a new Canvas Space starts with one"
    );
    assert!(
        !lib.needs_document(new_pages),
        "a new Pages Space starts with one"
    );
    let empty = lib.document(canvas).unwrap();
    assert_eq!(
        (empty.layout(), empty.iter().len(), empty.start()),
        (Layout::Canvas, 0, None),
        "a new canvas holds no block and has no start"
    );

    lib.attach_document(
        Document::pages(pages, vec![], vec![]).unwrap(),
        Timestamp::from_millis(0),
    );

    assert_eq!(
        blocks(&lib),
        vec![(P, "in memory".to_owned())],
        "a late load never replaces memory"
    );

    let mut unloaded = Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            ui: UiState::new(Page::Spaces, None),
            open_document: None,
            ..Snapshot::default()
        },
        vec![],
        Timestamp::from_millis(0),
    );
    assert!(unloaded.needs_document(pages), "not loaded yet");
    unloaded.attach_document(
        Document::canvas(pages, None, vec![], vec![], vec![]).unwrap(),
        Timestamp::from_millis(0),
    );
    assert!(
        unloaded.needs_document(pages),
        "a canvas document doesn't attach to a Pages Space"
    );
    unloaded.attach_document(
        Document::pages(pages, vec![block(id(1), &[0x10], P, "stored", &[])], vec![]).unwrap(),
        Timestamp::from_millis(0),
    );
    assert!(!unloaded.needs_document(pages), "loaded");
    assert_eq!(
        unloaded.document(pages).unwrap().get(0).unwrap().text(),
        "stored",
        "the loaded text"
    );
    assert_eq!(
        *unloaded.sink,
        Vec::<Vec<Change>>::new(),
        "attaching persists nothing"
    );
}

#[test]
fn a_typed_closing_pair_highlights_or_strikes_the_text_between() {
    for (typed, mark) in [("=", Mark::Highlight), ("~", Mark::Strike)] {
        let pair = typed.repeat(2);
        let line = format!("Say {pair}hi there{typed}");
        let mut lib = lib_with(&[(P, &line)]);
        let selection = type_text(&mut lib, at(1, line.len() as u32), typed, InsertBy::Typing);
        let block = doc(&lib).get(0).unwrap();
        assert_eq!(block.text(), "Say hi there");
        assert!(block.marks().covers(4..12, mark), "{typed}");
        assert!(!block.marks().covers(0..4, mark));
        assert_eq!(selection, Some(caret(at(1, 12))), "the caret ends the text");
    }
    // No pair, white space inside its edge, or a third `=` turns nothing.
    for line in ["a hi=", "== hi =", "a ===hi="] {
        let mut lib = lib_with(&[(P, line)]);
        type_text(&mut lib, at(1, line.len() as u32), "=", InsertBy::Typing);
        assert_eq!(doc(&lib).get(0).unwrap().text(), format!("{line}="));
    }
}
