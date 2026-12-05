use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use crate::callout::Callout;
use crate::code_lang::CodeLang;
use crate::connection::{Connection, End, EndAt};
use crate::id::{BlockId, BoxId, ConnectionId, ShapeId, SpaceId, StrokeId};
use crate::image::{Image, ImageFit};
use crate::ink::{InkAnchor, Stroke, check_origin};
use crate::marks::{Mark, MarkSet, Marks};
use crate::order::OrderKey;
use crate::shape::Shape;
use crate::space::Layout;
use crate::table::Table;
use crate::tag::TagColor;
use crate::textbox::{BoxHolds, TextBox};
use crate::time::Timestamp;
use crate::viewport::Viewport;

mod tx;

pub(crate) use tx::{Copied, Cut, Record, RecordId, Records, Tx};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum HeadingLevel {
    One,
    Two,
    Three,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BlockKind {
    Paragraph,
    Heading(HeadingLevel),
    Bulleted,
    /// Its number comes from its neighbours, see `Document::markers`.
    Numbered,
    Check {
        done: bool,
    },
    Code(CodeLang),
    /// A flashcard. Its text is the question, then optionally `'\n'` and
    /// the answer, see `CardParts`.
    Card,
    /// A line of a quote, drawn with a bar down its left. Quotes don't
    /// nest and hold no list.
    Quote,
    /// A divider: a line across the column. Its text and marks are empty,
    /// and the caret sits before it.
    Divider,
    /// A callout: its text is the title, then optionally `'\n'` and body
    /// lines, which keep marks and links but hold no list or code block.
    /// A folded one shows only its title.
    Callout(Callout),
    /// A table: its text holds the cells, parted by `'\t'`, and the rows,
    /// parted by `'\n'`, every row with as many cells as the table has
    /// columns. Marks and links run over the whole text.
    Table(Table),
    /// Its text and marks are empty. On a canvas it is the only block of
    /// its box, with `ImageFit::Box`. On Pages it has `ImageFit::Own`.
    Image {
        image: Image,
        fit: ImageFit,
    },
    /// A note card: another note shown in a box on a canvas, alone in its
    /// box. Its text and marks are empty; `Block::card_title` is the title
    /// it last showed, which a card to a note deleted for good still shows.
    NoteCard {
        target: SpaceId,
    },
    /// A link card: a web address shown in a box on a canvas, alone in its
    /// box. Its text is its title, and `Block::url` the address it opens.
    LinkCard,
}

impl BlockKind {
    pub fn is_code(self) -> bool {
        matches!(self, BlockKind::Code(_))
    }

    pub fn is_image(self) -> bool {
        matches!(self, BlockKind::Image { .. })
    }

    /// A block the caret never writes in and that is kept whole: an image,
    /// a divider, a note card, or a link card. Text never merges into or
    /// out of one. Only a link card holds text, its title.
    pub fn is_atom(self) -> bool {
        matches!(
            self,
            BlockKind::Image { .. }
                | BlockKind::Divider
                | BlockKind::NoteCard { .. }
                | BlockKind::LinkCard
        )
    }

    /// A note card or a link card.
    pub fn is_embed(self) -> bool {
        matches!(self, BlockKind::NoteCard { .. } | BlockKind::LinkCard)
    }

    /// A block that sits alone in its box on a canvas: an image, a note
    /// card, or a link card. A picked one is picked whole, as an image is.
    pub fn is_lone(self) -> bool {
        self.is_image() || self.is_embed()
    }

    /// The note a note card shows.
    pub fn card_target(self) -> Option<SpaceId> {
        match self {
            BlockKind::NoteCard { target } => Some(target),
            _ => None,
        }
    }

    /// Only these kinds hold `'\n'` in their text. Text with `'\n'` that
    /// enters any other kind starts new blocks.
    pub fn is_multiline(self) -> bool {
        matches!(
            self,
            BlockKind::Code(_) | BlockKind::Card | BlockKind::Callout(_) | BlockKind::Table(_)
        )
    }

    /// The table, for a table block.
    pub fn table(self) -> Option<Table> {
        match self {
            BlockKind::Table(table) => Some(table),
            _ => None,
        }
    }

    pub fn is_table(self) -> bool {
        matches!(self, BlockKind::Table(_))
    }

    pub fn is_callout(self) -> bool {
        matches!(self, BlockKind::Callout(_))
    }

    /// The callout, for a callout block.
    pub fn callout(self) -> Option<Callout> {
        match self {
            BlockKind::Callout(callout) => Some(callout),
            _ => None,
        }
    }

    /// A list line: bulleted, numbered, or a checklist line, the kinds that
    /// can sit a level in.
    pub fn is_list(self) -> bool {
        matches!(
            self,
            BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Check { .. }
        )
    }
}

/// The deepest a list line sits: four levels, 0 to 3.
pub const MAX_DEPTH: u8 = 3;

/// A card's text split into its question and its answer, as byte ranges.
/// The question runs to the first `'\n'`. The answer is everything after
/// it, so it may be empty and may hold `'\n'`. Text with no `'\n'` has no
/// answer yet.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CardParts {
    pub question: Range<u32>,
    pub answer: Option<Range<u32>>,
}

impl CardParts {
    pub fn of(text: &str) -> CardParts {
        let len = text.len() as u32;
        match text.find('\n') {
            Some(at) => CardParts {
                question: 0..at as u32,
                answer: Some(at as u32 + 1..len),
            },
            None => CardParts {
                question: 0..len,
                answer: None,
            },
        }
    }
}

/// One row of a document. Only a `Code` or `Card` block's text contains
/// `'\n'`, a `Code` block has no marks, an `Image` block has no text, and
/// `marks` tiles `text` on char boundaries.
/// `id`, `space`, and `textbox` never change, so ink anchored to a block
/// survives edits. On a canvas every block belongs to a text box, and on
/// Pages none does.
#[derive(Clone, PartialEq, Debug)]
pub struct Block {
    id: BlockId,
    space: SpaceId,
    textbox: Option<BoxId>,
    order: OrderKey,
    kind: BlockKind,
    text: String,
    marks: Marks,
    /// When the block's text began: the edit that made the block, or the
    /// one that first gave it text when it was made empty. `None` for a
    /// block stored before blocks had a time, and for a new document's
    /// first paragraph until it has text.
    created_at: Option<Timestamp>,
    /// An image's alt text: what it shows, in a line. Empty for none, and
    /// always for any other kind.
    alt: String,
    /// A card's colour, from the tag palette, which its face's edge and
    /// Study show. `None` for none, and always for any other kind.
    color: Option<TagColor>,
    /// How many levels in a list line sits, 0 to `MAX_DEPTH`. Always 0 for
    /// any other kind.
    depth: u8,
    /// A note card's last title, or a link card's address, each one line.
    /// Empty for any other kind.
    aside: String,
}

/// The most characters an image's alt text keeps.
pub const ALT_MAX: usize = 1000;

/// A note card's last title or a link card's address, as it is kept: one
/// line, trimmed, a title at most `ALT_MAX` characters and an address at
/// most `WebUrl::MAX` bytes. Empty for any other kind.
pub(crate) fn clean_aside(kind: BlockKind, aside: &str) -> String {
    match kind {
        BlockKind::NoteCard { .. } => clean_alt(aside),
        BlockKind::LinkCard => {
            let line = clean_alt(aside);
            match line.len() <= crate::marks::WebUrl::MAX {
                true => line,
                false => String::new(),
            }
        }
        _ => String::new(),
    }
}

