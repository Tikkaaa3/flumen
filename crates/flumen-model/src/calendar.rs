//! Calendars: an `.ics` link or a Google calendar, what was last read from
//! each, and the link between a task and its event in Google. The model
//! keeps what a calendar sent as opaque text; `flumen-calendar` reads it.

use crate::day::Day;
use crate::id::{CalendarId, TaskId};
use crate::time::Timestamp;

/// Where a calendar's events come from.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum CalendarSource {
    /// A private `.ics` link, read-only.
    Ics { url: String },
    /// A calendar in the signed-in Google account, by Google's id.
    Google { id: String },
}

/// One calendar Flumen reads.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Calendar {
    pub id: CalendarId,
    pub source: CalendarSource,
    pub name: String,
    /// Whether its events show beside tasks.
    pub shown: bool,
    /// Flumen's own calendar in Google, where tasks go. Its events that
    /// carry a task show as tasks, never as events.
    pub tasks: bool,
    /// Google's sync token, or an `.ics` link's ETag.
    pub token: Option<String>,
    /// When it was last read.
    pub read_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

impl Calendar {
    pub(crate) fn new(source: CalendarSource, name: String, shown: bool, now: Timestamp) -> Self {
        Calendar {
            id: CalendarId::generate(),
            source,
            name,
            shown,
            tasks: false,
            token: None,
            read_at: None,
            created_at: now,
        }
    }

    pub fn is_google(&self) -> bool {
        matches!(self.source, CalendarSource::Google { .. })
    }

    /// The `.ics` link, for a subscribed calendar.
    pub fn url(&self) -> Option<&str> {
        match &self.source {
            CalendarSource::Ics { url } => Some(url),
            CalendarSource::Google { .. } => None,
        }
    }

    /// Google's id, for a Google calendar.
    pub fn google_id(&self) -> Option<&str> {
        match &self.source {
            CalendarSource::Google { id } => Some(id),
            CalendarSource::Ics { .. } => None,
        }
    }
}

/// One stored piece of what a calendar sent, as text: the whole feed of an
/// `.ics` link under the key `""`, or one Google event's JSON under its id.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CalendarEntry {
    pub calendar: CalendarId,
    pub key: String,
    pub body: String,
}

/// How a task's event stands.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EventState {
    /// The event follows the task, and the task the event.
    Synced,
    /// Deleted in Google. The task keeps its title and date and stops
    /// syncing.
    Gone,
    /// Flumen deleted it, because the task was deleted or lost its date. It
    /// comes back if the task does.
    Removed,
}

impl EventState {
    pub fn key(self) -> &'static str {
        match self {
            EventState::Synced => "synced",
            EventState::Gone => "gone",
            EventState::Removed => "removed",
        }
    }

    pub fn from_key(key: &str) -> Option<EventState> {
        match key {
            "synced" => Some(EventState::Synced),
            "gone" => Some(EventState::Gone),
            "removed" => Some(EventState::Removed),
            _ => None,
        }
    }
}

/// What a task and its event last agreed on, so a sync can tell which side
/// changed since.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Synced {
    pub title: String,
    pub due: Day,
    pub done: bool,
    /// The RRULE the event repeats by, if any.
    pub rule: Option<String>,
}

/// The link between a task and its event in Flumen's Google calendar.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TaskEvent {
    pub task: TaskId,
    /// Google's event id.
    pub event: String,
    pub state: EventState,
    pub synced: Synced,
    /// Google's `updated` time of the event at the last sync.
    pub remote_at: Timestamp,
}

/// The signed-in Google account. The sign-in itself is in Windows
/// Credential Manager or the Mac's Keychain, never in the file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GoogleAccount {
    /// The address of the account's primary calendar.
    pub email: String,
}

/// A task's fields as a sync saw them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TaskFields {
    pub title: String,
    pub due: Option<Day>,
    pub done: bool,
}

/// What a sync takes from Google for one task: each field it changed there,
/// and the link as it stands after the sync. A field is set only when the
/// task still has the value the sync saw, so a change made in Flumen during
/// the sync is later and wins.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TaskSync {
    pub task: TaskId,
    pub seen: TaskFields,
    pub title: Option<String>,
    pub due: Option<Day>,
    pub done: Option<bool>,
    /// `None` drops the link.
    pub link: Option<TaskEvent>,
}

/// What one read of a calendar brought.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct CalendarRead {
    /// The calendar's name, when the read says one.
    pub name: Option<String>,
    /// The token to keep, when the read gives one.
    pub token: Option<String>,
    /// Whether `entries` is everything, so every other entry goes.
    pub full: bool,
    /// Each entry by key, with its text, or `None` to remove it.
    pub entries: Vec<(String, Option<String>)>,
}

/// A calendar listed in the Google account.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ListedCalendar {
    pub id: String,
    pub name: String,
    /// Shown in Google itself, which is where a new one starts.
    pub selected: bool,
}

/// Why a link can't be subscribed to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IcsRefused {
    /// Not an `http`, `https`, or `webcal` link.
    NotALink,
}

/// The link as Flumen reads it: `webcal://` is `https://`, and spaces around
/// it go. `None` for anything that isn't a web link.
pub fn clean_ics_link(text: &str) -> Option<String> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("webcal://") {
        return (!rest.is_empty() && !text.contains(char::is_whitespace))
            .then(|| format!("https://{}", &text["webcal://".len()..]));
    } else if lower.starts_with("https://") {
        &text["https://".len()..]
    } else if lower.starts_with("http://") {
        &text["http://".len()..]
    } else {
        return None;
    };
    (!rest.is_empty() && !text.contains(char::is_whitespace)).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_cleaned_and_anything_else_is_refused() {
        assert_eq!(
            clean_ics_link("  webcal://example.com/a.ics "),
            Some("https://example.com/a.ics".into())
        );
        assert_eq!(
            clean_ics_link("https://example.com/b.ics"),
            Some("https://example.com/b.ics".into())
        );
        assert_eq!(
            clean_ics_link("HTTP://127.0.0.1:5000/c.ics"),
            Some("HTTP://127.0.0.1:5000/c.ics".into())
        );
        for bad in [
            "",
            "example.com/a.ics",
            "ftp://x/a.ics",
            "https://",
            "https://a b",
        ] {
            assert_eq!(clean_ics_link(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn event_states_round_trip_their_keys() {
        for state in [EventState::Synced, EventState::Gone, EventState::Removed] {
            assert_eq!(EventState::from_key(state.key()), Some(state));
        }
        assert_eq!(EventState::from_key("other"), None);
    }
}
