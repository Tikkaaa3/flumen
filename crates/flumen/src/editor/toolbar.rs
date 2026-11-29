//! The editor toolbar, laid out in one of two styles, Settings' Toolbar.
//! The Dock floats at the bottom centre of the pane that holds the keys;
//! the Ribbon is lines under the title bar, one per window, acting on that
//! pane. Either way the main row picks the tool: the hand on a note space,
//! select, text, the flashcard, draw, and image, and text and draw bring
//! that tool's row with Done. One table per row gives every button: both
//! styles, the tooltips, the probes, and `--report-toolbar` all read it,
//! and a button's `Does` says both what a press does and when it is lit.
//! Undo, redo, and zoom are `cluster` in a pane's bottom-right corner in the
//! Dock, and on the Ribbon's first line.

use std::rc::Rc;

use flumen_model::{
    BlockKind, Callout, CalloutLook, CodeLang, Document, HeadingLevel, Mark, MarkSet, Selection,
    TextRange,
};
use gpui::{
    AnyElement, App, Entity, Hsla, Pixels, Render, Role, SharedString, Toggled, Window, canvas,
    div, prelude::*, px,
};

use super::DocumentEditor;
use super::icons::{self, Glyph};
use super::ink::Tool;
use crate::key_sheet::{self, Way, boxed};
use crate::keys;
use crate::platform::UI_FONT;
use crate::replay::probe;
use crate::report::{ToolbarItemLine, ToolbarReport, ToolbarSnapshot};
use crate::theme::Theme;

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
    Callout(CalloutLook),
    Table,
}

impl Shape {
    /// `None` for an image or a divider, which no shape button changes.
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
            BlockKind::Callout(callout) => Shape::Callout(callout.look),
            BlockKind::Table(_) => Shape::Table,
            BlockKind::Image { .. }
            | BlockKind::Divider
            | BlockKind::NoteCard { .. }
            | BlockKind::LinkCard => return None,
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
    /// the first code block among them for code. Code blocks already among
    /// them keep their own language (`Edit::SetKind` leaves them).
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
            Shape::Callout(look) => BlockKind::Callout(Callout::new(look)),
            Shape::Table => BlockKind::Table(flumen_model::Table::new(1, true)),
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
            Shape::Callout(look) => BlockKind::Callout(Callout::new(look)),
            Shape::Table => BlockKind::Table(flumen_model::Table::new(1, true)),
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
        next.kind()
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
        next.kind()
    }
}