/// Alt text as it is kept: one line, trimmed, at most `ALT_MAX` characters.
pub fn clean_alt(text: &str) -> String {
    let text = crate::space::without_hiding(text);
    let line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(ALT_MAX)
        .collect();
    line.trim().to_owned()
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BlockError {
    NewlineInOneLineKind,
    MarksInCode,
    MarksDontTileText,
    TextInImage,
    TextInDivider,
    TextInNoteCard,
}

impl Block {
    /// Rebuilds a stored block, checking every invariant.
    #[expect(clippy::too_many_arguments, reason = "one argument per stored column")]
    pub fn from_stored(
        id: BlockId,
        space: SpaceId,
        textbox: Option<BoxId>,
        order: OrderKey,
        kind: BlockKind,
        text: String,
        marks: Marks,
        created_at: Option<Timestamp>,
    ) -> Result<Block, BlockError> {
        if !kind.is_multiline() && text.contains('\n') {
            return Err(BlockError::NewlineInOneLineKind);
        }
        if kind.is_code()
            && (marks.runs().any(|(_, set)| !set.is_empty()) || !marks.links().is_empty())
        {
            return Err(BlockError::MarksInCode);
        }
        if kind.is_image() && !(text.is_empty() && marks.len() == 0) {
            return Err(BlockError::TextInImage);
        }
        if kind == BlockKind::Divider && !(text.is_empty() && marks.len() == 0) {
            return Err(BlockError::TextInDivider);
        }
        if matches!(kind, BlockKind::NoteCard { .. }) && !(text.is_empty() && marks.len() == 0) {
            return Err(BlockError::TextInNoteCard);
        }
        if marks.len() as usize != text.len()
            || marks
                .runs()
                .any(|(range, _)| !text.is_char_boundary(range.start as usize))
        {
            return Err(BlockError::MarksDontTileText);
        }
        Ok(Block {
            id,
            space,
            textbox,
            order,
            kind,
            text,
            marks,
            created_at,
            alt: String::new(),
            color: None,
            depth: 0,
            aside: String::new(),
        })
    }

    /// The block with `color` as its colour. Only a card keeps one.
    pub fn with_color(mut self, color: Option<TagColor>) -> Block {
        self.color = color.filter(|_| self.kind == BlockKind::Card);
        self
    }

    /// A card's colour, `None` when it has none.
    pub fn color(&self) -> Option<TagColor> {
        self.color
    }

    /// The block `depth` levels in, at most `MAX_DEPTH`. Only a list line
    /// keeps one.
    pub fn with_depth(mut self, depth: u8) -> Block {
        self.set_depth(depth);
        self
    }

    /// How many levels in a list line sits; 0 for any other kind.
    pub fn depth(&self) -> u8 {
        self.depth
    }

    /// The block with `alt` as its alt text, cleaned. Only an image keeps
    /// any.
    pub fn with_alt(mut self, alt: &str) -> Block {
        self.alt = match self.kind.is_image() {
            true => clean_alt(alt),
            false => String::new(),
        };
        self
    }

    /// An image's alt text, empty when it has none.
    pub fn alt(&self) -> &str {
        &self.alt
    }

    /// The block with `aside` as a note card's last title or a link card's
    /// address, cleaned to one line. Any other kind keeps none.
    pub fn with_aside(mut self, aside: &str) -> Block {
        self.aside = clean_aside(self.kind, aside);
        self
    }

    /// The title a note card last showed: what it shows once its note is
    /// deleted for good. `None` for any other kind.
    pub fn card_title(&self) -> Option<&str> {
        matches!(self.kind, BlockKind::NoteCard { .. }).then_some(self.aside.as_str())
    }

    /// The address a link card opens. `None` for any other kind.
    pub fn url(&self) -> Option<&str> {
        (self.kind == BlockKind::LinkCard).then_some(self.aside.as_str())
    }

    /// A note card's last title or a link card's address, empty for any
    /// other kind: what the store keeps beside the block.
    pub fn aside(&self) -> &str {
        &self.aside
    }

    pub fn id(&self) -> BlockId {
        self.id
    }

    /// Gives the block another id and box, as taking a file's marks does.
    pub(crate) fn set_id(&mut self, id: BlockId, textbox: Option<BoxId>) {
        self.id = id;
        self.textbox = textbox;
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn textbox(&self) -> Option<BoxId> {
        self.textbox
    }

    pub fn order(&self) -> &OrderKey {
        &self.order
    }

    pub fn kind(&self) -> BlockKind {
        self.kind
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn marks(&self) -> &Marks {
        &self.marks
    }

    pub fn created_at(&self) -> Option<Timestamp> {
        self.created_at
    }

    /// False for text that is blank once trimmed, the test `Title::parse`
    /// uses.
    pub fn has_text(&self) -> bool {
        self.text
            .chars()
            .any(|c| !c.is_control() && !c.is_whitespace())
    }

    /// No text and no image: what an empty line and an empty box lack.
    /// Whether the block holds nothing: no text, or for a card only the
    /// line between its empty question and answer. An image or a divider
    /// is never blank.
    pub fn is_blank(&self) -> bool {
        match self.kind {
            BlockKind::Image { .. }
            | BlockKind::Divider
            | BlockKind::NoteCard { .. }
            | BlockKind::LinkCard => false,
            BlockKind::Card | BlockKind::Callout(_) => self.text.bytes().all(|b| b == b'\n'),
            BlockKind::Table(_) => self.text.bytes().all(|b| b == b'\n' || b == b'\t'),
            _ => self.text.is_empty(),
        }
    }

    pub(crate) fn len(&self) -> u32 {
        self.text.len() as u32
    }

    pub(crate) fn new(
        space: SpaceId,
        textbox: Option<BoxId>,
        order: OrderKey,
        kind: BlockKind,
        created_at: Option<Timestamp>,
    ) -> Block {
        Block {
            id: BlockId::generate(),
            space,
            textbox,
            order,
            kind,
            text: String::new(),
            marks: Marks::default(),
            created_at,
            alt: String::new(),
            color: None,
            depth: 0,
            aside: String::new(),
        }
    }
}

/// Text mutators, reached only through `Tx`, which moves anchors with them.
impl Block {
    /// Text inserted into a code block gets no marks.
    fn insert(&mut self, at: u32, text: &str, set: MarkSet) {
        debug_assert!(
            self.kind.is_multiline() || !text.contains('\n'),
            "only code and cards hold a line break"
        );
        debug_assert!(!self.kind.is_atom(), "an image or a divider holds no text");
        let set = if self.kind.is_code() {
            MarkSet::EMPTY
        } else {
            set
        };
        self.text.insert_str(at as usize, text);
        self.marks.insert(at, text.len() as u32, set);
    }

    fn remove(&mut self, range: Range<u32>) {
        self.text
            .replace_range(range.start as usize..range.end as usize, "");
        self.marks.remove(range);
    }

    /// Keeps `..at` and returns the text and marks of `at..`.
    fn split_off(&mut self, at: u32) -> (String, Marks) {
        (self.text.split_off(at as usize), self.marks.split_off(at))
    }

    /// Text appended to a code block loses its marks.
    fn append(&mut self, text: String, marks: Marks) {
        debug_assert!(
            text.is_empty() || !self.kind.is_atom(),
            "an image or a divider holds no text"
        );
        let marks = if self.kind.is_code() {
            Marks::plain(text.len() as u32)
        } else {
            marks
        };
        self.text.push_str(&text);
        self.marks.append(marks);
    }

    /// Becoming a code block clears the marks.
    fn set_kind(&mut self, kind: BlockKind) {
        debug_assert!(
            kind.is_multiline() || !self.text.contains('\n'),
            "split a block's lines before giving it a one-line kind"
        );
        debug_assert!(
            self.kind.is_image() == kind.is_image(),
            "a block never turns into an image or out of one"
        );
        debug_assert!(
            self.kind.is_embed() == kind.is_embed(),
            "a block never turns into a note card or a link card or out of one"
        );
        debug_assert!(
            kind != BlockKind::Divider || self.text.is_empty(),
            "empty a block before it becomes a divider"
        );
        if kind != BlockKind::Card {
            self.color = None;
        }
        if kind.is_code() {
            self.marks = Marks::plain(self.len());
        }
        self.kind = kind;
        if !kind.is_list() {
            self.depth = 0;
        }
        self.aside = clean_aside(kind, &self.aside);
    }

    /// Only a list line sits a level in, and never past `MAX_DEPTH`.
    fn set_depth(&mut self, depth: u8) {
        self.depth = match self.kind.is_list() {
            true => depth.min(MAX_DEPTH),
            false => 0,
        };
    }

    /// A code block takes no link, and a link never reaches past the text
    /// or cuts a character, so what is saved always loads again.
    fn set_link(&mut self, range: Range<u32>, target: Option<crate::marks::LinkTarget>) {
        let fits = range.end as usize <= self.text.len()
            && self.text.is_char_boundary(range.start as usize)
            && self.text.is_char_boundary(range.end as usize);
        debug_assert!(
            fits,
            "a link {range:?} outside a block of {} bytes",
            self.text.len()
        );
        if fits && !self.kind.is_code() {
            self.marks.set_link(range, target);
        }
    }

    /// Lays `marks` over the text from `at`, which they tile. A code block
    /// keeps none.
    fn overlay_marks(&mut self, at: u32, marks: &Marks) {
        if !self.kind.is_code() {
            self.marks.overlay(at, marks);
        }
    }

    /// A code block takes no marks.
    fn set_mark(&mut self, range: Range<u32>, mark: Mark, on: bool) {
        if !self.kind.is_code() {
            self.marks.set(range, mark, on);
        }
    }

    /// Replaces the block's marks whole when they tile its text. A code block
    /// keeps plain marks.
    fn set_marks(&mut self, marks: Marks) {
        if self.kind.is_code() || marks.len() as usize != self.text.len() {
            self.marks = Marks::plain(self.len());
        } else {
            self.marks = marks;
        }
    }

    /// Takes everything a copy holds. The block is empty, so no anchor in
    /// it has to move.
    fn put(&mut self, copy: Copied) {
        debug_assert!(
            self.text.is_empty(),
            "a copy is written into an empty block"
        );
        let (kind, text, marks, created_at, alt, color, depth, aside) = copy.into_parts();
        self.kind = kind;
        self.text = text;
        self.marks = marks;
        self.created_at = created_at;
        self.alt = match kind.is_image() {
            true => alt,
            false => String::new(),
        };
        self.color = color.filter(|_| kind == BlockKind::Card);
        self.set_depth(depth);
        self.aside = clean_aside(kind, &aside);
    }

    /// A note card's last title or a link card's address.
    fn set_aside(&mut self, aside: &str) {
        self.aside = clean_aside(self.kind, aside);
    }

    /// Takes a card's copy whole: its kind, which names its note, its
    /// title, and its address. Anchors in it must already sit at its start.
    fn put_card(&mut self, copy: Copied) {
        let (kind, text, marks, _, _, _, _, aside) = copy.into_parts();
        debug_assert!(kind.is_embed() && self.kind.is_embed());
        self.kind = kind;
        self.text = text;
        self.marks = marks;
        self.aside = clean_aside(kind, &aside);
    }

    fn set_alt(&mut self, alt: &str) {
        if self.kind.is_image() {
            self.alt = clean_alt(alt);
        }
    }

    fn set_color(&mut self, color: Option<TagColor>) {
        self.color = color.filter(|_| self.kind == BlockKind::Card);
    }
}

/// A caret position: a byte offset on a char boundary inside one block.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Point {
    pub block: BlockId,
    pub offset: u32,
}

/// What a view has selected. The view owns it and passes it to every edit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
}

impl Selection {
    pub fn caret(at: Point) -> Selection {
        Selection {
            anchor: at,
            head: at,
        }
    }

    pub fn is_caret(&self) -> bool {
        self.anchor == self.head
    }
}

/// What a view has selected, as edits and history see it. A canvas can have
/// no caret at all, and a selection of boxes and strokes has none either.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Selected {
    Nothing,
    Text(Selection),
    Objects {
        boxes: BTreeSet<BoxId>,
        strokes: BTreeSet<StrokeId>,
        shapes: BTreeSet<ShapeId>,
        lines: BTreeSet<ConnectionId>,
    },
    /// A connection, which is picked on its own.
    Connection(ConnectionId),
}

impl Selected {
    /// The text selection, when there is one.
    pub fn text(&self) -> Option<Selection> {
        match self {
            Selected::Text(selection) => Some(*selection),
            Selected::Nothing | Selected::Objects { .. } | Selected::Connection(_) => None,
        }
    }
}

impl From<Selection> for Selected {
    fn from(selection: Selection) -> Selected {
        Selected::Text(selection)
    }
}

/// A range with `start` before or at `end` in document order. Only
/// `Document::range` builds one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TextRange {
    start: Point,
    end: Point,
}

impl TextRange {
    pub fn start(&self) -> Point {
        self.start
    }

    pub fn end(&self) -> Point {
        self.end
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// Changes whenever a block's content changes, undo included. Values come
/// from a per-document counter and are never reused.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Rev(u64);

/// What a view draws before a block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Marker {
    None,
    /// A bullet at its line's depth: •, ◦, ▪, ◦ from the top level in.
    Bullet(u8),
    /// A line's number in its list, and its depth, which says how it is
    /// written: `1.`, `a.`, `i.`, `1.` from the top level in.
    Number(u32, u8),
    Check {
        done: bool,
    },
}

impl Marker {
    /// A number as a list at `depth` writes it, with its dot.
    pub fn number_label(n: u32, depth: u8) -> String {
        match depth % 3 {
            1 => format!("{}.", letters(n)),
            2 => format!("{}.", roman(n)),
            _ => format!("{n}."),
        }
    }
}

/// `n` as a list's letters: a to z, then aa, ab, and on.
fn letters(n: u32) -> String {
    let mut n = n.max(1);
    let mut out = vec![];
    while n > 0 {
        n -= 1;
        out.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}

/// `n` in lower-case Roman numerals, or as digits past 3999.
fn roman(n: u32) -> String {
    if n == 0 || n > 3999 {
        return n.to_string();
    }
    const NUMERALS: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut n = n;
    let mut out = String::new();
    for (value, numeral) in NUMERALS {
        while n >= value {
            out.push_str(numeral);
            n -= value;
        }
    }
    out
}

/// A link `Document::masked_block` hides from a reader.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HiddenLink {
    /// Where its words sit in the block's text.
    pub real: Range<usize>,
    /// Where the reader's copy shows what stands for them.
    pub shown: Range<usize>,
    /// The note it goes to.
    pub note: SpaceId,
}

/// The blocks of one Space, sorted by `(order, id)`, its text boxes on a
/// canvas, and its strokes. A Pages document is never empty: with no stored
/// blocks it holds one unsaved empty paragraph, which the first edit
/// persists, so opening a Space writes nothing. A canvas document may hold
/// nothing at all. On a canvas each box's blocks are one contiguous,
/// non-empty run.
#[derive(Clone, PartialEq, Debug)]
pub struct Document {
    space: SpaceId,
    layout: Layout,
    slots: Vec<Slot>,
    next_rev: u64,
    /// The empty paragraph of a Pages document with no stored blocks.
    unsaved: Option<BlockId>,
    boxes: BTreeMap<BoxId, TextBox>,
    /// The lines of a note. An end on a box or a shape names one this
    /// document holds.
    connections: BTreeMap<ConnectionId, Connection>,
    shapes: BTreeMap<ShapeId, Shape>,
    /// Where a canvas was last viewed. Not content, so no edit changes it.
    view: Option<Viewport>,
    strokes: BTreeMap<StrokeId, Stroke>,
    /// What is anchored in each block, so an edit touches only the strokes,
    /// shapes, and lines of the blocks it changes.
    anchored: HashMap<BlockId, Anchored>,
    /// The next paint order for a box, a stroke, a shape, or a line. They
    /// share one order, so whatever is newest paints on top, of any kind.
    next_seq: u64,
    /// Changes whenever any stroke is added, removed, or moved.
    ink_rev: Rev,
    /// Changes with every transaction that changes a block, a box, or a
    /// stroke.
    rev: Rev,
}

/// The room left between what is on a canvas and a box put beside it.
const BESIDE_GAP: f32 = 48.0;

/// Something anchored in a block's text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) enum Held {
    Stroke(StrokeId),
    Shape(ShapeId),
    Line(ConnectionId),
}

