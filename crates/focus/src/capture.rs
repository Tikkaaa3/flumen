//! Saving text from the companion's popup as a scratch note: every `Enter`
//! in the popup, and what the field still holds when it closes.

use gpui::{App, Entity};

use crate::clock::Clock;
use crate::report::FloatReport;
use crate::shell::AppLibrary;

/// Saves `text` as a new scratch note, named after its first line, without
/// opening anything. Blank text saves nothing. The note's rows are asked to
/// commit at once, so nothing is lost if the app is killed right after.
pub fn keep(text: &str, library: &Entity<AppLibrary>, cx: &mut App) {
    let now = Clock::now(cx);
    let saved = library.update(cx, |library, cx| {
        let saved = library.save_scratch(text, now);
        if saved.is_some() {
            cx.notify();
        }
        saved
    });
    let outcome = match saved {
        Some(_) => "saved",
        None => "blank",
    };
    FloatReport::capture(cx, outcome, text);
}
