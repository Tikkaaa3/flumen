//! The note's centred dialogs, as the design opens them over the window:
//! **Tags** from a tag chip, the `+` and the menus; **Note details** from the head's `v`; and
//! **Manage tags** from the Tags dialog. Each closes on its `x`, a press on
//! the backdrop, or `Esc`.

use crate::i18n::tr;
use flumen_model::{Space, SpaceId};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};

use super::tags::{Carried, Control, Dismiss, Popover};
use super::{SpacesPage, display_title};
use crate::context_menu::{dialog, dialog_item};
use crate::editor::icons::menu as glyphs;
use crate::replay::probe;
use crate::theme::Theme;

impl SpacesPage {
    /// Whichever of the note's dialogs is open, centred over the window.
    pub fn note_dialogs(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = if let Some(space) = self.details.open.and_then(|id| self.space_of(id, cx)) {
            let body = self.details_dialog(&space, theme, window, cx);
            dialog(
                "note-details-dialog",
                "note-details-dialog",
                tr("Note details"),
                body,
                theme,
                window,
                cx,
                |page, window, cx| page.close_details(false, window, cx),
            )
        } else {
            match &self.popover {
                Some(Popover::Picker { picker, space, .. }) => {
                    let (picker, space) = (picker.clone(), *space);
                    let name = self
                        .space_of(space, cx)
                        .map_or(tr("Untitled").into(), |space| display_title(&space));
                    let typed = super::tags::typed_probe(&picker, cx);
                    let manage = dialog_item(
                        "tags-dialog-manage",
                        tr("Manage tags"),
                        Some(glyphs::TAG),
                        theme,
                    )
                    .child(probe("tags-dialog-manage", 0))
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.popover = Some(Popover::Manage);
                        page.manage_color = None;
                        let first = page.library.read(cx).tags().next().map(|tag| tag.id());
                        if let Some(first) = first {
                            page.controls
                                .focus(Control::ManageRename(first), window, cx);
                        }
                        cx.notify();
                    }));
                    let body = div()
                        .relative()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .child(picker)
                        .child(typed)
                        .child(div().h(px(1.)).my(px(10.)).bg(theme.border))
                        .child(manage);
                    dialog(
                        "tags-dialog",
                        "tags-dialog",
                        SharedString::from(trf!("Tags \u{b7} {name}", name = name)),
                        body,
                        theme,
                        window,
                        cx,
                        |page, window, cx| page.close_popover(false, window, cx),
                    )
                }
                // From the Tags dialog and the commands; the filter card draws
                // its own. A tag's field and its question stand in its row.
                Some(Popover::Manage | Popover::Rename { .. } | Popover::Delete(_))
                    if !self.filter_open =>
                {
                    let carried = Carried::count(self.library.read(cx));
                    let body = self.manage_menu(&carried, theme, cx);
                    dialog(
                        "manage-tags-dialog",
                        "manage-tags",
                        tr("Manage tags"),
                        body,
                        theme,
                        window,
                        cx,
                        |page, window, cx| page.close_popover(false, window, cx),
                    )
                }
                _ => return None,
            }
        };
        // `Esc` reaches the page from inside the dialog.
        Some(
            div()
                .key_context(super::tags::CONTROLS)
                .on_action(cx.listener(|page, _: &Dismiss, window, cx| page.dismiss(window, cx)))
                .child(shown)
                .into_any_element(),
        )
    }

    fn space_of(&self, id: SpaceId, cx: &gpui::App) -> Option<Space> {
        self.library.read(cx).space(id).cloned()
    }
}
