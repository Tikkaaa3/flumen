//! The drawing settings panel: a floating column at the left edge of the
//! note, clear of the top toolbar and the undo and zoom column at the right.
//! It shows what the tool in hand draws with, or the settings of what is
//! picked, and with a pick the commands that act on it. Each setting is a
//! row of small square buttons with drawn icons, named in their tooltips.
//! It is a picked text box's only toolbar: its text's colour, size, and
//! alignment, its background, and its border.

use focus_model::{
    BoxFill, BoxFillChange, BoxId, BoxLookChange, BoxText, Dash, Edit, Fill, Gradient, GradientDir, Head,
    InkColor, InkWidth, LineStyle, Look, LookChange, Rough, TagColor, TextAlign, TextSize, Tint,
    second_color,
};
use gpui::{
    AnyElement, App, Bounds, Context, ElementId, Entity, Focusable, FontWeight, Hsla, PathBuilder,
    Pixels, Point, Render, Role, Subscription, Toggled, Window, canvas, div, point, prelude::*, px,
    rgb,
};

use super::DocumentEditor;
use super::draw_prefs;
use super::ink::Tool;
use super::picks::Align;
use super::pointer::Picked;
use crate::keys;
use crate::platform::{CAPTION_FONT, GLYPH_ADD, UI_FONT};
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

const WIDTH: gpui::Pixels = px(200.);
/// A square button, and the cell a colour swatch sits in, so the colours
/// and the buttons line up in the same columns.
const BUTTON: gpui::Pixels = px(28.);
const SWATCH: gpui::Pixels = px(20.);
/// The space between two buttons of a row.
const GAP: gpui::Pixels = px(4.);
/// The opacities the panel offers, in percent.
const OPACITIES: [u8; 5] = [20, 40, 60, 80, 100];
/// The cells across and down the custom colour square, and along the hues.
const SQUARE_ACROSS: usize = 12;
const SQUARE_DOWN: usize = 6;
const HUES: usize = 16;
/// Which colour the custom picker sets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Stroke,
    Fill,
    /// A gradient's second colour.
    GradientTo,
}

/// The gradient buttons: none, then the four ways a gradient runs.
const GRADIENTS: [(Option<GradientDir>, &str, &str); 5] = [
    (None, "One colour", "panel-gradient-none"),
    (
        Some(GradientDir::Down),
        "Gradient down",
        "panel-gradient-down",
    ),
    (
        Some(GradientDir::Right),
        "Gradient to the right",
        "panel-gradient-right",
    ),
    (
        Some(GradientDir::DownRight),
        "Gradient from the top left",
        "panel-gradient-down-right",
    ),
    (
        Some(GradientDir::UpRight),
        "Gradient from the bottom left",
        "panel-gradient-up-right",
    ),
];

/// The panel's own state, which lasts as long as its editor.
#[derive(Default)]
pub struct Panel {
    /// The custom colour picker, while it is open.
    custom: Option<Custom>,
    /// The look the next box typed on a note space starts with, which the
    /// panel sets while the text tool is on and nothing is picked.
    next: NextBox,
}

/// The look of a box not yet typed: its text, and the background and
/// border it starts with.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
struct NextBox {
    text: BoxText,
    fill: Option<Tint>,
    border: Option<Tint>,
}

struct Custom {
    slot: Slot,
    hue: f32,
    hex: Entity<TextField>,
    _events: [Subscription; 2],
}

/// What the panel shows: the settings of the first thing picked or of the
/// tool, and which of them apply.
struct Shown {
    look: Look,
    heads: Option<(Head, Head)>,
    line: Option<LineStyle>,
    /// Shapes have a fill.
    shape: bool,
    /// A rectangle or a diamond has corners to round; an ellipse has none.
    corners: bool,
    /// Lines and shapes have a dash and a hand-drawn look.
    drawn: bool,
    /// The pen's speed setting applies.
    speed: Option<bool>,
    /// Only a width applies, to an eraser.
    width_only: bool,
    /// A frame: a colour, a fill, and an opacity, but no width, dash,
    /// hand-drawn look, or corners.
    frame: bool,
}

/// The palette, which follows the theme, in the order it shows.
fn palette() -> [(Tint, &'static str, &'static str); 9] {
    [
        (Tint::Text, "bar-ink", "Text colour"),
        (Tint::Tag(TagColor::Red), "bar-red", "Red"),
        (Tint::Tag(TagColor::Orange), "panel-orange", "Orange"),
        (Tint::Tag(TagColor::Yellow), "panel-yellow", "Yellow"),
        (Tint::Tag(TagColor::Green), "bar-green", "Green"),
        (Tint::Tag(TagColor::Teal), "panel-teal", "Teal"),
        (Tint::Tag(TagColor::Blue), "bar-blue", "Blue"),
        (Tint::Tag(TagColor::Purple), "panel-purple", "Purple"),
        (Tint::Tag(TagColor::Pink), "panel-pink", "Pink"),
    ]
}

impl DocumentEditor {
    /// The tool in hand, while draw mode is on.
    fn tool_in_hand(&self) -> Option<Tool> {
        self.draw.as_ref().map(|draw| draw.gesture.tool())
    }

    fn shown(&self, picked: Option<&Picked>, cx: &App) -> Option<Shown> {
        let doc = self.document(cx);
        if let Some(picked) = picked {
            if let Some(shape) = picked.shapes().iter().find_map(|id| doc.shape(*id)) {
                let frame = shape.kind().is_frame();
                return Some(Shown {
                    look: shape.look(),
                    heads: None,
                    line: None,
                    shape: true,
                    corners: !frame && shape.kind() != focus_model::ShapeKind::Ellipse,
                    drawn: !frame,
                    speed: None,
                    width_only: false,
                    frame,
                });
            }
            if let Some(line) = picked.lines().iter().find_map(|id| doc.connection(*id)) {
                return Some(Shown {
                    look: line.look(),
                    heads: Some((line.from().head, line.to().head)),
                    line: Some(line.line()),
                    shape: false,
                    corners: false,
                    drawn: true,
                    speed: None,
                    width_only: false,
                    frame: false,
                });
            }
            let stroke = picked.strokes().iter().find_map(|id| doc.stroke(*id))?;
            return Some(Shown {
                look: Look {
                    stroke: stroke.color(),
                    width: stroke.width(),
                    opacity: stroke.opacity(),
                    ..Look::default()
                },
                heads: None,
                line: None,
                shape: false,
                corners: false,
                drawn: false,
                speed: None,
                width_only: false,
                frame: false,
            });
        }
        let tool = self.tool_in_hand()?;
        let style = &self.style;
        Some(match tool {
            Tool::Pen | Tool::Highlighter => {
                let pen = if tool == Tool::Pen {
                    style.pen
                } else {
                    style.highlighter
                };
                Shown {
                    look: Look {
                        stroke: pen.color,
                        width: pen.width,
                        opacity: pen.opacity,
                        ..Look::default()
                    },
                    heads: None,
                    line: None,
                    shape: false,
                    corners: false,
                    drawn: false,
                    speed: (tool == Tool::Pen).then_some(style.speed),
                    width_only: false,
                    frame: false,
                }
            }
            Tool::Eraser | Tool::StrokeEraser => Shown {
                look: Look {
                    width: style.eraser,
                    ..Look::default()
                },
                heads: None,
                line: None,
                shape: false,
                corners: false,
                drawn: false,
                speed: None,
                width_only: true,
                frame: false,
            },
            // A new frame takes a frame's own look, which the panel sets once
            // it is drawn.
            Tool::Lasso | Tool::Frame => return None,
            Tool::Line | Tool::Arrow => Shown {
                look: style.look,
                heads: None,
                line: Some(style.line),
                shape: false,
                corners: false,
                drawn: true,
                speed: None,
                width_only: false,
                frame: false,
            },
            Tool::Rectangle | Tool::Diamond | Tool::Ellipse => Shown {
                look: style.look,
                heads: None,
                line: None,
                shape: true,
                corners: tool != Tool::Ellipse,
                drawn: true,
                speed: None,
                width_only: false,
                frame: false,
            },
        })
    }

