use gpui::{
    IntoElement, ParentElement, Styled, Window, WindowControlArea, div, prelude::*, px, rgb, white,
};

use crate::platform::{
    CAPTION_FONT, CLOSE_HOVER, GLYPH_CLOSE, GLYPH_MAXIMIZE, GLYPH_MINIMIZE, GLYPH_RESTORE,
};
use crate::theme::Theme;

pub const HEIGHT: f32 = 32.;
/// The main window's title bar, which holds the tabs.
pub const MAIN_HEIGHT: f32 = 36.;
const BUTTON_WIDTH: f32 = 46.;

/// The drawn title bar. Each area is tagged with a `WindowControlArea`, and
/// Windows handles the clicks, double-click to maximize, and Snap Layouts
/// through `WM_NCHITTEST`, so there are no click handlers here.
pub fn title_bar(
    title: &'static str,
    resizable: bool,
    window: &Window,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .h(px(HEIGHT))
        .w_full()
        .bg(theme.chrome)
        .text_color(theme.text)
        .child(
            div()
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .pl(px(14.))
                .text_size(px(12.))
                .window_control_area(WindowControlArea::Drag)
                .child(title),
        )
        .child(caption_buttons(resizable, window, theme))
}

/// Minimize and maximize when `resizable`, then close, at a title bar's
/// right end.
pub fn caption_buttons(resizable: bool, window: &Window, theme: &Theme) -> impl IntoElement {
    let max_glyph = if window.is_maximized() {
        GLYPH_RESTORE
    } else {
        GLYPH_MAXIMIZE
    };
    div()
        .flex()
        .flex_none()
        .h_full()
        .when(resizable, |bar| {
            bar.child(caption_button(
                WindowControlArea::Min,
                GLYPH_MINIMIZE,
                theme,
            ))
            .child(caption_button(WindowControlArea::Max, max_glyph, theme))
        })
        .child(caption_button(WindowControlArea::Close, GLYPH_CLOSE, theme))
}

fn caption_button(area: WindowControlArea, glyph: &'static str, theme: &Theme) -> impl IntoElement {
    let hover = theme.hover;
    div()
        .flex()
        .flex_none()
        .w(px(BUTTON_WIDTH))
        .h_full()
        .items_center()
        .justify_center()
        .font_family(CAPTION_FONT)
        .text_size(px(10.))
        .text_color(theme.muted)
        .window_control_area(area)
        .hover(move |style| {
            if area == WindowControlArea::Close {
                style.bg(rgb(CLOSE_HOVER)).text_color(white())
            } else {
                style.bg(hover)
            }
        })
        .child(glyph)
}
