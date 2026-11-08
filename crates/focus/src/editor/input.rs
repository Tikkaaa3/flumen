//! The platform text input handler. The IME sees the whole document as one
//! UTF-16 string, and every offset goes through `Document::to_utf16` and
//! `Document::from_utf16`.

use std::ops::Range;

use focus_model::{InsertBy, Point as Caret, Selection};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, px, size};

use super::DocumentEditor;
use super::layout::Affinity;
use super::surface::Spot;

impl DocumentEditor {
    /// What typed or composed text replaces: the range the IME named, else
    /// the composition, else the selection.
    fn target(&self, range: Option<Range<usize>>, cx: &Context<Self>) -> (Caret, Caret) {
        let doc = self.document(cx);
        match (range, self.marked) {
            (Some(range), _) => (doc.from_utf16(range.start), doc.from_utf16(range.end)),
            (None, Some(marked)) => marked,
            (None, None) => (self.selection.anchor, self.selection.head),
        }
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
        let doc = self.document(cx);
        let range = doc.range(doc.from_utf16(range.start), doc.from_utf16(range.end))?;
        *adjusted = Some(doc.to_utf16(range.start())..doc.to_utf16(range.end()));
        Some(doc.text_in(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let doc = self.document(cx);
        let anchor = doc.to_utf16(self.selection.anchor);
        let head = doc.to_utf16(self.selection.head);
        Some(UTF16Selection {
            range: anchor.min(head)..anchor.max(head),
            reversed: head < anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        let (start, end) = self.marked?;
        let doc = self.document(cx);
        Some(doc.to_utf16(start)..doc.to_utf16(end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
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
        self.begin_input();
        let by = if self.marked.is_some() {
            InsertBy::Composition
        } else {
            InsertBy::Typing
        };
        let target = self.target(range, cx);
        self.marked = None;
        self.insert(target, text, by, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input();
        let target = self.target(range, cx);
        let Some(range) = self.document(cx).range(target.0, target.1) else {
            return;
        };
        // A delete keeps the first block's id and the offset where it
        // starts, so this stays where the composed text begins.
        let start = range.start();
        self.marked = None;
        if !self.insert(target, text, InsertBy::Composition, window, cx) {
            return;
        }
        // The model may have split the text into blocks or dropped control
        // characters, so the composition ends at the caret it returned.
        let end = self.selection.head;
        let doc = self.document(cx);
        let base = doc.to_utf16(start);
        self.selection = match selected {
            Some(selected) => Selection {
                anchor: doc.from_utf16(base + selected.start),
                head: doc.from_utf16(base + selected.end),
            },
            None => Selection::caret(end),
        };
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
        let frame = self.fresh_frame(window, cx);
        let doc = self.document(cx);
        let rect = |utf16: usize, affinity| {
            let at = doc.from_utf16(utf16);
            let spot = Spot {
                block: frame.index_of(at.block)?,
                offset: at.offset,
            };
            frame.caret_rect(spot, affinity)
        };
        let start = rect(range.start, Affinity::Downstream)?;
        let end = rect(range.end, Affinity::Upstream).unwrap_or(start);
        let left = start.origin.x.min(end.origin.x);
        let right = (start.origin.x.max(end.origin.x)).max(left + px(1.));
        let bottom = (start.origin.y + start.size.height).max(end.origin.y + end.size.height);
        Some(Bounds::new(
            self.origin + Point::new(left, start.origin.y),
            size(right - left, bottom - start.origin.y),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let frame = self.fresh_frame(window, cx);
        let (spot, _) = frame.hit(point - self.origin)?;
        let at = Caret {
            block: frame.blocks[spot.block].id,
            offset: spot.offset,
        };
        Some(self.document(cx).to_utf16(at))
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.document(cx);
        self.selection = Selection {
            anchor: doc.from_utf16(range.start),
            head: doc.from_utf16(range.end),
        };
        self.affinity = Affinity::Downstream;
        self.goal_x = None;
        self.typing_marks = None;
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        Some(self.document(cx).utf16_len())
    }
}
