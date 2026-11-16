//! The toolbar across the top of the editor. Its text row offers every
//! block kind and mark, and Draw, which turns the same row into the drawing
//! tools with a Done button. One table per row gives every button: the
//! bar, its tooltips, its probes, and `--report-toolbar` all read it, and a
//! button's `Does` says both what a press does and when it is lit.

use focus_model::{
    BlockKind, CodeLang, Document, HeadingLevel, InkColor, InkWidth, Mark, MarkSet, Selection,
    TextRange,
};
use gpui::{
    AnyElement, Bounds, Context, Hsla, Pixels, Render, Role, Toggled, Window, canvas, div, point,
    prelude::*, px,
};

use super::DocumentEditor;
use super::ink::{DrawStyle, Tool};
use crate::keys;
use crate::platform::{CAPTION_FONT, MONO_FONT, UI_FONT};
use crate::replay::probe;
use crate::report::{ToolbarItemLine, ToolbarReport, ToolbarSnapshot};
use crate::theme::Theme;

pub const HEIGHT: Pixels = px(36.);
const BUTTON: Pixels = px(28.);
/// How narrow a button gets in a narrow window, where the buttons shrink so
/// the whole row stays in view: the editor beside the rail of a 640 px
/// window is about 406 px wide, and the text row about 448 px.
const NARROWEST: Pixels = px(22.);
const NO_CARET: &str = "Click in a text box first";
const IN_CODE: &str = "Code has no formatting";

/// A block kind as the bar offers it: a checklist line is one shape done
/// or not, and a code block one in any language.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Paragraph,
    Heading(HeadingLevel),
    Bulleted,
    Numbered,
    Check,
    Code,
    Card,
}

impl Shape {
    /// `None` for an image, which no shape button changes.
    fn of(kind: BlockKind) -> Option<Shape> {
        Some(match kind {
            BlockKind::Paragraph => Shape::Paragraph,
            BlockKind::Heading(level) => Shape::Heading(level),
            BlockKind::Bulleted => Shape::Bulleted,
            BlockKind::Numbered => Shape::Numbered,
            BlockKind::Check { .. } => Shape::Check,
            BlockKind::Code(_) => Shape::Code,
            BlockKind::Card => Shape::Card,
            BlockKind::Image { .. } => return None,
        })
    }

    /// The shape every block `range` touches has, when they share one.
    /// Images are skipped, as `Edit::SetKind` skips them.
    fn shared(doc: &Document, range: TextRange) -> Option<Shape> {
        let first = doc.index_of(range.start().block)?;
        let last = doc.index_of(range.end().block)?;
        let mut shapes =
            (first..=last).filter_map(|ix| doc.get(ix).and_then(|b| Shape::of(b.kind())));
        let shape = shapes.next()?;
        shapes.all(|other| other == shape).then_some(shape)
    }

    /// The kind a press gives every block in `range`: a paragraph when they
    /// all have this shape already, else this shape, with the language of
    /// the first code block among them for code.
    pub fn applied(self, doc: &Document, range: TextRange) -> BlockKind {
        if Shape::shared(doc, range) == Some(self) {
            return BlockKind::Paragraph;
        }
        match self {
            Shape::Paragraph => BlockKind::Paragraph,
            Shape::Heading(level) => BlockKind::Heading(level),
            Shape::Bulleted => BlockKind::Bulleted,
            Shape::Numbered => BlockKind::Numbered,
            Shape::Check => BlockKind::Check { done: false },
            Shape::Card => BlockKind::Card,
            Shape::Code => {
                let first = doc.index_of(range.start().block);
                let last = doc.index_of(range.end().block);
                let lang = first
                    .zip(last)
                    .and_then(|(first, last)| {
                        (first..=last).find_map(|ix| match doc.get(ix)?.kind() {
                            BlockKind::Code(lang) => Some(lang),
                            _ => None,
                        })
                    })
                    .unwrap_or(CodeLang::Plain);
                BlockKind::Code(lang)
            }
        }
    }
}

/// What pressing a button does, which also says what lights it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Does {
    Shape(Shape),
    Mark(Mark),
    Image,
    Draw,
    Tool(Tool),
    Width(InkWidth),
    Color(InkColor),
    Done,
}

