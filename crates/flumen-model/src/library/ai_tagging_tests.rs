//! The AI tag and shared folders (M31c): sharing tags, moves in tag, moves
//! out untag, unsharing untags, the Trash keeps tags, and the one-time
//! pass.

use super::*;
use crate::tag::{TagColor, TagName};

type Lib = Library<Vec<Vec<Change>>>;

const TAG: &str = "ai";

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open() -> Lib {
    let mut lib = Library::open(
        Snapshot {
            ui: UiState::new(Page::Spaces, None),
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );
    lib.sink.clear();
    lib
}

fn scope() -> AiScope {
    AiScope::new(TAG)
}

/// A note the user makes in `folder`, as the notes bar's `+` does.
fn note(lib: &mut Lib, folder: Option<FolderId>) -> SpaceId {
    let id = lib.new_note(Layout::Pages, t(5)).unwrap();
    lib.set_space_folder(id, folder).unwrap();
    id
}

fn tagged(lib: &Lib, id: SpaceId) -> bool {
    lib.ai_tag_id(TAG)
        .is_some_and(|tag| lib.space(id).unwrap().tags().contains(&tag))
}

/// Puts `tag` on `id` by hand, as the tag menu does.
fn tag_by_hand(lib: &mut Lib, id: SpaceId, tag: &str) {
    lib.tag_space(id, &TagName::parse(tag).unwrap(), t(6))
        .unwrap();
}

#[test]
fn only_the_tag_lets_an_agent_see_a_note_in_the_trash_too() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    let inside = note(&mut lib, None);
    let loose = note(&mut lib, None);
    tag_by_hand(&mut lib, loose, TAG);
    // A shared flag alone, with no tag, shows nothing: the note was put in
    // by a store from before M31c.
    lib.folders
        .get_mut(&shared)
        .unwrap()
        .set_shared_with_ai(true, t(2));
    lib.spaces
        .get_mut(&inside)
        .unwrap()
        .set_folder(Some(shared));
    let s = scope();
    assert!(
        !lib.ai_visible(inside, &s),
        "the folder alone shares nothing"
    );
    assert!(lib.ai_visible(loose, &s));
    assert!(
        lib.ai_folder_shows(shared, &s),
        "a shared folder's name shows"
    );
    lib.trash_space(inside, t(3));
    lib.trash_space(loose, t(3));
    assert!(lib.ai_visible_trashed(inside, &s).is_none());
    assert!(lib.ai_visible_trashed(loose, &s).is_some());
    // A tagged note in a private folder shows, and so does that folder's
    // name, but not the private notes beside it.
    let private = lib.create_folder("Private", None, t(4)).unwrap();
    let seen = note(&mut lib, Some(private));
    let unseen = note(&mut lib, Some(private));
    tag_by_hand(&mut lib, seen, TAG);
    assert!(lib.ai_visible(seen, &s) && !lib.ai_visible(unseen, &s));
    assert!(lib.ai_folder_shows(private, &s));
}

#[test]
fn sharing_a_folder_tags_every_note_in_it_at_any_depth_trashed_ones_too() {
    let mut lib = open();
    let top = lib.create_folder("Work", None, t(1)).unwrap();
    let deep = lib.create_folder("Deep", Some(top), t(1)).unwrap();
    let outside = lib.create_folder("Other", None, t(1)).unwrap();
    let a = note(&mut lib, Some(top));
    let b = note(&mut lib, Some(deep));
    let gone = note(&mut lib, Some(deep));
    let other = note(&mut lib, Some(outside));
    lib.trash_space(gone, t(2));
    assert!(lib.ai_tag_id(TAG).is_none(), "no note carries it yet");
    lib.sink.clear();
    lib.set_folder_shared(top, true, t(3)).unwrap();
    for id in [a, b, gone] {
        assert!(tagged(&lib, id));
    }
    assert!(!tagged(&lib, other));
    // One save holds the folder, the new tag, and each note.
    assert_eq!(lib.sink.len(), 1);
    let s = scope();
    assert!(lib.ai_visible(a, &s) && lib.ai_visible(b, &s));
    assert!(lib.ai_visible_trashed(gone, &s).is_some());
    // Sharing what is shared changes nothing.
    lib.sink.clear();
    lib.set_folder_shared(top, true, t(4)).unwrap();
    assert!(lib.sink.is_empty());
}

