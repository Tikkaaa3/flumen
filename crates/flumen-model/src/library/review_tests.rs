use std::collections::{BTreeSet, HashMap};

use super::fixture::*;
use crate::{
    BlockKind, CardRef, CardSchedule, CardStatus, Change, Day, DeleteBy, Document, Edit, Face,
    Grade, Library, Outcome, Page, Review, Side, Sight, Snapshot, StudyItems, Timestamp, UiState,
};

const CARD: BlockKind = BlockKind::Card;
const T0: Timestamp = Timestamp::from_millis(1_000_000);
const MINUTE: i64 = 60_000;

fn at_min(minutes: i64) -> Timestamp {
    Timestamp::from_millis(T0.as_millis() + minutes * MINUTE)
}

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
        assert!(review.grade(doc(lib), Grade::GotIt, T0));
    }
    seen
}

/// Flips and grades the card showing at `now`, returning its question.
fn answer(review: &mut Review, lib: &Lib, grade: Grade, now: Timestamp) -> String {
    let q = question(review, lib);
    assert!(review.flip(doc(lib)));
    assert!(review.grade(doc(lib), grade, now));
    q
}

fn items(lib: &Lib) -> Vec<CardRef> {
    Review::card_items(space_id(), doc(lib))
}

/// Every item of `lib` as new.
fn all_new(lib: &Lib) -> StudyItems {
    StudyItems {
        new: items(lib),
        ..StudyItems::default()
    }
}

fn today() -> Day {
    Day::from_days(20_000)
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
            seen: 1,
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
    assert!(!review.grade(doc(&lib), Grade::GotIt, T0));
    assert!(!review.grade(doc(&lib), Grade::Again, T0));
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
    let first = answer(&mut review, &lib, Grade::Again, T0);
    for _ in 0..3 {
        assert_ne!(answer(&mut review, &lib, Grade::GotIt, T0), first);
    }
    assert_eq!(question(&mut review, &lib), first);
    assert!(matches!(
        review.face(doc(&lib)),
        Face::Card {
            seen: 4,
            left: 1,
            again: 0,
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
        assert!(review.grade(doc(&lib), grade, T0));
    }
    assert_eq!(
        review.face(doc(&lib)),
        Face::Finished {
            total: 5,
            needed_again: 2,
        }
    );
    assert!(!review.flip(doc(&lib)));
    assert!(!review.grade(doc(&lib), Grade::GotIt, T0));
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
    review.grade(doc(&lib), Grade::GotIt, T0);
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
        review.grade(doc(&lib), Grade::GotIt, T0),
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
    let items = items(&lib);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].cloze, 1);
    assert_eq!(items[1].cloze, 2);

    let mut review = Review::start(doc(&lib), 7).unwrap();
    let mut seen = Vec::new();
    while let Some((item, _, _, _)) = review.current_in(|_| Some(doc(&lib))) {
        seen.push(item.cloze);
        assert!(review.flip(doc(&lib)));
        assert!(review.grade(doc(&lib), Grade::Good, T0));
    }
    seen.sort();
    assert_eq!(seen, vec![1, 2]);
}

#[test]
fn a_session_takes_due_cards_before_new_ones() {
    let lib = deck(&questions(6));
    let all = items(&lib);
    let study = StudyItems {
        due: all[..2].to_vec(),
        new: all[2..].to_vec(),
        rest: vec![],
    };
    for seed in 0..5 {
        let mut review = Review::study(study.clone(), seed, T0).unwrap();
        let first: BTreeSet<String> = (0..2)
            .map(|_| answer(&mut review, &lib, Grade::Good, T0))
            .collect();
        assert_eq!(first, BTreeSet::from(["Q0".into(), "Q1".into()]));
    }
}