enum Icon {
    Glyph(&'static str),
    Label(&'static str),
    Mono(&'static str),
    Word(&'static str),
    Lasso,
    Width(f32),
    Color(InkColor),
}

pub struct Item {
    /// The button's probe, and its name in `--report-toolbar`.
    pub id: &'static str,
    icon: Icon,
    pub tip: &'static str,
    pub does: Does,
}

const fn item(id: &'static str, icon: Icon, tip: &'static str, does: Does) -> Item {
    Item {
        id,
        icon,
        tip,
        does,
    }
}

/// The text row, in groups a separator divides.
const TEXT: &[&[Item]] = &[
    &[
        item(
            "bar-text",
            Icon::Label("T"),
            "Text",
            Does::Shape(Shape::Paragraph),
        ),
        item(
            "bar-h1",
            Icon::Label("H1"),
            "Heading 1 (type # )",
            Does::Shape(Shape::Heading(HeadingLevel::One)),
        ),
        item(
            "bar-h2",
            Icon::Label("H2"),
            "Heading 2 (type ## )",
            Does::Shape(Shape::Heading(HeadingLevel::Two)),
        ),
        item(
            "bar-h3",
            Icon::Label("H3"),
            "Heading 3 (type ### )",
            Does::Shape(Shape::Heading(HeadingLevel::Three)),
        ),
    ],
    &[
        item(
            "bar-bulleted",
            Icon::Glyph("\u{E8FD}"),
            "Bulleted list (type - )",
            Does::Shape(Shape::Bulleted),
        ),
        item(
            "bar-numbered",
            Icon::Glyph("\u{F168}"),
            "Numbered list (type 1. )",
            Does::Shape(Shape::Numbered),
        ),
        item(
            "bar-checklist",
            Icon::Glyph("\u{E9D5}"),
            "Checklist (type [ ] )",
            Does::Shape(Shape::Check),
        ),
    ],
    &[
        item(
            "bar-code",
            Icon::Glyph("\u{E943}"),
            "Code (type ```)",
            Does::Shape(Shape::Code),
        ),
        item(
            "bar-card",
            Icon::Glyph("\u{E7C4}"),
            "Flashcard (type ?? )",
            Does::Shape(Shape::Card),
        ),
        item(
            "bar-image",
            Icon::Glyph("\u{E91B}"),
            "Image (paste or drag one in)",
            Does::Image,
        ),
    ],
    &[
        item(
            "bar-bold",
            Icon::Glyph("\u{E8DD}"),
            "Bold (Ctrl+B)",
            Does::Mark(Mark::Bold),
        ),
        item(
            "bar-italic",
            Icon::Glyph("\u{E8DB}"),
            "Italic (Ctrl+I)",
            Does::Mark(Mark::Italic),
        ),
        item(
            "bar-inline-code",
            Icon::Mono("<>"),
            "Inline code (Ctrl+`)",
            Does::Mark(Mark::Code),
        ),
    ],
    &[item(
        "bar-draw",
        Icon::Glyph("\u{EE56}"),
        "Draw (Ctrl+D)",
        Does::Draw,
    )],
];

/// The draw row. The width buttons size the erasers while one is the
/// tool, and the pen otherwise.
const DRAW: &[&[Item]] = &[
    &[
        item(
            "bar-pen",
            Icon::Glyph(crate::platform::GLYPH_PEN),
            "Pen",
            Does::Tool(Tool::Pen),
        ),
        item(
            "bar-eraser",
            Icon::Glyph(crate::platform::GLYPH_ERASER),
            "Eraser",
            Does::Tool(Tool::Eraser),
        ),
        item(
            "bar-stroke-eraser",
            Icon::Glyph(crate::platform::GLYPH_STROKE_ERASER),
            "Stroke eraser",
            Does::Tool(Tool::StrokeEraser),
        ),
        item("bar-lasso", Icon::Lasso, "Lasso", Does::Tool(Tool::Lasso)),
    ],
    &[
        item(
            "bar-thin",
            Icon::Width(4.),
            "Thin",
            Does::Width(InkWidth::Fine),
        ),
        item(
            "bar-medium",
            Icon::Width(7.),
            "Medium",
            Does::Width(InkWidth::Medium),
        ),
        item(
            "bar-thick",
            Icon::Width(11.),
            "Thick",
            Does::Width(InkWidth::Bold),
        ),
    ],
    &[
        item(
            "bar-ink",
            Icon::Color(InkColor::Ink),
            "Ink",
            Does::Color(InkColor::Ink),
        ),
        item(
            "bar-red",
            Icon::Color(InkColor::Red),
            "Red",
            Does::Color(InkColor::Red),
        ),
        item(
            "bar-blue",
            Icon::Color(InkColor::Blue),
            "Blue",
            Does::Color(InkColor::Blue),
        ),
        item(
            "bar-green",
            Icon::Color(InkColor::Green),
            "Green",
            Does::Color(InkColor::Green),
        ),
    ],
    &[item(
        "bar-done",
        Icon::Word("Done"),
        "Done (Esc)",
        Does::Done,
    )],
];

/// What the bar shows, read from the editor each frame.
#[derive(Clone, Copy, PartialEq)]
pub enum State {
    /// The text row, with what the selection holds. `None` without a caret,
    /// which leaves every block and mark button inert, and Image too
    /// except on a canvas, which places an image without one.
    Text {
        at: Option<Target>,
        canvas: bool,
    },
    Draw {
        tool: Tool,
        style: DrawStyle,
    },
}

/// What the text row's buttons light from: the shape every selected block
/// shares, and the marks a mark shortcut would take away. `marks` is `None`
/// when the caret or the whole selection is in code, which takes no marks.
#[derive(Clone, Copy, PartialEq)]
pub struct Target {
    shape: Option<Shape>,
    marks: Option<MarkSet>,
}

impl Target {
    /// With a caret, the marks are those typed text takes, which a mark
    /// shortcut toggles. With a selection, they are those every markable
    /// byte has, which a mark shortcut removes.
    pub fn read(doc: &Document, at: Selection, typing: Option<MarkSet>) -> Option<Target> {
        let range = doc.range(at.anchor, at.head)?;
        let shape = Shape::shared(doc, range);
        let marks = if shape == Some(Shape::Code) {
            None
        } else if at.is_caret() {
            Some(typing.unwrap_or_else(|| doc.inherited_marks(at.head)))
        } else {
            Some(Mark::ALL.into_iter().fold(MarkSet::EMPTY, |set, mark| {
                set.with(mark, doc.marked(range, mark))
            }))
        };
        Some(Target { shape, marks })
    }
}

impl State {
    fn rows(self) -> (&'static str, &'static [&'static [Item]]) {
        match self {
            State::Text { .. } => ("text", TEXT),
            State::Draw { .. } => ("draw", DRAW),
        }
    }

    fn lit(self, does: Does) -> bool {
        match (self, does) {
            (State::Text { at: Some(at), .. }, Does::Shape(shape)) => at.shape == Some(shape),
            (State::Text { at: Some(at), .. }, Does::Mark(mark)) => {
                at.marks.is_some_and(|marks| marks.contains(mark))
            }
            (State::Draw { tool, .. }, Does::Tool(t)) => t == tool,
            (State::Draw { tool, mut style }, Does::Width(w)) => *style.width(tool) == w,
            (State::Draw { style, .. }, Does::Color(c)) => style.pen.color == c,
            _ => false,
        }
    }

    /// Why a press of `does` would do nothing, which its tooltip adds.
    fn inert(self, does: Does) -> Option<&'static str> {
        match (self, does) {
            (State::Text { at: None, .. }, Does::Shape(_) | Does::Mark(_)) => Some(NO_CARET),
            (
                State::Text {
                    at: None,
                    canvas: false,
                },
                Does::Image,
            ) => Some(NO_CARET),
            (
                State::Text {
                    at: Some(Target { marks: None, .. }),
                    ..
                },
                Does::Mark(_),
            ) => Some(IN_CODE),
            _ => None,
        }
    }
}

/// The bar for `state`. Each press goes to `DocumentEditor::press`.
pub fn bar(state: State, theme: &Theme, cx: &mut Context<DocumentEditor>) -> AnyElement {
    let (name, rows) = state.rows();
    ToolbarReport::observe(cx, || ToolbarSnapshot {
        bar: name,
        items: rows
            .iter()
            .flat_map(|group| group.iter())
            .map(|item| ToolbarItemLine {
                id: item.id,
                lit: state.lit(item.does),
                inert: state.inert(item.does).is_some(),
                tip: item.tip,
            })
            .collect(),
    });
    div()
        .flex_none()
        .h(HEIGHT)
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(2.))
        .overflow_hidden()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .cursor_default()
        .children(rows.iter().enumerate().map(|(ix, group)| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(2.))
                .when(ix > 0, |row| row.child(separator(theme)))
                .children(
                    group
                        .iter()
                        .map(|item| button(item, state, theme, cx).into_any_element()),
                )
        }))
        .into_any_element()
}

fn button(
    item: &'static Item,
    state: State,
    theme: &Theme,
    cx: &mut Context<DocumentEditor>,
) -> impl IntoElement {
    let lit = state.lit(item.does);
    let note = state.inert(item.does);
    let inert = note.is_some();
    let hover = theme.hover;
    let wide = matches!(item.icon, Icon::Word(_));
    let color = if lit { theme.text } else { theme.muted };
    div()
        .id(item.id)
        .role(Role::Button)
        .aria_label(item.tip)
        .when(lit, |b| b.aria_toggled(Toggled::True))
        .when_some(note, |b, note| b.aria_description(note))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .h(BUTTON)
        .map(|b| match wide {
            true => b.flex_none().min_w(BUTTON).px(px(10.)),
            false => b.flex_shrink(1.).w(BUTTON).min_w(NARROWEST),
        })
        .rounded(px(6.))
        .text_color(color)
        .when(lit, |b| b.bg(theme.selected))
        .when(inert, |b| keys::disabled(b.opacity(0.4), true))
        .when(!lit && !inert, |b| b.hover(move |s| s.bg(hover)))
        .when(!inert, |b| {
            b.on_click(
                cx.listener(move |editor, _, window, cx| editor.press(item.does, window, cx)),
            )
        })
        .tooltip(move |_, cx| {
            cx.new(|_| Tip {
                text: item.tip,
                note,
            })
            .into()
        })
        .child(icon(&item.icon, color, theme))
        .child(probe(item.id, 0))
}

/// `color` is the button's text colour, which the drawn lasso can't
/// inherit.
fn icon(icon: &Icon, color: Hsla, theme: &Theme) -> AnyElement {
    match *icon {
        Icon::Glyph(glyph) => div()
            .font_family(CAPTION_FONT)
            .text_size(px(15.))
            .child(glyph)
            .into_any_element(),
        Icon::Label(label) => div()
            .font_family(UI_FONT)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_size(px(13.))
            .child(label)
            .into_any_element(),
        Icon::Mono(label) => div()
            .font_family(MONO_FONT)
            .text_size(px(13.))
            .child(label)
            .into_any_element(),
        Icon::Word(word) => div()
            .font_family(UI_FONT)
            .text_size(px(13.))
            .text_color(theme.text)
            .child(word)
            .into_any_element(),
        Icon::Lasso => lasso(color),
        Icon::Width(size) => dot(size, theme.text),
        Icon::Color(color) => dot(14., theme.ink(color)),
    }
}

/// A tooltip: the button's name and keyboard way, and under it why an
/// inert button does nothing.
struct Tip {
    text: &'static str,
    note: Option<&'static str>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ToolbarReport::tip(cx, self.text, self.note);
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
            .child(self.text)
            .children(
                self.note
                    .map(|note| div().text_color(theme.muted).child(note)),
            )
    }
}

fn dot(size: f32, color: Hsla) -> AnyElement {
    div()
        .size(px(size))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

fn separator(theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(18.))
        .mx(px(4.))
        .bg(theme.border)
}

/// The lasso has no glyph in Segoe Fluent Icons, so it is drawn: a dashed
/// loop with a short rope from its lower left.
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
    fn every_button_has_its_own_probe() {
        let mut ids: Vec<&str> = TEXT
            .iter()
            .chain(DRAW)
            .flat_map(|group| group.iter().map(|item| item.id))
            .collect();
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count);
    }
}
