//! The design's scale and the controls every screen shares.
//!
//! Sizes, in px, and what each is for:
//!
//! - Text: `TEXT_XS` 11 (key caps, counts, a menu's caption), `TEXT_SM` 12
//!   (tooltips, meta lines, small buttons, shortcut hints), `TEXT` 13 (the
//!   interface's body: rows, buttons, fields), `TEXT_MD` 14 (a menu or
//!   dialog's larger rows, the new tab page's actions, a pane's title),
//!   `TEXT_TITLE` 22 (a page's heading,
//!   a section's title), `TEXT_DISPLAY` 34 (a note's title).
//! - Weights: `REGULAR` 400, `MEDIUM` 500 (buttons, a selected tab),
//!   `SEMIBOLD` 600 (a picked option, a primary button, headings), `BOLD`
//!   700 (a note's title).
//! - Corners: `R1` 4 (a key cap, a checkbox), `R2` 6 (an icon button, a
//!   row, a small button), `R3` 8 (a button, a field, a select, a segmented
//!   track), `R4` 12 (a drawer, a settings group, a large card), `R_POP` 10
//!   (menus, popovers, the sheet's corner), `R_FULL` (round: a swatch, a
//!   switch, a tag chip).
//! - Control heights: `H_SM` 24 (a small icon button, a key cap row),
//!   `H` 28 (an icon button, a small button, a menu row), `H_LG` 32 (a
//!   button, a field, a select), `H_XL` 44 (a large button, the tab strip
//!   and the title row).
//! - Icons: `ICON` 16 is the interface's; `ICON_SM` 14 inside small
//!   controls; `ICON_LG` 18 in the Dock; `ICON_RAIL` 20 on the rail.
//! - Motion: `BASE` 150 ms (menus, popovers), `SLOW`
//!   240 ms (panels, drawers, dialogs).
//! - Shadows: `Theme::shadow(1)` a resting card or button, `(2)` the Dock
//!   and hover cards, `(3)` menus, dialogs and the finder.
//!
//! The controls: `icon_button`, `button_frame` in its three kinds and
//! three sizes, `segments` and `segment` (on settings' `segment` and
//! `segments`), `field_frame`, `select_frame`, `switch`,
//! `key_cap`, `tag_chip`, `tip` for tooltips, `divider`, `toast`, and
//! `Theme::focus_ring` through `keys::tab_stop`. Menus are
//! `context_menu`'s.

use std::sync::OnceLock;
use std::time::Duration;

use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, InteractiveElement, ParentElement, Role, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};

use crate::editor::icons::{self, Glyph};
use crate::keys;
use crate::platform;
use crate::theme::Theme;

pub const TEXT_XS: f32 = 11.;
pub const TEXT_SM: f32 = 12.;
pub const TEXT: f32 = 13.;
pub const TEXT_MD: f32 = 14.;
pub const TEXT_TITLE: f32 = 22.;
pub const TEXT_DISPLAY: f32 = 34.;

pub const REGULAR: FontWeight = FontWeight::NORMAL;
pub const MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const SEMIBOLD: FontWeight = FontWeight::SEMIBOLD;
pub const BOLD: FontWeight = FontWeight::BOLD;

pub const R1: f32 = 4.;
pub const R2: f32 = 6.;
pub const R3: f32 = 8.;
pub const R4: f32 = 12.;
pub const R_POP: f32 = 10.;
/// The large raised panels: the Dock, Find, the commands and the
/// keyboard sheet.
pub const R_PANEL: f32 = 14.;
pub const R_FULL: f32 = 999.;

pub const H_SM: f32 = 24.;
pub const H: f32 = 28.;
pub const H_LG: f32 = 32.;
pub const H_XL: f32 = 44.;

/// How far a resize edge's grab reaches to each side of its hairline. The
/// grab is invisible: over it only the pointer changes.
pub const GRAB: f32 = 4.;

pub const ICON_SM: f32 = 14.;
pub const ICON: f32 = 16.;
pub const ICON_LG: f32 = 18.;
pub const ICON_RAIL: f32 = 20.;

pub const BASE: Duration = Duration::from_millis(150);
pub const SLOW: Duration = Duration::from_millis(240);

