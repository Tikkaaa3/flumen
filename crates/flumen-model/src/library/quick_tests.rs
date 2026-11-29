use super::fixture::*;
use super::*;
use crate::review::{Face, Review};
use crate::{BlockKind, Quick, QuickRefused, QuickTo};

const CHECK: BlockKind = BlockKind::Check { done: false };

fn t(ms: i64) -> Timestamp {
    Timestamp::from_millis(ms)
}

/// Each block of the note as (kind, text).
fn blocks(lib: &Lib, id: SpaceId) -> Vec<(BlockKind, String)> {
    lib.document(id)
        .unwrap()
        .iter()
        .map(|(block, _)| (block.kind(), block.text().to_owned()))
        .collect()
}

fn owned(rows: &[(BlockKind, &str)]) -> Vec<(BlockKind, String)> {
    rows.iter().map(|(k, t)| (*k, (*t).to_owned())).collect()
}

fn new_note(lib: &mut Lib, quick: Quick, at: i64) -> SpaceId {
    lib.save_quick(&quick, QuickTo::NewNote, t(at))
        .unwrap()
        .expect("something was kept")
}

fn title(lib: &Lib, id: SpaceId) -> Option<String> {
    lib.space(id)
        .and_then(|space| space.title())
        .map(|title| title.as_str().to_owned())
}

#[test]
fn each_type_lands_in_a_new_scratch_note_as_the_editors_own_blocks() {
    let mut lib = lib_with(&[(P, "kept")]);
    let note = new_note(
        &mut lib,
        Quick::Note("\ncall Ann\r\n\n\tabout the trip\n\n".into()),
        10,
    );
    assert_eq!(
        blocks(&lib, note),
        owned(&[(P, "call Ann"), (P, ""), (P, "\tabout the trip")]),
        "a blank line between two lines and a tab stay; blank ends go"
    );
    assert_eq!(title(&lib, note).as_deref(), Some("call Ann"));
    assert!(lib.is_scratch(note));

    let checklist = new_note(
        &mut lib,
        Quick::Checklist(vec!["milk".into(), "  ".into(), "eggs ".into()]),
        20,
    );
    assert_eq!(
        blocks(&lib, checklist),
        owned(&[(CHECK, "milk"), (CHECK, "eggs")]),
        "no empty paragraph before the first item, and a blank item goes"
    );
    assert_eq!(title(&lib, checklist).as_deref(), Some("milk"));

    let list = new_note(&mut lib, Quick::List(vec!["one".into(), "two".into()]), 30);
    assert_eq!(
        blocks(&lib, list),
        owned(&[(BULLET, "one"), (BULLET, "two")])
    );
    assert!(lib.is_scratch(list));
}

#[test]
fn code_keeps_its_spacing_tabs_and_inner_blank_lines() {
    let mut lib = lib_with(&[(P, "kept")]);
    let typed = "\n\nfn main() {\r\n    let x = 1;\n\n\tprintln!(\"{x}\");  \n}\n\n";
    let note = new_note(&mut lib, Quick::Code(typed.into()), 10);
    assert_eq!(
        blocks(&lib, note),
        owned(&[(
            CODE,
            "fn main() {\n    let x = 1;\n\n\tprintln!(\"{x}\");  \n}"
        )])
    );
    assert_eq!(title(&lib, note).as_deref(), Some("fn main() {"));
    assert_eq!(
        lib.save_quick(&Quick::Code(" \n\t\n".into()), QuickTo::NewNote, t(20)),
        Ok(None),
        "blank code keeps nothing"
    );
}

