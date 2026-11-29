//! The drawing settings: what the tool in hand draws with, the settings of
//! what is picked or of the box typed in, or the look of the next box, and
//! with a pick the commands that act on it. Each setting is a `Section`:
//! its name, what its value looks like, and its choices, small square
//! buttons with drawn icons named in their tooltips. The Dock shows a row of
//! small buttons, one per setting, each opening its choices in a popover,
//! above the Dock or beside what is picked; the Ribbon shows them on its
//! third line. They are a picked text box's only toolbar: its text's
//! colour, size, and alignment, and its colour, whose More shows its
//! background, its border, and its frame.

use std::cell::Cell;
use std::rc::Rc;

use flumen_model::{
    BoxFill, BoxFillChange, BoxFrame, BoxId, BoxLookChange, BoxText, Dash, Edit, Fill, Gradient,
    GradientDir, Head, InkColor, InkWidth, LineStyle, Look, LookChange, Rough, ShapeKind, TagColor,
    TextAlign, TextSize, Tint, second_color,
};
use gpui::{
    AnyElement, App, Bounds, Context, ElementId, Entity, Focusable, FontWeight, Hsla, Pixels,
    Render, Role, SharedString, Subscription, Toggled, Window, canvas, div, point, prelude::*, px,
    rgb,
};

use super::DocumentEditor;
use super::draw_prefs;
use super::icons::{self, Glyph, Pen};
use super::ink::Tool;
use super::picks::Align;
use super::pointer::Picked;
use super::toolbar;
use crate::keys;
use crate::platform::UI_FONT;
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// How wide a popover's choices run before they wrap, which puts five
/// colours to a line.
const POPOVER: gpui::Pixels = px(176.);
/// The settings row's height, and how far it keeps from what it is near.
const STRIP_HEIGHT: f32 = 44.;
const STRIP_GAP: f32 = 12.;
/// The settings row stays under the note's corner and a note space's name.
const STRIP_TOP: f32 = 48.;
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
    /// The setting whose choices are open: in the Dock's popover, or on the
    /// Ribbon's third line for a colour, by its button's probe.
    open: Option<&'static str>,
    /// What the settings were of when a box's Colour showed More, which
    /// adds its background, border, and frame until they are of something
    /// else.
    more: Option<SharedString>,
    /// What the settings were of last, so the open choices close when that
    /// changes.
    of: SharedString,
    /// How big the Dock's settings row and popover were last laid out, to
    /// keep them inside the pane.
    strip: Rc<Cell<[f32; 2]>>,
    popover: Rc<Cell<[f32; 2]>>,
}

/// One setting: its button's probe, its name, what its value looks like,
/// and its choices, as the old panel's row showed them.
pub(super) struct Section {
    probe: &'static str,
    title: &'static str,
    chip: Chip,
    body: AnyElement,
    /// A colour, which the Ribbon folds into one swatch.
    colours: bool,
    /// The custom colour picker, while it is open for this setting.
    custom: Option<AnyElement>,
    /// The pen's speed switch, which shows as is in the row.
    switch: bool,
}

/// What a setting's button shows of its value.
enum Chip {
    /// A stroke's colour: a ring.
    Ring(Hsla),
    /// A fill's colour: a dot.
    Dot(Hsla),
    /// A border's colour: a square frame.
    Frame(Hsla),
    /// A text's colour: a square.
    Square(Hsla),
    /// The value's own icon.
    Mark(Mark),
    /// The value in words, as "80%".
    Words(SharedString),
}

fn section(
    probe: &'static str,
    title: &'static str,
    chip: Chip,
    body: impl IntoElement,
) -> Section {
    Section {
        probe,
        title,
        chip,
        body: body.into_any_element(),
        colours: false,
        custom: None,
        switch: false,
    }
}

/// The settings now: what they are of, as "Pen" or "3 picked", each
/// setting, and where what is picked is in the editor, on a note space.
pub(super) struct Settings {
    of: SharedString,
    sections: Vec<Section>,
    near: Option<Bounds<Pixels>>,
}

/// The look of a box not yet typed: its text, and the background, border,
/// and frame it starts with. The frame is the one last chosen, for a
/// picked box too.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
struct NextBox {
    text: BoxText,
    fill: Option<Tint>,
    border: Option<Tint>,
    frame: BoxFrame,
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
                    corners: !frame && shape.kind() != flumen_model::ShapeKind::Ellipse,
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
            InkColor::Custom(rgb) => flumen_model::hex(rgb),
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
                    (flumen_model::parse_hex(&text), &editor.panel.custom)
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