/// The interface's face, and the titles'. Windows 11 has Segoe UI
/// Variable's Text and Display cuts; elsewhere both fall back to the
/// system's own face, Segoe UI on Windows.
const TEXT_FACE: &str = "Segoe UI Variable Text";
const DISPLAY_FACE: &str = "Segoe UI Variable Display";
const FALLBACK_FACE: &str = platform::UI_FONT;

static FACES: OnceLock<(&'static str, &'static str)> = OnceLock::new();
static CAPTION_FACE: OnceLock<&'static str> = OnceLock::new();

/// Picks the faces once, from the fonts Windows has, before the first
/// window draws.
pub fn init_faces(cx: &App) {
    let names = cx.text_system().all_font_names();
    // A replay that pretends an older Windows has none of 11's fonts.
    let older = platform::pretends_older_windows();
    let has = |face: &str| !older && names.iter().any(|name| name == face);
    let text = if has(TEXT_FACE) {
        TEXT_FACE
    } else {
        FALLBACK_FACE
    };
    let display = if has(DISPLAY_FACE) {
        DISPLAY_FACE
    } else {
        FALLBACK_FACE
    };
    let _ = FACES.set((text, display));
    let _ = CAPTION_FACE.set(platform::caption_font(
        platform::windows_build(),
        has(platform::FLUENT_ICONS),
    ));
}

/// The caption buttons' icon font.
pub fn caption_face() -> &'static str {
    CAPTION_FACE
        .get()
        .copied()
        .unwrap_or(platform::FLUENT_ICONS)
}

/// The interface's text face.
pub fn text_face() -> &'static str {
    FACES.get().map_or(FALLBACK_FACE, |faces| faces.0)
}

/// The titles' face.
pub fn display_face() -> &'static str {
    FACES.get().map_or(FALLBACK_FACE, |faces| faces.1)
}

/// A window's root text style: the interface face, and the fonts the
/// language in use takes its letters from first, which every text in the
/// window inherits.
pub fn root_font<E: Styled>(root: E) -> E {
    root.font(gpui::Font {
        fallbacks: crate::i18n::font_fallbacks(),
        ..gpui::font(text_face())
    })
}

/// `glyph`, `size` px square, in whatever text colour the control it sits
/// in has now, so a control's hover and selected colours reach its icon.
pub fn glyph(glyph: Glyph, size: f32) -> AnyElement {
    icons::inked(glyph, size)
}

/// How an `icon_button` shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lit {
    /// Idle: `ink_3`, the hover fill under the pointer.
    #[default]
    Off,
    /// Idle, and the danger's ink under the pointer: it takes something
    /// away.
    Danger,
    /// Selected or on: the accent's soft fill and the accent's ink.
    On,
    /// Its menu is open, or it is held down: the press fill, `ink`.
    Open,
}

/// The design's icon button: `size` (`H` 28 or `H_SM` 24) square, a 6 px
/// corner, its glyph at 16 px (14 in the small one) in `ink_3`, `ink` and
/// the hover fill under the pointer, the press fill held down, the soft
/// accent while `lit` is `On`. A tab stop named `name`, which is also its
/// tooltip's text unless the caller gives one.
pub fn icon_button(
    id: impl Into<gpui::ElementId>,
    glyph: Glyph,
    name: impl Into<SharedString>,
    size: f32,
    lit: Lit,
    theme: &Theme,
) -> Stateful<Div> {
    let icon = if size <= H_SM { ICON_SM } else { ICON };
    icon_frame(
        keys::tab_stop(div().id(id), Role::Button, name, theme),
        size,
        lit,
        theme,
    )
    .child(self::glyph(glyph, icon))
}

/// Hides a tab stop of a row until the pointer is on the row, `group`, or
/// the keys are on the control.
pub fn on_hover(
    control: Stateful<Div>,
    group: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    let ring = theme.focus_ring();
    control
        .opacity(0.)
        .group_hover(group, |s| s.opacity(1.))
        .focus_visible(move |s| s.opacity(1.).shadow(ring.clone()))
}

/// An icon button's frame with no glyph, for a control that draws its own
/// mark, such as the notes bar's toggle.
pub fn icon_frame(control: Stateful<Div>, size: f32, lit: Lit, theme: &Theme) -> Stateful<Div> {
    let (hover, press, ink) = (theme.hover, theme.press, theme.ink);
    let under = if lit == Lit::Danger {
        theme.danger
    } else {
        ink
    };
    control
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(R2))
        .map(|control| match lit {
            Lit::Off | Lit::Danger => control
                .text_color(theme.ink_3)
                .hover(move |s| s.bg(hover).text_color(under))
                .active(move |s| s.bg(press)),
            Lit::On => control
                .bg(theme.accent_soft)
                .text_color(theme.accent_ink)
                .active(move |s| s.bg(press)),
            Lit::Open => control.bg(press).text_color(ink),
        })
        .cursor_pointer()
}