#[test]
fn a_note_made_in_a_shared_folder_is_tagged_by_the_user_or_an_agent() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let deep = lib.create_folder("Deeper", Some(shared), t(3)).unwrap();
    let mine = note(&mut lib, Some(deep));
    assert!(tagged(&lib, mine), "the user's note");
    let s = scope();
    let (theirs, _) = lib
        .create_ai_page_in(Some("Agent note"), vec![], Some(shared), &s, &[], t(4))
        .unwrap();
    assert!(tagged(&lib, theirs), "the agent's note");
    // A note made outside shared folders stays private.
    let private = note(&mut lib, None);
    assert!(!tagged(&lib, private));
}

#[test]
fn a_move_in_tags_a_move_out_untags_and_a_hand_tag_outside_stays() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    let inner = lib.create_folder("Inner", Some(shared), t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let plain = lib.create_folder("Plain", None, t(1)).unwrap();
    let other = lib.create_folder("Other", None, t(1)).unwrap();
    let id = note(&mut lib, Some(plain));
    lib.set_space_folder(id, Some(shared)).unwrap();
    assert!(tagged(&lib, id), "moved in");
    lib.set_space_folder(id, Some(inner)).unwrap();
    assert!(tagged(&lib, id), "moved within the shared folders");
    lib.set_space_folder(id, Some(plain)).unwrap();
    assert!(!tagged(&lib, id), "moved out");
    assert!(!lib.ai_visible(id, &scope()));
    assert!(lib.ai_tag_id(TAG).is_none(), "a tag no note carries goes");
    lib.set_space_folder(id, Some(shared)).unwrap();
    lib.set_space_folder(id, None).unwrap();
    assert!(!tagged(&lib, id), "moved out to the top level");

    // Tagged by hand outside the shared folders, it keeps the tag as it
    // moves between folders that aren't shared.
    let hand = note(&mut lib, Some(plain));
    tag_by_hand(&mut lib, hand, TAG);
    lib.set_space_folder(hand, Some(other)).unwrap();
    lib.set_space_folder(hand, None).unwrap();
    assert!(tagged(&lib, hand));
    // Its other tags never change.
    let both = note(&mut lib, Some(shared));
    tag_by_hand(&mut lib, both, "plan");
    lib.set_space_folder(both, Some(plain)).unwrap();
    let names: Vec<String> = lib
        .space(both)
        .unwrap()
        .tags()
        .iter()
        .map(|tag| lib.tag(*tag).unwrap().name().as_str().to_owned())
        .collect();
    assert_eq!(names, ["plan"]);
}

#[test]
fn moving_a_folder_tags_or_untags_every_note_below_it() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let plain = lib.create_folder("Plain", None, t(1)).unwrap();
    let moving = lib.create_folder("Moving", Some(plain), t(1)).unwrap();
    let below = lib.create_folder("Below", Some(moving), t(1)).unwrap();
    let a = note(&mut lib, Some(moving));
    let b = note(&mut lib, Some(below));
    let gone = note(&mut lib, Some(below));
    lib.trash_space(gone, t(3));
    let stays = note(&mut lib, Some(plain));
    lib.move_folder(moving, Some(shared), t(4)).unwrap();
    for id in [a, b, gone] {
        assert!(tagged(&lib, id), "moved in with its folder");
    }
    assert!(!tagged(&lib, stays));
    lib.move_folder(moving, None, t(5)).unwrap();
    for id in [a, b, gone] {
        assert!(!tagged(&lib, id), "moved out with its folder");
    }
    // A shared folder moved anywhere keeps its notes tagged.
    let c = note(&mut lib, Some(shared));
    lib.move_folder(shared, Some(plain), t(6)).unwrap();
    assert!(tagged(&lib, c));
    // Deleting a shared folder puts its notes in its parent, which isn't
    // shared, so they lose the tag.
    lib.delete_folder(shared, t(7)).unwrap();
    assert_eq!(lib.space_folder(c), Some(plain));
    assert!(!tagged(&lib, c));
}

#[test]
fn unsharing_untags_every_note_in_it_trashed_ones_too() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    let inner = lib.create_folder("Inner", Some(shared), t(1)).unwrap();
    let a = note(&mut lib, Some(shared));
    let b = note(&mut lib, Some(inner));
    let gone = note(&mut lib, Some(inner));
    lib.trash_space(gone, t(2));
    // Tagged by hand before the folder was shared: unsharing takes it off
    // too, as agreed.
    tag_by_hand(&mut lib, a, TAG);
    lib.set_folder_shared(shared, true, t(3)).unwrap();
    // Unsharing a folder inside one still shared changes no tag.
    lib.set_folder_shared(inner, true, t(4)).unwrap();
    lib.set_folder_shared(inner, false, t(5)).unwrap();
    assert!(tagged(&lib, b) && tagged(&lib, gone));
    lib.set_folder_shared(shared, false, t(6)).unwrap();
    for id in [a, b, gone] {
        assert!(!tagged(&lib, id));
    }
    let s = scope();
    assert!(lib.ai_visible_notes(&s).is_empty());
    assert!(lib.ai_trashed_notes(&s).is_empty());
    assert!(lib.ai_visible_folders(&s).is_empty());
}