    /// Takes one setting: it goes to what is picked, and the tool in hand
    /// remembers it for what it draws next.
    fn take_setting(&mut self, change: LookChange, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.pick_now();
        let tool = self.tool_in_hand();
        let drawn_pick = picked.as_ref().is_some_and(Picked::has_drawn);
        let inks = tool.is_some_and(Tool::inks) && picked.is_none();
        let style = &mut self.style;
        if inks {
            let pen = match tool {
                Some(Tool::Highlighter) => &mut style.highlighter,
                _ => &mut style.pen,
            };
            match change {
                LookChange::Stroke(color) => pen.color = color,
                LookChange::Width(width) => pen.width = width,
                LookChange::Opacity(opacity) => pen.opacity = opacity,
                _ => {}
            }
        } else if matches!(tool, Some(Tool::Eraser | Tool::StrokeEraser)) && picked.is_none() {
            if let LookChange::Width(width) = change {
                style.eraser = width;
            }
        } else if drawn_pick || tool.is_some_and(Tool::places) {
            let look = &mut style.look;
            match change {
                LookChange::Stroke(stroke) => look.stroke = stroke,
                LookChange::Fill(fill) => look.fill = fill,
                LookChange::FillColor(color) => look.fill_color = color,
                LookChange::Width(width) => look.width = width,
                LookChange::Dash(dash) => look.dash = dash,
                LookChange::Rough(rough) => look.rough = rough,
                LookChange::Round(round) => look.round = round,
                LookChange::Opacity(opacity) => look.opacity = opacity,
                LookChange::Gradient(dir) => {
                    let to = look
                        .gradient
                        .map_or_else(|| second_color(look.fill_color), |g| g.to);
                    look.gradient = dir.map(|dir| Gradient { to, dir });
                }
                LookChange::GradientTo(to) => {
                    let dir = look.gradient.map_or(GradientDir::Down, |g| g.dir);
                    look.gradient = Some(Gradient { to, dir });
                }
                LookChange::Line(line) => style.line = line,
                LookChange::Heads { .. } | LookChange::All(_) => {}
            }
        }
        draw_prefs::save_style(self.style, cx);
        if picked.is_some() {
            self.change_look(change, window, cx);
        }
        cx.notify();
    }

    /// The speed setting of the pen, which applies to new strokes only.
    fn set_speed(&mut self, speed: bool, cx: &mut Context<Self>) {
        self.style.speed = speed;
        draw_prefs::save_style(self.style, cx);
        cx.notify();
    }

    fn take_color(
        &mut self,
        slot: Slot,
        color: InkColor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InkColor::Custom(rgb) = color {
            draw_prefs::remember_color(rgb, cx);
        }
        let change = match slot {
            Slot::Stroke => LookChange::Stroke(color),
            Slot::Fill => LookChange::FillColor(color),
            Slot::GradientTo => LookChange::GradientTo(color),
        };
        self.take_setting(change, window, cx);
    }

