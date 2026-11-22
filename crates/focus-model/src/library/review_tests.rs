use std::collections::{BTreeSet, HashMap};

use super::fixture::*;
use crate::{BlockKind, DeleteBy, Edit, Face, Grade, Review, Side};

const CARD: BlockKind = BlockKind::Card;

fn questions(n: usize) -> Vec<String> {
    (0..n).map(|k| format!("Q{k}")).collect()
}

fn deck(questions: &[String]) -> Lib {
    let blocks: Vec<(BlockKind, String)> = questions
        .iter()
        .map(|q| (CARD, format!("{q}\nA of {q}")))
        .collect();
    let refs: Vec<(BlockKind, &str)> = blocks.iter().map(|(k, t)| (*k, t.as_str())).collect();
    lib_with(&refs)
}

/// What shows, as text, to compare across verbs.
fn showing(review: &mut Review, lib: &Lib) -> String {
    format!("{:?}", review.face(doc(lib)))
}

fn question(review: &mut Review, lib: &Lib) -> String {
    match review.face(doc(lib)) {
        Face::Card { question, .. } => question.to_owned(),
        Face::Finished { .. } => panic!("the review finished"),
    }
}

fn order(lib: &Lib, seed: u64) -> Vec<String> {
    let mut review = Review::start(doc(lib), seed).unwrap();
    let mut seen = vec![];
    while let Face::Card { question, .. } = review.face(doc(lib)) {
        seen.push(question.to_owned());
        assert!(review.flip(doc(lib)));
        assert!(review.grade(doc(lib), Grade::GotIt));
    }
    seen
}

#[test]
fn a_document_with_no_cards_has_no_review() {
    let lib = lib_with(&[(P, "Not a card"), (CODE, "x\ny")]);
    assert_eq!(Review::start(doc(&lib), 7), None);
    assert_eq!(Review::cards(doc(&lib)).count(), 0);
}

#[test]
fn an_empty_card_is_left_out() {
    let lib = lib_with(&[(CARD, ""), (CARD, "Q\nA")]);
    assert_eq!(Review::cards(doc(&lib)).collect::<Vec<_>>(), vec![id(2)]);
}

#[test]
fn the_order_is_a_permutation_that_differs_across_seeds() {
    let all = questions(10);
    let lib = deck(&all);
    let orders: BTreeSet<Vec<String>> = (0..5).map(|seed| order(&lib, seed)).collect();
    for seen in &orders {
        let mut sorted = seen.clone();
        sorted.sort();
        let mut expected = all.clone();
        expected.sort();
        assert_eq!(sorted, expected);
    }
    assert!(orders.len() > 1, "five seeds gave one order");
    assert_eq!(order(&lib, 3), order(&lib, 3));
}

#[test]
fn a_card_shows_its_question_then_its_answer() {
    let lib = lib_with(&[(CARD, "Capital of France?\nParis\non the Seine")]);
    let mut review = Review::start(doc(&lib), 1).unwrap();
    assert_eq!(
        review.face(doc(&lib)),
        Face::Card {
            side: Side::Question,
            question: "Capital of France?",
            answer: "Paris\non the Seine",
            left: 1,
            again: 0,
            total: 1,
        }
    );
    assert!(review.flip(doc(&lib)));
    assert!(matches!(
        review.face(doc(&lib)),
        Face::Card {
            side: Side::Answer,
            ..
        }
    ));
}

#[test]
fn grading_the_question_or_flipping_the_answer_does_nothing() {
    let lib = deck(&questions(2));
    let mut review = Review::start(doc(&lib), 1).unwrap();
    let before = showing(&mut review, &lib);
    assert!(!review.grade(doc(&lib), Grade::GotIt));
    assert!(!review.grade(doc(&lib), Grade::Again));
    assert_eq!(showing(&mut review, &lib), before);
    assert!(review.flip(doc(&lib)));
    let flipped = showing(&mut review, &lib);
    assert!(!review.flip(doc(&lib)));
    assert_eq!(showing(&mut review, &lib), flipped);
}

#[test]
fn again_brings_a_card_back_after_the_rest() {
    let lib = deck(&questions(4));
    let mut review = Review::start(doc(&lib), 9).unwrap();
    let first = question(&mut review, &lib);
    review.flip(doc(&lib));
    review.grade(doc(&lib), Grade::Again);
    let mut rest = vec![];
    for _ in 0..3 {
        let q = question(&mut review, &lib);
        assert_ne!(q, first);
        rest.push(q);
        review.flip(doc(&lib));
        review.grade(doc(&lib), Grade::GotIt);
    }
    assert_eq!(question(&mut review, &lib), first);
    assert!(matches!(
        review.face(doc(&lib)),
        Face::Card {
            left: 1,
            again: 1,
            total: 4,
            ..
        }
    ));
}

#[test]
fn the_end_counts_the_cards_and_those_that_needed_again() {
    let lib = deck(&questions(5));
    let mut review = Review::start(doc(&lib), 4).unwrap();
    let mut agains: HashMap<String, u32> = HashMap::new();
    let wanted = |q: &str| match q {
        "Q0" => 2,
        "Q1" => 1,
        _ => 0,
    };
    while let Face::Card { question, .. } = review.face(doc(&lib)) {
        let question = question.to_owned();
        let so_far = agains.entry(question.clone()).or_default();
        let grade = if *so_far < wanted(&question) {
            *so_far += 1;
            Grade::Again
        } else {
            Grade::GotIt
        };
        assert!(review.flip(doc(&lib)));
        assert!(review.grade(doc(&lib), grade));
    }
    assert_eq!(
        review.face(doc(&lib)),
        Face::Finished {
            total: 5,
            needed_again: 2,
        }
    );
    assert!(!review.flip(doc(&lib)));
    assert!(!review.grade(doc(&lib), Grade::GotIt));
}