#[test]
fn a_mixed_session_shuffles_due_new_and_other_cards_together_anew_for_each_seed() {
    let lib = deck(&questions(12));
    let all = items(&lib);
    let study = StudyItems {
        due: all[..3].to_vec(),
        new: all[3..8].to_vec(),
        rest: all[8..].to_vec(),
    };
    let run = |seed: u64| -> Vec<String> {
        let mut review = Review::study_mixed(study.clone(), seed, T0).unwrap();
        (0..12)
            .map(|_| answer(&mut review, &lib, Grade::Good, T0))
            .collect()
    };
    let orders: Vec<Vec<String>> = (0..8).map(run).collect();
    for order in &orders {
        let mut sorted = order.clone();
        sorted.sort();
        let mut want = questions(12);
        want.sort();
        assert_eq!(sorted, want, "every card comes once");
    }
    // Not grouped: some session starts with a card that is not due.
    let due: BTreeSet<String> = (0..3).map(|i| format!("Q{i}")).collect();
    assert!(
        orders
            .iter()
            .any(|order| !order[..3].iter().all(|q| due.contains(q)))
    );
    // A new order each time.
    let distinct: BTreeSet<&Vec<String>> = orders.iter().collect();
    assert!(distinct.len() > 4);
}

#[test]
fn a_missed_card_comes_back_after_about_a_minute() {
    let lib = deck(&questions(4));
    let mut review = Review::start(doc(&lib), 3).unwrap();
    assert_eq!(
        review.outcomes().unwrap()[0],
        Outcome::Minutes(crate::AGAIN_STEP_MINUTES)
    );
    let missed = answer(&mut review, &lib, Grade::Again, T0);
    // Too soon: an unseen card comes first.
    assert_ne!(answer(&mut review, &lib, Grade::Good, at_min(0)), missed);
    // Its minute is up, so it comes before the cards still unseen.
    assert_ne!(question(&mut review, &lib), missed);
    answer(&mut review, &lib, Grade::Good, at_min(2));
    assert_eq!(question(&mut review, &lib), missed);
    assert!(matches!(
        review.face(doc(&lib)),
        Face::Card {
            seen: 3,
            left: 2,
            again: 0,
            total: 4,
            ..
        }
    ));
}

#[test]
fn a_new_card_got_right_is_done_for_the_session_and_hard_shows_it_once_more() {
    let lib = deck(&questions(3));
    let all = items(&lib);
    let study = StudyItems {
        due: all[1..].to_vec(),
        new: all[..1].to_vec(),
        rest: vec![],
    };
    let mut review = Review::study(study, 1, T0).unwrap();
    // The due cards come first; get to the new one.
    answer(&mut review, &lib, Grade::Good, T0);
    answer(&mut review, &lib, Grade::Good, T0);
    assert_eq!(question(&mut review, &lib), "Q0");
    assert_eq!(review.sight(), Some(Sight::First));
    assert_eq!(
        review.outcomes().unwrap(),
        [
            Outcome::Minutes(1),
            Outcome::Minutes(10),
            Outcome::Graduates,
            Outcome::Graduates,
        ]
    );
    answer(&mut review, &lib, Grade::Hard, T0);
    // Only it is left, so it shows at once rather than the run idling.
    assert_eq!(question(&mut review, &lib), "Q0");
    assert_eq!(review.sight(), Some(Sight::Repeat { new: true }));
    assert_eq!(
        review.outcomes().unwrap(),
        [
            Outcome::Minutes(1),
            Outcome::Graduates,
            Outcome::Graduates,
            Outcome::Graduates,
        ]
    );
    answer(&mut review, &lib, Grade::Good, at_min(10));
    assert_eq!(
        review.face(doc(&lib)),
        Face::Finished {
            total: 3,
            needed_again: 0,
        }
    );
}

#[test]
fn a_waiting_card_comes_up_once_its_time_comes() {
    let lib = deck(&questions(5));
    let mut review = Review::study(all_new(&lib), 8, T0).unwrap();
    let first = answer(&mut review, &lib, Grade::Hard, T0);
    assert_ne!(answer(&mut review, &lib, Grade::Good, at_min(5)), first);
    assert_ne!(
        question(&mut review, &lib),
        first,
        "five minutes is too soon"
    );
    answer(&mut review, &lib, Grade::Good, at_min(11));
    assert_eq!(question(&mut review, &lib), first, "ten minutes are up");
}