/// Something with a place in a note's one paint order: a box, or what is
/// drawn.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) enum Layered {
    Box(BoxId),
    Drawn(Held),
}

/// What is anchored in one block, and a revision that changes whenever one
/// of them is added, removed, or moved.
#[derive(Clone, PartialEq, Debug)]
struct Anchored {
    ids: BTreeSet<Held>,
    rev: Rev,
}

#[derive(Clone, PartialEq, Debug)]
struct Slot {
    block: Block,
    rev: Rev,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DocumentError {
    WrongSpace(BlockId),
    DuplicateId(BlockId),
    /// Two blocks share an order key. Edits never write one, and
    /// `OrderKey::between` needs strictly ordered neighbours.
    DuplicateOrder(BlockId),
    StrokeWrongSpace(StrokeId),
    DuplicateStroke(StrokeId),
    StrokeOnMissingBlock(StrokeId),
    /// The anchor's offset is past the block's text or inside a character.
    StrokeOffText(StrokeId),
    /// A `Margin` stroke on a canvas, which has no sheet edge.
    MarginOnCanvas(StrokeId),
    /// A `Canvas` stroke in a Pages document.
    CanvasOnPages(StrokeId),
    BoxWrongSpace(BoxId),
    DuplicateBox(BoxId),
    /// A block of a Pages document names a text box.
    BlockInBoxOnPages(BlockId),
    /// A block of a canvas document names no text box.
    BlockOutsideBox(BlockId),
    BlockInMissingBox(BlockId),
    /// The box's blocks are split by another box's blocks.
    BoxNotContiguous(BoxId),
    /// The box holds no block.
    EmptyBox(BoxId),
    ImageNotAlone(BoxId),
    /// A note card or a link card on Pages: they live in boxes on a canvas.
    CardOnPages(BlockId),
    ImageFitWrongLayout(BlockId),
}

impl Document {
    /// Rebuilds a stored Pages document. Every block and stroke must name
    /// `space`, no block may name a text box, ids and order keys must be
    /// unique, and every anchor must sit on a char boundary of a block in it.
    pub fn pages(
        space: SpaceId,
        blocks: Vec<Block>,
        strokes: Vec<Stroke>,
    ) -> Result<Document, DocumentError> {
        Document::from_stored(space, Layout::Pages, None, vec![], blocks, strokes)
    }

    /// Rebuilds a stored canvas document, checked like `pages`. Besides,
    /// every box must name `space`, every block must name one of `boxes`,
    /// and each box's blocks must be one contiguous, non-empty run. `view`
    /// is where it was last viewed, `None` when it never was.
    pub fn canvas(
        space: SpaceId,
        view: Option<Viewport>,
        boxes: Vec<TextBox>,
        blocks: Vec<Block>,
        strokes: Vec<Stroke>,
    ) -> Result<Document, DocumentError> {
        Document::from_stored(space, Layout::Canvas, view, boxes, blocks, strokes)
    }

    /// Rebuilds a PDF note's marks, checked like `canvas`: they sit on its
    /// pages as things sit on a note space.
    pub fn pdf(
        space: SpaceId,
        view: Option<Viewport>,
        boxes: Vec<TextBox>,
        blocks: Vec<Block>,
        strokes: Vec<Stroke>,
    ) -> Result<Document, DocumentError> {
        Document::from_stored(space, Layout::Pdf, view, boxes, blocks, strokes)
    }

    fn from_stored(
        space: SpaceId,
        layout: Layout,
        view: Option<Viewport>,
        boxes: Vec<TextBox>,
        mut blocks: Vec<Block>,
        strokes: Vec<Stroke>,
    ) -> Result<Document, DocumentError> {
        let mut doc = if blocks.is_empty() {
            Document::new(space, layout)
        } else {
            let mut ids = HashSet::new();
            for block in &blocks {
                if block.space != space {
                    return Err(DocumentError::WrongSpace(block.id));
                }
                if !ids.insert(block.id) {
                    return Err(DocumentError::DuplicateId(block.id));
                }
            }
            blocks.sort_by(|a, b| a.order.cmp(&b.order));
            if let Some(pair) = blocks.windows(2).find(|w| w[0].order == w[1].order) {
                return Err(DocumentError::DuplicateOrder(pair[1].id));
            }
            let slots: Vec<Slot> = blocks
                .into_iter()
                .zip(0..)
                .map(|(block, rev)| Slot {
                    block,
                    rev: Rev(rev),
                })
                .collect();
            let start = Rev(slots.len() as u64);
            Document {
                space,
                layout,
                next_rev: start.0 + 1,
                slots,
                unsaved: None,
                boxes: BTreeMap::new(),
                connections: BTreeMap::new(),
                shapes: BTreeMap::new(),
                view: None,
                strokes: BTreeMap::new(),
                anchored: HashMap::new(),
                next_seq: 0,
                ink_rev: start,
                rev: start,
            }
        };
        for textbox in boxes {
            let id = textbox.id();
            if textbox.space() != space {
                return Err(DocumentError::BoxWrongSpace(id));
            }
            if doc.boxes.contains_key(&id) {
                return Err(DocumentError::DuplicateBox(id));
            }
            doc.next_seq = doc.next_seq.max(textbox.seq() + 1);
            doc.boxes.insert(id, textbox);
        }
        doc.check_layout()?;
        doc.view = view;
        for stroke in strokes {
            let id = stroke.id();
            if stroke.space() != space {
                return Err(DocumentError::StrokeWrongSpace(id));
            }
            if doc.strokes.contains_key(&id) {
                return Err(DocumentError::DuplicateStroke(id));
            }
            match (layout, stroke.anchor()) {
                (Layout::Canvas | Layout::Pdf, InkAnchor::Margin { .. }) => {
                    return Err(DocumentError::MarginOnCanvas(id));
                }
                (Layout::Pages, InkAnchor::Canvas { .. }) => {
                    return Err(DocumentError::CanvasOnPages(id));
                }
                _ => {}
            }
            if let Some(at) = stroke.anchor().point() {
                let text = &doc
                    .block(at.block)
                    .ok_or(DocumentError::StrokeOnMissingBlock(id))?
                    .text;
                if !text.is_char_boundary(at.offset as usize) {
                    return Err(DocumentError::StrokeOffText(id));
                }
            }
            doc.next_seq = doc.next_seq.max(stroke.seq() + 1);
            doc.put_stroke(stroke);
        }
        Ok(doc)
    }

    /// A new Space's document: one unsaved empty paragraph on Pages, nothing
    /// on a canvas.
    pub(crate) fn new(space: SpaceId, layout: Layout) -> Document {
        let (unsaved, slots) = match layout {
            Layout::Pages => {
                let block = Block::new(space, None, OrderKey::first(), BlockKind::Paragraph, None);
                (Some(block.id), vec![Slot { block, rev: Rev(0) }])
            }
            Layout::Canvas | Layout::Pdf => (None, vec![]),
        };
        // The document's own revisions are taken from the same count as
        // the ones that follow, so no later change can come back with the
        // value a view kept for "as it opened". A note with no blocks, as a
        // new PDF's marks are, once gave its first stroke `Rev(0)` again,
        // and a view kept the ink from before it until the second.
        let start = Rev(slots.len() as u64);
        Document {
            space,
            layout,
            unsaved,
            next_rev: start.0 + 1,
            slots,
            boxes: BTreeMap::new(),
            connections: BTreeMap::new(),
            shapes: BTreeMap::new(),
            view: None,
            strokes: BTreeMap::new(),
            anchored: HashMap::new(),
            next_seq: 0,
            ink_rev: start,
            rev: start,
        }
    }

    /// This document with each box and stroke whose id `locked` holds
    /// locked, as the stored rows say.
    /// This document with every revision renumbered from `base` up, so a
    /// view that keeps what it derived by revision never mixes it with
    /// another document's of the same note.
    pub(crate) fn with_revs_from(mut self, base: u64) -> Document {
        let mut next = base;
        let mut fresh = || {
            next += 1;
            Rev(next - 1)
        };
        for slot in &mut self.slots {
            slot.rev = fresh();
        }
        for anchored in self.anchored.values_mut() {
            anchored.rev = fresh();
        }
        self.ink_rev = fresh();
        self.rev = fresh();
        self.next_rev = next;
        self
    }

    pub fn with_locked(mut self, locked: &dyn Fn([u8; 16]) -> bool) -> Document {
        for textbox in self.boxes.values_mut() {
            textbox.set_locked(locked(textbox.id().to_bytes()));
        }
        for stroke in self.strokes.values_mut() {
            stroke.set_locked(locked(stroke.id().to_bytes()));
        }
        self
    }

    /// This document with its stored shapes. One whose anchor doesn't fit
    /// the document, belongs to another Space, or repeats an id is dropped,
    /// so a damaged row costs that shape and never the note.
    pub fn with_shapes(mut self, shapes: Vec<Shape>) -> Document {
        for shape in shapes {
            let fits = shape.space() == self.space
                && !self.shapes.contains_key(&shape.id())
                && self.clamp_drawn_anchor(shape.anchor()) == Some(shape.anchor());
            if fits {
                self.next_seq = self.next_seq.max(shape.seq() + 1);
                self.put_shape(shape);
            }
        }
        self
    }

    /// This document with its stored lines. One that names a box or a shape
    /// this document doesn't hold, whose anchor doesn't fit the document,
    /// belongs to another Space, or repeats an id is dropped, so a damaged
    /// row costs that line and never the note. Load the shapes first.
    pub fn with_connections(mut self, connections: Vec<Connection>) -> Document {
        for connection in connections {
            let fits = connection.space() == self.space
                && self.holds_end(connection.from())
                && self.holds_end(connection.to())
                && !self.connections.contains_key(&connection.id())
                && self.clamp_drawn_anchor(connection.anchor()) == Some(connection.anchor());
            if fits {
                self.next_seq = self.next_seq.max(connection.seq() + 1);
                self.put_line(connection);
            }
        }
        self
    }

