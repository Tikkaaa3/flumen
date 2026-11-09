//! The draw-mode toolbar: the four tools, the three widths, and the four
//! colours, centred at the top of the page area while draw mode is on.
//! Each button dispatches its action to the editor, as `--replay` can.

use focus_model::{InkColor, InkWidth};
use gpui::{
    Action, AnyElement, Bounds, Context, ElementId, FocusHandle, Hsla, Pixels, Render,
    SharedString, Stateful, Window, canvas, div, point, prelude::*, px,
};

use super::ink::{DrawStyle, Tool};
use super::{
    ColorBlue, ColorGreen, ColorInk, ColorRed, SelectEraser, SelectLasso, SelectPen,
    SelectStrokeEraser, WidthBold, WidthFine, WidthMedium,
};
use crate::platform::{CAPTION_FONT, GLYPH_ERASER, GLYPH_PEN, GLYPH_STROKE_ERASER};
use crate::theme::Theme;

const BUTTON: Pixels = px(28.);
/// The gap between the bar and the top of the page area.
pub const TOP: Pixels = px(8.);

/// The width buttons show the erasers' size while one is the tool, and
/// else the pen's width.
pub fn toolbar(
    tool: Tool,
    mut style: DrawStyle,
    focus: &FocusHandle,
    theme: &Theme,
) -> impl IntoElement {
    let pen = style.pen;
    let width = *style.width(tool);
    let ink = theme.ink(pen.color);
    let tools: [(Tool, &str, Box<dyn Action>, AnyElement); 4] = [
        (Tool::Pen, "pen", SelectPen.boxed_clone(), glyph(GLYPH_PEN)),
        (
            Tool::Eraser,
            "eraser",
            SelectEraser.boxed_clone(),
            glyph(GLYPH_ERASER),
        ),
        (
            Tool::StrokeEraser,
            "stroke-eraser",
            SelectStrokeEraser.boxed_clone(),
            glyph(GLYPH_STROKE_ERASER),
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
                    button(id, w == width, action, focus, theme).child(dot(size, ink))
                }))
                .child(separator(theme))
                .children(colors.into_iter().map(|(c, id, action)| {
                    button(id, c == pen.color, action, focus, theme).child(dot(14., theme.ink(c)))
                })),
        )
}

/// A square button, tinted when it is the current choice, named in a
/// tooltip from its id: `stroke-eraser` is "Stroke eraser".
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
        .tooltip(move |_, cx| cx.new(|_| Tip(name(id))).into())
}

fn name(id: &str) -> SharedString {
    let words = id.replace('-', " ");
    let mut chars = words.chars();
    chars
        .next()
        .map_or(String::new(), |first| {
            first.to_uppercase().chain(chars).collect()
        })
        .into()
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        div()
            .px(px(6.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .text_color(theme.text)
            .text_size(px(12.))
            .child(self.0.clone())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_is_named_from_its_id() {
        assert_eq!(name("stroke-eraser"), SharedString::from("Stroke eraser"));
        assert_eq!(name("pen"), SharedString::from("Pen"));
    }
}
