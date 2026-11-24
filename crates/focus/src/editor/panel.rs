//! The drawing settings panel: a floating column at the left edge of the
//! note, clear of the top toolbar and the undo and zoom column at the right.
//! It shows what the tool in hand draws with, or the settings of what is
//! picked, and with a pick the commands that act on it.

use focus_model::{
    BoxFill, BoxFillChange, Dash, Edit, Fill, Gradient, GradientDir, Head, InkColor, InkWidth,
    Layout, LineStyle, Look, LookChange, Reorder, Rough, TagColor, Tint, second_color,
};
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Hsla, Role, Subscription, Window, div, prelude::*,
    px, rgb,
};

use super::DocumentEditor;
use super::draw_prefs;
use super::ink::Tool;
use super::picks::Align;
use super::pointer::Picked;
use crate::keys;
use crate::platform::{CAPTION_FONT, UI_FONT};
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

const WIDTH: gpui::Pixels = px(188.);
const SWATCH: gpui::Pixels = px(16.);
const BUTTON: gpui::Pixels = px(26.);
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
const GRADIENTS: [(Option<GradientDir>, &str, &str, &str); 5] = [
    (None, "\u{2205}", "One colour", "panel-gradient-none"),
    (
        Some(GradientDir::Down),
        "\u{2193}",
        "Gradient down",
        "panel-gradient-down",
    ),
    (
        Some(GradientDir::Right),
        "\u{2192}",
        "Gradient to the right",
        "panel-gradient-right",
    ),
    (
        Some(GradientDir::DownRight),
        "\u{2198}",
        "Gradient from the top left",
        "panel-gradient-down-right",
    ),
    (
        Some(GradientDir::UpRight),
        "\u{2197}",
        "Gradient from the bottom left",
        "panel-gradient-up-right",
    ),
];

/// The panel's own state, which lasts as long as its editor.
#[derive(Default)]
pub struct Panel {
    /// The custom colour picker, while it is open.
    custom: Option<Custom>,
    /// The Place fields, once a pick has shown them.
    pub(super) place: Option<super::place::Place>,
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
    /// Shapes have a fill and corners.
    shape: bool,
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