#[test]
fn an_agent_finds_a_shared_note_in_the_trash_and_restores_it() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let id = note(&mut lib, Some(shared));
    let s = scope();
    // As `trash_note` and `restore_note` do, after checking the scope.
    assert!(lib.ai_visible(id, &s));
    lib.trash_space(id, t(3));
    assert!(tagged(&lib, id), "trashing keeps the tag");
    assert!(lib.ai_visible_trashed(id, &s).is_some());
    // Unshared while it is in the Trash, it drops out of sight there.
    let other = note(&mut lib, Some(shared));
    lib.trash_space(other, t(4));
    lib.delete_folder(shared, t(5)).unwrap();
    assert!(lib.ai_visible_trashed(id, &s).is_none());
    // A note whose folder is gone keeps a tag given by hand, in the Trash.
    let loose = note(&mut lib, None);
    tag_by_hand(&mut lib, loose, TAG);
    let folder = lib.create_folder("Gone", None, t(6)).unwrap();
    lib.set_space_folder(loose, Some(folder)).unwrap();
    lib.trash_space(loose, t(7));
    lib.delete_folder(folder, t(8)).unwrap();
    assert!(lib.ai_visible_trashed(loose, &s).is_some());
    lib.restore_space(loose, t(9));
    assert!(tagged(&lib, loose), "restoring keeps the tag");
    assert!(lib.ai_visible(loose, &s));
}

#[test]
fn the_pass_tags_every_note_already_in_a_shared_folder_and_then_none() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    let inner = lib.create_folder("Inner", Some(shared), t(1)).unwrap();
    let plain = lib.create_folder("Plain", None, t(1)).unwrap();
    let a = note(&mut lib, None);
    let b = note(&mut lib, None);
    let gone = note(&mut lib, None);
    let other = note(&mut lib, Some(plain));
    // A store from before M31c: shared folders whose notes carry no tag.
    lib.folders
        .get_mut(&shared)
        .unwrap()
        .set_shared_with_ai(true, t(2));
    lib.spaces.get_mut(&a).unwrap().set_folder(Some(shared));
    lib.spaces.get_mut(&b).unwrap().set_folder(Some(inner));
    lib.spaces.get_mut(&gone).unwrap().set_folder(Some(inner));
    lib.trash_space(gone, t(3));
    assert!(lib.ai_visible_notes(&scope()).is_empty());
    lib.sink.clear();
    assert_eq!(lib.tag_shared_notes(t(4)), 3);
    assert_eq!(lib.sink.len(), 1, "one save");
    for id in [a, b, gone] {
        assert!(tagged(&lib, id));
    }
    assert!(!tagged(&lib, other));
    assert_eq!(lib.ai_visible_notes(&scope()).len(), 2);
    // Run again, it finds nothing to do and saves nothing.
    lib.sink.clear();
    assert_eq!(lib.tag_shared_notes(t(5)), 0);
    assert!(lib.sink.is_empty());
}

#[test]
fn strict_still_holds_an_agent_to_its_project() {
    let mut lib = open();
    let projects = lib.create_folder("Projects", None, t(1)).unwrap();
    let flumen = lib.create_folder("Flumen", Some(projects), t(1)).unwrap();
    let orbit = lib.create_folder("Orbit", Some(projects), t(1)).unwrap();
    lib.set_folder_shared(flumen, true, t(2)).unwrap();
    lib.set_folder_shared(orbit, true, t(2)).unwrap();
    let mine = note(&mut lib, Some(flumen));
    let theirs = note(&mut lib, Some(orbit));
    let loose = note(&mut lib, None);
    tag_by_hand(&mut lib, loose, TAG);
    let strict = scope().with_project(Some(flumen), true);
    assert!(lib.ai_visible(mine, &strict));
    assert!(
        !lib.ai_visible(theirs, &strict),
        "tagged, but in another project"
    );
    assert!(!lib.ai_visible(loose, &strict));
    lib.trash_space(theirs, t(3));
    lib.trash_space(mine, t(3));
    let trashed: Vec<SpaceId> = lib
        .ai_trashed_notes(&strict)
        .iter()
        .map(|(n, _)| n.id())
        .collect();
    assert_eq!(trashed, [mine]);
    // Not strict, every tagged note shows.
    assert!(lib.ai_visible(loose, &scope().with_project(Some(flumen), false)));
}

