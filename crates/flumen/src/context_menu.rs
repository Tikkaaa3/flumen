//! The one right-click menu: a column of rows at the pointer, each with
//! its words, its keys on the right, and what it does. A note page, a note
//! space, and a PDF all build theirs from this, so every right-click menu
//! looks and closes the same way.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, Context, FocusHandle, Hsla, Pixels, Point, Role, SharedString, Toggled,
    Window, anchored, deferred, div, prelude::*, px,
};

use crate::key_sheet::{ActionFn, Place};
use crate::keys;
use crate::platform::{CAPTION_FONT, GLYPH_CHECK};
use crate::replay::probe;
use crate::theme::Theme;

type Act<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

/// A row's keys: written out, or read from the live keymap when the menu
/// shows, as the toolbar's tooltips and the shortcut sheet read theirs.
#[derive(Clone, Copy)]
enum Keys {
    Written(&'static str),
    Bound(ActionFn, Place),
}

/// One row of a menu.
pub struct MenuRow<V> {
    id: &'static str,
    label: &'static str,
    keys: Option<Keys>,
    enabled: bool,
    /// A thin line above it, which starts a new group of rows.
    rule: bool,
    act: Act<V>,
    /// Colour swatches in place of keys, each acting on its own.
    swatches: Vec<Swatch<V>>,
    /// An icon before the words.
    lead: Option<AnyElement>,
    /// One of a set of choices, and whether it is the one in use, which a
    /// check on the right shows.
    checked: Option<bool>,
    /// The row's own keys, so the menu can open with them on this row.
    focus: Option<FocusHandle>,
}

/// One colour of a row of swatches.
pub struct Swatch<V> {
    pub id: &'static str,
    /// What a screen reader and the tooltip call it.
    pub name: &'static str,
    /// `None` shows an empty ring, for no colour.
    pub color: Option<Hsla>,
    /// The colour in use, which shows a ring around it.
    pub on: bool,
    pub act: Act<V>,
}

impl<V: 'static> Swatch<V> {
    pub fn new(
        id: &'static str,
        name: &'static str,
        color: Option<Hsla>,
        on: bool,
        act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        Swatch {
            id,
            name,
            color,
            on,
            act: Rc::new(act),
        }
    }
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
            swatches: vec![],
            lead: None,
            checked: None,
            focus: None,
        }
    }

    /// An icon before the words.
    pub fn lead(mut self, icon: AnyElement) -> Self {
        self.lead = Some(icon);
        self
    }

    /// A row of a set of choices, checked when it is the one in use.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Gives the row `focus` as its keys, so the menu can open with them
    /// on it.
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// A row of colours: its words on the left and a click on a swatch
    /// picks that colour. The row itself does nothing.
    pub fn swatches(id: &'static str, label: &'static str, swatches: Vec<Swatch<V>>) -> Self {
        MenuRow {
            swatches,
            ..MenuRow::new(id, label, |_: &mut V, _, _| {})
        }
    }

    /// The keys that do the same, shown on the right, for keys no action
    /// is bound to, such as a check mark.
    pub fn keys(mut self, keys: &'static str) -> Self {
        self.keys = Some(Keys::Written(keys));
        self
    }

    /// The keys bound to `action` in `place`, shown on the right as the
    /// keymap has them when the menu shows; none when nothing is bound.
    pub fn bound(mut self, action: ActionFn, place: Place) -> Self {
        self.keys = Some(Keys::Bound(action, place));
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
    menu_at(id, label, at, Anchor::TopLeft, rows, theme, close, cx)
}

/// The menu with its `anchor` corner at `at`, as one opened from a
/// button above or below it.
#[allow(clippy::too_many_arguments)]
pub fn menu_at<V: 'static>(
    id: &'static str,
    label: &'static str,
    at: Point<Pixels>,
    anchor: Anchor,
    rows: Vec<MenuRow<V>>,
    theme: &Theme,
    close: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> AnyElement {
    menu_of(id, label, at, anchor, rows, theme, close, MENU_WIDTH, cx)
}

/// The least width of a menu, so rows of different lengths line up.
const MENU_WIDTH: Pixels = px(220.);
/// The least width of a small menu of a few short rows, which opens where
/// the pointer is, over what it is about.
const SMALL_MENU_WIDTH: Pixels = px(120.);

