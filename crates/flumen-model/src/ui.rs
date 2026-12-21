use crate::id::SpaceId;

/// What the content area shows: a note in a tab, or the Focus or Tasks page.
/// Focus 1.0's Home and Spaces page are gone; `Spaces` is now the tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Spaces,
    Focus,
    Tasks,
}

impl Page {
    /// Every page, and the stored page name derives from it.
    pub const ALL: [Page; 3] = [Page::Spaces, Page::Focus, Page::Tasks];

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            Page::Spaces => "spaces",
            Page::Focus => "focus",
            Page::Tasks => "tasks",
        }
    }

    /// A 1.0 file left on Home opens on the tabs, where Home's notes are.
    pub fn from_key(key: &str) -> Option<Page> {
        match key {
            "home" => Some(Page::Spaces),
            _ => Page::ALL.into_iter().find(|page| page.key() == key),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Page::Spaces => "Notes",
            Page::Focus => "Focus",
            Page::Tasks => "Tasks",
        }
    }
}

/// The three lists of the Tasks page, in the order they sit at its top.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TasksView {
    /// Open tasks due today or earlier.
    Today,
    /// Open tasks due after today, by day.
    Upcoming,
    /// Every open task, then the done ones.
    All,
}

impl TasksView {
    pub const ALL: [TasksView; 3] = [TasksView::Today, TasksView::Upcoming, TasksView::All];

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            TasksView::Today => "today",
            TasksView::Upcoming => "upcoming",
            TasksView::All => "all",
        }
    }

    pub fn from_key(key: &str) -> Option<TasksView> {
        TasksView::ALL.into_iter().find(|view| view.key() == key)
    }
}

/// What the window was showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct UiState {
    page: Page,
    open_space: Option<SpaceId>,
    tasks_view: TasksView,
    /// Whether the Tasks page shows the board instead of the list.
    tasks_board: bool,
}

impl UiState {
    /// Shows the `All` list on the Tasks page.
    pub fn new(page: Page, open_space: Option<SpaceId>) -> Self {
        UiState {
            page,
            open_space,
            tasks_view: TasksView::All,
            tasks_board: false,
        }
    }

    pub fn with_tasks_board(self, tasks_board: bool) -> Self {
        UiState {
            tasks_board,
            ..self
        }
    }

    pub fn tasks_board(&self) -> bool {
        self.tasks_board
    }

    pub fn with_tasks_view(self, tasks_view: TasksView) -> Self {
        UiState { tasks_view, ..self }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn open_space(&self) -> Option<SpaceId> {
        self.open_space
    }

    pub fn tasks_view(&self) -> TasksView {
        self.tasks_view
    }

    /// The same state on `page` with `open_space` open, keeping the rest.
    pub(crate) fn showing(self, page: Page, open_space: Option<SpaceId>) -> Self {
        UiState {
            page,
            open_space,
            ..self
        }
    }
}

/// What migration 1 stores before anything else.
impl Default for UiState {
    fn default() -> Self {
        UiState::new(Page::Spaces, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_keys_round_trip() {
        for page in Page::ALL {
            assert_eq!(
                Page::from_key(page.key()),
                Some(page),
                "{page:?} round-trips"
            );
        }
        assert_eq!(
            Page::ALL.map(Page::key),
            ["spaces", "focus", "tasks"],
            "stored names are in the migration's CHECK list"
        );
        assert_eq!(
            Page::from_key("home"),
            Some(Page::Spaces),
            "a 1.0 file on Home"
        );
        assert_eq!(Page::from_key("inbox"), None, "unknown names are rejected");
    }

    #[test]
    fn tasks_view_keys_round_trip() {
        assert_eq!(
            TasksView::ALL.map(|view| TasksView::from_key(view.key())),
            TasksView::ALL.map(Some)
        );
        assert_eq!(
            TasksView::ALL.map(TasksView::key),
            ["today", "upcoming", "all"],
            "stored names match migration 5's CHECK list"
        );
        assert_eq!(TasksView::from_key("done"), None);
        assert_eq!(
            UiState::new(Page::Tasks, None)
                .with_tasks_view(TasksView::Today)
                .showing(Page::Focus, None)
                .tasks_view(),
            TasksView::Today,
            "moving between pages keeps the view"
        );
    }
}
