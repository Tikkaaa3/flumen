//! `Ctrl+P`: the commands. The finder (`search.rs`) lists them once its
//! field starts with `>`, and `Ctrl+P` opens it with the `>` typed. They
//! are the actions that apply where the keys were when it opened, each with
//! its shortcut, the ones used last first; typing narrows them, and
//! `Enter` runs one.
//!
//! Each entry is a GPUI action. What applies is what the focused element's
//! dispatch path takes, read before the palette takes the keys, and the
//! shortcut is that path's binding for the action. Running one gives the
//! keys back to where they were and dispatches the action there.

use flumen_model::{Layout, Page, Review, SpaceId};
use gpui::{Action, App, FocusHandle, Global, KeyBinding, SharedString, Window, actions};

use crate::editor::{ToggleGrid, ToggleSnap};
use crate::key_sheet::{self, Offer, Way};
use crate::shell::AppLibrary;
use crate::spaces::{NoteItem, NoteMenu};

actions!(
    palette,
    [
        TogglePalette,
        NewNotePage,
        NewNoteSpace,
        OpenAFile,
        OpenAFolder,
        SwitchToolbar
    ]
);

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([KeyBinding::new("ctrl-p", TogglePalette, None)]);
}

/// One action the palette offers.
pub struct Entry {
    pub name: SharedString,
    pub action: Box<dyn Action>,
    pub keys: Option<String>,
}

/// The names of the actions run from the palette, the last first, for this
/// run of the app.
#[derive(Default)]
struct Recent(Vec<SharedString>);

impl Global for Recent {}

/// The note in front, for the note's own actions.
pub struct Note {
    pub space: SpaceId,
    pub layout: Layout,
    pub starred: bool,
    pub cards: bool,
    /// Whether it shows a details line: a note page with a title of its
    /// own, or a note space.
    pub details: bool,
}

impl Note {
    /// The note the main window shows, if it shows one.
    pub fn shown(library: &AppLibrary) -> Option<Note> {
        let ui = library.ui();
        if ui.page() != Page::Spaces {
            return None;
        }
        let space = library.space(ui.open_space()?)?;
        Some(Note {
            space: space.id(),
            layout: space.layout(),
            starred: space.is_favorite(),
            cards: library
                .document(space.id())
                .is_some_and(|doc| Review::cards(doc).next().is_some()),
            details: match space.layout() {
                Layout::Pages => !space.auto_title() && space.title().is_some(),
                Layout::Canvas => true,
                Layout::Pdf => false,
            },
        })
    }
}