    /// The settings, while there is a tool in hand, something picked, the
    /// caret in a box on a note space, or the text tool on one.
    pub(super) fn settings(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Settings> {
        let now = self.pick_now();
        let typing = now.is_none() && self.typing_pick().is_some();
        let picked = now.or_else(|| self.typing_pick());
        if picked.is_none() && self.draw.is_none() {
            self.panel.custom = None;
            if self.text_tool_on() {
                let of: SharedString = "Next box".into();
                let more = self.panel.more.as_ref() == Some(&of);
                return Some(Settings {
                    of,
                    sections: self.next_box_sections(more, theme, cx),
                    near: None,
                });
            }
            return None;
        }
        let of = self.settings_of(picked.as_ref(), typing, cx);
        let more = self.panel.more.as_ref() == Some(&of);
        let shown = self.shown(picked.as_ref(), cx);
        if shown.is_none() && picked.is_none() {
            self.panel.custom = None;
            return None;
        }
        let mut rows: Vec<Section> = vec![];
        if let Some(shown) = &shown {
            if !shown.width_only {
                let name = if shown.drawn || shown.frame {
                    "Stroke"
                } else {
                    "Colour"
                };
                rows.push(self.color_row(name, Slot::Stroke, shown.look.stroke, theme, window, cx));
            }
            if shown.shape {
                rows.push(self.fill_row(shown.look.fill, theme, cx));
                if shown.look.fill != Fill::None {
                    rows.push(self.color_row(
                        "Fill colour",
                        Slot::Fill,
                        shown.look.fill_color,
                        theme,
                        window,
                        cx,
                    ));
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
                            window,
                            cx,
                        ));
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
            rows.extend(self.colour_rows(picked, &of, more, theme, cx));
            rows.extend(self.pick_rows(picked, theme, cx));
            if !typing {
                rows.extend(self.pick_actions(theme, cx));
            }
        }
        if rows.is_empty() {
            return None;
        }
        let near = picked
            .as_ref()
            .filter(|_| self.canvas.is_some() && !self.pdf)
            .and_then(|picked| self.pick_on_screen(picked, cx));
        Some(Settings {
            of,
            sections: rows,
            near,
        })
    }

    /// What the settings are of, as their first word says: the box typed
    /// in, how many things are picked, the one thing picked, or the tool.
    fn settings_of(&self, picked: Option<&Picked>, typing: bool, cx: &App) -> SharedString {
        if typing {
            return "This box".into();
        }
        let doc = self.document(cx);
        if let Some(picked) = picked {
            if picked.count() > 1 {
                return format!("{} picked", picked.count()).into();
            }
            if let Some(shape) = picked.shapes().iter().find_map(|id| doc.shape(*id)) {
                return match shape.kind() {
                    ShapeKind::Rectangle => "Rectangle",
                    ShapeKind::Diamond => "Diamond",
                    ShapeKind::Ellipse => "Ellipse",
                    ShapeKind::Frame => "Frame",
                }
                .into();
            }
            if let Some(line) = picked.lines().iter().find_map(|id| doc.connection(*id)) {
                let arrow = line.from().head == Head::Arrow || line.to().head == Head::Arrow;
                return if arrow { "Arrow" } else { "Line" }.into();
            }
            if !picked.strokes().is_empty() {
                return "Ink".into();
            }
            let card = picked
                .boxes()
                .iter()
                .find_map(|id| doc.box_blocks(*id).and_then(|run| doc.get(run.start)))
                .map(|block| block.kind());
            match card {
                Some(flumen_model::BlockKind::NoteCard { .. }) => return "Note card".into(),
                Some(flumen_model::BlockKind::LinkCard) => return "Link card".into(),
                _ => {}
            }
            return match self.text_boxes(picked, cx).is_empty() {
                true => "Image",
                false => "Text box",
            }
            .into();
        }
        match self.tool_in_hand() {
            Some(Tool::Pen) => "Pen",
            Some(Tool::Highlighter) => "Highlighter",
            Some(Tool::Eraser) => "Eraser",
            Some(Tool::StrokeEraser) => "Stroke eraser",
            Some(Tool::Rectangle) => "Rectangle",
            Some(Tool::Diamond) => "Diamond",
            Some(Tool::Ellipse) => "Ellipse",
            Some(Tool::Line) => "Line",
            Some(Tool::Arrow) => "Arrow",
            Some(Tool::Frame) => "Frame",
            Some(Tool::Lasso) | None => "",
        }
        .into()
    }

    /// Where what is picked sits in the editor, on screen, for the settings
    /// row to sit beside it.
    fn pick_on_screen(&self, picked: &Picked, cx: &App) -> Option<Bounds<Pixels>> {
        let frame = self.frame.clone()?;
        let preview = self.pick_preview(cx);
        let rect = self.pick_rect(&frame, picked, preview.as_ref(), cx)?;
        let view = self.view.viewport();
        let origin = rect.origin();
        let corner = origin.offset([f32::from(rect.width()), f32::from(rect.height())]);
        let (a, b) = (self.view.to_window(origin), self.view.to_window(corner));
        Some(Bounds::from_corners(
            point(a.x - view.origin.x, a.y - view.origin.y),
            point(b.x - view.origin.x, b.y - view.origin.y),
        ))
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
    /// alignment, and its colour, whose More adds its background, border,
    /// and frame.
    fn next_box_sections(&self, more: bool, theme: &Theme, cx: &mut Context<Self>) -> Vec<Section> {
        let next = self.panel.next;
        let set = |change, cx: &mut Context<Self>| next_click(change, cx);
        let mut rows = text_rows_with(next.text, &set, theme, cx);
        let colour = |tint: Option<Tint>, cx: &mut Context<Self>| -> OnClick {
            Box::new(cx.listener(move |editor, _, _, cx| {
                editor.panel.next.border = tint;
                editor.panel.next.fill = None;
                cx.notify();
            }))
        };
        let more_click = more_click("Next box".into(), more, cx);
        rows.push(colour_row_with(
            next.border,
            &colour,
            more,
            more_click,
            theme,
            cx,
        ));
        if !more {
            return rows;
        }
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
        rows.push(Section {
            colours: true,
            ..section(
                "chip-bg",
                "Background",
                next.fill.map_or(Chip::Mark(Mark::Nothing), |tint| {
                    Chip::Dot(theme.tint(tint))
                }),
                buttons().child(none).children(colours),
            )
        });
        rows.push(border_row_with(next.border, &set, theme, cx));
        rows.push(frame_row_with(next.frame, &set, theme, cx));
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
            library.style_new_box(
                space,
                textbox,
                (next.text, next.frame),
                fill,
                next.border,
                now,
            )
        });
    }

    /// The frame the next box made on a note space takes: the one last
    /// chosen.
    pub(super) fn next_frame(&self) -> BoxFrame {
        self.panel.next.frame
    }

