//! Vim mode: with the setting on, note pages and their code blocks
//! take Vim's keys. Normal, Insert, Visual, and Visual block; motions,
//! operators, counts, text objects, `.`, registers, macros, marks, `/` and
//! `?` with patterns, and a small `:` command line. Titles, search, rename
//! fields, and note spaces keep normal typing. The app's own `Ctrl`
//! shortcuts work in every mode but `Ctrl+D`, `Ctrl+U`, `Ctrl+F`,
//! `Ctrl+B`, and `Ctrl+V` in Normal and Visual, and `Ctrl+W` in Insert,
//! which are Vim's.

mod engine;
mod ex;
mod flat;
mod motions;
#[cfg(test)]
mod tests;

use std::ops::Range;

use flumen_model::{Document, Selection};
use gpui::{App, ClipboardItem, Context, EntityInputHandler, Keystroke, SharedString, Window};

use engine::Host;
pub use engine::{Key, Mode, Vim};

use super::DocumentEditor;
use super::layout::Affinity;
use super::motion::Dir;

/// The key Vim reads from a keystroke, or `None` for one that stays the
/// app's: anything with `Ctrl`, `Alt`, or the Windows key but `Ctrl` and
/// one of `R D U F B V W` (`AltGr` letters, and a Mac's Option ones, are
/// typed text), and keys that type nothing.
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
        "left" if plain => return Some(Key::Left),
        "right" if plain => return Some(Key::Right),
        "up" if plain => return Some(Key::Up),
        "down" if plain => return Some(Key::Down),
        "tab" if plain => return Some(Key::Tab),
        "tab" if m.shift && !m.control && !m.alt => return Some(Key::ShiftTab),
        _ => {}
    }
    if m.control && !m.alt && !m.shift {
        let ctrl = match keystroke.key.as_str() {
            "r" => Some(Key::CtrlR),
            "d" => Some(Key::CtrlD),
            "u" => Some(Key::CtrlU),
            "f" => Some(Key::CtrlF),
            "b" => Some(Key::CtrlB),
            "v" => Some(Key::CtrlV),
            "w" => Some(Key::CtrlW),
            _ => None,
        };
        if ctrl.is_some() {
            return ctrl;
        }
    }
    if !crate::platform::types_text(&m) {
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
        page_blocks(self.editor, self.cx)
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

    fn undo(&mut self, held: bool) -> bool {
        self.editor.history_step(false, held, self.window, self.cx)
    }

    fn redo(&mut self, held: bool) -> bool {
        self.editor.history_step(true, held, self.window, self.cx)
    }

    fn rows(&mut self, dir: Dir, count: usize) -> usize {
        let mut moved = 0;
        while moved < count {
            let before = self.editor.selection.map(|selection| selection.head);
            let went = self
                .editor
                .vertical_by(dir, true, false, self.window, self.cx);
            // A move that left the head where it was is no move, so a
            // count can't spin on an edge.
            if !went || self.editor.selection.map(|selection| selection.head) == before {
                break;
            }
            moved += 1;
        }
        if let Some(selection) = self.editor.selection {
            self.editor.selection = Some(Selection::caret(selection.head));
        }
        moved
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
        crate::replay::write_clipboard(ClipboardItem::new_string(text), self.cx);
    }

    fn clipboard(&mut self) -> Option<String> {
        crate::replay::read_clipboard(self.cx).and_then(|item| item.text())
    }

    fn pass(&mut self, key: Key) {
        // The editor's own Vim stands aside while this one runs; Insert
        // lets the text through.
        let held = std::mem::replace(&mut self.editor.vim.mode, Mode::Insert);
        let (window, cx) = (&mut *self.window, &mut *self.cx);
        match key {
            Key::Char(c) => {
                let mut buf = [0; 4];
                self.editor
                    .replace_text_in_range(None, c.encode_utf8(&mut buf), window, cx);
            }
            Key::Enter => self.editor.newline(&super::Newline, window, cx),
            Key::Backspace | Key::Delete => {
                let dir = match key {
                    Key::Backspace => Dir::Back,
                    _ => Dir::Forward,
                };
                if !self.editor.delete_table_pick(window, cx)
                    && !self.editor.delete_selected(window, cx)
                {
                    self.editor
                        .delete(dir, super::motion::Unit::Grapheme, window, cx);
                }
            }
            Key::CtrlV => self.editor.paste(&super::Paste, window, cx),
            Key::Left | Key::Right => {
                let dir = match key {
                    Key::Left => Dir::Back,
                    _ => Dir::Forward,
                };
                self.editor
                    .horizontal(dir, super::motion::Unit::Grapheme, false, window, cx);
            }
            Key::Up => self.editor.vertical(Dir::Back, false, window, cx),
            Key::Down => self.editor.vertical(Dir::Forward, false, window, cx),
            // Played keys never move the focus out of the note.
            Key::Tab => self.editor.indent_or_leave(false, false, window, cx),
            Key::ShiftTab => self.editor.indent_or_leave(true, false, window, cx),
            _ => {}
        }
        self.editor.vim.mode = held;
    }

    fn screen(&mut self) -> Option<(flumen_model::Point, flumen_model::Point)> {
        self.editor.screen_rows(self.window, self.cx)
    }

    fn page(&mut self, dir: Dir, half: bool) {
        let part = match half {
            true => 0.5,
            false => 1.,
        };
        self.editor.page_by(dir, part, false, self.window, self.cx);
        if let Some(selection) = self.editor.selection {
            self.editor.selection = Some(Selection::caret(selection.head));
        }
    }

    fn close(&mut self) {
        self.window
            .dispatch_action(Box::new(crate::tabs::CloseTab), self.cx);
    }

    fn spare_line(&mut self) -> bool {
        self.editor.spare_line_below(self.window, self.cx)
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

    /// Leaving the page ends the undo step Insert or Replace holds open,
    /// so nothing typed elsewhere joins it.
    pub(super) fn vim_blur(&mut self, cx: &mut Context<Self>) {
        self.vim_let_go(cx);
    }

    /// Ends the undo step Insert or Replace holds open, once: on blur, when
    /// the note's tab closes or its editor goes, and when Vim is turned
    /// off. A hold left open would join every later edit of the note into
    /// one undo step.
    pub(crate) fn vim_let_go(&mut self, cx: &mut App) {
        if self.vim.let_go() {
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
            true => self.vim.label().into(),
            false => format!("{}   {typed}", self.vim.label()).into(),
        })
    }

    /// A Visual block's lines besides its cursor's, which paint as
    /// selected.
    pub(super) fn vim_block_rows(
        &self,
        cx: &App,
    ) -> Vec<(flumen_model::Point, flumen_model::Point)> {
        if !self.vim_here(cx) {
            return vec![];
        }
        let host = ReadHost { editor: self, cx };
        self.vim.block_rows(&host)
    }
}

