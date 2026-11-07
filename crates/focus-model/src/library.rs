use std::cmp::Reverse;
use std::collections::BTreeMap;

use crate::id::SpaceId;
use crate::space::{Layout, Lifecycle, Space, Title};
use crate::time::Timestamp;
use crate::ui::{Page, UiState};

/// One durable fact, always a full record. Applying the last change per
/// record reaches the same rows as applying all of them.
#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    Space(Space),
    Ui(UiState),
}

/// Where changes go. focus-store's `Writer` implements it. Tests use a `Vec`.
pub trait Persist {
    fn persist(&mut self, change: Change);
}

impl Persist for Vec<Change> {
    fn persist(&mut self, change: Change) {
        self.push(change);
    }
}

/// What the store loads at startup.
#[derive(Clone, PartialEq, Debug)]
pub struct Snapshot {
    pub spaces: Vec<Space>,
    pub ui: UiState,
}

/// The single owner of the state the UI renders.
///
/// Each verb changes memory and hands every changed record to the sink
/// before it returns, so state can't change without being saved. A verb that
/// changes nothing persists nothing.
///
/// Invariant: `ui.open_space` names an active Space or is `None`.
pub struct Library<P: Persist> {
    spaces: BTreeMap<SpaceId, Space>,
    ui: UiState,
    sink: P,
}

impl<P: Persist> Library<P> {
    /// Clears an `open_space` that names a missing or trashed Space, and
    /// persists the repair.
    pub fn open(snapshot: Snapshot, sink: P) -> Self {
        let mut library = Library {
            spaces: snapshot
                .spaces
                .into_iter()
                .map(|space| (space.id(), space))
                .collect(),
            ui: snapshot.ui,
            sink,
        };
        if let Some(id) = library.ui.open_space()
            && !library.is_active(id)
        {
            library.set_ui(UiState::new(library.ui.page(), None));
        }
        library
    }

    /// Creates an untitled Space and opens it on the Spaces page.
    pub fn create_space(&mut self, layout: Layout, now: Timestamp) -> SpaceId {
        let space = Space::new(layout, now);
        let id = space.id();
        self.spaces.insert(id, space.clone());
        self.sink.persist(Change::Space(space));
        self.set_ui(UiState::new(Page::Spaces, Some(id)));
        id
    }

    /// Blank text makes the Space untitled. A trashed Space can't be renamed.
    pub fn rename_space(&mut self, id: SpaceId, text: &str, now: Timestamp) {
        let title = Title::parse(text);
        self.change(id, |space| {
            if !space.is_active() || space.title() == title.as_ref() {
                return false;
            }
            space.set_title(title, now);
            true
        });
    }

    /// Moves the Space to the Trash and closes it if it was open.
    pub fn trash_space(&mut self, id: SpaceId, now: Timestamp) {
        self.change(id, |space| {
            if !space.is_active() {
                return false;
            }
            space.trash(now);
            true
        });
        if self.ui.open_space() == Some(id) {
            self.set_ui(UiState::new(self.ui.page(), None));
        }
    }

    /// Returns a trashed Space to the list. It does not reopen it.
    pub fn restore_space(&mut self, id: SpaceId, now: Timestamp) {
        self.change(id, |space| {
            if space.is_active() {
                return false;
            }
            space.restore(now);
            true
        });
    }

    /// Opens an active Space, which also navigates to the Spaces page.
    pub fn open_space(&mut self, id: SpaceId) {
        if self.is_active(id) {
            self.set_ui(UiState::new(Page::Spaces, Some(id)));
        }
    }

    pub fn navigate(&mut self, page: Page) {
        self.set_ui(UiState::new(page, self.ui.open_space()));
    }

    pub fn space(&self, id: SpaceId) -> Option<&Space> {
        self.spaces.get(&id)
    }

    /// Active Spaces, newest first.
    pub fn active(&self) -> impl Iterator<Item = &Space> {
        let mut spaces: Vec<&Space> = self.spaces.values().filter(|s| s.is_active()).collect();
        spaces.sort_by_key(|s| Reverse((s.created_at(), s.id())));
        spaces.into_iter()
    }

    /// Trashed Spaces, most recently trashed first.
    pub fn trashed(&self) -> impl Iterator<Item = &Space> {
        let mut spaces: Vec<(Timestamp, &Space)> = self
            .spaces
            .values()
            .filter_map(|s| match s.lifecycle() {
                Lifecycle::Trashed { at } => Some((at, s)),
                Lifecycle::Active => None,
            })
            .collect();
        spaces.sort_by_key(|(at, s)| Reverse((*at, s.id())));
        spaces.into_iter().map(|(_, s)| s)
    }

    pub fn ui(&self) -> &UiState {
        &self.ui
    }

    fn is_active(&self, id: SpaceId) -> bool {
        self.spaces.get(&id).is_some_and(Space::is_active)
    }

