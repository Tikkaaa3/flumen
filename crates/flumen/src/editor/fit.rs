//! New text boxes wrap at their initial width. Fit to text explicitly
//! follows future edits. Older boxes use their measured width until resized.
//!
//! Boxes with a card, a code block, or an image keep their width: a card
//! and a code block are panels, and an image box is the image's width. A
//! box with a table widens as its columns want room, up to `TABLE_MOST`,
//! and never narrows by itself.
//!
//! A box's text is measured at its own text size, so a bigger size makes a
//! wider box, and with its rows on the left, so an alignment changes no
//! width.

use flumen_model::{Block, BlockKind, BoxId, TextBox, label_shape};
use gpui::{App, Context, Window, px};

use super::DocumentEditor;
use super::layout;
use super::pointer::Pointer;
use crate::clock::Clock;

/// Room past the widest line for the caret at its end, in canvas units.
const CARET_ROOM: f32 = 2.;
/// The narrowest a fitting box gets, with nothing typed in it yet.
const FIT_MIN: f32 = 8.;
/// How far a box's width may be from its text's and still fit it.
const SLACK: f32 = 0.5;
/// The widest a table makes its box, in canvas units; past it the table's
/// columns share the room and wrap.
const TABLE_MOST: f32 = 1200.;

/// Whether a block of `kind` lets its box fit its text. A card, a code
/// block, a callout, and a table are panels that keep their box's width.
pub(super) fn fits_kind(kind: BlockKind) -> bool {
    !matches!(
        kind,
        BlockKind::Card
            | BlockKind::Code(_)
            | BlockKind::Callout(_)
            | BlockKind::Table(_)
            | BlockKind::Image { .. }
    )
}

/// A new box's width with its frame, as the design's: 0.405 of the pane,
/// from 146 to 228 units, so it fits in a split pane.
pub(super) fn starting_width(pane: f32) -> f32 {
    (pane * 0.405).clamp(146., 228.)
}

fn fit_width(widest: f32) -> f32 {
    (widest + CARET_ROOM)
        .ceil()
        .clamp(FIT_MIN, TextBox::MAX_WIDTH)
}

/// The width a box of `current` units takes for a table `wants` units wide,
/// insets included: wider up to `TABLE_MOST`, or `None` to keep its width.
fn table_box_width(wants: f32, current: f32) -> Option<f32> {
    let width = wants.ceil().min(TABLE_MOST);
    (width > current + SLACK).then_some(width)
}

/// `table_box_width` after an edit that took a table from wanting `wanted`
/// units to `wants`: only a table that grows past both what it wanted and
/// its box widens it, so a box a handle made narrower stays narrow while
/// its table doesn't grow.
fn widened_box(wants: f32, wanted: f32, current: f32) -> Option<f32> {
    table_box_width(wants, current.max(wanted))
}

/// Whether an edit changed the table `before` was, its text or its kind,
/// which is all that may widen its box. A move between cells, as `Tab`'s,
/// changes neither.
fn table_edited(before: &Block, after: &Block) -> bool {
    after.kind().is_table() && (after.text() != before.text() || after.kind() != before.kind())
}

impl DocumentEditor {
    /// The table the caret is in, in the text box being written in, as it
    /// is before an edit, for `widen_for_table` to compare.
    pub(super) fn table_in_box(&self, cx: &App) -> Option<(BoxId, Block)> {
        let Some(&Pointer::Editing { textbox }) = self.canvas.as_ref().map(|c| &c.pointer) else {
            return None;
        };
        let head = self.selection?.head;
        let block = self.document(cx).block(head.block)?;
        (block.kind().is_table() && block.textbox() == Some(textbox))
            .then(|| (textbox, block.clone()))
    }

    /// After an edit to a table in a box, as a column added or a cell
    /// written wider: when the table now wants more room than it did
    /// before, the box widens to the table's columns' own width, up to
    /// `TABLE_MOST`, joining the edit, so one undo takes back both. A move
    /// between cells changes no text, so it never widens, never joins an
    /// undo step, and never takes back a width a handle gave the box.
    pub(super) fn widen_for_table(
        &mut self,
        (textbox, before): (BoxId, Block),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.document(cx);
        let Some(block) = doc
            .block(before.id())
            .filter(|block| table_edited(&before, block))
        else {
            return;
        };
        let Some(boxed) = doc.textbox(textbox) else {
            return;
        };
        let current = boxed.width();
        let room = super::surface::box_room(px(0.), boxed.text()).measuring(px(TABLE_MOST * 4.));
        let text_system = window.text_system();
        let wants = |block: &Block| {
            let layout = layout::shape_with(block, room, text_system);
            layout
                .table()
                .map(|table| f32::from(table.width() + layout.style.inset + layout.style.right))
        };
        let (Some(wants), Some(wanted)) = (wants(block), wants(&before)) else {
            return;
        };
        let Some(width) = widened_box(wants, wanted, current) else {
            return;
        };
        let (space, now) = (self.space, Clock::now(cx));
        if self
            .library
            .update(cx, |library, _| library.fit_box(space, textbox, width, now))
        {
            cx.notify();
        }
    }

