use crate::id::SpaceId;

/// The four pages, in navigation order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Spaces,
    Focus,
    Tasks,
}

impl Page {
    /// The only list of pages. The navigation rail, the `Ctrl+1` to `Ctrl+4`
    /// bindings, and the stored page name all derive from it.
    pub const ALL: [Page; 4] = [Page::Home, Page::Spaces, Page::Focus, Page::Tasks];

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            Page::Home => "home",
            Page::Spaces => "spaces",
            Page::Focus => "focus",
            Page::Tasks => "tasks",
        }
    }

    pub fn from_key(key: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|page| page.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Spaces => "Spaces",
            Page::Focus => "Focus",
            Page::Tasks => "Tasks",
        }
    }
}

/// What the window was showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct UiState {
    page: Page,
    open_space: Option<SpaceId>,
}

impl UiState {
    pub fn new(page: Page, open_space: Option<SpaceId>) -> Self {
        UiState { page, open_space }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn open_space(&self) -> Option<SpaceId> {
        self.open_space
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
            ["home", "spaces", "focus", "tasks"],
            "stored names match the migration's CHECK list"
        );
        assert_eq!(Page::from_key("inbox"), None, "unknown names are rejected");
    }
}