#[test]
fn a_fresh_deck_graded_good_or_easy_ends_after_one_sight_of_each_card() {
    let mut lib = lib_with(&[(P, "")]);
    let space = lib.create_space(crate::Layout::Pages, Timestamp::from_millis(2000));
    let cards: Vec<(String, crate::Marks)> = (0..100)
        .map(|k| {
            let text = format!(
                "Word {k}
Meaning {k}"
            );
            let marks = crate::Marks::plain(text.len() as u32);
            (text, marks)
        })
        .collect();
    assert_eq!(lib.import_cards(space, cards, NOW).unwrap(), 100);
    let docs = |s| lib.document(s);
    let fresh = lib.study_items(lib.studied_items(space), today(), false);
    assert_eq!((fresh.due.len(), fresh.new.len()), (0, 100));
    let mut review = Review::study(fresh, 42, T0).unwrap();
    let mut sights: HashMap<String, u32> = HashMap::new();
    let mut step = 0;
    while let Face::Card { question, .. } = review.face_in(docs) {
        *sights.entry(question.to_owned()).or_default() += 1;
        assert!(review.flip_in(docs));
        // About fifteen seconds a card.
        let now = Timestamp::from_millis(T0.as_millis() + step * 15_000);
        let grade = if step % 2 == 0 {
            Grade::Good
        } else {
            Grade::Easy
        };
        assert!(review.grade_in(docs, grade, now).is_some());
        step += 1;
    }
    assert_eq!(sights.len(), 100);
    assert!(sights.values().all(|n| *n == 1), "{sights:?}");
    assert_eq!(
        review.face_in(docs),
        Face::Finished {
            total: 100,
            needed_again: 0,
        }
    );
}

#[test]
fn a_new_card_missed_comes_back_and_a_right_grade_ends_it() {
    let lib = deck(&questions(1));
    let mut review = Review::study(all_new(&lib), 0, T0).unwrap();
    answer(&mut review, &lib, Grade::Again, T0);
    assert_eq!(review.outcomes().unwrap()[1], Outcome::Minutes(10));
    assert_eq!(review.outcomes().unwrap()[2], Outcome::Graduates);
    answer(&mut review, &lib, Grade::Good, at_min(1));
    assert_eq!(
        review.face(doc(&lib)),
        Face::Finished {
            total: 1,
            needed_again: 1,
        }
    );
}

#[test]
fn two_clozes_of_one_card_never_come_back_to_back_while_others_are_left() {
    let lib = lib_with(&[
        (CARD, "{{c1::a}} {{c2::b}} {{c3::c}}"),
        (CARD, "Q1\nA1"),
        (CARD, "Q2\nA2"),
        (CARD, "{{c1::x}} {{c2::y}}"),
    ]);
    for seed in 0..20 {
        let mut review = Review::start(doc(&lib), seed).unwrap();
        let mut blocks = vec![];
        while let Some((card, ..)) = review.current_in(|_| Some(doc(&lib))) {
            blocks.push(card.block);
            review.flip(doc(&lib));
            review.grade(doc(&lib), Grade::Good, T0);
        }
        assert_eq!(blocks.len(), 7);
        assert!(
            blocks.windows(2).all(|pair| pair[0] != pair[1]),
            "seed {seed}: {blocks:?}"
        );
    }
}

#[test]
fn siblings_come_back_to_back_only_when_nothing_else_is_left() {
    let lib = lib_with(&[(CARD, "{{c1::a}} {{c2::b}}")]);
    let mut review = Review::start(doc(&lib), 0).unwrap();
    let mut clozes = vec![];
    while let Some((card, ..)) = review.current_in(|_| Some(doc(&lib))) {
        clozes.push(card.cloze);
        review.flip(doc(&lib));
        review.grade(doc(&lib), Grade::Good, T0);
    }
    clozes.sort();
    assert_eq!(clozes, vec![1, 2]);
}