    /// Whether what a line's end sits on is here.
    pub(crate) fn holds_end(&self, end: End) -> bool {
        match end.at {
            EndAt::Box { textbox, .. } => self.boxes.contains_key(&textbox),
            EndAt::Shape { shape, .. } => self.shapes.contains_key(&shape),
            EndAt::Free { at } => crate::shape::within_reach(&at),
        }
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// True for a Pages document with no stored block: all it holds is the
    /// empty paragraph its first edit will save.
    pub fn is_untouched(&self) -> bool {
        self.unsaved.is_some()
    }

    /// Where a canvas was last viewed. `None` on Pages and for a canvas
    /// never viewed.
    pub fn view(&self) -> Option<Viewport> {
        self.view
    }

    /// Only a canvas keeps a view. True when it changed.
    pub(crate) fn set_view(&mut self, view: Viewport) -> bool {
        let changed = self.layout.is_free() && self.view != Some(view);
        if changed {
            self.view = Some(view);
        }
        changed
    }

    /// Every text box, in id order. None on Pages.
    pub fn boxes(&self) -> impl ExactSizeIterator<Item = &TextBox> + '_ {
        self.boxes.values()
    }

    pub fn textbox(&self, id: BoxId) -> Option<&TextBox> {
        self.boxes.get(&id)
    }

    /// Every connection, in id order. None on Pages.
    pub fn connections(&self) -> impl ExactSizeIterator<Item = &Connection> + '_ {
        self.connections.values()
    }

