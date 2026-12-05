use std::collections::BTreeSet;

use super::*;
use crate::tag::TagName;
use crate::{Refused, Renamed, SpaceFilter, SpacesView, TagId};

type Lib = Library<Vec<Vec<Change>>>;

const DAY: i64 = 24 * 60 * 60 * 1000;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn sid(n: u8) -> SpaceId {
    SpaceId::from_bytes(&[n; 16]).unwrap()
}

fn tid(n: u8) -> TagId {
    TagId::from_bytes(&[n; 16]).unwrap()
}

fn name(text: &str) -> TagName {
    TagName::parse(text).unwrap()
}

/// A stored Space created at `created`, last changed at `updated`.
fn space(n: u8, created: i64, updated: i64, opened: Option<i64>) -> Space {
    Space::from_stored(
        sid(n),
        Layout::Pages,
        None,
        Lifecycle::Active,
        t(created),
        t(updated),
        opened.map(t),
        false,
        BTreeSet::new(),
    )
    .unwrap()
}

fn with(space: Space, favorite: bool, tags: &[TagId]) -> Space {
    Space::from_stored(
        space.id(),
        space.layout(),
        space.title().cloned(),
        space.lifecycle(),
        space.created_at(),
        space.updated_at(),
        space.opened_at(),
        favorite,
        tags.iter().copied().collect(),
    )
    .unwrap()
}

fn inbox() -> Space {
    Space::from_stored(
        SpaceId::INBOX,
        Layout::Pages,
        None,
        Lifecycle::Active,
        t(0),
        t(0),
        None,
        false,
        BTreeSet::new(),
    )
    .unwrap()
}

fn trashed(n: u8, tags: &[TagId]) -> Space {
    Space::from_stored(
        sid(n),
        Layout::Pages,
        None,
        Lifecycle::Trashed { at: t(5) },
        t(1),
        t(5),
        None,
        true,
        tags.iter().copied().collect(),
    )
    .unwrap()
}

fn tag(n: u8, text: &str) -> Tag {
    Tag::from_stored(tid(n), name(text), t(1))
}

fn open(spaces: Vec<Space>, tags: Vec<Tag>) -> Lib {
    let mut lib = Library::open(
        Snapshot {
            spaces: [inbox()].into_iter().chain(spaces).collect(),
            ui: UiState::new(Page::Spaces, None),
            tags,
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );
    lib.sink.clear();
    lib
}

fn recorded(lib: &mut Lib) -> Vec<Vec<Change>> {
    std::mem::take(&mut *lib.sink)
}

fn tag_names(lib: &Lib) -> Vec<&str> {
    lib.tags().map(|tag| tag.name().as_str()).collect()
}

fn carried(lib: &Lib, n: u8) -> Vec<TagId> {
    lib.space(sid(n)).unwrap().tags().iter().copied().collect()
}

fn listed(lib: &Lib, view: SpacesView, tags: &[TagId], now: i64) -> Vec<SpaceId> {
    let filter = SpaceFilter {
        view,
        tags: tags.iter().copied().collect(),
    };
    lib.spaces(&filter, t(now))
        .into_iter()
        .map(Space::id)
        .collect()
}

#[test]
fn tagging_makes_a_tag_once_and_reuses_it_whatever_the_case() {
    let mut lib = open(vec![space(1, 1, 10, None), space(2, 2, 20, None)], vec![]);

    let made = lib.tag_space(sid(1), &name("Deep Work"), t(100)).unwrap();

    let new_tag = Tag::from_stored(made, name("Deep Work"), t(100));
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Tag(new_tag.clone()),
            Change::Space(with(space(1, 1, 10, None), false, &[made])),
        ]],
        "one batch holds the new tag and the Space, whose updated_at stays"
    );

    let reused = lib.tag_space(sid(2), &name("deep work"), t(200)).unwrap();

    assert_eq!(
        reused, made,
        "a name that differs only in case is the same tag"
    );
    assert_eq!(
        recorded(&mut lib),
        vec![vec![Change::Space(with(
            space(2, 2, 20, None),
            false,
            &[made]
        ))]],
        "only the Space is written"
    );
    assert_eq!(
        lib.tag(made),
        Some(&new_tag),
        "the tag keeps the name it was first typed with"
    );

    assert_eq!(lib.tag_space(sid(2), &name("DEEP WORK"), t(300)), Ok(made));
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "tagging a Space with a tag it carries writes nothing"
    );
}

#[test]
fn the_inbox_a_trashed_space_and_an_unknown_one_take_no_tag_or_star() {
    let mut lib = open(
        vec![space(1, 1, 1, None), trashed(2, &[tid(7)])],
        vec![tag(7, "Kept")],
    );

    for target in [SpaceId::INBOX, sid(2), sid(9)] {
        assert_eq!(lib.tag_space(target, &name("New"), t(10)), Err(Refused));
        assert_eq!(lib.untag_space(target, tid(7)), Err(Refused));
        assert_eq!(lib.set_favorite(target, true), Err(Refused));
        assert_eq!(lib.set_favorite(target, false), Err(Refused));
    }

    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing is written"
    );
    assert_eq!(tag_names(&lib), vec!["Kept"], "no tag was made");
    assert_eq!(lib.space(sid(2)), Some(&trashed(2, &[tid(7)])));
    assert_eq!(lib.space(SpaceId::INBOX), Some(&inbox()));
}

