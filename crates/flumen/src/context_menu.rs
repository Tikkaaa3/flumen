//! The one right-click menu: a column of rows at the pointer, each with
//! its words, its keys on the right, and what it does. A note page, a note
//! space, and a PDF all build theirs from this, so every right-click menu
//! looks and closes the same way.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, Context, FocusHandle, Hsla, KeyDownEvent, Pixels, Point, Role,
    SharedString, Toggled, Window, anchored, deferred, div, prelude::*, px,
};

use crate::editor::icons::{self, Glyph, Pen};
use crate::i18n::tr;
use crate::key_sheet::{ActionFn, Place};
use crate::keys;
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

/// One row of a menu. Its words, and a swatch's name, are the English the
/// caller marks with `tx`; the menu shows them in the language in use.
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
    /// The design's icon before the words, drawn in the row's colour.
    icon: Option<Glyph>,
    /// One of a set of choices, and whether it is the one in use, which a
    /// check on the right shows.
    checked: Option<bool>,
    /// The row's own keys, so the menu can open with them on this row.
    focus: Option<FocusHandle>,
    /// A row that deletes or throws away, red under the pointer.
    danger: bool,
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
            icon: None,
            checked: None,
            focus: None,
            danger: is_danger(label),
        }
    }

    /// An icon before the words.
    pub fn lead(mut self, icon: AnyElement) -> Self {
        self.lead = Some(icon);
        self
    }

    /// The design's 17 px icon before the words, in the row's colour, as
    /// every menu of the design has one per item.
    pub fn icon(mut self, glyph: Glyph) -> Self {
        self.icon = Some(glyph);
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

    /// Marks a row that deletes or throws something away: red under the
    /// pointer only. Rows whose words start so are marked already.
    #[allow(dead_code)]
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// Whether a menu row's words name an action that deletes or throws
/// something away, which the design shows red under the pointer. The
/// words may be English or already in the interface language.
pub fn is_danger(label: &str) -> bool {
    [
        "Delete",
        "Move to Trash",
        "Move to trash",
        "Empty Trash",
        "Empty trash",
        "Clear done",
    ]
    .iter()
    .any(|start| label.starts_with(start) || label.starts_with(tr(start)))
}

/// The design's menu item: a 16 px icon in `ink_3`, 10 px before the
/// words, which are 13 px in `ink`, on a 28 px row with a 6 px corner, 8 px
/// in from the left and 10 from the right. Every menu of the app draws its
/// items with these, so the menus look alike.
pub const MENU_ICON: f32 = crate::ui::ICON;
pub const MENU_GAP: f32 = 10.;
pub const MENU_TEXT: f32 = crate::ui::TEXT;
pub const MENU_RADIUS: f32 = crate::ui::R2;
pub const MENU_PAD: f32 = 8.;
/// A row's height.
pub const MENU_ROW: f32 = crate::ui::H;
/// A dialog's list row, a little taller than a menu's.
pub const DIALOG_ROW: f32 = 34.;
/// The group a menu row names itself, so its icon can follow its hover.
const ROW_GROUP: &str = "menu-row";

std::thread_local! {
    /// The height of the window being drawn.
    static WINDOW_HEIGHT: std::cell::Cell<Pixels> = const { std::cell::Cell::new(Pixels::MAX) };
}

/// Told by each window's root as it draws, for the menus drawn in it.
pub fn set_window_height(window: &Window) {
    WINDOW_HEIGHT.set(window.viewport_size().height);
}

/// The tallest a menu can be: the window's height less the margin it keeps.
/// A longer one scrolls.
pub fn menu_room() -> Pixels {
    WINDOW_HEIGHT.get() - px(16.)
}

/// A menu: the raised step, a 10 px corner, the strongest shadow and 4 px
/// inside. Menus, pickers and popovers share it.
pub fn menu_frame(frame: gpui::Div, theme: &Theme) -> gpui::Div {
    frame
        .p(px(4.))
        .rounded(px(crate::ui::R_POP))
        .bg(theme.raised)
        .shadow(theme.shadow(3))
        .text_size(px(MENU_TEXT))
        .text_color(theme.ink)
}

/// A menu row's frame: 28 px, its icon and words 10 px apart, the hover
/// fill under the pointer; a `danger` row turns red under it; a row that
/// can't act now is in `ink_4` and takes no hover.
pub fn menu_line(
    line: gpui::Stateful<gpui::Div>,
    enabled: bool,
    danger: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (hover, red, red_fill) = (theme.hover, theme.danger, theme.danger.opacity(0.11));
    line.group(ROW_GROUP)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(MENU_GAP))
        .h(px(MENU_ROW))
        .pl(px(MENU_PAD))
        .pr(px(10.))
        .rounded(px(MENU_RADIUS))
        .text_size(px(MENU_TEXT))
        .whitespace_nowrap()
        .text_color(if enabled { theme.ink } else { theme.ink_4 })
        .when(enabled && !danger, |line| line.hover(move |s| s.bg(hover)))
        .when(enabled && danger, |line| {
            line.hover(move |s| s.bg(red_fill).text_color(red))
        })
}

