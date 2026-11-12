//! Sending text to the Inbox, from Home's capture box and from the
//! companion's popup.

use focus_model::{CaptureFrom, Captured, SpaceId};
use focus_store::Writer;
use gpui::{App, Entity, Task};

use crate::clock::Clock;
use crate::loads;
use crate::report::FloatReport;
use crate::shell::AppLibrary;

/// What a capture came to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    Saved,
    /// The text held nothing to save, and nothing changed.
    Blank,
    /// Why the Inbox's document couldn't be read. Nothing was saved.
    Unread(String),
}

pub enum Sent {
    Now(Outcome),
    /// The Inbox's document was not in memory. The task loads it, captures
    /// once more, and ends with what that did.
    Later(Task<Outcome>),
}

/// Captures what `text` gives into the Inbox. When the Inbox's document
/// isn't in memory, loads it as the Spaces page loads any document and
/// asks `text` again then, so what was typed during the load is sent too.
/// A capture loads at most once.
pub fn send(
    library: &Entity<AppLibrary>,
    store: &Writer,
    from: CaptureFrom,
    text: impl Fn(&App) -> String + 'static,
    cx: &mut App,
) -> Sent {
    match try_capture(library, from, &text(cx), cx) {
        Captured::Saved => Sent::Now(Outcome::Saved),
        Captured::Blank => Sent::Now(Outcome::Blank),
        Captured::NoInbox => {
            let load = loads::load(store, library, SpaceId::INBOX, cx);
            let library = library.clone();
            Sent::Later(cx.spawn(async move |cx| {
                let loaded = load.await;
                cx.update(|cx| match loaded {
                    Err(reason) => Outcome::Unread(reason),
                    Ok(()) => match try_capture(&library, from, &text(cx), cx) {
                        Captured::Saved => Outcome::Saved,
                        Captured::Blank => Outcome::Blank,
                        Captured::NoInbox => Outcome::Unread("the Inbox isn\u{2019}t open".into()),
                    },
                })
            }))
        }
    }
}

fn try_capture(
    library: &Entity<AppLibrary>,
    from: CaptureFrom,
    text: &str,
    cx: &mut App,
) -> Captured {
    let now = Clock::now(cx);
    library.update(cx, |library, cx| {
        let captured = library.capture(text, from, now);
        cx.notify();
        captured
    })
}

/// Keeps text typed outside Home: saves it to the Inbox, loading the Inbox
/// first when it must. When the Inbox can't be read the text goes to the
/// end of Home's capture draft, where Home's box shows it. Nothing is
/// dropped, and the caller need not wait.
pub fn keep(text: String, library: &Entity<AppLibrary>, store: &Writer, cx: &mut App) {
    let kept = text.clone();
    match send(
        library,
        store,
        CaptureFrom::Aside,
        move |_| kept.clone(),
        cx,
    ) {
        Sent::Now(outcome) => settle(outcome, &text, library, cx),
        Sent::Later(task) => {
            let library = library.clone();
            cx.spawn(async move |cx| {
                let outcome = task.await;
                cx.update(|cx| settle(outcome, &text, &library, cx))
            })
            .detach();
        }
    }
}

/// `keep` for when there is no time to load the Inbox, as the app quits.
pub fn keep_now(text: &str, library: &Entity<AppLibrary>, cx: &mut App) {
    let outcome = match try_capture(library, CaptureFrom::Aside, text, cx) {
        Captured::Saved => Outcome::Saved,
        Captured::Blank => Outcome::Blank,
        Captured::NoInbox => Outcome::Unread("the app is quitting".into()),
    };
    settle(outcome, text, library, cx);
}

fn settle(outcome: Outcome, text: &str, library: &Entity<AppLibrary>, cx: &mut App) {
    let name = match outcome {
        Outcome::Saved => "saved",
        Outcome::Blank => "blank",
        Outcome::Unread(_) => {
            library.update(cx, |library, cx| {
                let draft = with_aside(library.capture_draft(), text);
                library.set_capture_draft(&draft);
                cx.notify();
            });
            "kept-as-draft"
        }
    };
    FloatReport::capture(cx, name, text);
}

/// The draft with `text` after it, on a line of its own.
fn with_aside(draft: &str, text: &str) -> String {
    match draft {
        "" => text.to_owned(),
        _ if draft.ends_with('\n') => format!("{draft}{text}"),
        _ => format!("{draft}\n{text}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_kept_as_draft_follows_what_the_draft_held_on_a_line_of_its_own() {
        assert_eq!(with_aside("", "call Ann"), "call Ann");
        assert_eq!(with_aside("half typed", "call Ann"), "half typed\ncall Ann");
        assert_eq!(with_aside("two\n", "call Ann\nback"), "two\ncall Ann\nback");
    }
}