#[test]
fn an_unknown_tag_is_refused() {
    let mut lib = open(vec![space(1, 1, 1, None)], vec![]);

    assert_eq!(lib.untag_space(sid(1), tid(9)), Err(Refused));
    assert_eq!(lib.rename_tag(tid(9), &name("Any")), Err(Refused));
    assert_eq!(lib.delete_tag(tid(9)), Err(Refused));
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn untagging_the_last_carrier_removes_the_tag_in_the_same_batch() {
    let base = |n| space(n, 1, 1, None);
    let mut lib = open(
        vec![
            with(base(1), false, &[tid(7)]),
            with(base(2), false, &[]),
            trashed(3, &[tid(7)]),
        ],
        vec![tag(7, "Shared")],
    );

    lib.untag_space(sid(1), tid(7)).unwrap();

    assert_eq!(
        recorded(&mut lib),
        vec![vec![Change::Space(base(1))]],
        "the trashed Space still carries it, so the tag stays"
    );
    assert_eq!(tag_names(&lib), vec!["Shared"]);

    lib.untag_space(sid(2), tid(7)).unwrap();

    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "untagging a Space that doesn't carry the tag writes nothing"
    );

    lib.delete_tag(tid(7)).unwrap();
    assert_eq!(tag_names(&lib), Vec::<&str>::new());

    let made = lib.tag_space(sid(1), &name("Solo"), t(10)).unwrap();
    recorded(&mut lib);

    lib.untag_space(sid(1), made).unwrap();

    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Space(base(1)),
            Change::TagRemoved { id: made }
        ]],
        "the last carrier's untag removes the tag with it"
    );
    assert_eq!(lib.tag(made), None);
}

#[test]
fn renaming_keeps_the_id_and_shows_the_name_as_typed() {
    let mut lib = open(
        vec![with(space(1, 1, 1, None), false, &[tid(7)])],
        vec![tag(7, "work")],
    );

    assert_eq!(lib.rename_tag(tid(7), &name("work")), Ok(Renamed::InPlace));
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "the same name writes nothing"
    );

    assert_eq!(lib.rename_tag(tid(7), &name("Work")), Ok(Renamed::InPlace));

    let renamed = Tag::from_stored(tid(7), name("Work"), t(1));
    assert_eq!(
        recorded(&mut lib),
        vec![vec![Change::Tag(renamed.clone())]],
        "a change of case is a rename, and no Space is written"
    );
    assert_eq!(lib.tag(tid(7)), Some(&renamed));

    assert_eq!(lib.rename_tag(tid(7), &name("Job")), Ok(Renamed::InPlace));
    assert_eq!(tag_names(&lib), vec!["Job"]);
    assert_eq!(carried(&lib, 1), vec![tid(7)], "the Space carries it still");
}

#[test]
fn renaming_to_another_tags_name_merges_into_that_tag() {
    let base = |n| space(n, 1, 1, None);
    let mut lib = open(
        vec![
            with(base(1), false, &[tid(7)]),
            with(base(2), false, &[tid(7), tid(8)]),
            with(base(3), false, &[tid(8)]),
            trashed(4, &[tid(7)]),
        ],
        vec![tag(7, "Job"), tag(8, "work")],
    );

    let merged = lib.rename_tag(tid(7), &name("Work")).unwrap();

    assert_eq!(merged, Renamed::Merged { into: tid(8) });
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Space(with(base(1), false, &[tid(8)])),
            Change::Space(with(base(2), false, &[tid(8)])),
            Change::Space(trashed(4, &[tid(8)])),
            Change::TagRemoved { id: tid(7) },
            Change::Tag(Tag::from_stored(tid(8), name("Work"), t(1))),
        ]],
        "every Space with the renamed tag carries the survivor, which takes the typed name"
    );
    assert_eq!(tag_names(&lib), vec!["Work"]);
    for n in [1, 2, 3] {
        assert_eq!(carried(&lib, n), vec![tid(8)], "Space {n}");
    }

    assert_eq!(
        lib.tag_space(sid(1), &name("job"), t(10))
            .map(|id| id == tid(7)),
        Ok(false),
        "the merged tag's name is free again"
    );
}