    /// Whether the custom colour's hex field has the keys.
    pub(super) fn typing_hex(&self, window: &Window, cx: &App) -> bool {
        self.panel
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
        &mut self,
        name: &'static str,
        slot: Slot,
        current: InkColor,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Section {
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
            _ => (theme.hover, Some(icons::icon(icons::PLUS, 12., theme.text))),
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
        let shown = theme.ink(current);
        let (probe, chip) = match slot {
            Slot::Stroke => ("chip-stroke", Chip::Ring(shown)),
            Slot::Fill => ("chip-fill-color", Chip::Dot(shown)),
            Slot::GradientTo => ("chip-gradient-color", Chip::Dot(shown)),
        };
        let body = buttons().children(swatches).child(more);
        let custom = self
            .custom_open(slot)
            .then(|| self.custom_picker(theme, window, cx));
        Section {
            colours: true,
            custom,
            ..section(probe, name, chip, body)
        }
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

    fn fill_row(&self, fill: Fill, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
        let shows = match fill {
            Fill::None => Mark::Nothing,
            Fill::Hatch => Mark::Hatch,
            Fill::Cross => Mark::Cross,
            Fill::Solid => Mark::Solid,
        };
        section(
            "chip-fill",
            "Fill",
            Chip::Mark(shows),
            buttons().children(row),
        )
    }

    /// The ways a gradient may run, and one colour, lit at `dir`. With
    /// `boxes` the buttons set those boxes' backgrounds, and otherwise a
    /// solid fill's gradient.
    fn gradient_row(
        &self,
        dir: Option<GradientDir>,
        boxes: Option<&[flumen_model::BoxId]>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Section {
        let boxes: Option<Vec<flumen_model::BoxId>> = boxes.map(<[_]>::to_vec);
        let probe = match boxes {
            Some(_) => "chip-bg-gradient",
            None => "chip-gradient",
        };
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
        let shows = dir.map_or(Mark::Box, Mark::Gradient);
        section(
            probe,
            "Gradient",
            Chip::Mark(shows),
            buttons().children(row),
        )
    }

    /// The background of the picked boxes, from the first of them: its
    /// colour or none, then which way it runs and its second colour.
    fn background_rows(
        &self,
        picked: &Picked,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let doc = self.document(cx);
        let boxes: Vec<flumen_model::BoxId> = picked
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
        let chip = fill.map_or(Chip::Mark(Mark::Nothing), |fill| {
            Chip::Dot(theme.tint(fill.color))
        });
        let mut rows = vec![Section {
            colours: true,
            ..section(
                "chip-bg",
                "Background",
                chip,
                buttons().child(none).children(colours),
            )
        }];
        if let Some(fill) = fill {
            let dir = fill.gradient.map(|(_, dir)| dir);
            rows.push(self.gradient_row(dir, Some(&boxes), theme, cx));
            if let Some((to, _)) = fill.gradient {
                let row = tints("panel-bg-to", Some(to), BoxFillChange::To, cx);
                rows.push(Section {
                    colours: true,
                    ..section(
                        "chip-bg-to",
                        "Second colour",
                        Chip::Dot(theme.tint(to)),
                        buttons().children(row),
                    )
                });
            }
        }
        rows
    }

    /// A picked box's Colour: none or one of nine, which its border takes
    /// and its fill follows, and More, which adds its background, border,
    /// and, for a box that holds text, its frame.
    fn colour_rows(
        &self,
        picked: &Picked,
        of: &SharedString,
        more: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let doc = self.document(cx);
        let boxes: Vec<BoxId> = picked
            .boxes()
            .iter()
            .copied()
            .filter(|id| doc.textbox(*id).is_some())
            .collect();
        let Some(border) = boxes
            .first()
            .and_then(|id| doc.textbox(*id))
            .map(|tb| tb.border())
        else {
            return vec![];
        };
        let colour = |tint: Option<Tint>, cx: &mut Context<Self>| -> OnClick {
            let boxes = boxes.clone();
            Box::new(cx.listener(move |editor, _, window, cx| {
                editor.set_box_colour(boxes.clone(), tint, window, cx)
            }))
        };
        let more_click = more_click(of.clone(), more, cx);
        let mut rows = vec![colour_row_with(
            border, &colour, more, more_click, theme, cx,
        )];
        if more {
            rows.extend(self.background_rows(picked, theme, cx));
            rows.extend(self.border_row(picked, theme, cx));
            rows.extend(self.frame_row(picked, theme, cx));
        }
        rows
    }

    /// The frame of the picked boxes that hold text, lit from the first of
    /// them: a card or plain.
    fn frame_row(&self, picked: &Picked, theme: &Theme, cx: &mut Context<Self>) -> Option<Section> {
        let boxes = self.text_boxes(picked, cx);
        let frame = self.document(cx).textbox(*boxes.first()?)?.frame();
        let set = |change, cx: &mut Context<Self>| look_click(boxes.clone(), change, cx);
        Some(frame_row_with(frame, &set, theme, cx))
    }

    /// Gives `boxes` the colour `tint`, or none: their border takes it and
    /// their background goes, so the card's tint follows the colour, as one
    /// undo step.
    fn set_box_colour(
        &mut self,
        boxes: Vec<BoxId>,
        tint: Option<Tint>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.document(cx);
        let filled: Vec<BoxId> = boxes
            .iter()
            .copied()
            .filter(|id| doc.textbox(*id).is_some_and(|tb| tb.fill().is_some()))
            .collect();
        let border = Edit::SetBoxLook {
            boxes,
            change: BoxLookChange::Border(tint),
        };
        let at = self.canvas_selected();
        let edit = match filled.is_empty() {
            true => border,
            false => Edit::Many {
                edits: vec![
                    border,
                    Edit::SetBoxFill {
                        boxes: filled,
                        change: BoxFillChange::Color(None),
                    },
                ],
                selected: at.clone(),
            },
        };
        self.begin_input();
        self.commit(at, edit, window, cx);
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
    fn text_rows(&self, picked: &Picked, theme: &Theme, cx: &mut Context<Self>) -> Vec<Section> {
        let boxes = self.text_boxes(picked, cx);
        let Some(text) = boxes
            .first()
            .and_then(|id| self.document(cx).textbox(*id))
            .map(flumen_model::TextBox::text)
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
    ) -> Option<Section> {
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
                    .partition(|id| flumen_model::label_shape(doc, **id).is_some());
                let fitting = rest.into_iter().filter(|id| self.fits_text(*id, cx));
                (labels, fitting.collect())
            }
            _ => (vec![], vec![]),
        };
        if let BoxLookChange::Frame(frame) = change {
            self.panel.next.frame = frame;
        }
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
        boxes: Vec<flumen_model::BoxId>,
        change: BoxFillChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input();
        let at = self.canvas_selected();
        self.commit(at, Edit::SetBoxFill { boxes, change }, window, cx);
    }

    fn width_row(&self, width: InkWidth, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
        let thick = match width {
            InkWidth::Fine => 1.5,
            InkWidth::Medium => 3.,
            InkWidth::Bold => 5.,
        };
        section(
            "chip-width",
            "Width",
            Chip::Mark(Mark::Width(thick)),
            buttons().children(row),
        )
    }

    fn dash_row(&self, dash: Dash, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
        section(
            "chip-dash",
            "Style",
            Chip::Mark(Mark::Dash(dash)),
            buttons().children(row),
        )
    }

    fn rough_row(&self, rough: Rough, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
        section(
            "chip-rough",
            "Hand-drawn",
            Chip::Mark(Mark::Rough(rough)),
            buttons().children(row),
        )
    }

    fn corner_row(&self, round: bool, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
        section(
            "chip-corner",
            "Corners",
            Chip::Mark(Mark::Corner(round)),
            buttons().children(row),
        )
    }

    fn line_row(&self, line: LineStyle, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
        section(
            "chip-path",
            "Path",
            Chip::Mark(Mark::Path(line)),
            buttons().children(row),
        )
    }

    fn heads_row(&self, from: Head, to: Head, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
        let shows = Mark::Heads {
            start: from == Head::Arrow,
            end: to == Head::Arrow,
        };
        section(
            "chip-heads",
            "Arrowheads",
            Chip::Mark(shows),
            buttons().child(start).child(end),
        )
    }

    /// The opacity as a stepped slider: a track of five steps, lit up to
    /// the one it is at, with the number beside its name.
    fn opacity_row(&self, opacity: u8, theme: &Theme, cx: &mut Context<Self>) -> Section {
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
                .tooltip(move |_, cx| cx.new(|_| PanelTip(name.into())).into())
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
        let track = div().flex().w(px(120.)).gap(px(3.)).children(steps);
        let _ = theme;
        section(
            "chip-opacity",
            "Opacity",
            Chip::Words(format!("{opacity}%").into()),
            track,
        )
    }

    /// Whether the pen's width follows its speed, as a small switch.
    fn speed_row(&self, speed: bool, theme: &Theme, cx: &mut Context<Self>) -> Section {
        let hover = theme.hover;
        let switch = keys::tab_stop(
            keys::keep_keys_on_click(div().id("panel-speed")),
            Role::Button,
            "Vary the pen's width with its speed",
            theme,
        )
        .when(speed, |row| row.aria_toggled(Toggled::True))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(6.))
        .rounded(px(9.))
        .hover(move |s| s.bg(hover))
        .text_size(px(12.))
        .text_color(theme.text)
        .tooltip(|_, cx| {
            cx.new(|_| PanelTip("Vary the pen's width with its speed".into()))
                .into()
        })
        .child(mark(
            Mark::Speed,
            if speed { theme.text } else { theme.muted },
        ))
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
        .on_click(cx.listener(move |editor, _, _, cx| editor.set_speed(!speed, cx)));
        Section {
            switch: true,
            ..section(
                "panel-speed",
                "Width follows speed",
                Chip::Mark(Mark::Speed),
                switch,
            )
        }
    }
    /// The commands that act on a pick: its layer, how it lines up when
    /// there is more than one thing, and the rest.
    /// Align and spread, for a pick of two things or more. Stacking,
    /// grouping, duplicating, and deleting are in the right-click menu and
    /// on their keys.
    /// What acts on a pick on a note space, as buttons in the row itself in
    /// both toolbar styles: **Zoom to it**, **Write** in a lone text box, and
    /// **Delete**, each named with its key.
    fn pick_actions(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Section> {
        if self.canvas.is_none() || self.pdf {
            return None;
        }
        // Each named with its keys, from the keys sheet's table and the
        // live keymap.
        use crate::key_sheet::{self, Way};
        let zoom_way = Way::Bound(key_sheet::boxed::<super::ZoomToPick>, key_sheet::SPACE);
        let zoom = icon_button(
            "panel-zoom-to",
            key_sheet::tip("Zoom to it", &[zoom_way], cx),
            false,
            Mark::ZoomTo,
            theme,
        )
        .on_click(cx.listener(|editor, _, window, cx| editor.zoom_to_pick(window, cx)));
        let write = self.writable_pick(cx).map(|_| {
            icon_button(
                "panel-write",
                key_sheet::tip("Write", &[key_sheet::ENTER], cx),
                false,
                Mark::Write,
                theme,
            )
            .on_click(cx.listener(|editor, _, window, cx| editor.canvas_enter(window, cx)))
        });
        let open = self.card_pick(cx).map(|_| {
            icon_button(
                "panel-open",
                key_sheet::tip("Open", &[key_sheet::ENTER], cx),
                false,
                Mark::Open,
                theme,
            )
            .on_click(cx.listener(|editor, _, window, cx| editor.canvas_enter(window, cx)))
        });
        let delete = icon_button(
            "panel-delete",
            key_sheet::tip("Delete", &[key_sheet::DELETE], cx),
            false,
            Mark::Delete,
            theme,
        )
        .on_click(cx.listener(|editor, _, window, cx| {
            editor.delete_picked(window, cx);
        }));
        let body = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(GAP)
            .child(zoom)
            .children(write)
            .children(open)
            .child(delete);
        Some(Section {
            switch: true,
            ..section("chip-pick", "Pick", Chip::Mark(Mark::ZoomTo), body)
        })
    }

    fn pick_rows(&self, picked: &Picked, theme: &Theme, cx: &mut Context<Self>) -> Option<Section> {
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
        (count > 1).then(|| {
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
            section(
                "chip-align",
                "Align",
                Chip::Mark(Mark::Align(Align::Left)),
                div()
                    .flex()
                    .flex_col()
                    .gap(GAP)
                    .child(buttons().children(across).children(spread(true, cx)))
                    .child(buttons().children(down).children(spread(false, cx))),
            )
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
) -> Vec<Section> {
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
    let letters = match text.size {
        TextSize::Small => "S",
        TextSize::Medium => "M",
        TextSize::Large => "L",
        TextSize::Huge => "XL",
    };
    vec![
        Section {
            colours: true,
            ..section(
                "chip-text-color",
                "Text colour",
                Chip::Square(theme.tint(text.color)),
                buttons().children(colours),
            )
        },
        section(
            "chip-size",
            "Size",
            Chip::Mark(Mark::Letters(letters)),
            buttons().children(sizes),
        ),
        section(
            "chip-text-align",
            "Text align",
            Chip::Mark(Mark::TextAlign(text.align)),
            buttons().children(aligns),
        ),
    ]
}

/// The border row: none, or a colour, lit at `border`, each button handing
/// its change to `set`.
fn border_row_with(
    border: Option<Tint>,
    set: &dyn Fn(BoxLookChange, &mut Context<DocumentEditor>) -> OnClick,
    theme: &Theme,
    cx: &mut Context<DocumentEditor>,
) -> Section {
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
            swatch_button(
                "panel-border",
                ix,
                label,
                theme.tint(tint),
                lit,
                None,
                theme,
            )
            .on_click(set(BoxLookChange::Border(Some(tint)), cx))
            .into_any_element()
        })
        .collect();
    let chip = border.map_or(Chip::Mark(Mark::Nothing), |tint| {
        Chip::Frame(theme.tint(tint))
    });
    Section {
        colours: true,
        ..section(
            "chip-border",
            "Border",
            chip,
            buttons().child(none).children(colours),
        )
    }
}

/// A button that sets one thing of the next box's look.
fn next_click(change: BoxLookChange, cx: &mut Context<DocumentEditor>) -> OnClick {
    Box::new(cx.listener(move |editor, _, _, cx| {
        let next = &mut editor.panel.next;
        match change {
            BoxLookChange::Border(border) => next.border = border,
            BoxLookChange::Frame(frame) => next.frame = frame,
            _ => next.text = change.applied(next.text),
        }
        cx.notify();
    }))
}

/// The Colour row's More, which shows or hides the rest of a box's look
/// for the settings of `of`.
fn more_click(of: SharedString, more: bool, cx: &mut Context<DocumentEditor>) -> OnClick {
    Box::new(cx.listener(move |editor, _, _, cx| {
        editor.panel.more = (!more).then(|| of.clone());
        cx.notify();
    }))
}

/// A box's Colour: none, or one of the nine, lit at `border`, each handing
/// its colour to `colour`, then More, which `more` says is open.
fn colour_row_with(
    border: Option<Tint>,
    colour: &dyn Fn(Option<Tint>, &mut Context<DocumentEditor>) -> OnClick,
    more: bool,
    more_click: OnClick,
    theme: &Theme,
    cx: &mut Context<DocumentEditor>,
) -> Section {
    let none = swatch_button(
        "panel-color-none",
        0,
        "No colour",
        theme.raised,
        border.is_none(),
        Some(mark(Mark::Nothing, theme.muted)),
        theme,
    )
    .on_click(colour(None, cx))
    .into_any_element();
    let colours: Vec<AnyElement> = palette()
        .into_iter()
        .enumerate()
        .map(|(ix, (tint, _, label))| {
            let lit = border == Some(tint);
            swatch_button("panel-color", ix, label, theme.tint(tint), lit, None, theme)
                .on_click(colour(Some(tint), cx))
                .into_any_element()
        })
        .collect();
    let (name, icon) = match more {
        true => ("Less", Mark::More { open: true }),
        false => (
            "More: background, border, and frame",
            Mark::More { open: false },
        ),
    };
    let more = icon_button("panel-color-more", name, more, icon, theme).on_click(more_click);
    let chip = border.map_or(Chip::Mark(Mark::Nothing), |tint| {
        Chip::Dot(theme.tint(tint))
    });
    Section {
        colours: true,
        ..section(
            "chip-color",
            "Colour",
            chip,
            buttons().child(none).children(colours).child(more),
        )
    }
}

/// A box's frame: a card or plain, lit at `frame`, each button handing its
/// change to `set`.
fn frame_row_with(
    frame: BoxFrame,
    set: &dyn Fn(BoxLookChange, &mut Context<DocumentEditor>) -> OnClick,
    theme: &Theme,
    cx: &mut Context<DocumentEditor>,
) -> Section {
    let options: [(BoxFrame, &'static str, &'static str); 2] = [
        (BoxFrame::Card, "Card", "panel-frame-card"),
        (BoxFrame::Plain, "Plain", "panel-frame-plain"),
    ];
    let row: Vec<AnyElement> = options
        .into_iter()
        .map(|(each, name, id)| {
            icon_button(id, name, each == frame, Mark::Frame(each), theme)
                .on_click(set(BoxLookChange::Frame(each), cx))
                .into_any_element()
        })
        .collect();
    section(
        "chip-frame",
        "Frame",
        Chip::Mark(Mark::Frame(frame)),
        buttons().children(row),
    )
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

/// The Dock's settings: a row of small buttons, one per setting, each
/// showing its value, and the open one's choices in a popover. The row sits
/// above the Dock for the tool in hand and the next box, and on a note space
/// above what is picked or the box typed in, under it when there is no room
/// above, inside the pane, and wherever the view pans and zooms it to.
/// `bar` says a floating bar is over the pick already, so the row goes
/// under it.
impl DocumentEditor {
    pub(super) fn settings_dock(
        &mut self,
        settings: Settings,
        bar: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settle_open(&settings);
        let Settings { of, sections, near } = settings;
        let open = self.panel.open;
        let mut popover = None;
        let mut chips: Vec<AnyElement> = vec![];
        for each in sections {
            if each.switch {
                chips.push(each.body);
                continue;
            }
            let lit = open == Some(each.probe);
            chips.push(self.chip(&each, lit, false, theme, cx));
            if lit {
                popover = Some(each);
            }
        }
        let strip = div()
            .id("settings-row")
            .role(Role::Toolbar)
            .aria_label(SharedString::from(format!("{of} settings")))
            .occlude()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .p(px(4.))
            .rounded(px(14.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .shadow_md()
            .cursor_default()
            .font_family(UI_FONT)
            .when(!of.is_empty(), |strip| {
                strip
                    .child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .text_size(px(12.))
                            .text_color(theme.faint)
                            .child(of.clone()),
                    )
                    .child(toolbar::separator(px(20.), px(1.), theme))
            })
            .children(chips)
            .child(measure(self.panel.strip.clone()));
        let popover = popover.map(|open| {
            let value = match &open.chip {
                Chip::Words(words) => Some(words.clone()),
                _ => None,
            };
            div()
                .id("settings-popover")
                .role(Role::Dialog)
                .aria_label(open.title)
                .occlude()
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(14.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .shadow_lg()
                .cursor_default()
                .font_family(UI_FONT)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(16.))
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(open.title)
                        .children(value.map(|value| div().text_color(theme.text).child(value))),
                )
                .child(div().max_w(POPOVER).child(open.body))
                .children(open.custom.map(|custom| {
                    div()
                        .w(POPOVER)
                        .pt(px(10.))
                        .border_t_1()
                        .border_color(theme.border)
                        .child(custom)
                }))
                .child(measure(self.panel.popover.clone()))
        });
        let pane = self.view.viewport().size;
        let (pane_w, pane_h) = (f32::from(pane.width), f32::from(pane.height));
        let [strip_w, strip_h] = match self.panel.strip.get() {
            [0., _] => [320., STRIP_HEIGHT],
            size => size,
        };
        let [_, pop_h] = self.panel.popover.get();
        let corner = self.corner();
        let foot = match self.cluster_lifts(&corner, cx) {
            true => toolbar::cluster_room(true, self.dock_two.get()),
            false => self.foot_room(),
        };
        let foot = f32::from(foot);
        let placed = match near {
            Some(near) => {
                // Beside what is picked: above it, or under it when there is
                // no room above or a bar is there already.
                let above = f32::from(near.top()) - strip_h - STRIP_GAP;
                let top = match above >= STRIP_TOP && !bar {
                    true => above,
                    false => f32::from(near.bottom()) + STRIP_GAP,
                };
                let lowest = (pane_h - foot - strip_h).max(STRIP_TOP);
                let top = top.clamp(STRIP_TOP, lowest);
                let centre = f32::from(near.center().x);
                let left = (centre - strip_w / 2.).clamp(10., (pane_w - strip_w - 10.).max(10.));
                // The choices open under the row, or over it when there is
                // no room under it.
                let under = top + strip_h + 6.;
                let pop_top = match under + pop_h <= pane_h - foot || top - pop_h - 6. < 10. {
                    true => under,
                    false => top - pop_h - 6.,
                };
                let row = div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .child(strip)
                    .into_any_element();
                let pop = popover.map(|popover| {
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(pop_top))
                        .child(popover)
                        .into_any_element()
                });
                (row, pop)
            }
            None => {
                let row = div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(foot))
                    .flex()
                    .justify_center()
                    .px(px(12.))
                    .child(strip)
                    .into_any_element();
                let pop = popover.map(|popover| {
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(foot + strip_h + 6.))
                        .flex()
                        .justify_center()
                        .px(px(12.))
                        .child(popover)
                        .into_any_element()
                });
                (row, pop)
            }
        };
        let (row, pop) = placed;
        // The settings paint after the rest of the pane, so the note's name
        // and tags, which float over the editor, stay under them.
        gpui::deferred(div().absolute().inset_0().child(row).children(pop)).into_any_element()
    }

    /// The Ribbon's third line: what the settings are of, then each setting
    /// with its name, its choices in the line, a colour folded into one
    /// swatch that opens its colours in the line, and the line wraps when
    /// the pane is narrow.
    pub fn settings_line(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = self.settings(theme, window, cx);
        let Some(settings) = settings else {
            self.panel.open = None;
            return None;
        };
        self.settle_open(&settings);
        let Settings { of, sections, .. } = settings;
        let open = self.panel.open;
        let mut line: Vec<AnyElement> = vec![];
        for each in sections {
            let lit = open == Some(each.probe);
            // A setting shown in the line has its name where the Dock has its
            // button, so a replay that opens the button first works here too.
            let inline = !each.switch && !each.colours;
            let title = div()
                .relative()
                .flex_none()
                .text_size(px(12.))
                .text_color(theme.faint)
                .child(each.title)
                .when(inline, |title| title.child(probe(each.probe, 0)));
            let mut group = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .child(title);
            if each.switch {
                group = group.child(each.body);
            } else if each.colours {
                group = group.child(self.chip(&each, lit, true, theme, cx));
                if lit {
                    group = group.child(each.body).children(
                        each.custom
                            .map(|custom| div().w(POPOVER).flex_none().child(custom)),
                    );
                }
            } else {
                let value = match &each.chip {
                    Chip::Words(words) => Some(words.clone()),
                    _ => None,
                };
                group = group.child(each.body).children(value.map(|value| {
                    div()
                        .flex_none()
                        .min_w(px(34.))
                        .text_size(px(12.))
                        .text_color(theme.text)
                        .child(value)
                }));
            }
            line.push(group.into_any_element());
        }
        Some(
            div()
                .id("ribbon-settings")
                .role(Role::Toolbar)
                .aria_label(SharedString::from(format!("{of} settings")))
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_x(px(18.))
                .gap_y(px(6.))
                .min_h(px(42.))
                .py(px(7.))
                .px(px(12.))
                .border_b_1()
                .border_color(theme.border)
                .font_family(UI_FONT)
                .cursor_default()
                .when(!of.is_empty(), |line| {
                    line.child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(of.clone()),
                    )
                })
                .children(line)
                .into_any_element(),
        )
    }