/// A menu row's icon: 16 px in `ink_3` (`ink_4` while the row can't act),
/// red with a `danger` row under the pointer.
pub fn menu_lead(glyph: Glyph, enabled: bool, danger: bool, theme: &Theme) -> AnyElement {
    let red = theme.danger;
    div()
        .flex_none()
        .text_color(if enabled { theme.ink_3 } else { theme.ink_4 })
        .when(enabled && danger, |lead| {
            lead.group_hover(ROW_GROUP, move |s| s.text_color(red))
        })
        .child(crate::ui::glyph(glyph, MENU_ICON))
        .into_any_element()
}

/// A row's keys or note on its right: 12 px in `ink_3`, pushed to the end.
pub fn menu_hint(hint: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .ml_auto()
        .pl(px(18.))
        .text_size(px(crate::ui::TEXT_SM))
        .text_color(theme.ink_3)
        .child(hint.into())
}

/// The hairline between two groups of a menu.
pub fn menu_rule(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .h(px(1.))
        .my(px(4.))
        .mx(px(6.))
        .bg(theme.line)
}

/// A line of quiet words in a menu, such as a caption over a group.
pub fn menu_caption(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .relative()
        .px(px(10.))
        .pt(px(6.))
        .pb(px(5.))
        .text_size(px(crate::ui::TEXT_XS + 0.5))
        .text_color(theme.ink_3)
        .child(text.into())
}

/// A menu item's icon in `color`, as the design draws it: 16 px, its
/// stroke 1.6 of 24 units, the `...` and the dot grid's dots heavier.
pub fn menu_icon(glyph: Glyph, color: Hsla) -> AnyElement {
    let weight = match glyph == icons::menu::MORE || glyph == icons::menu::DOTS {
        true => icons::menu::MORE_WEIGHT,
        false => icons::menu::WEIGHT,
    };
    icons::drawn(
        glyph,
        Pen {
            size: MENU_ICON,
            weight,
            dash: None,
        },
        color,
    )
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
    menu_of(
        id,
        label,
        at,
        anchor,
        vec![],
        rows,
        theme,
        close,
        MENU_WIDTH,
        cx,
    )
}

/// `menu_at` with `head` above its rows, such as the Tab actions menu's
/// list of open tabs, then a rule.
#[allow(clippy::too_many_arguments)]
pub fn menu_with_head<V: 'static>(
    id: &'static str,
    label: &'static str,
    at: Point<Pixels>,
    anchor: Anchor,
    head: Vec<AnyElement>,
    rows: Vec<MenuRow<V>>,
    theme: &Theme,
    close: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> AnyElement {
    menu_of(
        id, label, at, anchor, head, rows, theme, close, MENU_WIDTH, cx,
    )
}