    /// The box with the caret, when it fits its text as the frame last
    /// placed it: as wide as its widest line, no row wrapped, and holding
    /// only text that may fit. The frame's own width is compared, so a
    /// frame a keystroke behind still answers for the text it shows. A
    /// shape's label has its own fitting, which centres it.
    pub(super) fn fitting_box(&self, cx: &App) -> Option<BoxId> {
        let Some(&Pointer::Editing { textbox }) = self.canvas.as_ref().map(|c| &c.pointer) else {
            return None;
        };
        let doc = self.document(cx);
        if label_shape(doc, textbox).is_some() {
            return None;
        }
        if let Some(fixed) = doc.textbox(textbox)?.fixed_width() {
            return (!fixed).then_some(textbox);
        }
        let width = doc.textbox(textbox).map(TextBox::width);
        if let Some((fitted, at)) = self.fitted
            && fitted == textbox
            && width == Some(at)
        {
            return Some(textbox);
        }
        self.fits_text(textbox, cx).then_some(textbox)
    }

    /// Whether `textbox` is as wide as its widest line with no row wrapped,
    /// and holds only text that may fit, as the frame last placed it.
    pub(super) fn fits_text(&self, textbox: BoxId, cx: &App) -> bool {
        let doc = self.document(cx);
        if let Some(fixed) = doc.textbox(textbox).and_then(TextBox::fixed_width) {
            return !fixed;
        }
        let Some(frame) = self.frame.as_ref() else {
            return false;
        };
        let Some(column) = frame.boxes().iter().find(|column| column.id == textbox) else {
            return false;
        };
        let mut widest = 0f32;
        for ix in column.blocks.clone() {
            let Some(block) = doc.block(frame.id(ix)) else {
                return false;
            };
            if !fits_kind(block.kind()) {
                return false;
            }
            let Some(layout) = frame.layout(ix) else {
                return false;
            };
            // A row past the block's own lines wrapped.
            if layout.rows().len() != block.text().split('\n').count() {
                return false;
            }
            let style = &layout.style;
            for row in 0..layout.rows().len() {
                widest = widest.max(f32::from(
                    layout.text_width(row) + style.inset + style.right,
                ));
            }
        }
        let width = f32::from(column.bounds.size.width);
        (fit_width(widest) - width).abs() <= SLACK
    }

    /// Gives `textbox` the width its text needs now, joining the edit just
    /// made, so one undo takes back both.
    pub(super) fn fit_box(&mut self, textbox: BoxId, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_text_width(textbox, false, window, cx);
    }

