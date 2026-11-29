use super::fixture::*;
use super::*;
use crate::{BlockKind, CardParts, CodeLang, DeleteBy, InsertBy, Mark, MarkSet, MarkSpan, Point};

const CARD: BlockKind = BlockKind::Card;
const RUST: BlockKind = BlockKind::Code(CodeLang::Rust);

fn bold(start: u32, end: u32) -> MarkSpan {
    MarkSpan {
        start,
        end,
        mark: Mark::Bold,
    }
}

fn set_kind(lib: &mut Lib, a: Point, b: Point, kind: BlockKind) -> Option<Selected> {
    let edit = Edit::SetKind {
        range: range(lib, a, b),
        kind,
    };
    apply_at(lib, caret(a), edit)
}

fn undo(lib: &mut Lib) {
    lib.undo(space_id(), NOW);
}

fn redo(lib: &mut Lib) {
    lib.redo(space_id(), NOW);
}

fn owned(blocks: &[(BlockKind, &str)]) -> Vec<(BlockKind, String)> {
    blocks.iter().map(|(k, t)| (*k, (*t).to_owned())).collect()
}

#[test]
fn a_card_splits_at_its_first_line_break() {
    assert_eq!(
        CardParts::of("Q"),
        CardParts {
            question: 0..1,
            answer: None
        },
        "no line break, no answer"
    );
    assert_eq!(
        CardParts::of("Q\n"),
        CardParts {
            question: 0..1,
            answer: Some(2..2)
        },
        "an empty answer"
    );
    assert_eq!(
        CardParts::of("Qé\na\nb"),
        CardParts {
            question: 0..3,
            answer: Some(4..7)
        },
        "the answer keeps its later line breaks"
    );
    assert_eq!(
        CardParts::of(""),
        CardParts {
            question: 0..0,
            answer: None
        },
        "an empty card is an empty question"
    );
}

#[test]
fn typing_the_card_prefix_makes_a_card_as_a_second_step() {
    let mut lib = lib_with(&[(P, "??")]);

    let selection = type_text(&mut lib, at(1, 2), " ", InsertBy::Typing);

    assert_eq!(
        selection,
        Some(caret(at(1, 0))),
        "the caret starts the card"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![changed(id(1), &[0x10], P, "?? "), touched()],
            vec![changed(id(1), &[0x10], CARD, "\n")],
        ],
        "the typed space, then the conversion, with the answer line showing"
    );

    undo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(P, "?? ")]),
        "undo takes back the card"
    );
    redo(&mut lib);
    assert_eq!(blocks(&lib), owned(&[(CARD, "\n")]), "redo makes it again");
}

#[test]
fn enter_on_the_question_starts_the_answer_in_the_same_card() {
    let mut lib = lib_with(&[(CARD, "QA")]);

    let selection = enter(&mut lib, at(1, 1));

    assert_eq!(selection, Some(caret(at(1, 2))), "after the line break");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], CARD, "Q\nA"), touched()]],
        "one card, now with an answer"
    );

    undo(&mut lib);
    assert_eq!(blocks(&lib), owned(&[(CARD, "QA")]), "undo joins the lines");
    redo(&mut lib);
    assert_eq!(blocks(&lib), owned(&[(CARD, "Q\nA")]), "redo splits them");
}

#[test]
fn enter_at_the_question_end_goes_to_the_empty_answer_line_the_prefix_made() {
    let mut lib = lib_with(&[(CARD, "Q\n")]);

    let selection = enter(&mut lib, at(1, 1));

    assert_eq!(
        selection,
        Some(caret(at(1, 2))),
        "the caret starts the answer"
    );
    assert_eq!(
        blocks(&lib),
        owned(&[(CARD, "Q\n")]),
        "no second line break"
    );
    let selection = enter(&mut lib, at(1, 2));
    assert_eq!(
        blocks(&lib),
        owned(&[(CARD, "Q"), (P, "")]),
        "a second Enter leaves the card"
    );
    assert!(selection.is_some());
}

#[test]
fn enter_in_the_answer_adds_an_answer_line() {
    let mut lib = lib_with(&[(CARD, "Q\nab")]);

    let selection = enter(&mut lib, at(1, 3));

    assert_eq!(selection, Some(caret(at(1, 4))), "after the line break");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], CARD, "Q\na\nb"), touched()]],
        "the answer has two lines"
    );
}

