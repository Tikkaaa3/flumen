//! Callouts: a title and body lines that fold, made by typing or by the
//! Callout button, copied whole, and turned into flashcards on request.

use super::fixture::*;
use super::*;
use crate::{BlockKind, Callout, CalloutLook, DeleteBy, Fragment, InsertBy, Point, Selection};

const QUOTE: BlockKind = BlockKind::Quote;

fn note() -> BlockKind {
    BlockKind::Callout(Callout::new(CalloutLook::Note))
}

fn folded(look: CalloutLook) -> BlockKind {
    BlockKind::Callout(Callout::new(look).with_folded(true))
}

fn is_folded(lib: &Lib, ix: usize) -> bool {
    doc(lib).get(ix).unwrap().kind().callout().unwrap().folded
}

#[test]
fn typing_a_callout_prefix_makes_one_and_enter_writes_its_body_and_leaves_it() {
    let mut lib = lib_with(&[(P, "")]);
    for (n, ch) in "> [!tip] ".chars().enumerate() {
        let caret = match doc(&lib).get(0).unwrap().kind() {
            QUOTE => n as u32 - 2,
            _ => n as u32,
        };
        type_text(&mut lib, at(1, caret), &ch.to_string(), InsertBy::Typing);
    }
    let kind = doc(&lib).get(0).unwrap().kind();
    assert_eq!(kind.callout().map(|c| c.look), Some(CalloutLook::Tip));
    assert_eq!(blocks(&lib)[0].1, "", "the prefix goes");
    type_text(&mut lib, at(1, 0), "Mind", InsertBy::Typing);
    let Some(Selected::Text(body)) = enter(&mut lib, at(1, 4)) else {
        panic!("a caret");
    };
    assert_eq!(body.head, at(1, 5), "Enter on the title starts the body");
    type_text(&mut lib, at(1, 5), "the gap", InsertBy::Typing);
    enter(&mut lib, at(1, 12));
    assert_eq!(blocks(&lib), vec![(kind, "Mind\nthe gap\n".into())]);
    let Some(Selected::Text(after)) = enter(&mut lib, at(1, 13)) else {
        panic!("a caret");
    };
    assert_eq!(
        blocks(&lib),
        vec![(kind, "Mind\nthe gap".into()), (P, String::new())],
        "Enter on an empty last body line leaves the callout"
    );
    assert_eq!(after.head.block, id_at(&lib, 1));
}

/// Types `text` one character at a time at the end of the first line.
fn type_by_hand(lib: &mut Lib, text: &str) {
    for ch in text.chars() {
        let end = doc(lib).get(0).unwrap().text().len() as u32;
        type_text(lib, at(1, end), &ch.to_string(), InsertBy::Typing);
    }
}

#[test]
fn typing_two_bangs_and_a_space_at_a_line_start_makes_a_note_callout() {
    let mut lib = lib_with(&[(P, "")]);
    type_by_hand(&mut lib, "!! ");
    assert_eq!(
        blocks(&lib),
        vec![(note(), String::new())],
        "the prefix goes"
    );
    type_text(&mut lib, at(1, 0), "Mind", InsertBy::Typing);
    assert_eq!(blocks(&lib), vec![(note(), "Mind".into())]);
    let mut lib = lib_with(&[(P, "")]);
    type_by_hand(&mut lib, "> [!note] ");
    assert_eq!(
        blocks(&lib),
        vec![(note(), String::new())],
        "the Markdown prefix still works"
    );
}

#[test]
fn two_bangs_mid_line_in_code_in_a_card_or_pasted_stay_text() {
    let mut lib = lib_with(&[(P, "a")]);
    type_by_hand(&mut lib, "!! ");
    assert_eq!(blocks(&lib), vec![(P, "a!! ".into())], "mid-line");
    for kind in [CODE, BlockKind::Card, BULLET, QUOTE] {
        let mut lib = lib_with(&[(kind, "")]);
        type_by_hand(&mut lib, "!! ");
        assert_eq!(blocks(&lib), vec![(kind, "!! ".into())], "in {kind:?}");
    }
    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), "!! ", InsertBy::Paste);
    assert_eq!(blocks(&lib), vec![(P, "!! ".into())], "a paste");
}

