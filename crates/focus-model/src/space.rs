use crate::id::SpaceId;
use crate::time::Timestamp;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    Pages,
    Canvas,
}

/// Whether a Space is live or in the Trash. A trashed Space keeps every
/// field, so restoring it only flips this back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lifecycle {
    Active,
    Trashed { at: Timestamp },
}

/// Trimmed, non-empty, single line. An untitled Space has `None`, never a
/// stored "Untitled".
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Title(String);

impl Title {
    /// Turns control characters (line breaks, tabs, NUL) into spaces and
    /// trims. Returns `None` when nothing is left.
    pub fn parse(raw: &str) -> Option<Title> {
        let flat: String = raw
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let trimmed = flat.trim();
        (!trimmed.is_empty()).then(|| Title(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A Space's layout is fixed by its constructor and has no setter.
///
/// ```
/// use focus_model::{Layout, Space};
/// fn read(space: &Space) -> Layout { space.layout() }
/// ```
///
/// ```compile_fail
/// use focus_model::{Layout, Space};
/// fn change(space: &mut Space) { space.layout = Layout::Canvas; }
/// ```
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Space {
    id: SpaceId,
    layout: Layout,
    title: Option<Title>,
    lifecycle: Lifecycle,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl Space {
    /// Rebuilds a stored Space. `None` when a time comes before `created_at`.
    pub fn from_stored(
        id: SpaceId,
        layout: Layout,
        title: Option<Title>,
        lifecycle: Lifecycle,
        created_at: Timestamp,
        updated_at: Timestamp,
    ) -> Option<Space> {
        let trashed_in_order = match lifecycle {
            Lifecycle::Active => true,
            Lifecycle::Trashed { at } => at >= created_at,
        };
        (updated_at >= created_at && trashed_in_order).then_some(Space {
            id,
            layout,
            title,
            lifecycle,
            created_at,
            updated_at,
        })
    }

    pub fn id(&self) -> SpaceId {
        self.id
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn title(&self) -> Option<&Title> {
        self.title.as_ref()
    }

    pub fn lifecycle(&self) -> Lifecycle {
        self.lifecycle
    }

    pub fn is_active(&self) -> bool {
        self.lifecycle == Lifecycle::Active
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub(crate) fn new(layout: Layout, now: Timestamp) -> Space {
        Space {
            id: SpaceId::generate(),
            layout,
            title: None,
            lifecycle: Lifecycle::Active,
            created_at: now,
            updated_at: now,
        }
    }

    pub(crate) fn set_title(&mut self, title: Option<Title>, now: Timestamp) {
        self.title = title;
        self.touch(now);
    }

    pub(crate) fn trash(&mut self, now: Timestamp) {
        self.lifecycle = Lifecycle::Trashed {
            at: now.max(self.created_at),
        };
        self.touch(now);
    }

    pub(crate) fn restore(&mut self, now: Timestamp) {
        self.lifecycle = Lifecycle::Active;
        self.touch(now);
    }

    // The clock can move back. Clamping keeps every time at or after
    // `created_at`, which the database checks, so a clock change can't make
    // saves fail.
    pub(crate) fn touch(&mut self, now: Timestamp) {
        self.updated_at = now.max(self.updated_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_parse_trims_and_flattens() {
        assert_eq!(
            Title::parse("  Notes\n ").map(|t| t.0),
            Some("Notes".to_owned()),
            "outer whitespace is trimmed"
        );
        assert_eq!(
            Title::parse("a\nb\0c\td").map(|t| t.0),
            Some("a b c d".to_owned()),
            "inner control characters become spaces"
        );
        assert_eq!(
            Title::parse(" \n\t\u{3000} "),
            None,
            "blank text is untitled"
        );
        assert_eq!(Title::parse(""), None, "empty text is untitled");
    }

    #[test]
    fn from_stored_rejects_times_before_creation() {
        let id = SpaceId::from_bytes(&[1; 16]).unwrap();
        let t = Timestamp::from_millis;
        let stored = |lifecycle, created, updated| {
            Space::from_stored(id, Layout::Pages, None, lifecycle, t(created), t(updated))
        };
        assert!(
            stored(Lifecycle::Active, 10, 10).is_some(),
            "equal times load"
        );
        assert!(
            stored(Lifecycle::Active, 10, 9).is_none(),
            "update before creation"
        );
        assert!(
            stored(Lifecycle::Trashed { at: t(9) }, 10, 12).is_none(),
            "trash before creation"
        );
    }
}