impl Shape {
    /// The kind a cycle's shape gives.
    fn kind(self) -> BlockKind {
        match self {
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
    /// Opens the picker for a note card, on a note space.
    NoteCard,
    Shape(Shape),
    Cycle(Cycle),
    /// Opens the menu of callout looks, for the caret or the selection.
    CalloutMenu,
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
    Drawn(Glyph),
    Word(&'static str),
}

pub struct Item {
    /// The button's probe, and its name in `--report-toolbar`.
    pub id: &'static str,
    icon: Icon,
    /// What the tooltip and a screen reader call it.
    pub name: &'static str,
    /// The ways the keys do what it does, which its tooltip reads from the
    /// live keymap: no button writes its own keys.
    pub ways: &'static [Way],
    pub does: Does,
}

impl Item {
    /// Its tooltip, "Bold · Ctrl+B", as both styles show it.
    pub fn tip(&self, cx: &App) -> SharedString {
        key_sheet::tip(self.name, self.ways, cx)
    }
}

const fn item(
    id: &'static str,
    icon: Icon,
    name: &'static str,
    ways: &'static [Way],
    does: Does,
) -> Item {
    Item {
        id,
        icon,
        name,
        ways,
        does,
    }
}

const fn drawn(glyph: Glyph) -> Icon {
    Icon::Drawn(glyph)
}

/// An action's keys where the caret is in a note's text.
const fn on_page(action: key_sheet::ActionFn) -> Way {
    Way::Bound(action, key_sheet::PAGE)
}

/// An action's keys while the draw row is open.
const fn drawing(action: key_sheet::ActionFn) -> Way {
    Way::Bound(action, key_sheet::DRAWING)
}

/// `Esc` leaves the text or draw row, and the tool in hand.
const ESC: &[Way] = &[on_page(boxed::<super::LeaveDraw>)];

/// The keep-tool lock, on a note space's draw row.
const KEEP: Item = item(
    "bar-keep-tool",
    drawn(icons::LOCK),
    "Keep the tool after drawing",
    &[drawing(boxed::<super::KeepTool>)],
    Does::KeepTool,
);

const DONE: Item = item("bar-done", Icon::Word("Done"), "Done", ESC, Does::Done);

/// The main row. The hand shows only on a note space. The shapes are in
/// the draw row.
const MAIN: &[&[Item]] = &[
    &[
        item(
            "bar-hand",
            drawn(icons::HAND),
            "Hand",
            &[key_sheet::HOLD_SPACE],
            Does::Hand,
        ),
        item(
            "bar-select",
            drawn(icons::SELECT),
            "Select",
            ESC,
            Does::Select,
        ),
    ],
    &[
        item(
            "bar-text-tool",
            drawn(icons::TEXT),
            "Text",
            &[],
            Does::TextRow,
        ),
        item(
            "bar-new-card",
            drawn(icons::CARD),
            "Flashcard: click to place one",
            &[key_sheet::TYPE_CARD],
            Does::Shape(Shape::Card),
        ),
        item(
            "bar-draw",
            drawn(icons::DRAW),
            "Draw",
            &[on_page(boxed::<super::ToggleDraw>)],
            Does::Draw,
        ),
        item(
            "bar-image",
            drawn(icons::IMAGE),
            "Image: paste or drag one in",
            &[on_page(boxed::<super::Paste>)],
            Does::Image,
        ),
        item(
            "bar-note-card",
            drawn(icons::NOTE_CARD),
            "Note card: show another note here",
            &[Way::Bound(boxed::<super::NoteCardPick>, key_sheet::SPACE)],
            Does::NoteCard,
        ),
    ],
];

/// The text row, in groups a separator divides.
const TEXT: &[&[Item]] = &[
    &[
        item(
            "bar-text",
            drawn(icons::PARAGRAPH),
            "Paragraph",
            &[],
            Does::Shape(Shape::Paragraph),
        ),
        item(
            "bar-heading",
            drawn(icons::HEADING),
            "Heading",
            &[key_sheet::TYPE_HEADING],
            Does::Cycle(Cycle::Heading),
        ),
        item(
            "bar-list",
            drawn(icons::LIST),
            "List",
            &[key_sheet::TYPE_BULLETS, key_sheet::TYPE_NUMBERS],
            Does::Cycle(Cycle::List),
        ),
        item(
            "bar-checklist",
            drawn(icons::CHECK),
            "Checklist",
            &[key_sheet::TYPE_CHECK],
            Does::Shape(Shape::Check),
        ),
        item(
            "bar-quote",
            drawn(icons::QUOTE),
            "Quote",
            &[key_sheet::TYPE_QUOTE],
            Does::Shape(Shape::Quote),
        ),
        item(
            "bar-callout",
            drawn(icons::CALLOUT),
            "Callout: pick a look",
            &[key_sheet::TYPE_CALLOUT],
            Does::CalloutMenu,
        ),
        item(
            "bar-table",
            drawn(icons::TABLE),
            "Table",
            &[key_sheet::TYPE_TABLE],
            Does::Shape(Shape::Table),
        ),
    ],
    &[
        item(
            "bar-bold",
            drawn(icons::BOLD),
            "Bold",
            &[on_page(boxed::<super::Bold>)],
            Does::Mark(Mark::Bold),
        ),
        item(
            "bar-italic",
            drawn(icons::ITALIC),
            "Italic",
            &[on_page(boxed::<super::Italic>)],
            Does::Mark(Mark::Italic),
        ),
        item(
            "bar-highlight",
            drawn(icons::HIGHLIGHT),
            "Highlight",
            &[
                on_page(boxed::<super::HighlightText>),
                key_sheet::TYPE_HIGHLIGHT,
            ],
            Does::Mark(Mark::Highlight),
        ),
        item(
            "bar-strike",
            drawn(icons::STRIKE),
            "Strikethrough",
            &[on_page(boxed::<super::StrikeText>), key_sheet::TYPE_STRIKE],
            Does::Mark(Mark::Strike),
        ),
        item(
            "bar-link",
            drawn(icons::LINK),
            "Link",
            &[on_page(boxed::<super::EditLink>)],
            Does::Link,
        ),
        item(
            "bar-code",
            drawn(icons::CODE),
            "Code",
            &[key_sheet::TYPE_CODE],
            Does::Shape(Shape::Code),
        ),
    ],
    &[DONE],
];

/// The draw row: the pens and erasers, the lasso, and the shape tools. What
/// each draws with is in the settings.
const DRAW: &[&[Item]] = &[
    &[
        KEEP,
        item(
            "bar-pen",
            drawn(icons::PEN),
            "Pen",
            &[drawing(boxed::<super::SelectPen>)],
            Does::Tool(Tool::Pen),
        ),
        item(
            "bar-highlighter",
            drawn(icons::HIGHLIGHTER),
            "Highlighter",
            &[drawing(boxed::<super::SelectHighlighter>)],
            Does::Tool(Tool::Highlighter),
        ),
        item(
            "bar-eraser",
            drawn(icons::ERASER),
            "Eraser",
            &[drawing(boxed::<super::SelectEraser>)],
            Does::Tool(Tool::Eraser),
        ),
        item(
            "bar-stroke-eraser",
            drawn(icons::STROKE_ERASER),
            "Stroke eraser",
            &[drawing(boxed::<super::SelectStrokeEraser>)],
            Does::Tool(Tool::StrokeEraser),
        ),
        item(
            "bar-lasso",
            drawn(icons::LASSO),
            "Lasso",
            &[drawing(boxed::<super::SelectLasso>)],
            Does::Tool(Tool::Lasso),
        ),
    ],
    &[
        item(
            "bar-rectangle",
            drawn(icons::RECTANGLE),
            "Rectangle",
            &[drawing(boxed::<super::SelectRectangle>)],
            Does::Tool(Tool::Rectangle),
        ),
        item(
            "bar-diamond",
            drawn(icons::DIAMOND),
            "Diamond",
            &[drawing(boxed::<super::SelectDiamond>)],
            Does::Tool(Tool::Diamond),
        ),
        item(
            "bar-ellipse",
            drawn(icons::ELLIPSE),
            "Ellipse",
            &[drawing(boxed::<super::SelectEllipse>)],
            Does::Tool(Tool::Ellipse),
        ),
        item(
            "bar-frame",
            drawn(icons::FRAME),
            "Frame",
            &[],
            Does::Tool(Tool::Frame),
        ),
        item(
            "bar-line",
            drawn(icons::LINE),
            "Line",
            &[drawing(boxed::<super::SelectLine>)],
            Does::Tool(Tool::Line),
        ),
        item(
            "bar-arrow",
            drawn(icons::ARROW),
            "Arrow",
            &[drawing(boxed::<super::SelectArrow>)],
            Does::Tool(Tool::Arrow),
        ),
    ],
    &[DONE],
];

/// The word a mode takes on the Ribbon's first line, beside its icon.
fn word(does: Does) -> &'static str {
    match does {
        Does::Hand => "Hand",
        Does::Select => "Select",
        Does::TextRow => "Text",
        Does::Shape(Shape::Card) => "Flashcard",
        Does::Draw => "Draw",
        Does::Image => "Image",
        Does::NoteCard => "Note card",
        _ => "",
    }
}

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

    /// The row's name, which the Dock shows before a tool's row.
    fn name(self) -> Option<&'static str> {
        match self {
            State::Main { .. } => None,
            State::Text { .. } => Some("Text"),
            State::Draw { .. } => Some("Draw"),
        }
    }

