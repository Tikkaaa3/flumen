//! `Ctrl+P`: the Commands dialog. The finder (`search.rs`) switches to it
//! when its field starts with `>`, and `Ctrl+P` opens it there. They are
//! the actions that apply where the keys were when it opened: the app's
//! own first, in the design's order, then the open note's, then the rest;
//! typing narrows them, the ones used last first, and `Enter` runs one.
//!
//! Each entry is a GPUI action. What applies is what the focused element's
//! dispatch path takes, read before the palette takes the keys, and the
//! shortcut is that path's binding for the action. Running one gives the
//! keys back to where they were and dispatches the action there.

use crate::i18n::{tr, tx};
use flumen_model::{Layout, Page, Review, SpaceId};
use gpui::{Action, App, FocusHandle, Global, SharedString, Window, actions};

use crate::editor::{ToggleGrid, ToggleSnap};
use crate::key_sheet::{self, Offer, Way, boxed};
use crate::platform::{self, KeyBinding};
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
        SwitchToolbar,
        OpenLocalAi,
        OpenTimerSettings,
        OpenLanguage,
        ManageTags,
        QuickCapture,
        FilterNotes
    ]
);

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([KeyBinding::new("ctrl-p", TogglePalette, None)]);
}

/// One action the palette offers.
pub struct Entry {
    /// Its name in the language in use.
    pub name: SharedString,
    /// Its name in English, which a search matches as well.
    pub english: &'static str,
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

/// Whether this system's Flumen has the part `action` opens.
fn is_here(action: &dyn Action) -> bool {
    (platform::HAS_AI_APPS || !action.partial_eq(&OpenLocalAi))
        && (platform::HAS_COMPANION || !action.partial_eq(&QuickCapture))
}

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
    // The app's own, in the design's order.
    let mut wanted: Vec<Wanted> = vec![
        (
            tx("New scratch"),
            boxed::<crate::shell::NewScratch>(),
            true,
            None,
        ),
        (tx("New note page"), NewNotePage.boxed_clone(), true, None),
        (tx("New note space"), NewNoteSpace.boxed_clone(), true, None),
        (
            tx("Split / Split off"),
            boxed::<crate::tabs::SplitPane>(),
            true,
            None,
        ),
        (
            tx("Settings"),
            boxed::<crate::shell::ToggleSettings>(),
            true,
            None,
        ),
        (tx("AI apps"), OpenLocalAi.boxed_clone(), true, None),
        (tx("Manage tags"), ManageTags.boxed_clone(), true, None),
        (
            tx("Study all cards"),
            Box::new(crate::shell::StudyDue),
            true,
            None,
        ),
        (
            tx("Keyboard shortcuts"),
            boxed::<key_sheet::ToggleKeys>(),
            true,
            None,
        ),
        (tx("Quick capture"), QuickCapture.boxed_clone(), true, None),
        (tx("Filter notes"), FilterNotes.boxed_clone(), true, None),
        (tx("Tasks"), key_sheet::go_tasks(), true, None),
        (tx("Focus"), key_sheet::go_focus(), true, None),
    ];
    wanted.retain(|(_, action, ..)| is_here(&**action));
    if let Some(note) = &note {
        let item = |item: NoteItem| -> Box<dyn Action> {
            Box::new(NoteMenu {
                space: note.space,
                item,
            })
        };
        // The note's, the design's four first.
        wanted.push((tx("Tags"), item(NoteItem::Tags), true, None));
        wanted.push((tx("History"), item(NoteItem::History), true, None));
        if note.details {
            wanted.push((tx("Note details"), item(NoteItem::Details), true, None));
        }
        if note.layout != Layout::Pdf {
            wanted.push((tx("Export"), item(NoteItem::Export), true, None));
        }
        if note.cards {
            wanted.push((tx("Study cards"), item(NoteItem::Study), true, None));
        }
        if note.layout == Layout::Pages {
            wanted.push((tx("Outline"), item(NoteItem::Outline), true, None));
        }
        // A note space's dot grid and snapping, which the canvas takes
        // while it has the keys.
        if note.layout == Layout::Canvas {
            let dots = match crate::editor::dots_shown(cx) {
                true => tx("Hide dot grid"),
                false => tx("Show dot grid"),
            };
            let snap = match crate::editor::snapping(cx) {
                true => tx("Stop snapping to grid"),
                false => tx("Snap to grid"),
            };
            wanted.push((dots, ToggleGrid.boxed_clone(), false, None));
            wanted.push((snap, ToggleSnap.boxed_clone(), false, None));
        }
        wanted.push((tx("Rename note"), item(NoteItem::Rename), true, None));
        let star = if note.starred {
            tx("Unstar note")
        } else {
            tx("Star note")
        };
        wanted.push((star, item(NoteItem::Star), true, None));
        wanted.push((
            tx("Link to a task\u{2026}"),
            item(NoteItem::Link),
            true,
            None,
        ));
        wanted.push((tx("Open beside"), item(NoteItem::Beside), true, None));
        wanted.push((tx("Move to Trash"), item(NoteItem::Trash), true, None));
    }
    // The text's, which apply only while a note's text has the keys, what
    // acts on a pick on a note space, the tabs', and the app's: the keys
    // sheet's table names each, and says the keys an entry shares with
    // typing, such as `Enter` writing in a picked box. One listed above
    // keeps its place there.
    let keymap = cx.key_bindings();
    for row in key_sheet::ROWS {
        let (Some(action), true) = (row.action(), row.offer != Offer::No) else {
            continue;
        };
        let action = action();
        if wanted.iter().any(|(_, kept, ..)| kept.partial_eq(&*action)) {
            continue;
        }
        let plain = match row.way {
            Way::Bound(..) => None,
            way => key_sheet::way_text(&keymap.borrow(), way),
        };
        wanted.push((row.name, action, row.offer == Offer::Always, plain));
    }
    // One entry that switches to the other style: the tools in hand are
    // not actions, so the palette lists none of them.
    let toolbar = match crate::theme::toolbar_style() {
        crate::theme::ToolbarStyle::Dock => tx("Toolbar: Ribbon"),
        crate::theme::ToolbarStyle::Ribbon => tx("Toolbar: Dock"),
    };
    wanted.push((toolbar, SwitchToolbar.boxed_clone(), true, None));
    // Nineteen languages are too many for entries of their own: this one
    // opens Settings where the Language row is.
    wanted.push((
        tx("Language\u{2026}"),
        OpenLanguage.boxed_clone(),
        true,
        None,
    ));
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
                name: tr(name).into(),
                english: name,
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

/// The places in `entries` to list for `query`: all in order while it is
/// empty; typed, the ones run last first, then the rest in order.
fn listed(entries: &[Entry], recent: &[SharedString], query: &str) -> Vec<usize> {
    if query.trim().is_empty() {
        return (0..entries.len()).collect();
    }
    let mut order: Vec<usize> = recent
        .iter()
        .filter_map(|name| entries.iter().position(|e| &e.name == name))
        .collect();
    let rest: Vec<usize> = (0..entries.len())
        .filter(|ix| !order.contains(ix))
        .collect();
    order.extend(rest);
    order.retain(|ix| matches(&entries[*ix].name, query) || matches(entries[*ix].english, query));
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
            english: name,
            action: Box::new(NewNotePage),
            keys: None,
        }
    }

    #[test]
    fn typing_narrows_by_words_and_the_last_used_come_first_once_typed() {
        let entries = [
            entry("Study cards"),
            entry("Export\u{2026}"),
            entry("Split"),
            entry("Other pane"),
        ];
        assert_eq!(listed(&entries, &[], ""), [0, 1, 2, 3]);
        assert_eq!(listed(&entries, &["Split".into()], ""), [0, 1, 2, 3]);
        assert_eq!(listed(&entries, &["Other pane".into()], "e"), [3, 1]);
        assert_eq!(listed(&entries, &[], "exp"), [1]);
        assert_eq!(listed(&entries, &[], "PANE ot"), [3]);
        assert_eq!(listed(&entries, &["Gone".into()], "s"), [0, 2]);
    }
}