#[test]
fn enter_on_an_empty_last_answer_line_leaves_the_card() {
    for (text, kept) in [("Q\nA\n", "Q\nA"), ("Q\n", "Q")] {
        let mut lib = lib_with(&[(CARD, text)]);

        let selection = enter(&mut lib, at(1, text.len() as u32));

        let new = id_at(&lib, 1);
        assert_eq!(
            selection,
            Some(caret(Point {
                block: new,
                offset: 0
            })),
            "{text:?}: the caret is in a new paragraph"
        );
        assert_eq!(
            recorded(&mut lib),
            vec![vec![
                changed(id(1), &[0x10], CARD, kept),
                made(new, &[0x11], P, ""),
                touched()
            ]],
            "{text:?}: the empty line goes and a paragraph follows"
        );

        undo(&mut lib);
        assert_eq!(
            blocks(&lib),
            owned(&[(CARD, text)]),
            "{text:?}: undo restores the line"
        );
        redo(&mut lib);
        assert_eq!(
            blocks(&lib),
            owned(&[(CARD, kept), (P, "")]),
            "{text:?}: redo leaves the card again"
        );
    }
}

#[test]
fn enter_on_an_empty_card_makes_it_a_paragraph() {
    let mut lib = lib_with(&[(CARD, "")]);

    let selection = enter(&mut lib, at(1, 0));

    assert_eq!(selection, Some(caret(at(1, 0))), "the caret stays");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], P, ""), touched()]],
        "no line break and no new block"
    );

    undo(&mut lib);
    assert_eq!(blocks(&lib), owned(&[(CARD, "")]), "undo makes it a card");
    redo(&mut lib);
    assert_eq!(blocks(&lib), owned(&[(P, "")]), "redo a paragraph again");
}

#[test]
fn enter_at_the_start_of_a_card_inserts_a_paragraph_before_it() {
    for text in ["Q", "Q\nA"] {
        let mut lib = lib_with(&[(CARD, text)]);

        let selection = enter(&mut lib, at(1, 0));

        let new = id_at(&lib, 0);
        assert_eq!(
            selection,
            Some(caret(at(1, 0))),
            "{text:?}: the caret stays at the question's start"
        );
        assert_eq!(
            recorded(&mut lib),
            vec![vec![made(new, &[0x08], P, ""), touched()]],
            "{text:?}: only the new paragraph is written, and the question stays the question"
        );
    }
}

#[test]
fn paste_into_a_card_keeps_line_breaks_and_marks() {
    let mut lib = lib_with(&[(CARD, "Q")]);

    let edit = Edit::Insert {
        range: range(&lib, at(1, 1), at(1, 1)),
        text: "\nline1\r\nline2".into(),
        marks: MarkSet::EMPTY.with(Mark::Bold, true),
        by: InsertBy::Paste,
    };
    let selection = apply_at(&mut lib, caret(at(1, 1)), edit);

    assert_eq!(selection, Some(caret(at(1, 13))), "after the pasted text");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Block(block(
                id(1),
                &[0x10],
                CARD,
                "Q\nline1\nline2",
                &[bold(1, 13)]
            )),
            touched()
        ]],
        "one card whose bold run spans its line breaks"
    );

    undo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(CARD, "Q")]),
        "undo removes the paste"
    );
    redo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(CARD, "Q\nline1\nline2")]),
        "redo puts it back"
    );
}

#[test]
fn bold_toggles_across_a_cards_line_break() {
    let mut lib = lib_with(&[(CARD, "Q\nA")]);

    let edit = Edit::ToggleMark {
        range: range(&lib, at(1, 0), at(1, 3)),
        mark: Mark::Bold,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);

    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Block(block(id(1), &[0x10], CARD, "Q\nA", &[bold(0, 3)])),
            touched()
        ]],
        "the question and the answer are bold"
    );
}

#[test]
fn a_card_becomes_one_paragraph_per_line() {
    let mut lib = lib_with(&[(CARD, "Q\nA\nB"), (P, "after")]);

    set_kind(&mut lib, at(1, 0), at(1, 0), P);

    let (second, third) = (id_at(&lib, 1), id_at(&lib, 2));
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "Q"),
            made(second, &[0x11], P, "A"),
            made(third, &[0x12], P, "B"),
            touched()
        ]],
        "each line of the card is a paragraph"
    );

    undo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(CARD, "Q\nA\nB"), (P, "after")]),
        "undo restores the card"
    );
    redo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(P, "Q"), (P, "A"), (P, "B"), (P, "after")]),
        "redo splits it again"
    );
}

#[test]
fn a_paragraph_becomes_a_card_with_its_marks() {
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            ui: UiState::new(Page::Spaces, Some(space_id())),
            open_document: Some(
                Document::pages(
                    space_id(),
                    vec![block(id(1), &[0x10], P, "Q", &[bold(0, 1)])],
                    vec![],
                )
                .unwrap(),
            ),
            ..Snapshot::default()
        },
        vec![],
        Timestamp::from_millis(0),
    );

    set_kind(&mut lib, at(1, 0), at(1, 0), CARD);

    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Block(block(id(1), &[0x10], CARD, "Q\n", &[bold(0, 1)])),
            touched()
        ]],
        "a card keeps the paragraph's bold"
    );
    undo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(P, "Q")]),
        "undo makes it a paragraph"
    );
    redo(&mut lib);
    assert_eq!(blocks(&lib), owned(&[(CARD, "Q\n")]), "redo a card again");
}