/// An action wanted in the palette: its name, the action, whether it
/// applies wherever the keys are, and keys that are no binding of its own.
type Wanted = (&'static str, Box<dyn Action>, bool, Option<String>);

/// Every action that applies where the keys are now, in the palette's
/// order: the note's own, then those of the keys sheet's table in its
/// order, which names them.
pub fn entries(
    note: Option<Note>,
    focused: Option<&FocusHandle>,
    window: &Window,
    cx: &App,
) -> Vec<Entry> {
    // An action the app takes wherever the keys are, whatever the path, and
    // the keys an entry has that are no binding of its own.
    let mut wanted: Vec<Wanted> = vec![];
    if let Some(note) = &note {
        let item = |item: NoteItem| -> Box<dyn Action> {
            Box::new(NoteMenu {
                space: note.space,
                item,
            })
        };
        if note.cards {
            wanted.push(("Study cards", item(NoteItem::Study), true, None));
        }
        if note.layout != Layout::Pdf {
            wanted.push(("Export\u{2026}", item(NoteItem::Export), true, None));
        }
        if note.layout == Layout::Pages {
            wanted.push(("Outline", item(NoteItem::Outline), true, None));
        }
        // A note space's dot grid and snapping, which the canvas takes
        // while it has the keys.
        if note.layout == Layout::Canvas {
            let dots = match crate::editor::dots_shown(cx) {
                true => "Hide dot grid",
                false => "Show dot grid",
            };
            let snap = match crate::editor::snapping(cx) {
                true => "Stop snapping to grid",
                false => "Snap to grid",
            };
            wanted.push((dots, ToggleGrid.boxed_clone(), false, None));
            wanted.push((snap, ToggleSnap.boxed_clone(), false, None));
        }
        wanted.push(("Rename note", item(NoteItem::Rename), true, None));
        let star = if note.starred {
            "Unstar note"
        } else {
            "Star note"
        };
        wanted.push((star, item(NoteItem::Star), true, None));
        wanted.push(("Tags\u{2026}", item(NoteItem::Tags), true, None));
        if note.details {
            wanted.push(("Note details", item(NoteItem::Details), true, None));
        }
        wanted.push(("Link to a task\u{2026}", item(NoteItem::Link), true, None));
        wanted.push(("Open beside", item(NoteItem::Beside), true, None));
        wanted.push(("Move to Trash", item(NoteItem::Trash), true, None));
    }
    // The text's, which apply only while a note's text has the keys, what
    // acts on a pick on a note space, the tabs', and the app's: the keys
    // sheet's table names each, and says the keys an entry shares with
    // typing, such as `Enter` writing in a picked box.
    let keymap = cx.key_bindings();
    for row in key_sheet::ROWS {
        let (Some(action), true) = (row.action(), row.offer != Offer::No) else {
            continue;
        };
        let plain = match row.way {
            Way::Bound(..) => None,
            way => key_sheet::way_text(&keymap.borrow(), way),
        };
        wanted.push((row.name, action(), row.offer == Offer::Always, plain));
    }
    // One entry that switches to the other style: the tools in hand are
    // not actions, so the palette lists none of them.
    let toolbar = match crate::theme::toolbar_style() {
        crate::theme::ToolbarStyle::Dock => "Toolbar: Ribbon",
        crate::theme::ToolbarStyle::Ribbon => "Toolbar: Dock",
    };
    wanted.push((toolbar, SwitchToolbar.boxed_clone(), true, None));
    wanted
        .into_iter()
        .filter(|(_, action, always, _)| *always || window.is_action_available(&**action, cx))
        .map(|(name, action, _, plain)| {
            // The binding as the keys' own context reads it, where the
            // action runs.
            let binding = match focused {
                Some(focused) => window.highest_precedence_binding_for_action_in(&*action, focused),
                None => window.highest_precedence_binding_for_action(&*action),
            };
            let keys = binding
                .map(|binding| key_sheet::keys_text(&binding))
                .or(plain);
            Entry {
                name: name.into(),
                action,
                keys,
            }
        })
        .collect()
}

/// Whether `name` holds every word of `query`, ignoring case.
fn matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| name.contains(word))
}

/// The places in `entries` to list for `query`: the ones run last first,
/// then the rest in order.
fn listed(entries: &[Entry], recent: &[SharedString], query: &str) -> Vec<usize> {
    let mut order: Vec<usize> = recent
        .iter()
        .filter_map(|name| entries.iter().position(|e| &e.name == name))
        .collect();
    let rest: Vec<usize> = (0..entries.len())
        .filter(|ix| !order.contains(ix))
        .collect();
    order.extend(rest);
    order.retain(|ix| matches(&entries[*ix].name, query));
    order
}

/// The places in `entries` the finder lists for `query` typed after its
/// `>`, the ones run last in this run of the app first.
pub fn listed_now(entries: &[Entry], query: &str, cx: &App) -> Vec<usize> {
    let recent = cx.try_global::<Recent>().map_or(&[][..], |r| &r.0[..]);
    listed(entries, recent, query)
}

/// Keeps `name` as the action run last, which the next list puts first.
pub fn remember(name: &SharedString, cx: &mut App) {
    let recent = &mut cx.default_global::<Recent>().0;
    recent.retain(|kept| kept != name);
    recent.insert(0, name.clone());
}
#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &'static str) -> Entry {
        Entry {
            name: name.into(),
            action: Box::new(NewNotePage),
            keys: None,
        }
    }

    #[test]
    fn typing_narrows_by_words_and_the_last_used_come_first() {
        let entries = [
            entry("Study cards"),
            entry("Export\u{2026}"),
            entry("Split"),
            entry("Other pane"),
        ];
        assert_eq!(listed(&entries, &[], ""), [0, 1, 2, 3]);
        assert_eq!(listed(&entries, &["Split".into()], ""), [2, 0, 1, 3]);
        assert_eq!(listed(&entries, &[], "exp"), [1]);
        assert_eq!(listed(&entries, &[], "PANE ot"), [3]);
        assert_eq!(listed(&entries, &["Gone".into()], "s"), [0, 2]);
    }
}