#[test]
fn undo_takes_back_grades_one_by_one() {
    let lib = deck(&questions(3));
    let mut review = Review::study(all_new(&lib), 5, T0).unwrap();
    assert!(!review.can_undo());
    let start = showing(&mut review, &lib);
    let a = answer(&mut review, &lib, Grade::Good, T0);
    let b = question(&mut review, &lib);
    review.flip(doc(&lib));
    let b_answer = showing(&mut review, &lib);
    assert!(review.grade(doc(&lib), Grade::Again, T0));
    assert_ne!(a, b);

    assert!(review.undo());
    assert_eq!(showing(&mut review, &lib), b_answer, "back on b's answer");
    assert!(review.undo());
    assert_eq!(question(&mut review, &lib), a);
    assert_eq!(review.sight(), Some(Sight::First));
    assert!(!review.undo());
    assert_eq!(
        showing(&mut review, &lib),
        start.replace("Question", "Answer")
    );
}

#[test]
fn skip_takes_a_card_out_of_the_session() {
    let lib = deck(&questions(3));
    let mut review = Review::start(doc(&lib), 2).unwrap();
    let skipped = question(&mut review, &lib);
    let card = review.skip_in(|_| Some(doc(&lib)), T0).unwrap();
    assert_eq!(card.space, space_id());
    assert!(matches!(
        review.face(doc(&lib)),
        Face::Card { total: 2, .. }
    ));
    let mut rest = vec![];
    while let Face::Card { .. } = review.face(doc(&lib)) {
        rest.push(answer(&mut review, &lib, Grade::Good, T0));
    }
    assert!(!rest.contains(&skipped));
    assert_eq!(
        review.face(doc(&lib)),
        Face::Finished {
            total: 2,
            needed_again: 0,
        }
    );
    // Undo brings the skipped card back.
    review.undo();
    review.undo();
    review.undo();
    assert_eq!(question(&mut review, &lib), skipped);
}

#[test]
fn a_suspended_card_is_left_out_of_counts_and_sessions() {
    let mut lib = lib_with(&[
        (CARD, "{{c1::a}} {{c2::b}}"),
        (CARD, "Q1\nA1"),
        (P, "not a card"),
    ]);
    let space = space_id();
    assert!(!lib.set_card_suspended(space, id(3), true), "only a card");
    assert!(lib.set_card_suspended(space, id(1), true));
    assert!(!lib.set_card_suspended(space, id(1), true), "already");
    assert!(lib.card_suspended(id(1)));
    assert!(matches!(
        recorded(&mut lib).last().unwrap().as_slice(),
        [Change::CardSuspended { on: true, .. }]
    ));
    let study = lib.study_items(items(&lib), today(), true);
    assert_eq!(study.new.len(), 1);
    assert_eq!(study.len(), 1);
    assert_eq!(lib.studied_items(space).len(), 1);
    assert_eq!(
        lib.card_status(items(&lib)[0], today()),
        CardStatus::Suspended
    );

    // Suspending from a session drops every cloze of the card.
    let mut review = Review::start(doc(&lib), 0).unwrap();
    let showing_block = review.current_in(|_| Some(doc(&lib))).unwrap().0.block;
    assert!(review.drop_block_in(|_| Some(doc(&lib)), id(1), T0));
    assert!(matches!(
        review.face(doc(&lib)),
        Face::Card { total: 1, .. }
    ));
    if showing_block == id(1) {
        assert_eq!(question(&mut review, &lib), "Q1");
    }

    assert!(lib.set_card_suspended(space, id(1), false));
    assert!(!lib.card_suspended(id(1)));
    assert_eq!(lib.study_items(items(&lib), today(), false).new.len(), 3);
}