/// A button's look.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    /// The raised surface with a hairline: most buttons.
    #[default]
    Default,
    /// The accent, for the one thing a screen starts.
    Primary,
    /// No fill until the pointer is on it.
    Quiet,
}

/// A button's size: `H_LG` 32 (the default), `H` 28 (small) or `H_XL` 44
/// (large).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

/// The design's button frame: `kind` and `size`, its words at medium
/// weight (semibold on a primary), 7 px between an icon and the words,
/// which an icon put in with `glyph` takes the button's colour for.
/// `live` false fades it to 45% and takes no hover. Callers add the words
/// and the click.
pub fn button_frame(
    control: Stateful<Div>,
    kind: Kind,
    size: Size,
    live: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (hover, ink) = (theme.hover, theme.ink);
    let raised_hover = Theme::mix(theme.raised, theme.ink, 0.08);
    let accent_hover = Theme::mix(theme.accent, theme.ink, 0.10);
    let control = button_rest(control, kind, size, theme);
    if !live {
        return control.opacity(0.45);
    }
    let control = match kind {
        Kind::Default => control.hover(move |s| s.bg(raised_hover)),
        Kind::Primary => control.hover(move |s| s.bg(accent_hover)),
        Kind::Quiet => control.hover(move |s| s.bg(hover).text_color(ink)),
    };
    control.cursor_pointer()
}

/// A `button_frame` as it looks at rest, for a button with a look of its own
/// under the pointer. GPUI takes one for an element: a second replaces the
/// first, and ends a debug build.
pub fn button_rest(control: Stateful<Div>, kind: Kind, size: Size, theme: &Theme) -> Stateful<Div> {
    let (height, pad, radius, text) = match size {
        Size::Small => (H, 9., R2, TEXT_SM),
        Size::Medium => (H_LG, 12., R3, TEXT),
        Size::Large => (H_XL, 26., 11., 15.),
    };
    let control = control
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(px(height))
        .px(px(pad))
        .rounded(px(radius))
        .text_size(px(text))
        .font_weight(MEDIUM)
        .whitespace_nowrap();
    match kind {
        Kind::Default => control
            .bg(theme.raised)
            .shadow(theme.shadow(1))
            .text_color(theme.ink),
        Kind::Primary => control
            .bg(theme.accent)
            .shadow(theme.primary_lift())
            .text_color(theme.on_accent)
            .font_weight(SEMIBOLD),
        Kind::Quiet => control.text_color(theme.ink_2),
    }
}

/// A segmented control's track: the well, 2 px inside, 2 px between its
/// options. Options go in with `segment`.
pub fn segments(id: &'static str, name: &'static str, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .flex()
        // Words too long for the room there is go on a second line.
        .flex_wrap()
        .max_w_full()
        .flex_none()
        .items_center()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(R3))
        .bg(theme.well)
}

/// One option of a segmented control: 26 px tall in the track, `ink_2`
/// and medium, `ink` under the pointer; picked, the raised step with the
/// resting shadow, `ink` and semibold. `live` false takes no hover.
pub fn segment(option: Stateful<Div>, on: bool, live: bool, theme: &Theme) -> Stateful<Div> {
    let ink = theme.ink;
    option
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(11.))
        .rounded(px(R2))
        .text_size(px(TEXT))
        .font_weight(MEDIUM)
        .when(on, |option| {
            option
                .bg(theme.segment_on())
                .shadow(theme.shadow(1))
                .text_color(theme.ink)
                .font_weight(SEMIBOLD)
        })
        .when(!on, |option| option.text_color(theme.ink_2))
        .when(!on && live, |option| {
            option.hover(move |s| s.text_color(ink))
        })
}

