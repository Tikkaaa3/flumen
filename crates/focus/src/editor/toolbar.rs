//! The editor toolbar, one per window, centred at the top of the main pane
//! and acting on the pane that holds the keys. Its main row picks the tool:
//! the hand on a note space, select, text, draw, and image. Text and draw
//! swap the row for that tool's buttons and Done. One table per row gives
//! every button: the bar, its tooltips, its probes, and `--report-toolbar`
//! all read it, and a button's `Does` says both what a press does and when
//! it is lit. Each pane's own column at its right edge, with undo, redo,
//! and a note space's zoom, is `column`.

use focus_model::{
    BlockKind, CodeLang, Document, HeadingLevel, Mark, MarkSet, Selection, TextRange,
};
use gpui::{
    AnyElement, App, Bounds, Entity, Hsla, Pixels, Render, Role, Toggled, Window, canvas, div,
    point, prelude::*, px,
};

use super::DocumentEditor;
use super::ink::Tool;
use crate::keys;
use crate::platform::{CAPTION_FONT, UI_FONT};
use crate::replay::probe;
use crate::report::{ToolbarItemLine, ToolbarReport, ToolbarSnapshot};
use crate::theme::Theme;

pub const HEIGHT: Pixels = px(38.);
/// How far the floating toolbar sits below the pane's top.
pub const TOP: Pixels = px(10.);

/// Where the toolbar's pill ends, from the pane's top.
pub fn bottom() -> Pixels {
    TOP + HEIGHT
}
const BUTTON: Pixels = px(30.);
/// How narrow a button gets in a narrow pane, where the buttons shrink so
/// the whole row stays in view.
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
    Quote,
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
            BlockKind::Quote => Shape::Quote,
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
            Shape::Quote => BlockKind::Quote,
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

    /// The kind a press gives when there is no box yet on a canvas: toggles
    /// back to a paragraph if `current` already has this shape, else this shape.
    pub fn applied_to_kind(self, current: BlockKind) -> BlockKind {
        if Shape::of(current) == Some(self) {
            return BlockKind::Paragraph;
        }
        match self {
            Shape::Paragraph => BlockKind::Paragraph,
            Shape::Heading(level) => BlockKind::Heading(level),
            Shape::Bulleted => BlockKind::Bulleted,
            Shape::Numbered => BlockKind::Numbered,
            Shape::Check => BlockKind::Check { done: false },
            Shape::Card => BlockKind::Card,
            Shape::Quote => BlockKind::Quote,
            Shape::Code => match current {
                BlockKind::Code(lang) => BlockKind::Code(lang),
                _ => BlockKind::Code(CodeLang::Plain),
            },
        }
    }
}

/// A button that steps through a few kinds: each press gives the next,
/// and the last gives a paragraph.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cycle {
    /// Heading 1, 2, 3, then a paragraph.
    Heading,
    /// A bulleted list, a numbered one, then a paragraph.
    List,
}

impl Cycle {
    fn shapes(self) -> &'static [Shape] {
        match self {
            Cycle::Heading => &[
                Shape::Heading(HeadingLevel::One),
                Shape::Heading(HeadingLevel::Two),
                Shape::Heading(HeadingLevel::Three),
            ],
            Cycle::List => &[Shape::Bulleted, Shape::Numbered],
        }
    }

    fn holds(self, shape: Shape) -> bool {
        self.shapes().contains(&shape)
    }

    /// The shape a press gives `range`: the one after the shape its blocks
    /// share, or the first when they share none of this button's.
    pub fn applied(self, doc: &Document, range: TextRange) -> BlockKind {
        let shapes = self.shapes();
        let next = match Shape::shared(doc, range).and_then(|s| shapes.iter().position(|x| *x == s))
        {
            Some(ix) if ix + 1 == shapes.len() => return BlockKind::Paragraph,
            Some(ix) => shapes[ix + 1],
            None => shapes[0],
        };
        match next {
            Shape::Heading(level) => BlockKind::Heading(level),
            Shape::Numbered => BlockKind::Numbered,
            _ => BlockKind::Bulleted,
        }
    }

    /// The kind a press gives when there is no box yet on a canvas: cycles
    /// through this button's shapes, then back to a paragraph.
    pub fn applied_to_kind(self, current: BlockKind) -> BlockKind {
        let shapes = self.shapes();
        let next = match Shape::of(current).and_then(|s| shapes.iter().position(|x| *x == s)) {
            Some(ix) if ix + 1 == shapes.len() => return BlockKind::Paragraph,
            Some(ix) => shapes[ix + 1],
            None => shapes[0],
        };
        match next {
            Shape::Heading(level) => BlockKind::Heading(level),
            Shape::Numbered => BlockKind::Numbered,
            _ => BlockKind::Bulleted,
        }
    }
}