    /// Every shape, in id order.
    pub fn shapes(&self) -> impl ExactSizeIterator<Item = &Shape> + '_ {
        self.shapes.values()
    }

    pub fn shape(&self, id: ShapeId) -> Option<&Shape> {
        self.shapes.get(&id)
    }

    /// The shapes anchored in `block`.
    pub fn shapes_in(&self, block: BlockId) -> impl Iterator<Item = &Shape> + '_ {
        self.held_in(block).filter_map(|held| match held {
            Held::Shape(id) => self.shapes.get(id),
            _ => None,
        })
    }

    /// The drawn lines anchored in `block`.
    pub fn drawn_lines_in(&self, block: BlockId) -> impl Iterator<Item = &Connection> + '_ {
        self.held_in(block).filter_map(|held| match held {
            Held::Line(id) => self.connections.get(id),
            _ => None,
        })
    }

    fn held_in(&self, block: BlockId) -> impl Iterator<Item = &Held> + '_ {
        self.anchored
            .get(&block)
            .into_iter()
            .flat_map(|anchored| &anchored.ids)
    }

    pub fn connection(&self, id: ConnectionId) -> Option<&Connection> {
        self.connections.get(&id)
    }

    /// The indexes of the box's blocks, which are contiguous. `None` when
    /// the box is gone.
    pub fn box_blocks(&self, id: BoxId) -> Option<Range<usize>> {
        let first = self
            .slots
            .iter()
            .position(|slot| slot.block.textbox == Some(id))?;
        let len = self.slots[first..]
            .iter()
            .take_while(|slot| slot.block.textbox == Some(id))
            .count();
        Some(first..first + len)
    }

    /// What box `id` holds, for its frame. Empty lines that end a box after
    /// a flashcard take no room, as the editor places them, so a box with a
    /// card and its spare lines holds the card alone. Text for a box that
    /// is gone.
    pub fn box_holds(&self, id: BoxId) -> BoxHolds {
        let Some(run) = self.box_blocks(id) else {
            return BoxHolds::Text;
        };
        let blocks: Vec<&Block> = self.slots[run].iter().map(|slot| &slot.block).collect();
        let spare = |block: &Block| {
            block.kind == BlockKind::Paragraph
                && block.is_blank()
                && self.strokes_in(block.id).next().is_none()
        };
        let mut end = blocks.len();
        while end > 1 && spare(blocks[end - 1]) {
            end -= 1;
        }
        let held = if end < blocks.len() && blocks[end - 1].kind == BlockKind::Card {
            &blocks[..end]
        } else {
            &blocks[..]
        };
        match held {
            [one] => match one.kind {
                BlockKind::Card => BoxHolds::Card,
                BlockKind::Code(_) => BoxHolds::Code,
                BlockKind::Image { .. } => BoxHolds::Image,
                _ => BoxHolds::Text,
            },
            _ => BoxHolds::Text,
        }
    }

    /// How far box `id`'s painted frame reaches past its text, `[at each
    /// side, above and below]`, as `textbox::box_pad` says for what it is
    /// set to, what it holds, and whether this is a PDF. A shape's label
    /// sits on its shape, so it paints plain too.
    pub fn box_pad(&self, id: BoxId) -> [f32; 2] {
        let frame = match crate::label_shape(self, id) {
            Some(_) => crate::BoxFrame::Plain,
            None => self.textbox(id).map(TextBox::frame).unwrap_or_default(),
        };
        crate::textbox::box_pad(frame, self.box_holds(id), self.layout == Layout::Pdf)
    }

    /// Where a new box goes so that it touches nothing on the canvas: its
    /// left edge `BESIDE_GAP` right of the rightmost edge of every text box,
    /// shape, and stroke placed on the canvas, and its top level with the
    /// topmost of them; a turned shape counts by the box around it. The
    /// origin on an empty canvas. A box's height comes from its text, so only
    /// tops are compared, and ink drawn over a box's text isn't counted.
    pub(crate) fn beside_everything(&self) -> [f32; 2] {
        let boxes = self.boxes.values().map(|textbox| {
            let [x, y] = textbox.origin();
            (x + textbox.width(), y)
        });
        let ink = self
            .strokes
            .values()
            .filter_map(|stroke| match stroke.anchor() {
                InkAnchor::Canvas { origin: [x, y] } => {
                    let [_, top, right, _] = stroke.bounds();
                    Some((x + right, y + top))
                }
                InkAnchor::Text { .. } | InkAnchor::Margin { .. } => None,
            });
        let shapes = self
            .shapes
            .values()
            .filter_map(|shape| match shape.anchor() {
                InkAnchor::Canvas { origin: [x, y] } => {
                    let [at_x, at_y] = shape.at();
                    let [w, h] = shape.size();
                    let (sin, cos) = shape.angle().sin_cos();
                    // The box around the turned shape, about its centre.
                    let half_w = (w * cos.abs() + h * sin.abs()) / 2.;
                    let half_h = (w * sin.abs() + h * cos.abs()) / 2.;
                    let [cx, cy] = [x + at_x + w / 2., y + at_y + h / 2.];
                    Some((cx + half_w, cy - half_h))
                }
                InkAnchor::Text { .. } | InkAnchor::Margin { .. } => None,
            });
        boxes
            .chain(shapes)
            .chain(ink)
            .reduce(|(right, top), (r, t)| (right.max(r), top.min(t)))
            .map_or([0.0, 0.0], |(right, top)| [right + BESIDE_GAP, top])
    }

    /// The strokes anchored in the box's text.
    pub fn strokes_in_box(&self, id: BoxId) -> impl Iterator<Item = &Stroke> + '_ {
        self.box_blocks(id)
            .into_iter()
            .flatten()
            .flat_map(|ix| self.strokes_in(self.slots[ix].block.id))
    }

    /// Ownership and runs: no block on Pages names a box, every block on a
    /// canvas names a box the document holds, and each box's blocks are one
    /// contiguous, non-empty run. An image has its own width on Pages, and
    /// on a canvas fits its box and is the only block in it.
    pub(crate) fn check_layout(&self) -> Result<(), DocumentError> {
        let mut seen = HashSet::new();
        let mut current = None;
        let mut after_image = false;
        for slot in &self.slots {
            let block = &slot.block;
            match (self.layout, block.kind) {
                (
                    Layout::Pages,
                    BlockKind::Image {
                        fit: ImageFit::Box, ..
                    },
                )
                | (
                    Layout::Canvas | Layout::Pdf,
                    BlockKind::Image {
                        fit: ImageFit::Own(_),
                        ..
                    },
                ) => {
                    return Err(DocumentError::ImageFitWrongLayout(block.id));
                }
                (Layout::Pages, kind) if kind.is_embed() => {
                    return Err(DocumentError::CardOnPages(block.id));
                }
                _ => {}
            }
            match (self.layout, block.textbox) {
                (Layout::Pages, None) => {}
                (Layout::Pages, Some(_)) => return Err(DocumentError::BlockInBoxOnPages(block.id)),
                (Layout::Canvas | Layout::Pdf, None) => {
                    return Err(DocumentError::BlockOutsideBox(block.id));
                }
                (Layout::Canvas | Layout::Pdf, Some(id)) => {
                    if !self.boxes.contains_key(&id) {
                        return Err(DocumentError::BlockInMissingBox(block.id));
                    }
                    let starts_run = current != Some(id);
                    if starts_run && !seen.insert(id) {
                        return Err(DocumentError::BoxNotContiguous(id));
                    }
                    if !starts_run && (after_image || block.kind.is_lone()) {
                        return Err(DocumentError::ImageNotAlone(id));
                    }
                    current = Some(id);
                    after_image = block.kind.is_lone();
                }
            }
        }
        match self.boxes.keys().find(|id| !seen.contains(*id)) {
            Some(id) => Err(DocumentError::EmptyBox(*id)),
            None => Ok(()),
        }
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Block, Rev)> + '_ {
        self.slots.iter().map(|slot| (&slot.block, slot.rev))
    }

    pub fn get(&self, ix: usize) -> Option<&Block> {
        self.slots.get(ix).map(|slot| &slot.block)
    }

    pub fn index_of(&self, id: BlockId) -> Option<usize> {
        self.slots.iter().position(|slot| slot.block.id == id)
    }

    pub fn block(&self, id: BlockId) -> Option<&Block> {
        self.index_of(id).map(|ix| &self.slots[ix].block)
    }

    /// Block `ix`'s text as `hiding_links` gives it to a reader who may not
    /// see the notes `hidden` names, with each link to one it hides: where
    /// its words sit, and where the reader's copy shows what stands for
    /// them (the words themselves when someone wrote others than the
    /// note's title). For an edit an AI app writes against what it read.
    pub fn masked_block(
        &self,
        ix: usize,
        hidden: crate::export::HiddenNotes<'_>,
    ) -> (String, Vec<HiddenLink>) {
        let block = &self.slots[ix].block;
        let anchored = self
            .anchored
            .get(&block.id)
            .is_some_and(|a| !a.ids.is_empty());
        let mut links: Vec<(usize, usize, SpaceId, String)> = block
            .marks
            .links()
            .iter()
            .filter_map(|link| {
                let note = link.target.note()?;
                Some((link.start as usize, link.end as usize, note, hidden(note)?))
            })
            .collect();
        links.sort_by_key(|(start, end, _, _)| (*start, *end));
        let text = &block.text;
        let mut out = String::new();
        let mut spans = Vec::new();
        let mut at = 0;
        for (start, end, note, title) in links {
            if start < at
                || end > text.len()
                || !text.is_char_boundary(start)
                || !text.is_char_boundary(end)
            {
                continue;
            }
            out.push_str(&text[at..start]);
            let shown = out.len();
            let words = &text[start..end];
            if !words.trim().is_empty() && words.trim() == title.trim() {
                let s = start + (words.len() - words.trim_start().len());
                let e = end - (words.len() - words.trim_end().len());
                let private = crate::export::PRIVATE_LINK;
                out.push_str(&text[start..s]);
                match anchored {
                    true => out.extend(private.chars().chain(std::iter::repeat(' ')).take(e - s)),
                    false => out.push_str(private),
                }
                out.push_str(&text[e..end]);
            } else {
                out.push_str(words);
            }
            spans.push(HiddenLink {
                real: start..end,
                shown: shown..out.len(),
                note,
            });
            at = end;
        }
        out.push_str(&text[at..]);
        (out, spans)
    }

    /// A copy for a reader who may not see the notes `hidden` names: each
    /// link to one is no link, and its words read as
    /// [`crate::export::PRIVATE_LINK`] where they are that note's title,
    /// which a link takes again on every rename, so they would give the
    /// title away. A note card to one shows no title. Text with ink, a
    /// shape, or a line anchored in it keeps its length, the title masked
    /// in place, so every anchor stays where it was. `None` when nothing
    /// in it names such a note.
    pub fn hiding_links(&self, hidden: crate::export::HiddenNotes<'_>) -> Option<Document> {
        let mut out: Option<Document> = None;
        for ix in 0..self.slots.len() {
            let block = &self.slots[ix].block;
            let card = block
                .kind
                .card_target()
                .is_some_and(|target| hidden(target).is_some());
            let mut links: Vec<(Range<u32>, String)> = block
                .marks
                .links()
                .iter()
                .filter_map(|link| Some((link.start..link.end, hidden(link.target.note()?)?)))
                .collect();
            if links.is_empty() && !card {
                continue;
            }
            links.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
            let anchored = self
                .anchored
                .get(&block.id)
                .is_some_and(|a| !a.ids.is_empty());
            let doc = out.get_or_insert_with(|| self.clone());
            let block = &mut doc.slots[ix].block;
            if card {
                block.aside.clear();
            }
            for (range, title) in links {
                block.marks.set_link(range.clone(), None);
                let (start, end) = (range.start as usize, range.end as usize);
                let Some(words) = block.text.get(start..end) else {
                    continue;
                };
                if words.trim().is_empty() || words.trim() != title.trim() {
                    continue;
                }
                let s = start + (words.len() - words.trim_start().len());
                let e = end - (words.len() - words.trim_end().len());
                let private = crate::export::PRIVATE_LINK;
                match anchored {
                    // Same length, all ASCII, so every offset in it is a
                    // character boundary still.
                    true => {
                        let mask: String = private
                            .chars()
                            .chain(std::iter::repeat(' '))
                            .take(e - s)
                            .collect();
                        block.text.replace_range(s..e, &mask);
                    }
                    false => {
                        let set = block
                            .marks
                            .runs()
                            .find(|(run, _)| run.contains(&(s as u32)))
                            .map_or(MarkSet::EMPTY, |(_, set)| set);
                        block.text.replace_range(s..e, private);
                        block.marks.remove(s as u32..e as u32);
                        block.marks.insert(s as u32, private.len() as u32, set);
                    }
                }
            }
            doc.bump(ix);
        }
        out
    }

    /// What a capture is, for everything that acts on one: the run of block
    /// indexes that holds `ix`, made of neighbouring blocks that have text
    /// and share one creation time. A block with no time is a capture on
    /// its own. `None` when the block is missing or has no text.
    pub fn capture_at(&self, ix: usize) -> Option<Range<usize>> {
        let block = self.get(ix).filter(|block| block.has_text())?;
        let Some(at) = block.created_at else {
            return Some(ix..ix + 1);
        };
        let joins = |slot: &&Slot| slot.block.has_text() && slot.block.created_at == Some(at);
        let before = self.slots[..ix].iter().rev().take_while(joins).count();
        let after = self.slots[ix + 1..].iter().take_while(joins).count();
        Some(ix - before..ix + 1 + after)
    }

    /// How many captures the document holds.
    pub fn captures(&self) -> usize {
        let mut count = 0;
        let mut ix = 0;
        while ix < self.slots.len() {
            match self.capture_at(ix) {
                Some(run) => {
                    count += 1;
                    ix = run.end;
                }
                None => ix += 1,
            }
        }
        count
    }

    /// Every stroke, in id order.
    pub fn strokes(&self) -> impl ExactSizeIterator<Item = &Stroke> + '_ {
        self.strokes.values()
    }

    /// Changes whenever any stroke is added, removed, or moved, by an edit,
    /// a text edit that carries its anchor, undo, or redo, so a view can
    /// keep what it derives from the ink until then.
    pub fn ink_rev(&self) -> Rev {
        self.ink_rev
    }

    /// Changes whenever a stroke anchored in `block` is added, removed, or
    /// moved, so a view can keep what it derives from one block's ink
    /// while other strokes change. `None` while the block holds no stroke.
    pub fn ink_rev_in(&self, block: BlockId) -> Option<Rev> {
        self.anchored.get(&block).map(|anchored| anchored.rev)
    }

    /// Changes with every edit, undo, or redo that changes a block, a box,
    /// or a stroke, so a view can keep what it places until then.
    pub fn rev(&self) -> Rev {
        self.rev
    }

    pub fn stroke(&self, id: StrokeId) -> Option<&Stroke> {
        self.strokes.get(&id)
    }

    /// The strokes anchored in `block`, so a view resolves only the ink of
    /// the blocks it shows. A `Canvas` stroke is in no block.
    pub fn strokes_in(&self, block: BlockId) -> impl Iterator<Item = &Stroke> + '_ {
        self.held_in(block).filter_map(|held| match held {
            Held::Stroke(id) => self.strokes.get(id),
            _ => None,
        })
    }

    /// `None` only for an empty canvas.
    pub fn start(&self) -> Option<Point> {
        let first = &self.slots.first()?.block;
        Some(Point {
            block: first.id,
            offset: 0,
        })
    }

    /// A page's first block when it is a heading that says `title`, on one
    /// line and in any case: a note page's head shows its title, so the
    /// page leaves this heading out, as does a note card's preview. It
    /// stays in the note, so Markdown, history, and agents still see it.
    /// `None` on a canvas, and when the first block says anything else.
    pub fn title_heading(&self, title: &str) -> Option<BlockId> {
        if self.layout != Layout::Pages {
            return None;
        }
        let first = &self.slots.first()?.block;
        if !matches!(first.kind, BlockKind::Heading(_)) {
            return None;
        }
        let heading = crate::Title::parse(&first.text)?;
        let title = crate::Title::parse(title)?;
        (heading.as_str().to_lowercase() == title.as_str().to_lowercase()).then_some(first.id)
    }

    /// `None` only for an empty canvas.
    pub fn end(&self) -> Option<Point> {
        let last = &self.slots.last()?.block;
        Some(Point {
            block: last.id,
            offset: last.len(),
        })
    }

    /// `None` when the block is gone. Otherwise the offset is clamped to the
    /// text and floored to a char boundary.
    pub fn clamp(&self, point: Point) -> Option<Point> {
        let text = &self.block(point.block)?.text;
        let mut offset = (point.offset as usize).min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        Some(Point {
            block: point.block,
            offset: offset as u32,
        })
    }

    /// `None` when the anchor's block is gone, the anchor doesn't fit the
    /// layout (`Margin` on a canvas, `Canvas` on Pages), or a canvas origin
    /// isn't finite. Otherwise its offset is clamped like a point's.
    pub fn clamp_anchor(&self, anchor: InkAnchor) -> Option<InkAnchor> {
        match (self.layout, anchor) {
            (Layout::Canvas | Layout::Pdf, InkAnchor::Margin { .. })
            | (Layout::Pages, InkAnchor::Canvas { .. }) => None,
            (_, InkAnchor::Canvas { .. }) => check_origin(anchor).ok().map(|()| anchor),
            (_, InkAnchor::Text { block, at } | InkAnchor::Margin { block, at }) => self
                .clamp(Point { block, offset: at })
                .map(|at| anchor.moved_to(at)),
        }
    }

    /// `clamp_anchor` for a shape or a line. On a canvas only ink rides a
    /// box, so a shape or line there must sit on the canvas itself: removing
    /// a box carries its ink and nothing else.
    pub fn clamp_drawn_anchor(&self, anchor: InkAnchor) -> Option<InkAnchor> {
        if self.layout.is_free() && !matches!(anchor, InkAnchor::Canvas { .. }) {
            return None;
        }
        self.clamp_anchor(anchor)
    }

    pub fn range(&self, a: Point, b: Point) -> Option<TextRange> {
        let a = self.clamp(a)?;
        let b = self.clamp(b)?;
        let key = |p: Point| (self.index_of(p.block), p.offset);
        Some(if key(a) <= key(b) {
            TextRange { start: a, end: b }
        } else {
            TextRange { start: b, end: a }
        })
    }

    /// Plain text for copy: block texts joined by `'\n'`, with no markers.
    /// Images are left out, with no line of their own.
    pub fn text_in(&self, range: TextRange) -> String {
        self.lines_in(range, false)
    }

    /// The text the IME sees over `range`, which `to_utf16` counts in: an
    /// image is an empty line, so its one caret position has an offset of
    /// its own.
    pub fn ime_text_in(&self, range: TextRange) -> String {
        self.lines_in(range, true)
    }

    fn lines_in(&self, range: TextRange, images: bool) -> String {
        let (Some(first), Some(last)) = (
            self.index_of(range.start.block),
            self.index_of(range.end.block),
        ) else {
            return String::new();
        };
        let mut lines = vec![];
        for ix in first..=last {
            let block = &self.slots[ix].block;
            if block.kind.is_image() && !images {
                continue;
            }
            let from = if ix == first {
                range.start.offset as usize
            } else {
                0
            };
            let to = if ix == last {
                range.end.offset as usize
            } else {
                block.text.len()
            };
            lines.push(&block.text[from..to]);
        }
        lines.join("\n")
    }

    /// The marks text typed at `at` takes.
    pub fn inherited_marks(&self, at: Point) -> MarkSet {
        self.block(at.block)
            .map_or(MarkSet::EMPTY, |block| block.marks.inherited_at(at.offset))
    }

    /// The bytes of `range` a mark can cover, by block index: none in a
    /// code block, and no empty span.
    pub(crate) fn mark_spans(&self, range: TextRange) -> Vec<(usize, Range<u32>)> {
        let (Some(first), Some(last)) = (
            self.index_of(range.start.block),
            self.index_of(range.end.block),
        ) else {
            return vec![];
        };
        (first..=last)
            .filter(|ix| !self.slots[*ix].block.kind().is_code())
            .map(|ix| {
                let start = if ix == first { range.start.offset } else { 0 };
                let end = if ix == last {
                    range.end.offset
                } else {
                    self.slots[ix].block.len()
                };
                (ix, start..end)
            })
            .filter(|(_, bytes)| !bytes.is_empty())
            .collect()
    }

    /// Whether `range` has bytes a mark can cover and every one has
    /// `mark`, which is when `Edit::ToggleMark` removes it.
    pub fn marked(&self, range: TextRange, mark: Mark) -> bool {
        let spans = self.mark_spans(range);
        !spans.is_empty()
            && spans
                .into_iter()
                .all(|(ix, bytes)| self.slots[ix].block.marks().covers(bytes, mark))
    }

    /// One marker per block, in order. Each level of a list counts on its
    /// own: a run of `Numbered` lines at one depth counts from 1, lines
    /// deeper in don't break it, and a line further out, another kind at
    /// that depth, any other block, or a new text box restarts it.
    pub fn markers(&self) -> Vec<Marker> {
        self.first_markers(self.slots.len())
    }

    /// The markers of the first `n` blocks, as `markers` gives them, without
    /// walking the rest.
    pub fn first_markers(&self, n: usize) -> Vec<Marker> {
        let mut numbers = [0u32; MAX_DEPTH as usize + 1];
        let mut textbox = None;
        self.slots
            .iter()
            .take(n)
            .map(|slot| {
                let block = &slot.block;
                if block.textbox != textbox {
                    textbox = block.textbox;
                    numbers = [0; MAX_DEPTH as usize + 1];
                }
                if !block.kind.is_list() {
                    numbers = [0; MAX_DEPTH as usize + 1];
                    return Marker::None;
                }
                let depth = block.depth.min(MAX_DEPTH);
                for deeper in &mut numbers[depth as usize + 1..] {
                    *deeper = 0;
                }
                let number = &mut numbers[depth as usize];
                match block.kind {
                    BlockKind::Numbered => {
                        *number += 1;
                        Marker::Number(*number, depth)
                    }
                    BlockKind::Check { done } => {
                        *number = 0;
                        Marker::Check { done }
                    }
                    _ => {
                        *number = 0;
                        Marker::Bullet(depth)
                    }
                }
            })
            .collect()
    }

    /// The length of the document as the IME sees it: one UTF-16 string with
    /// blocks joined by one `'\n'`.
    pub fn utf16_len(&self) -> usize {
        self.slots
            .iter()
            .map(|slot| utf16_len(&slot.block.text) + 1)
            .sum::<usize>()
            .saturating_sub(1)
    }

    /// The UTF-16 offset of `point`, clamped first. A point in a missing
    /// block maps to the end.
    pub fn to_utf16(&self, point: Point) -> usize {
        let Some(point) = self.clamp(point) else {
            return self.utf16_len();
        };
        let mut offset = 0;
        for slot in &self.slots {
            let text = &slot.block.text;
            if slot.block.id == point.block {
                return offset + utf16_len(&text[..point.offset as usize]);
            }
            offset += utf16_len(text) + 1;
        }
        unreachable!("clamp found the block")
    }

    /// The point at a UTF-16 offset. An offset inside a surrogate pair rounds
    /// down, and one past the end is the end. `None` only for an empty
    /// canvas.
    pub fn from_utf16(&self, offset: usize) -> Option<Point> {
        let mut rest = offset;
        for slot in &self.slots {
            let text = &slot.block.text;
            let len = utf16_len(text);
            if rest <= len {
                return Some(Point {
                    block: slot.block.id,
                    offset: byte_offset(text, rest) as u32,
                });
            }
            rest -= len + 1;
        }
        self.end()
    }
}