#[test]
fn code_and_cards_trade_lines_without_splitting() {
    let mut lib = lib_with(&[(CODE, "x\ny")]);

    set_kind(&mut lib, at(1, 0), at(1, 0), CARD);
    set_kind(&mut lib, at(1, 0), at(1, 0), RUST);

    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![changed(id(1), &[0x10], CARD, "x\ny"), touched()],
            vec![changed(id(1), &[0x10], RUST, "x\ny")],
        ],
        "both keep the lines in one block"
    );
}

#[test]
fn changing_a_code_blocks_language_is_one_undo_step() {
    let mut lib = lib_with(&[(CODE, "fn x\ny"), (P, "after")]);

    let selection = set_kind(&mut lib, at(1, 2), at(1, 2), RUST);

    assert_eq!(selection, Some(caret(at(1, 2))), "the caret stays");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], RUST, "fn x\ny"), touched()]],
        "only the language changes"
    );

    undo(&mut lib);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], CODE, "fn x\ny")]],
        "undo writes the block back as plain"
    );
    assert_eq!(lib.undo(space_id(), NOW), None, "nothing more to undo");
    redo(&mut lib);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![changed(id(1), &[0x10], RUST, "fn x\ny")]],
        "redo writes Rust again"
    );
}

#[test]
fn backspace_at_the_start_of_a_card_splits_its_lines_into_paragraphs() {
    let mut lib = lib_with(&[(CARD, "Q\nA"), (P, "after")]);

    backspace_at_start(&mut lib, 1);

    let new = id_at(&lib, 1);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "Q"),
            made(new, &[0x11], P, "A"),
            touched()
        ]],
        "each line is its own paragraph"
    );
}

#[test]
fn merging_into_a_card_keeps_one_block_and_out_of_one_splits_it() {
    let mut into = lib_with(&[(CARD, "Q\nA"), (P, "b")]);

    backspace_at_start(&mut into, 2);

    assert_eq!(
        recorded(&mut into),
        vec![vec![
            removed(id(2)),
            changed(id(1), &[0x10], CARD, "Q\nAb"),
            touched()
        ]],
        "the paragraph joins the answer's last line"
    );

    let mut out = lib_with(&[(P, "ab"), (CARD, "Q\nA")]);

    delete(&mut out, at(1, 2), at(2, 0), DeleteBy::Char);

    let new = id_at(&out, 1);
    assert_eq!(
        recorded(&mut out),
        vec![vec![
            removed(id(2)),
            changed(id(1), &[0x10], P, "abQ"),
            made(new, &[0x11], P, "A"),
            touched()
        ]],
        "the card's lines become paragraphs"
    );
}

/// The head of a caret the edit left.
fn head_of(selected: Option<Selected>) -> Point {
    selected.and_then(|s| s.text()).expect("a caret").head
}

