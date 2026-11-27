//! Saving what the companion's bar holds: a thought, a checklist, a list,
//! code, or cards into a note, and a task into **Tasks**. Nothing typed is
//! ever dropped: a note the bar named that is gone, in the Trash, or won't
//! load sends the capture to a new scratch note instead.

use std::time::Duration;

use flumen_model::{Day, Layout, Quick, QuickRefused, QuickTo, SpaceId, TaskId};
use gpui::{App, Entity};

use crate::clock::Clock;
use crate::float::Kept;
use crate::report::{FloatReport, SavedLine};
use crate::shell::AppLibrary;

/// How long a save waits for a named note that isn't in memory to load.
/// The bar loads the note when it opens or the note is picked, so this
/// waits only when the save comes first.
const LOAD_WAIT: Duration = Duration::from_millis(1500);

/// Saves `quick` to `to`. Where it went, `None` when it held nothing to
/// keep. A note the bar named that isn't in memory yet is loaded first,
/// waiting up to `LOAD_WAIT`; only a note that is gone, in the Trash, or
/// won't load sends the capture to a new note. The store is asked to
/// commit at once, so nothing is lost if the app is killed right after.
pub fn keep(
    quick: &Quick,
    to: QuickTo,
    library: &Entity<AppLibrary>,
    cx: &mut App,
) -> Option<Kept> {
    if let QuickTo::End(id) = to {
        wait_for(id, library, cx);
    }
    let now = Clock::now(cx);
    let saved = library.update(cx, |library, cx| {
        let saved = match library.save_quick(quick, to, now) {
            Ok(saved) => saved.map(Kept::At),
            Err(QuickRefused::NoNote | QuickRefused::NeedsDocument(_)) => library
                .save_quick(quick, QuickTo::NewNote, now)
                .ok()
                .flatten()
                .map(Kept::Elsewhere),
        };
        if saved.is_some() {
            cx.notify();
        }
        saved
    });
    if let Quick::Note(text) = quick {
        FloatReport::capture(cx, if saved.is_some() { "saved" } else { "blank" }, text);
    }
    if let Some(kept) = saved {
        let id = kept.id();
        let name = library
            .read(cx)
            .space(id)
            .and_then(|space| space.title())
            .map(|title| title.as_str().to_owned())
            .unwrap_or_default();
        FloatReport::saved(
            cx,
            SavedLine {
                kind: kind_key(quick),
                to: match kept {
                    Kept::Elsewhere(_) => "fallback",
                    Kept::At(_) if to == QuickTo::End(id) => "note",
                    Kept::At(_) => "new",
                },
                name,
                count: count(quick),
            },
        );
    }
    saved
}

/// Loads `id`'s document and attaches it when it isn't in memory, waiting
/// up to `LOAD_WAIT`. A note that is gone, in the Trash, or a PDF, a load
/// that fails, or one that takes longer leaves it as it was, and the save
/// that follows goes to a new note.
fn wait_for(id: SpaceId, library: &Entity<AppLibrary>, cx: &mut App) {
    let layout = {
        let library = library.read(cx);
        match library.space(id) {
            Some(space)
                if library.document(id).is_none()
                    && space.is_active()
                    && space.layout() != Layout::Pdf =>
            {
                space.layout()
            }
            _ => return,
        }
    };
    let Some(writer) = cx
        .try_global::<crate::pdf::PdfWriter>()
        .map(|writer| writer.0.clone())
    else {
        return;
    };
    let Some(loaded) = writer.load_document_within(id, layout, LOAD_WAIT) else {
        eprintln!("flumen: a note took too long to load for the companion's save");
        return;
    };
    let now = Clock::now(cx);
    library.update(cx, |library, cx| {
        if let Err(why) = crate::loads::attach(library, id, loaded, now) {
            eprintln!("flumen: a note would not load for the companion's save: {why}");
        }
        cx.notify();
    });
}

/// Adds `text` to **Tasks**, due on `due`. `None` for blank text.
pub fn keep_task(
    text: &str,
    due: Option<Day>,
    library: &Entity<AppLibrary>,
    cx: &mut App,
) -> Option<TaskId> {
    let now = Clock::now(cx);
    let one_line = text.split(['\n', '\r']).collect::<Vec<_>>().join(" ");
    let task = library.update(cx, |library, cx| {
        let task = library.add_task(&one_line, due, now);
        if task.is_some() {
            cx.notify();
        }
        task
    });
    if task.is_some() {
        FloatReport::saved(
            cx,
            SavedLine {
                kind: "task",
                to: "tasks",
                name: due.map_or("none".to_owned(), |day| {
                    let (y, m, d) = day.civil();
                    format!("{y:04}-{m:02}-{d:02}")
                }),
                count: 1,
            },
        );
    }
    task
}

fn kind_key(quick: &Quick) -> &'static str {
    match quick {
        Quick::Note(_) => "note",
        Quick::Checklist(_) => "checklist",
        Quick::List(_) => "list",
        Quick::Code(_) => "code",
        Quick::Cards(_) => "cards",
    }
}

/// The lines, items, cards, or code blocks a capture keeps.
pub fn count(quick: &Quick) -> usize {
    let filled = |items: &[String]| items.iter().filter(|i| !i.trim().is_empty()).count();
    match quick {
        Quick::Note(text) => text.lines().filter(|l| !l.trim().is_empty()).count(),
        Quick::Checklist(items) | Quick::List(items) => filled(items),
        Quick::Code(text) => usize::from(!text.trim().is_empty()),
        Quick::Cards(cards) => cards
            .iter()
            .filter(|(q, a)| !q.trim().is_empty() || !a.trim().is_empty())
            .count(),
    }
}