/// A text field's frame: 32 px, an 8 px corner, a `line_2` frame that
/// darkens under the pointer and takes the accent, with the soft accent
/// around it, while the field has the keys. The field goes inside.
pub fn field_frame(focused: bool, theme: &Theme) -> Div {
    let hover_line = theme.ink_4;
    div()
        .relative()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(H_LG))
        .px(px(10.))
        .rounded(px(R3))
        .border_1()
        .bg(theme.sheet)
        .text_color(theme.ink_3)
        .text_size(px(TEXT))
        .map(|frame| match focused {
            true => frame
                .border_color(theme.accent)
                .shadow(vec![gpui::BoxShadow {
                    color: theme.accent_soft,
                    offset: gpui::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(3.),
                    inset: false,
                }]),
            false => frame
                .border_color(theme.line_2)
                .hover(move |s| s.border_color(hover_line)),
        })
}

/// A select: a field's frame holding the option in use and a chevron, at
/// least 132 px wide, whose menu the caller opens. `open` gives it the
/// accent frame; `live` false fades it and takes no hover.
pub fn select_frame(
    control: Stateful<Div>,
    value: impl Into<SharedString>,
    open: bool,
    live: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let hover_line = theme.ink_4;
    control
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .h(px(H_LG))
        .min_w(px(132.))
        .pl(px(10.))
        .pr(px(8.))
        .rounded(px(R3))
        .border_1()
        .border_color(if open { theme.accent } else { theme.line_2 })
        .bg(theme.sheet)
        .text_size(px(TEXT))
        .text_color(if live { theme.ink } else { theme.ink_3 })
        .when(!live, |control| control.opacity(0.45))
        .when(live && !open, |control| {
            control
                .hover(move |s| s.border_color(hover_line))
                .cursor_pointer()
        })
        .child(div().flex_1().min_w_0().truncate().child(value.into()))
        .child(
            div()
                .flex_none()
                .text_color(theme.ink_3)
                .child(glyph(icons::CHEVRON_DOWN, ICON_SM)),
        )
}

/// A switch's track and knob, showing `on`: 34 by 20, the knob 16 px,
/// `line_2` off and the accent on.
pub fn switch(on: bool, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(px(34.))
        .h(px(20.))
        .p(px(2.))
        .rounded(px(10.))
        .bg(if on { theme.accent } else { theme.line_2 })
        .when(on, |track| track.justify_end())
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .bg(theme.knob(on))
                .shadow(theme.knob_shadow()),
        )
}

/// A key cap holding a whole shortcut, as `Ctrl+K`: 11 px in `ink_3` on
/// the fainter well, a `line_2` edge twice as thick at its foot.
pub fn key_cap(keys: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .px(px(5.))
        .pt(px(3.))
        .pb(px(2.))
        .rounded(px(R1))
        .border_1()
        .border_b(px(2.))
        .border_color(theme.line_2)
        .bg(theme.well_2)
        .text_size(px(TEXT_XS))
        .line_height(px(12.))
        .text_color(theme.ink_3)
        .whitespace_nowrap()
        .child(keys.into())
}

/// A tag chip: 22 px, round, on the well in `ink_2`, its `#` alone in the
/// tag's colour, the line's fill and `ink` under the pointer.
pub fn tag_chip(name: impl Into<SharedString>, color: Hsla, theme: &Theme) -> Div {
    let (line, ink) = (theme.line, theme.ink);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(1.))
        .h(px(22.))
        .pl(px(7.))
        .pr(px(8.))
        .rounded(px(11.))
        .bg(theme.well)
        .text_size(px(TEXT_SM))
        .text_color(theme.ink_2)
        .whitespace_nowrap()
        .hover(move |s| s.bg(line).text_color(ink))
        .child(
            div()
                .mr(px(1.))
                .font_weight(BOLD)
                .text_color(color)
                .child("#"),
        )
        .child(name.into())
}

/// A tooltip: the dark pill (light in the dark palette), 12 px, its
/// shortcut after the words and dimmed.
pub fn tip(text: impl Into<SharedString>, keys: Option<SharedString>, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(R2))
        .bg(theme.tip_bg)
        .text_color(theme.tip_ink)
        .text_size(px(TEXT_SM))
        .line_height(px(16.))
        .shadow(vec![gpui::BoxShadow {
            color: theme.scrim,
            offset: gpui::point(px(0.), px(4.)),
            blur_radius: px(14.),
            spread_radius: px(-4.),
            inset: false,
        }])
        .child(crate::i18n::tr_shared(text.into()))
        .children(keys.map(|keys| div().opacity(0.65).child(keys)))
}