#[test]
fn blank_captures_change_nothing() {
    let mut lib = lib_with(&[(P, "kept")]);
    lib.sink.clear();
    let before = lib.spaces.len();
    for quick in [
        Quick::Note(" \n\n".into()),
        Quick::Checklist(vec![" ".into()]),
        Quick::List(vec![]),
        Quick::Code("\n".into()),
        Quick::Cards(vec![(" ".into(), "".into())]),
    ] {
        assert!(quick.is_blank(), "{quick:?}");
        assert_eq!(lib.save_quick(&quick, QuickTo::NewNote, t(5)), Ok(None));
        assert_eq!(
            lib.save_quick(&quick, QuickTo::End(space_id()), t(5)),
            Ok(None)
        );
    }
    assert_eq!(lib.spaces.len(), before);
    assert!(lib.sink.is_empty(), "nothing was written");
}

#[test]
fn appending_to_a_picked_note_leaves_what_is_there_alone() {
    let mut lib = lib_with(&[(H1, "Anatomy"), (P, "the heart"), (BULLET, "atria")]);
    let before: Vec<_> = lib
        .document(space_id())
        .unwrap()
        .iter()
        .map(|(block, _)| block.clone())
        .collect();
    let got = lib.save_quick(
        &Quick::Checklist(vec!["read ch. 3".into()]),
        QuickTo::End(space_id()),
        t(10),
    );
    assert_eq!(got, Ok(Some(space_id())));
    let got = lib.save_quick(
        &Quick::Code("  a\n    b".into()),
        QuickTo::End(space_id()),
        t(20),
    );
    assert_eq!(got, Ok(Some(space_id())));
    let after: Vec<_> = lib
        .document(space_id())
        .unwrap()
        .iter()
        .map(|(block, _)| block.clone())
        .collect();
    assert_eq!(
        &after[..3],
        &before[..],
        "the blocks already there are untouched"
    );
    assert_eq!(
        blocks(&lib, space_id())[3..],
        owned(&[(CHECK, "read ch. 3"), (CODE, "  a\n    b")])[..]
    );
    assert!(
        !lib.is_scratch(space_id()),
        "a picked note isn't made scratch"
    );
    assert!(lib.space(space_id()).unwrap().updated_at() >= t(20));
}

#[test]
fn an_empty_last_line_takes_the_capture_and_one_with_text_does_not() {
    let mut lib = lib_with(&[(P, "first"), (P, "")]);
    lib.save_quick(
        &Quick::List(vec!["x".into()]),
        QuickTo::End(space_id()),
        t(10),
    )
    .unwrap();
    assert_eq!(
        blocks(&lib, space_id()),
        owned(&[(P, "first"), (BULLET, "x")])
    );
}

#[test]
fn a_note_not_in_memory_is_asked_for_and_a_gone_one_is_refused() {
    let mut lib = lib_with(&[(P, "kept")]);
    let unloaded = lib.documents.remove(&space_id()).unwrap();
    lib.sink.clear();
    let note = Quick::Note("thought".into());
    assert_eq!(
        lib.save_quick(&note, QuickTo::End(space_id()), t(10)),
        Err(QuickRefused::NeedsDocument(space_id()))
    );
    assert!(lib.sink.is_empty(), "nothing was written while it waits");
    lib.documents
        .insert(space_id(), Loaded::new(unloaded.document));
    assert_eq!(
        lib.save_quick(&note, QuickTo::End(space_id()), t(20)),
        Ok(Some(space_id()))
    );

    lib.trash_space(space_id(), t(30));
    assert_eq!(
        lib.save_quick(&note, QuickTo::End(space_id()), t(40)),
        Err(QuickRefused::NoNote)
    );
    let gone = SpaceId::from_bytes(&[0x42; 16]).unwrap();
    assert_eq!(
        lib.save_quick(&note, QuickTo::End(gone), t(40)),
        Err(QuickRefused::NoNote)
    );
}

