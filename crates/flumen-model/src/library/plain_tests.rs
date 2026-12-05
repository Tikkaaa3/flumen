//! The user's typing into a note Connect copies into AI apps lands as plain
//! text, at the input itself; undo and redo bring back what was there.

use std::collections::BTreeSet;

use super::fixture::{
    Lib, NOW, P, apply_at, at, blocks, caret, id, lib_with, range, recorded, space_id, type_text,
};
use crate::{Edit, Fragment, InsertBy, MarkSet, Point, Selected};

#[test]
fn typing_and_pasting_into_a_shared_note_lands_as_plain_text() {
    let mut lib = lib_with(&[(P, "Run ")]);
    assert!(lib.set_plain_notes(BTreeSet::from([space_id()])));
    type_text(&mut lib, at(1, 4), "tests \u{1F680}", InsertBy::Typing);
    assert_eq!(blocks(&lib), vec![(P, "Run tests ".to_owned())]);
    type_text(
        &mut lib,
        at(1, 10),
        "first\u{200B}\u{2764}\u{FE0F}.",
        InsertBy::Paste,
    );
    assert_eq!(blocks(&lib), vec![(P, "Run tests first.".to_owned())]);
}

#[test]
fn undo_and_redo_bring_back_what_was_there_without_a_loop() {
    let mut lib = lib_with(&[(P, "Old \u{1F600}")]);
    lib.set_plain_notes(BTreeSet::from([space_id()]));
    // What it held before it was shared stays until the one clean.
    type_text(&mut lib, at(1, 8), " new", InsertBy::Paste);
    assert_eq!(blocks(&lib), vec![(P, "Old \u{1F600} new".to_owned())]);
    lib.undo(space_id(), NOW).unwrap();
    assert_eq!(blocks(&lib), vec![(P, "Old \u{1F600}".to_owned())]);
    lib.redo(space_id(), NOW).unwrap();
    assert_eq!(blocks(&lib), vec![(P, "Old \u{1F600} new".to_owned())]);
    lib.undo(space_id(), NOW).unwrap();
    assert!(
        lib.undo(space_id(), NOW).is_none(),
        "one step, no strip step"
    );
}

#[test]
fn the_one_clean_keeps_a_version_and_no_undo_step() {
    let mut lib = lib_with(&[(P, "Ship \u{1F680} it")]);
    recorded(&mut lib);
    assert_eq!(lib.clean_unplain(space_id(), NOW), 1);
    assert_eq!(blocks(&lib), vec![(P, "Ship  it".to_owned())]);
    assert_eq!(recorded(&mut lib).len(), 1, "saved");
    assert!(lib.undo(space_id(), NOW).is_none(), "off the undo stack");
    assert_eq!(lib.clean_unplain(space_id(), NOW), 0);
    // Elsewhere, emoji stay.
    let mut other = lib_with(&[(P, "Party")]);
    type_text(&mut other, at(1, 5), " \u{1F389}", InsertBy::Typing);
    assert_eq!(blocks(&other), vec![(P, "Party \u{1F389}".to_owned())]);
}

/// One step of an IME composition over `marked`, as the editor makes it,
/// and the range the editor marks after it: back from the caret by what
/// the text took.
fn compose(lib: &mut Lib, marked: (Point, Point), text: &str, by: InsertBy) -> (Point, Point) {
    let edit = Edit::Insert {
        range: range(lib, marked.0, marked.1),
        text: text.into(),
        marks: MarkSet::EMPTY,
        by,
    };
    let Some(Selected::Text(selection)) = apply_at(lib, caret(marked.1), edit) else {
        panic!("{text:?} landed nowhere");
    };
    let doc = lib.document(space_id()).unwrap();
    let head = selection.head;
    let start = doc
        .from_utf16(doc.to_utf16(head) - Edit::placed_utf16_len(text))
        .unwrap();
    (start, head)
}

#[test]
fn a_composition_lands_as_the_ime_gives_it_and_its_end_lands_plain() {
    let mut lib = lib_with(&[(P, "abcdef")]);
    lib.set_plain_notes(BTreeSet::from([space_id()]));
    let mut marked = (at(1, 6), at(1, 6));
    // A Japanese IME's candidates can be emoji: each replaces only the
    // composition, never the user's own text before it.
    for (text, by) in [
        ("\u{306F}", InsertBy::Composition),
        ("\u{1F680}", InsertBy::CompositionUpdate),
        ("\u{306F}\u{1F389}", InsertBy::CompositionUpdate),
    ] {
        marked = compose(&mut lib, marked, text, by);
        assert_eq!(blocks(&lib), vec![(P, format!("abcdef{text}"))], "{text:?}");
    }
    // Its end lands plain, in the composition's place.
    compose(
        &mut lib,
        marked,
        "\u{306F}\u{1F389}",
        InsertBy::CompositionEnd,
    );
    assert_eq!(blocks(&lib), vec![(P, "abcdef\u{306F}".to_owned())]);
    // One undo step takes the composition, and the user's text stays.
    lib.undo(space_id(), NOW).unwrap();
    assert_eq!(blocks(&lib), vec![(P, "abcdef".to_owned())]);
}