#[test]
fn backspace_at_the_title_start_turns_a_callout_back_into_paragraphs() {
    let mut lib = lib_with(&[(note(), "Title\nOne\nTwo")]);
    backspace_at_start(&mut lib, 1);
    assert_eq!(
        blocks(&lib),
        vec![(P, "Title".into()), (P, "One".into()), (P, "Two".into())]
    );
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib), vec![(note(), "Title\nOne\nTwo".into())]);
}

#[test]
fn a_fold_is_an_undo_step_and_the_caret_leaves_the_body_it_hides() {
    let mut lib = lib_with(&[(note(), "Title\nBody"), (P, "after")]);
    let Some(Selected::Text(at_fold)) =
        apply_at(&mut lib, caret(at(1, 8)), Edit::ToggleFold { block: id(1) })
    else {
        panic!("a caret");
    };
    assert!(is_folded(&lib, 0));
    assert_eq!(at_fold.head, at(1, 5), "the caret goes to the title's end");
    lib.undo(space_id(), NOW);
    assert!(!is_folded(&lib, 0), "undo opens it again");
    lib.redo(space_id(), NOW);
    assert!(is_folded(&lib, 0));
}

#[test]
fn keys_never_write_into_a_folded_body() {
    let mut lib = lib_with(&[(folded(CalloutLook::Note), "Title\nBody"), (P, "after")]);
    let Some(Selected::Text(below)) = enter(&mut lib, at(1, 5)) else {
        panic!("a caret");
    };
    assert_eq!(
        blocks(&lib)[1],
        (P, String::new()),
        "Enter goes on below it"
    );
    assert_eq!(below.head.block, id_at(&lib, 1));
    assert_eq!(blocks(&lib)[0].1, "Title\nBody");

    let mut lib = lib_with(&[(folded(CalloutLook::Note), "Title\nBody"), (P, "after")]);
    delete(&mut lib, at(1, 5), at(2, 0), DeleteBy::Char);
    assert_eq!(
        blocks(&lib)[0].1,
        "Title\nBody",
        "Delete at its end takes nothing"
    );
    assert!(!is_folded(&lib, 0), "and opens it");

    let mut lib = lib_with(&[(folded(CalloutLook::Note), "Title\nBody"), (P, "after")]);
    backspace_at_start(&mut lib, 2);
    assert_eq!(blocks(&lib)[0].1, "Title\nBodyafter");
    assert!(!is_folded(&lib, 0), "text joining its body opens it");

    let mut lib = lib_with(&[(folded(CalloutLook::Note), "Title"), (P, "after")]);
    delete(&mut lib, at(1, 5), at(2, 0), DeleteBy::Char);
    assert_eq!(
        blocks(&lib),
        vec![(folded(CalloutLook::Note), "Titleafter".into())],
        "with no body to hide, Delete joins the next line as it would anywhere"
    );

    let mut lib = lib_with(&[(folded(CalloutLook::Note), "Title\nBody")]);
    type_text(&mut lib, at(1, 5), "\nmore", InsertBy::Paste);
    assert_eq!(blocks(&lib)[0].1, "Title\nmore\nBody");
    assert!(!is_folded(&lib, 0), "pasted lines open it");
}

#[test]
fn the_callout_button_makes_selected_lines_one_callout() {
    let mut lib = lib_with(&[(P, "Title"), (BULLET, "one"), (P, "two")]);
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(3, 1)),
        kind: note(),
    };
    let Some(Selected::Text(selection)) = apply_at(
        &mut lib,
        Selected::Text(Selection {
            anchor: at(1, 0),
            head: at(3, 1),
        }),
        edit,
    ) else {
        panic!("a selection");
    };
    assert_eq!(blocks(&lib), vec![(note(), "Title\none\ntwo".into())]);
    assert_eq!(selection.head, at(1, 11), "the selection follows its lines");
}

