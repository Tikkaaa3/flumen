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