impl Document {
    pub(crate) fn clamp_selection(&self, at: Selection) -> Option<Selection> {
        Some(Selection {
            anchor: self.clamp(at.anchor)?,
            head: self.clamp(at.head)?,
        })
    }

    /// `None` when a text selection's block is gone. Picked objects that
    /// are gone leave the pick, and a pick with nothing left is `Nothing`.
    pub(crate) fn clamp_selected(&self, at: Selected) -> Option<Selected> {
        Some(match at {
            Selected::Nothing => Selected::Nothing,
            Selected::Text(selection) => Selected::Text(self.clamp_selection(selection)?),
            Selected::Objects {
                boxes,
                strokes,
                shapes,
                lines,
            } => {
                let boxes: BTreeSet<BoxId> = boxes
                    .into_iter()
                    .filter(|id| self.boxes.contains_key(id))
                    .collect();
                let strokes: BTreeSet<StrokeId> = strokes
                    .into_iter()
                    .filter(|id| self.strokes.contains_key(id))
                    .collect();
                let shapes: BTreeSet<ShapeId> = shapes
                    .into_iter()
                    .filter(|id| self.shapes.contains_key(id))
                    .collect();
                let lines: BTreeSet<ConnectionId> = lines
                    .into_iter()
                    .filter(|id| self.connections.contains_key(id))
                    .collect();
                if boxes.is_empty() && strokes.is_empty() && shapes.is_empty() && lines.is_empty() {
                    Selected::Nothing
                } else {
                    Selected::Objects {
                        boxes,
                        strokes,
                        shapes,
                        lines,
                    }
                }
            }
            Selected::Connection(id) if self.connections.contains_key(&id) => {
                Selected::Connection(id)
            }
            Selected::Connection(_) => Selected::Nothing,
        })
    }

    fn slot_mut(&mut self, ix: usize) -> &mut Block {
        &mut self.slots[ix].block
    }

    fn set_created_at(&mut self, ix: usize, at: Option<Timestamp>) {
        self.slots[ix].block.created_at = at;
    }

    /// Inserts at the sorted position and returns its index.
    fn insert_slot(&mut self, block: Block) -> usize {
        let ix = self
            .slots
            .partition_point(|slot| (&slot.block.order, slot.block.id) < (&block.order, block.id));
        let rev = self.fresh_rev();
        self.slots.insert(ix, Slot { block, rev });
        ix
    }

    fn remove_slot(&mut self, ix: usize) -> Block {
        self.slots.remove(ix).block
    }

    fn bump(&mut self, ix: usize) {
        self.slots[ix].rev = self.fresh_rev();
    }

    fn take_unsaved(&mut self) -> Option<BlockId> {
        self.unsaved.take()
    }

    fn put_stroke(&mut self, stroke: Stroke) {
        self.ink_rev = self.fresh_rev();
        if let Some(at) = stroke.anchor().point() {
            self.index(at.block, Held::Stroke(stroke.id()));
        }
        self.strokes.insert(stroke.id(), stroke);
    }

    fn put_shape(&mut self, shape: Shape) {
        if let Some(at) = shape.anchor().point() {
            self.index(at.block, Held::Shape(shape.id()));
        }
        self.shapes.insert(shape.id(), shape);
    }

    fn take_shape(&mut self, id: ShapeId) -> Option<Shape> {
        self.unindex(Held::Shape(id));
        self.shapes.remove(&id)
    }

    fn put_line(&mut self, line: Connection) {
        if let Some(at) = line.anchor().point() {
            self.index(at.block, Held::Line(line.id()));
        }
        self.connections.insert(line.id(), line);
    }

    fn take_line(&mut self, id: ConnectionId) -> Option<Connection> {
        self.unindex(Held::Line(id));
        self.connections.remove(&id)
    }

    /// Adds what is anchored to a block's index.
    fn index(&mut self, block: BlockId, id: Held) {
        let rev = self.fresh_rev();
        let anchored = self.anchored.entry(block).or_insert_with(|| Anchored {
            ids: BTreeSet::new(),
            rev,
        });
        anchored.ids.insert(id);
        anchored.rev = rev;
    }

    fn take_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq - 1
    }

    fn box_mut(&mut self, id: BoxId) -> Option<&mut TextBox> {
        self.boxes.get_mut(&id)
    }

    fn put_box(&mut self, textbox: TextBox) {
        self.boxes.insert(textbox.id(), textbox);
    }

    fn take_box(&mut self, id: BoxId) -> Option<TextBox> {
        self.boxes.remove(&id)
    }

    fn take_stroke(&mut self, id: StrokeId) -> Option<Stroke> {
        self.ink_rev = self.fresh_rev();
        self.unindex(Held::Stroke(id));
        self.strokes.remove(&id)
    }

    /// Where what is anchored resolves in the text, if it is there.
    fn held_at(&self, held: Held) -> Option<Point> {
        match held {
            Held::Stroke(id) => self.strokes.get(&id)?.anchor().point(),
            Held::Shape(id) => self.shapes.get(&id)?.anchor().point(),
            Held::Line(id) => self.connections.get(&id)?.anchor().point(),
        }
    }

    /// Drops what is anchored from the block index until `set_anchor` places
    /// it.
    fn unindex(&mut self, id: Held) {
        let Some(at) = self.held_at(id) else {
            return;
        };
        let rev = self.fresh_rev();
        if let Some(anchored) = self.anchored.get_mut(&at.block) {
            anchored.ids.remove(&id);
            anchored.rev = rev;
            if anchored.ids.is_empty() {
                self.anchored.remove(&at.block);
            }
        }
    }

    fn set_anchor(&mut self, id: Held, to: Point) {
        self.ink_rev = self.fresh_rev();
        self.unindex(id);
        match id {
            Held::Stroke(id) => {
                let stroke = self.strokes.get_mut(&id).expect("an anchored stroke");
                stroke.set_anchor(stroke.anchor().moved_to(to));
            }
            Held::Shape(id) => {
                let shape = self.shapes.get_mut(&id).expect("an anchored shape");
                shape.set_anchor(shape.anchor().moved_to(to));
            }
            Held::Line(id) => {
                let line = self.connections.get_mut(&id).expect("an anchored line");
                line.set_anchor(line.anchor().moved_to(to));
            }
        }
        self.index(to.block, id);
    }

    /// What is anchored in `block` and at which offsets.
    fn anchored_in(&self, block: BlockId) -> Vec<(Held, u32)> {
        self.anchored.get(&block).map_or(vec![], |anchored| {
            anchored
                .ids
                .iter()
                .filter_map(|id| Some((*id, self.held_at(*id)?.offset)))
                .collect()
        })
    }

    /// A transaction changed something.
    fn touched(&mut self) {
        self.rev = self.fresh_rev();
    }

    fn fresh_rev(&mut self) -> Rev {
        self.next_rev += 1;
        Rev(self.next_rev - 1)
    }
}

fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