    /// Whether the row shows `item`: the hand and the frame tool only on a
    /// note space.
    fn shows(self, item: &Item) -> bool {
        !matches!(
            (self, item.does),
            (
                State::Main { canvas: false, .. },
                Does::Hand | Does::NoteCard
            ) | (
                State::Draw { canvas: false, .. },
                Does::Tool(Tool::Frame) | Does::KeepTool
            )
        )
    }

    /// Whether the row shows `item` on a PDF page, where an image has no
    /// place and the PDF pane pans.
    fn shows_on(self, item: &Item, pdf: bool) -> bool {
        self.shows(item) && !(pdf && matches!(item.does, Does::Image | Does::Hand | Does::NoteCard))
    }

    /// Whether the main row shows `item` whatever row is up, as the
    /// Ribbon's first line always does: the hand on a note space only.
    fn main_shows(item: &Item, canvas: bool, pdf: bool) -> bool {
        (canvas || !matches!(item.does, Does::Hand | Does::NoteCard))
            && !(pdf && matches!(item.does, Does::Image | Does::Hand | Does::NoteCard))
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
            (State::Text { at: Some(at) }, Does::CalloutMenu) => {
                matches!(at.shape, Some(Shape::Callout(_)))
            }
            (State::Text { at: Some(at) }, Does::Mark(mark)) => {
                at.marks.is_some_and(|marks| marks.contains(mark))
            }
            (State::Text { at: Some(at) }, Does::Link) => at.link,
            (State::Draw { tool, .. }, Does::Tool(t)) => t == tool,
            _ => false,
        }
    }

    /// Which mode the Ribbon's first line underlines: the main row's lit
    /// tool, or the row that is up.
    fn mode_lit(self, does: Does) -> bool {
        match (self, does) {
            (State::Main { .. }, does) => self.lit(does),
            (State::Text { .. }, Does::TextRow) | (State::Draw { .. }, Does::Draw) => true,
            _ => false,
        }
    }

    /// Why a press of `does` would do nothing, which its tooltip adds.
    fn inert(self, does: Does) -> Option<&'static str> {
        match (self, does) {
            (
                State::Text { at: None },
                Does::Shape(_) | Does::Cycle(_) | Does::CalloutMenu | Does::Mark(_) | Does::Link,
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

    /// The row's groups with what of each shows, the empty ones dropped,
    /// and Done apart, which each style puts at the row's end.
    fn groups(self, pdf: bool) -> (Vec<Vec<&'static Item>>, bool) {
        let (_, rows) = self.rows();
        let mut done = false;
        let groups = rows
            .iter()
            .filter_map(|group| {
                let shown: Vec<&'static Item> = group
                    .iter()
                    .filter(|item| self.shows_on(item, pdf))
                    .filter(|item| {
                        let word = item.does == Does::Done;
                        done |= word;
                        !word
                    })
                    .collect();
                (!shown.is_empty()).then_some(shown)
            })
            .collect();
        (groups, done)
    }

    /// Tells `--report-toolbar` what the row shows, which both styles do.
    fn observe(self, pdf: bool, cx: &mut App) {
        if !cx.has_global::<ToolbarReport>() {
            return;
        }
        let (name, rows) = self.rows();
        let snapshot = ToolbarSnapshot {
            bar: name,
            items: rows
                .iter()
                .flat_map(|group| group.iter())
                .filter(|item| self.shows_on(item, pdf))
                .map(|item| ToolbarItemLine {
                    id: item.id,
                    lit: self.lit(item.does),
                    inert: self.inert(item.does).is_some(),
                    tip: item.tip(cx),
                })
                .collect(),
        };
        ToolbarReport::observe(cx, || snapshot);
    }
}

/// How far the Dock floats above the pane's foot, and how tall it is.
pub const DOCK_BOTTOM: Pixels = px(16.);
pub const DOCK_HEIGHT: Pixels = px(52.);
/// The Dock's button, and how narrow one gets in a narrow pane, where the
/// buttons shrink so the whole row stays in view.
const DOCK_BUTTON: Pixels = px(40.);
const DOCK_NARROWEST: Pixels = px(26.);
/// The gap kept between the Dock and what sits over it.
pub const DOCK_GAP: Pixels = px(8.);

/// The room the Dock and the pane's corner take from the pane's foot in the
/// Dock style: whatever opens near the bottom counts it as no room. `two`
/// when the Dock is on two lines.
pub fn dock_room(two: bool) -> Pixels {
    match crate::theme::ribbon() {
        true => px(0.),
        false => DOCK_BOTTOM + dock_height(two) + DOCK_GAP,
    }
}

/// How tall the Dock is on one line or two: a second line of buttons and
/// the gap above it.
pub fn dock_height(two: bool) -> Pixels {
    match two {
        true => DOCK_HEIGHT + DOCK_BUTTON + px(2.),
        false => DOCK_HEIGHT,
    }
}

/// Whether the Dock goes on two lines in a pane `pane` points across:
/// when even its narrowest line would not fit, so no button is cut off.
/// The row's first group goes on the top line, the rest under it.
pub fn dock_two_lines(state: State, pdf: bool, pane: f32) -> bool {
    let (groups, _) = state.groups(pdf);
    groups.len() > 1 && pane > 0. && dock_narrowest(state, pdf) > pane - 24.
}

/// About how wide the Dock is on one line with every button at its
/// narrowest.
fn dock_narrowest(state: State, pdf: bool) -> f32 {
    let (groups, _) = state.groups(pdf);
    let buttons: usize = groups.iter().map(Vec::len).sum();
    let wide = f32::from(DOCK_BUTTON) - f32::from(DOCK_NARROWEST);
    dock_width(state, pdf) - wide * buttons as f32
}

/// The Dock for `editor`, at the bottom centre of its pane. Each press goes
/// to `DocumentEditor::press`, and leaves the keys where they were, then
/// gives them to `editor`. In a pane too narrow for one line it takes two.
pub fn dock(editor: Entity<DocumentEditor>, theme: &Theme, cx: &mut App) -> AnyElement {
    let state = editor.read(cx).bar_state(cx);
    let pdf = editor.read(cx).is_pdf();
    let pane = f32::from(editor.read(cx).view.viewport().size.width);
    let two = dock_two_lines(state, pdf, pane);
    editor.read(cx).dock_two.set(two);
    state.observe(pdf, cx);
    let (groups, done) = state.groups(pdf);
    let name = state.name().map(|name| {
        div()
            .flex_none()
            .pl(px(10.))
            .pr(px(6.))
            .text_size(px(12.))
            .text_color(theme.faint)
            .child(name)
    });
    let mut rows: Vec<AnyElement> = groups
        .into_iter()
        .enumerate()
        .map(|(ix, group)| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(2.))
                // A line's first group has no separator before it.
                .when(ix > 0 && !(two && ix == 1), |row| {
                    row.child(separator(px(22.), px(5.), theme))
                })
                .children(group.into_iter().map(|item| {
                    dock_button(item, item.tip(cx), state, editor.clone(), theme).into_any_element()
                }))
                .into_any_element()
        })
        .collect();
    let done = done.then(|| {
        div()
            .flex()
            .items_center()
            .flex_none()
            .child(separator(px(22.), px(5.), theme))
            .child(dock_button(
                &DONE,
                DONE.tip(cx),
                state,
                editor.clone(),
                theme,
            ))
    });
    let line = || div().flex().items_center().min_w_0().gap(px(2.));
    let lines: Vec<AnyElement> = match two {
        true => {
            let rest = rows.split_off(1.min(rows.len()));
            vec![
                line().children(name).children(rows).into_any_element(),
                line().children(rest).children(done).into_any_element(),
            ]
        }
        false => vec![
            line()
                .children(name)
                .children(rows)
                .children(done)
                .into_any_element(),
        ],
    };
    // A press on the Dock is the Dock's: it never reaches the page under
    // it, which would place a caret or start a box before the button acts.
    let pill = div()
        .id("toolbar")
        .occlude()
        .role(Role::Toolbar)
        .aria_label("Editor toolbar")
        .flex()
        .flex_col()
        .flex_shrink(1.)
        .min_w_0()
        .h(dock_height(two))
        .p(px(5.))
        .justify_center()
        .gap(px(2.))
        .overflow_hidden()
        .rounded(px(18.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .shadow_md()
        .cursor_default()
        .font_family(UI_FONT)
        .children(lines);
    div()
        .absolute()
        .bottom(DOCK_BOTTOM)
        .left_0()
        .right_0()
        .flex()
        .px(px(12.))
        .justify_center()
        .child(pill)
        .into_any_element()
}

/// About how wide the Dock is for `state`, before any button shrinks, so a
/// pane can tell whether its corner fits beside it.
pub fn dock_width(state: State, pdf: bool) -> f32 {
    let (groups, done) = state.groups(pdf);
    let buttons: usize = groups.iter().map(Vec::len).sum();
    let gaps = buttons.saturating_sub(1) + groups.len().saturating_sub(1) * 2;
    let mut width =
        12. + 40. * buttons as f32 + 2. * gaps as f32 + 11. * groups.len().saturating_sub(1) as f32;
    if done {
        width += 11. + 52.;
    }
    if state.name().is_some() {
        width += 44.;
    }
    width
}

fn dock_button(
    item: &'static Item,
    tip: SharedString,
    state: State,
    editor: Entity<DocumentEditor>,
    theme: &Theme,
) -> impl IntoElement {
    let lit = state.lit(item.does);
    let note = state.inert(item.does);
    let inert = note.is_some();
    let hover = theme.hover;
    let wide = matches!(item.icon, Icon::Word(_));
    let color = if lit { theme.text } else { theme.muted };
    let anchor = (item.does == Does::CalloutMenu).then(|| menu_anchor(editor.clone()));
    keys::tab_stop(
        keys::keep_keys_on_click(div().id(item.id)),
        Role::Button,
        tip.clone(),
        theme,
    )
    .when(lit, |b| b.aria_toggled(Toggled::True))
    .when_some(note, |b, note| b.aria_description(note))
    .relative()
    .flex()
    .items_center()
    .justify_center()
    .h(DOCK_BUTTON)
    .map(|b| match wide {
        true => b.flex_none().min_w(DOCK_BUTTON).px(px(8.)),
        false => b.flex_shrink(1.).w(DOCK_BUTTON).min_w(DOCK_NARROWEST),
    })
    .rounded(px(12.))
    .text_color(color)
    .when(lit, |b| b.bg(theme.selected))
    .when(inert, |b| keys::disabled(b.opacity(0.35), true))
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
            text: tip.clone(),
            note,
        })
        .into()
    })
    .child(icon(&item.icon, 20., color, theme))
    .children(anchor)
    // The tool in hand: a small accent dot under its icon.
    .when(lit, |b| {
        b.child(
            div()
                .absolute()
                .bottom(px(3.))
                .left(gpui::relative(0.5))
                .ml(px(-2.))
                .size(px(4.))
                .rounded(px(2.))
                .bg(theme.accent),
        )
    })
    .child(probe(item.id, 0))
}

