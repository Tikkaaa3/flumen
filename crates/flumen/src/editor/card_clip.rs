//! A card cut or copied inside Flumen pastes back as a card, with its
//! schedules and its suspension, on a note page or a note space, in this
//! note or another. The clipboard holds the card's text, so a paste in any
//! other app gets that, and a private mark that says the copy is ours.

use std::cell::{Cell, RefCell};

use flumen_model::{BlockId, BlockKind, CopiedBlocks, Selected, Selection};
use gpui::{ClipboardItem, Context, Window};

use super::DocumentEditor;
use super::pointer::Pointer;
use crate::clock::Clock;

const MARK: &str = "flumen-cards";

thread_local! {
    /// The last cards copied here, under the mark the clipboard holds.
    static COPIED: RefCell<Option<(String, CopiedBlocks)>> = const { RefCell::new(None) };
    static COPIES: Cell<u64> = const { Cell::new(0) };
}

impl DocumentEditor {
    /// What a copy takes as whole blocks: a picked card, or on a note page
    /// a selection of whole blocks that holds a card.
    fn copied_blocks(&self, cx: &Context<Self>) -> Option<(String, Vec<BlockId>)> {
        let doc = self.document(cx);
        if let Some(card) = self.picked_card(cx) {
            return Some((doc.block(card)?.text().to_owned(), vec![card]));
        }
        if self.canvas.is_some() {
            return None;
        }
        let selection = self.selection.filter(|s| !s.is_caret())?;
        let range = doc.range(selection.anchor, selection.head)?;
        let (start, end) = (range.start(), range.end());
        let first = doc.index_of(start.block)?;
        let last = doc.index_of(end.block)?;
        let whole = start.offset == 0 && end.offset as usize == doc.get(last)?.text().len();
        let blocks: Vec<BlockId> = (first..=last)
            .filter_map(|ix| doc.get(ix).map(|block| block.id()))
            .collect();
        let has_card = blocks
            .iter()
            .any(|id| doc.block(*id).is_some_and(|b| b.kind() == BlockKind::Card));
        (whole && has_card).then(|| (doc.text_in(range), blocks))
    }

    /// `Ctrl+C` on cards: their text goes to the clipboard, and the cards
    /// whole stay here for a paste. False leaves the key to the rest.
    pub(super) fn copy_cards(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((text, blocks)) = self.copied_blocks(cx) else {
            return false;
        };
        let Some(copied) = self.library.read(cx).copy_blocks(self.space, &blocks) else {
            return false;
        };
        let n = COPIES.with(|copies| {
            copies.set(copies.get() + 1);
            copies.get()
        });
        let mark = format!("{MARK}:{}:{n}", std::process::id());
        COPIED.with(|slot| *slot.borrow_mut() = Some((mark.clone(), copied)));
        crate::replay::write_clipboard(ClipboardItem::new_string_with_metadata(text, mark), cx);
        true
    }

    /// `Ctrl+X` on a picked card: it goes to the clipboard as a copy does,
    /// and leaves the note as one undo step. A selection of whole blocks
    /// cuts as text does, after its copy has kept the cards.
    pub(super) fn cut_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(card) = self.picked_card(cx) else {
            return false;
        };
        if !self.copy_cards(cx) {
            return false;
        }
        // On a note space a card alone in its box goes with its box, as
        // `Delete` on the box does, whether the box or the card's face is
        // picked.
        if self.canvas.is_some() {
            let doc = self.document(cx);
            let lone_box = doc
                .block(card)
                .and_then(|block| block.textbox())
                .filter(|textbox| doc.box_blocks(*textbox).is_some_and(|run| run.len() == 1));
            if let Some(textbox) = lone_box {
                if self.selection.is_some() {
                    self.land_canvas(
                        Selected::Objects {
                            boxes: [textbox].into(),
                            strokes: Default::default(),
                            shapes: Default::default(),
                            lines: Default::default(),
                        },
                        cx,
                    );
                }
                return self.delete_picked(window, cx);
            }
        }
        self.begin_input();
        let (space, now) = (self.space, Clock::now(cx));
        let selected = self
            .library
            .update(cx, |library, _| library.remove_block(space, card, now));
        self.land(selected, window, cx)
    }

    /// `Ctrl+V` while the clipboard holds cards copied here: on a note page
    /// they land as blocks of their own at the caret, on a note space as a
    /// new box, picked. False leaves the key to the rest.
    pub(super) fn paste_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(item) = crate::replay::read_clipboard(cx) else {
            return false;
        };
        let Some(mark) = item.metadata().filter(|mark| mark.starts_with(MARK)) else {
            return false;
        };
        let Some(copied) = COPIED.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|(kept, _)| kept == mark)
                .map(|(_, copied)| copied.clone())
        }) else {
            return false;
        };
        self.begin_input();
        let (space, now) = (self.space, Clock::now(cx));
        if self.canvas.is_some() {
            let origin = match self.canvas.as_ref().map(|canvas| &canvas.pointer) {
                Some(Pointer::Pending { at }) => at.coords(),
                _ => self.view.to_page(self.view.viewport().center()).coords(),
            };
            let pasted = self.library.update(cx, |library, _| {
                library.paste_blocks_box(space, origin, &copied, now)
            });
            let selected = pasted.map(|id| Selected::Objects {
                boxes: [id].into(),
                strokes: Default::default(),
                shapes: Default::default(),
                lines: Default::default(),
            });
            self.land(selected, window, cx);
            return true;
        }
        // A selection goes first, as a paste over it replaces it.
        if self.selection.is_some_and(|s| !s.is_caret()) {
            self.delete(super::Dir::Back, super::Unit::Grapheme, window, cx);
        }
        let Some(head) = self.selection.map(|s| s.head) else {
            return true;
        };
        let pasted = self.library.update(cx, |library, _| {
            library.paste_blocks(space, head, &copied, now)
        });
        let selected = pasted.map(|caret| Selected::Text(Selection::caret(caret)));
        self.land(selected, window, cx);
        true
    }
}
