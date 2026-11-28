//! Vim mode (M31d): with the setting on, note pages and their code blocks
//! take Vim's keys. Normal, Insert, and Visual modes; motions, operators,
//! counts, text objects, and `.`. Registers, macros, marks, and `:`
//! commands are left out. Titles, search, rename fields, and note spaces
//! keep normal typing, and the app's own `Ctrl` shortcuts work in every
//! mode.

mod engine;
mod flat;
mod motions;
#[cfg(test)]
mod tests;

use std::ops::Range;

use flumen_model::{Document, Selection};
use gpui::{App, ClipboardItem, Context, Keystroke, SharedString, Window};

use engine::Host;
pub use engine::{Key, Mode, Vim};

use super::DocumentEditor;
use super::layout::Affinity;
use super::motion::Dir;

/// The key Vim reads from a keystroke, or `None` for one that stays the
/// app's: anything with `Ctrl`, `Alt`, or the Windows key but `Ctrl+R`
/// (`AltGr` letters are typed text), and keys that type nothing.
pub fn key_of(keystroke: &Keystroke) -> Option<Key> {
    let m = keystroke.modifiers;
    if m.platform || m.function {
        return None;
    }
    let plain = !m.control && !m.alt && !m.shift;
    match keystroke.key.as_str() {
        "escape" if plain => return Some(Key::Esc),
        "enter" if plain => return Some(Key::Enter),
        "backspace" if plain => return Some(Key::Backspace),
        "delete" if plain => return Some(Key::Delete),
        "r" if m.control && !m.alt && !m.shift => return Some(Key::CtrlR),
        _ => {}
    }
    if m.control != m.alt {
        return None;
    }
    let typed = keystroke.key_char.as_deref()?;
    let mut chars = typed.chars();
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_control()).then_some(Key::Char(c))
}

/// The editor as Vim's host: edits go through `apply`, so they reach the
/// note and its undo as typing does.
struct EditorHost<'a, 'b> {
    editor: &'a mut DocumentEditor,
    window: &'a mut Window,
    cx: &'a mut Context<'b, DocumentEditor>,
}

impl Host for EditorHost<'_, '_> {
    fn doc(&self) -> &Document {
        self.editor.document(self.cx)
    }

    fn blocks(&self) -> Range<usize> {
        let doc = self.editor.document(self.cx);
        let start = self
            .editor
            .title_block(self.cx)
            .and_then(|id| doc.index_of(id))
            .map_or(0, |ix| ix + 1);
        start..doc.iter().len()
    }

    fn selection(&self) -> Option<Selection> {
        self.editor.selection
    }

    fn set_selection(&mut self, selection: Selection, keep_column: bool) {
        if self.editor.selection == Some(selection) {
            return;
        }
        let goal = self.editor.goal_x;
        self.editor.place_selection(selection, self.cx);
        self.editor.affinity = Affinity::Downstream;
        self.editor.goal_x = if keep_column { goal } else { None };
        self.editor.marked = None;
        self.editor.typing_marks = None;
        self.editor.reveal = true;
        self.editor.centre = false;
        self.editor.jump_tween = false;
        self.editor.leave_end_line(self.cx);
        self.window.notify_text_input_changed(&self.editor.focus);
        self.cx.notify();
    }

    fn edit(&mut self, edit: flumen_model::Edit) -> bool {
        self.editor.begin_input();
        self.editor.apply(|_, _| Some(edit), self.window, self.cx)
    }

    fn undo(&mut self) -> bool {
        self.editor.history_step(false, self.window, self.cx)
    }

    fn redo(&mut self) -> bool {
        self.editor.history_step(true, self.window, self.cx)
    }

    fn rows(&mut self, dir: Dir, count: usize) {
        for _ in 0..count {
            let before = self.editor.selection.map(|s| s.head);
            self.editor.vertical(dir, true, self.window, self.cx);
            if self.editor.selection.map(|s| s.head) == before {
                break;
            }
        }
        if let Some(selection) = self.editor.selection {
            self.editor.selection = Some(Selection::caret(selection.head));
        }
    }

    fn hold(&mut self) {
        let space = self.editor.space;
        self.editor
            .library
            .update(self.cx, |library, _| library.hold_step(space));
    }

    fn release(&mut self) {
        let space = self.editor.space;
        self.editor
            .library
            .update(self.cx, |library, _| library.release_step(space));
    }

    fn copy(&mut self, text: String) {
        self.cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn clipboard(&mut self) -> Option<String> {
        self.cx.read_from_clipboard().and_then(|item| item.text())
    }
}

impl DocumentEditor {
    /// Whether Vim's keys apply here: the setting is on, and this is a
    /// note page with a caret to move, not a note space, a PDF, draw mode,
    /// an earlier version, or a card's face.
    fn vim_here(&self, cx: &App) -> bool {
        super::vim_on(cx)
            && self.canvas.is_none()
            && !self.pdf
            && self.draw.is_none()
            && !self.in_history
            && self.selection.is_some()
            && self.loaded(cx)
            && !self.caret_on_face(cx)
    }

    /// Whether Normal or Visual holds typed text back.
    pub(super) fn vim_holds_text(&self, cx: &App) -> bool {
        self.vim_here(cx) && self.vim.mode != Mode::Insert
    }

    /// Whether the caret shows as Vim's block.
    pub(super) fn vim_block_caret(&self, cx: &App) -> bool {
        self.vim_holds_text(cx)
    }

    /// The character after a keystroke Vim took, which the platform then
    /// sends as typed text. `None` for anything else.
    pub(super) fn vim_swallows(&mut self, text: &str) -> bool {
        match self.vim_swallow.take() {
            Some(kept) => kept == text,
            None => false,
        }
    }

    /// Reads a keystroke as Vim, before the app's keys see it. True when
    /// Vim took it.
    pub(super) fn vim_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.vim_swallow = None;
        if !self.vim_here(cx) || !self.focus.is_focused(window) {
            return false;
        }
        // A popup over the page, or an IME composition, keeps its keys.
        let popup = self.note_pick.is_some()
            || self.link_edit.is_some()
            || self.alt_edit.is_some()
            || self.card_pick.is_some()
            || self.link_form.is_some()
            || self.layer_menu.is_some()
            || self.marked.is_some();
        if popup {
            return false;
        }
        let Some(key) = key_of(keystroke) else {
            return false;
        };
        let mut vim = std::mem::take(&mut self.vim);
        let took = {
            let mut host = EditorHost {
                editor: self,
                window,
                cx,
            };
            vim.key(key, &mut host)
        };
        self.vim = vim;
        if took {
            self.vim_swallow = keystroke.key_char.clone();
            cx.notify();
        }
        took
    }

    /// Leaving the page ends the undo step Insert holds open, so nothing
    /// typed elsewhere joins it.
    pub(super) fn vim_blur(&mut self, cx: &mut Context<Self>) {
        if self.vim.mode == Mode::Insert {
            let space = self.space;
            self.library
                .update(cx, |library, _| library.release_step(space));
        }
    }

    /// The mode and any keys of a command not yet whole, for the note's
    /// foot.
    pub(super) fn vim_label(&self, cx: &App) -> Option<SharedString> {
        if !super::vim_on(cx) || self.canvas.is_some() || self.pdf {
            return None;
        }
        let typed = self.vim.typed();
        Some(match typed.is_empty() {
            true => self.vim.mode.label().into(),
            false => format!("{}   {typed}", self.vim.mode.label()).into(),
        })
    }
}