/// How tall the Ribbon's first and second lines are.
pub const RIBBON_MODES: Pixels = px(42.);
pub const RIBBON_TOOLS: Pixels = px(40.);
/// Below this many points across, the Ribbon's modes show their icons only.
pub const RIBBON_NARROW: f32 = 760.;

/// What the Ribbon acts on: the editor of the pane that holds the keys,
/// that pane's undo and zoom, and why none of it takes a press, as while
/// the pane shows an earlier version.
pub struct RibbonTarget {
    pub editor: Option<Entity<DocumentEditor>>,
    pub corner: Option<(Corner, PanePress)>,
    pub inert: Option<&'static str>,
}

/// The Ribbon's first line: the modes, each an icon and a word with the lit
/// one underlined, then the keyed pane's undo, redo, and zoom.
pub fn ribbon_modes(
    target: &RibbonTarget,
    narrow: bool,
    theme: &Theme,
    cx: &mut App,
) -> AnyElement {
    let state = target
        .editor
        .as_ref()
        .map(|editor| editor.read(cx).bar_state(cx));
    let pdf = target
        .editor
        .as_ref()
        .is_some_and(|editor| editor.read(cx).is_pdf());
    let canvas = target
        .editor
        .as_ref()
        .is_some_and(|editor| editor.read(cx).canvas.is_some());
    if let (Some(state), None) = (state, target.inert) {
        state.observe(pdf, cx);
    }
    let modes = state.into_iter().flat_map(|state| {
        MAIN.iter()
            .flat_map(|group| group.iter())
            .filter(move |item| State::main_shows(item, canvas, pdf))
            .map(move |item| (item, state))
    });
    let modes: Vec<AnyElement> = modes
        .map(|(item, state)| {
            let lit = target.inert.is_none() && state.mode_lit(item.does);
            let inert = target.inert;
            let color = if lit { theme.text } else { theme.muted };
            let hover = theme.hover;
            let editor = target.editor.clone();
            let tip = item.tip(cx);
            keys::tab_stop(
                keys::keep_keys_on_click(div().id(item.id)),
                Role::Button,
                tip.clone(),
                theme,
            )
            .when(lit, |b| b.aria_toggled(Toggled::True))
            .when_some(inert, |b, note| {
                keys::disabled(b.aria_description(note).opacity(0.4), true)
            })
            .relative()
            .flex()
            .flex_shrink(1.)
            .min_w_0()
            .items_center()
            .gap(px(7.))
            .h_full()
            .px(px(if narrow { 9. } else { 12. }))
            .text_size(px(13.))
            .font_weight(if lit {
                gpui::FontWeight::SEMIBOLD
            } else {
                gpui::FontWeight::MEDIUM
            })
            .text_color(color)
            .when(inert.is_none(), |b| b.hover(move |s| s.bg(hover)))
            .when_some(editor.filter(|_| inert.is_none()), |b, editor| {
                b.on_click(move |_, window, cx| {
                    editor.update(cx, |editor, cx| {
                        window.focus(&editor.focus.clone(), cx);
                        ribbon_press(editor, state, item.does, window, cx)
                    })
                })
            })
            .tooltip(move |_, cx| {
                cx.new(|_| Tip {
                    text: tip.clone(),
                    note: inert,
                })
                .into()
            })
            .child(icon(&item.icon, 16., color, theme))
            .when(!narrow, |b| {
                b.child(div().flex_none().child(word(item.does)))
            })
            .when(lit, |b| {
                b.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.))
                        .bg(theme.accent),
                )
            })
            .child(probe(item.id, 0))
            .into_any_element()
        })
        .collect();
    let corner = target.corner.as_ref().map(|(corner, press)| {
        div()
            .id("ribbon-corner")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .role(Role::Group)
            .aria_label("Undo and zoom")
            .children(pane_buttons(
                corner,
                press.clone(),
                target.inert,
                [px(32.), px(30.)],
                px(6.),
                theme,
                cx,
            ))
    });
    div()
        .id("ribbon-modes")
        .role(Role::Toolbar)
        .aria_label("Editor toolbar")
        .flex()
        .flex_none()
        .items_stretch()
        .h(RIBBON_MODES)
        .pl(px(8.))
        .pr(px(6.))
        .border_b_1()
        .border_color(theme.border)
        .font_family(UI_FONT)
        .cursor_default()
        .child(div().flex().min_w_0().overflow_hidden().children(modes))
        .child(div().flex_1())
        .children(corner)
        .into_any_element()
}

