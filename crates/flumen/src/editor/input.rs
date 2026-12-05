//! The platform text input handler. The IME sees one UTF-16 string: the
//! whole document on Pages, and the caret's text box on a canvas, so a
//! composition can't reach another box. Every offset goes through
//! `ime_offset` and `ime_point`. A pending click on a canvas is an empty
//! string with the caret at 0, and the first text typed or composed there
//! starts a box.

use std::ops::Range;

use flumen_model::{Edit, InsertBy, Point as Caret, Selection};
use gpui::{App, Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};

use super::DocumentEditor;
use super::layout::Affinity;
use super::surface::Spot;
use crate::report::ImeState;

impl DocumentEditor {
    /// A press during a composition ends it where it is and does nothing
    /// else, so the next press acts. Moving the caret now would leave the
    /// composed text where it was and land the IME's next update, or its
    /// result, a second time at the new caret, because GPUI can't tell the
    /// IME the caret moved. True when it held this press.
    pub(super) fn composition_holds_press(&mut self, cx: &mut Context<Self>) -> bool {
        if self.marked.is_none() {
            return false;
        }
        self.ending.ask();
        cx.notify();
        true
    }

    /// Runs `then` once no composition is open, asking an open one to end
    /// first, so text the IME still holds can't land around what `then`
    /// adds, such as images.
    pub(super) fn after_composition(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.marked.is_none() {
            return then(self, window, cx);
        }
        self.ending.ask();
        cx.notify();
        cx.spawn_in(window, async move |editor, cx| {
            // A note that isn't drawn, as in a hidden tab, never paints the
            // frame that ends it; after this long the composition counts as
            // ended where it is.
            let mut tries = 0;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(30))
                    .await;
                tries += 1;
                let Ok(open) = editor.update(cx, |editor, cx| {
                    if tries >= 100 {
                        editor.marked = None;
                        editor.ending.done();
                    }
                    if editor.marked.is_some() {
                        editor.ending.ask();
                        cx.notify();
                    }
                    editor.marked.is_some()
                }) else {
                    return;
                };
                if !open {
                    break;
                }
            }
            let _ = editor.update_in(cx, |editor, window, cx| then(editor, window, cx));
        })
        .detach();
    }

    /// Where the IME's string starts in the document's UTF-16 string, and
    /// its length. `None` without a caret.
    fn ime_span(&self, cx: &App) -> Option<(usize, usize)> {
        let (start, end) = self.scope_ends(cx)?;
        let doc = self.document(cx);
        let base = doc.to_utf16(start);
        Some((base, doc.to_utf16(end) - base))
    }

    /// The point at an offset in the IME's string, clamped to its end.
    fn ime_point(&self, offset: usize, cx: &App) -> Option<Caret> {
        let (base, len) = self.ime_span(cx)?;
        self.document(cx).from_utf16(base + offset.min(len))
    }

    /// A point's offset in the IME's string, clamped to it.
    fn ime_offset(&self, point: Caret, cx: &App) -> usize {
        let (base, len) = self.ime_span(cx).unwrap_or_default();
        self.document(cx)
            .to_utf16(point)
            .saturating_sub(base)
            .min(len)
    }

    /// What the IME sees, for `--report-canvas`: its string's length, the
    /// selected range, and the composition, as `selected_text_range` and
    /// `marked_text_range` answer.
    pub(super) fn ime_state(&self, cx: &App) -> ImeState {
        let len = self.ime_span(cx).map_or(0, |(_, len)| len);
        let selected = match (self.pending(), self.selection) {
            (Some(_), _) => Some(0..0),
            (None, Some(selection)) => {
                let (anchor, head) = (
                    self.ime_offset(selection.anchor, cx),
                    self.ime_offset(selection.head, cx),
                );
                Some(anchor.min(head)..anchor.max(head))
            }
            (None, None) => None,
        };
        let marked = self
            .marked
            .map(|(start, end)| self.ime_offset(start, cx)..self.ime_offset(end, cx));
        ImeState {
            len,
            selected,
            marked,
        }
    }

    /// What typed or composed text replaces: the range the IME named, else
    /// the composition, else the selection.
    fn target(&self, range: Option<Range<usize>>, cx: &Context<Self>) -> Option<(Caret, Caret)> {
        Some(match (range, self.marked) {
            (Some(range), _) => (
                self.ime_point(range.start, cx)?,
                self.ime_point(range.end, cx)?,
            ),
            (None, Some(marked)) => marked,
            (None, None) => {
                let selection = self.selection?;
                (selection.anchor, selection.head)
            }
        })
    }
}