#[test]
fn a_card_deleted_or_changed_before_it_comes_up_is_skipped() {
    let mut lib = deck(&questions(3));
    let mut review = Review::start(doc(&lib), 2).unwrap();
    let up = question(&mut review, &lib);
    let others: Vec<u8> = (1..=3).filter(|n| format!("Q{}", n - 1) != up).collect();
    // A delete across blocks keeps the first one's id, so the later card
    // is the one that goes.
    let (changed, gone) = (others[0], others[1]);
    let len = |lib: &Lib, n: u8| doc(lib).block(id(n)).unwrap().text().len() as u32;
    let (a, b) = (at(gone - 1, len(&lib, gone - 1)), at(gone, len(&lib, gone)));
    delete(&mut lib, a, b, DeleteBy::Selection);
    assert!(doc(&lib).block(id(gone)).is_none());
    let edit = Edit::SetKind {
        range: range(&lib, at(changed, 0), at(changed, 0)),
        kind: P,
    };
    apply_at(&mut lib, caret(at(changed, 0)), edit);
    assert_ne!(doc(&lib).block(id(changed)).unwrap().kind(), CARD);

    review.flip(doc(&lib));
    review.grade(doc(&lib), Grade::GotIt);
    assert_eq!(
        review.face(doc(&lib)),
        Face::Finished {
            total: 1,
            needed_again: 0,
        }
    );
}

#[test]
fn a_key_for_a_card_that_vanished_does_nothing_to_the_next() {
    let mut lib = lib_with(&[(CARD, "Q0\nA0"), (CARD, "Q1\nA1")]);
    let mut review = Review::start(doc(&lib), 5).unwrap();
    let up = question(&mut review, &lib);
    let n = if up == "Q0" { 1 } else { 2 };
    review.flip(doc(&lib));
    let edit = Edit::SetKind {
        range: range(&lib, at(n, 0), at(n, 0)),
        kind: P,
    };
    apply_at(&mut lib, caret(at(n, 0)), edit);
    assert!(
        review.grade(doc(&lib), Grade::GotIt),
        "what shows changed, so the overlay redraws"
    );
    assert!(matches!(
        review.face(doc(&lib)),
        Face::Card {
            side: Side::Question,
            left: 1,
            total: 1,
            ..
        }
    ));
}

#[test]
fn a_canvas_reviews_the_cards_in_its_boxes() {
    let lib = canvas_with(&[&[(P, "Notes")], &[(CARD, "Q\nA"), (P, "more")]]);
    assert_eq!(Review::cards(doc(&lib)).collect::<Vec<_>>(), vec![id(2)]);
    let mut review = Review::start(doc(&lib), 0).unwrap();
    assert_eq!(question(&mut review, &lib), "Q");
}

#[test]
fn cloze_card_expands_into_one_item_per_distinct_index() {
    let lib = lib_with(&[(
        CARD,
        "The {{c1::mitochondria}} makes {{c2::ATP}} and {{energy}}.",
    )]);
    let items = Review::card_items(doc(&lib).space(), doc(&lib));
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].cloze, 1);
    assert_eq!(items[1].cloze, 2);

    let mut review = Review::start(doc(&lib), 7).unwrap();
    let mut seen = Vec::new();
    while let Some((item, _, _, _)) = review.current_in(|_| Some(doc(&lib))) {
        seen.push(item.cloze);
        assert!(review.flip(doc(&lib)));
        assert!(review.grade(doc(&lib), Grade::Good));
    }
    seen.sort();
    assert_eq!(seen, vec![1, 2]);
}

#[test]
fn fsrs_grading_persists_and_prunes_when_card_changes_kind() {
    let mut lib = lib_with(&[(CARD, "What is FSRS?\nSpaced repetition")]);
    let space = doc(&lib).space();
    let card = id(1);
    let today = crate::Day::from_days(20_000);

    assert!(lib.is_card_due(card, today));
    let sched = lib.grade_card(space, card, Grade::Good, today).unwrap();
    assert_eq!(sched.reps, 1);
    assert_eq!(sched.lapses, 0);
    assert!(!lib.is_card_due(card, today));
    assert!(lib.is_card_due(card, sched.due_day));

    // Changing the block away from Card clears its schedule.
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(1, 0)),
        kind: P,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert!(lib.card_schedule(card).is_none());
}

#[test]
fn multi_note_review_runs_across_documents() {
    let mut lib = lib_with(&[(CARD, "Note 1 Q\nNote 1 A")]);
    let s1 = doc(&lib).space();
    let s2 = lib.create_space(crate::Layout::Pages, crate::Timestamp::from_millis(2000));
    let imported = lib
        .import_cards(
            s2,
            vec![("Note 2 Q\nNote 2 A".into(), crate::Marks::plain(17))],
            crate::Timestamp::from_millis(2100),
        )
        .unwrap();
    assert_eq!(imported, 1);

    let mut items = Review::card_items(s1, lib.document(s1).unwrap());
    items.extend(Review::card_items(s2, lib.document(s2).unwrap()));
    assert_eq!(items.len(), 2);

    let mut review = Review::start_items(items, 42).unwrap();
    let mut spaces = BTreeSet::new();
    while let Some((item, _, _, _)) = review.current_in(|s| lib.document(s)) {
        spaces.insert(item.space);
        assert!(review.flip_in(|s| lib.document(s)));
        assert!(review.grade_in(|s| lib.document(s), Grade::Easy).is_some());
    }
    assert_eq!(spaces, BTreeSet::from([s1, s2]));
}