/// The editor as a host Vim only reads from, for painting.
struct ReadHost<'a> {
    editor: &'a DocumentEditor,
    cx: &'a App,
}

impl Host for ReadHost<'_> {
    fn doc(&self) -> &Document {
        self.editor.document(self.cx)
    }

    fn blocks(&self) -> Range<usize> {
        page_blocks(self.editor, self.cx)
    }

    fn selection(&self) -> Option<Selection> {
        self.editor.selection
    }

    fn set_selection(&mut self, _: Selection, _: bool) {}

    fn edit(&mut self, _: flumen_model::Edit) -> bool {
        false
    }

    fn undo(&mut self, _: bool) -> bool {
        false
    }

    fn redo(&mut self, _: bool) -> bool {
        false
    }

    fn rows(&mut self, _: Dir, _: usize) -> usize {
        0
    }

    fn hold(&mut self) {}

    fn release(&mut self) {}

    fn copy(&mut self, _: String) {}

    fn clipboard(&mut self) -> Option<String> {
        None
    }

    fn pass(&mut self, _: Key) {}

    fn screen(&mut self) -> Option<(flumen_model::Point, flumen_model::Point)> {
        None
    }

    fn page(&mut self, _: Dir, _: bool) {}

    fn close(&mut self) {}

    fn spare_line(&mut self) -> bool {
        false
    }
}

/// The blocks Vim's caret moves in: the page's, after a hidden title.
fn page_blocks(editor: &DocumentEditor, cx: &App) -> Range<usize> {
    let doc = editor.document(cx);
    let start = editor
        .title_block(cx)
        .and_then(|id| doc.index_of(id))
        .map_or(0, |ix| ix + 1);
    start..doc.iter().len()
}
