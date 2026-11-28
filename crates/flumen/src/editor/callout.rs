//! Callouts in the editor: their colours and icons, the chevron that folds
//! a callout's body away and opens it, and what a screen reader reads.
//! The fold is part of the block, so a press is an undo step and is saved.

use flumen_model::{
    Block, BlockId, Callout, CalloutLook, Edit, Point as Caret, Selected, TagColor, callout_parts,
};
use gpui::{App, Bounds, Context, Hsla, Pixels, Window, point, px, size};

use super::DocumentEditor;
use super::icons::{self, Glyph};
use super::line_control::{Control, LineControl};
use super::surface::{Frame, Text};
use crate::theme::Theme;

/// The chevron, in screen pixels, so it reads the same at every zoom.
const CHEVRON: Pixels = px(20.);
/// From the chevron to its band's right edge.
const CHEVRON_INSET: Pixels = px(5.);
/// The icon before a title, in page units at the normal text size.
pub const ICON: Pixels = px(16.);
/// From the band's left edge to the icon.
pub const ICON_X: Pixels = px(13.);

/// The tag colour each look borrows: its band is the chip's calm fill and
/// its icon the chip's text, which keep 4.5:1 in both palettes.
fn tag(look: CalloutLook) -> TagColor {
    match look {
        CalloutLook::Note => TagColor::Blue,
        CalloutLook::Tip => TagColor::Green,
        CalloutLook::Warning => TagColor::Orange,
        CalloutLook::Danger => TagColor::Red,
        CalloutLook::Question => TagColor::Purple,
    }
}

/// A look's band and its icon's colour.
pub fn colors(look: CalloutLook, theme: &Theme) -> (Hsla, Hsla) {
    theme.tag(tag(look))
}


pub fn glyph(look: CalloutLook) -> Glyph {
    match look {
        CalloutLook::Note => icons::CALLOUT_NOTE,
        CalloutLook::Tip => icons::CALLOUT_TIP,
        CalloutLook::Warning => icons::CALLOUT_WARNING,
        CalloutLook::Danger => icons::CALLOUT_DANGER,
        CalloutLook::Question => icons::CALLOUT_QUESTION,
    }
}

/// What a screen reader reads for a callout: its look, whether it is
/// folded, its title, and an open one's body.
pub fn spoken(callout: Callout, text: &str) -> String {
    let (title, body) = callout_parts(text);
    let title = &text[title.start as usize..title.end as usize];
    let title = if title.trim().is_empty() {
        callout.default_title()
    } else {
        title.to_owned()
    };
    let look = callout.look.label();
    match (callout.folded, body) {
        (true, Some(_)) => format!("{look} callout, folded: {title}"),
        (_, Some(body)) => format!(
            "{look} callout: {title}\n{}",
            &text[body.start as usize..body.end as usize]
        ),
        (_, None) => format!("{look} callout: {title}"),
    }
}

impl DocumentEditor {
    /// The chevron at the right of each callout title in view: always on
    /// a folded one, so its hidden body shows it is there, and on an open
    /// one while the pointer is on it or the caret in it. None in draw
    /// mode or too far out to read.
    pub(super) fn fold_controls(&self, frame: &Frame, cx: &App) -> Vec<LineControl> {
        if self.draw.is_some() || (self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars)
        {
            return vec![];
        }
        let doc = self.document(cx);
        let caret = self.selection.map(|selection| selection.head.block);
        let pointer = self.pointer.map(|at| self.view.to_page(at));
        let mut controls = vec![];
        for (block, panel, row) in frame.callout_titles(&self.view) {
            let id = frame.id(block);
            let Some(callout) = doc.block(id).and_then(|b| b.kind().callout()) else {
                continue;
            };
            let pointed = pointer.is_some_and(|at| panel.contains(at));
            if !(callout.folded || pointed || caret == Some(id)) {
                continue;
            }
            let panel = self.view.to_screen(panel);
            let row = self.view.to_screen(row);
            let bounds = Bounds::new(
                point(
                    panel.right() - CHEVRON_INSET - CHEVRON,
                    row.center().y - CHEVRON / 2.,
                ),
                size(CHEVRON, CHEVRON),
            );
            controls.push(LineControl {
                block,
                id,
                kind: Control::Fold {
                    folded: callout.folded,
                },
                bounds,
                hovered: self.pointer.is_some_and(|at| bounds.contains(&at)),
                pinned: false,
            });
        }
        controls
    }

    /// The chevron, or `Shift+F10` on it: folds the callout or opens it, as
    /// one undo step.
    pub(super) fn toggle_fold(&mut self, block: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_input();
        let edit = Edit::ToggleFold { block };
        match self.selection {
            Some(_) => {
                self.apply(|_, _| Some(edit), window, cx);
            }
            None => {
                self.commit(Selected::Nothing, edit, window, cx);
            }
        }
        cx.notify();
    }

    /// Opens a folded callout when `at` is in the body it hides, so a find
    /// hit there shows. Whether it opened one.
    pub(super) fn open_fold_at(&mut self, at: Caret, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let hidden = self.document(cx).block(at.block).is_some_and(|block| hides(block, at.offset));
        if hidden {
            self.toggle_fold(at.block, window, cx);
        }
        hidden
    }
}

/// Whether `offset` is in the body a folded callout hides.
pub fn hides(block: &Block, offset: u32) -> bool {
    block.kind().callout().is_some_and(|callout| callout.folded)
        && offset > callout_parts(block.text()).0.end
}