#[test]
fn vims_line_put_into_a_shared_note_lands_plain() {
    let pasted = "Pasted \u{1F680}\u{202E}\u{E0041}";
    let mut lib = lib_with(&[(P, "Keep"), (P, pasted)]);
    let fragment = |lib: &Lib, n: u8| {
        let doc = lib.document(space_id()).unwrap();
        let copied = doc.range(at(n, 0), at(n, pasted.len() as u32)).unwrap();
        Fragment::of(doc, copied).unwrap()
    };
    let lines = fragment(&lib, 2);
    lib.set_plain_notes(BTreeSet::from([space_id()]));
    let put = Edit::PutLines {
        at: id(1),
        below: true,
        lines,
    };
    apply_at(&mut lib, caret(at(1, 0)), put).unwrap();
    assert_eq!(blocks(&lib)[1], (P, "Pasted ".to_owned()));
    // Inside many edits too.
    let lines = fragment(&lib, 2);
    let many = Edit::Many {
        edits: vec![Edit::PutLines {
            at: id(1),
            below: false,
            lines,
        }],
        selected: caret(at(1, 0)),
    };
    apply_at(&mut lib, caret(at(1, 0)), many).unwrap();
    assert_eq!(blocks(&lib)[0], (P, "Pasted ".to_owned()));
}

#[test]
fn the_one_clean_takes_in_the_name_and_alt_text_and_the_users_rename_lands_plain() {
    let image = crate::BlockKind::Image {
        image: crate::Image {
            hash: crate::ImageHash::from_bytes([0xab; 32]),
            size: crate::PixelSize {
                width: std::num::NonZeroU32::new(640).unwrap(),
                height: std::num::NonZeroU32::new(480).unwrap(),
            },
        },
        fit: crate::ImageFit::Own(crate::ImageWidth::from_stored(320).unwrap()),
    };
    let mut lib = lib_with(&[(P, "Plain words."), (image, "")]);
    let alt = Edit::SetAlt {
        block: id(2),
        alt: "Logo \u{1F680}\u{200B}".into(),
    };
    apply_at(&mut lib, caret(at(1, 0)), alt).unwrap();
    lib.rename_space(space_id(), "Rules \u{1F680}", NOW);
    recorded(&mut lib);
    assert_eq!(lib.clean_unplain(space_id(), NOW), 3);
    let doc = lib.document(space_id()).unwrap();
    assert_eq!(doc.block(id(2)).unwrap().alt(), "Logo");
    let title = lib
        .space(space_id())
        .unwrap()
        .title()
        .unwrap()
        .as_str()
        .to_owned();
    assert!(crate::plain::first_unplain(&title).is_none(), "{title:?}");
    assert!(title.starts_with("Rules"), "{title:?}");
    assert_eq!(lib.clean_unplain(space_id(), NOW), 0, "once");
    // The user's own rename of a shared note lands plain; elsewhere, as
    // typed.
    lib.set_plain_notes(BTreeSet::from([space_id()]));
    lib.rename_space_typed(space_id(), "Ship \u{1F680} it", NOW);
    let title = lib
        .space(space_id())
        .unwrap()
        .title()
        .unwrap()
        .as_str()
        .to_owned();
    assert_eq!(title, "Ship it");
    lib.set_plain_notes(BTreeSet::new());
    lib.rename_space_typed(space_id(), "Party \u{1F389}", NOW);
    let title = lib
        .space(space_id())
        .unwrap()
        .title()
        .unwrap()
        .as_str()
        .to_owned();
    assert_eq!(title, "Party \u{1F389}");
}

#[test]
fn a_composition_the_ime_leaves_unended_lands_plain_too() {
    // The focus or the caret leaves it, so no end arrives: it stays as it
    // stands, plain in a shared note.
    let mut lib = lib_with(&[(P, "abc")]);
    lib.set_plain_notes(BTreeSet::from([space_id()]));
    let marked = compose(
        &mut lib,
        (at(1, 3), at(1, 3)),
        "\u{306F}\u{1F389}",
        InsertBy::Composition,
    );
    assert_eq!(
        lib.end_composition(space_id(), marked.0, marked.1, NOW),
        Some(4)
    );
    assert_eq!(blocks(&lib), vec![(P, "abc\u{306F}".to_owned())]);
    // Plain already: nothing to do.
    let marked = compose(&mut lib, (at(1, 6), at(1, 6)), "x", InsertBy::Composition);
    assert_eq!(
        lib.end_composition(space_id(), marked.0, marked.1, NOW),
        None
    );
    // Elsewhere, it stays as typed.
    let mut other = lib_with(&[(P, "abc")]);
    let marked = compose(
        &mut other,
        (at(1, 3), at(1, 3)),
        "\u{1F389}",
        InsertBy::Composition,
    );
    assert_eq!(
        other.end_composition(space_id(), marked.0, marked.1, NOW),
        None
    );
    assert_eq!(blocks(&other), vec![(P, "abc\u{1F389}".to_owned())]);
}

#[test]
fn the_one_clean_leaves_visible_signs_and_needed_joiners() {
    let text = "\u{06DD}\u{0663} \u{0600}\u{0661} \u{070F}\u{0710} \u{1780}\u{200C}\u{17B6} \u{07CA}\u{200D}\u{07CB}";
    let mut lib = lib_with(&[(P, text)]);
    assert_eq!(lib.clean_unplain(space_id(), NOW), 0);
    assert_eq!(blocks(&lib), vec![(P, text.to_owned())]);
    // A private-use glyph the user had stays too; only an AI app's write
    // is refused one.
    let mut lib = lib_with(&[(P, "Icon \u{E000}")]);
    assert_eq!(lib.clean_unplain(space_id(), NOW), 0);
}