#[test]
fn a_line_after_a_last_card_takes_typing_and_goes_unseen_when_left_empty() {
    let mut lib = lib_with(&[(P, "one"), (CARD, "Q\nA")]);
    recorded(&mut lib);
    let line = head_of(apply_at(
        &mut lib,
        caret(at(2, 3)),
        Edit::AddEndLine { after: id(2) },
    ));
    assert_eq!(line.offset, 0, "the caret goes into the new line");
    assert_eq!(
        blocks(&lib),
        owned(&[(P, "one"), (CARD, "Q\nA"), (P, "")]),
        "an empty paragraph after the card"
    );
    type_text(&mut lib, line, "below", InsertBy::Typing);
    assert_eq!(
        blocks(&lib),
        owned(&[(P, "one"), (CARD, "Q\nA"), (P, "below")])
    );
    let edit = Edit::RemoveEndLine { block: line.block };
    assert_eq!(
        apply_at(&mut lib, caret(at(1, 0)), edit),
        None,
        "a line with text stays"
    );

    // Made and left empty: the removal joins the step that made it, so
    // nothing is written in the end and there is no step to undo.
    let mut lib = lib_with(&[(P, "one"), (CARD, "Q\nA")]);
    recorded(&mut lib);
    let line = head_of(apply_at(
        &mut lib,
        caret(at(2, 3)),
        Edit::AddEndLine { after: id(2) },
    ));
    let left = apply_at(
        &mut lib,
        caret(at(1, 1)),
        Edit::RemoveEndLine { block: line.block },
    );
    assert_eq!(left, Some(caret(at(1, 1))), "the caret stays where it went");
    assert_eq!(blocks(&lib), owned(&[(P, "one"), (CARD, "Q\nA")]));
    assert_eq!(lib.undo(space_id(), NOW), None, "no step is left to undo");
    let written: Vec<Change> = recorded(&mut lib).into_iter().flatten().collect();
    let kept = written
        .iter()
        .filter(|change| matches!(change, Change::Block(..)))
        .count();
    assert!(
        written
            .iter()
            .any(|change| matches!(change, Change::BlockRemoved { id, .. } if *id == line.block)),
        "the line written by the first step is deleted by the second ({written:?})"
    );
    assert_eq!(kept, 1, "and only it was ever written ({written:?})");

    // Typed into, emptied, and left: it goes as a step of its own.
    let mut lib = lib_with(&[(P, "one"), (CARD, "Q\nA")]);
    let line = head_of(apply_at(
        &mut lib,
        caret(at(2, 3)),
        Edit::AddEndLine { after: id(2) },
    ));
    type_text(&mut lib, line, "x", InsertBy::Typing);
    delete(&mut lib, line, Point { offset: 1, ..line }, DeleteBy::Char);
    apply_at(
        &mut lib,
        caret(at(1, 0)),
        Edit::RemoveEndLine { block: line.block },
    )
    .expect("the emptied line goes");
    assert_eq!(blocks(&lib), owned(&[(P, "one"), (CARD, "Q\nA")]));
    undo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(P, "one"), (CARD, "Q\nA"), (P, "")]),
        "undo brings back the line it removed"
    );

    // Only after the last block of a note page, and only an empty last
    // paragraph goes.
    let mut lib = lib_with(&[(CARD, "Q\nA"), (P, "two")]);
    assert_eq!(
        apply_at(&mut lib, caret(at(1, 0)), Edit::AddEndLine { after: id(1) }),
        None
    );
    assert_eq!(
        apply_at(
            &mut lib,
            caret(at(1, 0)),
            Edit::RemoveEndLine { block: id(2) }
        ),
        None,
        "a last line with text stays"
    );
    let mut canvas = canvas_with(&[&[(CARD, "Q\nA")]]);
    assert_eq!(
        apply_at(
            &mut canvas,
            Selected::Nothing,
            Edit::AddEndLine { after: id(1) }
        ),
        None,
        "a box ends where its text does"
    );
    redo(&mut lib);
}

#[test]
fn question_then_a_typed_double_question_mark_makes_a_card() {
    let mut lib = lib_with(&[(P, "Capital of France ??Paris")]);

    let selection = type_text(&mut lib, at(1, 20), " ", InsertBy::Typing);

    assert_eq!(
        blocks(&lib),
        owned(&[(CARD, "Capital of France\nParis")]),
        "the question, the line, then what followed the caret"
    );
    assert_eq!(
        selection,
        Some(caret(at(1, 18))),
        "the caret starts the answer"
    );
    undo(&mut lib);
    assert_eq!(
        blocks(&lib),
        owned(&[(P, "Capital of France ?? Paris")]),
        "undo leaves what was typed"
    );
}

#[test]
fn a_line_that_only_holds_the_question_marks_is_no_card_line() {
    let mut lib = lib_with(&[(P, "   ??")]);
    type_text(&mut lib, at(1, 5), " ", InsertBy::Typing);
    assert_eq!(blocks(&lib), owned(&[(P, "   ?? ")]));
}

#[test]
fn a_card_with_no_answer_leaves_no_empty_line_behind() {
    let mut lib = lib_with(&[(CARD, "Q\n")]);
    set_kind(&mut lib, at(1, 0), at(1, 0), P);
    assert_eq!(blocks(&lib), owned(&[(P, "Q")]));
}

#[test]
fn a_card_or_code_box_starts_empty_and_a_paragraph_never_does() {
    let add = |kind| {
        let mut lib = canvas_with(&[]);
        let edit = Edit::AddBox {
            origin: [40., 60.],
            text: String::new(),
            kind,
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        };
        let at = lib.edit(space_id(), Selected::Nothing, edit, NOW);
        (at, blocks(&lib))
    };
    let (at, made) = add(CARD);
    assert_eq!(made, owned(&[(CARD, "\n")]), "both parts show at once");
    assert!(
        matches!(at, Some(Selected::Text(s)) if s.is_caret() && s.head.offset == 0),
        "the caret is in the question: {at:?}"
    );
    assert_eq!(add(RUST).1, owned(&[(RUST, "")]));
    assert_eq!(add(P).1, vec![], "an empty paragraph box is refused");
}

#[test]
fn a_card_holding_only_its_line_is_blank() {
    let lib = lib_with(&[(CARD, "\n"), (CARD, "Q\n"), (CARD, "\nA")]);
    let doc = lib.document(space_id()).unwrap();
    let blank: Vec<bool> = doc.iter().map(|(block, _)| block.is_blank()).collect();
    assert_eq!(blank, vec![true, false, false]);
}
