use super::fixture::*;
use super::*;
use crate::{DeleteBy, InsertBy};

const P: BlockKind = BlockKind::Paragraph;

fn later(ms: i64) -> Timestamp {
    Timestamp::from_millis(NOW.as_millis() + ms)
}

#[test]
fn a_restore_brings_back_the_text_and_ink_and_is_one_undo_step() {
    let mut lib = lib_with_ink(&[(P, "one"), (P, "two")], &[text_ink(id(1), 1)]);
    let kept = doc(&lib).clone();
    // Paste over the page: a new line, the first one gone with its ink.
    enter(&mut lib, at(2, 3));
    type_text(&mut lib, at(2, 3), "!", InsertBy::Typing);
    delete(&mut lib, at(1, 0), at(2, 0), DeleteBy::Char);
    assert_ne!(blocks(&lib), blocks_of(&kept));
    let edited = blocks(&lib);
    recorded(&mut lib);

    assert!(lib.restore_version(space_id(), &kept, later(10)));
    assert_eq!(blocks(&lib), [(P, "one".into()), (P, "two".into())]);
    assert_eq!(ink(&lib), vec![(sid(1), text_ink(id(1), 1))]);
    assert_eq!(id_at(&lib, 0), id(1), "the version's own ids come back");
    assert_eq!(recorded(&mut lib).len(), 1, "one batch");

    lib.undo(space_id(), later(20));
    assert_eq!(blocks(&lib), edited, "one undo takes the restore back");
    lib.redo(space_id(), later(30));
    assert_eq!(blocks(&lib), [(P, "one".into()), (P, "two".into())]);
}

#[test]
fn a_restore_of_the_note_as_it_is_changes_nothing() {
    let mut lib = lib_with(&[(P, "same")]);
    let kept = doc(&lib).clone();
    recorded(&mut lib);
    assert!(lib.restore_version(space_id(), &kept, later(10)));
    assert!(recorded(&mut lib).is_empty());
    assert_eq!(lib.undo(space_id(), later(20)), None, "no step was made");
}

#[test]
fn a_version_of_another_layout_is_refused_and_an_empty_page_leaves_one_line() {
    let mut lib = lib_with(&[(P, "text")]);
    let canvas = Document::canvas(space_id(), None, vec![], vec![], vec![]).unwrap();
    assert!(!lib.restore_version(space_id(), &canvas, later(10)));
    assert_eq!(blocks(&lib), [(P, "text".into())]);
    let empty = Document::pages(space_id(), vec![], vec![]).unwrap();
    assert!(lib.restore_version(space_id(), &empty, later(10)));
    assert_eq!(blocks(&lib), [(P, String::new())]);
}

#[test]
fn a_preview_shows_the_version_and_refuses_edits_until_it_ends() {
    let mut lib = lib_with(&[(P, "old")]);
    let kept = doc(&lib).clone();
    type_text(&mut lib, at(1, 3), " and new", InsertBy::Paste);
    recorded(&mut lib);

    assert!(lib.preview_version(space_id(), kept));
    assert!(lib.previewing(space_id()));
    let shown: Vec<String> = lib
        .shown(space_id())
        .unwrap()
        .iter()
        .map(|(block, _)| block.text().to_string())
        .collect();
    assert_eq!(shown, ["old"]);
    assert_eq!(
        blocks(&lib),
        [(P, "old and new".into())],
        "the note is untouched"
    );
    // The view's revisions never meet the note's.
    let shown_rev = lib.shown(space_id()).unwrap().iter().next().unwrap().1;
    let own_rev = doc(&lib).iter().next().unwrap().1;
    assert_ne!(shown_rev, own_rev);

    assert_eq!(type_text(&mut lib, at(1, 0), "x", InsertBy::Typing), None);
    assert_eq!(lib.undo(space_id(), later(10)), None);
    assert!(
        recorded(&mut lib).is_empty(),
        "nothing typed on a version is saved"
    );

    lib.end_preview(space_id());
    assert!(!lib.previewing(space_id()));
    assert!(type_text(&mut lib, at(1, 0), "x", InsertBy::Typing).is_some());
}

#[test]
fn a_restore_ends_the_preview() {
    let mut lib = lib_with(&[(P, "old")]);
    let kept = doc(&lib).clone();
    type_text(&mut lib, at(1, 3), "er", InsertBy::Paste);
    assert!(lib.preview_version(space_id(), kept.clone()));
    assert!(lib.restore_version(space_id(), &kept, later(10)));
    assert!(!lib.previewing(space_id()));
    assert_eq!(blocks(&lib), [(P, "old".into())]);
}

fn blocks_of(doc: &Document) -> Vec<(BlockKind, String)> {
    doc.iter()
        .map(|(block, _)| (block.kind(), block.text().to_string()))
        .collect()
}

#[test]
fn a_canvas_restore_takes_out_a_box_the_version_lacks_and_undo_brings_it_back() {
    let mut lib = canvas_with(&[&[(P, "kept")], &[(P, "added later"), (P, "two lines")]]);
    let version = doc(&canvas_with(&[&[(P, "kept, as it was")]])).clone();
    assert!(lib.restore_version(space_id(), &version, later(10)));
    assert_eq!(
        boxed_blocks(&lib),
        [(Some(bx(1)), "kept, as it was".into())]
    );
    assert_eq!(doc(&lib).boxes().len(), 1);

    lib.undo(space_id(), later(20));
    assert_eq!(
        boxed_blocks(&lib),
        [
            (Some(bx(1)), "kept".into()),
            (Some(bx(2)), "added later".into()),
            (Some(bx(2)), "two lines".into()),
        ]
    );
}
