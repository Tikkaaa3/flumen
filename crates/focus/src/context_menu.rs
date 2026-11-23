//! The one right-click menu: a column of rows at the pointer, each with
//! its words, its keys on the right, and what it does. A note page, a note
//! space, and a PDF all build theirs from this, so every right-click menu
//! looks and closes the same way.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Pixels, Point, Role, SharedString, Window, anchored, deferred, div,
    prelude::*, px,
};

use crate::keys;
use crate::replay::probe;
use crate::theme::Theme;

type Act<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

/// One row of a menu.
pub struct MenuRow<V> {
    id: &'static str,
    label: &'static str,
    keys: Option<&'static str>,
    enabled: bool,
    /// A thin line above it, which starts a new group of rows.
    rule: bool,
    act: Act<V>,
}

impl<V: 'static> MenuRow<V> {
    /// A row whose click closes the menu and then calls `act`. `id` is its
    /// element id and its probe.
    pub fn new(
        id: &'static str,
        label: &'static str,
        act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        MenuRow {
            id,
            label,
            keys: None,
            enabled: true,
            rule: false,
            act: Rc::new(act),
        }
    }

    /// The keys that do the same, shown on the right.
    pub fn keys(mut self, keys: &'static str) -> Self {
        self.keys = Some(keys);
        self
    }

    /// A row that can't act now shows muted and takes no click.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Starts a new group with a line above the row.
    pub fn rule(mut self) -> Self {
        self.rule = true;
        self
    }
}

/// The menu at `at`, kept inside the window. A press outside it, or a
/// click on a row, calls `close` first. `id` names the menu's element and
/// probe, and `label` is what a screen reader calls it.
pub fn menu<V: 'static>(
    id: &'static str,
    label: &'static str,
    at: Point<Pixels>,
    rows: Vec<MenuRow<V>>,
    theme: &Theme,
    close: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> AnyElement {
    let (hover, muted, faint, border) = (theme.hover, theme.muted, theme.faint, theme.border);
    let rows = rows.into_iter().enumerate().map(|(k, row)| {
        let MenuRow {
            id,
            label,
            keys: hint,
            enabled,
            rule,
            act,
        } = row;
        let line = keys::tab_stop(div().id(id), Role::MenuItem, label, theme)
            .relative()
            .flex()
            .justify_between()
            .gap(px(24.))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(4.))
            .text_size(px(13.))
            .child(label)
            .children(hint.map(|hint| div().text_color(muted).child(hint)))
            .child(probe(id, 0));
        let line = if enabled {
            line.hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |view, _, window, cx| {
                    close(view, cx);
                    act(view, window, cx);
                    cx.notify();
                }))
        } else {
            line.text_color(faint)
        };
        div()
            .when(rule && k > 0, |group| {
                group.child(div().h(px(1.)).my(px(4.)).mx(px(6.)).bg(border))
            })
            .child(line)
    });
    let body = crate::motion::popover_enter(
        div()
            .id(SharedString::from(id))
            .role(Role::Menu)
            .aria_label(label)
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
            .on_mouse_down_out(cx.listener(move |view, _, _, cx| {
                close(view, cx);
                cx.notify();
            }))
            .child(probe(id, 0))
            .children(rows),
        "context-menu-enter",
        -4.,
    );
    deferred(
        anchored()
            .position(at)
            .snap_to_window_with_margin(px(8.))
            .child(body),
    )
    .into_any_element()
}