impl EntityInputHandler for DocumentEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if !self.loaded(cx) {
            return None;
        }
        let (start, end) = (
            self.ime_point(range.start, cx)?,
            self.ime_point(range.end, cx)?,
        );
        let range = self.document(cx).range(start, end)?;
        *adjusted = Some(self.ime_offset(range.start(), cx)..self.ime_offset(range.end(), cx));
        Some(self.document(cx).ime_text_in(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if !self.loaded(cx) {
            return None;
        }
        if self.pending().is_some() {
            return Some(UTF16Selection {
                range: 0..0,
                reversed: false,
            });
        }
        let selection = self.selection?;
        let anchor = self.ime_offset(selection.anchor, cx);
        let head = self.ime_offset(selection.head, cx);
        Some(UTF16Selection {
            range: anchor.min(head)..anchor.max(head),
            reversed: head < anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        if !self.loaded(cx) {
            return None;
        }
        let (start, end) = self.marked?;
        Some(self.ime_offset(start, cx)..self.ime_offset(end, cx))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The composition stays as it stands: that is its end, so a note
        // Connect copies takes it plain, as a commit does. Plain text is
        // left alone.
        if let Some((start, end)) = self.marked
            && let Some(range) = self.document(cx).range(start, end)
        {
            let text = self.document(cx).ime_text_in(range);
            if flumen_model::plain::first_unplain(&text).is_some() {
                self.marked = None;
                self.insert((start, end), &text, InsertBy::CompositionEnd, window, cx);
            }
        }
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Letters pick tools while the draw row is open, and text waits.
        // A composition's result that arrives then ends it as it stands.
        if self.draw.is_some() || !self.loaded(cx) {
            self.end_composition(cx);
            return;
        }
        // The character of a key Vim took, and in Normal and Visual every
        // character, is no text.
        if (range.is_none() && self.vim_swallows(text)) || self.vim_holds_text(cx) {
            return;
        }
        self.begin_input();
        if self.start_box(text, InsertBy::Typing, window, cx) {
            return;
        }
        let by = if self.marked.is_some() {
            InsertBy::CompositionEnd
        } else {
            InsertBy::Typing
        };
        let Some(target) = self.target(range, cx) else {
            return;
        };
        self.marked = None;
        if !self.insert(target, text, by, window, cx) || by != InsertBy::Typing {
            return;
        }
        if text.ends_with('[') {
            self.open_note_pick(cx);
        }
        self.after_closing_pair(text, cx);
    }

    /// Vim's Normal, Visual, and Replace read keys, not text, so the IME
    /// stays off there: with a Japanese IME on, a letter would otherwise
    /// start a composition instead of reaching Vim as a key. A press during
    /// a composition turns text off for one frame, which ends it.
    fn accepts_text_input(&self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        !self.vim_holds_text(cx) && self.ending.takes_text()
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.draw.is_some() || !self.loaded(cx) || self.vim_holds_text(cx) {
            return;
        }
        self.begin_input();
        let start = if self.pending().is_some() {
            if !self.start_box(text, InsertBy::Composition, window, cx) {
                return;
            }
            let Some((start, _)) = self.scope_ends(cx) else {
                return;
            };
            start
        } else {
            let Some(target) = self.target(range, cx) else {
                return;
            };
            let by = if self.marked.is_some() {
                InsertBy::CompositionUpdate
            } else {
                InsertBy::Composition
            };
            self.marked = None;
            if !self.insert(target, text, by, window, cx) {
                return;
            }
            // The model decides where the text lands, on a picked image a
            // paragraph after it, and returns the caret at its end.
            let Some(end) = self.selection.map(|selection| selection.head) else {
                return;
            };
            let doc = self.document(cx);
            let landed = doc
                .to_utf16(end)
                .saturating_sub(Edit::placed_utf16_len(text));
            let Some(start) = doc.from_utf16(landed) else {
                return;
            };
            start
        };
        // The model may have split the text into blocks or dropped control
        // characters, so the composition ends at the caret it returned.
        let Some(end) = self.selection.map(|selection| selection.head) else {
            return;
        };
        let base = self.ime_offset(start, cx);
        let selection = selected
            .and_then(|selected| {
                Some(Selection {
                    anchor: self.ime_point(base + selected.start, cx)?,
                    head: self.ime_point(base + selected.end, cx)?,
                })
            })
            .unwrap_or(Selection::caret(end));
        let shown = super::motion::shown_selection(self.document(cx), selection);
        self.selection = Some(self.past_title(shown, cx));
        self.marked = (start != end).then_some((start, end));
        cx.notify();
    }

    /// Exact bounds from the current document. `fresh_frame` reshapes the
    /// caret's block first when an edit made its layout stale, so the
    /// candidate window lands on the right row.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if !self.loaded(cx) {
            return None;
        }
        if let Some(row) = self.pending_row() {
            return Some(self.view.to_screen(row));
        }
        let frame = self.fresh_frame(window, cx);
        let spot = |utf16: usize| {
            let at = self.ime_point(utf16, cx)?;
            Some(Spot {
                block: frame.index_of(at.block)?,
                offset: at.offset,
            })
        };
        let rect = frame.range_bounds(spot(range.start)?, spot(range.end))?;
        Some(self.view.to_screen(rect))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if !self.loaded(cx) {
            return None;
        }
        let frame = self.fresh_frame(window, cx);
        let (spot, _) = frame.hit(self.view.to_page(point))?;
        if !self.scope(cx)?.contains(&spot.block) {
            return None;
        }
        let at = Caret {
            block: frame.id(spot.block),
            offset: spot.offset,
        };
        Some(self.ime_offset(at, cx))
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.loaded(cx) {
            return;
        }
        let (Some(anchor), Some(head)) = (
            self.ime_point(range.start, cx),
            self.ime_point(range.end, cx),
        ) else {
            return;
        };
        self.selection = Some(self.past_title(Selection { anchor, head }, cx));
        self.affinity = Affinity::Downstream;
        self.goal_x = None;
        self.typing_marks = None;
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        if !self.loaded(cx) {
            return None;
        }
        Some(self.ime_span(cx).map_or(0, |(_, len)| len))
    }
}