    /// Opens the custom colour picker for `slot`, or closes it when it is
    /// open for that slot already.
    fn toggle_custom(
        &mut self,
        slot: Slot,
        current: InkColor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .panel
            .custom
            .as_ref()
            .is_some_and(|custom| custom.slot == slot)
        {
            self.panel.custom = None;
            cx.notify();
            return;
        }
        let text = match current {
            InkColor::Custom(rgb) => focus_model::hex(rgb),
            _ => String::new(),
        };
        let hex = cx.new(|cx| {
            let mut field = TextField::new("#rrggbb", cx).named("Hex colour").compact();
            field.set_text(&text, cx);
            field
        });
        let events = [
            cx.subscribe_in(&hex, window, |editor, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                if let (Some(rgb), Some(custom)) =
                    (focus_model::parse_hex(&text), &editor.panel.custom)
                {
                    let slot = custom.slot;
                    editor.take_color(slot, InkColor::Custom(rgb), window, cx);
                }
            }),
            cx.subscribe_in(&hex, window, |editor, _, _: &Cancelled, window, cx| {
                editor.panel.custom = None;
                window.focus(&editor.focus.clone(), cx);
                cx.notify();
            }),
        ];
        self.panel.custom = Some(Custom {
            slot,
            hue: 210.,
            hex,
            _events: events,
        });
        cx.notify();
    }

    /// The panel, while there is a tool in hand, something picked, or the
    /// caret in a box on a note space.
    pub(super) fn settings_panel(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picked = self.pick_now().or_else(|| self.typing_pick());
        if picked.is_none() && self.draw.is_none() {
            self.panel.custom = None;
            if self.text_tool_on() {
                let rows = self.next_box_rows(theme, cx);
                return Some(panel_column(rows, self.panel_top(), theme));
            }
            return None;
        }
        let shown = self.shown(picked.as_ref(), cx);
        if shown.is_none() && picked.is_none() {
            self.panel.custom = None;
            return None;
        }
        let mut rows: Vec<AnyElement> = vec![];
        if let Some(shown) = &shown {
            if !shown.width_only {
                let name = if shown.drawn || shown.frame {
                    "Stroke"
                } else {
                    "Colour"
                };
                rows.push(self.color_row(name, Slot::Stroke, shown.look.stroke, theme, cx));
                if self.custom_open(Slot::Stroke) {
                    rows.push(self.custom_picker(theme, window, cx));
                }
            }
            if shown.shape {
                rows.push(self.fill_row(shown.look.fill, theme, cx));
                if shown.look.fill != Fill::None {
                    rows.push(self.color_row(
                        "Fill colour",
                        Slot::Fill,
                        shown.look.fill_color,
                        theme,
                        cx,
                    ));
                    if self.custom_open(Slot::Fill) {
                        rows.push(self.custom_picker(theme, window, cx));
                    }
                }
                if shown.look.fill == Fill::Solid {
                    let dir = shown.look.gradient.map(|g| g.dir);
                    rows.push(self.gradient_row(dir, None, theme, cx));
                    if let Some(gradient) = shown.look.gradient {
                        rows.push(self.color_row(
                            "Second colour",
                            Slot::GradientTo,
                            gradient.to,
                            theme,
                            cx,
                        ));
                        if self.custom_open(Slot::GradientTo) {
                            rows.push(self.custom_picker(theme, window, cx));
                        }
                    }
                }
            }
            if !shown.frame {
                rows.push(self.width_row(shown.look.width, theme, cx));
            }
            if shown.drawn {
                rows.push(self.dash_row(shown.look.dash, theme, cx));
                rows.push(self.rough_row(shown.look.rough, theme, cx));
            }
            if shown.corners {
                rows.push(self.corner_row(shown.look.round, theme, cx));
            }
            if let Some(line) = shown.line {
                rows.push(self.line_row(line, theme, cx));
            }
            if let Some((from, to)) = shown.heads {
                rows.push(self.heads_row(from, to, theme, cx));
            }
            if !shown.width_only {
                rows.push(self.opacity_row(shown.look.opacity, theme, cx));
            }
            if let Some(speed) = shown.speed {
                rows.push(self.speed_row(speed, theme, cx));
            }
        }
        if let Some(picked) = &picked {
            rows.extend(self.text_rows(picked, theme, cx));
            rows.extend(self.background_rows(picked, theme, cx));
            rows.extend(self.border_row(picked, theme, cx));
            rows.extend(self.pick_rows(picked, theme, cx));
        }
        Some(panel_column(rows, self.panel_top(), theme))
    }

    /// The box the caret is in on a note space, which the panel shows the
    /// settings of while you type, as if it were picked.
    fn typing_pick(&self) -> Option<Picked> {
        match self.canvas.as_ref().map(|canvas| &canvas.pointer) {
            Some(&super::pointer::Pointer::Editing { textbox }) => Some(Picked::single(textbox)),
            _ => None,
        }
    }

    /// Whether the text tool is on a note space with no caret, where the
    /// panel sets the look of the next box typed.
    fn text_tool_on(&self) -> bool {
        self.text_row && self.canvas.is_some() && !self.pdf && self.selection.is_none()
    }

    /// The rows for the next box typed: its text's colour, size, and
    /// alignment, its background, and its border.
    fn next_box_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let next = self.panel.next;
        let set = |change, cx: &mut Context<Self>| next_click(change, cx);
        let mut rows = text_rows_with(next.text, &set, theme, cx);
        let none = swatch_button(
            "panel-bg-none",
            0,
            "No background",
            theme.raised,
            next.fill.is_none(),
            Some(mark(Mark::Nothing, theme.muted)),
            theme,
        )
        .on_click(next_fill_click(None, cx));
        let colours: Vec<AnyElement> = palette()
            .into_iter()
            .enumerate()
            .map(|(ix, (tint, _, label))| {
                let lit = next.fill == Some(tint);
                swatch_button("panel-bg", ix, label, theme.tint(tint), lit, None, theme)
                    .on_click(next_fill_click(Some(tint), cx))
                    .into_any_element()
            })
            .collect();
        rows.push(titled(
            "Background",
            buttons().child(none).children(colours),
            theme,
        ));
        rows.push(border_row_with(next.border, &set, theme, cx));
        rows
    }

    /// Gives a box just started by typing the look the panel set for it,
    /// in the step that started it. A PDF page doesn't keep a box's look.
    pub(super) fn style_new_box(&mut self, textbox: BoxId, cx: &mut Context<Self>) {
        let next = self.panel.next;
        if next == NextBox::default() || self.pdf {
            return;
        }
        let (space, now) = (self.space, crate::clock::Clock::now(cx));
        let fill = next.fill.map(BoxFill::solid);
        self.library.update(cx, |library, _| {
            library.style_new_box(space, textbox, next.text, fill, next.border, now)
        });
    }

    /// How far down the panel starts: on a note space, under the note's
    /// name and its tag strip in the corner.
    fn panel_top(&self) -> gpui::Pixels {
        match self.canvas.is_some() && !self.pdf {
            true => px(100.),
            false => px(10.),
        }
    }

    /// Whether the custom colour's hex field has the keys.
    pub(super) fn typing_hex(&self, window: &Window, cx: &App) -> bool {
        self
                .panel
                .custom
                .as_ref()
                .is_some_and(|custom| custom.hex.focus_handle(cx).is_focused(window))
    }

    fn custom_open(&self, slot: Slot) -> bool {
        self.panel
            .custom
            .as_ref()
            .is_some_and(|custom| custom.slot == slot)
    }

    fn color_row(
        &self,
        name: &'static str,
        slot: Slot,
        current: InkColor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let probes = |at: &'static str| match slot {
            Slot::Stroke => at,
            Slot::Fill => "panel-fill-color",
            Slot::GradientTo => "panel-gradient-color",
        };
        let swatches = palette()
            .into_iter()
            .enumerate()
            .map(|(ix, (tint, id, label))| {
                let color = InkColor::Tint(tint);
                let lit = same_color(current, color);
                swatch_button(probes(id), ix, label, theme.tint(tint), lit, None, theme)
                    .on_click(cx.listener(move |editor, _, window, cx| {
                        editor.take_color(slot, color, window, cx)
                    }))
                    .into_any_element()
            });
        let (shows, plus) = match current {
            InkColor::Custom(rgb_value) => (rgb_of(rgb_value), None),
            _ => (
                theme.hover,
                Some(
                    div()
                        .font_family(CAPTION_FONT)
                        .text_size(px(10.))
                        .text_color(theme.text)
                        .child(GLYPH_ADD)
                        .into_any_element(),
                ),
            ),
        };
        let custom = matches!(current, InkColor::Custom(_));
        let more =
            swatch_button(
                "panel-custom-color",
                0,
                "Custom colour",
                shows,
                custom || self.custom_open(slot),
                plus,
                theme,
            )
            .on_click(cx.listener(move |editor, _, window, cx| {
                editor.toggle_custom(slot, current, window, cx)
            }));
        titled(name, buttons().children(swatches).child(more), theme)
    }

    /// The colour square, the hues, the hex field, and the colours used
    /// lately.
    fn custom_picker(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(custom) = &self.panel.custom else {
            return div().into_any_element();
        };
        let (slot, hue, hex) = (custom.slot, custom.hue, custom.hex.clone());
        let hue_cells = (0..HUES).map(|ix| {
            let cell_hue = 360. * ix as f32 / HUES as f32;
            let color = hsv(cell_hue, 1., 1.);
            div()
                .id(("panel-hue", ix))
                .flex_1()
                .h(px(12.))
                .bg(rgb_of(color))
                .child(probe("panel-hue", ix))
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, _, cx| {
                    if let Some(custom) = &mut editor.panel.custom {
                        custom.hue = cell_hue;
                        cx.notify();
                    }
                }))
                .into_any_element()
        });
        let square = (0..SQUARE_DOWN).map(|row| {
            let cells = (0..SQUARE_ACROSS).map(move |col| {
                let s = col as f32 / (SQUARE_ACROSS - 1) as f32;
                let v = 1. - row as f32 / (SQUARE_DOWN - 1) as f32;
                (col, row, hsv(hue, s, v))
            });
            div()
                .flex()
                .children(cells.map(|(col, row, color)| {
                    let ix = row * SQUARE_ACROSS + col;
                    div()
                        .id(("panel-square", ix))
                        .flex_1()
                        .h(px(12.))
                        .bg(rgb_of(color))
                        .child(probe("panel-square", ix))
                        .cursor_pointer()
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            editor.take_color(slot, InkColor::Custom(color), window, cx);
                        }))
                        .into_any_element()
                }))
                .into_any_element()
        });
        let recent = draw_prefs::recent(cx);
        let kept = recent.into_iter().enumerate().map(|(ix, color)| {
            swatch_button(
                "panel-recent",
                ix,
                "Recent colour",
                rgb_of(color),
                false,
                None,
                theme,
            )
            .on_click(cx.listener(move |editor, _, window, cx| {
                editor.take_color(slot, InkColor::Custom(color), window, cx)
            }))
            .into_any_element()
        });
        let _ = window;
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(4.))
                    .overflow_hidden()
                    .children(square),
            )
            .child(
                div()
                    .flex()
                    .rounded(px(4.))
                    .overflow_hidden()
                    .children(hue_cells),
            )
            .child(div().relative().child(hex).child(probe("panel-hex", 0)))
            .child(buttons().children(kept))
            .into_any_element()
    }

    fn fill_row(&self, fill: Fill, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(Fill, Mark, &'static str, &'static str); 4] = [
            (Fill::None, Mark::Nothing, "No fill", "panel-fill-none"),
            (Fill::Hatch, Mark::Hatch, "Hatched", "panel-fill-hatch"),
            (
                Fill::Cross,
                Mark::Cross,
                "Cross-hatched",
                "panel-fill-cross",
            ),
            (Fill::Solid, Mark::Solid, "Solid", "panel-fill-solid"),
        ];
        let row = options.into_iter().map(|(each, mark, name, id)| {
            icon_button(id, name, each == fill, mark, theme)
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Fill(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Fill", buttons().children(row), theme)
    }

    /// The ways a gradient may run, and one colour, lit at `dir`. With
    /// `boxes` the buttons set those boxes' backgrounds, and otherwise a
    /// solid fill's gradient.
    fn gradient_row(
        &self,
        dir: Option<GradientDir>,
        boxes: Option<&[focus_model::BoxId]>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let boxes: Option<Vec<focus_model::BoxId>> = boxes.map(<[_]>::to_vec);
        let row = GRADIENTS.into_iter().map(|(each, name, id)| {
            let boxes = boxes.clone();
            let id = match boxes {
                Some(_) => box_probe(id),
                None => id,
            };
            let mark = each.map_or(Mark::Nothing, Mark::Gradient);
            icon_button(id, name, each == dir, mark, theme)
                .on_click(cx.listener(move |editor, _, window, cx| match &boxes {
                    Some(boxes) => {
                        let change = BoxFillChange::Gradient(each);
                        editor.set_box_fill(boxes.clone(), change, window, cx)
                    }
                    None => editor.take_setting(LookChange::Gradient(each), window, cx),
                }))
                .into_any_element()
        });
        titled("Gradient", buttons().children(row), theme)
    }

    /// The background of the picked boxes, from the first of them: its
    /// colour or none, then which way it runs and its second colour.
    fn background_rows(
        &self,
        picked: &Picked,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let doc = self.document(cx);
        let boxes: Vec<focus_model::BoxId> = picked
            .boxes()
            .iter()
            .copied()
            .filter(|id| doc.textbox(*id).is_some())
            .collect();
        let Some(first) = boxes.first().and_then(|id| doc.textbox(*id)) else {
            return vec![];
        };
        let fill: Option<BoxFill> = first.fill();
        let tints = |id: &'static str,
                     lit: Option<Tint>,
                     change: fn(Tint) -> BoxFillChange,
                     cx: &mut Context<Self>| {
            palette()
                .into_iter()
                .enumerate()
                .map(|(ix, (tint, _, label))| {
                    let boxes = boxes.clone();
                    let lit = lit == Some(tint);
                    swatch_button(id, ix, label, theme.tint(tint), lit, None, theme)
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            editor.set_box_fill(boxes.clone(), change(tint), window, cx)
                        }))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };
        let none = {
            let boxes = boxes.clone();
            swatch_button(
                "panel-bg-none",
                0,
                "No background",
                theme.raised,
                fill.is_none(),
                Some(mark(Mark::Nothing, theme.muted)),
                theme,
            )
            .on_click(cx.listener(move |editor, _, window, cx| {
                let change = BoxFillChange::Color(None);
                editor.set_box_fill(boxes.clone(), change, window, cx)
            }))
        };
        let colours = tints(
            "panel-bg",
            fill.map(|fill| fill.color),
            |tint| BoxFillChange::Color(Some(tint)),
            cx,
        );
        let mut rows = vec![titled(
            "Background",
            buttons().child(none).children(colours),
            theme,
        )];
        if let Some(fill) = fill {
            let dir = fill.gradient.map(|(_, dir)| dir);
            rows.push(self.gradient_row(dir, Some(&boxes), theme, cx));
            if let Some((to, _)) = fill.gradient {
                let row = tints("panel-bg-to", Some(to), BoxFillChange::To, cx);
                rows.push(titled("Second colour", buttons().children(row), theme));
            }
        }
        rows
    }

    /// The picked boxes that hold text, which an image box doesn't.
    fn text_boxes(&self, picked: &Picked, cx: &App) -> Vec<BoxId> {
        let doc = self.document(cx);
        picked
            .boxes()
            .iter()
            .copied()
            .filter(|id| {
                doc.box_blocks(*id).is_some_and(|mut run| {
                    run.any(|ix| doc.get(ix).is_some_and(|block| !block.kind().is_image()))
                })
            })
            .collect()
    }

    /// The colour, size, and alignment of the text of the picked boxes,
    /// lit from the first of them.
    fn text_rows(&self, picked: &Picked, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let boxes = self.text_boxes(picked, cx);
        let Some(text) = boxes
            .first()
            .and_then(|id| self.document(cx).textbox(*id))
            .map(focus_model::TextBox::text)
        else {
            return vec![];
        };
        let set = |change, cx: &mut Context<Self>| look_click(boxes.clone(), change, cx);
        text_rows_with(text, &set, theme, cx)
    }

    /// The border of every picked box, image boxes too, lit from the first
    /// of them: none, or a colour.
    fn border_row(
        &self,
        picked: &Picked,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let doc = self.document(cx);
        let boxes: Vec<BoxId> = picked
            .boxes()
            .iter()
            .copied()
            .filter(|id| doc.textbox(*id).is_some())
            .collect();
        let border = doc.textbox(*boxes.first()?)?.border();
        let set = |change, cx: &mut Context<Self>| look_click(boxes.clone(), change, cx);
        Some(border_row_with(border, &set, theme, cx))
    }

    /// Changes the look of `boxes` as one undo step. At a new text size, a
    /// box that fit its text fits it again, and a shape's label is sized
    /// and centred again, in the same step.
    fn set_box_look(
        &mut self,
        boxes: Vec<BoxId>,
        change: BoxLookChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (labels, fitting): (Vec<BoxId>, Vec<BoxId>) = match change {
            BoxLookChange::TextSize(_) => {
                let doc = self.document(cx);
                let (labels, rest): (Vec<BoxId>, Vec<BoxId>) = boxes
                    .iter()
                    .partition(|id| focus_model::label_shape(doc, **id).is_some());
                let fitting = rest.into_iter().filter(|id| self.fits_text(*id, cx));
                (labels, fitting.collect())
            }
            _ => (vec![], vec![]),
        };
        self.begin_input();
        let at = self.canvas_selected();
        if !self.commit(at, Edit::SetBoxLook { boxes, change }, window, cx) {
            return;
        }
        for id in fitting {
            self.fit_box(id, window, cx);
        }
        for id in labels {
            self.centre_box_label(id, window, cx);
        }
    }

    /// Changes one setting of the background of `boxes`.
    fn set_box_fill(
        &mut self,
        boxes: Vec<focus_model::BoxId>,
        change: BoxFillChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input();
        let at = self.canvas_selected();
        self.commit(at, Edit::SetBoxFill { boxes, change }, window, cx);
    }

    fn width_row(&self, width: InkWidth, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(InkWidth, f32, &'static str, &'static str); 3] = [
            (InkWidth::Fine, 1.5, "Thin", "bar-thin"),
            (InkWidth::Medium, 3., "Medium", "bar-medium"),
            (InkWidth::Bold, 5., "Thick", "bar-thick"),
        ];
        let row = options.into_iter().map(|(each, thick, name, id)| {
            icon_button(id, name, each == width, Mark::Width(thick), theme)
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Width(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Width", buttons().children(row), theme)
    }

    fn dash_row(&self, dash: Dash, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(Dash, &'static str, &'static str); 3] = [
            (Dash::Solid, "Solid line", "panel-dash-solid"),
            (Dash::Dashed, "Dashed line", "panel-dash-dashed"),
            (Dash::Dotted, "Dotted line", "panel-dash-dotted"),
        ];
        let row = options.into_iter().map(|(each, name, id)| {
            icon_button(id, name, each == dash, Mark::Dash(each), theme)
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Dash(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Style", buttons().children(row), theme)
    }

    fn rough_row(&self, rough: Rough, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(Rough, &'static str, &'static str); 3] = [
            (Rough::None, "No hand-drawn look", "panel-rough-none"),
            (Rough::Some, "Slightly hand-drawn", "panel-rough-some"),
            (Rough::Full, "Rough", "panel-rough-full"),
        ];
        let row = options.into_iter().map(|(each, name, id)| {
            icon_button(id, name, each == rough, Mark::Rough(each), theme)
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Rough(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Hand-drawn", buttons().children(row), theme)
    }

    fn corner_row(&self, round: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(bool, &'static str, &'static str); 2] = [
            (false, "Sharp corners", "panel-corner-sharp"),
            (true, "Rounded corners", "panel-corner-round"),
        ];
        let row = options.into_iter().map(|(each, name, id)| {
            icon_button(id, name, each == round, Mark::Corner(each), theme)
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Round(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Corners", buttons().children(row), theme)
    }

    fn line_row(&self, line: LineStyle, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(LineStyle, &'static str, &'static str); 3] = [
            (LineStyle::Straight, "Straight", "panel-line-straight"),
            (LineStyle::Curve, "Curved", "panel-line-curve"),
            (LineStyle::Elbow, "Elbowed", "panel-line-elbow"),
        ];
        let row = options.into_iter().map(|(each, name, id)| {
            icon_button(id, name, each == line, Mark::Path(each), theme)
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Line(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Path", buttons().children(row), theme)
    }

    fn heads_row(&self, from: Head, to: Head, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let flip = |head: Head| match head {
            Head::None => Head::Arrow,
            Head::Arrow => Head::None,
        };
        let start = icon_button(
            "panel-head-start",
            "Arrowhead at the start",
            from == Head::Arrow,
            Mark::Head { start: true },
            theme,
        )
        .on_click(cx.listener(move |editor, _, window, cx| {
            let change = LookChange::Heads {
                from: flip(from),
                to,
            };
            editor.take_setting(change, window, cx)
        }));
        let end = icon_button(
            "panel-head-end",
            "Arrowhead at the end",
            to == Head::Arrow,
            Mark::Head { start: false },
            theme,
        )
        .on_click(cx.listener(move |editor, _, window, cx| {
            let change = LookChange::Heads { from, to: flip(to) };
            editor.take_setting(change, window, cx)
        }));
        titled("Arrowheads", buttons().child(start).child(end), theme)
    }

    /// The opacity as a stepped slider: a track of five steps, lit up to
    /// the one it is at, with the number beside its name.
    fn opacity_row(&self, opacity: u8, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let names: [&'static str; 5] = [
            "Opacity 20%",
            "Opacity 40%",
            "Opacity 60%",
            "Opacity 80%",
            "Opacity 100%",
        ];
        // Quiet colours, so a full track doesn't shout over the rest.
        let (on, off) = (theme.muted, theme.border);
        let steps = OPACITIES
            .into_iter()
            .zip(names)
            .enumerate()
            .map(|(ix, (each, name))| {
                let filled = each <= opacity;
                keys::tab_stop(
                    keys::keep_keys_on_click(div().id(("panel-opacity", ix))),
                    Role::Button,
                    name,
                    theme,
                )
                .when(each == opacity, |step| step.aria_toggled(Toggled::True))
                .relative()
                .flex()
                .flex_1()
                .items_center()
                .h(px(16.))
                .rounded(px(3.))
                .tooltip(move |_, cx| cx.new(|_| PanelTip(name)).into())
                .child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded(px(2.))
                        .bg(if filled { on } else { off })
                        .hover(move |s| s.h(px(6.))),
                )
                .child(probe("panel-opacity", ix))
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Opacity(each), window, cx)
                }))
                .into_any_element()
            });
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child("Opacity")
                    .child(format!("{opacity}%")),
            )
            .child(div().flex().gap(px(3.)).children(steps))
            .into_any_element()
    }

    /// Whether the pen's width follows its speed, as a small switch.
    fn speed_row(&self, speed: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hover = theme.hover;
        keys::tab_stop(
            keys::keep_keys_on_click(div().id("panel-speed")),
            Role::Button,
            "Vary the pen's width with its speed",
            theme,
        )
        .when(speed, |row| row.aria_toggled(Toggled::True))
        .relative()
        .flex()
        .items_center()
        .justify_between()
        .h(px(24.))
        .px(px(4.))
        .mx(px(-4.))
        .rounded(px(6.))
        .hover(move |s| s.bg(hover))
        .text_size(px(12.))
        .text_color(theme.text)
        .tooltip(|_, cx| {
            cx.new(|_| PanelTip("Vary the pen's width with its speed"))
                .into()
        })
        .child("Width follows speed")
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .when(speed, |track| track.justify_end())
                .w(px(24.))
                .h(px(14.))
                .p(px(2.))
                .rounded(px(7.))
                .bg(if speed { theme.accent } else { theme.border })
                .child(div().size(px(10.)).rounded(px(5.)).bg(theme.on_accent)),
        )
        .child(probe("panel-speed", 0))
        .on_click(cx.listener(move |editor, _, _, cx| editor.set_speed(!speed, cx)))
        .into_any_element()
    }
    /// The commands that act on a pick: its layer, how it lines up when
    /// there is more than one thing, and the rest.
    /// Align and spread, for a pick of two things or more. Stacking,
    /// grouping, duplicating, and deleting are in the right-click menu and
    /// on their keys.
    fn pick_rows(&self, picked: &Picked, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = picked.count();
        let aligns = |row: [(Align, &'static str, &'static str); 3], cx: &mut Context<Self>| {
            row.into_iter()
                .map(|(each, name, id)| {
                    icon_button(id, name, false, Mark::Align(each), theme)
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            editor.align_pick(each, window, cx)
                        }))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };
        let spread = |across: bool, cx: &mut Context<Self>| {
            let (name, id) = match across {
                true => ("Spread across", "panel-spread-across"),
                false => ("Spread down", "panel-spread-down"),
            };
            (count > 2).then(|| {
                icon_button(id, name, false, Mark::Spread { across }, theme).on_click(
                    cx.listener(move |editor, _, window, cx| {
                        editor.spread_pick(across, window, cx)
                    }),
                )
            })
        };
        let align = (count > 1).then(|| {
            let across = aligns(
                [
                    (Align::Left, "Align left", "panel-align-left"),
                    (Align::Centre, "Align centre", "panel-align-centre"),
                    (Align::Right, "Align right", "panel-align-right"),
                ],
                cx,
            );
            let down = aligns(
                [
                    (Align::Top, "Align top", "panel-align-top"),
                    (Align::Middle, "Align middle", "panel-align-middle"),
                    (Align::Bottom, "Align bottom", "panel-align-bottom"),
                ],
                cx,
            );
            titled(
                "Align",
                div()
                    .flex()
                    .flex_col()
                    .gap(GAP)
                    .child(buttons().children(across).children(spread(true, cx)))
                    .child(buttons().children(down).children(spread(false, cx))),
                theme,
            )
        });
        align.map(|align| {
            div()
                .pt(px(10.))
                .border_t_1()
                .border_color(theme.border)
                .child(align)
                .into_any_element()
        })
    }
}

/// What a button does when it is pressed.
type OnClick = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// What a press on a button of a box's look does: it changes `boxes`.
/// The text rows of the panel: the colour, size, and alignment of `text`,
/// each button handing its change to `set`.
fn text_rows_with(
    text: BoxText,
    set: &dyn Fn(BoxLookChange, &mut Context<DocumentEditor>) -> OnClick,
    theme: &Theme,
    cx: &mut Context<DocumentEditor>,
) -> Vec<AnyElement> {
    let colours: Vec<AnyElement> = palette()
        .into_iter()
        .enumerate()
        .map(|(ix, (tint, _, label))| {
            let lit = text.color == tint;
            let click = set(BoxLookChange::TextColor(tint), cx);
            swatch_button(
                "panel-text-color",
                ix,
                label,
                theme.tint(tint),
                lit,
                None,
                theme,
            )
            .on_click(click)
            .into_any_element()
        })
        .collect();
    let sizes: [(&'static str, &'static str, &'static str); 4] = [
        ("S", "Small text", "panel-size-s"),
        ("M", "Medium text", "panel-size-m"),
        ("L", "Large text", "panel-size-l"),
        ("XL", "Extra large text", "panel-size-xl"),
    ];
    let sizes: Vec<AnyElement> = TextSize::ALL
        .into_iter()
        .zip(sizes)
        .map(|(each, (letters, name, id))| {
            let click = set(BoxLookChange::TextSize(each), cx);
            icon_button(id, name, each == text.size, Mark::Letters(letters), theme)
                .on_click(click)
                .into_any_element()
        })
        .collect();
    let aligns: [(&'static str, &'static str); 3] = [
        ("Text on the left", "panel-text-left"),
        ("Text in the centre", "panel-text-centre"),
        ("Text on the right", "panel-text-right"),
    ];
    let aligns: Vec<AnyElement> = TextAlign::ALL
        .into_iter()
        .zip(aligns)
        .map(|(each, (name, id))| {
            let click = set(BoxLookChange::TextAlign(each), cx);
            icon_button(id, name, each == text.align, Mark::TextAlign(each), theme)
                .on_click(click)
                .into_any_element()
        })
        .collect();
    vec![
        titled("Text colour", buttons().children(colours), theme),
        titled("Size", buttons().children(sizes), theme),
        titled("Text align", buttons().children(aligns), theme),
    ]
}

/// The border row: none, or a colour, lit at `border`, each button handing
/// its change to `set`.
fn border_row_with(
    border: Option<Tint>,
    set: &dyn Fn(BoxLookChange, &mut Context<DocumentEditor>) -> OnClick,
    theme: &Theme,
    cx: &mut Context<DocumentEditor>,
) -> AnyElement {
    let none = swatch_button(
        "panel-border-none",
        0,
        "No border",
        theme.raised,
        border.is_none(),
        Some(mark(Mark::Nothing, theme.muted)),
        theme,
    )
    .on_click(set(BoxLookChange::Border(None), cx))
    .into_any_element();
    let colours: Vec<AnyElement> = palette()
        .into_iter()
        .enumerate()
        .map(|(ix, (tint, _, label))| {
            let lit = border == Some(tint);
            swatch_button("panel-border", ix, label, theme.tint(tint), lit, None, theme)
                .on_click(set(BoxLookChange::Border(Some(tint)), cx))
                .into_any_element()
        })
        .collect();
    titled("Border", buttons().child(none).children(colours), theme)
}

/// A button that sets one thing of the next box's look.
fn next_click(change: BoxLookChange, cx: &mut Context<DocumentEditor>) -> OnClick {
    Box::new(cx.listener(move |editor, _, _, cx| {
        let next = &mut editor.panel.next;
        match change {
            BoxLookChange::Border(border) => next.border = border,
            _ => next.text = change.applied(next.text),
        }
        cx.notify();
    }))
}

/// A button that sets the next box's background.
fn next_fill_click(fill: Option<Tint>, cx: &mut Context<DocumentEditor>) -> OnClick {
    Box::new(cx.listener(move |editor, _, _, cx| {
        editor.panel.next.fill = fill;
        cx.notify();
    }))
}

fn look_click(
    boxes: Vec<BoxId>,
    change: BoxLookChange,
    cx: &mut Context<DocumentEditor>,
) -> OnClick {
    Box::new(cx.listener(move |editor, _, window, cx| {
        editor.set_box_look(boxes.clone(), change, window, cx)
    }))
}

/// The panel's frame, at the left edge of the note, around `rows`. It is
/// as tall as what it holds, and scrolls when that is taller than the
/// pane. It paints after the rest of the pane, so the note's name and
/// tags, which float over the editor, stay under it.
fn panel_column(rows: Vec<AnyElement>, top: gpui::Pixels, theme: &Theme) -> AnyElement {
    let panel = div()
        .id("draw-panel")
        .role(Role::Group)
        .aria_label("Drawing settings")
        .absolute()
        .left(px(10.))
        .top(top)
        .bottom(px(36.))
        .w(WIDTH)
        .flex()
        .flex_col()
        .items_start()
        .child(
            div()
                .id("draw-panel-column")
                .flex()
                .flex_col()
                .w_full()
                .max_h_full()
                .overflow_y_scroll()
                .gap(px(10.))
                .p(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .shadow_sm()
                .cursor_default()
                .occlude()
                .font_family(UI_FONT)
                .text_size(px(12.))
                .text_color(theme.muted)
                .children(rows),
        );
    gpui::deferred(panel).into_any_element()
}

/// The hexagon of hue, saturation, and value, as red, green, and blue.
fn hsv(hue: f32, saturation: f32, value: f32) -> [u8; 3] {
    let c = value * saturation;
    let h = (hue.rem_euclid(360.)) / 60.;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = value - c;
    [r + m, g + m, b + m].map(|v| (v * 255.).round() as u8)
}

fn rgb_of([r, g, b]: [u8; 3]) -> Hsla {
    rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)).into()
}

/// Whether a stored colour is the palette colour `palette` shows as, the
/// text's colour being what ink has always called `Ink`.
fn same_color(stored: InkColor, palette: InkColor) -> bool {
    stored == palette
        || (palette == InkColor::Tint(Tint::Text) && stored == InkColor::Ink)
        || (palette == InkColor::Tint(Tint::Tag(TagColor::Red)) && stored == InkColor::Red)
        || (palette == InkColor::Tint(Tint::Tag(TagColor::Blue)) && stored == InkColor::Blue)
        || (palette == InkColor::Tint(Tint::Tag(TagColor::Green)) && stored == InkColor::Green)
}

/// A gradient button's probe when it sets a box's background.
fn box_probe(id: &'static str) -> &'static str {
    match id {
        "panel-gradient-none" => "panel-bg-gradient-none",
        "panel-gradient-down" => "panel-bg-gradient-down",
        "panel-gradient-right" => "panel-bg-gradient-right",
        "panel-gradient-down-right" => "panel-bg-gradient-down-right",
        "panel-gradient-up-right" => "panel-bg-gradient-up-right",
        other => other,
    }
}

/// A labelled section of the panel: its name, small and quiet, over its
/// buttons.
fn titled(name: &'static str, row: impl IntoElement, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().text_size(px(11.)).text_color(theme.muted).child(name))
        .child(row)
        .into_any_element()
}

/// A row of buttons or swatches, which runs on to a second line when it is
/// wider than the panel.
fn buttons() -> gpui::Div {
    div().flex().flex_wrap().gap(GAP)
}

/// A button's tooltip: its name.
struct PanelTip(&'static str);

impl Render for PanelTip {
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
            .child(self.0)
    }
}

/// A colour to pick: a small rounded square in a button's cell, ringed in
/// the accent colour when it is the colour now. `mark` shows on it.
fn swatch_button(
    id: &'static str,
    ix: usize,
    name: &'static str,
    color: Hsla,
    lit: bool,
    mark: Option<AnyElement>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(
        keys::keep_keys_on_click(div().id((id, ix))),
        Role::Button,
        name,
        theme,
    )
    .when(lit, |button| button.aria_toggled(Toggled::True))
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(BUTTON)
    .rounded(px(7.))
    .border_2()
    .border_color(if lit {
        theme.accent
    } else {
        gpui::transparent_black()
    })
    .when(!lit, move |button| button.hover(move |s| s.bg(hover)))
    .tooltip(move |_, cx| cx.new(|_| PanelTip(name)).into())
    .child(
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(SWATCH)
            .rounded(px(5.))
            .border_1()
            .border_color(theme.border)
            .bg(color)
            .children(mark),
    )
    .child(probe(
        id,
        if matches!(
            id,
            "panel-fill-color"
                | "panel-recent"
                | "panel-gradient-color"
                | "panel-bg"
                | "panel-bg-to"
                | "panel-text-color"
                | "panel-border"
        ) {
            ix
        } else {
            0
        },
    ))
}

/// A small square button with an icon, named in its tooltip and to a
/// screen reader. A lit one, the setting now, takes the accent colour.
fn icon_button(
    id: &'static str,
    name: &'static str,
    lit: bool,
    icon: Mark,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    // As the toolbar's: quiet until it is the setting now.
    let color = if lit { theme.accent } else { theme.muted };
    keys::tab_stop(
        keys::keep_keys_on_click(div().id(ElementId::Name(format!("{id}-{name}").into()))),
        Role::Button,
        name,
        theme,
    )
    .when(lit, |button| button.aria_toggled(Toggled::True))
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(BUTTON)
    .rounded(px(6.))
    .when(lit, |button| button.bg(theme.accent_soft))
    .when(!lit, move |button| button.hover(move |s| s.bg(hover)))
    .tooltip(move |_, cx| cx.new(|_| PanelTip(name)).into())
    .child(mark(icon, color))
    .child(probe(id, 0))
}

/// What a button of the panel shows.
#[derive(Clone, Copy)]
enum Mark {
    /// None: a ring with a stroke through it.
    Nothing,
    Hatch,
    Cross,
    Solid,
    /// A line this thick.
    Width(f32),
    Dash(Dash),
    Rough(Rough),
    /// Rounded or not.
    Corner(bool),
    Path(LineStyle),
    Head {
        start: bool,
    },
    Gradient(GradientDir),
    Align(Align),
    Spread {
        across: bool,
    },
    /// A text size's letters.
    Letters(&'static str),
    /// Three rows of text lined up as a box's text is.
    TextAlign(TextAlign),
}

/// What paints one icon: its centre, and the colour it is in.
struct Pen<'a> {
    centre: Point<Pixels>,
    color: Hsla,
    window: &'a mut Window,
}

type At<'a> = &'a dyn Fn(f32, f32) -> Point<Pixels>;
/// A point of an icon, in pixels from its centre.
type Xy = (f32, f32);

impl Pen<'_> {
    fn paint(&mut self, mut path: PathBuilder, build: impl FnOnce(At<'_>, &mut PathBuilder)) {
        let c = self.centre;
        let at = move |x: f32, y: f32| point(c.x + px(x), c.y + px(y));
        build(&at, &mut path);
        if let Ok(path) = path.build() {
            self.window.paint_path(path, self.color);
        }
    }

    /// A line `width` thick through `points`, back to the first with
    /// `closed`.
    fn line(&mut self, width: f32, points: &[(f32, f32)], closed: bool) {
        self.paint(PathBuilder::stroke(px(width)), |at, path| {
            let mut points = points.iter();
            if let Some(&(x, y)) = points.next() {
                path.move_to(at(x, y));
            }
            for &(x, y) in points {
                path.line_to(at(x, y));
            }
            if closed {
                path.close();
            }
        });
    }

    /// A curve `width` thick from `from` through quadratic `(to, control)`
    /// steps.
    fn curve(&mut self, width: f32, from: Xy, steps: &[(Xy, Xy)]) {
        self.paint(PathBuilder::stroke(px(width)), |at, path| {
            path.move_to(at(from.0, from.1));
            for &((x, y), (cx, cy)) in steps {
                path.curve_to(at(x, y), at(cx, cy));
            }
        });
    }

    fn rect(&mut self, width: f32, [x0, y0, x1, y1]: [f32; 4]) {
        self.line(width, &[(x0, y0), (x1, y0), (x1, y1), (x0, y1)], true);
    }

    fn fill_rect(&mut self, [x0, y0, x1, y1]: [f32; 4]) {
        self.paint(PathBuilder::fill(), |at, path| {
            path.move_to(at(x0, y0));
            path.line_to(at(x1, y0));
            path.line_to(at(x1, y1));
            path.line_to(at(x0, y1));
            path.close();
        });
    }

    fn dot(&mut self, x: f32, y: f32, r: f32) {
        self.paint(PathBuilder::fill(), |at, path| {
            let on = |k: usize| {
                let a = std::f32::consts::TAU * k as f32 / 12.;
                at(x + r * a.cos(), y + r * a.sin())
            };
            path.move_to(on(0));
            for k in 1..12 {
                path.line_to(on(k));
            }
            path.close();
        });
    }

    fn ring(&mut self, width: f32, r: f32) {
        let points: Vec<(f32, f32)> = (0..28)
            .map(|k| {
                let a = std::f32::consts::TAU * k as f32 / 28.;
                (r * a.cos(), r * a.sin())
            })
            .collect();
        self.line(width, &points, true);
    }
}

/// A drawn icon, 16 px square, painted by `paint` around its centre.
fn drawn(color: Hsla, paint: impl FnOnce(&mut Pen<'_>) + 'static) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let mut pen = Pen {
                centre: bounds.center(),
                color,
                window,
            };
            paint(&mut pen);
        },
    )
    .size(px(16.))
    .into_any_element()
}
/// The icon for `icon`, in `color`.
fn mark(icon: Mark, color: Hsla) -> AnyElement {
    const S: f32 = 5.5;
    match icon {
        Mark::Nothing => drawn(color, |pen| {
            pen.ring(1.25, 5.5);
            pen.line(1.25, &[(-3.9, 3.9), (3.9, -3.9)], false);
        }),
        Mark::Hatch | Mark::Cross => drawn(color, move |pen| {
            pen.rect(1.25, [-S, -S, S, S]);
            for c in [-3.7, 0., 3.7] {
                let (x0, x1) = (f32::max(-S, c - S), f32::min(S, c + S));
                pen.line(1., &[(x0, c - x0), (x1, c - x1)], false);
            }
            if matches!(icon, Mark::Cross) {
                for c in [-3.7, 0., 3.7] {
                    let (x0, x1) = (f32::max(-S, c - S), f32::min(S, c + S));
                    pen.line(1., &[(x0, x0 - c), (x1, x1 - c)], false);
                }
            }
        }),
        Mark::Solid => drawn(color, |pen| {
            pen.fill_rect([-S - 0.5, -S - 0.5, S + 0.5, S + 0.5])
        }),
        Mark::Width(thick) => div()
            .w(px(16.))
            .h(px(thick))
            .rounded_full()
            .bg(color)
            .into_any_element(),
        Mark::Dash(dash) => drawn(color, move |pen| match dash {
            Dash::Solid => pen.line(2., &[(-8., 0.), (8., 0.)], false),
            Dash::Dashed => {
                for x in [-8., -2., 4.] {
                    pen.line(2., &[(x, 0.), (x + 4., 0.)], false);
                }
            }
            Dash::Dotted => {
                for x in [-6.5, -2.2, 2.2, 6.5] {
                    pen.dot(x, 0., 1.2);
                }
            }
        }),
        Mark::Rough(rough) => drawn(color, move |pen| match rough {
            Rough::None => pen.curve(1.5, (-7., 5.), &[((7., -5.), (-6., -6.))]),
            Rough::Some => pen.curve(
                1.5,
                (-7., 4.),
                &[
                    ((-2., -1.), (-5., -4.)),
                    ((3., 1.), (0., 4.)),
                    ((7., -4.), (6., -1.)),
                ],
            ),
            // Two loose strokes over each other, as a rough line is drawn.
            Rough::Full => {
                pen.curve(
                    1.25,
                    (-7., 2.),
                    &[
                        ((-2., -3.), (-5., -5.)),
                        ((3., -1.), (0., 2.)),
                        ((7., -5.), (6., -4.)),
                    ],
                );
                pen.curve(
                    1.,
                    (-7., 5.),
                    &[
                        ((-1., 1.), (-4., -1.)),
                        ((4., 2.), (2., 4.)),
                        ((7., -2.), (6., 0.)),
                    ],
                );
            }
        }),
        Mark::Corner(round) => drawn(color, move |pen| match round {
            false => pen.line(1.5, &[(-5., 7.), (-5., -5.), (7., -5.)], false),
            true => pen.curve(
                1.5,
                (-5., 7.),
                &[
                    ((-5., 1.), (-5., 4.)),
                    ((1., -5.), (-5., -5.)),
                    ((7., -5.), (4., -5.)),
                ],
            ),
        }),
        Mark::Path(line) => drawn(color, move |pen| match line {
            LineStyle::Straight => pen.line(1.5, &[(-6., 6.), (6., -6.)], false),
            LineStyle::Curve => pen.curve(
                1.5,
                (-6., 6.),
                &[((0., 0.), (-6., 0.)), ((6., -6.), (6., 0.))],
            ),
            LineStyle::Elbow => pen.line(1.5, &[(-7., 5.), (0., 5.), (0., -5.), (7., -5.)], false),
        }),
        Mark::Head { start } => drawn(color, move |pen| {
            let s = if start { -1. } else { 1. };
            pen.line(1.5, &[(-7., 0.), (7., 0.)], false);
            pen.line(1.5, &[(s * 2.5, -4.5), (s * 7., 0.), (s * 2.5, 4.5)], false);
        }),
        Mark::Gradient(dir) => div()
            .size(px(13.))
            .rounded(px(3.))
            .border_1()
            .border_color(color)
            .bg(super::surface::gradient(
                dir,
                [13., 13.],
                color,
                color.opacity(0.),
            ))
            .into_any_element(),
        Mark::Align(align) => drawn(color, move |pen| {
            // Drawn as lining up on the left, middle, or right, then turned
            // for the top, middle, or bottom.
            let (along, turn) = match align {
                Align::Left => (-1, false),
                Align::Centre => (0, false),
                Align::Right => (1, false),
                Align::Top => (-1, true),
                Align::Middle => (0, true),
                Align::Bottom => (1, true),
            };
            let flip = |[x0, y0, x1, y1]: [f32; 4]| match turn {
                false => [x0, y0, x1, y1],
                true => [y0, x0, y1, x1],
            };
            let (long, short) = match along {
                -1 => ([-4.5, -5., 6., -1.5], [-4.5, 1.5, 1.5, 5.]),
                1 => ([-6., -5., 4.5, -1.5], [-1.5, 1.5, 4.5, 5.]),
                _ => ([-6., -5., 6., -1.5], [-3.5, 1.5, 3.5, 5.]),
            };
            pen.rect(1.25, flip(long));
            pen.rect(1.25, flip(short));
            let x = along as f32 * 7.;
            let [x0, y0, x1, y1] = flip([x, -7., x, 7.]);
            pen.line(1.25, &[(x0, y0), (x1, y1)], false);
        }),
        Mark::Letters(letters) => div()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .child(letters)
            .into_any_element(),
        Mark::TextAlign(align) => drawn(color, move |pen| {
            for (y, long) in [(-5., 14.), (0., 9.), (5., 12.)] {
                let x0 = match align {
                    TextAlign::Left => -7.,
                    TextAlign::Centre => -long / 2.,
                    TextAlign::Right => 7. - long,
                };
                pen.line(1.5, &[(x0, y), (x0 + long, y)], false);
            }
        }),
        Mark::Spread { across } => drawn(color, move |pen| {
            let flip = |[x0, y0, x1, y1]: [f32; 4]| match across {
                true => [x0, y0, x1, y1],
                false => [y0, x0, y1, x1],
            };
            for x in [-7., 7.] {
                let [x0, y0, x1, y1] = flip([x, -6., x, 6.]);
                pen.line(1.25, &[(x0, y0), (x1, y1)], false);
            }
            pen.rect(1.25, flip([-2.5, -4., 2.5, 4.]));
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_corners_of_the_hue_circle_are_the_primary_colours() {
        assert_eq!(hsv(0., 1., 1.), [255, 0, 0]);
        assert_eq!(hsv(120., 1., 1.), [0, 255, 0]);
        assert_eq!(hsv(240., 1., 1.), [0, 0, 255]);
        assert_eq!(hsv(60., 1., 1.), [255, 255, 0]);
        assert_eq!(hsv(0., 0., 1.), [255, 255, 255], "no saturation is white");
        assert_eq!(hsv(210., 1., 0.), [0, 0, 0], "no value is black");
    }

    #[test]
    fn the_palette_lights_the_ink_a_stroke_already_has() {
        assert!(same_color(InkColor::Ink, InkColor::Tint(Tint::Text)));
        assert!(same_color(
            InkColor::Red,
            InkColor::Tint(Tint::Tag(TagColor::Red))
        ));
        assert!(!same_color(
            InkColor::Red,
            InkColor::Tint(Tint::Tag(TagColor::Blue))
        ));
    }
}