    /// The panel, while there is a tool in hand or something drawn picked.
    pub(super) fn settings_panel(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picked = self.pick_now();
        // Boxes alone keep the floating bar they have always had for their
        // border, and the panel shows only where they are and their
        // background.
        let boxes_only = picked.as_ref().is_some_and(Picked::only_boxes);
        if picked.is_none() && self.draw.is_none() {
            self.panel.custom = None;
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
                rows.push(self.color_row("Colour", Slot::Stroke, shown.look.stroke, theme, cx));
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
            if shown.shape && !shown.frame {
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
            if self.canvas.is_some()
                && let Some(place) = self.place_rows(picked, theme, window, cx)
            {
                rows.insert(0, place);
            }
            rows.extend(self.background_rows(picked, theme, cx));
            if !boxes_only {
                rows.push(self.pick_rows(picked, theme, cx));
            }
        }
        Some(panel_column(rows, self.panel_top(), theme))
    }

    /// How far down the panel starts: on a note space, under the note's
    /// name and its tag strip in the corner.
    fn panel_top(&self) -> gpui::Pixels {
        match self.canvas.is_some() && !self.pdf {
            true => px(100.),
            false => px(10.),
        }
    }

    /// Whether the custom colour's hex field or a Place field has the keys.
    pub(super) fn typing_hex(&self, window: &Window, cx: &App) -> bool {
        self.typing_place(window, cx)
            || self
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
                swatch_button(probes(id), ix, label, theme.tint(tint), lit, theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |editor, _, window, cx| {
                        editor.take_color(slot, color, window, cx)
                    }))
                    .into_any_element()
            });
        let custom = matches!(current, InkColor::Custom(_));
        let shows = match current {
            InkColor::Custom(rgb_value) => rgb_of(rgb_value),
            _ => theme.hover,
        };
        let more =
            swatch_button(
                "panel-custom-color",
                0,
                "Custom colour",
                shows,
                custom,
                theme,
            )
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(10.))
                    .text_color(theme.text)
                    .child("\u{E710}"),
            )
            .cursor_pointer()
            .on_click(cx.listener(move |editor, _, window, cx| {
                editor.toggle_custom(slot, current, window, cx)
            }));
        titled(
            name,
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(swatches)
                .child(more),
            theme,
        )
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
                theme,
            )
            .cursor_pointer()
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
                    .rounded(px(3.))
                    .overflow_hidden()
                    .children(square),
            )
            .child(
                div()
                    .flex()
                    .rounded(px(3.))
                    .overflow_hidden()
                    .children(hue_cells),
            )
            .child(div().relative().child(hex).child(probe("panel-hex", 0)))
            .child(div().flex().flex_wrap().gap(px(4.)).children(kept))
            .into_any_element()
    }

    fn fill_row(&self, fill: Fill, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(Fill, &str, &'static str, &'static str); 4] = [
            (Fill::None, "\u{2205}", "No fill", "panel-fill-none"),
            (Fill::Hatch, "\u{2571}", "Hatched", "panel-fill-hatch"),
            (Fill::Cross, "\u{2573}", "Cross-hatched", "panel-fill-cross"),
            (Fill::Solid, "\u{25A0}", "Solid", "panel-fill-solid"),
        ];
        let buttons = options.into_iter().map(|(each, glyph, name, id)| {
            word_button(id, glyph, name, each == fill, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Fill(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Fill", div().flex().gap(px(3.)).children(buttons), theme)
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
        let buttons = GRADIENTS.into_iter().map(|(each, glyph, name, id)| {
            let boxes = boxes.clone();
            let id = match boxes {
                Some(_) => box_probe(id),
                None => id,
            };
            word_button(id, glyph, name, each == dir, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| match &boxes {
                    Some(boxes) => {
                        let change = BoxFillChange::Gradient(each);
                        editor.set_box_fill(boxes.clone(), change, window, cx)
                    }
                    None => editor.take_setting(LookChange::Gradient(each), window, cx),
                }))
                .into_any_element()
        });
        titled(
            "Gradient",
            div().flex().gap(px(3.)).children(buttons),
            theme,
        )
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
            let swatches = palette()
                .into_iter()
                .enumerate()
                .map(|(ix, (tint, _, label))| {
                    let boxes = boxes.clone();
                    swatch_button(id, ix, label, theme.tint(tint), lit == Some(tint), theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            editor.set_box_fill(boxes.clone(), change(tint), window, cx)
                        }))
                        .into_any_element()
                });
            div().flex().flex_wrap().gap(px(4.)).children(swatches)
        };
        let none = {
            let boxes = boxes.clone();
            word_button(
                "panel-bg-none",
                "\u{2205}",
                "No background",
                fill.is_none(),
                theme,
            )
            .cursor_pointer()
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
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(none)
                .child(colours),
            theme,
        )];
        if let Some(fill) = fill {
            let dir = fill.gradient.map(|(_, dir)| dir);
            rows.push(self.gradient_row(dir, Some(&boxes), theme, cx));
            if let Some((to, _)) = fill.gradient {
                let row = tints("panel-bg-to", Some(to), BoxFillChange::To, cx);
                rows.push(titled("Second colour", row, theme));
            }
        }
        rows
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
            (InkWidth::Bold, 5.5, "Thick", "bar-thick"),
        ];
        let buttons = options.into_iter().map(|(each, thick, name, id)| {
            word_button(id, "", name, each == width, theme)
                .child(div().w(px(16.)).h(px(thick)).rounded_full().bg(theme.text))
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Width(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Width", div().flex().gap(px(3.)).children(buttons), theme)
    }

    fn dash_row(&self, dash: Dash, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(Dash, &str, &'static str, &'static str); 3] = [
            (Dash::Solid, "\u{2014}", "Solid line", "panel-dash-solid"),
            (
                Dash::Dashed,
                "\u{2013} \u{2013}",
                "Dashed line",
                "panel-dash-dashed",
            ),
            (Dash::Dotted, "\u{22EF}", "Dotted line", "panel-dash-dotted"),
        ];
        let buttons = options.into_iter().map(|(each, glyph, name, id)| {
            word_button(id, glyph, name, each == dash, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Dash(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Line", div().flex().gap(px(3.)).children(buttons), theme)
    }

    fn rough_row(&self, rough: Rough, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(Rough, &str, &'static str, &'static str); 3] = [
            (
                Rough::None,
                "None",
                "No hand-drawn look",
                "panel-rough-none",
            ),
            (
                Rough::Some,
                "Some",
                "Slightly hand-drawn",
                "panel-rough-some",
            ),
            (Rough::Full, "Rough", "Rough", "panel-rough-full"),
        ];
        let buttons = options.into_iter().map(|(each, word, name, id)| {
            word_button(id, word, name, each == rough, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Rough(each), window, cx)
                }))
                .into_any_element()
        });
        titled(
            "Hand-drawn",
            div().flex().gap(px(3.)).children(buttons),
            theme,
        )
    }

    fn corner_row(&self, round: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(bool, &str, &'static str, &'static str); 2] = [
            (false, "Sharp", "Sharp corners", "panel-corner-sharp"),
            (true, "Round", "Rounded corners", "panel-corner-round"),
        ];
        let buttons = options.into_iter().map(|(each, word, name, id)| {
            word_button(id, word, name, each == round, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Round(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Corners", div().flex().gap(px(3.)).children(buttons), theme)
    }

    fn line_row(&self, line: LineStyle, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options: [(LineStyle, &str, &'static str, &'static str); 3] = [
            (
                LineStyle::Straight,
                "\u{2571}",
                "Straight",
                "panel-line-straight",
            ),
            (LineStyle::Curve, "\u{223F}", "Curved", "panel-line-curve"),
            (LineStyle::Elbow, "\u{2510}", "Elbowed", "panel-line-elbow"),
        ];
        let buttons = options.into_iter().map(|(each, glyph, name, id)| {
            word_button(id, glyph, name, each == line, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Line(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Path", div().flex().gap(px(3.)).children(buttons), theme)
    }

    fn heads_row(&self, from: Head, to: Head, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let flip = |head: Head| match head {
            Head::None => Head::Arrow,
            Head::Arrow => Head::None,
        };
        let start = word_button(
            "panel-head-start",
            "\u{2190}",
            "Arrowhead at the start",
            from == Head::Arrow,
            theme,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |editor, _, window, cx| {
            let change = LookChange::Heads {
                from: flip(from),
                to,
            };
            editor.take_setting(change, window, cx)
        }));
        let end = word_button(
            "panel-head-end",
            "\u{2192}",
            "Arrowhead at the end",
            to == Head::Arrow,
            theme,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |editor, _, window, cx| {
            let change = LookChange::Heads { from, to: flip(to) };
            editor.take_setting(change, window, cx)
        }));
        titled(
            "Arrowheads",
            div().flex().gap(px(3.)).child(start).child(end),
            theme,
        )
    }

    fn opacity_row(&self, opacity: u8, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let names: [&'static str; 5] = ["20%", "40%", "60%", "80%", "100%"];
        let buttons = OPACITIES.into_iter().zip(names).map(|(each, name)| {
            word_button("panel-opacity", name, name, each == opacity, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.take_setting(LookChange::Opacity(each), window, cx)
                }))
                .into_any_element()
        });
        titled("Opacity", div().flex().gap(px(2.)).children(buttons), theme)
    }

    fn speed_row(&self, speed: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        word_button(
            "panel-speed",
            if speed {
                "Width follows speed: on"
            } else {
                "Width follows speed: off"
            },
            "Vary the pen's width with its speed",
            speed,
            theme,
        )
        .w_full()
        .cursor_pointer()
        .on_click(cx.listener(move |editor, _, _, cx| editor.set_speed(!speed, cx)))
        .into_any_element()
    }

    /// The commands that act on a pick.
    fn pick_rows(&self, picked: &Picked, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let order = div()
            .flex()
            .flex_wrap()
            .gap(px(3.))
            .child(
                command(
                    "panel-front",
                    "\u{21C8}",
                    "Bring to front (Ctrl+Shift+])",
                    theme,
                )
                .cursor_pointer()
                .on_click(cx.listener(|editor, _, window, cx| {
                    editor.reorder_pick(Reorder::ToFront, window, cx)
                })),
            )
            .child(
                command(
                    "panel-bottom",
                    "\u{21CA}",
                    "Send to back (Ctrl+Shift+[)",
                    theme,
                )
                .cursor_pointer()
                .on_click(cx.listener(|editor, _, window, cx| {
                    editor.reorder_pick(Reorder::ToBack, window, cx)
                })),
            )
            .child(
                command("panel-group", "\u{25A3}", "Group (Ctrl+G)", theme)
                    .cursor_pointer()
                    .on_click(cx.listener(|editor, _, window, cx| editor.group_pick(window, cx))),
            )
            .child(
                command("panel-ungroup", "\u{25A2}", "Ungroup (Ctrl+Shift+G)", theme)
                    .cursor_pointer()
                    .on_click(cx.listener(|editor, _, window, cx| editor.ungroup_pick(window, cx))),
            )
            .child(
                command("panel-duplicate", "\u{29C9}", "Duplicate (Ctrl+D)", theme).cursor_pointer().on_click(
                    cx.listener(|editor, _, window, cx| {
                        editor.duplicate_pick(window, cx);
                    }),
                ),
            )
            .child(
                command("panel-delete", "\u{2715}", "Delete (Del)", theme).cursor_pointer().on_click(cx.listener(
                    |editor, _, window, cx| {
                        editor.delete_drawn(window, cx);
                    },
                )),
            )
            .when(self.document(cx).layout() == Layout::Canvas, |row| {
                row.child(
                    command("panel-frame", "\u{2B1A}", "Frame selection", theme).cursor_pointer().on_click(
                        cx.listener(|editor, _, window, cx| editor.frame_pick(window, cx)),
                    ),
                )
            });
        let aligns: [(Align, &str, &'static str, &'static str); 6] = [
            (Align::Left, "\u{23B8}", "Align left", "panel-align-left"),
            (
                Align::Centre,
                "\u{2503}",
                "Align centre",
                "panel-align-centre",
            ),
            (Align::Right, "\u{23B9}", "Align right", "panel-align-right"),
            (Align::Top, "\u{23BA}", "Align top", "panel-align-top"),
            (
                Align::Middle,
                "\u{2501}",
                "Align middle",
                "panel-align-middle",
            ),
            (
                Align::Bottom,
                "\u{23BD}",
                "Align bottom",
                "panel-align-bottom",
            ),
        ];
        let align =
            div()
                .flex()
                .flex_wrap()
                .gap(px(3.))
                .children(aligns.into_iter().map(|(each, glyph, name, id)| {
                    command(id, glyph, name, theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            editor.align_pick(each, window, cx)
                        }))
                        .into_any_element()
                }));
        let spread = div()
            .flex()
            .gap(px(3.))
            .child(
                command("panel-spread-across", "\u{21A4}", "Spread across", theme).cursor_pointer().on_click(
                    cx.listener(|editor, _, window, cx| editor.spread_pick(true, window, cx)),
                ),
            )
            .child(
                command("panel-spread-down", "\u{21A5}", "Spread down", theme).on_click(
                    cx.listener(|editor, _, window, cx| editor.spread_pick(false, window, cx)),
                ),
            )
            .child(
                command(
                    "panel-copy-style",
                    "\u{1F58C}",
                    "Copy style (Ctrl+Alt+C)",
                    theme,
                )
                .on_click(cx.listener(|editor, _, _, cx| editor.copy_style(cx))),
            )
            .when(self.has_copied_style(), |row| {
                row.child(
                    command(
                        "panel-paste-style",
                        "\u{2398}",
                        "Paste style (Ctrl+Alt+V)",
                        theme,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(|editor, _, window, cx| editor.paste_style(window, cx))),
                )
            });
        let _ = picked;
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .pt(px(6.))
            .border_t_1()
            .border_color(theme.border)
            .child(order)
            .child(align)
            .child(spread)
            .into_any_element()
    }
}

/// The panel's frame, at the left edge of the note, around `rows`. It
/// paints after the rest of the pane, so the note's name and tags, which
/// float over the editor, stay under it.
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
        .child(
            div()
                .id("draw-panel-column")
                .flex()
                .flex_col()
                .max_h_full()
                .overflow_y_scroll()
                .gap(px(8.))
                .p(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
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

/// A labelled row of the panel.
fn titled(name: &'static str, row: impl IntoElement, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(div().text_size(px(11.)).text_color(theme.muted).child(name))
        .child(row)
        .into_any_element()
}

fn swatch_button(
    id: &'static str,
    ix: usize,
    name: &'static str,
    color: Hsla,
    lit: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let ring = if lit { theme.accent } else { theme.border };
    keys::tab_stop(
        keys::keep_keys_on_click(div().id((id, ix))),
        Role::Button,
        name,
        theme,
    )
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(SWATCH)
    .rounded_full()
    .border_2()
    .border_color(ring)
    .bg(color)
    .child(probe(
        id,
        if matches!(
            id,
            "panel-fill-color"
                | "panel-recent"
                | "panel-gradient-color"
                | "panel-bg"
                | "panel-bg-to"
        ) {
            ix
        } else {
            0
        },
    ))
}

/// A button holding a short word or glyph.
fn word_button(
    id: &'static str,
    text: &str,
    name: &'static str,
    lit: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    let word = text.to_owned();
    keys::tab_stop(
        keys::keep_keys_on_click(div().id(gpui::ElementId::Name(format!("{id}-{name}").into()))),
        Role::Button,
        name,
        theme,
    )
    .relative()
    .flex()
    .flex_1()
    .min_w(BUTTON)
    .h(BUTTON)
    .px(px(3.))
    .items_center()
    .justify_center()
    .rounded(px(5.))
    .text_size(px(12.))
    .text_color(if lit { theme.text } else { theme.muted })
    .when(lit, |button| button.bg(theme.selected))
    .when(!lit, move |button| button.hover(move |s| s.bg(hover)))
    .when(!word.is_empty(), |button| button.child(word))
    .child(probe(id, 0))
}

/// A square command button of the pick's rows.
fn command(
    id: &'static str,
    glyph: &'static str,
    name: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    word_button(id, glyph, name, false, theme)
        .flex_none()
        .w(BUTTON)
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
