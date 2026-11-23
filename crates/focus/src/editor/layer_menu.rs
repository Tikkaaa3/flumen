//! The layer menu a right press on a canvas opens: where what is picked
//! sits among the note's boxes and drawings, which share one paint order.

use focus_model::Reorder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, px,
};

use super::DocumentEditor;
use crate::keys;
use crate::replay::probe;
use crate::theme::Theme;

/// Each row of the menu: its probe, its words, its keys, and the move.
/// Stepping one place at a time stays on `Ctrl+]` and `Ctrl+[`.
const ROWS: [(&str, &str, &str, Reorder); 2] = [
    (
        "layer-front",
        "Bring to front",
        "Ctrl+Shift+]",
        Reorder::ToFront,
    ),
    (
        "layer-back",
        "Send to back",
        "Ctrl+Shift+[",
        Reorder::ToBack,
    ),
];

impl DocumentEditor {
    /// `Shift+F10` or the menu key on a canvas pick with no caret opens the
    /// layer menu beside the pick. False when there is nothing to stack.
    pub(super) fn open_layer_menu_by_keys(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.canvas.is_none() || self.selection.is_some() {
            return false;
        }
        let Some(picked) = self.pick_now() else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(bounds) = self.pick_bounds(&frame, &picked, [0., 0.], cx) else {
            return false;
        };
        let corner = self.view.to_screen(bounds);
        self.layer_menu = Some(gpui::point(corner.right(), corner.top()));
        cx.notify();
        true
    }

    /// The open layer menu, at the pointer that opened it, while there is
    /// still a pick for it to move.
    pub(super) fn layer_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.layer_menu?;
        self.pick_now()?;
        let hover = theme.hover;
        let muted = theme.muted;
        let rows = ROWS.map(|(id, label, keys_hint, dir)| {
            keys::tab_stop(div().id(id), Role::MenuItem, label, theme)
                .relative()
                .flex()
                .justify_between()
                .gap(px(24.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(4.))
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .child(label)
                .child(div().text_color(muted).child(keys_hint))
                .child(probe(id, 0))
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.layer_menu = None;
                    editor.reorder_pick(dir, window, cx);
                    cx.notify();
                }))
        });
        let body = crate::motion::popover_enter(
            div()
                .id("layer-menu")
                .role(Role::Menu)
                .aria_label("Layer")
                .key_context(keys::ITEMS)
                .occlude()
                .min_w(px(220.))
                .p(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .text_color(theme.text)
                .shadow_md()
                .on_mouse_down_out(cx.listener(|editor, _, _, cx| {
                    editor.layer_menu = None;
                    cx.notify();
                }))
                .children(rows),
            "layer-menu-enter",
            -4.,
        );
        Some(
            deferred(
                anchored()
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(body),
            )
            .into_any_element(),
        )
    }
}