    /// Fit to text, as a switch: on, the box follows its text's width, and
    /// the width it had is kept; off, it goes back to that width, fixed, as
    /// a drag of its corner leaves it. Each is one undo step.
    /// Puts `boxes` back to a new box's width, as the design's Default box
    /// does, their text deciding their height.
    pub(super) fn default_box_width(
        &mut self,
        boxes: &[BoxId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = f32::from(self.view.viewport().size.width);
        self.begin_input();
        for &id in boxes {
            let [pad, _] = self.document(cx).box_pad(id);
            self.unfit.remove(&id);
            self.commit(
                self.canvas_selected(),
                flumen_model::Edit::ResizeBox {
                    id,
                    width: starting_width(pane) - pad * 2.,
                    height: Some(None),
                },
                window,
                cx,
            );
        }
        self.fitted = None;
    }

    pub(super) fn toggle_fit(
        &mut self,
        textbox: BoxId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.document(cx).textbox(textbox).map(TextBox::width) else {
            return;
        };
        if !self.fits_text(textbox, cx) {
            self.unfit.insert(textbox, current);
            self.apply_text_width(textbox, true, window, cx);
            return;
        }
        let width = self.unfit.remove(&textbox).unwrap_or(current);
        self.begin_input();
        self.commit(
            self.canvas_selected(),
            flumen_model::Edit::ResizeBox {
                id: textbox,
                width,
                height: None,
            },
            window,
            cx,
        );
        self.fitted = None;
    }

    pub(super) fn apply_text_width(
        &mut self,
        textbox: BoxId,
        explicit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.document(cx);
        let Some(current) = doc.textbox(textbox).map(TextBox::width) else {
            return;
        };
        let room = doc.textbox(textbox).map_or_else(
            || super::surface::box_room(px(0.), Default::default()),
            |textbox| super::surface::box_room(px(0.), textbox.text()),
        );
        let room = room.measuring(px(TextBox::MAX_WIDTH * 2.));
        let Some(blocks) = doc.box_blocks(textbox) else {
            return;
        };
        let text = window.text_system();
        let mut widest = 0f32;
        let mut panel = false;
        for ix in blocks {
            let Some(block) = doc.get(ix) else {
                return;
            };
            if !fits_kind(block.kind()) {
                panel = true;
                break;
            }
            // The title's bold and the body's smaller text measure as
            // they show.
            let lead =
                super::surface::block_room(doc, block).map_or_else(Default::default, |r| r.lead);
            let layout = layout::shape_with(block, room.with_lead(lead), text);
            let style = &layout.style;
            for row in 0..layout.rows().len() {
                widest = widest.max(f32::from(
                    layout.text_width(row) + style.inset + style.right,
                ));
            }
        }
        // A box that fit its text and has just become a card or a code
        // block, as typing `?? ` or three backticks makes one, takes a new
        // panel's width, and keeps it from then on.
        let width = match panel {
            true if current < TextBox::NEW_WIDTH => TextBox::NEW_WIDTH,
            true => return,
            false => fit_width(widest),
        };
        if explicit {
            if !panel && label_shape(doc, textbox).is_none() {
                self.begin_input();
                self.commit(
                    self.canvas_selected(),
                    flumen_model::Edit::FitTextBox { id: textbox, width },
                    window,
                    cx,
                );
                self.fitted = None;
            }
            return;
        }
        if (width - current).abs() <= SLACK {
            self.fitted = Some((textbox, current));
            return;
        }
        let (space, now) = (self.space, Clock::now(cx));
        let fitted = self
            .library
            .update(cx, |library, _| library.fit_box(space, textbox, width, now));
        if fitted {
            // The model keeps the width as it was given, so it compares
            // equal on the next keystroke.
            let now_width = self.document(cx).textbox(textbox).map(TextBox::width);
            self.fitted = now_width.map(|width| (textbox, width));
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_box_width_uses_the_initial_pane_only() {
        assert_eq!(starting_width(210.), 146.);
        assert_eq!(starting_width(500.), 202.5);
        assert_eq!(starting_width(900.), 228.);
    }

    #[test]
    fn a_fitting_box_is_its_widest_line_and_room_for_the_caret() {
        assert_eq!(fit_width(100.2), 103.);
        assert_eq!(fit_width(0.), FIT_MIN, "an empty box is narrow, not gone");
        assert_eq!(
            fit_width(5000.),
            TextBox::MAX_WIDTH,
            "past the widest, it wraps"
        );
    }

    #[test]
    fn a_table_widens_its_box_up_to_a_limit_and_never_narrows_it() {
        assert_eq!(table_box_width(400.2, 320.), Some(401.));
        assert_eq!(
            table_box_width(300., 320.),
            None,
            "a wider box keeps its width"
        );
        assert_eq!(table_box_width(320., 320.), None, "as wide as it wants");
        assert_eq!(table_box_width(5000., 320.), Some(TABLE_MOST));
        assert_eq!(
            table_box_width(5000., 1400.),
            None,
            "past the limit it stays"
        );
        // A box a handle made narrower than its table stays so until the
        // table grows.
        assert_eq!(
            widened_box(400., 400., 200.),
            None,
            "no growth, no widening"
        );
        assert_eq!(widened_box(420., 400., 200.), Some(420.), "it grew");
        assert_eq!(widened_box(450., 400., 500.), None, "the box has room");
    }

    #[test]
    fn a_move_between_cells_is_no_table_edit() {
        use flumen_model::{
            Edit, InsertBy, Layout, Library, MarkSet, Page, Point, Selection, Snapshot, TableOp,
            Timestamp, UiState,
        };
        let mut library = Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            Vec::<Vec<flumen_model::Change>>::new(),
            Timestamp::from_millis(0),
        );
        let space = library.create_space(Layout::Pages, Timestamp::from_millis(1));
        let block = |library: &Library<_>| library.shown(space).unwrap().get(0).unwrap().clone();
        let start = library.shown(space).unwrap().start().unwrap();
        let range = library.shown(space).unwrap().range(start, start).unwrap();
        let paste = Edit::Insert {
            range,
            text: "a\tb\nc\td".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        };
        library.edit(
            space,
            Selection::caret(start).into(),
            paste,
            Timestamp::from_millis(2),
        );
        let before = block(&library);
        assert!(before.kind().is_table());
        let at = Point {
            block: before.id(),
            offset: 0,
        };
        let next = Edit::Table {
            at,
            op: TableOp::Next,
        };
        library.edit(
            space,
            Selection::caret(at).into(),
            next,
            Timestamp::from_millis(3),
        );
        assert!(
            !table_edited(&before, &block(&library)),
            "Tab moves the caret and leaves the table as it was"
        );
        let range = library.shown(space).unwrap().range(at, at).unwrap();
        let typed = Edit::Insert {
            range,
            text: "x".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        };
        library.edit(
            space,
            Selection::caret(at).into(),
            typed,
            Timestamp::from_millis(4),
        );
        assert!(table_edited(&before, &block(&library)));
    }

    #[test]
    fn panels_and_images_keep_their_width() {
        assert!(fits_kind(BlockKind::Paragraph));
        assert!(fits_kind(BlockKind::Check { done: false }));
        assert!(!fits_kind(BlockKind::Card));
        assert!(!fits_kind(BlockKind::Code(flumen_model::CodeLang::Plain)));
    }
}
