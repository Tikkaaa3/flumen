//! Text copied inside Flumen pastes back with what a plain copy loses: its
//! lines' kinds and list depths, its marks, and its links. The clipboard
//! holds the plain text, so another app gets that, and a private mark that
//! says the copy is ours, as `card_clip` does for cards.

use std::cell::{Cell, RefCell};

use flumen_model::{Edit, Fragment};
use gpui::{ClipboardItem, Context, Window};

use super::DocumentEditor;

const MARK: &str = "flumen-text";

thread_local! {
    /// The last rich text copied here, under the mark the clipboard holds.
    static COPIED: RefCell<Option<(String, Fragment)>> = const { RefCell::new(None) };
    static COPIES: Cell<u64> = const { Cell::new(0) };
}

impl DocumentEditor {
    /// `Ctrl+C` on a selection that holds more than plain text: the text
    /// goes to the clipboard and the lines stay here for a paste. False
    /// leaves the copy to the plain path.
    pub(super) fn copy_rich(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(selection) = self.selection.filter(|s| !s.is_caret()) else {
            return false;
        };
        let doc = self.document(cx);
        let Some(fragment) = doc
            .range(selection.anchor, selection.head)
            .and_then(|range| Fragment::of(doc, range))
            .filter(Fragment::is_rich)
        else {
            return false;
        };
        let n = COPIES.with(|copies| {
            copies.set(copies.get() + 1);
            copies.get()
        });
        let mark = format!("{MARK}:{}:{n}", std::process::id());
        let text = fragment.text();
        COPIED.with(|slot| *slot.borrow_mut() = Some((mark.clone(), fragment)));
        crate::replay::write_clipboard(ClipboardItem::new_string_with_metadata(text, mark), cx);
        true
    }

    /// `Ctrl+V` while the clipboard holds rich text copied here: it lands
    /// over the selection with its kinds, depths, marks, and links. False
    /// leaves the paste to the rest.
    pub(super) fn paste_rich(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mark) = item.metadata().filter(|mark| mark.starts_with(MARK)) else {
            return false;
        };
        let Some(fragment) = COPIED.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|(kept, _)| kept == mark)
                .map(|(_, fragment)| fragment.clone())
        }) else {
            return false;
        };
        if self.selection.is_none() || self.caret_on_face(cx) {
            return false;
        }
        self.apply(
            move |doc, at| {
                Some(Edit::PasteFragment {
                    range: doc.range(at.anchor, at.head)?,
                    fragment,
                })
            },
            window,
            cx,
        )
    }
}