fn byte_offset(text: &str, utf16: usize) -> usize {
    if text.is_ascii() {
        return utf16.min(text.len());
    }
    let mut units = 0;
    for (byte, c) in text.char_indices() {
        units += c.len_utf16();
        if units > utf16 {
            return byte;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space() -> SpaceId {
        SpaceId::from_bytes(&[1; 16]).unwrap()
    }

    fn id(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    fn block(n: u8, order: &[u8], kind: BlockKind, text: &str) -> Block {
        Block::from_stored(
            id(n),
            space(),
            None,
            OrderKey::from_bytes(order.to_vec()).unwrap(),
            kind,
            text.into(),
            Marks::plain(text.len() as u32),
            None,
        )
        .unwrap()
    }

    fn at(n: u8, offset: u32) -> Point {
        Point {
            block: id(n),
            offset,
        }
    }

    fn texts(doc: &Document) -> Vec<&str> {
        doc.iter().map(|(block, _)| block.text()).collect()
    }

    #[test]
    fn a_first_heading_that_says_the_title_is_the_title_heading() {
        let h1 = BlockKind::Heading(HeadingLevel::One);
        let page = |kind, text: &str| {
            Document::pages(
                space(),
                vec![
                    block(1, &[0x80], kind, text),
                    block(2, &[0x88], BlockKind::Paragraph, "b"),
                ],
                vec![],
            )
            .unwrap()
        };
        let doc = page(h1, "  Rust  Ownership ");
        assert_eq!(
            doc.title_heading("rust ownership"),
            Some(id(1)),
            "trimmed, any case"
        );
        assert_eq!(doc.title_heading("Rust"), None, "another name");
        assert_eq!(doc.title_heading(""), None);
        let two = BlockKind::Heading(HeadingLevel::Two);
        assert_eq!(
            page(two, "Rust Ownership").title_heading("Rust Ownership"),
            Some(id(1))
        );
        assert_eq!(
            page(BlockKind::Paragraph, "Rust Ownership").title_heading("Rust Ownership"),
            None,
            "only a heading"
        );
        let later = Document::pages(
            space(),
            vec![
                block(1, &[0x80], BlockKind::Paragraph, "a"),
                block(2, &[0x88], h1, "Rust Ownership"),
            ],
            vec![],
        )
        .unwrap();
        assert_eq!(
            later.title_heading("Rust Ownership"),
            None,
            "only the first block"
        );
    }

    #[test]
    fn from_stored_checks_block_invariants() {
        let make = |kind, text: &str, marks| {
            Block::from_stored(
                id(1),
                space(),
                None,
                OrderKey::first(),
                kind,
                text.into(),
                marks,
                None,
            )
            .map(|b| b.text().to_owned())
        };
        let bold = |len| {
            let mut marks = Marks::plain(len);
            marks.set(0..len, Mark::Bold, true);
            marks
        };
        assert_eq!(
            make(BlockKind::Paragraph, "a\nb", Marks::plain(3)),
            Err(BlockError::NewlineInOneLineKind),
            "a line break outside code"
        );
        assert_eq!(
            make(
                BlockKind::Code(crate::CodeLang::Plain),
                "a\nb",
                Marks::plain(3)
            ),
            Ok("a\nb".into()),
            "a line break in code"
        );
        assert_eq!(
            make(BlockKind::Code(crate::CodeLang::Plain), "ab", bold(2)),
            Err(BlockError::MarksInCode),
            "marks in code"
        );
        assert_eq!(
            make(BlockKind::Paragraph, "abc", bold(2)),
            Err(BlockError::MarksDontTileText),
            "marks shorter than the text"
        );
        let mut split = Marks::plain(2);
        split.set(1..2, Mark::Bold, true);
        assert_eq!(
            make(BlockKind::Paragraph, "é", split),
            Err(BlockError::MarksDontTileText),
            "a run boundary inside a character"
        );
    }

    #[test]
    fn from_stored_sorts_and_rejects_foreign_or_repeated_blocks() {
        let doc = Document::pages(
            space(),
            vec![
                block(3, &[0x90], BlockKind::Paragraph, "c"),
                block(2, &[0x88], BlockKind::Paragraph, "b"),
                block(1, &[0x80], BlockKind::Paragraph, "a"),
            ],
            vec![],
        )
        .unwrap();
        assert_eq!(texts(&doc), ["a", "b", "c"], "sorted by order");
        assert_eq!(
            Document::pages(
                space(),
                vec![
                    block(2, &[0x80], BlockKind::Paragraph, "b"),
                    block(1, &[0x80], BlockKind::Paragraph, "a")
                ],
                vec![]
            ),
            Err(DocumentError::DuplicateOrder(id(1))),
            "a repeated order key"
        );

        let other = Block::from_stored(
            id(4),
            SpaceId::from_bytes(&[2; 16]).unwrap(),
            None,
            OrderKey::first(),
            BlockKind::Paragraph,
            String::new(),
            Marks::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            Document::pages(space(), vec![other], vec![]),
            Err(DocumentError::WrongSpace(id(4))),
            "a block of another Space"
        );
        assert_eq!(
            Document::pages(
                space(),
                vec![
                    block(1, &[0x80], BlockKind::Paragraph, "a"),
                    block(1, &[0x90], BlockKind::Paragraph, "a")
                ],
                vec![]
            ),
            Err(DocumentError::DuplicateId(id(1))),
            "a repeated id"
        );
    }

    #[test]
    fn from_stored_rejects_strokes_off_their_text() {
        use crate::ink::{InkAnchor, InkColor, InkWidth};

        let stroke = |n: u8, space: SpaceId, anchor: InkAnchor, seq: u64| {
            Stroke::from_stored(
                StrokeId::from_bytes(&[n; 16]).unwrap(),
                space,
                anchor,
                InkWidth::Fine,
                InkColor::Red,
                seq,
                vec![[0.0, 0.0]],
            )
            .unwrap()
        };
        let text = |n: u8, at: u32| InkAnchor::Text { block: id(n), at };
        let margin = |n: u8, at: u32| InkAnchor::Margin { block: id(n), at };
        let load = |strokes: Vec<Stroke>| {
            Document::pages(
                space(),
                vec![block(1, &[0x80], BlockKind::Paragraph, "aé")],
                strokes,
            )
        };
        let sid = |n: u8| StrokeId::from_bytes(&[n; 16]).unwrap();

        let doc = load(vec![
            stroke(7, space(), text(1, 3), 4),
            stroke(8, space(), margin(1, 1), 9),
        ])
        .unwrap();
        let anchors: Vec<_> = doc.strokes().map(|s| (s.id(), s.anchor())).collect();
        assert_eq!(
            anchors,
            vec![(sid(7), text(1, 3)), (sid(8), margin(1, 1))],
            "the end of the text and a char boundary are both places"
        );
        assert_eq!(doc.next_seq, 10, "new strokes paint above stored ones");

        let other = SpaceId::from_bytes(&[2; 16]).unwrap();
        let cases = [
            (
                vec![stroke(7, other, text(1, 0), 0)],
                DocumentError::StrokeWrongSpace(sid(7)),
            ),
            (
                vec![
                    stroke(7, space(), text(1, 0), 0),
                    stroke(7, space(), text(1, 1), 1),
                ],
                DocumentError::DuplicateStroke(sid(7)),
            ),
            (
                vec![stroke(7, space(), text(9, 0), 0)],
                DocumentError::StrokeOnMissingBlock(sid(7)),
            ),
            (
                vec![stroke(7, space(), margin(1, 2), 0)],
                DocumentError::StrokeOffText(sid(7)),
            ),
            (
                vec![stroke(7, space(), text(1, 4), 0)],
                DocumentError::StrokeOffText(sid(7)),
            ),
        ];
        for (strokes, error) in cases {
            assert_eq!(load(strokes).map(|_| ()), Err(error.clone()), "{error:?}");
        }
        assert_eq!(
            Document::pages(space(), vec![], vec![stroke(7, space(), text(1, 0), 0)]).map(|_| ()),
            Err(DocumentError::StrokeOnMissingBlock(sid(7))),
            "a document with no stored blocks holds no ink"
        );
    }

    fn bx(n: u8) -> BoxId {
        BoxId::from_bytes(&[0x30 + n; 16]).unwrap()
    }

    fn textbox(n: u8, space: SpaceId) -> TextBox {
        TextBox::from_stored(
            bx(n),
            space,
            [f32::from(n) * 100.0, 0.0],
            320.0,
            u64::from(n),
        )
        .unwrap()
    }

    /// Block `n` in box `in_box`, keyed `[n * 0x10]`.
    fn boxed(n: u8, in_box: Option<u8>) -> Block {
        Block::from_stored(
            id(n),
            space(),
            in_box.map(bx),
            OrderKey::from_bytes(vec![n * 0x10]).unwrap(),
            BlockKind::Paragraph,
            format!("b{n}"),
            Marks::plain(2),
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_canvas_loads_each_boxs_blocks_as_one_run() {
        let doc = Document::canvas(
            space(),
            None,
            vec![textbox(2, space()), textbox(1, space())],
            vec![boxed(3, Some(2)), boxed(1, Some(1)), boxed(2, Some(1))],
            vec![],
        )
        .unwrap();
        let blocks: Vec<_> = doc
            .iter()
            .map(|(b, _)| (b.text().to_owned(), b.textbox()))
            .collect();
        assert_eq!(
            blocks,
            vec![
                ("b1".to_owned(), Some(bx(1))),
                ("b2".to_owned(), Some(bx(1))),
                ("b3".to_owned(), Some(bx(2))),
            ],
            "blocks sort by order and keep their boxes"
        );
        assert_eq!(
            (
                doc.box_blocks(bx(1)),
                doc.box_blocks(bx(2)),
                doc.box_blocks(bx(9))
            ),
            (Some(0..2), Some(2..3), None),
            "each box's run of blocks"
        );
        assert_eq!(doc.next_seq, 3, "new boxes paint above stored ones");
    }

    #[test]
    fn a_canvas_with_nothing_stored_is_empty() {
        let doc = Document::canvas(space(), None, vec![], vec![], vec![]).unwrap();
        assert_eq!(
            (doc.layout(), doc.iter().len(), doc.boxes().len()),
            (Layout::Canvas, 0, 0),
            "no unsaved paragraph"
        );
        assert_eq!(
            (doc.start(), doc.end(), doc.utf16_len(), doc.from_utf16(0)),
            (None, None, 0, None),
            "no position at all"
        );
    }

    #[test]
    fn loading_rejects_blocks_outside_their_boxes_or_in_broken_runs() {
        let other = SpaceId::from_bytes(&[2; 16]).unwrap();
        let canvas = |boxes: Vec<TextBox>, blocks: Vec<Block>| {
            Document::canvas(space(), None, boxes, blocks, vec![]).map(|_| ())
        };
        let cases = [
            (
                canvas(vec![textbox(1, other)], vec![]),
                DocumentError::BoxWrongSpace(bx(1)),
            ),
            (
                canvas(
                    vec![textbox(1, space()), textbox(1, space())],
                    vec![boxed(1, Some(1))],
                ),
                DocumentError::DuplicateBox(bx(1)),
            ),
            (
                canvas(vec![], vec![boxed(1, None)]),
                DocumentError::BlockOutsideBox(id(1)),
            ),
            (
                canvas(
                    vec![textbox(1, space())],
                    vec![boxed(1, Some(1)), boxed(2, Some(9))],
                ),
                DocumentError::BlockInMissingBox(id(2)),
            ),
            (
                canvas(
                    vec![textbox(1, space()), textbox(2, space())],
                    vec![boxed(1, Some(1)), boxed(2, Some(2)), boxed(3, Some(1))],
                ),
                DocumentError::BoxNotContiguous(bx(1)),
            ),
            (
                canvas(
                    vec![textbox(1, space()), textbox(2, space())],
                    vec![boxed(1, Some(1))],
                ),
                DocumentError::EmptyBox(bx(2)),
            ),
            (
                canvas(vec![textbox(1, space())], vec![]),
                DocumentError::EmptyBox(bx(1)),
            ),
            (
                Document::pages(space(), vec![boxed(1, None), boxed(2, Some(1))], vec![])
                    .map(|_| ()),
                DocumentError::BlockInBoxOnPages(id(2)),
            ),
        ];
        for (loaded, error) in cases {
            assert_eq!(loaded, Err(error.clone()), "{error:?}");
        }
    }

    fn picture(fit: ImageFit) -> BlockKind {
        use std::num::NonZeroU32;

        BlockKind::Image {
            image: Image {
                hash: crate::ImageHash::from_bytes([0xab; 32]),
                size: crate::PixelSize {
                    width: NonZeroU32::new(640).unwrap(),
                    height: NonZeroU32::new(480).unwrap(),
                },
            },
            fit,
        }
    }

    fn own() -> ImageFit {
        ImageFit::Own(crate::ImageWidth::from_stored(320).unwrap())
    }

    fn pictured(n: u8, in_box: Option<u8>, fit: ImageFit) -> Block {
        Block::from_stored(
            id(n),
            space(),
            in_box.map(bx),
            OrderKey::from_bytes(vec![n * 0x10]).unwrap(),
            picture(fit),
            String::new(),
            Marks::default(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn an_image_block_holds_no_text_and_no_marks() {
        let make = |text: &str, marks| {
            Block::from_stored(
                id(1),
                space(),
                None,
                OrderKey::first(),
                picture(own()),
                text.into(),
                marks,
                None,
            )
            .map(|block| block.is_blank())
        };
        assert_eq!(
            make("", Marks::default()),
            Ok(false),
            "an image isn't blank"
        );
        assert_eq!(
            make("a", Marks::plain(1)),
            Err(BlockError::TextInImage),
            "text"
        );
        assert_eq!(
            make("", Marks::plain(2)),
            Err(BlockError::TextInImage),
            "marks with no text"
        );
        assert!(block(2, &[0x20], BlockKind::Paragraph, "").is_blank());
        assert!(!block(2, &[0x20], BlockKind::Paragraph, " ").is_blank());
    }

    #[test]
    fn an_image_is_alone_in_its_box_and_fits_its_layout() {
        let canvas = |boxes: &[u8], blocks: Vec<Block>| {
            let boxes = boxes.iter().map(|n| textbox(*n, space())).collect();
            Document::canvas(space(), None, boxes, blocks, vec![]).map(|_| ())
        };
        let pages = |blocks: Vec<Block>| Document::pages(space(), blocks, vec![]).map(|_| ());
        assert_eq!(
            canvas(
                &[1, 2],
                vec![
                    boxed(1, Some(1)),
                    boxed(2, Some(1)),
                    pictured(3, Some(2), ImageFit::Box),
                ]
            ),
            Ok(()),
            "an image box beside a text box"
        );
        assert_eq!(
            pages(vec![
                pictured(1, None, own()),
                pictured(2, None, own()),
                boxed(3, None),
            ]),
            Ok(()),
            "images in a row on Pages"
        );
        let refused = [
            (
                canvas(
                    &[1],
                    vec![pictured(1, Some(1), ImageFit::Box), boxed(2, Some(1))],
                ),
                DocumentError::ImageNotAlone(bx(1)),
                "text after the image",
            ),
            (
                canvas(
                    &[1],
                    vec![boxed(1, Some(1)), pictured(2, Some(1), ImageFit::Box)],
                ),
                DocumentError::ImageNotAlone(bx(1)),
                "text before the image",
            ),
            (
                canvas(
                    &[1],
                    vec![
                        pictured(1, Some(1), ImageFit::Box),
                        pictured(2, Some(1), ImageFit::Box),
                    ],
                ),
                DocumentError::ImageNotAlone(bx(1)),
                "two images",
            ),
            (
                canvas(&[1], vec![pictured(1, Some(1), own())]),
                DocumentError::ImageFitWrongLayout(id(1)),
                "its own width on a canvas",
            ),
            (
                pages(vec![boxed(1, None), pictured(2, None, ImageFit::Box)]),
                DocumentError::ImageFitWrongLayout(id(2)),
                "fit to a box on Pages",
            ),
        ];
        for (loaded, error, case) in refused {
            assert_eq!(loaded, Err(error), "{case}");
        }
    }

    #[test]
    fn each_layout_rejects_the_other_layouts_ink() {
        use crate::ink::{InkColor, InkWidth};

        let stroke = |anchor| {
            Stroke::from_stored(
                StrokeId::from_bytes(&[7; 16]).unwrap(),
                space(),
                anchor,
                InkWidth::Fine,
                InkColor::Ink,
                3,
                vec![[0.0, 0.0]],
            )
            .unwrap()
        };
        let sid = StrokeId::from_bytes(&[7; 16]).unwrap();
        let canvas_ink = InkAnchor::Canvas {
            origin: [1.5, -2.0],
        };
        let load_canvas = |anchor| {
            Document::canvas(
                space(),
                None,
                vec![textbox(1, space())],
                vec![boxed(1, Some(1))],
                vec![stroke(anchor)],
            )
        };

        let doc = load_canvas(canvas_ink).unwrap();
        assert_eq!(
            (
                doc.strokes().map(Stroke::anchor).collect::<Vec<_>>(),
                doc.next_seq
            ),
            (vec![canvas_ink], 4),
            "a canvas stroke loads on a canvas"
        );
        assert_eq!(doc.strokes_in(id(1)).count(), 0, "and is in no block");
        assert_eq!(
            load_canvas(InkAnchor::Margin {
                block: id(1),
                at: 0
            })
            .map(|_| ()),
            Err(DocumentError::MarginOnCanvas(sid)),
            "a canvas has no margin"
        );
        assert_eq!(
            Document::pages(space(), vec![boxed(1, None)], vec![stroke(canvas_ink)]).map(|_| ()),
            Err(DocumentError::CanvasOnPages(sid)),
            "Pages has no canvas"
        );
    }

    #[test]
    fn no_stored_blocks_is_one_empty_paragraph() {
        let doc = Document::pages(space(), vec![], vec![]).unwrap();
        let blocks: Vec<_> = doc
            .iter()
            .map(|(b, _)| (b.kind(), b.text().to_owned(), b.order().as_bytes().to_vec()))
            .collect();
        assert_eq!(
            blocks,
            vec![(BlockKind::Paragraph, String::new(), vec![0x80])],
            "one empty paragraph"
        );
        assert_eq!(doc.start(), doc.end(), "start and end meet");
        assert!(doc.is_untouched(), "nothing of it is stored");
        let stored = Document::pages(
            space(),
            vec![block(1, &[0x80], BlockKind::Paragraph, "")],
            vec![],
        )
        .unwrap();
        assert!(
            !stored.is_untouched(),
            "a stored empty paragraph is a block"
        );
    }

    #[test]
    fn a_capture_is_a_run_of_text_blocks_that_share_a_time() {
        let texts_and_times = [
            ("milk", Some(100)),
            ("talk ideas", Some(200)),
            ("start with the demo", Some(200)),
            ("   ", Some(200)),
            ("end on a question", Some(200)),
            ("", Some(300)),
            ("old line", None),
            ("older line", None),
            ("call back", Some(400)),
            ("\t", None),
        ];
        let blocks = texts_and_times
            .iter()
            .zip(1u8..)
            .map(|((text, at), n)| {
                Block::from_stored(
                    id(n),
                    space(),
                    None,
                    OrderKey::from_bytes(vec![n]).unwrap(),
                    BlockKind::Paragraph,
                    (*text).into(),
                    Marks::plain(text.len() as u32),
                    at.map(Timestamp::from_millis),
                )
                .unwrap()
            })
            .collect();
        let doc = Document::pages(space(), blocks, vec![]).unwrap();

        let runs: Vec<Option<Range<usize>>> = (0..11).map(|ix| doc.capture_at(ix)).collect();
        assert_eq!(
            runs,
            vec![
                Some(0..1),
                Some(1..3),
                Some(1..3),
                None,
                Some(4..5),
                None,
                Some(6..7),
                Some(7..8),
                Some(8..9),
                None,
                None,
            ],
            "a blank block ends a run and is no capture, a block with no time stands alone, \
             and an index past the end is none"
        );
        assert_eq!(doc.captures(), 6, "the six runs above");
        assert_eq!(
            Document::pages(space(), vec![], vec![]).unwrap().captures(),
            0,
            "an unused document holds none"
        );
    }

    #[test]
    fn clamp_and_range_validate_points() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, &[0x80], BlockKind::Paragraph, "aé"),
                block(2, &[0x90], BlockKind::Paragraph, "xyz"),
            ],
            vec![],
        )
        .unwrap();
        assert_eq!(doc.clamp(at(9, 0)), None, "a missing block");
        assert_eq!(doc.clamp(at(1, 2)), Some(at(1, 1)), "floored to a char");
        assert_eq!(doc.clamp(at(1, 40)), Some(at(1, 3)), "clamped to the text");

        let range = doc.range(at(2, 1), at(1, 1)).unwrap();
        assert_eq!(
            (range.start(), range.end()),
            (at(1, 1), at(2, 1)),
            "ordered by document position"
        );
        assert_eq!(
            doc.text_in(range),
            "é\nx",
            "copy joins blocks with a line break"
        );
        assert_eq!(doc.range(at(1, 0), at(9, 0)), None, "a missing end");
    }

    #[test]
    fn numbered_runs_count_from_one() {
        let kinds = [
            (BlockKind::Numbered, "a"),
            (BlockKind::Numbered, "b"),
            (BlockKind::Paragraph, ""),
            (BlockKind::Numbered, "c"),
            (BlockKind::Bulleted, "d"),
            (BlockKind::Check { done: true }, "e"),
            (BlockKind::Numbered, "f"),
            (BlockKind::Numbered, "g"),
            (BlockKind::Heading(HeadingLevel::One), "h"),
        ];
        let blocks = kinds
            .iter()
            .zip(1..)
            .map(|((kind, text), n)| block(n, &[n], *kind, text))
            .collect();
        let doc = Document::pages(space(), blocks, vec![]).unwrap();
        assert_eq!(
            doc.markers(),
            vec![
                Marker::Number(1, 0),
                Marker::Number(2, 0),
                Marker::None,
                Marker::Number(1, 0),
                Marker::Bullet(0),
                Marker::Check { done: true },
                Marker::Number(1, 0),
                Marker::Number(2, 0),
                Marker::None,
            ],
            "an empty paragraph restarts the count"
        );
    }

    #[test]
    fn utf16_offsets_round_trip() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, &[0x10], BlockKind::Paragraph, "ab"),
                block(2, &[0x20], BlockKind::Paragraph, "é漢"),
                block(3, &[0x30], BlockKind::Paragraph, "😀x"),
                block(4, &[0x40], BlockKind::Code(crate::CodeLang::Plain), "a\nb"),
            ],
            vec![],
        )
        .unwrap();
        assert_eq!(doc.utf16_len(), 13, "\"ab\\né漢\\n😀x\\na\\nb\" in UTF-16");
        let expected = [
            (at(1, 0), 0),
            (at(1, 2), 2),
            (at(2, 0), 3),
            (at(2, 2), 4),
            (at(2, 5), 5),
            (at(3, 0), 6),
            (at(3, 4), 8),
            (at(3, 5), 9),
            (at(4, 0), 10),
            (at(4, 2), 12),
            (at(4, 3), 13),
        ];
        for (point, utf16) in expected {
            assert_eq!(doc.to_utf16(point), utf16, "{point:?} to UTF-16");
            assert_eq!(doc.from_utf16(utf16), Some(point), "{utf16} from UTF-16");
        }
        assert_eq!(doc.from_utf16(7), Some(at(3, 0)), "inside a surrogate pair");
        assert_eq!(doc.from_utf16(99), Some(at(4, 3)), "past the end");
        assert_eq!(
            doc.to_utf16(at(9, 1)),
            13,
            "a missing block maps to the end"
        );
    }
}