/// The least width of a menu, so rows of different lengths line up.
const MENU_WIDTH: Pixels = px(210.);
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
        vec![],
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
    head: Vec<AnyElement>,
    rows: Vec<MenuRow<V>>,
    theme: &Theme,
    close: fn(&mut V, &mut Context<V>),
    min_width: Pixels,
    cx: &mut Context<V>,
) -> AnyElement {
    let (hover, muted) = (theme.hover, theme.ink_3);
    let area = gpui::ElementId::from(id);
    let hints: Vec<Option<SharedString>> = rows
        .iter()
        .map(|row| match row.keys? {
            Keys::Written(keys) => Some(keys.into()),
            Keys::Bound(action, place) => crate::key_sheet::first_keys(action, place, cx),
        })
        .collect();
    let rows: Vec<_> = rows
        .into_iter()
        .enumerate()
        .map(|(k, row)| {
            let area = area.clone();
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
                icon,
                checked,
                focus,
                danger,
            } = row;
            let label = tr(label);
            if !swatches.is_empty() {
                let text = theme.ink;
                let dots = swatches.into_iter().map(|swatch| {
                    let area = area.clone();
                    let Swatch {
                        id,
                        name,
                        color,
                        on,
                        act,
                    } = swatch;
                    let name = tr(name);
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
                        .aria_toggled(match on {
                            true => Toggled::True,
                            false => Toggled::False,
                        })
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
                            keys::give_back(&area, window, cx);
                            act(view, window, cx);
                            cx.notify();
                        }))
                });
                return div()
                    .when(rule && k > 0, |group| group.child(menu_rule(theme)))
                    .child(
                        div()
                            .id(id)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .min_h(px(MENU_ROW))
                            .pl(px(MENU_PAD))
                            .pr(px(6.))
                            .text_size(px(MENU_TEXT))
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
            let lead = lead.or_else(|| icon.map(|glyph| menu_lead(glyph, enabled, danger, theme)));
            let on = checked == Some(true);
            let keyed = hint.is_some();
            let line = menu_line(
                keys::tab_stop(line, role, label, theme),
                enabled,
                danger,
                theme,
            )
            .when_some(checked, |line, on| {
                line.aria_toggled(match on {
                    true => Toggled::True,
                    false => Toggled::False,
                })
            })
            // The choice in use is in the accent's ink, its check at the end.
            .when(on && enabled, |line| {
                line.text_color(theme.accent_ink)
                    .font_weight(crate::ui::MEDIUM)
            })
            .children(lead)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(hint.map(|hint| menu_hint(hint, theme)))
            .when(on, |line| {
                line.child(
                    div()
                        .flex_none()
                        .when(!keyed, |check| check.ml_auto().pl(px(18.)))
                        .text_color(theme.accent_ink)
                        .child(crate::ui::glyph(icons::menu::CHECK, crate::ui::ICON_SM)),
                )
            })
            .child(probe(id, 0));
            let line = if enabled {
                line.cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        close(view, cx);
                        keys::give_back(&area, window, cx);
                        act(view, window, cx);
                        cx.notify();
                    }))
            } else {
                line
            };
            div()
                .when(rule && k > 0, |group| group.child(menu_rule(theme)))
                .child(line)
        })
        .collect();
    let frame = keys::hold(menu_frame(div(), theme), id, true, cx);
    let body = crate::motion::popover_enter(
        frame
            .id(SharedString::from(id))
            .role(Role::Menu)
            .aria_label(tr(label))
            .key_context(keys::ITEMS)
            .occlude()
            .min_w(min_width)
            .max_h(menu_room())
            .overflow_y_scroll()
            .on_mouse_down_out(cx.listener(move |view, _, _, cx| {
                close(view, cx);
                cx.notify();
            }))
            // Where nothing around the menu hears `Escape`.
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                if keys::is_escape(event) && keys::give_back(&area, window, cx) {
                    cx.stop_propagation();
                    close(view, cx);
                    cx.notify();
                }
            }))
            .child(probe(id, 0))
            .when(!head.is_empty(), |body| {
                body.children(head).child(menu_rule(theme))
            })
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

/// The design's centred dialog: 470 px wide, 14 px corners, 22 px inside.
pub const DIALOG_WIDTH: f32 = 470.;
pub const DIALOG_RADIUS: f32 = 14.;
pub const DIALOG_PAD: f32 = 22.;

/// A centred dialog over the whole window, as the design opens Manage
/// tags, Rename note, Note details and the like: its title and an x on
/// one line, `body` under them, on a dimmed backdrop. A press on the
/// backdrop or the x calls `close`; Escape is the caller's, as it is for
/// every popover. `id` names it: the card is `<id>`, the x `<id>-close`,
/// and `probe` (a replay probe name) marks the card.
#[allow(clippy::too_many_arguments)]
pub fn dialog<V: 'static>(
    id: &'static str,
    probe_name: &'static str,
    title: impl Into<SharedString>,
    body: impl IntoElement,
    theme: &Theme,
    window: &Window,
    cx: &mut Context<V>,
    close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    let close: Act<V> = Rc::new(close);
    let size = window.viewport_size();
    let x = {
        let close = close.clone();
        let x = keys::tab_stop(
            div().id(SharedString::from(format!("{id}-close"))),
            Role::Button,
            tr("Close"),
            theme,
        );
        crate::ui::icon_frame(x, crate::ui::H, crate::ui::Lit::Off, theme)
            .child(crate::ui::glyph(icons::menu::CLOSE, crate::ui::ICON))
            .on_click(cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                close(view, window, cx);
            }))
    };
    let title: SharedString = title.into();
    let card = keys::hold(div(), id, true, cx)
        .id(id)
        .role(Role::Dialog)
        .aria_label(title.clone())
        .key_context(keys::ITEMS)
        .on_key_down(cx.listener({
            let close = close.clone();
            move |view, event: &KeyDownEvent, window, cx| {
                if keys::is_escape(event) {
                    cx.stop_propagation();
                    close(view, window, cx);
                }
            }
        }))
        .occlude()
        .relative()
        .flex()
        .flex_col()
        .gap(px(14.))
        .w(px(DIALOG_WIDTH))
        .max_w(size.width - px(32.))
        .max_h(size.height - px(120.))
        .p(px(DIALOG_PAD))
        .rounded(px(DIALOG_RADIUS))
        .bg(theme.raised)
        .shadow(theme.shadow(3))
        .text_size(px(crate::ui::TEXT))
        .text_color(theme.ink)
        // A press inside stays inside: only the backdrop closes it.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(probe(probe_name, 0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(crate::ui::display_face())
                        .text_size(px(17.))
                        .font_weight(crate::ui::SEMIBOLD)
                        .child(title),
                )
                .child(x),
        )
        .child(body);
    deferred(
        anchored().position(Point::default()).child(
            div()
                .id(SharedString::from(format!("{id}-backdrop")))
                .w(size.width)
                .h(size.height)
                .flex()
                .justify_center()
                .items_start()
                .pt(px(100.))
                .bg(theme.scrim)
                // Nothing under it takes the pointer, nor shows a tooltip.
                .occlude()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |view, _, window, cx| close(view, window, cx)),
                )
                .child(card),
        ),
    )
    .with_priority(3)
    .into_any_element()
}