    /// Closes the open choices once the settings are of something else, or
    /// no longer have that setting.
    fn settle_open(&mut self, settings: &Settings) {
        if self.panel.of != settings.of {
            self.panel.of = settings.of.clone();
            self.panel.open = None;
        }
        if let Some(open) = self.panel.open
            && !settings.sections.iter().any(|each| each.probe == open)
        {
            self.panel.open = None;
        }
    }

    /// A chip's tooltip: its title, and the key that steps it on, which
    /// works while a connection or a box is picked.
    fn chip_tip(&self, probe: &str, title: &'static str, cx: &App) -> SharedString {
        use crate::key_sheet::{self, Way, boxed};
        let place = self.key_place();
        let way = match probe {
            "chip-color" => Some(Way::Bound(boxed::<super::StepTint>, place)),
            "chip-heads" => Some(Way::Bound(boxed::<super::StepHeads>, place)),
            "chip-border" => Some(Way::Bound(boxed::<super::StepBorder>, place)),
            _ => None,
        };
        key_sheet::tip(title, way.as_slice(), cx)
    }

    /// A setting's button: its value, and a chevron, which opens its
    /// choices. `ribbon` draws the Ribbon's smaller, framed swatch.
    fn chip(
        &self,
        each: &Section,
        lit: bool,
        ribbon: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let probe_name = each.probe;
        let hover = theme.hover;
        let side = if ribbon { 14. } else { 16. };
        let shows = match &each.chip {
            Chip::Ring(color) => div()
                .size(px(side))
                .rounded_full()
                .border_3()
                .border_color(*color)
                .into_any_element(),
            Chip::Dot(color) => div()
                .size(px(side))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(*color)
                .into_any_element(),
            Chip::Frame(color) => div()
                .size(px(side))
                .rounded(px(4.))
                .border_2()
                .border_color(*color)
                .into_any_element(),
            Chip::Square(color) => div()
                .size(px(side))
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border)
                .bg(*color)
                .into_any_element(),
            Chip::Mark(icon) => mark(*icon, theme.text),
            Chip::Words(words) => div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(words.clone())
                .into_any_element(),
        };
        let chevron = match (ribbon, lit) {
            (true, true) => icons::CHEVRON_UP,
            _ => icons::CHEVRON_DOWN,
        };
        let title = self.chip_tip(probe_name, each.title, cx);
        let tip = title.clone();
        keys::tab_stop(
            keys::keep_keys_on_click(div().id(probe_name)),
            Role::Button,
            title,
            theme,
        )
        .aria_toggled(if lit { Toggled::True } else { Toggled::False })
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .map(|chip| match ribbon {
            true => chip
                .h(px(26.))
                .px(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(if lit { theme.tab_stroke } else { theme.border }),
            false => chip.h(px(34.)).pl(px(9.)).pr(px(7.)).rounded(px(10.)),
        })
        .when(lit, |chip| chip.bg(theme.selected))
        .when(!lit, |chip| chip.hover(move |s| s.bg(hover)))
        .tooltip(move |_, cx| cx.new(|_| PanelTip(tip.clone())).into())
        .child(shows)
        .child(icons::drawn(
            chevron,
            Pen {
                size: 10.,
                weight: 2.4,
                dash: None,
            },
            theme.faint,
        ))
        .child(probe(probe_name, 0))
        .on_click(cx.listener(move |editor, _, _, cx| {
            let panel = &mut editor.panel;
            panel.open = match panel.open == Some(probe_name) {
                true => None,
                false => Some(probe_name),
            };
            panel.custom = None;
            cx.notify();
        }))
        .into_any_element()
    }
}