/// A tooltip of a longer description, which wraps at `width`.
pub fn tip_wrapped(text: impl Into<SharedString>, width: f32, theme: &Theme) -> Div {
    tip(text, None, theme)
        .max_w(px(width))
        .line_height(gpui::relative(1.4))
}

/// Splits a tooltip's text as `key_sheet::tip_text` writes it, "Bold ·
/// Ctrl+B", into its words and its keys.
pub fn split_tip(text: &str) -> (SharedString, Option<SharedString>) {
    match text.split_once(" \u{b7} ") {
        Some((name, keys))
            if keys.split(crate::i18n::tr(", or ")).all(|way| {
                !way.is_empty() && !way.contains(' ') || crate::platform::is_shortcut(way)
            }) =>
        {
            (name.to_owned().into(), Some(keys.to_owned().into()))
        }
        _ => (text.to_owned().into(), None),
    }
}

/// A count in a bar, as the page bar's Study and Links: 28 px, 8 px
/// either side (5 when `compact`), a 16 px icon in `ink_3`, the `word` at
/// 12 px medium in `ink_2` and the number semibold in `ink`, all `ink` and
/// the hover fill under the pointer. `due` puts all of it in the accent's
/// ink. `compact`, for a narrow pane, drops the word; the tooltip keeps it.
/// `large` is the Ribbon's size: 32 px tall with the 8 px corner, an 18 px
/// icon and 13 px words, and the same 8 px padding with or without its word.
#[allow(clippy::too_many_arguments)]
pub fn count_frame(
    control: Stateful<Div>,
    glyph: Glyph,
    word: &'static str,
    count: impl Into<SharedString>,
    due: bool,
    compact: bool,
    large: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (hover, ink) = (theme.hover, theme.ink);
    let (icon, words, number) = match due {
        true => (theme.accent_ink, theme.accent_ink, theme.accent_ink),
        false => (theme.ink_3, theme.ink_2, theme.ink),
    };
    let (high, corner, glyph_size, text, pad) = match large {
        true => (H_LG, R3, ICON_LG, TEXT, 8.),
        false => (H, R2, ICON, TEXT_SM, if compact { 5. } else { 8. }),
    };
    control
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(high))
        .px(px(pad))
        .rounded(px(corner))
        .text_size(px(text))
        .font_weight(MEDIUM)
        .text_color(words)
        .cursor_pointer()
        .hover(move |s| s.bg(hover).text_color(if due { words } else { ink }))
        .child(
            div()
                .flex_none()
                .text_color(icon)
                .child(self::glyph(glyph, glyph_size)),
        )
        .when(!compact, |control| control.child(word))
        .child(
            div()
                .font_weight(SEMIBOLD)
                .text_color(number)
                .child(count.into()),
        )
}

/// A divider between groups of controls: 1 by 16 px of `line`, 4 px
/// either side.
pub fn divider(theme: &Theme) -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(16.))
        .mx(px(4.))
        .bg(theme.line)
}

/// A toast: the tooltip's dark pill grown to 38 px with a 10 px corner,
/// its words then its actions, each a quiet button in its colour.
pub fn toast(theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(38.))
        .pl(px(14.))
        .pr(px(6.))
        .rounded(px(R_POP))
        .bg(theme.tip_bg)
        .text_color(theme.tip_ink)
        .text_size(px(TEXT))
        .shadow(theme.shadow(3))
}

/// `el`, which shows the words `said`, as a status a screen reader finds and
/// says as it appears. Text alone is nothing to it.
pub fn says(el: Stateful<Div>, said: impl Into<SharedString>) -> Stateful<Div> {
    el.role(Role::Status)
        .aria_label(said)
        .a11y_synthetic_children(|tree| tree.parent_node().set_live(gpui::accesskit::Live::Polite))
}

