//! `Ctrl+P`: the command palette. It lists the actions that apply where the
//! keys were when it opened, each with its shortcut, the ones used last
//! first; typing narrows them, and `Enter` runs one. It lists actions only:
//! `Ctrl+K` finds notes. It is the one popup picker (`picker.rs`) in a
//! frame of its own at the top of the window.
//!
//! Each entry is a GPUI action. What applies is what the focused element's
//! dispatch path takes, read before the palette takes the keys, and the
//! shortcut is that path's binding for the action. Running one gives the
//! keys back to where they were and dispatches the action there.

use std::rc::Rc;

use flumen_model::{Layout, Page, Review, SpaceId};
use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Global, KeyBinding, Keystroke,
    SharedString, Subscription, Window, actions, div, prelude::*, px,
};

use crate::editor::{
    Bold, CopyCodeBlock, DeletePick, EditLink, FitAll, HighlightText, Italic, Redo, StrikeText,
    ToggleDraw, ToggleGrid, ToggleSnap, Undo, WritePick, ZoomToPick,
};
use crate::picker::{Dismissed, PickKey, PickRow, Picked, Picker};
use crate::replay::probe;
use crate::shell::{AppLibrary, Navigate, NewScratch, ShowNotes, StudyDue, ToggleSettings};
use crate::spaces::{NoteItem, NoteMenu};
use crate::theme::Theme;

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

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-p", TogglePalette, None)]);
}

/// How wide the palette is.
const WIDTH: f32 = 420.;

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

