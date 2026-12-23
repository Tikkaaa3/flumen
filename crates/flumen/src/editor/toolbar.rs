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

use crate::i18n::{tr, tx};
use std::rc::Rc;

use flumen_model::{
    BlockKind, Callout, CalloutLook, CodeLang, Document, HeadingLevel, Mark, MarkSet, Selection,
    TextRange,
};
use gpui::{
    AnyElement, App, Entity, FocusHandle, Pixels, Render, Role, SharedString, Toggled, Window,
    canvas, div, prelude::*, px,
};

use super::DocumentEditor;
use super::icons::{self, Glyph};
use super::ink::Tool;
use crate::key_sheet::{self, Way, boxed};
use crate::keys;
use crate::platform::UI_FONT;
use crate::replay::probe;
use crate::report::{ToolbarItemLine, ToolbarReport, ToolbarSnapshot};
use crate::text_field::TextField;
use crate::theme::Theme;

const NO_CARET: &str = tx("Click in a text box first");
const IN_CODE: &str = tx("Code has no formatting");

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
    tx("Keep the tool after drawing"),
    &[drawing(boxed::<super::KeepTool>)],
    Does::KeepTool,
);

const DONE: Item = item(
    "bar-done",
    Icon::Word(tx("Done")),
    tx("Done"),
    ESC,
    Does::Done,
);