/// What pressing a button does, which also says what lights it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Does {
    /// The main row: the hand pans a note space, select is the usual
    /// pointer, and text and draw swap the row.
    Hand,
    Select,
    TextRow,
    Draw,
    Image,
    Shape(Shape),
    Cycle(Cycle),
    Mark(Mark),
    /// Opens the field for a link over the selection, or the link at the
    /// caret.
    Link,
    Tool(Tool),
    /// Keeps the tool after a shape or line is drawn, instead of going back
    /// to Select.
    KeepTool,
    /// Back to the main row, as `Esc` is.
    Done,
}

enum Icon {
    Glyph(&'static str),
    Label(&'static str),
    Word(&'static str),
    Lasso,
    Arrow,
    Pan,
    Card,
    Rectangle,
    Diamond,
    Ellipse,
    Frame,
    Line,
    LineArrow,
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

/// The keep-tool lock, on a note space's draw row.
const KEEP: Item = item(
    "bar-keep-tool",
    Icon::Glyph("\u{E72E}"),
    "Keep the tool after drawing (Q)",
    Does::KeepTool,
);

/// The main row. The hand shows only on a note space. The shapes are in
/// the draw row.
const MAIN: &[&[Item]] = &[
    &[
        item("bar-hand", Icon::Pan, "Hand (hold Space)", Does::Hand),
        item("bar-select", Icon::Arrow, "Select (Esc)", Does::Select),
    ],
    &[
        item("bar-text-tool", Icon::Label("T"), "Text", Does::TextRow),
        item(
            "bar-new-card",
            Icon::Card,
            "Flashcard (click to place one, or type ?? )",
            Does::Shape(Shape::Card),
        ),
        item(
            "bar-draw",
            Icon::Glyph("\u{EE56}"),
            "Draw (Ctrl+D)",
            Does::Draw,
        ),
        item(
            "bar-image",
            Icon::Glyph("\u{E91B}"),
            "Image (paste or drag one in)",
            Does::Image,
        ),
    ],
];

/// The text row, in groups a separator divides.
const TEXT: &[&[Item]] = &[
    &[
        item(
            "bar-text",
            Icon::Label("\u{00B6}"),
            "Paragraph",
            Does::Shape(Shape::Paragraph),
        ),
        item(
            "bar-heading",
            Icon::Label("H"),
            "Heading (type # , ## or ### )",
            Does::Cycle(Cycle::Heading),
        ),
        item(
            "bar-list",
            Icon::Glyph("\u{E8FD}"),
            "List (type - or 1. )",
            Does::Cycle(Cycle::List),
        ),
        item(
            "bar-checklist",
            Icon::Glyph("\u{E9D5}"),
            "Checklist (type [ ] ; Tab moves a line in)",
            Does::Shape(Shape::Check),
        ),
        item(
            "bar-quote",
            Icon::Label("\u{201C}"),
            "Quote (type > )",
            Does::Shape(Shape::Quote),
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
            "bar-highlight",
            Icon::Glyph("\u{E7E6}"),
            "Highlight (Ctrl+Shift+H, or type ==text==)",
            Does::Mark(Mark::Highlight),
        ),
        item(
            "bar-strike",
            Icon::Glyph("\u{EDE0}"),
            "Strikethrough (Ctrl+Shift+X, or type ~~text~~)",
            Does::Mark(Mark::Strike),
        ),
        item(
            "bar-link",
            Icon::Glyph("\u{E71B}"),
            "Link (Ctrl+Shift+K)",
            Does::Link,
        ),
        item(
            "bar-code",
            Icon::Glyph("\u{E943}"),
            "Code (type ```)",
            Does::Shape(Shape::Code),
        ),
    ],
    &[item(
        "bar-done",
        Icon::Word("Done"),
        "Done (Esc)",
        Does::Done,
    )],
];

/// The draw row: the pens and erasers, the lasso, and the shape tools. What
/// each draws with is in the settings panel.
const DRAW: &[&[Item]] = &[
    &[
        KEEP,
        item(
            "bar-pen",
            Icon::Glyph(crate::platform::GLYPH_PEN),
            "Pen (P)",
            Does::Tool(Tool::Pen),
        ),
        item(
            "bar-highlighter",
            Icon::Glyph("\u{E7E6}"),
            "Highlighter (H)",
            Does::Tool(Tool::Highlighter),
        ),
        item(
            "bar-eraser",
            Icon::Glyph(crate::platform::GLYPH_ERASER),
            "Eraser (E)",
            Does::Tool(Tool::Eraser),
        ),
        item(
            "bar-stroke-eraser",
            Icon::Glyph(crate::platform::GLYPH_STROKE_ERASER),
            "Stroke eraser (X)",
            Does::Tool(Tool::StrokeEraser),
        ),
        item(
            "bar-lasso",
            Icon::Lasso,
            "Lasso (S)",
            Does::Tool(Tool::Lasso),
        ),
    ],
    &[
        item(
            "bar-rectangle",
            Icon::Rectangle,
            "Rectangle (R)",
            Does::Tool(Tool::Rectangle),
        ),
        item(
            "bar-diamond",
            Icon::Diamond,
            "Diamond (D)",
            Does::Tool(Tool::Diamond),
        ),
        item(
            "bar-ellipse",
            Icon::Ellipse,
            "Ellipse (O)",
            Does::Tool(Tool::Ellipse),
        ),
        item("bar-frame", Icon::Frame, "Frame", Does::Tool(Tool::Frame)),
        item("bar-line", Icon::Line, "Line (L)", Does::Tool(Tool::Line)),
        item(
            "bar-arrow",
            Icon::LineArrow,
            "Arrow (A)",
            Does::Tool(Tool::Arrow),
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
    /// The main row. `canvas` shows the hand, and `hand` says it is the
    /// tool. `card` says a click on the note space places a card.
    Main {
        canvas: bool,
        hand: bool,
        card: bool,
    },
    /// The text row, with what the selection holds. `None` without a caret,
    /// which leaves every block and mark button inert.
    Text { at: Option<Target> },
    Draw {
        tool: Tool,
        /// A note space, where the frame tool and the lock show.
        canvas: bool,
        keep: bool,
    },
}

/// What the text row's buttons light from: the shape every selected block
/// shares, and the marks a mark shortcut would take away. `marks` is `None`
/// when the caret or the whole selection is in code, which takes no marks.
#[derive(Clone, Copy, PartialEq)]
pub struct Target {
    shape: Option<Shape>,
    marks: Option<MarkSet>,
    /// The caret or the selection is on a link.
    link: bool,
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
        let link = doc.block(range.start().block).is_some_and(|block| {
            let marks = block.marks();
            match range.is_empty() {
                true => marks.link_at(range.start().offset).is_some(),
                false => marks.links_in(range.start().offset..range.start().offset + 1),
            }
        });
        Some(Target { shape, marks, link })
    }

    /// On a canvas before any box exists yet: reflects the pre-selected block
    /// kind and inline marks the next box will start with.
    pub fn pending(kind: BlockKind, typing: Option<MarkSet>) -> Target {
        let shape = Shape::of(kind);
        let marks = if kind.is_code() {
            None
        } else {
            Some(typing.unwrap_or(MarkSet::EMPTY))
        };
        Target {
            shape,
            marks,
            link: false,
        }
    }
}

impl State {
    fn rows(self) -> (&'static str, &'static [&'static [Item]]) {
        match self {
            State::Main { .. } => ("main", MAIN),
            State::Text { .. } => ("text", TEXT),
            State::Draw { .. } => ("draw", DRAW),
        }
    }

    /// Whether the row shows `item`: the hand and the frame tool only on a
    /// note space.
    fn shows(self, item: &Item) -> bool {
        !matches!(
            (self, item.does),
            (State::Main { canvas: false, .. }, Does::Hand) | (
                State::Draw { canvas: false, .. },
                Does::Tool(Tool::Frame) | Does::KeepTool
            )
        )
    }

    /// Whether the row shows `item` on a PDF page, where an image has no
    /// place and the PDF pane pans.
    fn shows_on(self, item: &Item, pdf: bool) -> bool {
        self.shows(item) && !(pdf && matches!(item.does, Does::Image | Does::Hand))
    }

    fn lit(self, does: Does) -> bool {
        match (self, does) {
            (State::Main { hand, .. }, Does::Hand) => hand,
            (State::Main { hand, card, .. }, Does::Select) => !hand && !card,
            (State::Main { card, .. }, Does::Shape(Shape::Card)) => card,
            (State::Draw { keep, .. }, Does::KeepTool) => keep,
            (State::Text { at: Some(at) }, Does::Shape(shape)) => at.shape == Some(shape),
            (State::Text { at: Some(at) }, Does::Cycle(cycle)) => {
                at.shape.is_some_and(|shape| cycle.holds(shape))
            }
            (State::Text { at: Some(at) }, Does::Mark(mark)) => {
                at.marks.is_some_and(|marks| marks.contains(mark))
            }
            (State::Text { at: Some(at) }, Does::Link) => at.link,
            (State::Draw { tool, .. }, Does::Tool(t)) => t == tool,
            _ => false,
        }
    }

    /// Why a press of `does` would do nothing, which its tooltip adds.
    fn inert(self, does: Does) -> Option<&'static str> {
        match (self, does) {
            (
                State::Text { at: None },
                Does::Shape(_) | Does::Cycle(_) | Does::Mark(_) | Does::Link,
            ) => Some(NO_CARET),
            (
                State::Text {
                    at: Some(Target { marks: None, .. }),
                },
                Does::Mark(_) | Does::Link,
            ) => Some(IN_CODE),
            _ => None,
        }
    }
}

/// The bar for `editor`, centred in its strip. Each press goes to
/// `DocumentEditor::press`, and leaves the keys where they were, then gives
/// them to `editor`.
pub fn bar(editor: Entity<DocumentEditor>, theme: &Theme, cx: &mut App) -> AnyElement {
    let state = editor.read(cx).bar_state(cx);
    let pdf = editor.read(cx).is_pdf();
    let (name, rows) = state.rows();
    ToolbarReport::observe(cx, || ToolbarSnapshot {
        bar: name,
        items: rows
            .iter()
            .flat_map(|group| group.iter())
            .filter(|item| state.shows_on(item, pdf))
            .map(|item| ToolbarItemLine {
                id: item.id,
                lit: state.lit(item.does),
                inert: state.inert(item.does).is_some(),
                tip: item.tip,
            })
            .collect(),
    });
    // A press on the bar is the bar's: it never reaches the page under it,
    // which would place a caret or start a box before the button acts.
    let pill = div()
        .id("toolbar")
        .occlude()
        .role(Role::Toolbar)
        .aria_label("Editor toolbar")
        .flex()
        .flex_shrink(1.)
        .min_w_0()
        .h(HEIGHT)
        .px(px(3.))
        .items_center()
        .gap(px(2.))
        .overflow_hidden()
        .rounded(px(11.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .shadow_md()
        .cursor_default()
        .children(
            rows.iter()
                .filter(|group| group.iter().any(|item| state.shows_on(item, pdf)))
                .enumerate()
                .map(|(ix, group)| {
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap(px(2.))
                        .when(ix > 0, |row| row.child(separator(theme)))
                        .children(group.iter().filter(|item| state.shows_on(item, pdf)).map(
                            |item| button(item, state, editor.clone(), theme).into_any_element(),
                        ))
                }),
        );
    // It floats over the note at the top centre, where the 48 px band was.
    div()
        .absolute()
        .top(TOP)
        .left_0()
        .right_0()
        .flex()
        .px(px(56.))
        .justify_center()
        .child(pill)
        .into_any_element()
}

fn button(
    item: &'static Item,
    state: State,
    editor: Entity<DocumentEditor>,
    theme: &Theme,
) -> impl IntoElement {
    let lit = state.lit(item.does);
    let note = state.inert(item.does);
    let inert = note.is_some();
    let hover = theme.hover;
    let wide = matches!(item.icon, Icon::Word(_));
    // The tool you hold is in the accent colour, as where you are is.
    let color = if lit { theme.accent } else { theme.muted };
    keys::keep_keys_on_click(div().id(item.id))
        .role(Role::Button)
        .cursor_pointer()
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
        .when(lit, |b| b.bg(theme.accent_soft))
        .when(inert, |b| keys::disabled(b.opacity(0.4), true))
        .when(!lit && !inert, |b| b.hover(move |s| s.bg(hover)))
        .when(!inert, |b| {
            b.on_click(move |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    window.focus(&editor.focus.clone(), cx);
                    editor.press(item.does, window, cx)
                })
            })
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

/// What a button of a pane's column does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PaneDoes {
    Undo,
    Redo,
    ZoomIn,
    ZoomOut,
    Fit,
}

/// Where the pill sits: under the pane's `...`, at its right edge.
pub const PILL_TOP: Pixels = px(52.);
pub const PILL_RIGHT: Pixels = px(10.);

/// The pill at a pane's right edge: undo and redo, then zoom in, zoom out,
/// and fit under a line, on a note space and a note page alike. It sits
/// inside the editor's own keyed div, so a press gives the editor the keys.
pub fn column(theme: &Theme, cx: &mut gpui::Context<DocumentEditor>) -> AnyElement {
    let buttons: &[(&'static str, &'static str, &'static str, PaneDoes)] = &[
        ("pane-undo", "\u{E7A7}", "Undo (Ctrl+Z)", PaneDoes::Undo),
        ("pane-redo", "\u{E7A6}", "Redo (Ctrl+Y)", PaneDoes::Redo),
        (
            "pane-zoom-in",
            "\u{E8A3}",
            "Zoom in (Ctrl+=)",
            PaneDoes::ZoomIn,
        ),
        (
            "pane-zoom-out",
            "\u{E71F}",
            "Zoom out (Ctrl+-)",
            PaneDoes::ZoomOut,
        ),
        ("pane-fit", "\u{E9A6}", "Fit", PaneDoes::Fit),
    ];
    let hover = theme.hover;
    let border = theme.border;
    pill_frame(theme)
        .children(buttons.iter().map(|&(id, glyph, tip, does)| {
            let line = (does == PaneDoes::ZoomIn).then(|| pill_line(border));
            div().flex().flex_col().items_center().children(line).child(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(tip)
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .rounded(px(7.))
                    .font_family(CAPTION_FONT)
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .hover(move |s| s.bg(hover))
                    .tooltip(move |_, cx| {
                        cx.new(|_| Tip {
                            text: tip,
                            note: None,
                        })
                        .into()
                    })
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |editor, _, window, cx| {
                            editor.press_pane(does, window, cx)
                        }),
                    )
                    .child(glyph)
                    .child(probe(id, 0)),
            )
        }))
        .into_any_element()
}

/// The vertical pill's frame at a pane's right edge, which the editor and
/// a PDF's pane both fill.
/// It takes every press on it, so none reaches the page under it.
pub fn pill_frame(theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id("pane-pill")
        .occlude()
        .absolute()
        .top(PILL_TOP)
        .right(PILL_RIGHT)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(1.))
        .p(px(3.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .shadow_sm()
        .cursor_default()
}

/// The line between the pill's undo and its zoom.
pub fn pill_line(color: Hsla) -> impl IntoElement {
    div().w(px(16.)).h(px(1.)).my(px(3.)).bg(color)
}

/// `color` is the button's text colour, which a drawn icon can't inherit.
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
        Icon::Word(word) => div()
            .font_family(UI_FONT)
            .text_size(px(13.))
            .text_color(theme.text)
            .child(word)
            .into_any_element(),
        Icon::Lasso => lasso(color),
        Icon::Arrow => arrow(color),
        Icon::Pan => pan(color),
        // Two cards, one behind the other, the front one with a line of
        // writing: a deck, as study apps draw one.
        Icon::Card => drawn(
            color,
            |at, path| {
                let rounded = |path: &mut gpui::PathBuilder, l: f32, t: f32, r: f32, b: f32| {
                    let k = 1.6;
                    path.move_to(at(l + k, t));
                    path.line_to(at(r - k, t));
                    path.curve_to(at(r, t + k), at(r, t));
                    path.line_to(at(r, b - k));
                    path.curve_to(at(r - k, b), at(r, b));
                    path.line_to(at(l + k, b));
                    path.curve_to(at(l, b - k), at(l, b));
                    path.line_to(at(l, t + k));
                    path.curve_to(at(l + k, t), at(l, t));
                };
                rounded(path, -7., -2.5, 4., 6.5);
                // The card behind shows only past the front one's corner.
                path.move_to(at(-4., -2.5));
                path.line_to(at(-4., -4.));
                path.curve_to(at(-2.4, -5.5), at(-4., -5.5));
                path.line_to(at(5.4, -5.5));
                path.curve_to(at(7., -3.9), at(7., -5.5));
                path.line_to(at(7., 2.));
                path.curve_to(at(5.4, 3.5), at(7., 3.5));
                path.line_to(at(4., 3.5));
                path.move_to(at(-4.5, 2.));
                path.line_to(at(1.5, 2.));
            },
            false,
        ),
        Icon::Rectangle => drawn(
            color,
            |at, path| {
                path.move_to(at(-6.5, -4.5));
                path.line_to(at(6.5, -4.5));
                path.line_to(at(6.5, 4.5));
                path.line_to(at(-6.5, 4.5));
                path.close();
            },
            false,
        ),
        Icon::Diamond => drawn(
            color,
            |at, path| {
                path.move_to(at(0., -6.5));
                path.line_to(at(7., 0.));
                path.line_to(at(0., 6.5));
                path.line_to(at(-7., 0.));
                path.close();
            },
            false,
        ),
        Icon::Ellipse => drawn(
            color,
            |at, path| {
                let ring = |k: usize| {
                    let a = std::f32::consts::TAU * k as f32 / 24.;
                    at(7. * a.cos(), 5. * a.sin())
                };
                path.move_to(ring(0));
                for k in 1..24 {
                    path.line_to(ring(k));
                }
                path.close();
            },
            false,
        ),
        Icon::Frame => drawn(
            color,
            |at, path| {
                path.move_to(at(-6.5, -2.5));
                path.line_to(at(6.5, -2.5));
                path.line_to(at(6.5, 5.5));
                path.line_to(at(-6.5, 5.5));
                path.close();
                path.move_to(at(-6.5, -5.5));
                path.line_to(at(-1., -5.5));
            },
            false,
        ),
        Icon::Line => drawn(
            color,
            |at, path| {
                path.move_to(at(-6., 5.));
                path.line_to(at(6., -5.));
            },
            false,
        ),
        Icon::LineArrow => drawn(
            color,
            |at, path| {
                path.move_to(at(-6., 5.));
                path.line_to(at(6., -5.));
                path.move_to(at(1., -5.));
                path.line_to(at(6., -5.));
                path.line_to(at(6., 0.));
            },
            false,
        ),
    }
}

/// A tooltip: the button's name and keyboard way, and under it why an
/// inert button does nothing.
struct Tip {
    text: &'static str,
    note: Option<&'static str>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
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

fn separator(theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(18.))
        .mx(px(4.))
        .bg(theme.border)
}

/// A drawn icon, `size` px square, painted by `paint` around its centre.
fn drawn(
    color: Hsla,
    paint: impl Fn(&dyn Fn(f32, f32) -> gpui::Point<Pixels>, &mut gpui::PathBuilder) + 'static,
    filled: bool,
) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let c = bounds.center();
            let at = |x: f32, y: f32| point(c.x + px(x), c.y + px(y));
            let mut path = match filled {
                true => gpui::PathBuilder::fill(),
                false => gpui::PathBuilder::stroke(px(1.25)),
            };
            paint(&at, &mut path);
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(16.))
    .into_any_element()
}

/// The select tool: a pointer arrow.
fn arrow(color: Hsla) -> AnyElement {
    drawn(
        color,
        |at, path| {
            path.move_to(at(-4., -6.5));
            path.line_to(at(-4., 5.));
            path.line_to(at(-1., 2.));
            path.line_to(at(1.5, 6.5));
            path.line_to(at(3., 5.8));
            path.line_to(at(0.6, 1.2));
            path.line_to(at(4.5, 1.));
            path.close();
        },
        true,
    )
}

/// The hand: arrows out to the four sides, as a drag moves the view.
fn pan(color: Hsla) -> AnyElement {
    drawn(
        color,
        |at, path| {
            path.move_to(at(0., -7.));
            path.line_to(at(0., 7.));
            path.move_to(at(-7., 0.));
            path.line_to(at(7., 0.));
            for (dx, dy) in [(0., -1.), (0., 1.), (-1., 0.), (1., 0.)] {
                let tip = at(7. * dx, 7. * dy);
                let side = |s: f32| {
                    at(
                        7. * dx - 2.5 * dx + 2.5 * dy * s,
                        7. * dy - 2.5 * dy + 2.5 * dx * s,
                    )
                };
                path.move_to(side(1.));
                path.line_to(tip);
                path.line_to(side(-1.));
            }
        },
        false,
    )
}

/// The lasso has no glyph in Segoe Fluent Icons, so it is drawn: a dashed
/// loop with a short rope from its lower left.
fn lasso(color: Hsla) -> AnyElement {
    drawn(
        color,
        |at, path| {
            let on_loop = |turn: f32| {
                let a = std::f32::consts::TAU * turn;
                at(6.5 * a.cos(), -1.5 + 4.5 * a.sin())
            };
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
        },
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_has_its_own_probe_within_a_row() {
        for rows in [MAIN, TEXT, DRAW] {
            let mut ids: Vec<&str> = rows
                .iter()
                .flat_map(|group| group.iter().map(|item| item.id))
                .collect();
            let count = ids.len();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), count);
        }
    }

    #[test]
    fn the_hand_shows_only_on_a_note_space() {
        let hand = &MAIN[0][0];
        assert!(
            State::Main {
                canvas: true,
                hand: false,
                card: false,
            }
            .shows(hand)
        );
        assert!(
            !State::Main {
                canvas: false,
                hand: false,
                card: false,
            }
            .shows(hand)
        );
        assert!(
            State::Main {
                canvas: false,
                hand: false,
                card: false,
            }
            .lit(Does::Select)
        );
        assert!(
            State::Main {
                canvas: true,
                hand: true,
                card: false,
            }
            .lit(Does::Hand)
        );
    }
}