#[test]
fn a_copy_keeps_a_callout_whole_with_its_marks() {
    let lib = lib_with(&[
        (P, "a"),
        (folded(CalloutLook::Danger), "Title\nBody"),
        (P, "b"),
    ]);
    let copied = Fragment::of(doc(&lib), range(&lib, at(1, 0), at(3, 1))).unwrap();
    assert!(copied.is_rich());
    assert_eq!(copied.text(), "a\nTitle\nBody\nb");
    let mut lib = lib_with(&[(P, "")]);
    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 0), at(1, 0)),
        fragment: copied.clone(),
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "a".into()),
            (folded(CalloutLook::Danger), "Title\nBody".into()),
            (P, "b".into())
        ]
    );
    let mut lib = lib_with(&[(note(), "In\n")]);
    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 3), at(1, 3)),
        fragment: copied,
    };
    apply_at(&mut lib, caret(at(1, 3)), edit);
    assert_eq!(
        blocks(&lib),
        vec![(note(), "In\na\nTitle\nBody\nb".into())],
        "into a callout it goes as lines"
    );
}

#[test]
fn folded_question_and_answer_callouts_become_cards_in_one_step() {
    let question = folded(CalloutLook::Question);
    let answer = folded(CalloutLook::Note);
    let mut lib = lib_with(&[
        (question, "What is two plus two?\nFour"),
        (P, "Name the capital of France"),
        (answer, "Answer\nParis"),
        (question, "Not a question\nNo"),
        (note(), "Open?\nNot folded"),
    ]);
    assert_eq!(crate::callout_cards_of(doc(&lib)).len(), 2);
    apply_at(&mut lib, Selected::Nothing, Edit::CardsFromCallouts);
    assert_eq!(
        blocks(&lib),
        vec![
            (BlockKind::Card, "What is two plus two?\nFour".into()),
            (BlockKind::Card, "Name the capital of France\nParis".into()),
            (question, "Not a question\nNo".into()),
            (note(), "Open?\nNot folded".into()),
        ]
    );
    lib.undo(space_id(), NOW);
    assert_eq!(
        blocks(&lib)[2],
        (answer, "Answer\nParis".into()),
        "undo brings them back"
    );
    assert_eq!(blocks(&lib)[0].0, question);
    assert_eq!(
        apply_at(
            &mut lib,
            caret(Point {
                block: id(5),
                offset: 0
            }),
            Edit::CardsFromCallouts
        )
        .map(|_| ()),
        Some(()),
    );
    assert_eq!(
        apply_at(&mut lib, Selected::Nothing, Edit::CardsFromCallouts),
        None,
        "nothing left to make"
    );
}

#[test]
fn a_question_over_code_becomes_a_card_under_the_code() {
    let answer = folded(CalloutLook::Tip);
    let code = BlockKind::Code(crate::CodeLang::Plain);
    let mut lib = lib_with(&[
        (P, "Does it compile?"),
        (code, "let x = 1;"),
        (code, "let y = x;"),
        (answer, "Answer\nYes"),
        (P, "After"),
        (P, "Not a question"),
        (H1, "Heading"),
        (code, "fn main() {}"),
        (answer, "Answer\nNo pair"),
    ]);
    assert_eq!(
        crate::callout_cards_of(doc(&lib)).len(),
        1,
        "code after a heading pairs with nothing"
    );
    apply_at(&mut lib, Selected::Nothing, Edit::CardsFromCallouts);
    assert_eq!(
        blocks(&lib),
        vec![
            (code, "let x = 1;".into()),
            (code, "let y = x;".into()),
            (BlockKind::Card, "Does it compile?\nYes".into()),
            (P, "After".into()),
            (P, "Not a question".into()),
            (H1, "Heading".into()),
            (code, "fn main() {}".into()),
            (answer, "Answer\nNo pair".into()),
        ],
        "the code stays where it is, the card below it"
    );
    assert_eq!(id_at(&lib, 2), id(1), "the card keeps the question's block");
    lib.undo(space_id(), NOW);
    assert_eq!(
        blocks(&lib)[0],
        (P, "Does it compile?".into()),
        "one undo step"
    );
    assert_eq!(blocks(&lib)[3], (answer, "Answer\nYes".into()));
}