/// `menu`, as narrow as its rows allow: for a few short rows opened over
/// the canvas, such as what a line let go on empty canvas makes.
pub fn small_menu<V: 'static>(
    id: &'static str,
    label: &'static str,
    at: Point<Pixels>,
    rows: Vec<MenuRow<V>>,
    theme: &Theme,
    close: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> AnyElement {
    menu_of(
        id,
        label,
        at,
        Anchor::TopLeft,
        rows,
        theme,
        close,
        SMALL_MENU_WIDTH,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn menu_of<V: 'static>(
    id: &'static str,
    label: &'static str,
    at: Point<Pixels>,
    anchor: Anchor,
    rows: Vec<MenuRow<V>>,
    theme: &Theme,
    close: fn(&mut V, &mut Context<V>),
    min_width: Pixels,
    cx: &mut Context<V>,
) -> AnyElement {
    let (hover, muted, faint, border) = (theme.hover, theme.muted, theme.faint, theme.border);
    let accent = theme.accent;
    let hints: Vec<Option<SharedString>> = rows
        .iter()
        .map(|row| match row.keys? {
            Keys::Written(keys) => Some(keys.into()),
            Keys::Bound(action, place) => crate::key_sheet::first_keys(action, place, cx),
        })
        .collect();
    let rows = rows.into_iter().enumerate().map(|(k, row)| {
        let hint = hints.get(k).cloned().flatten();
        let MenuRow {
            id,
            label,
            keys: _,
            enabled,
            rule,
            act,
            swatches,
            lead,
            checked,
            focus,
        } = row;
        if !swatches.is_empty() {
            let text = theme.text;
            let dots = swatches.into_iter().map(|swatch| {
                let Swatch {
                    id,
                    name,
                    color,
                    on,
                    act,
                } = swatch;
                let dot = div()
                    .size(px(14.))
                    .rounded_full()
                    .border_1()
                    .border_color(color.unwrap_or(muted))
                    .when_some(color, |dot, color| dot.bg(color));
                // A press leaves the keys where they were, as the menu
                // closes with the row.
                let swatch = keys::keep_keys_on_click(div().id(id));
                keys::tab_stop(swatch, Role::MenuItemRadio, name, theme)
                    .relative()
                    .p(px(2.))
                    .rounded_full()
                    .border_1()
                    .border_color(if on { text } else { gpui::transparent_black() })
                    .hover(move |s| s.bg(hover))
                    .child(dot)
                    .child(probe(id, 0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        close(view, cx);
                        act(view, window, cx);
                        cx.notify();
                    }))
            });
            return div()
                .when(rule && k > 0, |group| {
                    group.child(div().h(px(1.)).my(px(4.)).mx(px(6.)).bg(border))
                })
                .child(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(10.))
                        .py(px(4.))
                        .text_size(px(13.))
                        .relative()
                        .child(label)
                        .child(div().flex().gap(px(2.)).children(dots))
                        .child(probe(id, 0)),
                );
        }
        // A press leaves the keys with what opened the menu, so a row
        // that edits a note leaves Ctrl+Z and typing with it.
        let line = keys::keep_keys_on_click(div().id(id));
        let line = match &focus {
            Some(focus) => line.track_focus(focus),
            None => line,
        };
        let role = match checked {
            Some(_) => Role::MenuItemRadio,
            None => Role::MenuItem,
        };
        let words = match lead {
            Some(lead) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(lead)
                .child(label)
                .into_any_element(),
            None => label.into_any_element(),
        };
        let line = keys::tab_stop(line, role, label, theme)
            .when_some(checked, |line, on| {
                line.aria_toggled(match on {
                    true => Toggled::True,
                    false => Toggled::False,
                })
            })
            .relative()
            .flex()
            .justify_between()
            .gap(px(24.))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(4.))
            .text_size(px(13.))
            .child(words)
            .children(hint.map(|hint| div().text_color(muted).child(hint)))
            .when(checked == Some(true), |line| {
                line.child(
                    div()
                        .flex()
                        .items_center()
                        .font_family(CAPTION_FONT)
                        .text_size(px(11.))
                        .text_color(accent)
                        .child(GLYPH_CHECK),
                )
            })
            .child(probe(id, 0));
        let line = if enabled {
            line.hover(move |s| s.bg(hover))
                .cursor_pointer()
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
            .min_w(min_width)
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
            .anchor(anchor)
            .position(at)
            .snap_to_window_with_margin(px(8.))
            .child(body),
    )
    .into_any_element()
}