/// Keeps how big its parent was laid out in `cell`, and draws the window
/// again when that changes, so what is placed by it fits next frame.
fn measure(cell: Rc<Cell<[f32; 2]>>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let size = [f32::from(bounds.size.width), f32::from(bounds.size.height)];
            if cell.get() != size {
                cell.set(size);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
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

/// A row of buttons or swatches, which runs on to a second line when it is
/// wider than the panel.
fn buttons() -> gpui::Div {
    div().flex().flex_wrap().gap(GAP)
}

/// A button's tooltip: its name.
struct PanelTip(SharedString);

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
            .child(self.0.clone())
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
    .tooltip(move |_, cx| cx.new(|_| PanelTip(name.into())).into())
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
    name: impl Into<SharedString>,
    lit: bool,
    icon: Mark,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    // As the toolbar's: quiet until it is the setting now.
    let color = if lit { theme.accent } else { theme.muted };
    let name: SharedString = name.into();
    let tip = name.clone();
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
    .tooltip(move |_, cx| cx.new(|_| PanelTip(tip.clone())).into())
    .child(mark(icon, color))
    .child(probe(id, 0))
}

/// What a button of the settings shows.
#[derive(Clone, Copy)]
enum Mark {
    /// None: a ring with a stroke through it.
    Nothing,
    Hatch,
    Cross,
    Solid,
    /// A square: one colour, no gradient.
    Box,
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
    /// A line's arrowheads as they are.
    Heads {
        start: bool,
        end: bool,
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
    /// The pen's width following its speed.
    Speed,
    /// More of a setting, shown or not.
    More {
        open: bool,
    },
    /// A box's frame.
    Frame(BoxFrame),
    /// What acts on a pick: zoom to it, write in it, open the card it is,
    /// delete it.
    ZoomTo,
    Write,
    Open,
    Delete,
}

/// The drawn icon and pen for `icon`, from the toolbar's one set.
fn glyph_of(icon: Mark) -> Option<(Glyph, Pen)> {
    let pen = Pen::sized(16.);
    let line = |weight: f32, dash: Option<[f32; 2]>| Pen {
        weight,
        dash,
        ..pen
    };
    Some(match icon {
        Mark::Nothing => (icons::NONE, pen),
        Mark::Hatch => (icons::HATCH, pen),
        Mark::Cross => (icons::CROSS, pen),
        Mark::Solid => (icons::SOLID, pen),
        Mark::Box => (icons::BOX, pen),
        // The width in a 16 point icon, in the icon's 24 units.
        Mark::Width(thick) => (icons::ACROSS, line(thick * 1.5, None)),
        Mark::Dash(Dash::Solid) => (icons::ACROSS, line(2.5, None)),
        Mark::Dash(Dash::Dashed) => (icons::ACROSS, line(2.5, Some([4., 3.]))),
        Mark::Dash(Dash::Dotted) => (icons::ACROSS, line(2.8, Some([0.1, 4.]))),
        Mark::Rough(Rough::None) => (icons::ROUGH_NONE, pen),
        Mark::Rough(Rough::Some) => (icons::ROUGH_SOME, pen),
        Mark::Rough(Rough::Full) => (icons::ROUGH_FULL, pen),
        Mark::Corner(false) => (icons::SHARP, pen),
        Mark::Corner(true) => (icons::ROUND, pen),
        Mark::Path(LineStyle::Straight) => (icons::STRAIGHT, pen),
        Mark::Path(LineStyle::Curve) => (icons::CURVE, pen),
        Mark::Path(LineStyle::Elbow) => (icons::ELBOW, pen),
        Mark::Head { start: true } => (icons::HEAD_START, pen),
        Mark::Head { start: false } => (icons::HEAD_END, pen),
        Mark::Heads { start, end } => (
            match (start, end) {
                (true, true) => icons::HEAD_BOTH,
                (true, false) => icons::HEAD_START,
                (false, true) => icons::HEAD_END,
                (false, false) => icons::ACROSS,
            },
            pen,
        ),
        Mark::Gradient(GradientDir::Down) => (icons::GRADIENT_DOWN, pen),
        Mark::Gradient(GradientDir::Right) => (icons::GRADIENT_RIGHT, pen),
        Mark::Gradient(GradientDir::DownRight) => (icons::GRADIENT_TOP_LEFT, pen),
        Mark::Gradient(GradientDir::UpRight) => (icons::GRADIENT_BOTTOM_LEFT, pen),
        Mark::Align(Align::Left) => (icons::ALIGN_LEFT, pen),
        Mark::Align(Align::Centre) => (icons::ALIGN_CENTRE, pen),
        Mark::Align(Align::Right) => (icons::ALIGN_RIGHT, pen),
        Mark::Align(Align::Top) => (icons::ALIGN_TOP, pen),
        Mark::Align(Align::Middle) => (icons::ALIGN_MIDDLE, pen),
        Mark::Align(Align::Bottom) => (icons::ALIGN_BOTTOM, pen),
        Mark::Spread { across: true } => (icons::SPREAD_ACROSS, pen),
        Mark::Spread { across: false } => (icons::SPREAD_DOWN, pen),
        Mark::TextAlign(TextAlign::Left) => (icons::TEXT_LEFT, pen),
        Mark::TextAlign(TextAlign::Centre) => (icons::TEXT_CENTRE, pen),
        Mark::TextAlign(TextAlign::Right) => (icons::TEXT_RIGHT, pen),
        Mark::Speed => (icons::SPEED, pen),
        Mark::More { open: false } => (icons::CHEVRON_DOWN, pen),
        Mark::More { open: true } => (icons::CHEVRON_UP, pen),
        Mark::Frame(BoxFrame::Card) => (icons::CARD_FRAME, pen),
        Mark::Frame(BoxFrame::Plain) => (icons::PLAIN_FRAME, pen),
        Mark::ZoomTo => (icons::ZOOM_TO, pen),
        Mark::Write => (icons::PEN, pen),
        Mark::Open => (icons::OPEN, pen),
        Mark::Delete => (icons::TRASH, pen),
        Mark::Letters(_) => return None,
    })
}

/// The icon for `icon`, in `color`.
fn mark(icon: Mark, color: Hsla) -> AnyElement {
    match (icon, glyph_of(icon)) {
        (_, Some((glyph, pen))) => icons::drawn(glyph, pen, color),
        (Mark::Letters(letters), None) => div()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .child(letters)
            .into_any_element(),
        (_, None) => div().into_any_element(),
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