/// An action on a toast: 26 px, semibold, a faint fill under the pointer.
pub fn toast_action(control: Stateful<Div>, theme: &Theme) -> Stateful<Div> {
    let fill = theme.tip_ink.opacity(0.18);
    control
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(26.))
        .px(px(9.))
        .rounded(px(R2))
        .font_weight(SEMIBOLD)
        .hover(move |s| s.bg(fill))
        .cursor_pointer()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;

    use super::*;
    use crate::i18n::check::{self, Tok};

    #[test]
    fn a_tip_splits_into_its_words_and_its_keys() {
        assert_eq!(
            split_tip("Bold \u{b7} Ctrl+B"),
            ("Bold".into(), Some("Ctrl+B".into()))
        );
        assert_eq!(
            split_tip("Close \u{b7} Ctrl+W, or Ctrl+F4"),
            ("Close".into(), Some("Ctrl+W, or Ctrl+F4".into()))
        );
        assert_eq!(split_tip("Study"), ("Study".into(), None));
        assert_eq!(
            split_tip("Trash \u{b7} 1 note"),
            ("Trash \u{b7} 1 note".into(), None)
        );
    }

    /// The index after the bracket that closes the one at `at`.
    fn after(tokens: &[Tok], at: usize) -> usize {
        let mut depth = 0;
        for (i, token) in tokens.iter().enumerate().skip(at) {
            match token {
                Tok::Punct('(' | '{' | '[') => depth += 1,
                Tok::Punct(')' | '}' | ']') => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return i + 1;
            }
        }
        tokens.len()
    }

    fn calls_hover(tokens: &[Tok]) -> bool {
        let hover = [Tok::Punct('.'), Tok::Ident("hover".into()), Tok::Punct('(')];
        tokens.windows(hover.len()).any(|three| *three == hover)
    }

    /// Whether the methods called on what ends at `at` set a hover look,
    /// themselves or in what `map` and `when` do.
    fn hovers_later(tokens: &[Tok], mut at: usize) -> bool {
        while let [Tok::Punct('.'), Tok::Ident(method), Tok::Punct('('), ..] = &tokens[at..] {
            let end = after(tokens, at + 2);
            let within = matches!(method.as_str(), "map" | "when" | "when_some" | "when_none");
            if method == "hover" || within && calls_hover(&tokens[at + 2..end]) {
                return true;
            }
            at = end;
        }
        false
    }

    /// GPUI takes one hover look for an element. A second replaces the first
    /// in a release build, and ends a debug build. This follows the methods
    /// called on a control where it is made, not one kept in a variable.
    #[test]
    fn no_control_gets_a_second_hover_look() {
        let mut paths = vec![];
        check::rust_files(&check::src(), &mut paths);
        let files: Vec<(PathBuf, Vec<Tok>)> = paths
            .into_iter()
            .map(|path| {
                let text = std::fs::read_to_string(&path).unwrap();
                (path, check::without_tests(check::tokens(&text)))
            })
            .collect();

        // The functions that hand out a control, each with its body.
        let mut makers: Vec<(&str, &[Tok])> = vec![];
        for (_, tokens) in &files {
            for (i, two) in tokens.windows(2).enumerate() {
                let [Tok::Ident(word), Tok::Ident(name)] = two else {
                    continue;
                };
                if word != "fn" {
                    continue;
                }
                let brace = |t: &Tok| matches!(t, Tok::Punct('{' | ';'));
                let Some(body) = tokens[i..].iter().position(brace).map(|at| i + at) else {
                    continue;
                };
                let arrow = [Tok::Punct('-'), Tok::Punct('>')];
                let gives = tokens[i..body].windows(2).rposition(|two| *two == arrow);
                let control = Tok::Ident("Stateful".into());
                if gives.is_some_and(|at| tokens[i + at..body].contains(&control)) {
                    makers.push((name, &tokens[body..after(tokens, body)]));
                }
            }
        }
        // Those whose control has a hover look, from themselves or from
        // another of these.
        let mut hovering: HashSet<&str> = HashSet::new();
        loop {
            let before = hovering.len();
            for (name, body) in &makers {
                let passes_on = |two: &[Tok]| match two {
                    [Tok::Ident(called), Tok::Punct('(')] => hovering.contains(called.as_str()),
                    _ => false,
                };
                if calls_hover(body) || body.windows(2).any(passes_on) {
                    hovering.insert(name);
                }
            }
            if hovering.len() == before {
                break;
            }
        }
        assert!(hovering.contains("button_frame") && hovering.contains("icon_button"));

        let mut twice = vec![];
        for (path, tokens) in &files {
            for (i, two) in tokens.windows(2).enumerate() {
                let [Tok::Ident(called), Tok::Punct('(')] = two else {
                    continue;
                };
                let made = hovering.contains(called.as_str()) || called == "hover";
                if made && hovers_later(tokens, after(tokens, i + 1)) {
                    twice.push(format!("{} after {called}", path.display()));
                }
            }
        }
        assert!(twice.is_empty(), "a second hover look: {twice:#?}");
    }
}
