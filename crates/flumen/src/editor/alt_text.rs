//! An image's alt text: the button in the bar above a picked Pages image,
//! or "Alt text..." in a note space image's right-click menu, and the field
//! they open, which on a note space floats over the image. `Enter` keeps
//! what the field says as one undo step, and `Esc` leaves the alt text as
//! it was.

use crate::i18n::{tr, tx};
use flumen_model::{BlockId, Edit, clean_alt};
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Pixels, Subscription, Window, div, prelude::*, px,
};

use super::DocumentEditor;
use super::connect::{BAR_GAP, text_button};
use super::surface::{Frame, PagePoint};
use crate::clock::Clock;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// The alt text being typed.
pub struct AltEdit {
    block: BlockId,
    field: Entity<TextField>,
    _events: [Subscription; 3],
    /// The alt text reaches the note when the field closes, so a Windows
    /// session end waits while it is open.
    _held: crate::platform::HeldInput,
}

impl DocumentEditor {
    /// The block of the image picked now: a Pages image under the caret, or
    /// the only block of the one image box picked on a canvas.
    pub(super) fn picked_image_block(&self, cx: &App) -> Option<BlockId> {
        let doc = self.document(cx);
        let block = match &self.canvas {
            Some(_) => {
                let id = self.lone_box()?;
                let run = doc.box_blocks(id)?;
                (run.len() == 1).then(|| doc.get(run.start))??
            }
            None => {
                let selection = self.selection.filter(|selection| selection.is_caret())?;
                doc.block(selection.head.block)?
            }
        };
        block.kind().is_image().then(|| block.id())
    }

    /// Whether alt text is being typed, when the keys belong to its field.
    pub(super) fn writing_alt(&self) -> bool {
        self.alt_edit.is_some()
    }

    /// Opens the field for `block`'s alt text.
    pub(super) fn open_alt(&mut self, block: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(alt) = self.document(cx).block(block).map(|b| b.alt().to_owned()) else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new(tx("Describe the image"), cx)
                .named(tx("Image alt text"))
                .compact();
            field.set_text(&alt, cx);
            field
        });
        let events = [
            cx.subscribe_in(&field, window, |editor, _, _: &Submitted, window, cx| {
                editor.close_alt(true, window, cx)
            }),
            cx.subscribe_in(&field, window, |editor, _, _: &Cancelled, window, cx| {
                editor.close_alt(false, window, cx)
            }),
            // Keys that moved on stay where they went, such as another field.
            cx.on_blur(&field.focus_handle(cx), window, |editor, _, cx| {
                editor.keep_alt(cx);
                cx.notify();
            }),
        ];
        window.focus(&field.focus_handle(cx), cx);
        self.alt_edit = Some(AltEdit {
            block,
            field,
            _events: events,
            _held: crate::platform::HeldInput::new(),
        });
        cx.notify();
    }

    /// Closes the field, keeping what it says when `keep`, and gives the keys
    /// back to the editor.
    pub(super) fn close_alt(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.alt_edit.take() else {
            return;
        };
        window.focus(&self.focus, cx);
        let alt = edit.field.read(cx).text().to_owned();
        if keep && self.alt_changes(edit.block, &alt, cx) {
            self.begin_input();
            let at = self.canvas_selected();
            let block = edit.block;
            self.commit(at, Edit::SetAlt { block, alt }, window, cx);
        }
        cx.notify();
    }

    /// Keeps what the field says and closes it, without moving the keys:
    /// they have left the field, or its note is closing.
    pub fn keep_alt(&mut self, cx: &mut App) {
        let Some(edit) = self.alt_edit.take() else {
            return;
        };
        let alt = edit.field.read(cx).text().to_owned();
        if !self.alt_changes(edit.block, &alt, cx) {
            return;
        }
        self.begin_input();
        let (space, block, now) = (self.space, edit.block, Clock::now(cx));
        let at = self.canvas_selected();
        self.library.update(cx, |library, _| {
            library.edit(space, at, Edit::SetAlt { block, alt }, now)
        });
    }

    fn alt_changes(&self, block: BlockId, alt: &str, cx: &App) -> bool {
        self.document(cx)
            .block(block)
            .is_some_and(|b| b.alt() != clean_alt(alt))
    }

    /// The alt text's button, or its field while it is typed, for the bar
    /// over a picked image.
    pub(super) fn alt_control(
        &self,
        block: BlockId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &self.alt_edit {
            Some(edit) if edit.block == block => div()
                .w(px(220.))
                .child(edit.field.clone())
                .into_any_element(),
            _ => {
                let has = self
                    .document(cx)
                    .block(block)
                    .is_some_and(|b| !b.alt().is_empty());
                let name = match has {
                    true => tr("Alt text"),
                    false => tr("Add alt text"),
                };
                text_button("image-alt", 0, name, tr("Alt text"), has, theme)
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |editor, _, window, cx| {
                            editor.open_alt(block, window, cx)
                        }),
                    )
                    .into_any_element()
            }
        }
    }

    /// The alt text's field over a note space's image while it is typed,
    /// centred above the image, or below it when there is no room above.
    pub(super) fn canvas_alt_field(
        &self,
        frame: &Frame,
        theme: &Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        let edit = self.alt_edit.as_ref()?;
        let textbox = self.document(cx).block(edit.block)?.textbox()?;
        let column = frame.boxes().iter().find(|column| column.id == textbox)?;
        let bounds = column.outline();
        let origin = self.view.viewport().origin;
        let spot = |x: Pixels, y: Pixels| {
            self.view
                .to_window(PagePoint::new(f32::from(x), f32::from(y)))
                - origin
        };
        let top = spot(bounds.left() + bounds.size.width / 2., bounds.top());
        let below = spot(bounds.left(), bounds.bottom()).y;
        let (width, height, gap) = (px(240.), px(32.), px(10.));
        let room = (self.view.viewport().size.width - width - px(8.)).max(px(8.));
        let left = (top.x - width / 2.).clamp(px(8.), room);
        let above = top.y - height - gap;
        let y = if above >= px(8.) { above } else { below + gap };
        Some(
            div()
                .id("image-alt-field")
                .absolute()
                .left(left)
                .top(y)
                .w(width)
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .shadow_sm()
                .occlude()
                .child(edit.field.clone())
                .child(crate::replay::probe("image-alt-field", 0))
                .into_any_element(),
        )
    }

    /// The bar above a picked Pages image, which holds its alt text.
    pub(super) fn page_image_bar(
        &self,
        frame: &Frame,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let block = self.picked_image_block(cx)?;
        let ix = frame.index_of(block)?;
        let bounds = frame.picked_image(super::surface::Spot {
            block: ix,
            offset: 0,
        })?;
        let [x, y] = bounds.origin().coords();
        let at = PagePoint::new(x + f32::from(bounds.width()) / 2., y);
        let row = [self.alt_control(block, theme, cx)].into_iter();
        Some(self.place_bar(at, BAR_GAP, tr("Image settings"), row, theme))
    }
}