#[test]
fn ten_typed_cards_and_four_pasted_are_fourteen_to_study() {
    let mut lib = lib_with(&[(H1, "Anatomy")]);
    for n in 0..10 {
        let card = Quick::Cards(vec![(format!("question {n}"), format!("answer {n}"))]);
        lib.save_quick(&card, QuickTo::End(space_id()), t(10 + n))
            .unwrap();
    }
    let pasted = Quick::Cards(vec![
        ("SA node artery?".into(), "Right coronary".into()),
        ("Resting rate?".into(), "60 to 100".into()),
        ("Anaphylaxis drug?".into(), "Adrenaline".into()),
        ("Vagus on rate?".into(), "Slows it".into()),
    ]);
    lib.save_quick(&pasted, QuickTo::End(space_id()), t(100))
        .unwrap();
    assert_eq!(lib.card_count(space_id()), Some(14));
    let doc = lib.document(space_id()).unwrap();
    let mut review = Review::start(doc, 7).unwrap();
    let Face::Card { total, .. } = review.face(doc) else {
        panic!("a review shows a card first");
    };
    assert_eq!(total, 14);
    assert_eq!(
        blocks(&lib, space_id())[11],
        (
            BlockKind::Card,
            "SA node artery?\nRight coronary".to_owned()
        )
    );
}

#[test]
fn a_half_typed_card_keeps_the_side_it_has() {
    let mut lib = lib_with(&[(P, "kept")]);
    let note = new_note(
        &mut lib,
        Quick::Cards(vec![
            ("only a question".into(), "".into()),
            ("".into(), "only an answer".into()),
            ("multi".into(), "line\nanswer".into()),
        ]),
        10,
    );
    assert_eq!(
        blocks(&lib, note),
        owned(&[
            (BlockKind::Card, "only a question"),
            (BlockKind::Card, "\nonly an answer"),
            (BlockKind::Card, "multi\nline\nanswer"),
        ])
    );
    assert_eq!(lib.card_count(note), Some(3));
}

#[test]
fn a_note_space_takes_the_capture_as_a_new_box() {
    let mut lib = lib_with(&[(P, "kept")]);
    let canvas = lib.create_space(Layout::Canvas, t(5));
    let boxes = lib.document(canvas).unwrap().boxes().len();
    lib.save_quick(
        &Quick::Checklist(vec!["a".into(), "b".into()]),
        QuickTo::End(canvas),
        t(10),
    )
    .unwrap();
    let doc = lib.document(canvas).unwrap();
    assert_eq!(doc.boxes().len(), boxes + 1);
    let kinds: Vec<_> = doc
        .iter()
        .filter(|(block, _)| block.has_text())
        .map(|(block, _)| (block.kind(), block.text().to_owned()))
        .collect();
    assert_eq!(kinds, owned(&[(CHECK, "a"), (CHECK, "b")]));
}

#[test]
fn the_bar_offers_named_notes_the_one_opened_last_first() {
    let mut lib = lib_with(&[(P, "kept")]);
    let a = new_note(&mut lib, Quick::Note("Anatomy".into()), 10);
    let b = new_note(&mut lib, Quick::Note("Pharmacology".into()), 20);
    let ids: Vec<SpaceId> = lib.quick_targets("").iter().map(|s| s.id()).collect();
    assert_eq!(&ids[..2], &[b, a]);
    let ids: Vec<SpaceId> = lib.quick_targets("anat").iter().map(|s| s.id()).collect();
    assert_eq!(ids, vec![a]);
    lib.trash_space(a, t(30));
    assert!(lib.quick_targets("anat").is_empty());
}

#[test]
fn the_bar_offers_an_untitled_note_by_the_name_it_shows() {
    let mut lib = lib_with(&[(P, "kept")]);
    let untitled = lib.create_space(Layout::Pages, t(10));
    let ids: Vec<SpaceId> = lib.quick_targets("").iter().map(|s| s.id()).collect();
    assert!(ids.contains(&untitled));
    let ids: Vec<SpaceId> = lib.quick_targets("untit").iter().map(|s| s.id()).collect();
    assert!(ids.contains(&untitled));
    assert!(lib.quick_targets("anat").is_empty());
}