#[test]
fn a_new_ai_tag_moves_from_every_note_that_had_the_old_one() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let inside = note(&mut lib, Some(shared));
    let hidden = note(&mut lib, Some(shared));
    let ai = lib.ai_tag_id(TAG).unwrap();
    lib.untag_space(hidden, ai).unwrap();
    let hand = note(&mut lib, None);
    tag_by_hand(&mut lib, hand, TAG);
    let gone = note(&mut lib, Some(shared));
    lib.trash_space(gone, t(3));
    assert!(!lib.move_ai_tag("  "), "not a tag name");
    assert_eq!(lib.ai_tag().as_str(), TAG);
    assert!(lib.move_ai_tag("#agents"));
    assert_eq!(lib.ai_tag().as_str(), "agents");
    let agents = AiScope::new("agents");
    for id in [inside, hand] {
        assert!(lib.ai_visible(id, &agents));
    }
    assert!(lib.ai_visible_trashed(gone, &agents).is_some());
    assert!(
        !lib.ai_visible(hidden, &agents),
        "hidden by hand stays hidden"
    );
    assert!(lib.ai_tag_id(TAG).is_none(), "the old tag is gone");
    // The review's case: unsharing now takes the only AI tag off, so going
    // back to the old name shares none of them again.
    lib.set_folder_shared(shared, false, t(4)).unwrap();
    assert!(lib.move_ai_tag(TAG));
    let back = AiScope::new(TAG);
    assert!(!lib.ai_visible(inside, &back) && !lib.ai_visible(hidden, &back));
    assert!(
        lib.ai_visible(hand, &back),
        "the hand tag moved back with it"
    );
}

#[test]
fn a_new_ai_tag_another_note_carries_merges_and_says_how_many_join() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let inside = note(&mut lib, Some(shared));
    let work = note(&mut lib, None);
    tag_by_hand(&mut lib, work, "work");
    let both = note(&mut lib, Some(shared));
    tag_by_hand(&mut lib, both, "work");
    assert_eq!(
        lib.notes_joining_ai_tag("Work"),
        1,
        "only the note not shared yet"
    );
    assert_eq!(lib.notes_joining_ai_tag(TAG), 0);
    assert_eq!(lib.notes_joining_ai_tag("nothing"), 0);
    assert!(lib.move_ai_tag("work"));
    let s = AiScope::new("work");
    for id in [inside, work, both] {
        assert!(lib.ai_visible(id, &s));
    }
    assert!(lib.ai_tag_id(TAG).is_none());
}