/// The main row. The hand shows only on a note space. The shapes are in
/// the draw row.
const MAIN: &[&[Item]] = &[
    &[
        item(
            "bar-hand",
            drawn(icons::HAND),
            tx("Hand"),
            &[key_sheet::HOLD_SPACE],
            Does::Hand,
        ),
        item(
            "bar-select",
            drawn(icons::SELECT),
            tx("Select"),
            ESC,
            Does::Select,
        ),
    ],
    &[
        item(
            "bar-text-tool",
            drawn(icons::TEXT),
            tx("Text"),
            &[],
            Does::TextRow,
        ),
        item(
            "bar-new-card",
            drawn(icons::CARD),
            tx("Flashcard"),
            &[key_sheet::TYPE_CARD],
            Does::Shape(Shape::Card),
        ),
        item(
            "bar-draw",
            drawn(icons::DRAW),
            tx("Draw"),
            &[on_page(boxed::<super::ToggleDraw>)],
            Does::Draw,
        ),
        item(
            "bar-image",
            drawn(icons::IMAGE),
            tx("Image: paste or drag one in"),
            &[on_page(boxed::<super::Paste>)],
            Does::Image,
        ),
        item(
            "bar-note-card",
            drawn(icons::NOTE_CARD),
            tx("Note card: show another note here"),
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
            tx("Paragraph"),
            &[],
            Does::Shape(Shape::Paragraph),
        ),
        item(
            "bar-heading",
            drawn(icons::HEADING),
            tx("Heading"),
            &[key_sheet::TYPE_HEADING],
            Does::Cycle(Cycle::Heading),
        ),
        item(
            "bar-list",
            drawn(icons::LIST),
            tx("List"),
            &[key_sheet::TYPE_BULLETS, key_sheet::TYPE_NUMBERS],
            Does::Cycle(Cycle::List),
        ),
        item(
            "bar-checklist",
            drawn(icons::CHECK),
            tx("Checklist"),
            &[key_sheet::TYPE_CHECK],
            Does::Shape(Shape::Check),
        ),
        item(
            "bar-quote",
            drawn(icons::QUOTE),
            tx("Quote"),
            &[key_sheet::TYPE_QUOTE],
            Does::Shape(Shape::Quote),
        ),
        item(
            "bar-callout",
            drawn(icons::CALLOUT),
            tx("Callout: pick a look"),
            &[key_sheet::TYPE_CALLOUT],
            Does::CalloutMenu,
        ),
        item(
            "bar-table",
            drawn(icons::TABLE),
            tx("Table"),
            &[key_sheet::TYPE_TABLE],
            Does::Shape(Shape::Table),
        ),
    ],
    &[
        item(
            "bar-bold",
            drawn(icons::BOLD),
            tx("Bold"),
            &[on_page(boxed::<super::Bold>)],
            Does::Mark(Mark::Bold),
        ),
        item(
            "bar-italic",
            drawn(icons::ITALIC),
            tx("Italic"),
            &[on_page(boxed::<super::Italic>)],
            Does::Mark(Mark::Italic),
        ),
        item(
            "bar-highlight",
            drawn(icons::HIGHLIGHT),
            tx("Highlight"),
            &[
                on_page(boxed::<super::HighlightText>),
                key_sheet::TYPE_HIGHLIGHT,
            ],
            Does::Mark(Mark::Highlight),
        ),
        item(
            "bar-strike",
            drawn(icons::STRIKE),
            tx("Strikethrough"),
            &[on_page(boxed::<super::StrikeText>), key_sheet::TYPE_STRIKE],
            Does::Mark(Mark::Strike),
        ),
        item(
            "bar-link",
            drawn(icons::LINK),
            tx("Link"),
            &[on_page(boxed::<super::EditLink>)],
            Does::Link,
        ),
        item(
            "bar-code",
            drawn(icons::CODE),
            tx("Code"),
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
        item(
            "bar-pen",
            drawn(icons::PEN),
            tx("Pen"),
            &[drawing(boxed::<super::SelectPen>)],
            Does::Tool(Tool::Pen),
        ),
        item(
            "bar-highlighter",
            drawn(icons::HIGHLIGHTER),
            tx("Highlighter"),
            &[drawing(boxed::<super::SelectHighlighter>)],
            Does::Tool(Tool::Highlighter),
        ),
        item(
            "bar-eraser",
            drawn(icons::ERASER),
            tx("Eraser"),
            &[drawing(boxed::<super::SelectEraser>)],
            Does::Tool(Tool::Eraser),
        ),
        item(
            "bar-stroke-eraser",
            drawn(icons::STROKE_ERASER),
            tx("Stroke eraser"),
            &[drawing(boxed::<super::SelectStrokeEraser>)],
            Does::Tool(Tool::StrokeEraser),
        ),
        item(
            "bar-lasso",
            drawn(icons::LASSO),
            tx("Lasso"),
            &[drawing(boxed::<super::SelectLasso>)],
            Does::Tool(Tool::Lasso),
        ),
    ],
    &[
        item(
            "bar-rectangle",
            drawn(icons::RECTANGLE),
            tx("Rectangle"),
            &[drawing(boxed::<super::SelectRectangle>)],
            Does::Tool(Tool::Rectangle),
        ),
        item(
            "bar-diamond",
            drawn(icons::DIAMOND),
            tx("Diamond"),
            &[drawing(boxed::<super::SelectDiamond>)],
            Does::Tool(Tool::Diamond),
        ),
        item(
            "bar-ellipse",
            drawn(icons::ELLIPSE),
            tx("Ellipse"),
            &[drawing(boxed::<super::SelectEllipse>)],
            Does::Tool(Tool::Ellipse),
        ),
        item(
            "bar-frame",
            drawn(icons::FRAME),
            tx("Frame"),
            &[],
            Does::Tool(Tool::Frame),
        ),
        item(
            "bar-line",
            drawn(icons::LINE),
            tx("Line"),
            &[drawing(boxed::<super::SelectLine>)],
            Does::Tool(Tool::Line),
        ),
        item(
            "bar-arrow",
            drawn(icons::ARROW),
            tx("Arrow"),
            &[drawing(boxed::<super::SelectArrow>)],
            Does::Tool(Tool::Arrow),
        ),
    ],
    &[DONE],
];

/// The word a mode takes on the Ribbon's first line, beside its icon.
fn word(does: Does) -> &'static str {
    match does {
        Does::Hand => tr("Hand"),
        Does::Select => tr("Select"),
        Does::TextRow => tr("Text"),
        Does::Shape(Shape::Card) => tr("Flashcard"),
        Does::Draw => tr("Draw"),
        Does::Image => tr("Image"),
        Does::NoteCard => tr("Note card"),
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
            ) => Some(tr(NO_CARET)),
            (
                State::Text {
                    at: Some(Target { marks: None, .. }),
                },
                Does::Mark(_) | Does::Link,
            ) => Some(tr(IN_CODE)),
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
/// One line of buttons and the 5 px around it.
pub const DOCK_HEIGHT: Pixels = px(44.);
/// The Dock's button, and how narrow one gets in a narrow pane, where the
/// buttons shrink so the whole row stays in view.
const DOCK_BUTTON: Pixels = px(34.);
const DOCK_NARROWEST: Pixels = px(24.);
/// A Dock button's corner, as in the design.
const DOCK_CORNER: f32 = 9.;
/// The gap kept between the Dock and what sits over it.
pub const DOCK_GAP: Pixels = px(8.);
/// The room the line between two groups of the Dock's buttons takes:
/// the line and 4 px each side of it.
const DOCK_GROUP_GAP: f32 = 9.;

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
    // The text row is one line of words that scroll sideways.
    if matches!(state, State::Text { .. }) {
        return false;
    }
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
    let mut rows: Vec<AnyElement> = groups
        .into_iter()
        .enumerate()
        .map(|(ix, group)| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(2.))
                // As in the design, a short line between two groups; a
                // line's first group has none before it.
                .when(ix > 0 && !(two && ix == 1), |row| {
                    row.child(separator(px(18.), px(4.), theme))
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
            .child(separator(px(18.), px(4.), theme))
            .child(dock_button(
                &DONE,
                DONE.tip(cx),
                state,
                editor.clone(),
                theme,
            ))
    });
    let line = || div().flex().items_center().min_w_0().gap(px(2.));
    let text = matches!(state, State::Text { .. });
    let lines: Vec<AnyElement> = match two {
        // The text row is the Ribbon's, as in the design: Done first,
        // then each tool as a word or a sign.
        _ if text => vec![ribbon_text_row(&editor, state, true, theme, cx)],
        true => {
            let rest = rows.split_off(1.min(rows.len()));
            vec![
                line().children(rows).into_any_element(),
                line().children(rest).children(done).into_any_element(),
            ]
        }
        false => vec![line().children(rows).children(done).into_any_element()],
    };
    // A press on the Dock is the Dock's: it never reaches the page under
    // it, which would place a caret or start a box before the button acts.
    let pill = div()
        .id("toolbar")
        .occlude()
        .role(Role::Toolbar)
        .aria_label(tr("Editor toolbar"))
        .flex()
        .flex_col()
        .flex_shrink(1.)
        .min_w_0()
        .h(dock_height(two))
        .p(px(5.))
        .justify_center()
        .gap(px(2.))
        .overflow_hidden()
        .rounded(px(crate::ui::R_PANEL))
        .bg(theme.raised)
        .shadow(theme.shadow(2))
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
    // The text row as the Ribbon's: Done, five signs and eight words.
    if matches!(state, State::Text { .. }) {
        return 660.;
    }
    let (groups, done) = state.groups(pdf);
    let buttons: usize = groups.iter().map(Vec::len).sum();
    let gaps = buttons.saturating_sub(1) + groups.len().saturating_sub(1) * 2;
    let mut width = 10.
        + f32::from(DOCK_BUTTON) * buttons as f32
        + 2. * gaps as f32
        + DOCK_GROUP_GAP * groups.len().saturating_sub(1) as f32;
    if done {
        width += DOCK_GROUP_GAP + 70.;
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
    let (hover, ink) = (theme.hover, theme.ink);
    let done = item.does == Does::Done;
    let wide = matches!(item.icon, Icon::Word(_));
    // As in the design: the tool in hand is solid accent with its icon in
    // the on-accent colour; Done is its words in the accent's ink.
    let color = match (lit, done) {
        (true, _) => theme.on_accent,
        (false, true) => theme.accent_ink,
        (false, false) => theme.ink_2,
    };
    let anchor = (item.does == Does::CalloutMenu).then(|| menu_anchor(editor.clone()));
    // On a note space a double-click on a draw tool keeps it after each
    // shape, as the Q key does.
    let keeps =
        matches!(state, State::Draw { canvas: true, .. }) && matches!(item.does, Does::Tool(_));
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
    .gap(px(3.))
    .h(DOCK_BUTTON)
    .map(|b| match (wide, done) {
        (_, true) => b.flex_none().min_w(DOCK_BUTTON).pl(px(6.)).pr(px(10.)),
        (true, false) => b.flex_none().min_w(DOCK_BUTTON).px(px(10.)),
        (false, false) => b.flex_shrink(1.).w(DOCK_BUTTON).min_w(DOCK_NARROWEST),
    })
    .rounded(px(DOCK_CORNER))
    .text_color(color)
    .when(lit, |b| b.bg(theme.accent))
    .when(inert, |b| keys::disabled(b.opacity(0.35), true))
    .when(!lit && !inert, |b| {
        b.hover(move |s| s.bg(hover).text_color(ink))
    })
    .when(!inert, |b| {
        b.on_click(move |event, window, cx| {
            let twice = keeps && event.click_count() == 2;
            editor.update(cx, |editor, cx| {
                window.focus(&editor.focus.clone(), cx);
                editor.press(item.does, window, cx);
                if twice {
                    editor.press(KEEP.does, window, cx);
                }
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
    .map(|b| match done {
        // The design's Done: a check and the word, in the accent's ink.
        true => b
            .child(icons::icon(icons::CALLOUT_CHECK, crate::ui::ICON, color))
            .child(
                div()
                    .font_family(UI_FONT)
                    .text_size(px(crate::ui::TEXT))
                    .font_weight(crate::ui::SEMIBOLD)
                    .child(tr("Done")),
            ),
        false => b.child(ink_icon(&item.icon, crate::ui::ICON_LG)),
    })
    .children(anchor)
    .child(probe(item.id, 0))
}

/// How tall the Ribbon's first line and its draw row are, each a little
/// taller than the Dock style's page bar.
pub const RIBBON_MODES: Pixels = px(46.);
pub const RIBBON_TOOLS: Pixels = px(46.);
/// The Ribbon's buttons: 32 px with the 8 px corner, 18 px icons and
/// 13 px words, 3 px apart.
pub const RIBBON_BUTTON: f32 = crate::ui::H_LG;
pub const RIBBON_CORNER: f32 = crate::ui::R3;
pub const RIBBON_ICON: f32 = crate::ui::ICON_LG;
pub const RIBBON_TEXT_SIZE: f32 = crate::ui::TEXT;
pub const RIBBON_GAP: f32 = 3.;
/// The Ribbon's first line's padding at each end.
const RIBBON_PAD: f32 = 10.;
/// A mode with its word: the padding at each side and between the icon and
/// the word.
const RIBBON_MODE_PAD: f32 = 11.;
const RIBBON_MODE_GAP: f32 = 7.;
/// A count (Study, Links, Linked) and the session's timer: the padding at
/// each side and between the icon, the word and the number.
pub const RIBBON_COUNT_PAD: f32 = 8.;
pub const RIBBON_COUNT_GAP: f32 = 6.;
/// The session's timer in the Ribbon: at least this wide, so its time
/// ticking never moves what is left of it.
pub const RIBBON_TIMER: f32 = 92.;
/// A divider between groups: 1 px with 4 px either side.
const RIBBON_DIVIDER: f32 = 9.;
/// From this many, the draw row has its settings at its right end, and
/// below it they take a line of their own, as in the design.
pub const RIBBON_DRAW_PAIRED: f32 = 955.;
/// From this many, the draw row's Done is its check alone, after the tools.
pub const RIBBON_DRAW_CHECK: f32 = 1000.;

/// How much of the Ribbon's first line keeps its words, the widest first.
/// Each step is taken only when the line at the step before it does not
/// fit; buttons never get smaller.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum RibbonStep {
    /// Every mode and every count with its word.
    Words,
    /// The counts show their icon and number only; the timer keeps its
    /// time.
    BareCounts,
    /// Only the mode in use keeps its word; the others are icon squares.
    LitWord,
    /// The zoom percent goes too.
    NoZoom,
    /// Every mode is an icon square.
    Icons,
    /// Still too narrow: the mode list scrolls sideways.
    Scroll,
}

/// What the Ribbon's first line holds, as widths in pixels, to decide its
/// step from what would fit rather than from what was drawn last.
#[derive(Clone, Debug, Default)]
pub struct RibbonFit {
    /// How wide the line is.
    pub width: f32,
    /// Each mode's word.
    pub modes: Vec<f32>,
    /// The mode in use, if any is lit.
    pub lit: Option<usize>,
    /// Whether the line has the pane's undo and redo.
    pub undo: bool,
    /// The zoom percent, when the line has one.
    pub zoom: Option<f32>,
    /// A PDF's page number, which the line keeps at every step.
    pub page: Option<f32>,
    /// Each count's word and number.
    pub counts: Vec<(f32, f32)>,
    /// What follows the counts and never changes with the step: the
    /// session's timer, a PDF's Find, and the `...`, with their gaps.
    pub fixed: f32,
}

impl RibbonFit {
    /// How wide the line is at `step`.
    pub fn need(&self, step: RibbonStep) -> f32 {
        let gaps = |n: usize| RIBBON_GAP * n.saturating_sub(1) as f32;
        let worded = |word: f32| 2. * RIBBON_MODE_PAD + RIBBON_ICON + RIBBON_MODE_GAP + word;
        let modes: f32 = self
            .modes
            .iter()
            .enumerate()
            .map(|(ix, word)| {
                let keeps = match step {
                    RibbonStep::Words | RibbonStep::BareCounts => true,
                    RibbonStep::LitWord | RibbonStep::NoZoom => self.lit == Some(ix),
                    RibbonStep::Icons | RibbonStep::Scroll => false,
                };
                match keeps {
                    true => worded(*word),
                    false => RIBBON_BUTTON,
                }
            })
            .sum::<f32>()
            + gaps(self.modes.len());
        // The line's own parts, a gap between each: the modes, then a
        // divider and undo, redo and the zoom, then a divider and the end.
        let mut parts = vec![modes];
        let zoom = self.zoom.filter(|_| step < RibbonStep::NoZoom);
        let undo = self.undo.then_some(2. * RIBBON_BUTTON + RIBBON_GAP);
        let pane: Vec<f32> = [undo, self.page, zoom].into_iter().flatten().collect();
        if !pane.is_empty() {
            parts.push(RIBBON_DIVIDER);
            parts.push(pane.iter().sum::<f32>() + gaps(pane.len()));
        }
        let counts: Vec<f32> = self
            .counts
            .iter()
            .map(|(word, number)| {
                let word = match step {
                    RibbonStep::Words => word + RIBBON_COUNT_GAP,
                    _ => 0.,
                };
                2. * RIBBON_COUNT_PAD + RIBBON_ICON + RIBBON_COUNT_GAP + word + number
            })
            .collect();
        if !counts.is_empty() || self.fixed > 0. {
            let end = counts.iter().sum::<f32>()
                + gaps(counts.len())
                + match counts.is_empty() || self.fixed <= 0. {
                    true => self.fixed,
                    false => self.fixed + RIBBON_GAP,
                };
            parts.push(RIBBON_DIVIDER);
            parts.push(end);
        }
        2. * RIBBON_PAD + parts.iter().sum::<f32>() + gaps(parts.len())
    }

    /// The widest step whose line fits, or `Scroll` when none does.
    pub fn step(&self) -> RibbonStep {
        [
            RibbonStep::Words,
            RibbonStep::BareCounts,
            RibbonStep::LitWord,
            RibbonStep::NoZoom,
            RibbonStep::Icons,
        ]
        .into_iter()
        .find(|step| self.need(*step) <= self.width)
        .unwrap_or(RibbonStep::Scroll)
    }
}

/// How wide `text` is in the toolbar's face at `size` and `weight`.
pub fn ribbon_text_width(text: &str, size: f32, weight: gpui::FontWeight, window: &Window) -> f32 {
    if text.is_empty() {
        return 0.;
    }
    let mut font = window.text_style().font();
    font.family = UI_FONT.into();
    font.weight = weight;
    let run = gpui::TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[run], None);
    // Round up, so a word that only just fits never sits on the edge.
    f32::from(line.width).ceil() + 1.
}

/// One of the counts at the Ribbon's right end (Study, Links, Linked), in
/// both its forms: with its word, and its icon and number alone.
pub struct RibbonCount {
    pub word: &'static str,
    pub number: SharedString,
    pub worded: AnyElement,
    pub bare: AnyElement,
}

/// What the Ribbon holds at its right end for the note it acts on: the
/// counts, the session's timer, then the rest (a PDF's Find and the
/// `...`), in that order. `rest` is `buttons` 32 px buttons wide.
#[derive(Default)]
pub struct RibbonEnd {
    pub counts: Vec<RibbonCount>,
    pub timer: Option<AnyElement>,
    pub rest: Vec<AnyElement>,
    pub buttons: usize,
    /// The row the end is drawn in, made by the note with its own key
    /// handling, or a plain one.
    pub frame: Option<gpui::Div>,
}

impl RibbonEnd {
    fn is_empty(&self) -> bool {
        self.counts.is_empty() && self.timer.is_none() && self.rest.is_empty()
    }

    /// How wide the timer and the rest are, with the gaps between them.
    fn fixed(&self) -> f32 {
        let parts = usize::from(self.timer.is_some()) + self.buttons;
        let width = match self.timer.is_some() {
            true => RIBBON_TIMER,
            false => 0.,
        } + RIBBON_BUTTON * self.buttons as f32;
        width + RIBBON_GAP * parts.saturating_sub(1) as f32
    }
}

/// What the Ribbon acts on: the editor of the pane that holds the keys,
/// that pane's undo and zoom, and why none of it takes a press, as while
/// the pane shows an earlier version.
pub struct RibbonTarget {
    pub editor: Option<Entity<DocumentEditor>>,
    pub corner: Option<(Corner, PanePress)>,
    pub inert: Option<&'static str>,
}

/// The order the design's text row gives its buttons: paragraph, heading,
/// bold, italic, checklist, list, quote, callout, table, highlight,
/// strike, link, and code, each drawn as its icon.
const RIBBON_TEXT: [&str; 13] = [
    "bar-text",
    "bar-heading",
    "bar-bold",
    "bar-italic",
    "bar-checklist",
    "bar-list",
    "bar-quote",
    "bar-callout",
    "bar-table",
    "bar-highlight",
    "bar-strike",
    "bar-link",
    "bar-code",
];

/// The text row's tools that start a group, with a line before them: the
/// paragraph and heading, bold and italic, the blocks, and the marks.
const RIBBON_TEXT_GROUPS: [&str; 3] = ["bar-bold", "bar-checklist", "bar-highlight"];

/// The Ribbon's first line, one row as in the design: the modes, each an
/// icon and its word, with the lit one a soft accent pill; or, while the
/// text row is up, Done and the text tools in their place. Then the keyed
/// pane's undo, redo, and zoom, and `trailing`, the note's counts, the
/// session's timer, a PDF's Find and `...`. `width` is the line's: the
/// words go, a step at a time, only as far as the line needs
/// (`RibbonFit::step`).
pub fn ribbon_modes(
    target: &RibbonTarget,
    width: f32,
    trailing: Option<RibbonEnd>,
    theme: &Theme,
    window: &Window,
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
    let text = matches!(state, Some(State::Text { .. })) && target.inert.is_none();
    let shown: Vec<(&'static Item, State)> = state
        .into_iter()
        .flat_map(|state| {
            MAIN.iter()
                .flat_map(|group| group.iter())
                .filter(move |item| State::main_shows(item, canvas, pdf))
                .map(move |item| (item, state))
        })
        .collect();
    let trailing = trailing.filter(|end| !end.is_empty());
    let fit = RibbonFit {
        width,
        modes: shown
            .iter()
            .map(|(item, _)| {
                ribbon_text_width(word(item.does), RIBBON_TEXT_SIZE, crate::ui::MEDIUM, window)
            })
            .collect(),
        lit: shown
            .iter()
            .position(|(item, state)| target.inert.is_none() && state.mode_lit(item.does)),
        undo: target
            .corner
            .as_ref()
            .is_some_and(|(corner, _)| corner.undo),
        zoom: target
            .corner
            .as_ref()
            .map(|(corner, _)| ribbon_zoom_width(&corner.zoom, window)),
        page: target
            .corner
            .as_ref()
            .and_then(|(corner, _)| corner.pages.as_ref())
            .map(|at| ribbon_page_width(at, window)),
        counts: trailing.as_ref().map_or(vec![], |end| {
            end.counts
                .iter()
                .map(|count| {
                    (
                        ribbon_text_width(count.word, RIBBON_TEXT_SIZE, crate::ui::MEDIUM, window),
                        ribbon_text_width(
                            &count.number,
                            RIBBON_TEXT_SIZE,
                            crate::ui::SEMIBOLD,
                            window,
                        ),
                    )
                })
                .collect()
        }),
        fixed: trailing.as_ref().map_or(0., RibbonEnd::fixed),
    };
    let step = fit.step();
    let modes: Vec<AnyElement> = shown
        .into_iter()
        .map(|(item, state)| {
            let lit = target.inert.is_none() && state.mode_lit(item.does);
            let inert = target.inert;
            // As in the design: icon and word in the second ink, the lit
            // mode the selected tint with both in the accent's ink.
            let color = if lit { theme.accent_ink } else { theme.ink_2 };
            let (hover, ink) = (theme.hover, theme.ink);
            let editor = target.editor.clone();
            let tip = item.tip(cx);
            let worded = match step {
                RibbonStep::Words | RibbonStep::BareCounts => true,
                RibbonStep::LitWord | RibbonStep::NoZoom => lit,
                RibbonStep::Icons | RibbonStep::Scroll => false,
            };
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
            .flex_none()
            .items_center()
            .h(px(RIBBON_BUTTON))
            .map(|b| match worded {
                true => b.gap(px(RIBBON_MODE_GAP)).px(px(RIBBON_MODE_PAD)),
                // Without its word, a square.
                false => b.w(px(RIBBON_BUTTON)).justify_center(),
            })
            .rounded(px(RIBBON_CORNER))
            .text_size(px(RIBBON_TEXT_SIZE))
            .font_weight(crate::ui::MEDIUM)
            .text_color(color)
            .cursor_pointer()
            .when(lit, |b| b.bg(theme.accent_soft))
            .when(inert.is_none() && !lit, |b| {
                b.hover(move |s| s.bg(hover).text_color(ink))
            })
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
            .child(ink_icon(&item.icon, RIBBON_ICON))
            .when(worded, |b| {
                b.child(div().flex_none().child(word(item.does)))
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
            .gap(px(RIBBON_GAP))
            .role(Role::Group)
            .aria_label(tr("Undo and zoom"))
            .children(ribbon_pane_buttons(
                corner,
                press.clone(),
                target.inert,
                step < RibbonStep::NoZoom,
                theme,
                cx,
            ))
    });
    let lead = match (text, &target.editor, state) {
        (true, Some(editor), Some(state)) => ribbon_text_row(editor, state, false, theme, cx),
        _ => div()
            .id("ribbon-mode-list")
            .flex()
            .flex_1()
            .items_center()
            .gap(px(RIBBON_GAP))
            .min_w_0()
            .overflow_x_scroll()
            .children(modes)
            .into_any_element(),
    };
    let trailing = trailing.map(|end| {
        let bare = step > RibbonStep::Words;
        end.frame
            .unwrap_or_else(div)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(RIBBON_GAP))
            .children(end.counts.into_iter().map(|count| match bare {
                true => count.bare,
                false => count.worded,
            }))
            .children(end.timer)
            .children(end.rest)
    });
    div()
        .id("ribbon-modes")
        .role(Role::Toolbar)
        .aria_label(tr("Editor toolbar"))
        .flex()
        .flex_none()
        .items_center()
        .h(RIBBON_MODES)
        .px(px(RIBBON_PAD))
        .gap(px(RIBBON_GAP))
        .border_b_1()
        .border_color(theme.line)
        .font_family(UI_FONT)
        .cursor_default()
        .child(lead)
        // A line before the history and zoom, and one before the note's
        // own end, as the page bar has them.
        .when(corner.is_some(), |line| {
            line.child(crate::ui::divider(theme))
        })
        .children(corner)
        .when(trailing.is_some(), |line| {
            line.child(crate::ui::divider(theme))
        })
        .children(trailing)
        .into_any_element()
}

/// How wide the Ribbon's page number is on a PDF, on whichever page.
fn ribbon_page_width(at: &PageAt, window: &Window) -> f32 {
    let wide = |text: &str| ribbon_text_width(text, RIBBON_TEXT_SIZE, crate::ui::REGULAR, window);
    page_width(wide(&at.widest()), wide(&at.total()))
}

/// How wide the Ribbon's zoom percent is for `zoom`.
fn ribbon_zoom_width(zoom: &str, window: &Window) -> f32 {
    (ribbon_text_width(zoom, RIBBON_TEXT_SIZE, crate::ui::REGULAR, window) + 2. * ZOOM_PAD)
        .max(ZOOM_WIDTH)
}

/// The design's text row, in the first line's place while it is up: Done,
/// a back chevron and the word in the accent's ink that stays at the left,
/// then each text tool as its icon in groups with a line between them,
/// named with its keys in a tooltip, which scroll sideways in a pane too
/// narrow for them all. `dock` when it is the Dock's row, with the Dock's
/// 34 px buttons and its solid accent for a tool in use.
fn ribbon_text_row(
    editor: &Entity<DocumentEditor>,
    state: State,
    dock: bool,
    theme: &Theme,
    cx: &mut App,
) -> AnyElement {
    let pdf = editor.read(cx).is_pdf();
    let shown: Vec<&'static Item> = TEXT
        .iter()
        .flat_map(|group| group.iter())
        .filter(|item| item.does != Does::Done && state.shows_on(item, pdf))
        .collect();
    let mut tools: Vec<AnyElement> = Vec::new();
    for id in RIBBON_TEXT {
        let Some(item) = shown.iter().find(|item| item.id == id) else {
            continue;
        };
        if !tools.is_empty() && RIBBON_TEXT_GROUPS.contains(&id) {
            tools.push(separator(px(18.), px(4.), theme).into_any_element());
        }
        tools.push(ribbon_word(item, state, dock, editor.clone(), theme, cx));
    }
    let done_editor = editor.clone();
    let done_tip = DONE.tip(cx);
    let (accent, hover) = (theme.accent_ink, theme.hover);
    let (high, corner, glyph, gap) = match dock {
        true => (f32::from(DOCK_BUTTON), DOCK_CORNER, crate::ui::ICON, 2.),
        false => (RIBBON_BUTTON, RIBBON_CORNER, RIBBON_ICON, RIBBON_GAP),
    };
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
    .gap(px(3.))
    .h(px(high))
    .pl(px(6.))
    .pr(px(10.))
    .rounded(px(corner))
    .text_size(px(crate::ui::TEXT))
    .font_weight(crate::ui::SEMIBOLD)
    .text_color(accent)
    .cursor_pointer()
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
    .child(icons::icon(icons::CHEVRON_LEFT, glyph, accent))
    .child(tr("Done"))
    .child(probe(DONE.id, 0));
    let rule = separator(px(18.), px(4.), theme);
    div()
        .id("ribbon-tools")
        .role(Role::Toolbar)
        .aria_label(tr("Text tools"))
        .flex()
        .flex_1()
        .items_center()
        .gap(px(gap))
        .min_w_0()
        .child(done)
        .child(rule)
        .child(
            div()
                .id("ribbon-text-tools")
                .flex()
                .flex_1()
                .items_center()
                .gap(px(gap))
                .min_w_0()
                .overflow_x_scroll()
                .children(tools),
        )
        .into_any_element()
}

/// One of the text row's tools: its icon in the second ink, the hover fill
/// under the pointer. A tool that applies to the caret or the selection is
/// lit, as the Dock's are, except the paragraph, which every plain line
/// is: solid accent in the Dock, the selected tint in the Ribbon.
fn ribbon_word(
    item: &'static Item,
    state: State,
    dock: bool,
    editor: Entity<DocumentEditor>,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let tip = item.tip(cx);
    let lit = state.lit(item.does) && item.does != Does::Shape(Shape::Paragraph);
    let note = state.inert(item.does);
    let inert = note.is_some();
    let (hover, ink) = (theme.hover, theme.ink);
    let (color, fill) = match (lit, dock) {
        (true, true) => (theme.on_accent, theme.accent),
        (true, false) => (theme.accent_ink, theme.accent_soft),
        (false, _) => (theme.ink_2, theme.accent_soft),
    };
    let (size, corner, glyph) = match dock {
        true => (DOCK_BUTTON, DOCK_CORNER, crate::ui::ICON_LG),
        false => (px(RIBBON_BUTTON), RIBBON_CORNER, RIBBON_ICON),
    };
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
    .flex_none()
    .items_center()
    .justify_center()
    .size(size)
    .rounded(px(corner))
    .text_color(color)
    .when(lit, |b| b.bg(fill))
    .when(inert, |b| keys::disabled(b.opacity(0.4), true))
    .when(!inert, |b| b.cursor_pointer())
    .when(!lit && !inert, |b| {
        b.hover(move |s| s.bg(hover).text_color(ink))
    })
    .when(!inert, |b| {
        b.on_click(move |_, window, cx| {
            editor.update(cx, |editor, cx| {
                window.focus(&editor.focus.clone(), cx);
                editor.press(item.does, window, cx);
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
    .child(ink_icon(&item.icon, glyph))
    .children(anchor)
    .child(probe(item.id, 0))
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

/// The Ribbon's draw row, under its first line while drawing, as in the
/// design: the pens, the erasers and the lasso, the shapes, and Done, a
/// check right after the tools in a wide pane, the check alone at the
/// row's right end in a narrower one, and the check with its word there in
/// a narrow one. `width` is the pane's.
pub fn ribbon_tools(
    editor: &Entity<DocumentEditor>,
    width: f32,
    theme: &Theme,
    cx: &mut App,
) -> Option<AnyElement> {
    let state = editor.read(cx).bar_state(cx);
    let pdf = editor.read(cx).is_pdf();
    if !matches!(state, State::Draw { .. }) {
        return None;
    }
    let (groups, _) = state.groups(pdf);
    let groups = groups.into_iter().enumerate().map(|(ix, group)| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(RIBBON_GAP))
            .when(ix > 0, |row| row.child(separator(px(16.), px(6.), theme)))
            .children(
                group
                    .into_iter()
                    .map(|item| ribbon_tool(item, item.tip(cx), state, editor.clone(), theme)),
            )
    });
    let check = width >= RIBBON_DRAW_PAIRED;
    let after = width >= RIBBON_DRAW_CHECK;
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
    .justify_center()
    .gap(px(3.))
    .h(px(RIBBON_BUTTON))
    .pl(px(7.))
    .pr(px(if check { 7. } else { 11. }))
    .rounded(px(RIBBON_CORNER))
    .when(after, |b| b.ml(px(7.)))
    .text_size(px(RIBBON_TEXT_SIZE))
    .font_weight(crate::ui::SEMIBOLD)
    .text_color(theme.accent_ink)
    .cursor_pointer()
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
    .child(icons::icon(
        icons::CALLOUT_CHECK,
        RIBBON_ICON,
        theme.accent_ink,
    ))
    .when(!check, |b| b.child(tr("Done")))
    .child(probe(DONE.id, 0));
    Some(
        div()
            .id("ribbon-tools")
            .role(Role::Toolbar)
            .aria_label(tr("Draw tools"))
            .flex()
            .flex_1()
            .items_center()
            .gap(px(RIBBON_GAP))
            .min_w_0()
            .h(RIBBON_TOOLS)
            .font_family(UI_FONT)
            .cursor_default()
            .children(groups)
            .when(!after, |row| row.child(div().flex_1()))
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
    let (hover, ink) = (theme.hover, theme.ink);
    let color = if lit { theme.accent_ink } else { theme.ink_2 };
    let anchor = (item.does == Does::CalloutMenu).then(|| menu_anchor(editor.clone()));
    let keeps =
        matches!(state, State::Draw { canvas: true, .. }) && matches!(item.does, Does::Tool(_));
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
    .w(px(RIBBON_BUTTON))
    .min_w(px(crate::ui::H_SM))
    .h(px(RIBBON_BUTTON))
    .rounded(px(RIBBON_CORNER))
    .text_color(color)
    .when(lit, |b| b.bg(theme.accent_soft))
    .when(inert, |b| keys::disabled(b.opacity(0.35), true))
    .when(!lit && !inert, |b| {
        b.hover(move |s| s.bg(hover).text_color(ink))
    })
    .when(!inert, |b| {
        b.on_click(move |event, window, cx| {
            let twice = keeps && event.click_count() == 2;
            editor.update(cx, |editor, cx| {
                window.focus(&editor.focus.clone(), cx);
                editor.press(item.does, window, cx);
                if twice {
                    editor.press(KEEP.does, window, cx);
                }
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
    .child(ink_icon(&item.icon, RIBBON_ICON))
    .children(anchor)
    .child(probe(item.id, 0))
    .into_any_element()
}

/// What a button of a pane's undo and zoom does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PaneDoes {
    Undo,
    Redo,
    /// The zoom's percent: the Zoom dialog, with its steps and Fit.
    ZoomMenu,
    /// A PDF's page number: the field that takes a page to go to.
    GoToPage,
}

/// The Zoom dialog's steps, as the design lists them.
pub const ZOOM_PRESETS: [f32; 7] = [0.5, 0.75, 0.9, 1., 1.25, 1.5, 2.];

/// The design's **Zoom** dialog, centred over the window: the steps from
/// 50% to 200%, the one `now` is at lit, then Fit width, or Fit all on a
/// note space (`canvas`). `pick` gets the step, or `None` for Fit.
pub fn zoom_dialog<V: 'static>(
    now: f32,
    canvas: bool,
    theme: &Theme,
    window: &Window,
    cx: &mut gpui::Context<V>,
    pick: impl Fn(&mut V, Option<f32>, &mut Window, &mut gpui::Context<V>) + 'static,
    close: impl Fn(&mut V, &mut Window, &mut gpui::Context<V>) + 'static,
) -> AnyElement {
    let pick = Rc::new(pick);
    let (hover, selected, accent) = (theme.hover, theme.selected, theme.accent);
    let steps = ZOOM_PRESETS
        .iter()
        .enumerate()
        .map(|(k, &zoom)| {
            let on = (now - zoom).abs() < 0.005;
            let pick = pick.clone();
            let label = format!("{:.0}%", zoom * 100.);
            keys::tab_stop(div().id(("zoom-step", k)), Role::Button, label, theme)
                .when(on, |b| b.aria_toggled(Toggled::True))
                .relative()
                .flex()
                .items_center()
                .h(px(34.))
                .px(px(10.))
                .rounded(px(crate::ui::R2))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if on { accent } else { theme.text })
                .when(on, |b| b.bg(selected))
                .cursor_pointer()
                .hover(move |s| s.bg(if on { selected } else { hover }))
                .child(format!("{:.0}%", zoom * 100.))
                .child(probe("zoom-step", k))
                .on_click(
                    cx.listener(move |view, _, window, cx| pick(view, Some(zoom), window, cx)),
                )
        })
        .collect::<Vec<_>>();
    let fit = crate::context_menu::dialog_item(
        "zoom-fit",
        if canvas {
            tr("Fit all")
        } else {
            tr("Fit width")
        },
        Some(icons::menu::EXPAND),
        theme,
    )
    .child(probe("zoom-fit", 0))
    .on_click(cx.listener(move |view, _, window, cx| pick(view, None, window, cx)));
    let body = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(div().flex().flex_wrap().gap(px(4.)).children(steps))
        .child(fit);
    crate::context_menu::dialog(
        "zoom-dialog",
        "zoom-dialog",
        tr("Zoom"),
        body,
        theme,
        window,
        cx,
        close,
    )
}

/// What a pane's undo and zoom show: the page it is at on a note page, its
/// zoom, and whether it has undo and redo.
#[derive(Clone)]
pub struct Corner {
    pub page: Option<SharedString>,
    pub zoom: SharedString,
    pub undo: bool,
    /// Where a PDF is in its pages, just before the zoom.
    pub pages: Option<PageAt>,
}

/// The page a PDF's pane shows and how many the PDF has, both from 1, and
/// while it is open the field that takes a page to go to.
#[derive(Clone)]
pub struct PageAt {
    pub page: usize,
    pub count: usize,
    pub field: Option<Entity<TextField>>,
}

impl PageAt {
    /// As many digits as the longest page number has, and room for two at
    /// least, so the number and its field keep one width on every page.
    fn widest(&self) -> String {
        "0".repeat(self.count.to_string().len().max(2))
    }

    /// How many pages there are, as it stands after the number.
    fn total(&self) -> String {
        format!("/ {}", self.count)
    }
}

/// What a press on a pane's undo and zoom does, for the pane it shows.
pub type PanePress = Rc<dyn Fn(PaneDoes, &mut Window, &mut App)>;

/// Where the Dock's corner sits, from the pane's right and its foot.
pub const CLUSTER_RIGHT: Pixels = px(14.);
/// How tall the page bar's row of controls is, which a note page's head
/// keeps clear of: the design's 28 px icon buttons.
pub const CLUSTER_ROW: f32 = crate::ui::H;
/// Where the row sits from the pane's top, centred in the 42 px page bar,
/// level with the note's own corner.
pub const CLUSTER_TOP: f32 = (super::PAGE_BAR - CLUSTER_ROW) / 2.;

/// How big a pane's undo, redo and zoom are: the page bar's and the
/// floating corner's 28 px, or the Ribbon's 32 px.
#[derive(Clone, Copy, PartialEq)]
enum PaneSize {
    Bar,
    Ribbon,
}

impl PaneSize {
    /// The button's side, its corner, its icon and its text.
    fn sizes(self) -> (f32, f32, f32, f32) {
        match self {
            PaneSize::Bar => (
                crate::ui::H,
                crate::ui::R2,
                crate::ui::ICON,
                crate::ui::TEXT_SM,
            ),
            PaneSize::Ribbon => (RIBBON_BUTTON, RIBBON_CORNER, RIBBON_ICON, RIBBON_TEXT_SIZE),
        }
    }
}

/// One of a pane's undo and redo buttons, 28 px with the small corner, or
/// the Ribbon's size. With `inert` it takes no press.
#[allow(clippy::too_many_arguments)]
fn pane_button(
    id: &'static str,
    glyph: Glyph,
    name: &'static str,
    ways: &[Way],
    does: PaneDoes,
    press: PanePress,
    inert: Option<&'static str>,
    size: PaneSize,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let (side, corner, icon, _) = size.sizes();
    let (hover, ink, press_fill) = (theme.hover, theme.ink, theme.press);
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
    .size(px(side))
    .rounded(px(corner))
    .text_color(theme.ink_3)
    .when(inert.is_none(), |b| {
        b.hover(move |s| s.bg(hover).text_color(ink))
            .active(move |s| s.bg(press_fill))
            .on_click(move |_, window, cx| press(does, window, cx))
    })
    .tooltip(move |_, cx| {
        cx.new(|_| Tip {
            text: tip.clone(),
            note: inert,
        })
        .into()
    })
    .child(crate::ui::glyph(glyph, icon))
    .child(probe(id, 0))
    .into_any_element()
}

/// Undo and redo, for a pane whose `corner` has them.
fn history_buttons(
    corner: &Corner,
    press: PanePress,
    inert: Option<&'static str>,
    size: PaneSize,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    if !corner.undo {
        return vec![];
    }
    let (undo, redo) = (on_page(boxed::<super::Undo>), on_page(boxed::<super::Redo>));
    vec![
        pane_button(
            "pane-undo",
            icons::UNDO,
            tr("Undo"),
            &[undo],
            PaneDoes::Undo,
            press.clone(),
            inert,
            size,
            theme,
            cx,
        ),
        pane_button(
            "pane-redo",
            icons::REDO,
            tr("Redo"),
            &[redo],
            PaneDoes::Redo,
            press,
            inert,
            size,
            theme,
            cx,
        ),
    ]
}

/// The zoom as a percent, the pane's one zoom control: it opens the Zoom
/// dialog, with its steps and Fit. With `inert` it takes no press.
fn zoom_button(
    corner: &Corner,
    press: PanePress,
    inert: Option<&'static str>,
    size: PaneSize,
    theme: &Theme,
) -> AnyElement {
    let (side, radius, _, text) = size.sizes();
    let (hover, ink) = (theme.hover, theme.ink);
    keys::tab_stop(
        keys::keep_keys_on_click(div().id("zoom-percent")),
        Role::Button,
        tr("Zoom"),
        theme,
    )
    .when(inert.is_none(), |label| {
        label
            .cursor_pointer()
            .hover(move |s| s.bg(hover).text_color(ink))
            .on_click(move |_, window, cx| press(PaneDoes::ZoomMenu, window, cx))
    })
    .relative()
    .rounded(px(radius))
    .flex_none()
    .min_w(px(ZOOM_WIDTH))
    .h(px(side))
    .px(px(ZOOM_PAD))
    .flex()
    .items_center()
    .justify_center()
    .text_size(px(text))
    .text_color(theme.ink_2)
    .when(inert.is_some(), |label| label.opacity(0.4))
    .child(corner.zoom.clone())
    .child(probe("zoom-percent", 0))
    .into_any_element()
}

/// The zoom percent's least width, and its padding at each side.
const ZOOM_WIDTH: f32 = 44.;
const ZOOM_PAD: f32 = 2.;

/// A PDF's page number, as "27 / 300": it opens a field in the number's
/// place that takes a page to go to. With `inert` it takes no press.
fn page_button(
    at: &PageAt,
    press: PanePress,
    inert: Option<&'static str>,
    size: PaneSize,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let (side, radius, _, text) = size.sizes();
    let slot = page_slot(at);
    let row = |id: &'static str| {
        div()
            .id(id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(side))
            .pl(px(PAGE_PAD))
            .pr(px(PAGE_PAD + PAGE_SLOT_PAD))
            .rounded(px(radius))
            .text_size(px(text))
            .text_color(theme.ink_2)
    };
    if let Some(field) = at.field.clone().filter(|_| inert.is_none()) {
        return row("page-entry")
            .child(
                slot.child(
                    div()
                        .absolute()
                        .top(px(-1.))
                        .bottom(px(-1.))
                        .left_0()
                        .right(px(2.))
                        .flex()
                        .items_center()
                        .px(px(PAGE_SLOT_PAD - 1.))
                        .rounded(px(crate::ui::R1))
                        .border_1()
                        .border_color(theme.accent)
                        .bg(theme.surface)
                        .child(field)
                        .child(probe("page-field", 0)),
                ),
            )
            .child(at.total())
            .into_any_element();
    }
    let (hover, ink) = (theme.hover, theme.ink);
    let tip = key_sheet::tip(
        tr("Go to page"),
        &[Way::Bound(
            boxed::<crate::pdf::view::PdfGoToPage>,
            key_sheet::PDF,
        )],
        cx,
    );
    keys::tab_stop(
        keys::keep_keys_on_click(row("page-number")),
        Role::Button,
        trf!(
            "Page {page} of {count}",
            page = at.page.to_string(),
            count = at.count.to_string()
        ),
        theme,
    )
    .aria_description(inert.map_or(tip.clone(), SharedString::from))
    .when(inert.is_none(), |label| {
        label
            .cursor_pointer()
            .hover(move |s| s.bg(hover).text_color(ink))
            .on_click(move |_, window, cx| press(PaneDoes::GoToPage, window, cx))
    })
    .when(inert.is_some(), |label| {
        keys::disabled(label.opacity(0.4), true)
    })
    .tooltip(move |_, cx| {
        cx.new(|_| Tip {
            text: tip.clone(),
            note: inert,
        })
        .into()
    })
    .child(slot.child(page_digits(at)))
    .child(at.total())
    .child(probe("page-number", 0))
    .into_any_element()
}

/// The room the longest page number takes, which the digits of the
/// toolbar's face, all one width, fill.
fn page_slot(at: &PageAt) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .px(px(PAGE_SLOT_PAD))
        .child(div().invisible().child(at.widest()))
}

/// The page number itself, at the right of its room.
fn page_digits(at: &PageAt) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .right(px(PAGE_SLOT_PAD))
        .child(at.page.to_string())
}

/// A PDF's page number as a small label at its pane's top right, on the
/// floating corner's surface, for while the page bar with the button is
/// away. It only says where the pages are: it takes no press, no key and
/// no wheel turn, and has no spoken name, as the button's says the same.
pub fn page_label(at: &PageAt, theme: &Theme) -> gpui::Div {
    div()
        .absolute()
        .top(px(CLUSTER_TOP))
        .right(CLUSTER_RIGHT)
        .h(px(CLUSTER_ROW))
        .flex()
        .items_center()
        .pl(px(PAGE_LABEL_PAD - PAGE_SLOT_PAD))
        .pr(px(PAGE_LABEL_PAD))
        .rounded(px(crate::ui::R_POP))
        .bg(theme.raised)
        .shadow(theme.shadow(2))
        .font_family(UI_FONT)
        .text_size(px(crate::ui::TEXT_SM))
        .text_color(theme.ink_2)
        .child(page_slot(at).child(page_digits(at)))
        .child(at.total())
        .child(probe("page-label", 0))
}

/// The page number's padding at each end, and around the number itself,
/// where its field draws its edge.
const PAGE_PAD: f32 = 2.;
const PAGE_SLOT_PAD: f32 = 4.;
/// The padding at each end of the label that stands in for the button.
const PAGE_LABEL_PAD: f32 = 10.;

/// How wide a PDF's page number is when its texts are `number` and `total`
/// wide.
fn page_width(number: f32, total: f32) -> f32 {
    2. * PAGE_PAD + 3. * PAGE_SLOT_PAD + number + total
}

/// The Ribbon's undo, redo, and zoom, as the design's first line has them:
/// two small icons and the zoom as a word, which opens the Zoom dialog.
/// `zoom` is false in a tight pane, which drops the zoom as the design does.
/// A PDF's page number stands before the zoom, and stays in a tight pane.
fn ribbon_pane_buttons(
    corner: &Corner,
    press: PanePress,
    inert: Option<&'static str>,
    zoom: bool,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    let mut row = history_buttons(corner, press.clone(), inert, PaneSize::Ribbon, theme, cx);
    if let Some(at) = &corner.pages {
        let press = press.clone();
        row.push(page_button(at, press, inert, PaneSize::Ribbon, theme, cx));
    }
    if zoom {
        row.push(zoom_button(corner, press, inert, PaneSize::Ribbon, theme));
    }
    row
}

/// The Dock's corner of a pane where it floats, over a pane with no bar or
/// raised above the Dock: a note page's "Page 2 of 5", while split the
/// pane's icon, then undo, redo, and zoom in one pill. `before` sits just
/// left of it, as a PDF's Save to file chip does, and `lift` raises it
/// above the Dock in a pane too narrow for both side by side: `Some` of
/// whether the Dock is on two lines. It takes every press on it, so none
/// reaches the page under it.
pub fn cluster(
    corner: Corner,
    mark: Option<(crate::tabs::Pane, bool)>,
    before: Option<AnyElement>,
    compact: Option<bool>,
    press: PanePress,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let top = px(if compact.is_some() { 52. } else { 48. });
    cluster_at(
        corner,
        mark,
        before,
        (top, CLUSTER_RIGHT),
        false,
        None,
        press,
        theme,
        cx,
    )
}

/// `cluster`, `at` a top and a right edge in the pane. `flat` puts it in a
/// page bar, flat on the bar's own surface: there it holds only the page,
/// the pane's icon, a PDF's page number and the zoom, as undo and redo sit at the bar's left
/// end (`history_at`), and `before` is not drawn. `keys`, when given,
/// tells when a key is on its zoom, as a bar that slides away needs.
#[allow(clippy::too_many_arguments)]
pub fn cluster_at(
    corner: Corner,
    mark: Option<(crate::tabs::Pane, bool)>,
    before: Option<AnyElement>,
    at: (Pixels, Pixels),
    flat: bool,
    keys: Option<&FocusHandle>,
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
                    .text_size(px(crate::ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(page),
            )
            .child(crate::ui::divider(theme))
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
    let history = match flat {
        true => vec![],
        false => {
            let mut row = history_buttons(&corner, press.clone(), None, PaneSize::Bar, theme, cx);
            if !row.is_empty() {
                row.push(crate::ui::divider(theme).into_any_element());
            }
            row
        }
    };
    let pill = div()
        .id("pane-pill")
        .occlude()
        .role(Role::Toolbar)
        .aria_label(match flat {
            true => tr("Zoom"),
            false => tr("Undo and zoom"),
        })
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .map(|pill| match flat {
            // In the page bar, flat on the bar.
            true => pill.h(px(CLUSTER_ROW)),
            // Floating over a pane with no bar, as over the Dock: the
            // raised step with the Dock's shadow.
            false => pill
                .p(px(3.))
                .rounded(px(crate::ui::R_POP))
                .bg(theme.raised)
                .shadow(theme.shadow(2)),
        })
        .cursor_default()
        .font_family(UI_FONT)
        .children(page)
        .children(icon)
        .children(history)
        .children(
            corner
                .pages
                .as_ref()
                .map(|at| page_button(at, press.clone(), None, PaneSize::Bar, theme, cx)),
        )
        .child(zoom_button(&corner, press, None, PaneSize::Bar, theme));
    div()
        .absolute()
        .right(at.1)
        .top(at.0)
        .when_some(keys, |row, keys| {
            keys::keep_keys_on_click(row.track_focus(keys))
        })
        .flex()
        .items_center()
        .gap(px(8.))
        .when(!flat, |row| row.children(before))
        .child(pill)
        .into_any_element()
}

/// A page bar's left end: undo and redo, then `after`, as a PDF's Save to
/// file chip, `at` a top and a left edge in the pane. `keys` tells when a
/// key is on one of them, as a bar that slides away needs. `None` when the
/// pane has neither.
pub fn history_at(
    corner: &Corner,
    after: Option<AnyElement>,
    at: (Pixels, Pixels),
    keys: &FocusHandle,
    press: PanePress,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let buttons = history_buttons(corner, press, None, PaneSize::Bar, theme, cx);
    if buttons.is_empty() && after.is_none() {
        return None;
    }
    Some(
        keys::keep_keys_on_click(div().track_focus(keys))
            .absolute()
            .top(at.0)
            .left(at.1)
            .h(px(CLUSTER_ROW))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id("pane-history")
                    .occlude()
                    .role(Role::Toolbar)
                    .aria_label(tr("Undo"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .cursor_default()
                    .font_family(UI_FONT)
                    .children(buttons),
            )
            .children(after)
            .into_any_element(),
    )
}

/// How wide a page bar's undo and redo are, without what follows them.
pub fn history_width(corner: &Corner) -> f32 {
    match corner.undo {
        true => 2. * crate::ui::H + 2.,
        false => 0.,
    }
}

/// About how wide the corner's flat part is: the page, the pane's icon and
/// the zoom. `cluster_width` adds the floating pill's undo and frame.
pub fn zoom_width(corner: &Corner, mark: bool) -> f32 {
    // 12 point text runs about 5.5 points a character.
    let text = |text: &str| 5.5 * text.chars().count() as f32;
    let mut width = (text(&corner.zoom) + 4.).max(ZOOM_WIDTH);
    if let Some(page) = &corner.page {
        width += text(page) + 21.;
    }
    if let Some(at) = &corner.pages {
        // Its digits run 6.5 points each, with 2 before the zoom.
        let digits = |text: String| 6.5 * text.chars().count() as f32;
        width += page_width(digits(at.widest()), digits(at.total())) + 2.;
    }
    if mark {
        width += 30.;
    }
    width
}

/// About how wide the floating corner is, to tell whether it fits beside
/// the Dock.
pub fn cluster_width(corner: &Corner, mark: bool) -> f32 {
    let mut width = 8. + zoom_width(corner, mark);
    if corner.undo {
        width += history_width(corner) + 11.;
    }
    width
}

/// Whether the corner rises above the Dock: in the pane with the keys, when
/// the Dock centred in `pane` points across would run into it.
pub fn cluster_lifts(pane: f32, dock: f32, corner: f32) -> bool {
    (pane - dock) / 2. < corner + f32::from(CLUSTER_RIGHT) + 8.
}

/// `icon` at `size` in the colour of the text around it, so a hover that
/// changes a button's ink changes its icon too.
fn ink_icon(icon: &Icon, size: f32) -> AnyElement {
    match *icon {
        Icon::Drawn(glyph) => icons::inked(glyph, size),
        Icon::Word(word) => div()
            .font_family(UI_FONT)
            .text_size(px(crate::ui::TEXT))
            .font_weight(crate::ui::MEDIUM)
            .child(tr(word))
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
        let (text, keys) = crate::ui::split_tip(&self.text);
        match self.note {
            None => crate::ui::tip(text, keys, theme),
            Some(note) => crate::ui::tip(text, keys, theme)
                .flex_col()
                .items_start()
                .gap(px(1.))
                .child(div().opacity(0.65).child(note)),
        }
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
        let own = |tip| crate::platform::keys_in(tip);
        assert_eq!(tip(find("bar-bold")), own("Bold \u{b7} Ctrl+B"));
        assert_eq!(tip(find("bar-pen")), "Pen \u{b7} P");
        assert_eq!(tip(find("bar-done")), "Done \u{b7} Esc");
        assert_eq!(tip(find("bar-draw")), own("Draw \u{b7} Ctrl+D"));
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

    /// A page's five modes or a note space's seven, with words about as
    /// wide as the toolbar's face draws them, Select lit, undo and the
    /// zoom, and `counts` of Study, Links and Linked.
    fn fit(space: bool, counts: usize, lit: Option<usize>) -> RibbonFit {
        let modes = match space {
            true => vec![32., 39., 27., 59., 33., 39., 63.],
            false => vec![39., 27., 59., 33., 39.],
        };
        RibbonFit {
            width: 0.,
            modes,
            lit,
            undo: true,
            zoom: Some(44.),
            page: None,
            counts: [(35., 7.), (33., 7.), (42., 7.)][..counts].to_vec(),
            fixed: RIBBON_BUTTON,
        }
    }

    fn at(mut fit: RibbonFit, width: f32) -> RibbonStep {
        fit.width = width;
        fit.step()
    }

    #[test]
    fn a_pdfs_page_number_keeps_its_room_at_every_step_and_on_every_page() {
        let (without, mut with) = (fit(false, 1, Some(0)), fit(false, 1, Some(0)));
        with.page = Some(70.);
        for step in STEPS {
            assert_eq!(
                with.need(step),
                without.need(step) + 70. + RIBBON_GAP,
                "{step:?}"
            );
        }
        let corner = |page| Corner {
            page: None,
            zoom: "110%".into(),
            undo: true,
            pages: Some(PageAt {
                page,
                count: 300,
                field: None,
            }),
        };
        let wide = zoom_width(&corner(1), false);
        assert_eq!(wide, zoom_width(&corner(300), false));
        assert!(
            wide > zoom_width(
                &Corner {
                    pages: None,
                    ..corner(1)
                },
                false
            )
        );
    }

    const STEPS: [RibbonStep; 5] = [
        RibbonStep::Words,
        RibbonStep::BareCounts,
        RibbonStep::LitWord,
        RibbonStep::NoZoom,
        RibbonStep::Icons,
    ];

    #[test]
    fn a_wide_ribbon_keeps_every_word() {
        for space in [false, true] {
            for counts in [0, 3] {
                assert_eq!(at(fit(space, counts, Some(1)), 1400.), RibbonStep::Words);
            }
        }
    }

    #[test]
    fn each_step_is_narrower_than_the_one_before() {
        for space in [false, true] {
            for counts in [0, 1, 3] {
                for lit in [None, Some(0), Some(2)] {
                    let fit = fit(space, counts, lit);
                    for pair in STEPS.windows(2) {
                        assert!(fit.need(pair[0]) >= fit.need(pair[1]), "{pair:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn each_step_starts_where_the_one_before_no_longer_fits() {
        for space in [false, true] {
            for counts in [0, 3] {
                let fit = fit(space, counts, Some(1));
                for step in STEPS {
                    let need = fit.need(step);
                    // Exactly wide enough: this step, or a wider one that
                    // needs no more room.
                    let got = at(fit.clone(), need);
                    assert!(got <= step, "{step:?} at {need}: {got:?}");
                    assert!(fit.need(got) <= need);
                    // A pixel short: a narrower step, the widest that fits.
                    let short = at(fit.clone(), need - 1.);
                    assert!(short > step, "{step:?} at {}: {short:?}", need - 1.);
                    assert!(short == RibbonStep::Scroll || fit.need(short) <= need - 1.);
                }
                assert_eq!(
                    at(fit.clone(), fit.need(RibbonStep::Icons) - 1.),
                    RibbonStep::Scroll
                );
            }
        }
    }

    #[test]
    fn the_counts_lose_their_words_first() {
        for space in [false, true] {
            let fit = fit(space, 3, Some(1));
            let between = fit.need(RibbonStep::Words) - 1.;
            assert!(fit.need(RibbonStep::BareCounts) <= between);
            assert_eq!(at(fit, between), RibbonStep::BareCounts);
        }
    }

    #[test]
    fn without_counts_the_modes_go_first() {
        for space in [false, true] {
            let fit = fit(space, 0, Some(1));
            assert_eq!(
                fit.need(RibbonStep::Words),
                fit.need(RibbonStep::BareCounts)
            );
            let short = fit.need(RibbonStep::Words) - 1.;
            assert_eq!(at(fit, short), RibbonStep::LitWord);
        }
    }

    #[test]
    fn only_the_mode_in_use_keeps_its_word() {
        let lit = fit(true, 0, Some(3));
        let none = fit(true, 0, None);
        // The lit mode's word is all that LitWord keeps over Icons.
        let worded = 2. * RIBBON_MODE_PAD + RIBBON_ICON + RIBBON_MODE_GAP + 59.;
        assert_eq!(
            lit.need(RibbonStep::LitWord) - lit.need(RibbonStep::Icons),
            worded - RIBBON_BUTTON + 44. + RIBBON_GAP
        );
        // With no mode lit every mode is a square once the words go.
        assert_eq!(
            none.need(RibbonStep::LitWord) - none.need(RibbonStep::NoZoom),
            44. + RIBBON_GAP
        );
        assert_eq!(none.need(RibbonStep::NoZoom), none.need(RibbonStep::Icons));
    }

    #[test]
    fn a_page_fits_where_a_note_space_does_not() {
        let page = fit(false, 3, Some(0));
        let space = fit(true, 3, Some(1));
        let width = page.need(RibbonStep::Words);
        assert_eq!(at(page, width), RibbonStep::Words);
        assert!(at(space, width) > RibbonStep::Words);
    }

    #[test]
    fn the_step_follows_the_width_alone() {
        // Dragging a pane back and forth gives the same step at the same
        // width each time.
        let fit = fit(true, 3, Some(1));
        let mut seen = Vec::new();
        for width in (300..1400).step_by(7) {
            seen.push(at(fit.clone(), width as f32));
        }
        for (ix, width) in (300..1400).step_by(7).enumerate().rev() {
            assert_eq!(at(fit.clone(), width as f32), seen[ix]);
        }
        // And narrower never gives a wider step.
        for pair in seen.windows(2) {
            assert!(pair[0] >= pair[1]);
        }
    }
}
