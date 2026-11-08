//! The draw-mode toolbar: the three tools, the three widths, and the four
//! colours, centred at the top of the page area while draw mode is on.
//! Each button dispatches its action to the editor, as `--replay` can.

use focus_model::{InkColor, InkWidth};
use gpui::{
    Action, AnyElement, Bounds, ElementId, FocusHandle, Hsla, Pixels, Stateful, canvas, div, point,
    prelude::*, px,
};

use super::ink::{PenStyle, Tool};
use super::{
    ColorBlue, ColorGreen, ColorInk, ColorRed, SelectEraser, SelectLasso, SelectPen, WidthBold,
    WidthFine, WidthMedium,
};
use crate::platform::{CAPTION_FONT, GLYPH_ERASER, GLYPH_PEN};
use crate::theme::Theme;

const BUTTON: Pixels = px(28.);
/// The gap between the bar and the top of the page area.
pub const TOP: Pixels = px(8.);

pub fn toolbar(tool: Tool, pen: PenStyle, focus: &FocusHandle, theme: &Theme) -> impl IntoElement {
    let ink = theme.ink(pen.color);
    let tools: [(Tool, &str, Box<dyn Action>, AnyElement); 3] = [
        (Tool::Pen, "pen", SelectPen.boxed_clone(), glyph(GLYPH_PEN)),
        (
            Tool::Eraser,
            "eraser",
            SelectEraser.boxed_clone(),
            glyph(GLYPH_ERASER),
        ),
        (
            Tool::Lasso,
            "lasso",
            SelectLasso.boxed_clone(),
            lasso(theme.text),
        ),
    ];
    let widths: [(InkWidth, &str, Box<dyn Action>, f32); 3] = [
        (InkWidth::Fine, "fine", WidthFine.boxed_clone(), 4.),
        (InkWidth::Medium, "medium", WidthMedium.boxed_clone(), 7.),
        (InkWidth::Bold, "bold", WidthBold.boxed_clone(), 11.),
    ];
    let colors: [(InkColor, &str, Box<dyn Action>); 4] = [
        (InkColor::Ink, "ink", ColorInk.boxed_clone()),
        (InkColor::Red, "red", ColorRed.boxed_clone()),
        (InkColor::Blue, "blue", ColorBlue.boxed_clone()),
        (InkColor::Green, "green", ColorGreen.boxed_clone()),
    ];
    div()
        .absolute()
        .top(TOP)
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .p(px(3.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.chrome)
                .text_color(theme.text)
                .shadow_sm()
                .occlude()
                .children(tools.into_iter().map(|(t, id, action, icon)| {
                    button(id, t == tool, action, focus, theme).child(icon)
                }))
                .child(separator(theme))
                .children(widths.into_iter().map(|(w, id, action, size)| {
                    button(id, w == pen.width, action, focus, theme).child(dot(size, ink))
                }))
                .child(separator(theme))
                .children(colors.into_iter().map(|(c, id, action)| {
                    button(id, c == pen.color, action, focus, theme).child(dot(14., theme.ink(c)))
                })),
        )
}

/// A square button, tinted when it is the current choice.
fn button(
    id: &'static str,
    current: bool,
    action: Box<dyn Action>,
    focus: &FocusHandle,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let focus = focus.clone();
    let hover = theme.hover;
    div()
        .id(ElementId::Name(format!("ink-{id}").into()))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(BUTTON)
        .rounded(px(6.))
        .when(current, |b| b.bg(theme.selected))
        .when(!current, |b| b.hover(move |s| s.bg(hover)))
        .on_click(move |_, window, cx| focus.dispatch_action(action.as_ref(), window, cx))
}

fn glyph(glyph: &'static str) -> AnyElement {
    div()
        .font_family(CAPTION_FONT)
        .text_size(px(15.))
        .child(glyph)
        .into_any_element()
}

fn dot(size: f32, color: Hsla) -> impl IntoElement {
    div().size(px(size)).rounded_full().bg(color)
}

fn separator(theme: &Theme) -> impl IntoElement {
    div().w(px(1.)).h(px(18.)).mx(px(3.)).bg(theme.border)
}

/// The lasso has no glyph in Segoe Fluent Icons, so it is drawn: a loop
/// as a dashed loop with a short rope from its lower left.
fn lasso(color: Hsla) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let c = bounds.center();
            let at = |x: f32, y: f32| point(c.x + px(x), c.y + px(y));
            let on_loop = |turn: f32| {
                let a = std::f32::consts::TAU * turn;
                at(6.5 * a.cos(), -1.5 + 4.5 * a.sin())
            };
            let mut path = gpui::PathBuilder::stroke(px(1.25));
            let dashes = 9;
            for k in 0..dashes {
                let from = k as f32 / dashes as f32;
                path.move_to(on_loop(from));
                for step in 1..=4 {
                    path.line_to(on_loop(from + 0.6 * step as f32 / (4 * dashes) as f32));
                }
            }
            path.move_to(at(-4.2, 2.));
            path.curve_to(at(-3., 7.5), at(-6., 5.));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(16.))
    .into_any_element()
}