#[test]
fn grading_writes_one_schedule_per_cloze_and_undo_puts_it_back() {
    let mut lib = lib_with(&[(CARD, "{{c1::a}} and {{c2::b}}")]);
    let [c1, c2] = items(&lib)[..] else {
        panic!("two clozes")
    };
    let step = lib
        .grade_card(c1, Grade::Good, Sight::First, today())
        .unwrap();
    assert_eq!(step.before, None);
    let wrote = step.wrote.unwrap();
    assert_eq!((wrote.cloze, wrote.reps), (1, 1));
    assert_eq!(lib.card_schedule(c1.block, 1), Some(&wrote));
    assert_eq!(lib.card_schedule(c2.block, 2), None);
    assert_eq!(lib.card_status(c1, today()), CardStatus::Later);
    assert_eq!(lib.card_status(c2, today()), CardStatus::New);

    // A right repeat leaves it alone, and so has nothing to undo.
    let repeat = lib
        .grade_card(c1, Grade::Easy, Sight::Repeat { new: true }, today())
        .unwrap();
    assert_eq!(repeat.wrote, None);
    assert!(!lib.undo_grade(repeat));

    assert!(lib.undo_grade(step));
    assert_eq!(lib.card_schedule(c1.block, 1), None);
    assert!(matches!(
        recorded(&mut lib).last().unwrap().as_slice(),
        [Change::CardScheduleRemoved { cloze: 1, .. }]
    ));
}

#[test]
fn a_cloze_studies_by_the_old_whole_card_schedule_until_it_is_graded() {
    // As migration 25 leaves a schedule kept before clozes had their own.
    let old = CardSchedule::from_stored(
        id(1),
        space_id(),
        0,
        today().plus(-1),
        Some(today().plus(-4)),
        3.0,
        5.0,
        1,
        0,
    )
    .unwrap();
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            ui: UiState::new(Page::Spaces, Some(space_id())),
            open_document: Some(
                Document::pages(
                    space_id(),
                    vec![block(id(1), &[0x10], CARD, "{{c1::a}} {{c2::b}}", &[])],
                    vec![],
                )
                .unwrap(),
            ),
            card_schedules: vec![old],
            ..Snapshot::default()
        },
        vec![],
        Timestamp::from_millis(0),
    );
    let [c1, c2] = items(&lib)[..] else {
        panic!("two clozes")
    };
    assert_eq!(lib.card_schedule(id(1), 1), Some(&old));
    assert_eq!(lib.card_status(c1, today()), CardStatus::Due);
    assert_eq!(lib.card_status(c2, today()), CardStatus::Due);
    let wrote = lib
        .grade_card(c1, Grade::Good, Sight::First, today())
        .unwrap()
        .wrote
        .unwrap();
    assert_eq!(wrote.reps, 2, "it went on from the old schedule");
    assert_eq!(lib.card_status(c1, today()), CardStatus::Later);
    assert_eq!(lib.card_schedule(id(1), 2), Some(&old));
}

#[test]
fn a_card_keeps_its_schedule_when_it_changes_kind_and_back() {
    let mut lib = lib_with(&[(CARD, "What is FSRS?\nSpaced repetition")]);
    let card = items(&lib)[0];
    let wrote = lib
        .grade_card(card, Grade::Good, Sight::First, today())
        .unwrap()
        .wrote
        .unwrap();
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(1, 0)),
        kind: P,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert!(lib.card_schedule(card.block, 0).is_none());
    assert!(
        recorded(&mut lib)
            .iter()
            .flatten()
            .any(|c| matches!(c, Change::CardScheduleRemoved { .. }))
    );
    lib.undo(space_id(), NOW).unwrap();
    assert_eq!(lib.card_schedule(card.block, 0), Some(&wrote));
    assert!(
        recorded(&mut lib)
            .iter()
            .flatten()
            .any(|c| *c == Change::CardSchedule(wrote))
    );
}

#[test]
fn undo_brings_back_a_deleted_cards_schedule_and_suspension() {
    let mut lib = lib_with(&[(P, "Before"), (CARD, "Q\nA")]);
    let card = items(&lib)[0];
    let wrote = lib
        .grade_card(card, Grade::Hard, Sight::First, today())
        .unwrap()
        .wrote
        .unwrap();
    assert!(lib.set_card_suspended(space_id(), id(2), true));
    let end = doc(&lib).block(id(2)).unwrap().text().len() as u32;
    delete(&mut lib, at(1, 6), at(2, end), DeleteBy::Selection);
    assert!(doc(&lib).block(id(2)).is_none());
    assert!(lib.card_schedule(id(2), 0).is_none());
    assert!(!lib.card_suspended(id(2)));

    lib.undo(space_id(), NOW).unwrap();
    assert_eq!(lib.card_schedule(id(2), 0), Some(&wrote));
    assert!(lib.card_suspended(id(2)));
    lib.redo(space_id(), NOW).unwrap();
    assert!(lib.card_schedule(id(2), 0).is_none());
    lib.undo(space_id(), NOW).unwrap();
    assert_eq!(lib.card_schedule(id(2), 0), Some(&wrote));
}