/// The names of the tags `id` carries, in order.
fn tag_names(lib: &Lib, id: SpaceId) -> Vec<String> {
    let mut names: Vec<String> = lib
        .space(id)
        .unwrap()
        .tags()
        .iter()
        .map(|tag| lib.tag(*tag).unwrap().name().as_str().to_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn undoing_a_share_takes_off_only_the_tags_it_put_on() {
    let mut lib = open();
    let folder = lib.create_folder("Private", None, t(1)).unwrap();
    let hand = note(&mut lib, Some(folder));
    tag_by_hand(&mut lib, hand, TAG);
    let ai = lib.ai_tag_id(TAG).unwrap();
    lib.set_tag_color(ai, Some(TagColor::Red)).unwrap();
    let plain = note(&mut lib, Some(folder));
    lib.set_folder_shared(folder, true, t(2)).unwrap();
    let tagging = lib.last_ai_tagging();
    assert_eq!(tagging.tagged(), [plain]);
    lib.undo_folder_shared(folder, false, &tagging, t(3))
        .unwrap();
    assert!(!lib.folder(folder).unwrap().shared_with_ai());
    assert!(tagged(&lib, hand), "the hand tag stays");
    assert!(!tagged(&lib, plain));
    assert_eq!(lib.ai_tag_id(TAG), Some(ai), "the tag record stays");
    assert_eq!(lib.tag(ai).unwrap().picked_color(), Some(TagColor::Red));
}

#[test]
fn undoing_a_share_of_a_parent_leaves_a_note_hidden_by_hand_hidden() {
    let mut lib = open();
    let parent = lib.create_folder("Parent", None, t(1)).unwrap();
    let child = lib.create_folder("Child", Some(parent), t(1)).unwrap();
    lib.set_folder_shared(child, true, t(2)).unwrap();
    let hidden = note(&mut lib, Some(child));
    let ai = lib.ai_tag_id(TAG).unwrap();
    lib.untag_space(hidden, ai).unwrap();
    lib.set_folder_shared(parent, true, t(3)).unwrap();
    assert!(tagged(&lib, hidden), "sharing by name tags it");
    let tagging = lib.last_ai_tagging();
    lib.undo_folder_shared(parent, false, &tagging, t(4))
        .unwrap();
    assert!(!tagged(&lib, hidden), "Undo hides it again");
    assert!(lib.folder(child).unwrap().shared_with_ai());
}

#[test]
fn undoing_a_move_puts_the_tags_back_as_they_were() {
    let mut lib = open();
    let private = lib.create_folder("Private", None, t(1)).unwrap();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    // Tagged by hand in a private folder, moved into a shared one, and
    // back by Undo: the tag stays.
    let hand = note(&mut lib, Some(private));
    tag_by_hand(&mut lib, hand, TAG);
    tag_by_hand(&mut lib, hand, "plan");
    lib.set_space_folder(hand, Some(shared)).unwrap();
    let tagging = lib.last_ai_tagging();
    assert!(tagging.is_empty(), "it carried the tag already");
    lib.undo_space_folder(hand, Some(private), &tagging)
        .unwrap();
    assert_eq!(lib.space_folder(hand), Some(private));
    assert_eq!(tag_names(&lib, hand), ["ai", "plan"]);

    // Out of a shared folder and back by Undo: the tag comes back, its
    // record and colour too, though no other note carried it.
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let n = note(&mut lib, Some(shared));
    let ai = lib.ai_tag_id(TAG).unwrap();
    lib.set_tag_color(ai, Some(TagColor::Red)).unwrap();
    lib.set_space_folder(n, None).unwrap();
    assert!(lib.ai_tag_id(TAG).is_none(), "no note carried it");
    let tagging = lib.last_ai_tagging();
    lib.undo_space_folder(n, Some(shared), &tagging).unwrap();
    assert_eq!(lib.ai_tag_id(TAG), Some(ai));
    assert_eq!(lib.tag(ai).unwrap().picked_color(), Some(TagColor::Red));
    assert!(tagged(&lib, n));
}

#[test]
fn undoing_a_folder_move_puts_the_tags_back_as_they_were() {
    let mut lib = open();
    let private = lib.create_folder("Private", None, t(1)).unwrap();
    let moving = lib.create_folder("Moving", Some(private), t(1)).unwrap();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let hand = note(&mut lib, Some(moving));
    tag_by_hand(&mut lib, hand, TAG);
    let plain = note(&mut lib, Some(moving));
    lib.move_folder(moving, Some(shared), t(3)).unwrap();
    assert!(tagged(&lib, plain));
    let tagging = lib.last_ai_tagging();
    lib.undo_move_folder(moving, Some(private), &tagging, t(4))
        .unwrap();
    assert_eq!(lib.folder(moving).unwrap().parent(), Some(private));
    assert!(tagged(&lib, hand), "the hand tag stays");
    assert!(!tagged(&lib, plain), "the move's own tag goes");
    // Undo refuses what a move refuses.
    assert!(
        lib.undo_move_folder(moving, Some(moving), &tagging, t(5))
            .is_err()
    );
}

#[test]
fn a_tag_taken_off_by_hand_in_a_shared_folder_stays_off() {
    let mut lib = open();
    let shared = lib.create_folder("Shared", None, t(1)).unwrap();
    let inner = lib.create_folder("Inner", Some(shared), t(1)).unwrap();
    lib.set_folder_shared(shared, true, t(2)).unwrap();
    let id = note(&mut lib, Some(shared));
    let tag = lib.ai_tag_id(TAG).unwrap();
    lib.untag_space(id, tag).unwrap();
    assert!(!lib.ai_visible(id, &scope()), "the user hid it");
    // Moving it within the shared folders leaves it so.
    lib.set_space_folder(id, Some(inner)).unwrap();
    let other = lib.create_folder("Other", Some(shared), t(3)).unwrap();
    lib.move_folder(inner, Some(other), t(4)).unwrap();
    assert!(!tagged(&lib, id));
    // Sharing the folder again, by name, puts it back on.
    lib.set_folder_shared(shared, false, t(5)).unwrap();
    lib.set_folder_shared(shared, true, t(6)).unwrap();
    assert!(tagged(&lib, id));
}
