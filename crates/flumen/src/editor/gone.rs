//! What an editor shows once its note has left memory.
//!
//! A note leaves memory under its editor when it is removed for good: an
//! empty scratch note discarded, a note deleted from the Trash. The editor
//! may outlive it for a while: the frame on screen keeps its handlers until
//! the next frame, the platform keeps it as the text input handler, and an
//! editor still storing images stays until they land. Hiding the main
//! window to the tray once discarded an empty scratch note while its tab
//! and editor stayed, and **Open Flumen** then drew the editor and panicked.
//!
//! So an editor never panics for a missing note. A handler of the pointer or
//! the keys does nothing, and the drawing path lays out an empty note of the
//! same kind, which shows nothing.

use std::sync::LazyLock;

use flumen_model::{Document, Layout, SpaceId};

/// An empty note of `layout`'s kind, for an editor whose note left memory.
/// Edits made against it find no note in the library and change nothing.
pub fn document(layout: Layout) -> &'static Document {
    static PAGES: LazyLock<Document> = LazyLock::new(|| {
        Document::pages(SpaceId::INBOX, vec![], vec![])
            .expect("a Pages document with no blocks is valid")
    });
    static CANVAS: LazyLock<Document> = LazyLock::new(|| {
        Document::canvas(SpaceId::INBOX, None, vec![], vec![], vec![])
            .expect("a canvas with no boxes is valid")
    });
    static PDF: LazyLock<Document> = LazyLock::new(|| {
        Document::pdf(SpaceId::INBOX, None, vec![], vec![], vec![])
            .expect("a PDF note with no marks is valid")
    });
    match layout {
        Layout::Pages => &PAGES,
        Layout::Canvas => &CANVAS,
        Layout::Pdf => &PDF,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_has_an_empty_stand_in() {
        for layout in [Layout::Pages, Layout::Canvas, Layout::Pdf] {
            let doc = document(layout);
            assert_eq!(doc.layout(), layout);
            assert_eq!(doc.boxes().len(), 0);
            assert_eq!(doc.strokes().len(), 0);
            assert_eq!(doc.shapes().len(), 0);
            assert!(doc.iter().all(|(block, _)| !block.has_text()));
        }
        // Pages always has a paragraph for the caret, as a new note does.
        assert!(document(Layout::Pages).start().is_some());
    }
}