#[test]
fn a_cut_card_pasted_on_a_page_comes_back_a_card_with_its_schedule() {
    let mut lib = lib_with(&[(P, "Intro"), (CARD, "{{c1::a}} {{c2::b}}"), (P, "")]);
    let space = space_id();
    let [c1, _] = items(&lib)[..] else {
        panic!("two clozes")
    };
    let wrote = lib
        .grade_card(c1, Grade::Good, Sight::First, today())
        .unwrap()
        .wrote
        .unwrap();
    assert!(lib.set_card_suspended(space, id(2), true));

    let copied = lib.copy_blocks(space, &[id(2)]).unwrap();
    assert_eq!(copied.len(), 1);
    let landed = lib.remove_block(space, id(2), NOW).unwrap();
    assert_eq!(landed, caret(at(1, 5)));
    assert!(doc(&lib).block(id(2)).is_none());

    // Into the empty paragraph at the end, which it takes the place of.
    let caret = lib.paste_blocks(space, at(3, 0), &copied, NOW).unwrap();
    assert!(doc(&lib).block(id(3)).is_none());
    let pasted = doc(&lib).block(caret.block).unwrap();
    assert_eq!(pasted.kind(), CARD);
    assert_eq!(pasted.text(), "{{c1::a}} {{c2::b}}");
    let new_id = pasted.id();
    assert_ne!(new_id, id(2));
    let moved = lib.card_schedule(new_id, 1).copied().unwrap();
    assert_eq!(
        moved,
        CardSchedule {
            block: new_id,
            ..wrote
        }
    );
    assert!(lib.card_suspended(new_id));
    assert_eq!(lib.card_schedule(new_id, 2), None);

    // Undoing the paste takes the card away, and redo brings it back whole.
    lib.undo(space, NOW).unwrap();
    assert!(doc(&lib).block(new_id).is_none());
    assert!(lib.card_schedule(new_id, 1).is_none());
    lib.redo(space, NOW).unwrap();
    assert_eq!(lib.card_schedule(new_id, 1), Some(&moved));
}

#[test]
fn a_card_moved_to_another_note_keeps_its_schedule() {
    let mut lib = lib_with(&[(CARD, "Q\nA")]);
    let s1 = space_id();
    let card = items(&lib)[0];
    let wrote = lib
        .grade_card(card, Grade::Easy, Sight::First, today())
        .unwrap()
        .wrote
        .unwrap();
    let canvas = lib.create_space(crate::Layout::Canvas, Timestamp::from_millis(2000));
    let copied = lib.copy_blocks(s1, &[id(1)]).unwrap();
    lib.remove_block(s1, id(1), NOW).unwrap();
    let bx = lib
        .paste_blocks_box(canvas, [40., 60.], &copied, NOW)
        .unwrap();
    let doc2 = lib.document(canvas).unwrap();
    let run = doc2.box_blocks(bx).unwrap();
    let pasted = doc2.get(run.start).unwrap();
    assert_eq!((pasted.kind(), pasted.text()), (CARD, "Q\nA"));
    let moved = lib.card_schedule(pasted.id(), 0).unwrap();
    assert_eq!(moved.space, canvas);
    assert_eq!(
        (moved.due_day, moved.stability),
        (wrote.due_day, wrote.stability)
    );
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
        assert!(
            review
                .grade_in(|s| lib.document(s), Grade::Easy, T0)
                .is_some()
        );
    }
    assert_eq!(spaces, BTreeSet::from([s1, s2]));
}

#[test]
fn only_a_library_holding_a_card_has_cards_to_study() {
    assert!(!lib_with(&[(P, "Not a card"), (CODE, "x\ny")]).has_cards());
    assert!(deck(&questions(1)).has_cards());
}