/// A press on one of the Ribbon's modes. The main row's tools act from
/// the main row, so a press while a tool's row is up closes that row
/// first, and the lit row's own mode closes it, as Done does.
fn ribbon_press(
    editor: &mut DocumentEditor,
    state: State,
    does: Does,
    window: &mut Window,
    cx: &mut gpui::Context<DocumentEditor>,
) {
    match (state, does) {
        (State::Text { .. }, Does::TextRow) | (State::Draw { .. }, Does::Draw) => {
            editor.press(Does::Done, window, cx)
        }
        (State::Main { .. }, _)
        | (State::Draw { .. }, Does::TextRow)
        | (_, Does::Image | Does::NoteCard) => editor.press(does, window, cx),
        _ => {
            editor.press(Does::Done, window, cx);
            editor.press(does, window, cx);
        }
    }
}

/// The Ribbon's second line, while a tool's row is up: that row's buttons
/// in named groups, and Done at its end.
pub fn ribbon_tools(
    editor: &Entity<DocumentEditor>,
    theme: &Theme,
    cx: &mut App,
) -> Option<AnyElement> {
    let state = editor.read(cx).bar_state(cx);
    let pdf = editor.read(cx).is_pdf();
    let labels: [&'static str; 2] = match state {
        State::Main { .. } => return None,
        State::Text { .. } => ["Block", "Inline"],
        State::Draw { .. } => ["Ink", "Shapes"],
    };
    let (groups, _) = state.groups(pdf);
    let groups = groups.into_iter().enumerate().map(|(ix, group)| {
        div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(2.))
            .when(ix > 0, |row| row.child(separator(px(18.), px(8.), theme)))
            .child(
                div()
                    .flex_none()
                    .mr(px(4.))
                    .text_size(px(12.))
                    .text_color(theme.faint)
                    .child(labels.get(ix).copied().unwrap_or_default()),
            )
            .children(
                group
                    .into_iter()
                    .map(|item| ribbon_tool(item, item.tip(cx), state, editor.clone(), theme)),
            )
    });
    let hover = theme.hover;
    let done_editor = editor.clone();
    let done_tip = DONE.tip(cx);
    let done = keys::tab_stop(
        keys::keep_keys_on_click(div().id(DONE.id)),
        Role::Button,
        done_tip.clone(),
        theme,
    )
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .h(px(28.))
    .px(px(12.))
    .rounded(px(6.))
    .border_1()
    .border_color(theme.border)
    .text_size(px(12.))
    .text_color(theme.text)
    .hover(move |s| s.bg(hover))
    .on_click(move |_, window, cx| {
        done_editor.update(cx, |editor, cx| {
            window.focus(&editor.focus.clone(), cx);
            editor.press(Does::Done, window, cx)
        })
    })
    .tooltip(move |_, cx| {
        cx.new(|_| Tip {
            text: done_tip.clone(),
            note: None,
        })
        .into()
    })
    .child("Done")
    .child(probe(DONE.id, 0));
    Some(
        div()
            .id("ribbon-tools")
            .role(Role::Toolbar)
            .aria_label(match state {
                State::Draw { .. } => "Draw tools",
                _ => "Text tools",
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .min_h(RIBBON_TOOLS)
            .px(px(12.))
            .py(px(5.))
            .border_b_1()
            .border_color(theme.border)
            .font_family(UI_FONT)
            .cursor_default()
            // In a window too narrow for one line, the groups wrap onto
            // more, so every button stays in reach.
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_wrap()
                    .items_center()
                    .gap_y(px(2.))
                    .min_w_0()
                    .children(groups),
            )
            .child(div().flex_1())
            .child(done)
            .into_any_element(),
    )
}