/// A key binding as the menus write one, as `Ctrl+Shift+H`.
fn keys_text(binding: &KeyBinding) -> String {
    binding
        .keystrokes()
        .iter()
        .map(|keystroke| {
            let Keystroke { modifiers, key, .. } = keystroke.inner();
            let mut text = String::new();
            for (on, name) in [
                (modifiers.control, "Ctrl+"),
                (modifiers.alt, "Alt+"),
                (modifiers.shift, "Shift+"),
                (modifiers.platform, "Win+"),
            ] {
                if on {
                    text.push_str(name);
                }
            }
            let key = match key.as_str() {
                "pageup" => "PgUp".to_owned(),
                "pagedown" => "PgDn".to_owned(),
                "tab" => "Tab".to_owned(),
                other if other.len() == 1 => other.to_uppercase(),
                other => {
                    let mut chars = other.chars();
                    chars.next().map_or_else(String::new, |first| {
                        first.to_uppercase().chain(chars).collect()
                    })
                }
            };
            text + &key
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every action that applies where the keys are now, in the palette's
/// order: the note's own, then the text's, then the tabs', then the app's.
pub fn entries(
    note: Option<Note>,
    focused: Option<&FocusHandle>,
    window: &Window,
    cx: &App,
) -> Vec<Entry> {
    // An action the app takes wherever the keys are, whatever the path.
    let mut wanted: Vec<(&str, Box<dyn Action>, bool)> = vec![];
    if let Some(note) = &note {
        let item = |item: NoteItem| -> Box<dyn Action> {
            Box::new(NoteMenu {
                space: note.space,
                item,
            })
        };
        if note.cards {
            wanted.push(("Study cards", item(NoteItem::Study), true));
        }
        if note.layout != Layout::Pdf {
            wanted.push(("Export\u{2026}", item(NoteItem::Export), true));
        }
        if note.layout == Layout::Pages {
            wanted.push(("Outline", item(NoteItem::Outline), true));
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
            wanted.push((dots, ToggleGrid.boxed_clone(), false));
            wanted.push((snap, ToggleSnap.boxed_clone(), false));
            // The view, and what acts on a pick, which the canvas takes only
            // while there is one.
            wanted.push(("Fit", FitAll.boxed_clone(), false));
            wanted.push(("Zoom to it", ZoomToPick.boxed_clone(), false));
            wanted.push(("Write", WritePick.boxed_clone(), false));
            wanted.push(("Open", crate::editor::OpenPick.boxed_clone(), false));
            wanted.push(("Note card\u{2026}", crate::editor::NoteCardPick.boxed_clone(), false));
            wanted.push(("Link card\u{2026}", crate::editor::LinkCardForm.boxed_clone(), false));
            wanted.push(("Delete", DeletePick.boxed_clone(), false));
        }
        wanted.push(("Rename note", item(NoteItem::Rename), true));
        let star = if note.starred { "Unstar note" } else { "Star note" };
        wanted.push((star, item(NoteItem::Star), true));
        wanted.push(("Tags\u{2026}", item(NoteItem::Tags), true));
        if note.details {
            wanted.push(("Note details", item(NoteItem::Details), true));
        }
        wanted.push(("Link to a task\u{2026}", item(NoteItem::Link), true));
        wanted.push(("Open beside", item(NoteItem::Beside), true));
        wanted.push(("Move to Trash", item(NoteItem::Trash), true));
    }
    // The text's, which apply only while a note's text has the keys.
    wanted.extend([
        ("Find in note", crate::editor::FindInNote.boxed_clone(), false),
        ("Bold", Bold.boxed_clone(), false),
        ("Italic", Italic.boxed_clone(), false),
        ("Highlight", HighlightText.boxed_clone(), false),
        ("Strikethrough", StrikeText.boxed_clone(), false),
        ("Link\u{2026}", EditLink.boxed_clone(), false),
        ("Copy code block", CopyCodeBlock.boxed_clone(), false),
        ("Insert table row above", crate::editor::InsertRowAbove.boxed_clone(), false),
        ("Insert table row below", crate::editor::InsertRowBelow.boxed_clone(), false),
        ("Insert table column left", crate::editor::InsertColumnLeft.boxed_clone(), false),
        ("Insert table column right", crate::editor::InsertColumnRight.boxed_clone(), false),
        // Before the row and the column, so its whole name picks it first.
        ("Delete table", crate::editor::DeleteTable.boxed_clone(), false),
        ("Delete table row", crate::editor::DeleteTableRow.boxed_clone(), false),
        ("Delete table column", crate::editor::DeleteTableColumn.boxed_clone(), false),
        ("Step table column alignment", crate::editor::StepColumnAlign.boxed_clone(), false),
        ("Table header row", crate::editor::ToggleHeaderRow.boxed_clone(), false),
        ("Move table column left", crate::editor::MoveColumnLeft.boxed_clone(), false),
        ("Move table column right", crate::editor::MoveColumnRight.boxed_clone(), false),
        ("Move table row up", crate::editor::MoveRowUp.boxed_clone(), false),
        ("Move table row down", crate::editor::MoveRowDown.boxed_clone(), false),
        ("Draw", ToggleDraw.boxed_clone(), false),
        ("Undo", Undo.boxed_clone(), false),
        ("Redo", Redo.boxed_clone(), false),
    ]);
    wanted.extend([
        ("Split", crate::tabs::SplitPane.boxed_clone(), true),
        ("Other pane", crate::tabs::OtherPane.boxed_clone(), true),
        ("New tab", crate::tabs::NewTab.boxed_clone(), true),
        ("Close tab", crate::tabs::CloseTab.boxed_clone(), true),
        ("Reopen closed tab", crate::tabs::ReopenTab.boxed_clone(), true),
        ("Next tab", crate::tabs::NextTab.boxed_clone(), true),
        ("Previous tab", crate::tabs::PrevTab.boxed_clone(), true),
        ("New scratch note", NewScratch.boxed_clone(), true),
        ("New note page", NewNotePage.boxed_clone(), true),
        ("New note space", NewNoteSpace.boxed_clone(), true),
        ("Open a file\u{2026}", OpenAFile.boxed_clone(), true),
        ("Open a folder\u{2026}", OpenAFolder.boxed_clone(), true),
        ("Search notes", crate::search::ToggleSearch.boxed_clone(), true),
        ("Show notes", ShowNotes.boxed_clone(), true),
        ("Study due cards", StudyDue.boxed_clone(), true),
        ("Go to Focus", Navigate(Page::Focus).boxed_clone(), true),
        ("Go to Tasks", Navigate(Page::Tasks).boxed_clone(), true),
        ("Settings", ToggleSettings.boxed_clone(), true),
    ]);
    // One entry that switches to the other style: the tools in hand are
    // not actions, so the palette lists none of them.
    let toolbar = match crate::theme::toolbar_style() {
        crate::theme::ToolbarStyle::Dock => "Toolbar: Ribbon",
        crate::theme::ToolbarStyle::Ribbon => "Toolbar: Dock",
    };
    wanted.push((toolbar, SwitchToolbar.boxed_clone(), true));
    wanted
        .into_iter()
        .filter(|(_, action, always)| *always || window.is_action_available(&**action, cx))
        .map(|(name, action, _)| {
            // The binding as the keys' own context reads it, where the
            // action runs.
            let binding = match focused {
                Some(focused) => window.highest_precedence_binding_for_action_in(&*action, focused),
                None => window.highest_precedence_binding_for_action(&*action),
            };
            let keys = binding
                .map(|binding| keys_text(&binding))
                .or_else(|| plain_key(name).map(str::to_owned));
            Entry {
                name: name.into(),
                action,
                keys,
            }
        })
        .collect()
}

/// The key of an entry whose key is shared with typing, so no binding of
/// its own names it: `Enter` writes in a picked box, as it does with no
/// palette, and `Delete` removes the pick.
fn plain_key(name: &str) -> Option<&'static str> {
    match name {
        "Write" | "Open" => Some("Enter"),
        "Delete" => Some("Delete"),
        _ => None,
    }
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
    let rest: Vec<usize> = (0..entries.len()).filter(|ix| !order.contains(ix)).collect();
    order.extend(rest);
    order.retain(|ix| matches(&entries[*ix].name, query));
    order
}

/// What the palette asks of the shell.
pub enum PaletteEvent {
    /// `Escape` or a press outside: the keys go back to what had them.
    Dismissed,
    /// Run this action where the keys were.
    Run(Box<dyn Action>),
}

pub struct Palette {
    picker: Entity<Picker>,
    restore: Option<FocusHandle>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    /// The palette over `entries`, its field taking the keys from
    /// `restore`.
    pub fn new(
        entries: Vec<Entry>,
        restore: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Palette {
        let entries = Rc::new(entries);
        let rows = entries.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                "Run an action\u{2026}",
                "No action has that name here",
                ("palette-field", "palette-row"),
                move |query, cx| {
                    let recent = cx.try_global::<Recent>().map_or(&[][..], |r| &r.0[..]);
                    listed(&rows, recent, query)
                        .into_iter()
                        .map(|ix| PickRow {
                            key: PickKey::Command(ix),
                            title: rows[ix].name.clone(),
                            detail: rows[ix].keys.clone(),
                            checked: false,
                        })
                        .collect::<Vec<_>>()
                },
                window,
                cx,
            )
            .wide(WIDTH)
        });
        let picked = cx.subscribe(&picker, move |_, _, picked: &Picked, cx| {
            let PickKey::Command(ix) = picked.key else {
                return;
            };
            let Some(entry) = entries.get(ix) else {
                return;
            };
            let recent = &mut cx.default_global::<Recent>().0;
            recent.retain(|name| name != &entry.name);
            recent.insert(0, entry.name.clone());
            cx.emit(PaletteEvent::Run(entry.action.boxed_clone()));
        });
        let dismissed = cx.subscribe(&picker, |_, _, _: &Dismissed, cx| {
            cx.emit(PaletteEvent::Dismissed)
        });
        Palette {
            picker,
            restore,
            _subscriptions: [picked, dismissed],
        }
    }

    /// What had the keys when it opened.
    pub fn restore(&self) -> Option<FocusHandle> {
        self.restore.clone()
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        div()
            .absolute()
            .top(px(64.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("palette")
                    .relative()
                    .occlude()
                    .p(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .shadow_md()
                    .text_size(px(13.))
                    .child(probe("palette", 0))
                    .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismissed)))
                    .child(self.picker.clone()),
            )
    }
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
        let entries = [entry("Study cards"), entry("Export\u{2026}"), entry("Split"), entry("Other pane")];
        assert_eq!(listed(&entries, &[], ""), [0, 1, 2, 3]);
        assert_eq!(listed(&entries, &["Split".into()], ""), [2, 0, 1, 3]);
        assert_eq!(listed(&entries, &[], "exp"), [1]);
        assert_eq!(listed(&entries, &[], "PANE ot"), [3]);
        assert_eq!(listed(&entries, &["Gone".into()], "s"), [0, 2]);
    }
}