#[test]
fn deleting_a_tag_takes_it_off_every_space() {
    let base = |n| space(n, 1, 1, None);
    let mut lib = open(
        vec![
            with(base(1), false, &[tid(7), tid(8)]),
            with(base(2), false, &[tid(8)]),
            trashed(3, &[tid(7)]),
        ],
        vec![tag(7, "Gone"), tag(8, "Stays")],
    );

    lib.delete_tag(tid(7)).unwrap();

    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::Space(with(base(1), false, &[tid(8)])),
            Change::Space(trashed(3, &[])),
            Change::TagRemoved { id: tid(7) },
        ]],
        "the trashed Space loses it too, and keeps its star"
    );
    assert_eq!(tag_names(&lib), vec!["Stays"]);
}

#[test]
fn starring_writes_the_space_without_moving_it_in_recent() {
    let mut lib = open(vec![space(1, 1, 10, None)], vec![]);

    lib.set_favorite(sid(1), true).unwrap();

    assert_eq!(
        recorded(&mut lib),
        vec![vec![Change::Space(with(space(1, 1, 10, None), true, &[]))]],
        "updated_at stays at 10"
    );

    lib.set_favorite(sid(1), true).unwrap();
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "starring a starred Space writes nothing"
    );

    lib.set_favorite(sid(1), false).unwrap();
    assert!(!lib.space(sid(1)).unwrap().is_favorite());
}

#[test]
fn tags_are_listed_by_their_case_folded_name() {
    let lib = open(
        vec![with(space(1, 1, 1, None), false, &[tid(1), tid(2), tid(3)])],
        vec![tag(1, "zebra"), tag(2, "Apple"), tag(3, "banana")],
    );

    assert_eq!(tag_names(&lib), vec!["Apple", "banana", "zebra"]);
}

#[test]
fn opening_drops_a_tag_no_space_carries() {
    let lib = Library::open(
        Snapshot {
            spaces: vec![inbox(), with(space(1, 1, 1, None), false, &[tid(1)])],
            ui: UiState::new(Page::Spaces, None),
            tags: vec![tag(1, "Used"), tag(2, "Unused")],
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );

    assert_eq!(tag_names(&lib), vec!["Used"]);
    assert_eq!(
        *lib.sink,
        vec![vec![Change::TagRemoved { id: tid(2) }]],
        "the repair is written"
    );
}

#[test]
fn recent_keeps_a_space_used_exactly_fourteen_days_ago() {
    let now = 100 * DAY;
    let mut lib = open(
        vec![
            space(1, 1, now - 14 * DAY, None),
            space(2, 1, now - 14 * DAY - 1, None),
            space(3, 1, 10, Some(now - DAY)),
            space(4, 1, now - 2 * DAY, None),
        ],
        vec![],
    );
    lib.trash_space(sid(4), t(now));

    assert_eq!(
        listed(&lib, SpacesView::Recent, &[], now),
        vec![sid(3), sid(1)],
        "opened yesterday, then changed exactly 14 days ago; 1 ms older is out, and so is the Trash"
    );
}

#[test]
fn all_lists_newest_first_and_favorites_by_last_use() {
    let mut lib = open(
        vec![
            space(1, 10, 500, None),
            space(2, 20, 300, None),
            space(3, 30, 400, None),
        ],
        vec![],
    );
    lib.set_favorite(sid(1), true).unwrap();
    lib.set_favorite(sid(2), true).unwrap();

    assert_eq!(
        listed(&lib, SpacesView::All, &[], 1000),
        vec![sid(3), sid(2), sid(1)],
        "created newest first, without the Inbox"
    );
    assert_eq!(
        listed(&lib, SpacesView::Favorites, &[], 1000),
        vec![sid(1), sid(2)],
        "starred, used last first"
    );
}

#[test]
fn picked_tags_keep_only_spaces_that_carry_every_one() {
    let base = |n: u8| space(n, n.into(), 10, None);
    let mut lib = open(
        vec![
            with(base(1), false, &[tid(1)]),
            with(base(2), true, &[tid(1), tid(2)]),
            with(base(3), false, &[tid(2)]),
            with(base(4), false, &[tid(1), tid(2), tid(3)]),
        ],
        vec![tag(1, "a"), tag(2, "b"), tag(3, "c")],
    );

    assert_eq!(
        listed(&lib, SpacesView::All, &[tid(1)], 10),
        vec![sid(4), sid(2), sid(1)]
    );
    assert_eq!(
        listed(&lib, SpacesView::All, &[tid(1), tid(2)], 10),
        vec![sid(4), sid(2)],
        "AND, not OR"
    );
    assert_eq!(
        listed(&lib, SpacesView::Favorites, &[tid(1), tid(2)], 10),
        vec![sid(2)],
        "tags narrow the tab"
    );
    assert_eq!(
        listed(&lib, SpacesView::All, &[tid(9)], 10),
        Vec::<SpaceId>::new(),
        "a tag no Space carries matches nothing"
    );

    lib.trash_space(sid(4), t(20));
    assert_eq!(
        listed(&lib, SpacesView::All, &[tid(3)], 30),
        Vec::<SpaceId>::new(),
        "a trashed Space is never listed"
    );
}