/// The design's finder, as Find, the commands and the keyboard sheet open:
/// 560 px wide and 84 px down over the scrim, the raised step with the
/// panels' 14 px corner and the strongest shadow. A 48 px line holds
/// `lead`, the field's icon, and `field`, the bare text field at 15 px,
/// above a hairline; `body` is the list, 4 px in; `foot` is the hints in
/// key caps behind a hairline, and its last hint, **Esc** close, is the
/// close button, `<id>-close`. A press on the backdrop calls `close` too;
/// Escape is the caller's. `title` is what a screen reader calls it.
/// `probe` marks the card and `field_probes` the
/// field, as `dialog` and `dialog_field` mark theirs.
///
/// `keys` holds the field, the list and the foot: the caller's key context
/// and the actions the list hears, such as Up and Down, so they reach it
/// from the field, which keeps the keys. `trail` stands at the field's
/// line's end, such as Find's Browse button.
#[allow(clippy::too_many_arguments)]
pub fn finder<V: 'static>(
    id: &'static str,
    title: impl Into<SharedString>,
    probe_name: &'static str,
    field_probes: &[&'static str],
    lead: Glyph,
    field: &gpui::Entity<crate::text_field::TextField>,
    keys: gpui::Div,
    trail: Option<AnyElement>,
    body: impl IntoElement,
    foot: impl IntoElement,
    theme: &Theme,
    window: &Window,
    cx: &mut Context<V>,
    close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    let close: Act<V> = Rc::new(close);
    let size = window.viewport_size();
    let shut = {
        let close = close.clone();
        let (hover, ink) = (theme.hover, theme.ink_2);
        let shut = div().id(SharedString::from(format!("{id}-close")));
        keys::tab_stop(shut, Role::Button, tr("Close"), theme)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .px(px(3.))
            .rounded(px(crate::ui::R1))
            .cursor_pointer()
            .hover(move |s| s.bg(hover).text_color(ink))
            .child(crate::ui::key_cap("Esc", theme))
            .child(tr("close"))
            .on_click(cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                close(view, window, cx);
            }))
    };
    let title: SharedString = title.into();
    let card = keys::hold(div(), id, true, cx)
        .id(id)
        .role(Role::Dialog)
        .aria_label(title.clone())
        .key_context(keys::ITEMS)
        .on_key_down(cx.listener({
            let close = close.clone();
            move |view, event: &KeyDownEvent, window, cx| {
                if keys::is_escape(event) {
                    cx.stop_propagation();
                    close(view, window, cx);
                }
            }
        }))
        .occlude()
        .relative()
        .flex()
        .flex_col()
        .w(px(FINDER_WIDTH))
        .max_w(size.width - px(32.))
        .max_h(size.height - px(FINDER_TOP + 40.))
        .overflow_hidden()
        .rounded(px(crate::ui::R_PANEL))
        .bg(theme.raised)
        .shadow(theme.shadow(3))
        .text_size(px(crate::ui::TEXT))
        .text_color(theme.ink)
        // A press inside stays inside: only the backdrop closes it.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(probe(probe_name, 0))
        .child(
            keys.flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(12.))
                        .h(px(FINDER_INPUT))
                        .pl(px(14.))
                        .pr(px(if trail.is_some() { 8. } else { 14. }))
                        .border_b_1()
                        .border_color(theme.line)
                        .text_color(theme.ink_3)
                        .child(crate::ui::glyph(lead, crate::ui::ICON_LG))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.ink)
                                .child(field.clone()),
                        )
                        .children(trail)
                        .children(field_probes.iter().map(|name| probe(name, 0))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .p(px(4.))
                        .child(body),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(14.))
                        .px(px(14.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(theme.line)
                        .text_size(px(crate::ui::TEXT_XS))
                        .text_color(theme.ink_3)
                        .child(foot)
                        .child(div().flex_1())
                        .child(shut),
                ),
        );
    deferred(
        anchored().position(Point::default()).child(
            div()
                .id(SharedString::from(format!("{id}-backdrop")))
                .w(size.width)
                .h(size.height)
                .flex()
                .justify_center()
                .items_start()
                .pt(px(FINDER_TOP))
                .bg(theme.scrim)
                // Nothing under it takes the pointer, nor shows a tooltip.
                .occlude()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |view, _, window, cx| close(view, window, cx)),
                )
                .child(card),
        ),
    )
    .with_priority(3)
    .into_any_element()
}

