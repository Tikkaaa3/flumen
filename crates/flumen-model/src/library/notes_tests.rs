use std::collections::BTreeSet;

use super::fixture::{P, lib_with, recorded, space_id};
use super::*;
use crate::document::Selection;
use crate::edit::InsertBy;
use crate::marks::MarkSet;
use crate::tag::{TagColor, TagName};
use crate::{NoteFilter, NoteSort, SCRATCH_TAG};

type Lib = Library<Vec<Vec<Change>>>;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn empty() -> Lib {
    Library::open(
        Snapshot {
            ui: UiState::new(Page::Spaces, None),
            ..Snapshot::default()
        },
        vec![],
        t(0),
    )
}

/// Replaces the whole text of `id` with `text`, as a paste over all of it.
fn replace_all(lib: &mut Lib, id: SpaceId, text: &str, now: i64) {
    let document = lib.document(id).unwrap();
    let (start, end) = (document.start().unwrap(), document.end().unwrap());
    let range = document.range(start, end).unwrap();
    lib.edit(
        id,
        Selected::Text(Selection {
            anchor: start,
            head: end,
        }),
        Edit::Insert {
            range,
            text: text.into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        t(now),
    )
    .unwrap();
}

/// Types `text` at the end of `id`.
fn type_at_end(lib: &mut Lib, id: SpaceId, text: &str, now: i64) {
    let document = lib.document(id).unwrap();
    let end = document.end().unwrap();
    let range = document.range(end, end).unwrap();
    lib.edit(
        id,
        Selected::Text(Selection::caret(end)),
        Edit::Insert {
            range,
            text: text.into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        },
        t(now),
    )
    .unwrap();
}

fn title(lib: &Lib, id: SpaceId) -> Option<&str> {
    lib.space(id)?.title().map(|title| title.as_str())
}

fn tag_names(lib: &Lib, id: SpaceId) -> Vec<String> {
    lib.space(id)
        .unwrap()
        .tags()
        .iter()
        .map(|tag| lib.tag(*tag).unwrap().name().as_str().to_owned())
        .collect()
}

fn saved_spaces(batches: &[Vec<Change>]) -> Vec<&Space> {
    batches
        .iter()
        .flatten()
        .filter_map(|change| match change {
            Change::Space(space) => Some(space),
            _ => None,
        })
        .collect()
}

#[test]
fn an_unnamed_note_takes_its_first_line_and_keeps_it_in_step() {
    let mut lib = empty();
    let id = lib.create_space(Layout::Pages, t(1));
    assert!(
        lib.space(id).unwrap().auto_title(),
        "a new note follows its first line"
    );
    assert_eq!(title(&lib, id), None);

    type_at_end(&mut lib, id, "Buy", 2);
    assert_eq!(title(&lib, id), Some("Buy"));
    lib.sink.clear();
    type_at_end(&mut lib, id, " milk", 3);
    assert_eq!(
        title(&lib, id),
        Some("Buy milk"),
        "the name follows each change"
    );
    let batches = std::mem::take(&mut *lib.sink);
    assert!(
        saved_spaces(&batches)
            .iter()
            .any(|space| space.title().map(Title::as_str) == Some("Buy milk")),
        "the new name is saved in the edit's batch"
    );

    replace_all(&mut lib, id, "\n  \nShopping list\nmilk\neggs", 4);
    assert_eq!(
        title(&lib, id),
        Some("Shopping list"),
        "blank lines before the first line don't count"
    );

    replace_all(&mut lib, id, "", 5);
    assert_eq!(title(&lib, id), None, "a note with no text is untitled");

    let long = "word ".repeat(30);
    replace_all(&mut lib, id, &long, 6);
    let named = title(&lib, id).unwrap().to_owned();
    assert!(named.chars().count() <= FIRST_LINE_MAX && named.ends_with("word"));

    replace_all(&mut lib, id, "Undo me", 7);
    lib.undo(id, t(8));
    assert_eq!(
        title(&lib, id).map(|t| t.chars().count()),
        Some(named.chars().count()),
        "undo brings back the name with the line"
    );
}

#[test]
fn a_note_space_takes_the_first_line_of_its_oldest_box() {
    let mut lib = empty();
    let id = lib.create_space(Layout::Canvas, t(1));
    for (n, text) in [(2, "first box"), (3, "second box")] {
        lib.edit(
            id,
            Selected::Nothing,
            Edit::AddBox {
                origin: [n as f32 * 400., 0.],
                text: text.into(),
                kind: crate::BlockKind::Paragraph,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            t(n),
        );
    }
    assert_eq!(title(&lib, id), Some("first box"));
}

#[test]
fn renaming_fixes_the_name_and_a_blank_rename_hands_it_back() {
    let mut lib = empty();
    let id = lib.create_space(Layout::Pages, t(1));
    type_at_end(&mut lib, id, "draft", 2);

    lib.rename_space(id, "Plan", t(3));
    assert_eq!(title(&lib, id), Some("Plan"));
    assert!(!lib.space(id).unwrap().auto_title());
    type_at_end(&mut lib, id, " more", 4);
    assert_eq!(title(&lib, id), Some("Plan"), "a named note keeps its name");

    lib.rename_space(id, "  ", t(5));
    assert!(lib.space(id).unwrap().auto_title());
    assert_eq!(
        title(&lib, id),
        Some("draft more"),
        "a blank rename hands the name back to the first line"
    );

    lib.rename_space(id, "draft more", t(6));
    assert!(
        !lib.space(id).unwrap().auto_title(),
        "naming it what the line says still fixes it"
    );
}

#[test]
fn scratch_notes_carry_the_tag_until_named_or_tagged() {
    let mut lib = empty();
    let a = lib.create_scratch(t(1));
    let b = lib.create_scratch(t(2));
    let c = lib.create_scratch(t(3));
    assert_eq!(lib.ui().open_space(), Some(c), "a scratch note opens");
    assert_eq!(tag_names(&lib, a), vec![SCRATCH_TAG]);
    assert!(lib.is_scratch(a) && lib.is_scratch(b));
    assert_eq!(
        lib.tags().count(),
        1,
        "one scratch tag for every scratch note"
    );

    lib.rename_space(a, "Named", t(4));
    assert!(tag_names(&lib, a).is_empty(), "naming takes the tag off");

    lib.tag_space(b, &TagName::parse("work").unwrap(), t(5))
        .unwrap();
    assert_eq!(tag_names(&lib, b), vec!["work"], "another tag takes it off");

    lib.tag_space(c, &TagName::parse("Scratch").unwrap(), t(6))
        .unwrap();
    assert!(lib.is_scratch(c), "tagging it scratch again keeps it");
    type_at_end(&mut lib, c, "just typing", 7);
    assert!(lib.is_scratch(c), "a name from the first line keeps it");

    lib.rename_space(c, "Done", t(8));
    assert_eq!(lib.scratch_tag(), None, "the tag goes with its last note");
    assert!(
        std::mem::take(&mut *lib.sink)
            .iter()
            .flatten()
            .any(|change| matches!(change, Change::TagRemoved { .. }))
    );
}

#[test]
fn an_empty_scratch_note_is_removed_and_never_one_with_anything_in_it() {
    let mut lib = empty();
    let empty_one = lib.create_scratch(t(1));
    let typed = lib.create_scratch(t(2));
    type_at_end(&mut lib, typed, "keep me", 3);
    let cleared = lib.create_scratch(t(4));
    type_at_end(&mut lib, cleared, "gone", 5);
    replace_all(&mut lib, cleared, "", 6);
    let starred = lib.create_scratch(t(7));
    lib.set_favorite(starred, true).unwrap();
    let plain = lib.create_space(Layout::Pages, t(8));
    let linked = lib.create_scratch(t(9));
    let task = lib.add_task("call", None, t(10)).unwrap();
    lib.link_task(task, linked);
    lib.sink.clear();

    assert!(!lib.discard_empty_scratch(typed), "text is never removed");
    assert!(!lib.discard_empty_scratch(starred), "a starred note stays");
    assert!(
        !lib.discard_empty_scratch(plain),
        "a note that isn't scratch stays"
    );
    assert!(
        !lib.discard_empty_scratch(linked),
        "a note a task links stays"
    );
    assert!(lib.sink.is_empty(), "refusing changes nothing");

    assert!(lib.discard_empty_scratch(empty_one));
    assert!(
        lib.discard_empty_scratch(cleared),
        "emptied again counts as empty"
    );
    assert!(lib.space(empty_one).is_none() && lib.document(empty_one).is_none());
    let batches = std::mem::take(&mut *lib.sink);
    let removed: Vec<SpaceId> = batches
        .iter()
        .flatten()
        .filter_map(|change| match change {
            Change::SpaceRemoved { id } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(removed, vec![empty_one, cleared]);
    assert!(
        batches[1].iter().any(
            |change| matches!(change, Change::BlockRemoved { space, .. } if *space == cleared)
        ),
        "its saved block goes in the same batch"
    );
    assert_eq!(title(&lib, typed), Some("keep me"));
    assert!(
        !lib.discard_empty_scratch(empty_one),
        "removing twice does nothing"
    );
}

#[test]
fn typing_into_a_discarded_scratch_note_changes_no_other_note() {
    // An editor can outlive its note for a frame (hidden to the tray, the
    // companion still typing). Its edits name the gone note and must land
    // nowhere, never in the note left open beside it.
    let mut lib = empty();
    let kept = lib.create_scratch(t(1));
    type_at_end(&mut lib, kept, "keep me", 2);
    let gone = lib.create_scratch(t(3));
    let end = lib.document(gone).unwrap().end().unwrap();
    let range = lib.document(gone).unwrap().range(end, end).unwrap();
    assert!(lib.discard_empty_scratch(gone));
    lib.sink.clear();
    let typed = |lib: &mut Lib, space| {
        lib.edit(
            space,
            Selected::Text(Selection::caret(end)),
            Edit::Insert {
                range,
                text: "lost".into(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Typing,
            },
            t(4),
        )
    };
    assert!(
        typed(&mut lib, gone).is_none(),
        "the gone note takes nothing"
    );
    assert!(lib.sink.is_empty(), "nothing is saved");
    assert!(lib.document(gone).is_none(), "the note stays gone");
    // Its caret and range don't fit the kept note either.
    assert!(typed(&mut lib, kept).is_none());
    assert_eq!(
        title(&lib, kept),
        Some("keep me"),
        "the kept note is unchanged"
    );
    // Negative control: typing into the kept note at its own end works.
    type_at_end(&mut lib, kept, " too", 5);
    assert_eq!(title(&lib, kept), Some("keep me too"));
}

#[test]
fn empty_scratch_created_during_a_session_or_with_a_kind_change_is_still_discarded() {
    let mut lib = empty();
    let _ = lib.start_timer(t(1));
    let during_session = lib.create_scratch(t(2));
    assert!(lib.timer().picks().spaces().contains(&during_session));
    assert!(
        lib.discard_empty_scratch(during_session),
        "auto-joined active session link must not keep an empty scratch saved"
    );
    assert!(lib.space(during_session).is_none());
    assert!(!lib.timer().picks().spaces().contains(&during_session));

    let kind_only = lib.create_scratch(t(3));
    let block = lib.document(kind_only).unwrap().get(0).unwrap().id();
    let caret = crate::Point { block, offset: 0 };
    let range = lib
        .document(kind_only)
        .unwrap()
        .range(caret, caret)
        .unwrap();
    lib.edit(
        kind_only,
        Selected::Text(Selection::caret(caret)),
        Edit::SetKind {
            range,
            kind: crate::BlockKind::Heading(crate::HeadingLevel::One),
        },
        t(4),
    );
    assert!(
        lib.discard_empty_scratch(kind_only),
        "an empty heading scratch note still has no content and should be discarded"
    );
    assert!(lib.space(kind_only).is_none());
}

#[test]
fn a_named_note_or_a_note_space_tagged_scratch_by_hand_is_never_removed() {
    let mut lib = empty();
    let scratch = TagName::parse("scratch").unwrap();
    let named = lib.create_scratch(t(1));
    lib.rename_space(named, "Groceries", t(2));
    lib.tag_space(named, &scratch, t(3)).unwrap();
    let canvas = lib.create_space(Layout::Canvas, t(4));
    lib.tag_space(canvas, &scratch, t(5)).unwrap();
    assert!(lib.is_scratch(named) && lib.is_scratch(canvas));
    lib.sink.clear();

    assert!(!lib.discard_empty_scratch(named), "a typed name is content");
    assert!(
        !lib.discard_empty_scratch(canvas),
        "only note pages are removed"
    );
    assert!(lib.sink.is_empty());
    assert_eq!(title(&lib, named), Some("Groceries"));
}

#[test]
fn removing_the_open_scratch_note_closes_it() {
    let mut lib = empty();
    let id = lib.create_scratch(t(1));
    assert!(lib.discard_empty_scratch(id));
    assert_eq!(lib.ui().open_space(), None);
    assert_eq!(lib.scratch_tag(), None);
}

#[test]
fn a_saved_scratch_note_is_named_after_its_first_line_and_not_opened() {
    let mut lib = empty();
    lib.navigate(Page::Tasks);
    assert_eq!(
        lib.save_scratch(" \n\n", t(1)),
        None,
        "blank text saves nothing"
    );
    let id = lib.save_scratch("call Ann\nabout the trip", t(2)).unwrap();
    assert_eq!(title(&lib, id), Some("call Ann"));
    assert!(lib.is_scratch(id));
    assert_eq!(lib.ui().page(), Page::Tasks, "nothing opens");
    let texts: Vec<&str> = lib
        .document(id)
        .unwrap()
        .iter()
        .map(|(block, _)| block.text())
        .collect();
    assert_eq!(texts, vec!["call Ann", "about the trip"]);
    assert!(!lib.discard_empty_scratch(id));
}

#[test]
fn a_picked_tag_colour_is_saved_and_can_go_back_to_the_name() {
    let mut lib = empty();
    let id = lib.create_space(Layout::Pages, t(1));
    let tag = lib
        .tag_space(id, &TagName::parse("Work").unwrap(), t(2))
        .unwrap();
    let auto = lib.tag(tag).unwrap().color();
    lib.sink.clear();

    let other = TagColor::ALL.into_iter().find(|c| *c != auto).unwrap();
    lib.set_tag_color(tag, Some(other)).unwrap();
    assert_eq!(lib.tag(tag).unwrap().color(), other);
    let saved = std::mem::take(&mut *lib.sink);
    assert!(matches!(
        saved.as_slice(),
        [batch] if matches!(batch.as_slice(), [Change::Tag(t)] if t.picked_color() == Some(other))
    ));

    lib.set_tag_color(tag, Some(other)).unwrap();
    assert!(lib.sink.is_empty(), "the same colour saves nothing");

    lib.set_tag_color(tag, None).unwrap();
    assert_eq!(lib.tag(tag).unwrap().color(), auto);
    assert_eq!(
        lib.set_tag_color(TagId::from_bytes(&[9; 16]).unwrap(), None),
        Err(Refused)
    );
}

#[test]
fn the_notes_bar_sorts_and_combines_its_filters() {
    let mut lib = empty();
    let page = lib.create_space(Layout::Pages, t(10));
    lib.rename_space(page, "banana", t(11));
    let canvas = lib.create_space(Layout::Canvas, t(20));
    lib.rename_space(canvas, "Apple", t(21));
    let scratch = lib.create_scratch(t(30));
    let gone = lib.create_space(Layout::Pages, t(40));
    lib.trash_space(gone, t(41));
    lib.set_favorite(canvas, true).unwrap();
    let work = lib
        .tag_space(page, &TagName::parse("work").unwrap(), t(50))
        .unwrap();
    lib.tag_space(canvas, &TagName::parse("work").unwrap(), t(51))
        .unwrap();
    lib.open_space(page, t(60));

    let listed = |lib: &Lib, filter: NoteFilter| -> Vec<SpaceId> {
        lib.notes(&filter).into_iter().map(Space::id).collect()
    };
    let sorted = |sort| NoteFilter {
        sort,
        ..NoteFilter::default()
    };
    assert_eq!(
        listed(&lib, sorted(NoteSort::LastOpened)),
        vec![page, scratch, canvas]
    );
    assert_eq!(
        listed(&lib, sorted(NoteSort::Created)),
        vec![scratch, canvas, page]
    );
    assert_eq!(
        listed(&lib, sorted(NoteSort::LastChanged)),
        vec![scratch, canvas, page]
    );
    assert_eq!(
        listed(&lib, sorted(NoteSort::Name)),
        vec![canvas, page, scratch],
        "by name ignoring case, untitled last"
    );
    let filter = |f: fn(&mut NoteFilter)| {
        let mut filter = NoteFilter::default();
        f(&mut filter);
        filter
    };
    assert_eq!(
        listed(&lib, filter(|f| f.kind = Some(Layout::Canvas))),
        vec![canvas]
    );
    assert_eq!(listed(&lib, filter(|f| f.favorites = true)), vec![canvas]);
    assert_eq!(listed(&lib, filter(|f| f.scratch = true)), vec![scratch]);
    assert_eq!(listed(&lib, filter(|f| f.trash = true)), vec![gone]);
    assert_eq!(
        listed(&lib, filter(|f| f.query = "APP".into())),
        vec![canvas]
    );
    let mut both = NoteFilter {
        tags: BTreeSet::from([work]),
        ..NoteFilter::default()
    };
    assert_eq!(
        listed(&lib, both.clone()),
        vec![canvas, page],
        "newest first"
    );
    both.kind = Some(Layout::Pages);
    assert_eq!(listed(&lib, both.clone()), vec![page], "filters combine");
    both.favorites = true;
    assert!(listed(&lib, both).is_empty());

    // TagMatch::Any (OR) vs TagMatch::All (AND), #tag search, and structural sorts.
    let api = lib
        .tag_space(canvas, &TagName::parse("api").unwrap(), t(52))
        .unwrap();
    let rust = lib
        .tag_space(page, &TagName::parse("rust").unwrap(), t(53))
        .unwrap();
    let or_filter = NoteFilter {
        tags: BTreeSet::from([api, rust]),
        tag_match: crate::TagMatch::Any,
        ..NoteFilter::default()
    };
    assert_eq!(listed(&lib, or_filter), vec![canvas, page]);
    let and_filter = NoteFilter {
        tags: BTreeSet::from([api, rust]),
        tag_match: crate::TagMatch::All,
        ..NoteFilter::default()
    };
    assert!(listed(&lib, and_filter).is_empty());
    assert_eq!(
        listed(&lib, filter(|f| f.query = "#api".into())),
        vec![canvas]
    );
    assert_eq!(
        listed(&lib, sorted(NoteSort::MostLinked))[..2],
        [canvas, page]
    );
    assert_eq!(
        listed(&lib, sorted(NoteSort::Clustered))[0],
        canvas,
        "api cluster sorts before rust cluster"
    );
}

#[test]
fn delete_space_for_good_and_empty_trash_clean_links_tasks_picks_and_tags() {
    let mut lib = lib_with(&[(P, "")]);
    let active = space_id();
    let page = lib.create_space(Layout::Pages, t(10));
    lib.rename_space(page, "Old plan", t(11));
    let sole_tag = lib
        .tag_space(page, &TagName::parse("ephemeral").unwrap(), t(12))
        .unwrap();
    let shared_tag = lib
        .tag_space(page, &TagName::parse("shared").unwrap(), t(13))
        .unwrap();
    lib.tag_space(active, &TagName::parse("shared").unwrap(), t(14))
        .unwrap();

    // A live task linked to `page` and another note in Trash.
    let task = lib.add_task("Follow up", None, t(15)).unwrap();
    lib.link_task(task, page);
    let _ = lib.set_picks(BTreeSet::new(), BTreeSet::from([page, active]), t(16));

    // Active note and Inbox cannot be permanently deleted.
    assert!(lib.delete_space_for_good(page, t(17)).is_err());
    assert!(lib.delete_space_for_good(SpaceId::INBOX, t(17)).is_err());

    lib.trash_space(page, t(20));
    recorded(&mut lib);

    assert_eq!(lib.delete_space_for_good(page, t(25)), Ok(None));
    assert!(lib.space(page).is_none());
    assert!(lib.task_spaces(task).is_empty(), "links cleared");
    assert!(
        !lib.timer().picks().spaces().contains(&page),
        "timer pick cleared"
    );
    assert!(lib.tag(sole_tag).is_none(), "unused tag removed");
    assert!(lib.tag(shared_tag).is_some(), "shared tag kept");
    assert_eq!(recorded(&mut lib).len(), 1, "committed in one batch");

    // Empty Trash removes all remaining trashed notes together.
    let a = lib.create_space(Layout::Pages, t(30));
    let b = lib.create_space(Layout::Canvas, t(31));
    lib.trash_space(a, t(32));
    lib.trash_space(b, t(33));
    recorded(&mut lib);

    let purged = lib.empty_trash(t(40));
    assert_eq!(purged.spaces, 2);
    assert!(lib.trashed().next().is_none());
    assert!(lib.space(active).is_some());
    assert_eq!(recorded(&mut lib).len(), 1, "emptied in one batch");
}

#[test]
fn purge_expired_trash_removes_only_items_past_retention_window() {
    let mut lib = lib_with(&[(P, "")]);
    let old = lib.create_space(Layout::Pages, t(100));
    let recent = lib.create_space(Layout::Canvas, t(200));
    lib.trash_space(old, t(1_000));
    lib.trash_space(recent, t(1_000 + TRASH_RETENTION_MS - 1_000));
    recorded(&mut lib);

    let now = t(1_000 + TRASH_RETENTION_MS);
    let purged = lib.purge_expired_trash(now);
    assert_eq!(purged.spaces, 1);
    assert!(lib.space(old).is_none(), "expired note purged");
    assert!(lib.space(recent).is_some(), "recent trashed note kept");
    assert!(lib.space(space_id()).is_some(), "active note untouched");
}

/// A link to `note` at the start of `space`'s first line.
fn link_from(lib: &mut Lib, space: SpaceId, note: SpaceId, now: i64) {
    let start = lib.document(space).unwrap().start().unwrap();
    let range = lib.document(space).unwrap().range(start, start).unwrap();
    lib.edit(
        space,
        Selected::Text(Selection::caret(start)),
        Edit::InsertLink {
            range,
            text: "see".into(),
            link: crate::LinkTarget::Note(note),
        },
        t(now),
    )
    .unwrap();
}

#[test]
fn a_new_note_left_untouched_is_removed_for_good_and_never_one_touched_or_made_another_way() {
    let mut lib = empty();
    let new = |lib: &mut Lib, layout: Layout, at: i64| lib.new_note(layout, t(at)).unwrap();
    // Removed: as made, a page and a space, one made in a folder as the
    // notes bar's folder menu makes it, and one typed in and emptied again.
    let page = new(&mut lib, Layout::Pages, 1);
    let space = new(&mut lib, Layout::Canvas, 2);
    let home = lib.create_folder("Home", None, t(3)).unwrap();
    let in_folder = new(&mut lib, Layout::Pages, 4);
    lib.set_space_folder(in_folder, Some(home)).unwrap();
    lib.mark_made_new(in_folder);
    let cleared = new(&mut lib, Layout::Pages, 5);
    type_at_end(&mut lib, cleared, "gone", 6);
    replace_all(&mut lib, cleared, "", 7);
    // Kept: each was touched once, or made another way.
    let typed = new(&mut lib, Layout::Pages, 8);
    type_at_end(&mut lib, typed, "keep me", 9);
    let named = new(&mut lib, Layout::Pages, 10);
    lib.rename_space(named, "Plans", t(11));
    let starred = new(&mut lib, Layout::Pages, 12);
    lib.set_favorite(starred, true).unwrap();
    let tagged = new(&mut lib, Layout::Canvas, 13);
    lib.tag_space(tagged, &TagName::parse("work").unwrap(), t(14))
        .unwrap();
    let covered = new(&mut lib, Layout::Pages, 15);
    let cover = crate::Cover::new(crate::image::ImageHash::from_bytes([1; 32]), 0.5);
    lib.set_cover(covered, Some(cover)).unwrap();
    let moved = new(&mut lib, Layout::Pages, 16);
    lib.set_space_folder(moved, Some(home)).unwrap();
    let boxed = new(&mut lib, Layout::Canvas, 17);
    lib.edit(
        boxed,
        Selected::Nothing,
        Edit::AddBox {
            origin: [0., 0.],
            text: "idea".into(),
            kind: crate::BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        t(18),
    );
    let tasked = new(&mut lib, Layout::Pages, 19);
    let task = lib.add_task("call", None, t(20)).unwrap();
    lib.link_task(task, tasked);
    let pointed = new(&mut lib, Layout::Pages, 21);
    link_from(&mut lib, typed, pointed, 22);
    let made_otherwise = lib.create_space(Layout::Pages, t(23));
    let scratch = lib.create_scratch(t(24));
    lib.sink.clear();

    for (id, why) in [
        (typed, "text"),
        (named, "a typed name"),
        (starred, "a star"),
        (tagged, "a tag"),
        (covered, "a cover"),
        (moved, "a move to a folder"),
        (boxed, "a box"),
        (tasked, "a task's link"),
        (pointed, "a link from another note"),
        (made_otherwise, "being made another way"),
        (scratch, "being a scratch note"),
    ] {
        assert!(!lib.discard_untouched_new(id), "{why} keeps it");
        assert!(
            lib.space(id).is_some_and(Space::is_active),
            "{why} keeps it"
        );
    }
    assert!(lib.sink.is_empty(), "refusing changes nothing");

    for id in [page, space, in_folder, cleared] {
        assert!(lib.discard_untouched_new(id));
        assert!(lib.space(id).is_none() && lib.document(id).is_none());
    }
    let removed: Vec<SpaceId> = std::mem::take(&mut *lib.sink)
        .iter()
        .flatten()
        .filter_map(|change| match change {
            Change::SpaceRemoved { id } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(
        removed,
        vec![page, space, in_folder, cleared],
        "for good, not to the Trash"
    );
    assert!(
        !lib.discard_untouched_new(page),
        "removing twice does nothing"
    );

    // A note that left its tabs touched lost its mark: emptied later, it
    // stays.
    replace_all(&mut lib, typed, "", 30);
    assert!(!lib.discard_untouched_new(typed));
    assert!(lib.space(typed).is_some());
}

#[test]
fn marks_kept_over_a_restart_come_back_only_for_notes_that_live() {
    let mut lib = empty();
    let kept = lib.create_space(Layout::Pages, t(1));
    let trashed = lib.create_space(Layout::Pages, t(2));
    lib.trash_space(trashed, t(3));
    lib.restore_made_new([(kept, None), (trashed, None), (SpaceId::generate(), None)]);
    assert_eq!(lib.made_new().collect::<Vec<_>>(), vec![(kept, None)]);
    assert!(lib.discard_untouched_new(kept));
    assert_eq!(lib.made_new().count(), 0);
}