fn ribbon_tool(
    item: &'static Item,
    tip: SharedString,
    state: State,
    editor: Entity<DocumentEditor>,
    theme: &Theme,
) -> AnyElement {
    let lit = state.lit(item.does);
    let note = state.inert(item.does);
    let inert = note.is_some();
    let hover = theme.hover;
    let color = if lit { theme.text } else { theme.muted };
    let anchor = (item.does == Does::CalloutMenu).then(|| menu_anchor(editor.clone()));
    keys::tab_stop(
        keys::keep_keys_on_click(div().id(item.id)),
        Role::Button,
        tip.clone(),
        theme,
    )
    .when(lit, |b| b.aria_toggled(Toggled::True))
    .when_some(note, |b, note| b.aria_description(note))
    .relative()
    .flex()
    .flex_shrink(1.)
    .items_center()
    .justify_center()
    .w(px(32.))
    .min_w(px(24.))
    .h(px(30.))
    .rounded(px(6.))
    .text_color(color)
    .when(lit, |b| b.bg(theme.selected))
    .when(inert, |b| keys::disabled(b.opacity(0.35), true))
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
            text: tip.clone(),
            note,
        })
        .into()
    })
    .child(icon(&item.icon, 18., color, theme))
    .children(anchor)
    .when(lit, |b| {
        b.child(
            div()
                .absolute()
                .left(px(6.))
                .right(px(6.))
                .bottom_0()
                .h(px(2.))
                .bg(theme.accent),
        )
    })
    .child(probe(item.id, 0))
    .into_any_element()
}

/// What a button of a pane's undo and zoom does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PaneDoes {
    Undo,
    Redo,
    ZoomIn,
    ZoomOut,
    Fit,
}

/// What a pane's undo and zoom show: the page it is at on a note page, its
/// zoom, whether it has undo and redo, and whether it is a PDF's, whose
/// buttons have probes and a fit of their own.
#[derive(Clone)]
pub struct Corner {
    pub page: Option<SharedString>,
    pub zoom: SharedString,
    pub undo: bool,
    pub pdf: bool,
    /// A note space, whose Fit has a key of its own.
    pub canvas: bool,
}

/// What a press on a pane's undo and zoom does, for the pane it shows.
pub type PanePress = Rc<dyn Fn(PaneDoes, &mut Window, &mut App)>;

/// Where the Dock's corner sits, from the pane's right and its foot.
pub const CLUSTER_RIGHT: Pixels = px(14.);
pub const CLUSTER_BOTTOM: Pixels = px(16.);
const CLUSTER_HEIGHT: f32 = 42.;