/// The finder's size and place, and its list rows' height.
pub const FINDER_WIDTH: f32 = 560.;
pub const FINDER_TOP: f32 = 84.;
pub const FINDER_INPUT: f32 = 48.;
pub const FINDER_ROW: f32 = DIALOG_ROW;

/// One hint in the finder's foot: `keys` in a key cap and what they do.
pub fn finder_hint(keys: impl Into<SharedString>, does: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .child(crate::ui::key_cap(keys, theme))
        .child(does)
}

/// A finder's list row: 34 px, a 6 px corner, 10 px between its 16 px
/// icon in the third ink and its words; the current row is the selected
/// tint with its icon in the accent's ink, and the pointer's row the
/// hover fill.
pub fn finder_row(
    row: gpui::Stateful<gpui::Div>,
    glyph: Glyph,
    on: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    row.relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(MENU_GAP))
        .min_h(px(FINDER_ROW))
        .pl(px(8.))
        .pr(px(10.))
        .rounded(px(crate::ui::R2))
        .text_size(px(crate::ui::TEXT))
        .text_color(theme.ink)
        .cursor_pointer()
        // One highlight for the pointer and the keys: the pointer moves it
        // as it passes, so a row has no hover fill of its own.
        .when(on, |row| row.bg(theme.accent_soft))
        .child(
            div()
                .flex_none()
                .text_color(if on { theme.accent_ink } else { theme.ink_3 })
                .child(crate::ui::glyph(glyph, crate::ui::ICON)),
        )
}

/// A dialog's text field in the shared field's frame: 32 px tall, 8 px
/// corners, a `line_2` rule that takes the accent and its soft ring while
/// it has the keys. The field itself is made with
/// `TextField::in_bar(13., 20.)`.
pub fn dialog_field(
    field: &gpui::Entity<crate::text_field::TextField>,
    probe_name: &'static str,
    theme: &Theme,
    window: &Window,
    cx: &gpui::App,
) -> gpui::Div {
    let focused = gpui::Focusable::focus_handle(field.read(cx), cx).is_focused(window);
    crate::ui::field_frame(focused, theme)
        .flex_1()
        .min_w_0()
        .text_color(theme.ink)
        .child(field.clone())
        .child(probe(probe_name, 0))
}

/// A dialog's primary button, as Save and Add: the shared primary button
/// at its medium size.
pub fn dialog_primary(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let button = keys::tab_stop(div().id(id), Role::Button, label.clone(), theme);
    crate::ui::button_frame(
        button,
        crate::ui::Kind::Primary,
        crate::ui::Size::Medium,
        true,
        theme,
    )
    .child(label)
}

/// A dialog's item row, as the design lists tags and tasks: 34 px tall,
/// its 16 px icon in `ink_3`, then its words.
pub fn dialog_item(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    icon: Option<Glyph>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let line = keys::keep_keys_on_click(div().id(id));
    let line = keys::tab_stop(line, Role::Button, label.clone(), theme);
    let danger = is_danger(&label);
    menu_line(line, true, danger, theme)
        .h(px(DIALOG_ROW))
        .rounded(px(crate::ui::R3))
        .cursor_pointer()
        .children(icon.map(|glyph| menu_lead(glyph, true, danger, theme)))
        .child(div().min_w_0().truncate().child(label))
}