    /// Persists the Space when `edit` reports that it changed it.
    fn change(&mut self, id: SpaceId, edit: impl FnOnce(&mut Space) -> bool) {
        if let Some(space) = self.spaces.get_mut(&id)
            && edit(space)
        {
            self.sink.persist(Change::Space(space.clone()));
        }
    }

    fn set_ui(&mut self, ui: UiState) {
        if self.ui != ui {
            self.ui = ui;
            self.sink.persist(Change::Ui(ui));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn stored(
        id: SpaceId,
        layout: Layout,
        title: Option<&str>,
        lifecycle: Lifecycle,
        created: i64,
        updated: i64,
    ) -> Space {
        let title = title.map(|text| Title::parse(text).unwrap());
        Space::from_stored(id, layout, title, lifecycle, t(created), t(updated)).unwrap()
    }

    fn empty() -> Library<Vec<Change>> {
        Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
            },
            vec![],
        )
    }

    fn recorded(library: &mut Library<Vec<Change>>) -> Vec<Change> {
        std::mem::take(&mut library.sink)
    }

    fn ids<'a>(spaces: impl Iterator<Item = &'a Space>) -> Vec<SpaceId> {
        spaces.map(Space::id).collect()
    }

    #[test]
    fn create_space_opens_an_untitled_space() {
        let mut lib = empty();
        let older = lib.create_space(Layout::Canvas, t(500));
        recorded(&mut lib);

        let id = lib.create_space(Layout::Pages, t(1000));

        assert_ne!(id, older, "each Space gets a new ID");
        assert_eq!(ids(lib.active()), vec![id, older], "newest is listed first");
        assert_eq!(
            *lib.ui(),
            UiState::new(Page::Spaces, Some(id)),
            "new Space is open"
        );
        assert_eq!(
            recorded(&mut lib),
            vec![
                Change::Space(stored(
                    id,
                    Layout::Pages,
                    None,
                    Lifecycle::Active,
                    1000,
                    1000
                )),
                Change::Ui(UiState::new(Page::Spaces, Some(id))),
            ],
            "records the untitled Pages Space, then the session"
        );
    }

    #[test]
    fn create_space_switches_to_spaces() {
        let mut lib = empty();
        lib.navigate(Page::Tasks);

        let id = lib.create_space(Layout::Canvas, t(7));

        assert_eq!(
            *lib.ui(),
            UiState::new(Page::Spaces, Some(id)),
            "creating from Tasks opens Spaces"
        );
    }

    #[test]
    fn trash_closes_the_open_space_once() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        recorded(&mut lib);

        lib.trash_space(id, t(2000));

        let trashed = stored(
            id,
            Layout::Pages,
            None,
            Lifecycle::Trashed { at: t(2000) },
            1000,
            2000,
        );
        assert_eq!(
            recorded(&mut lib),
            vec![
                Change::Space(trashed.clone()),
                Change::Ui(UiState::new(Page::Spaces, None)),
            ],
            "records the trashed Space and the closed session"
        );
        assert_eq!(lib.active().count(), 0, "trashed Space leaves the list");

        lib.trash_space(id, t(3000));

        assert_eq!(recorded(&mut lib), vec![], "trashing again records nothing");
        assert_eq!(
            lib.space(id),
            Some(&trashed),
            "the first trash time is kept"
        );
    }

    #[test]
    fn trash_of_a_closed_space_keeps_the_session() {
        let mut lib = empty();
        let first = lib.create_space(Layout::Pages, t(1));
        let second = lib.create_space(Layout::Pages, t(2));
        recorded(&mut lib);

        lib.trash_space(first, t(3));

        assert_eq!(
            recorded(&mut lib),
            vec![Change::Space(stored(
                first,
                Layout::Pages,
                None,
                Lifecycle::Trashed { at: t(3) },
                1,
                3
            ))],
            "only the Space is recorded"
        );
        assert_eq!(
            lib.ui().open_space(),
            Some(second),
            "the open Space stays open"
        );
    }

    #[test]
    fn restore_returns_to_the_list_without_reopening() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Canvas, t(1000));
        lib.trash_space(id, t(2000));
        recorded(&mut lib);

        lib.restore_space(id, t(3000));

        assert_eq!(
            recorded(&mut lib),
            vec![Change::Space(stored(
                id,
                Layout::Canvas,
                None,
                Lifecycle::Active,
                1000,
                3000
            ))],
            "records only the active Space"
        );
        assert_eq!(ids(lib.active()), vec![id], "listed again");
        assert_eq!(lib.trashed().count(), 0, "gone from the Trash");
        assert_eq!(lib.ui().open_space(), None, "not reopened");

        lib.restore_space(id, t(4000));

        assert_eq!(
            recorded(&mut lib),
            vec![],
            "restoring an active Space records nothing"
        );
    }

    #[test]
    fn rename_stores_a_trimmed_title_or_none() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        recorded(&mut lib);

        lib.rename_space(id, "  Notes\n ", t(2000));

        assert_eq!(
            recorded(&mut lib),
            vec![Change::Space(stored(
                id,
                Layout::Pages,
                Some("Notes"),
                Lifecycle::Active,
                1000,
                2000
            ))],
            "stores the trimmed title"
        );

        lib.rename_space(id, "Notes ", t(2500));

        assert_eq!(recorded(&mut lib), vec![], "the same title records nothing");

        lib.rename_space(id, "   ", t(3000));

        assert_eq!(
            recorded(&mut lib),
            vec![Change::Space(stored(
                id,
                Layout::Pages,
                None,
                Lifecycle::Active,
                1000,
                3000
            ))],
            "blank text makes the Space untitled"
        );
    }

    #[test]
    fn rename_ignores_trashed_and_missing_spaces() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        lib.trash_space(id, t(2000));
        recorded(&mut lib);

        lib.rename_space(id, "Late", t(3000));
        lib.rename_space(SpaceId::from_bytes(&[9; 16]).unwrap(), "Ghost", t(3000));

        assert_eq!(recorded(&mut lib), vec![], "nothing is recorded");
        assert_eq!(
            lib.space(id).and_then(Space::title),
            None,
            "the trashed Space keeps its title"
        );
    }

    #[test]
    fn rename_never_moves_updated_at_back() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        recorded(&mut lib);

        lib.rename_space(id, "Clock moved back", t(400));

        assert_eq!(
            recorded(&mut lib),
            vec![Change::Space(stored(
                id,
                Layout::Pages,
                Some("Clock moved back"),
                Lifecycle::Active,
                1000,
                1000
            ))],
            "updated_at stays at created_at"
        );
    }

    #[test]
    fn open_repairs_a_stale_open_space() {
        let id = SpaceId::from_bytes(&[1; 16]).unwrap();
        let trashed = stored(
            id,
            Layout::Pages,
            None,
            Lifecycle::Trashed { at: t(5) },
            1,
            5,
        );
        let missing = SpaceId::from_bytes(&[2; 16]).unwrap();

        for open_space in [id, missing] {
            let lib = Library::open(
                Snapshot {
                    spaces: vec![trashed.clone()],
                    ui: UiState::new(Page::Tasks, Some(open_space)),
                },
                vec![],
            );

            assert_eq!(
                *lib.ui(),
                UiState::new(Page::Tasks, None),
                "open Space cleared and page kept"
            );
            assert_eq!(
                lib.sink,
                vec![Change::Ui(UiState::new(Page::Tasks, None))],
                "the repair is recorded"
            );
        }
    }

    #[test]
    fn open_keeps_a_valid_session_without_recording() {
        let id = SpaceId::from_bytes(&[1; 16]).unwrap();
        let lib = Library::open(
            Snapshot {
                spaces: vec![stored(
                    id,
                    Layout::Canvas,
                    Some("Board"),
                    Lifecycle::Active,
                    1,
                    1,
                )],
                ui: UiState::new(Page::Focus, Some(id)),
            },
            vec![],
        );

        assert_eq!(
            *lib.ui(),
            UiState::new(Page::Focus, Some(id)),
            "session restored"
        );
        assert_eq!(lib.sink, vec![], "nothing recorded");
    }

    #[test]
    fn open_space_and_navigate_record_only_real_changes() {
        let mut lib = empty();
        let first = lib.create_space(Layout::Pages, t(1));
        let second = lib.create_space(Layout::Pages, t(2));
        lib.trash_space(second, t(3));
        lib.navigate(Page::Home);
        recorded(&mut lib);

        lib.open_space(second);
        lib.navigate(Page::Home);

        assert_eq!(
            recorded(&mut lib),
            vec![],
            "a trashed Space and the current page record nothing"
        );

        lib.open_space(first);

        assert_eq!(
            recorded(&mut lib),
            vec![Change::Ui(UiState::new(Page::Spaces, Some(first)))],
            "opening navigates to Spaces"
        );

        lib.navigate(Page::Focus);

        assert_eq!(
            recorded(&mut lib),
            vec![Change::Ui(UiState::new(Page::Focus, Some(first)))],
            "navigating keeps the open Space"
        );
    }

    #[test]
    fn trash_lists_most_recently_trashed_first() {
        let mut lib = empty();
        let a = lib.create_space(Layout::Pages, t(1));
        let b = lib.create_space(Layout::Pages, t(2));
        let c = lib.create_space(Layout::Pages, t(3));
        lib.trash_space(b, t(10));
        lib.trash_space(a, t(20));

        assert_eq!(ids(lib.trashed()), vec![a, b], "most recent trash first");
        assert_eq!(ids(lib.active()), vec![c], "only c is active");
    }
}