/// Undo and redo, a line, then zoom out, the zoom, zoom in, and Fit, each
/// `size` with corners of `radius`. With `inert` none takes a press.
fn pane_buttons(
    corner: &Corner,
    press: PanePress,
    inert: Option<&'static str>,
    size: [Pixels; 2],
    radius: Pixels,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    use crate::pdf::view::{PdfFitWidth, PdfZoomIn, PdfZoomOut};
    // Each button's keys are its own view's: a PDF's, a note space's, or a
    // note page's.
    let view = |editor: key_sheet::ActionFn, pdf: key_sheet::ActionFn| match corner.pdf {
        true => Way::Bound(pdf, key_sheet::PDF),
        false => Way::Bound(editor, key_sheet::PAGE),
    };
    let (zoom_in, zoom_out, fit) = match corner.pdf {
        true => ("pdf-zoom-in", "pdf-zoom-out", "pdf-fit"),
        false => ("pane-zoom-in", "pane-zoom-out", "pane-fit"),
    };
    let (fit_name, fit_ways): (&'static str, Vec<Way>) = match (corner.pdf, corner.canvas) {
        (true, _) => (
            "Fit to width",
            vec![Way::Bound(boxed::<PdfFitWidth>, key_sheet::PDF)],
        ),
        (false, true) => (
            "Fit",
            vec![Way::Bound(boxed::<super::FitAll>, key_sheet::SPACE)],
        ),
        (false, false) => ("Fit", vec![]),
    };
    let button =
        |id: &'static str, glyph: Glyph, name: &'static str, ways: &[Way], does: PaneDoes| {
            let press = press.clone();
            let hover = theme.hover;
            let tip = key_sheet::tip(name, ways, cx);
            keys::tab_stop(
                keys::keep_keys_on_click(div().id(id)),
                Role::Button,
                tip.clone(),
                theme,
            )
            .when_some(inert, |b, note| {
                keys::disabled(b.aria_description(note).opacity(0.4), true)
            })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(size[0])
            .h(size[1])
            .rounded(radius)
            .text_color(theme.muted)
            .when(inert.is_none(), |b| {
                b.hover(move |s| s.bg(hover))
                    .on_click(move |_, window, cx| press(does, window, cx))
            })
            .tooltip(move |_, cx| {
                cx.new(|_| Tip {
                    text: tip.clone(),
                    note: inert,
                })
                .into()
            })
            .child(icons::icon(glyph, 17., theme.muted))
            .child(probe(id, 0))
            .into_any_element()
        };
    let mut row = vec![];
    if corner.undo {
        let (undo, redo) = (on_page(boxed::<super::Undo>), on_page(boxed::<super::Redo>));
        row.push(button(
            "pane-undo",
            icons::UNDO,
            "Undo",
            &[undo],
            PaneDoes::Undo,
        ));
        row.push(button(
            "pane-redo",
            icons::REDO,
            "Redo",
            &[redo],
            PaneDoes::Redo,
        ));
        row.push(separator(px(18.), px(4.), theme).into_any_element());
    }
    let out = view(boxed::<super::ZoomOut>, boxed::<PdfZoomOut>);
    row.push(button(
        zoom_out,
        icons::ZOOM_OUT,
        "Zoom out",
        &[out],
        PaneDoes::ZoomOut,
    ));
    row.push(
        div()
            .flex_none()
            .min_w(px(38.))
            .px(px(2.))
            .flex()
            .justify_center()
            .text_size(px(12.))
            .text_color(theme.muted)
            .when(inert.is_some(), |label| label.opacity(0.4))
            .child(corner.zoom.clone())
            .into_any_element(),
    );
    let into = view(boxed::<super::ZoomIn>, boxed::<PdfZoomIn>);
    row.push(button(
        zoom_in,
        icons::ZOOM_IN,
        "Zoom in",
        &[into],
        PaneDoes::ZoomIn,
    ));
    row.push(button(fit, icons::FIT, fit_name, &fit_ways, PaneDoes::Fit));
    row
}

/// The Dock's corner of a pane: a note page's "Page 2 of 5", while split
/// the pane's icon, then undo, redo, and zoom. `before` sits just left of
/// it, as a PDF's Save to file chip does, and `lift` raises it above the
/// Dock in a pane too narrow for both side by side: `Some` of whether the
/// Dock is on two lines. It takes every press on it, so none reaches the
/// page under it.
pub fn cluster(
    corner: Corner,
    mark: Option<(crate::tabs::Pane, bool)>,
    before: Option<AnyElement>,
    lift: Option<bool>,
    press: PanePress,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let page = corner.page.clone().map(|page| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .child(
                div()
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.faint)
                    .child(page),
            )
            .child(separator(px(18.), px(2.), theme))
    });
    let icon = mark.map(|(pane, keyed)| {
        let color = if keyed { theme.accent } else { theme.muted };
        div()
            .flex()
            .flex_none()
            .items_center()
            .px(px(6.))
            .child(crate::tabs::pane_icon(
                pane,
                color,
                crate::tabs::CORNER_ICON,
            ))
    });
    let pill = div()
        .id("pane-pill")
        .occlude()
        .role(Role::Toolbar)
        .aria_label("Undo and zoom")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .p(px(4.))
        .rounded(px(14.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .shadow_sm()
        .cursor_default()
        .font_family(UI_FONT)
        .children(page)
        .children(icon)
        .children(pane_buttons(
            &corner,
            press,
            None,
            [px(32.), px(32.)],
            px(10.),
            theme,
            cx,
        ));
    div()
        .absolute()
        .right(CLUSTER_RIGHT)
        .bottom(match lift {
            Some(dock_two) => DOCK_BOTTOM + dock_height(dock_two) + DOCK_GAP,
            None => CLUSTER_BOTTOM,
        })
        .flex()
        .items_center()
        .gap(px(8.))
        .children(before)
        .child(pill)
        .into_any_element()
}

/// About how wide the corner is, to tell whether it fits beside the Dock.
pub fn cluster_width(corner: &Corner, mark: bool) -> f32 {
    // 12 point text runs about 5.5 points a character.
    let text = |text: &str| 5.5 * text.chars().count() as f32;
    // The frame, then zoom out, the zoom, zoom in, and Fit with their gaps.
    let mut width = 12. + 3. * 34. + (text(&corner.zoom) + 4.).max(38.);
    if corner.undo {
        width += 2. * 34. + 11.;
    }
    if let Some(page) = &corner.page {
        width += text(page) + 21.;
    }
    if mark {
        width += 30.;
    }
    width
}

/// Whether the corner rises above the Dock: in the pane with the keys, when
/// the Dock centred in `pane` points across would run into it.
pub fn cluster_lifts(pane: f32, dock: f32, corner: f32) -> bool {
    (pane - dock) / 2. < corner + f32::from(CLUSTER_RIGHT) + 8.
}

/// How much of the pane's foot the corner takes, lifted or not, which the
/// outline and the popups keep clear of. `dock_two` when the Dock is on two
/// lines.
pub fn cluster_room(lift: bool, dock_two: bool) -> Pixels {
    match lift {
        true => DOCK_BOTTOM + dock_height(dock_two) + DOCK_GAP + px(CLUSTER_HEIGHT) + DOCK_GAP,
        false => CLUSTER_BOTTOM + px(CLUSTER_HEIGHT) + DOCK_GAP,
    }
}

/// `icon` `size` points square; a word takes the text's colour.
fn icon(icon: &Icon, size: f32, color: Hsla, theme: &Theme) -> AnyElement {
    match *icon {
        Icon::Drawn(glyph) => icons::icon(glyph, size, color),
        Icon::Word(word) => div()
            .font_family(UI_FONT)
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(word)
            .into_any_element(),
    }
}

/// A tooltip: the button's name and keyboard way, and under it why an
/// inert button does nothing.
pub struct Tip {
    pub text: SharedString,
    pub note: Option<&'static str>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        ToolbarReport::tip(cx, self.text.clone(), self.note);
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
            .child(self.text.clone())
            .children(
                self.note
                    .map(|note| div().text_color(theme.muted).child(note)),
            )
    }
}

/// Tells the editor where the button that opens the callout menu is, in
/// window pixels, so the menu opens from it in either style.
fn menu_anchor(editor: Entity<DocumentEditor>) -> impl IntoElement {
    canvas(
        move |bounds, _, cx| editor.read(cx).looks.button.set(Some(bounds)),
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn separator(height: Pixels, margin: Pixels, theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(1.))
        .h(height)
        .mx(margin)
        .bg(theme.border)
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
    fn the_callout_button_opens_its_menu_and_lights_on_any_callout() {
        let button = TEXT
            .iter()
            .flat_map(|group| group.iter())
            .find(|item| item.id == "bar-callout")
            .expect("the text row has a Callout button");
        assert_eq!(button.does, Does::CalloutMenu);
        assert_eq!(button.name, "Callout: pick a look");
        let on = |shape| State::Text {
            at: Some(Target {
                shape,
                marks: Some(MarkSet::EMPTY),
                link: false,
            }),
        };
        for look in CalloutLook::ALL {
            assert!(on(Some(Shape::Callout(look))).lit(Does::CalloutMenu));
        }
        assert!(!on(Some(Shape::Paragraph)).lit(Does::CalloutMenu));
        assert_eq!(
            State::Text { at: None }.inert(Does::CalloutMenu),
            Some(NO_CARET)
        );
    }

    /// Both styles show `Item::tip`: the Dock's buttons, the Ribbon's
    /// modes, and its second line's tools all take their tooltip from it.
    #[test]
    fn every_button_with_an_action_shows_its_binding_in_its_tooltip() {
        let mut keymap = gpui::Keymap::default();
        crate::keys::bind_all(&mut keymap);
        let tip = |item: &Item| key_sheet::tip_text(&keymap, item.name, item.ways);
        let mut bound = 0;
        for rows in [MAIN, TEXT, DRAW] {
            for item in rows.iter().flat_map(|group| group.iter()) {
                let shown = tip(item);
                assert!(shown.starts_with(item.name), "{}: {shown}", item.id);
                for way in item.ways {
                    let Way::Bound(action, place) = *way else {
                        continue;
                    };
                    let bindings = key_sheet::bindings_in(&keymap, &*action(), place);
                    let first = bindings
                        .first()
                        .unwrap_or_else(|| panic!("{}'s action has a binding", item.id));
                    let keys = key_sheet::keys_text(first);
                    assert!(shown.contains(&keys), "{}: {shown:?} holds {keys}", item.id);
                    bound += 1;
                }
            }
        }
        assert!(bound >= 17, "{bound} buttons run an action");
        let find = |id: &str| {
            [MAIN, TEXT, DRAW]
                .into_iter()
                .flat_map(|rows| rows.iter().flat_map(|group| group.iter()))
                .find(|item| item.id == id)
                .unwrap_or_else(|| panic!("a button {id}"))
        };
        assert_eq!(tip(find("bar-bold")), "Bold \u{b7} Ctrl+B");
        assert_eq!(tip(find("bar-pen")), "Pen \u{b7} P");
        assert_eq!(tip(find("bar-done")), "Done \u{b7} Esc");
        assert_eq!(tip(find("bar-draw")), "Draw \u{b7} Ctrl+D");
        assert_eq!(
            tip(find("bar-note-card")),
            "Note card: show another note here \u{b7} N"
        );
        assert_eq!(tip(find("bar-hand")), "Hand \u{b7} hold Space");
        assert_eq!(tip(find("bar-text-tool")), "Text", "no key: its plain name");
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
