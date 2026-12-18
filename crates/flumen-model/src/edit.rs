use std::collections::{BTreeSet, HashMap, HashSet};

use crate::code_lang::CodeLang;
use crate::connection::{BoxSide, ConnectionChange, End, EndAt, Head, LineStyle, Tint};
use crate::document::{
    Block, BlockKind, CardParts, Cut, Document, HeadingLevel, Held, Layered, MAX_DEPTH, Point,
    Selected, Selection, TextRange, Tx,
};
use crate::id::{BlockId, BoxId, ConnectionId, GroupId, ShapeId, SpaceId, StrokeId};
use crate::image::{Image, ImageFit, ImageWidth};
use crate::ink::{InkAnchor, InkColor, InkWidth, Stroke, StrokeLook, check_points};
use crate::marks::{LinkTarget, Mark, MarkSet, Marks, WebUrl};
use crate::shape::{
    Dash, Fill, Gradient, GradientDir, Look, Rough, ShapeKind, check_box, clean_frame_title,
    second_color, within_reach,
};
use crate::space::Layout;
use crate::table::{Plan, Table, TableOp};
use crate::tag::TagColor;
use crate::textbox::{BoxFillChange, BoxLookChange, TextBox};
use crate::time::Timestamp;

/// One user intent. The view turns geometry, graphemes, and words into
/// explicit ranges. What an intent does to blocks is decided here.
///
/// On Pages an image has one caret position, offset 0, and the caret there
/// is the image's pick. Text never goes into an image or merges out of one.
/// On a canvas no text range reaches into an image's box.
#[derive(Clone, PartialEq, Debug)]
pub enum Edit {
    /// Replaces `range` with `text`. Outside a code block or a card each
    /// `'\n'` starts a new block. On a picked image the text starts a new
    /// paragraph after it.
    Insert {
        range: TextRange,
        text: String,
        marks: MarkSet,
        by: InsertBy,
    },
    /// An empty range on a picked image removes the image. A range from the
    /// end of a line onto the image after it picks the image, except that a
    /// selection to the document's end removes a last image, as any range
    /// does that covers it.
    Delete {
        range: TextRange,
        by: DeleteBy,
    },
    /// Enter, replacing `range` first. On a picked image it starts an empty
    /// paragraph after it, or before it when the image is the first block,
    /// so there is always a way to write above an image.
    Break {
        range: TextRange,
    },
    /// Backspace with the caret at offset 0 of `block`. At the start of the
    /// document or of a text box, it only turns a list item or heading into
    /// a paragraph. On a picked image it removes the image. At the start of
    /// a paragraph after an image it picks the image, and an empty
    /// paragraph goes.
    BackspaceAtStart {
        block: BlockId,
    },
    /// Every block the range touches gets `kind`.
    SetKind {
        range: TextRange,
        kind: BlockKind,
    },
    /// Removes `mark` when every non-code byte in range has it, else adds it.
    ToggleMark {
        range: TextRange,
        mark: Mark,
    },
    /// `Tab`, or `Shift+Tab` with `out`: every list line the range touches
    /// moves one level in or out, within 0 to `MAX_DEPTH`. Other lines stay.
    Indent {
        range: TextRange,
        out: bool,
    },
    /// Links the text of `range` to `link`, or takes the links off it with
    /// `None`. Code takes no link.
    SetLink {
        range: TextRange,
        link: Option<LinkTarget>,
    },
    /// Replaces `range` with `text` on one line, linked to `link`: an
    /// address pasted with nothing selected, or typed in the link field.
    InsertLink {
        range: TextRange,
        text: String,
        link: LinkTarget,
    },
    /// Replaces `range` with text copied inside Flumen, which keeps its
    /// marks, links, kinds, and depths.
    PasteFragment {
        range: TextRange,
        fragment: Fragment,
    },
    /// Makes the words in `range`, within one card or paragraph, the
    /// card's next cloze: `{{cN::words}}`, with N one past its highest. A
    /// paragraph becomes a card. The words stay selected.
    MakeCloze {
        range: TextRange,
    },
    ToggleDone {
        block: BlockId,
    },
    /// A callout's chevron, or `Shift+F10` on it: folds its body away or
    /// opens it. A caret in a body that folds goes to the title's end.
    ToggleFold {
        block: BlockId,
    },
    /// Vim's `dd`: removes the blocks from `first` to `last`, both on one
    /// note page, whole, whatever their kind. The caret goes to the start
    /// of the block after them, or the end of the one before at the end.
    RemoveBlocks {
        first: BlockId,
        last: BlockId,
    },
    /// Vim's `p` and `P` after a line yank: each of `lines` becomes a block
    /// of its own, with its kind, depth, and marks, right below `at`, or
    /// above it unless `below`. The caret goes to the first new block.
    PutLines {
        at: BlockId,
        below: bool,
        lines: Fragment,
    },
    /// **Make them cards**: every callout `callout_cards` finds becomes a
    /// flashcard, as one undo step. A question callout keeps its text, and
    /// an answer callout's body joins the paragraph before it as its
    /// answer. Nothing to make is no edit.
    CardsFromCallouts,
    /// A change to the table the caret at `at` is in, at its cell: a move
    /// between cells, or a row or column added or removed.
    Table {
        at: Point,
        op: TableOp,
    },
    /// A pen stroke, with its points relative to `anchor`'s origin. It
    /// paints above every stroke drawn before it.
    AddStroke {
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        points: Vec<[f32; 2]>,
    },
    /// A new text box on a canvas, whose first text is the first character
    /// typed at a pending click, a paste there, or the start of a
    /// composition. `text` must not be empty once cleaned. Later typing
    /// joins its undo step as typing joins typing.
    AddBox {
        origin: [f32; 2],
        text: String,
        kind: BlockKind,
        marks: MarkSet,
        by: InsertBy,
    },
    /// The width a box's handle was dragged to, clamped to
    /// `TextBox::MIN_WIDTH..=TextBox::MAX_WIDTH`. An image box is clamped to
    /// `ImageWidth::MIN..=ImageWidth::MAX`, and the ink on its image scales
    /// with it. `height`, when given, is the least height the box's text
    /// keeps from now, or none to let its text alone set it; an image box
    /// keeps none.
    ResizeBox {
        id: BoxId,
        width: f32,
        height: Option<Option<f32>>,
    },
    /// Return a manually sized text box to content-based sizing.
    FitTextBox {
        id: BoxId,
        width: f32,
    },
    /// Stored image files, as one undo step. On Pages they replace the
    /// range and land as `land_images` says. On a canvas each gets a box of
    /// its own at its origin, above every box, and the new boxes are picked.
    AddImages {
        images: Vec<NewImage>,
        at: ImageAt,
    },
    /// A Pages image's corner dragged to `width`, which the view has kept
    /// within the column and the sheet. Ink on the image scales with it.
    ResizeImage {
        block: BlockId,
        width: f32,
    },
    /// A Pages image moved to another place in the flow: right before
    /// block `before`, or after the last block when it is `None`. The image
    /// keeps its id, so the ink, shapes, and lines on it go with it, and no
    /// other block changes. A move to where it already is, is refused.
    MoveImage {
        block: BlockId,
        before: Option<BlockId>,
    },
    /// A card's colour from the tag palette; `None` clears it.
    SetColor {
        block: BlockId,
        color: Option<TagColor>,
    },
    /// An image's alt text, cleaned; empty clears it.
    SetAlt {
        block: BlockId,
        alt: String,
    },
    /// A new empty paragraph after `after`, the last block of a note page,
    /// so the caret can get below a card, an image, or code that ends it.
    /// The caret goes into it.
    AddEndLine {
        after: BlockId,
    },
    /// Removes `block`, an empty paragraph that ends a note page, once the
    /// caret has left it. It joins the latest step when that step made the
    /// paragraph, so a line made and left empty leaves nothing behind. It
    /// keeps what is selected.
    RemoveEndLine {
        block: BlockId,
    },
    /// The eraser or a lasso's `Delete`.
    RemoveStrokes {
        ids: Vec<StrokeId>,
    },
    /// A lasso move: each stroke gets a new anchor and new points.
    ReplaceStrokes {
        strokes: Vec<StrokePlacement>,
    },
    /// The partial eraser: each cut stroke goes, and its pieces take its
    /// place as new strokes with its anchor, width, colour, and seq.
    CutStrokes {
        cuts: Vec<StrokeCut>,
    },
    /// `Delete` on picked boxes and strokes: removes them all in one step.
    /// Deleting text never deletes ink, so every stroke anchored in a
    /// removed box that isn't picked itself becomes a `Canvas` stroke.
    /// `kept` gives each such stroke, and no other, the origin it resolves
    /// to now, which only the view knows.
    RemoveObjects {
        boxes: Vec<BoxId>,
        strokes: Vec<StrokeId>,
        kept: Vec<StrokeOrigin>,
    },
    /// A drag of picked boxes and strokes, as one transform: everything
    /// picked moves by `by` exactly once. A picked box moves its origin,
    /// and a picked stroke on its text rides along unchanged. A picked
    /// `Canvas` stroke moves its origin. Any other picked stroke is on text
    /// that stays, so the view anchors it again by the pen-lift rule against
    /// the boxes at their new places, and `placed` gives exactly those
    /// strokes their new anchors and points.
    MoveObjects {
        by: [f32; 2],
        boxes: Vec<BoxId>,
        strokes: Vec<StrokeId>,
        placed: Vec<StrokePlacement>,
    },
    /// The caret left a box whose text is empty, so the box goes. Its ink
    /// is pinned as `RemoveObjects` pins it, and `kept` must name every
    /// stroke in it. The removal joins the undo step that emptied the box
    /// while that step is the latest, and is a step of its own otherwise.
    RemoveEmptyBox {
        id: BoxId,
        kept: Vec<StrokeOrigin>,
    },
    /// A line pulled from a side of a box or a shape and let go on empty
    /// canvas, where the menu that opened there made what it joins: a new
    /// box at `origin` holding one empty block of `kind`, a paragraph or a
    /// card, joined to `from` by the arrow a drop on a box draws, entering
    /// the new box by `side`. One undo step, with the caret in the new box.
    /// The new box's id is made inside the step, which `Many` can't name.
    AddJoinedBox {
        from: EndAt,
        origin: [f32; 2],
        kind: BlockKind,
        side: BoxSide,
    },
    /// A new box at `origin` holding `card` alone, `width` wide and with
    /// `height` as its least height, above every other box, and picked.
    /// With `from`, a line pulled from a side of a box or a shape joins it,
    /// entering the new box by the side given, as `AddJoinedBox` joins one.
    /// A note card names a note other than this one; the library gives it
    /// the note's title.
    AddCard {
        card: NewCard,
        origin: [f32; 2],
        width: f32,
        height: Option<f32>,
        from: Option<(EndAt, BoxSide)>,
    },
    /// What the card alone in box `id` shows: another note, or another
    /// address and title. A note card stays a note card and a link card a
    /// link card.
    SetCard {
        id: BoxId,
        card: NewCard,
    },
    /// Joins two different boxes of a canvas, leaving and entering at the
    /// given sides, and picks the new connection.
    AddConnection {
        from: (BoxId, BoxSide),
        to: (BoxId, BoxSide),
    },
    /// Sets a connection's colour, arrowheads, or label.
    ChangeConnection {
        id: ConnectionId,
        change: ConnectionChange,
    },
    RemoveConnection {
        id: ConnectionId,
    },
    /// Gives a box a border in a colour, or takes it away.
    SetBorder {
        id: BoxId,
        border: Option<Tint>,
    },
    /// Changes one setting of the background of each box named.
    SetBoxFill {
        boxes: Vec<BoxId>,
        change: BoxFillChange,
    },
    /// Changes the colour, size, or alignment of the text of each box
    /// named, or its border.
    SetBoxLook {
        boxes: Vec<BoxId>,
        change: BoxLookChange,
    },
    /// A frame's title, cleaned. The title it has already is refused.
    SetFrameTitle {
        id: ShapeId,
        title: String,
    },
    /// The first text of a label for `shape`, which has none: a new box in
    /// the shape's group, which gets one if it has none, over the shape's
    /// top-left corner. Typing joins its step as it joins `AddBox`'s, and the
    /// view centres the label on the shape as it grows.
    AddLabel {
        shape: ShapeId,
        text: String,
        marks: MarkSet,
        by: InsertBy,
    },
    /// A stroke with a look of its own: a highlighter's, or a pen's that
    /// varied with speed. It paints above everything drawn before it.
    AddInk {
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        points: Vec<[f32; 2]>,
        look: StrokeLook,
    },
    /// A shape, which is picked once it is made.
    AddShape(NewShape),
    /// A line or an arrow, which is picked once it is made.
    AddLine(NewLine),
    /// Bends a line through a point, given from the middle of its two ends
    /// in page units, or straightens it back to its style with `None`.
    BendLine {
        id: ConnectionId,
        bend: Option<[f32; 2]>,
    },
    /// Removes shapes and lines. A line on a removed shape goes with it.
    RemoveDrawn {
        shapes: Vec<ShapeId>,
        lines: Vec<ConnectionId>,
    },
    /// Gives each object named a new place, as one step: a move, a resize, a
    /// turn, an align, or a spread. `at` is the pick afterwards.
    PlaceObjects {
        boxes: Vec<BoxPlacement>,
        strokes: Vec<StrokePlacement>,
        shapes: Vec<ShapePlacement>,
        lines: Vec<LinePlacement>,
    },
    /// Changes one setting of the look of everything named that has it.
    SetLook {
        objects: ObjectIds,
        change: LookChange,
    },
    /// Moves what is named one place forward or back in paint order.
    Reorder {
        objects: ObjectIds,
        dir: Reorder,
    },
    /// Puts what is named in one new group.
    GroupObjects {
        objects: ObjectIds,
    },
    /// Takes what is named out of its groups.
    UngroupObjects {
        objects: ObjectIds,
    },
    /// Locks what is named in place, so a drag neither moves it nor picks
    /// it, or unlocks it.
    LockObjects {
        objects: ObjectIds,
        locked: bool,
    },
    /// Adds copies of objects, which are picked once made.
    PasteObjects(Paste),
    /// Several edits as one undo step, each checked against the note as it
    /// is before any of them. `selected` is what is picked afterwards.
    Many {
        edits: Vec<Edit>,
        selected: Selected,
    },
}

/// A shape to add. `at` is the top-left corner of its box before it is
/// turned, from its anchor's origin. A frame goes only on a note space's
/// canvas, and only a frame keeps `title`.
#[derive(Clone, PartialEq, Debug)]
pub struct NewShape {
    pub kind: ShapeKind,
    pub anchor: InkAnchor,
    pub at: [f32; 2],
    pub size: [f32; 2],
    pub angle: f32,
    pub look: Look,
    pub title: String,
}

/// A line or an arrow to add.
#[derive(Clone, PartialEq, Debug)]
pub struct NewLine {
    pub anchor: InkAnchor,
    pub from: End,
    pub to: End,
    pub line: LineStyle,
    pub look: Look,
    /// Where it bends through, from the middle of its ends.
    pub bend: Option<[f32; 2]>,
}

/// Where a moved box goes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BoxPlacement {
    pub id: BoxId,
    pub origin: [f32; 2],
}

/// Where a moved, resized, or turned shape goes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ShapePlacement {
    pub id: ShapeId,
    pub anchor: InkAnchor,
    pub at: [f32; 2],
    pub size: [f32; 2],
    pub angle: f32,
}

/// Where a moved line's ends go.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LinePlacement {
    pub id: ConnectionId,
    pub anchor: InkAnchor,
    pub from: EndAt,
    pub to: EndAt,
    /// Its bend afterwards, which a turn or a resize carries round.
    pub bend: Option<[f32; 2]>,
}

/// The objects a change applies to, by kind.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ObjectIds {
    pub boxes: Vec<BoxId>,
    pub strokes: Vec<StrokeId>,
    pub shapes: Vec<ShapeId>,
    pub lines: Vec<ConnectionId>,
}

/// One setting of the settings panel, or a whole look pasted from another
/// object. Each object takes the settings it has.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LookChange {
    Stroke(InkColor),
    Fill(Fill),
    FillColor(InkColor),
    Width(InkWidth),
    Dash(Dash),
    Rough(Rough),
    Round(bool),
    Opacity(u8),
    /// Which way a solid fill's gradient runs, or none for one colour.
    Gradient(Option<GradientDir>),
    /// The gradient's second colour. A fill of one colour runs down into it.
    GradientTo(InkColor),
    Heads {
        from: Head,
        to: Head,
    },
    Line(LineStyle),
    All(Look),
}

/// Where a paint-order move takes what is picked, among the boxes and the
/// drawings of the note alike.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reorder {
    /// One place up.
    Forward,
    /// One place down.
    Backward,
    /// Above everything.
    ToFront,
    /// Under everything.
    ToBack,
    /// Just above one other thing, as a step forward past what the pick
    /// overlaps goes.
    Above(LayerItem),
    /// Just under one other thing.
    Below(LayerItem),
}

/// One box or drawing of a note, by its id, as a paint-order move names it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LayerItem {
    Box(BoxId),
    Stroke(StrokeId),
    Shape(ShapeId),
    Line(ConnectionId),
}

impl LayerItem {
    pub(crate) fn layered(self) -> Layered {
        match self {
            LayerItem::Box(id) => Layered::Box(id),
            LayerItem::Stroke(id) => Layered::Drawn(Held::Stroke(id)),
            LayerItem::Shape(id) => Layered::Drawn(Held::Shape(id)),
            LayerItem::Line(id) => Layered::Drawn(Held::Line(id)),
        }
    }
}

/// Copies to add. Objects that shared a group share a new one, by the number
/// in `group`. A line's end on a box or a shape in the copy lands on the copy
/// of it, so `source` names the object each copy was made from. An end on
/// anything else must be free already.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Paste {
    pub boxes: Vec<PastedBox>,
    pub strokes: Vec<PastedStroke>,
    pub shapes: Vec<PastedShape>,
    pub lines: Vec<PastedLine>,
}

/// A copy of a box of this note, with its text. Each copy's `order` is
/// where what it copies sat in the paint order, so the copies stack among
/// themselves as their sources did, above everything else.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PastedBox {
    pub source: BoxId,
    pub origin: [f32; 2],
    pub group: Option<u32>,
    pub order: u64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PastedStroke {
    pub anchor: InkAnchor,
    pub width: InkWidth,
    pub color: InkColor,
    pub points: Vec<[f32; 2]>,
    pub look: StrokeLook,
    pub group: Option<u32>,
    pub order: u64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PastedShape {
    pub source: ShapeId,
    pub shape: NewShape,
    pub group: Option<u32>,
    pub order: u64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PastedLine {
    pub line: NewLine,
    pub group: Option<u32>,
    pub order: u64,
}

/// What a new card shows: a note, by id and the title it has now, or a web
/// address under a title. A blank link title shows the address.
#[derive(Clone, PartialEq, Debug)]
pub enum NewCard {
    Note { target: SpaceId, title: String },
    Link { title: String, url: WebUrl },
}

impl NewCard {
    /// The card as a block's copy, which began at `now`.
    pub(crate) fn copied(&self, now: Timestamp) -> crate::document::Copied {
        match self {
            NewCard::Note { target, title } => {
                crate::document::Copied::note_card(*target, title, now)
            }
            NewCard::Link { title, url } => crate::document::Copied::link_card(title, url, now),
        }
    }

    /// The same card, with a note card's title as `title` gives it.
    pub(crate) fn titled(self, title: impl FnOnce(SpaceId) -> Option<String>) -> Option<NewCard> {
        match self {
            NewCard::Note { target, .. } => Some(NewCard::Note {
                target,
                title: title(target)?,
            }),
            link => Some(link),
        }
    }
}

/// An image file already stored, and the width it shows at: its own on
/// Pages, its box's on a canvas.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NewImage {
    pub image: Image,
    pub width: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ImageAt {
    /// Pages: the range the images replace.
    Text(TextRange),
    /// A canvas: the top-left corner of each image's box, one per image.
    Canvas(Vec<[f32; 2]>),
}

/// Where a stroke's anchor resolves on the canvas, in canvas units.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct StrokeOrigin {
    pub id: StrokeId,
    pub origin: [f32; 2],
}

/// What is left of a stroke the eraser passed over, each piece with its
/// points relative to the stroke's anchor's origin. No pieces erases it
/// whole.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokeCut {
    pub id: StrokeId,
    pub pieces: Vec<Vec<[f32; 2]>>,
}

/// Where a moved stroke now sits, in the form `Edit::AddStroke` takes.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokePlacement {
    pub id: StrokeId,
    pub anchor: InkAnchor,
    pub points: Vec<[f32; 2]>,
}

/// Text copied inside Flumen as its lines, each with its kind, its depth,
/// and its marks and links, so a paste inside Flumen keeps them. It holds
/// only one-line kinds: a copy that touches code, a card, or an image has
/// none.
#[derive(Clone, PartialEq, Debug)]
pub struct Fragment {
    lines: Vec<FragmentLine>,
    /// The copy began at the start of its first line, so that line's kind
    /// is part of it.
    starts_line: bool,
}

#[derive(Clone, PartialEq, Debug)]
struct FragmentLine {
    kind: BlockKind,
    depth: u8,
    text: String,
    marks: Marks,
    /// A callout's body line, which joins the line before it again once
    /// pasted.
    joins: bool,
}

impl Fragment {
    /// The fragment with only plain text ([`crate::plain`]); marks and links
    /// keep to the words they were on.
    fn into_plain(mut self) -> Fragment {
        for line in &mut self.lines {
            for span in crate::plain::unplain_spans(&line.text).into_iter().rev() {
                line.marks.remove(span.start as u32..span.end as u32);
                line.text.replace_range(span, "");
            }
        }
        self
    }

    /// The lines of `range`, or `None` when it is empty or touches a code
    /// block, a card, or an image. A callout's lines come one by one. A
    /// table the range runs into or out of comes as one line of the rows it
    /// touches, whole; a range inside one table is no fragment, as its
    /// cells copy as plain text.
    pub fn of(doc: &Document, range: TextRange) -> Option<Fragment> {
        let (start, end) = (range.start(), range.end());
        if start == end {
            return None;
        }
        let (first, last) = (doc.index_of(start.block)?, doc.index_of(end.block)?);
        let mut lines = vec![];
        let mut starts_line = start.offset == 0;
        for ix in first..=last {
            let block = doc.get(ix)?;
            let callout = block.kind().is_callout();
            let table = block.kind().is_table() && first != last;
            if table {
                let text = block.text();
                // Ending at a table's start or starting at its end takes
                // none of it.
                if (ix == last && end.offset == 0) || (ix == first && start.offset >= block.len()) {
                    starts_line |= ix == first;
                    continue;
                }
                let cells = crate::table_cells(text);
                let row = |offset: u32| crate::cell_at(text, offset).0;
                let top = if ix == first { row(start.offset) } else { 0 };
                let bottom = if ix == last {
                    row(end.offset)
                } else {
                    cells.len() - 1
                };
                let from = cells[top][0].start;
                let to = cells[bottom][cells[bottom].len() - 1].end;
                starts_line |= ix == first;
                lines.push(FragmentLine {
                    kind: block.kind(),
                    depth: 0,
                    text: text[from as usize..to as usize].to_owned(),
                    marks: block.marks().slice(from..to),
                    joins: false,
                });
                continue;
            }
            if (block.kind().is_multiline() && !callout) || block.kind().is_lone() {
                return None;
            }
            let from = if ix == first { start.offset } else { 0 };
            let to = if ix == last { end.offset } else { block.len() };
            let mut marks = block.marks().clone();
            let mut tail = marks.split_off(from);
            tail.split_off(to - from);
            let text = &block.text()[from as usize..to as usize];
            for (n, line) in text.split('\n').enumerate() {
                let len = line.len() as u32;
                let mut rest = tail.split_off(len.min(tail.len()));
                let next = match rest.len() > 0 {
                    true => rest.split_off(1),
                    false => rest,
                };
                lines.push(FragmentLine {
                    kind: block.kind(),
                    depth: block.depth(),
                    text: line.to_owned(),
                    marks: std::mem::replace(&mut tail, next),
                    joins: n > 0,
                });
            }
        }
        if lines.is_empty() {
            return None;
        }
        Some(Fragment { lines, starts_line })
    }

    /// Plain paragraphs, one per line of `text`, with no marks, as text
    /// from another app pastes.
    pub fn plain(text: &str) -> Fragment {
        let lines = clean(text)
            .split('\n')
            .map(|line| FragmentLine {
                kind: BlockKind::Paragraph,
                depth: 0,
                text: line.to_owned(),
                marks: Marks::default(),
                joins: false,
            })
            .collect();
        Fragment {
            lines,
            starts_line: true,
        }
    }

    /// One empty line of `kind` at `depth`, as Vim's `o` and `O` open.
    pub fn blank(kind: BlockKind, depth: u8) -> Fragment {
        Fragment {
            lines: vec![FragmentLine {
                kind,
                depth,
                text: String::new(),
                marks: Marks::default(),
                joins: false,
            }],
            starts_line: true,
        }
    }

    /// Its text, lines joined by `'\n'`, as a plain copy holds it, with a
    /// table written as a Markdown table, so another app keeps it one.
    pub fn text(&self) -> String {
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|line| match line.kind.table() {
                Some(table) => crate::export::table_markdown(table, &line.text, &line.marks),
                None => line.text.clone(),
            })
            .collect();
        lines.join("\n")
    }

    /// Its lines' own text joined by `'\n'`, a table's with its tabs.
    fn raw_text(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|line| line.text.as_str()).collect();
        lines.join("\n")
    }

    /// Whether it holds anything a plain copy loses: a mark, a link, a
    /// depth, or a line of a kind of its own.
    pub fn is_rich(&self) -> bool {
        self.lines.iter().enumerate().any(|(n, line)| {
            line.depth > 0
                || line.marks.runs().any(|(_, set)| !set.is_empty())
                || !line.marks.links().is_empty()
                || ((n > 0 || self.starts_line) && line.kind != BlockKind::Paragraph)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InsertBy {
    Typing,
    /// Starts an IME composition.
    Composition,
    /// Replaces the composition in progress: the next reading, a conversion,
    /// or a cancel. It joins the composition's undo step however long the
    /// person took to pick a candidate.
    CompositionUpdate,
    /// Ends the composition with its result, as `CompositionUpdate` does:
    /// what lands for good, so the one a note Connect copies takes plain.
    CompositionEnd,
    Paste,
    /// Text a command writes in place of other text, as Vim's case
    /// changes, Replace, and repeats do: one undo step, as a paste is, but
    /// it is never read as a table or spread over a table's cells. In a
    /// cell its tabs and line breaks become spaces, so every cell stays.
    Rewrite,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeleteBy {
    Char,
    Word,
    /// Delete or cut of what is selected. A select-all's empties the page.
    Selection,
    /// A command's delete of a range, as Vim's operators, change, put, and
    /// substitute make: as `Selection`, but never the whole page's rule, so
    /// a lone table it covers keeps its cells.
    Command,
}

impl Edit {
    /// The edit with only plain text ([`crate::plain`]) in what it types,
    /// pastes, or names: what the user's typing into a note Connect copies
    /// into AI apps lands as. Marks and links keep to the words they were
    /// on.
    pub fn into_plain(self) -> Edit {
        fn plain(text: String) -> String {
            match crate::plain::first_unplain(&text) {
                Some(_) => crate::plain::plain_only(&text),
                None => text,
            }
        }
        let card = |card: NewCard| match card {
            NewCard::Note { target, title } => NewCard::Note {
                target,
                title: plain(title),
            },
            NewCard::Link { title, url } => NewCard::Link {
                title: plain(title),
                url,
            },
        };
        let shape = |shape: NewShape| NewShape {
            title: plain(shape.title),
            ..shape
        };
        // A composition in progress lands as the IME gave it, so the range
        // the editor marks is the text it placed; its end is made plain.
        let typed = |text: String, by: InsertBy| match by {
            InsertBy::Composition | InsertBy::CompositionUpdate => text,
            InsertBy::Typing | InsertBy::CompositionEnd | InsertBy::Paste | InsertBy::Rewrite => {
                plain(text)
            }
        };
        // Every edit that carries text a user gave is named here, so a new
        // one can't slip by: no arm takes the rest.
        match self {
            Edit::Insert {
                range,
                text,
                marks,
                by,
            } => Edit::Insert {
                range,
                text: typed(text, by),
                marks,
                by,
            },
            Edit::InsertLink { range, text, link } => Edit::InsertLink {
                range,
                text: plain(text),
                link,
            },
            Edit::PasteFragment { range, fragment } => Edit::PasteFragment {
                range,
                fragment: fragment.into_plain(),
            },
            Edit::PutLines { at, below, lines } => Edit::PutLines {
                at,
                below,
                lines: lines.into_plain(),
            },
            Edit::Many { edits, selected } => Edit::Many {
                edits: edits.into_iter().map(Edit::into_plain).collect(),
                selected,
            },
            Edit::AddCard {
                card: new,
                origin,
                width,
                height,
                from,
            } => Edit::AddCard {
                card: card(new),
                origin,
                width,
                height,
                from,
            },
            Edit::SetCard { id, card: new } => Edit::SetCard {
                id,
                card: card(new),
            },
            Edit::ChangeConnection {
                id,
                change: ConnectionChange::Label(label),
            } => Edit::ChangeConnection {
                id,
                change: ConnectionChange::Label(plain(label)),
            },
            Edit::AddShape(new) => Edit::AddShape(shape(new)),
            Edit::PasteObjects(mut paste) => {
                for pasted in &mut paste.shapes {
                    pasted.shape.title = plain(std::mem::take(&mut pasted.shape.title));
                }
                Edit::PasteObjects(paste)
            }
            Edit::AddBox {
                origin,
                text,
                kind,
                marks,
                by,
            } => Edit::AddBox {
                origin,
                text: typed(text, by),
                kind,
                marks,
                by,
            },
            Edit::AddLabel {
                shape,
                text,
                marks,
                by,
            } => Edit::AddLabel {
                shape,
                text: typed(text, by),
                marks,
                by,
            },
            Edit::SetAlt { block, alt } => Edit::SetAlt {
                block,
                alt: plain(alt),
            },
            Edit::SetFrameTitle { id, title } => Edit::SetFrameTitle {
                id,
                title: plain(title),
            },
            // Edits that carry no new text: they move, mark, shape, or take
            // away what the note holds, or copy what it holds already.
            edit @ (Edit::Delete { .. }
            | Edit::Break { .. }
            | Edit::BackspaceAtStart { .. }
            | Edit::SetKind { .. }
            | Edit::ToggleMark { .. }
            | Edit::Indent { .. }
            | Edit::SetLink { .. }
            | Edit::MakeCloze { .. }
            | Edit::ToggleDone { .. }
            | Edit::ToggleFold { .. }
            | Edit::RemoveBlocks { .. }
            | Edit::CardsFromCallouts
            | Edit::Table { .. }
            | Edit::AddStroke { .. }
            | Edit::ResizeBox { .. }
            | Edit::FitTextBox { .. }
            | Edit::AddImages { .. }
            | Edit::ResizeImage { .. }
            | Edit::MoveImage { .. }
            | Edit::SetColor { .. }
            | Edit::AddEndLine { .. }
            | Edit::RemoveEndLine { .. }
            | Edit::RemoveStrokes { .. }
            | Edit::ReplaceStrokes { .. }
            | Edit::CutStrokes { .. }
            | Edit::RemoveObjects { .. }
            | Edit::MoveObjects { .. }
            | Edit::RemoveEmptyBox { .. }
            | Edit::AddJoinedBox { .. }
            | Edit::AddConnection { .. }
            | Edit::ChangeConnection {
                change: ConnectionChange::Tint(_) | ConnectionChange::Heads { .. },
                ..
            }
            | Edit::RemoveConnection { .. }
            | Edit::SetBorder { .. }
            | Edit::SetBoxFill { .. }
            | Edit::SetBoxLook { .. }
            | Edit::AddInk { .. }
            | Edit::AddLine(_)
            | Edit::BendLine { .. }
            | Edit::RemoveDrawn { .. }
            | Edit::PlaceObjects { .. }
            | Edit::SetLook { .. }
            | Edit::Reorder { .. }
            | Edit::GroupObjects { .. }
            | Edit::UngroupObjects { .. }
            | Edit::LockObjects { .. }) => edit,
        }
    }

    /// How many UTF-16 units `text` takes in `Document::to_utf16` once an
    /// `Insert` places it, so the text begins that far before the caret the
    /// edit returns. A `'\n'` is one unit whether it starts a block or stays
    /// in a code block, and the characters `Insert` drops take none.
    pub fn placed_utf16_len(text: &str) -> usize {
        clean(text).encode_utf16().count()
    }

    /// Re-checks every position against `doc`, and every stroke's points.
    /// `None` when a position or stroke is gone, a range crosses a text
    /// box's edge or is in an image's box, the points are empty or not
    /// finite, or an anchor doesn't fit the layout.
    pub(crate) fn validated(self, doc: &Document) -> Option<Edit> {
        // A note card or a link card is only ever in a box of its own.
        let in_image_box = |id: BlockId| {
            doc.block(id).is_some_and(|b| {
                b.kind().is_embed()
                    || matches!(
                        b.kind(),
                        BlockKind::Image {
                            fit: ImageFit::Box,
                            ..
                        }
                    )
            })
        };
        let range = |r: TextRange| {
            let r = doc.range(r.start(), r.end())?;
            let textbox = |p: Point| doc.block(p.block).map(|b| b.textbox());
            (textbox(r.start()) == textbox(r.end()) && !in_image_box(r.start().block)).then_some(r)
        };
        let block = |id: BlockId| doc.block(id).map(|_| id);
        let stroke = |id: StrokeId| doc.stroke(id).map(|_| id);
        let textbox = |id: BoxId| doc.textbox(id).map(|_| id);
        let points = |points: Vec<[f32; 2]>| check_points(&points).ok().map(|()| points);
        let finite = |v: &[f32]| v.iter().all(|v| v.is_finite());
        let shape_box = |anchor: InkAnchor, at: [f32; 2], size: [f32; 2], angle: f32| {
            let anchor = doc.clamp_drawn_anchor(anchor)?;
            check_box(anchor, at, size, angle).ok().map(|()| anchor)
        };
        let end_at = |at: EndAt| match at {
            EndAt::Box { textbox, .. } => doc.textbox(textbox).map(|_| at),
            EndAt::Shape { shape, .. } => doc.shape(shape).map(|_| at),
            EndAt::Free { at: spot } => within_reach(&spot).then_some(at),
        };
        let new_shape = |new: NewShape| {
            let anchor = shape_box(new.anchor, new.at, new.size, new.angle)?;
            let framed = !new.kind.is_frame()
                || (doc.layout() == Layout::Canvas && matches!(anchor, InkAnchor::Canvas { .. }));
            framed.then_some(NewShape { anchor, ..new })
        };
        let bend_ok = |bend: Option<[f32; 2]>| bend.is_none_or(|bend| within_reach(&bend));
        let new_line = |new: NewLine| {
            let anchor = doc.clamp_drawn_anchor(new.anchor)?;
            end_at(new.from.at)?;
            end_at(new.to.at)?;
            bend_ok(new.bend).then_some(NewLine { anchor, ..new })
        };
        let known = |objects: &ObjectIds| {
            objects.boxes.iter().all(|id| doc.textbox(*id).is_some())
                && objects.strokes.iter().all(|id| doc.stroke(*id).is_some())
                && objects.shapes.iter().all(|id| doc.shape(*id).is_some())
                && objects.lines.iter().all(|id| doc.connection(*id).is_some())
        };
        Some(match self {
            Edit::AddInk {
                anchor,
                width,
                color,
                points: p,
                look,
            } => Edit::AddInk {
                anchor: doc.clamp_anchor(anchor)?,
                width,
                color,
                points: points(p)?,
                look,
            },
            Edit::AddShape(new) => Edit::AddShape(new_shape(new)?),
            Edit::AddLine(new) => Edit::AddLine(new_line(new)?),
            Edit::BendLine { id, bend } => {
                doc.connection(id)?;
                bend_ok(bend).then_some(Edit::BendLine { id, bend })?
            }
            Edit::RemoveDrawn { shapes, lines } => {
                let shapes = shapes.into_iter().filter(|id| doc.shape(*id).is_some());
                let lines = lines.into_iter().filter(|id| doc.connection(*id).is_some());
                Edit::RemoveDrawn {
                    shapes: shapes.collect(),
                    lines: lines.collect(),
                }
            }
            Edit::PlaceObjects {
                boxes,
                strokes,
                shapes,
                lines,
            } => Edit::PlaceObjects {
                boxes: boxes
                    .into_iter()
                    .map(|p| {
                        Some(BoxPlacement {
                            id: textbox(p.id)?,
                            origin: finite(&p.origin).then_some(p.origin)?,
                        })
                    })
                    .collect::<Option<_>>()?,
                strokes: strokes
                    .into_iter()
                    .map(|p| {
                        Some(StrokePlacement {
                            id: stroke(p.id)?,
                            anchor: doc.clamp_anchor(p.anchor)?,
                            points: points(p.points)?,
                        })
                    })
                    .collect::<Option<_>>()?,
                shapes: shapes
                    .into_iter()
                    .map(|p| {
                        doc.shape(p.id)?;
                        let anchor = shape_box(p.anchor, p.at, p.size, p.angle)?;
                        Some(ShapePlacement { anchor, ..p })
                    })
                    .collect::<Option<_>>()?,
                lines: lines
                    .into_iter()
                    .map(|p| {
                        doc.connection(p.id)?;
                        Some(LinePlacement {
                            id: p.id,
                            anchor: doc.clamp_drawn_anchor(p.anchor)?,
                            from: end_at(p.from)?,
                            to: end_at(p.to)?,
                            bend: bend_ok(p.bend).then_some(p.bend)?,
                        })
                    })
                    .collect::<Option<_>>()?,
            },
            Edit::SetLook { objects, change } => {
                known(&objects).then_some(Edit::SetLook { objects, change })?
            }
            Edit::Reorder { objects, dir } => {
                let target = match dir {
                    Reorder::Above(item) | Reorder::Below(item) => Some(item),
                    _ => None,
                };
                let target_known = target.is_none_or(|item| match item {
                    LayerItem::Box(id) => doc.textbox(id).is_some(),
                    LayerItem::Stroke(id) => doc.stroke(id).is_some(),
                    LayerItem::Shape(id) => doc.shape(id).is_some(),
                    LayerItem::Line(id) => doc.connection(id).is_some(),
                });
                (known(&objects) && target_known).then_some(Edit::Reorder { objects, dir })?
            }
            Edit::GroupObjects { objects } => {
                known(&objects).then_some(Edit::GroupObjects { objects })?
            }
            Edit::UngroupObjects { objects } => {
                known(&objects).then_some(Edit::UngroupObjects { objects })?
            }
            Edit::LockObjects { objects, locked } => {
                known(&objects).then_some(Edit::LockObjects { objects, locked })?
            }
            Edit::PasteObjects(paste) => {
                let shapes: Vec<PastedShape> = paste
                    .shapes
                    .into_iter()
                    .map(|p| {
                        Some(PastedShape {
                            shape: new_shape(p.shape)?,
                            ..p
                        })
                    })
                    .collect::<Option<_>>()?;
                let sources: HashSet<ShapeId> = shapes.iter().map(|p| p.source).collect();
                let boxes: HashSet<BoxId> = paste.boxes.iter().map(|p| p.source).collect();
                // An end may name only what the copy holds, or be free.
                let lands = |at: EndAt| match at {
                    EndAt::Box { textbox, .. } => boxes.contains(&textbox),
                    EndAt::Shape { shape, .. } => sources.contains(&shape),
                    EndAt::Free { at } => within_reach(&at),
                };
                let lines: Vec<PastedLine> = paste
                    .lines
                    .into_iter()
                    .map(|p| {
                        let anchor = doc.clamp_drawn_anchor(p.line.anchor)?;
                        let fits =
                            lands(p.line.from.at) && lands(p.line.to.at) && bend_ok(p.line.bend);
                        fits.then_some(PastedLine {
                            line: NewLine { anchor, ..p.line },
                            group: p.group,
                            order: p.order,
                        })
                    })
                    .collect::<Option<_>>()?;
                let strokes: Vec<PastedStroke> = paste
                    .strokes
                    .into_iter()
                    .map(|p| {
                        Some(PastedStroke {
                            anchor: doc.clamp_anchor(p.anchor)?,
                            points: points(p.points)?,
                            ..p
                        })
                    })
                    .collect::<Option<_>>()?;
                let copies: Vec<PastedBox> = paste
                    .boxes
                    .into_iter()
                    .map(|p| {
                        textbox(p.source)?;
                        finite(&p.origin).then_some(p)
                    })
                    .collect::<Option<_>>()?;
                Edit::PasteObjects(Paste {
                    boxes: copies,
                    strokes,
                    shapes,
                    lines,
                })
            }
            Edit::Many { edits, selected } => Edit::Many {
                edits: edits
                    .into_iter()
                    .map(|edit| edit.validated(doc))
                    .collect::<Option<_>>()?,
                selected,
            },
            Edit::Insert {
                range: r,
                text,
                marks,
                by,
            } => Edit::Insert {
                range: range(r)?,
                text,
                marks,
                by,
            },
            Edit::Delete { range: r, by } => Edit::Delete {
                range: range(r)?,
                by,
            },
            Edit::Break { range: r } => Edit::Break { range: range(r)? },
            Edit::BackspaceAtStart { block: b } => Edit::BackspaceAtStart {
                block: block(b).filter(|b| !in_image_box(*b))?,
            },
            Edit::SetKind { range: r, kind } => Edit::SetKind {
                range: range(r)?,
                kind: (!kind.is_atom()).then_some(kind)?,
            },
            Edit::ToggleMark { range: r, mark } => Edit::ToggleMark {
                range: range(r)?,
                mark,
            },
            Edit::Indent { range: r, out } => Edit::Indent {
                range: range(r)?,
                out,
            },
            Edit::SetLink { range: r, link } => Edit::SetLink {
                range: range(r)?,
                link,
            },
            Edit::InsertLink {
                range: r,
                text,
                link,
            } => {
                let text = clean(&text).replace(['\n', '\t'], " ");
                (!text.is_empty()).then_some(())?;
                Edit::InsertLink {
                    range: range(r)?,
                    text,
                    link,
                }
            }
            Edit::PasteFragment { range: r, fragment } => Edit::PasteFragment {
                range: range(r)?,
                fragment,
            },
            Edit::MakeCloze { range: r } => {
                let r = range(r)?;
                let (start, end) = (r.start(), r.end());
                let kind = doc.block(start.block)?.kind();
                let fits = start.block == end.block
                    && start.offset < end.offset
                    && matches!(kind, BlockKind::Card | BlockKind::Paragraph);
                fits.then_some(Edit::MakeCloze { range: r })?
            }
            Edit::ToggleDone { block: b } => Edit::ToggleDone { block: block(b)? },
            Edit::CardsFromCallouts => {
                (!crate::callout_cards_of(doc).is_empty()).then_some(Edit::CardsFromCallouts)?
            }
            Edit::Table { at, op } => {
                let block = doc.block(at.block)?;
                (block.kind().is_table() && at.offset <= block.len())
                    .then_some(Edit::Table { at, op })?
            }
            Edit::ToggleFold { block: b } => Edit::ToggleFold {
                block: block(b).filter(|b| doc.block(*b).is_some_and(|b| b.kind().is_callout()))?,
            },
            // Lines are a note page's: a box on a canvas holds no line of
            // its own.
            Edit::RemoveBlocks { first, last } => {
                let on_page = |id: BlockId| doc.block(id).is_some_and(|b| b.textbox().is_none());
                let (a, b) = (doc.index_of(first)?, doc.index_of(last)?);
                (on_page(first) && on_page(last) && a <= b)
                    .then_some(Edit::RemoveBlocks { first, last })?
            }
            Edit::PutLines { at, below, lines } => {
                let on_page = doc.block(at).is_some_and(|b| b.textbox().is_none());
                (on_page && !lines.lines.is_empty()).then_some(Edit::PutLines {
                    at,
                    below,
                    lines,
                })?
            }
            Edit::AddStroke {
                anchor,
                width,
                color,
                points: p,
            } => Edit::AddStroke {
                anchor: doc.clamp_anchor(anchor)?,
                width,
                color,
                points: points(p)?,
            },
            Edit::AddBox {
                origin,
                text,
                kind,
                marks,
                by,
            } => {
                // A card or code box starts empty at a click, as the
                // toolbar's Card and Code place them.
                let starts_empty = matches!(
                    kind,
                    BlockKind::Card | BlockKind::Code(_) | BlockKind::Table(_)
                );
                let fits = doc.layout().is_free()
                    && finite(&origin)
                    && !kind.is_atom()
                    && !matches!(by, InsertBy::CompositionUpdate | InsertBy::CompositionEnd)
                    && (starts_empty || !clean(&text).is_empty());
                fits.then_some(Edit::AddBox {
                    origin,
                    text,
                    kind,
                    marks,
                    by,
                })?
            }
            Edit::AddJoinedBox {
                from,
                origin,
                kind,
                side,
            } => {
                let joins = match from {
                    EndAt::Box { textbox: id, .. } => textbox(id).is_some(),
                    EndAt::Shape { shape, .. } => {
                        doc.shape(shape).is_some_and(|s| !s.kind().is_frame())
                    }
                    EndAt::Free { .. } => false,
                };
                let fits = joins
                    && doc.layout() == Layout::Canvas
                    && finite(&origin)
                    && matches!(kind, BlockKind::Paragraph | BlockKind::Card);
                fits.then_some(Edit::AddJoinedBox {
                    from,
                    origin,
                    kind,
                    side,
                })?
            }
            Edit::AddCard {
                card,
                origin,
                width,
                height,
                from,
            } => {
                let joins = |from: &(EndAt, BoxSide)| match from.0 {
                    EndAt::Box { textbox: id, .. } => textbox(id).is_some(),
                    EndAt::Shape { shape, .. } => {
                        doc.shape(shape).is_some_and(|s| !s.kind().is_frame())
                    }
                    EndAt::Free { .. } => false,
                };
                let other = match &card {
                    NewCard::Note { target, .. } => *target != doc.space(),
                    NewCard::Link { .. } => true,
                };
                let fits = doc.layout() == Layout::Canvas
                    && other
                    && finite(&origin)
                    && finite(&[width])
                    && height.is_none_or(|h| h.is_finite() && h > 0.)
                    && from.as_ref().is_none_or(joins);
                fits.then_some(Edit::AddCard {
                    card,
                    origin,
                    width,
                    height,
                    from,
                })?
            }
            Edit::SetCard { id, card } => {
                let run = doc.box_blocks(textbox(id)?)?;
                let kind = doc.get(run.start)?.kind();
                let fits = run.len() == 1
                    && match &card {
                        NewCard::Note { target, .. } => {
                            matches!(kind, BlockKind::NoteCard { .. }) && *target != doc.space()
                        }
                        NewCard::Link { .. } => kind == BlockKind::LinkCard,
                    };
                fits.then_some(Edit::SetCard { id, card })?
            }
            Edit::AddConnection { from, to } => {
                textbox(from.0)?;
                textbox(to.0)?;
                let fits = doc.layout().is_free() && from.0 != to.0;
                fits.then_some(Edit::AddConnection { from, to })?
            }
            Edit::ChangeConnection { id, change } => {
                doc.connection(id)?;
                Edit::ChangeConnection { id, change }
            }
            Edit::RemoveConnection { id } => {
                doc.connection(id)?;
                Edit::RemoveConnection { id }
            }
            Edit::SetBorder { id, border } => Edit::SetBorder {
                id: textbox(id)?,
                border,
            },
            Edit::SetBoxFill { boxes, change } => Edit::SetBoxFill {
                boxes: boxes.into_iter().map(textbox).collect::<Option<_>>()?,
                change,
            },
            Edit::SetBoxLook { boxes, change } => {
                let boxes: Vec<BoxId> = boxes.into_iter().map(textbox).collect::<Option<_>>()?;
                (!boxes.is_empty()).then_some(Edit::SetBoxLook { boxes, change })?
            }
            Edit::SetFrameTitle { id, title } => {
                let frame = doc.shape(id).filter(|shape| shape.kind().is_frame())?;
                (frame.title() != clean_frame_title(&title))
                    .then_some(Edit::SetFrameTitle { id, title })?
            }
            Edit::AddLabel {
                shape,
                text,
                marks,
                by,
            } => {
                let on = doc.shape(shape)?;
                let fits = doc.layout() == Layout::Canvas
                    && !on.kind().is_frame()
                    && matches!(on.anchor(), InkAnchor::Canvas { .. })
                    && crate::library::shape_label(doc, shape).is_none()
                    && !matches!(by, InsertBy::CompositionUpdate | InsertBy::CompositionEnd)
                    && !clean(&text).is_empty();
                fits.then_some(Edit::AddLabel {
                    shape,
                    text,
                    marks,
                    by,
                })?
            }
            Edit::FitTextBox { id, width } => Edit::FitTextBox {
                id: textbox(id)?,
                width: finite(&[width]).then_some(width)?,
            },
            Edit::ResizeBox { id, width, height } => Edit::ResizeBox {
                id: textbox(id)?,
                width: finite(&[width]).then_some(width)?,
                height: match height {
                    Some(Some(h)) if !(h.is_finite() && h > 0.) => return None,
                    height => height,
                },
            },
            Edit::AddImages { images, at } => {
                let at = match (doc.layout(), at) {
                    (Layout::Pages, ImageAt::Text(r)) => ImageAt::Text(range(r)?),
                    (Layout::Canvas, ImageAt::Canvas(origins))
                        if origins.len() == images.len() && origins.iter().all(|o| finite(o)) =>
                    {
                        ImageAt::Canvas(origins)
                    }
                    _ => return None,
                };
                let fits = !images.is_empty() && images.iter().all(|new| new.width.is_finite());
                fits.then_some(Edit::AddImages { images, at })?
            }
            Edit::ResizeImage { block: b, width } => {
                let own = doc.block(b).is_some_and(|b| {
                    matches!(
                        b.kind(),
                        BlockKind::Image {
                            fit: ImageFit::Own(_),
                            ..
                        }
                    )
                });
                (own && width.is_finite()).then_some(Edit::ResizeImage { block: b, width })?
            }
            Edit::SetColor { block: b, color } => {
                let fits = doc
                    .block(b)
                    .is_some_and(|b| b.kind() == BlockKind::Card && b.color() != color);
                fits.then_some(Edit::SetColor { block: b, color })?
            }
            Edit::SetAlt { block: b, alt } => {
                let image = doc.block(b).is_some_and(|b| b.kind().is_image());
                let changes = doc
                    .block(b)
                    .is_some_and(|b| b.alt() != crate::clean_alt(&alt));
                (image && changes).then_some(Edit::SetAlt { block: b, alt })?
            }
            Edit::AddEndLine { after } => {
                let ix = doc.index_of(after)?;
                let last = ix + 1 == doc.iter().len();
                let fits = doc.layout() == Layout::Pages
                    && last
                    && doc.get(ix).is_some_and(|b| b.textbox().is_none());
                fits.then_some(Edit::AddEndLine { after })?
            }
            Edit::RemoveEndLine { block: b } => {
                let ix = doc.index_of(b)?;
                let line = doc.get(ix)?;
                let fits = doc.layout() == Layout::Pages
                    && ix > 0
                    && ix + 1 == doc.iter().len()
                    && line.kind() == BlockKind::Paragraph
                    && line.is_blank()
                    && doc.ink_rev_in(b).is_none();
                fits.then_some(Edit::RemoveEndLine { block: b })?
            }
            Edit::MoveImage { block: b, before } => {
                let from = doc.index_of(b)?;
                let image = doc.get(from)?;
                let own = matches!(
                    image.kind(),
                    BlockKind::Image {
                        fit: ImageFit::Own(_),
                        ..
                    }
                );
                let to = match before {
                    Some(before) => doc.index_of(before)?,
                    None => doc.iter().len(),
                };
                let flows = doc.layout() == Layout::Pages
                    && image.textbox().is_none()
                    && before.is_none_or(|before| {
                        doc.block(before).is_some_and(|b| b.textbox().is_none())
                    });
                (own && flows && to != from && to != from + 1)
                    .then_some(Edit::MoveImage { block: b, before })?
            }
            Edit::RemoveObjects {
                boxes,
                strokes,
                kept,
            } => {
                let boxes: Vec<BoxId> = boxes.into_iter().map(textbox).collect::<Option<_>>()?;
                let strokes: Vec<StrokeId> =
                    strokes.into_iter().map(stroke).collect::<Option<_>>()?;
                let picked: BTreeSet<StrokeId> = strokes.iter().copied().collect();
                let survivors = boxes
                    .iter()
                    .flat_map(|id| doc.strokes_in_box(*id))
                    .map(Stroke::id)
                    .filter(|id| !picked.contains(id))
                    .collect();
                let named: BTreeSet<StrokeId> = kept.iter().map(|k| k.id).collect();
                let exact = named.len() == kept.len()
                    && named == survivors
                    && kept.iter().all(|k| finite(&k.origin));
                exact.then_some(Edit::RemoveObjects {
                    boxes,
                    strokes,
                    kept,
                })?
            }
            Edit::RemoveEmptyBox { id, kept } => {
                let empty = doc.box_blocks(id)?.all(|ix| {
                    doc.get(ix).is_some_and(|block| {
                        block.is_blank()
                            || (matches!(
                                block.kind(),
                                BlockKind::Paragraph
                                    | BlockKind::Heading(_)
                                    | BlockKind::Bulleted
                                    | BlockKind::Numbered
                                    | BlockKind::Quote
                            ) && block.text().trim().is_empty())
                    })
                });
                let inked: BTreeSet<StrokeId> = doc.strokes_in_box(id).map(Stroke::id).collect();
                let named: BTreeSet<StrokeId> = kept.iter().map(|k| k.id).collect();
                let exact = named.len() == kept.len()
                    && named == inked
                    && kept.iter().all(|k| finite(&k.origin));
                (empty && exact).then_some(Edit::RemoveEmptyBox { id, kept })?
            }
            Edit::MoveObjects {
                by,
                boxes,
                strokes,
                placed,
            } => {
                // Each picked thing moves once, however often it is named.
                let boxes: BTreeSet<BoxId> = boxes.into_iter().collect();
                let strokes: BTreeSet<StrokeId> = strokes.into_iter().collect();
                let boxes: Vec<BoxId> = boxes.into_iter().map(textbox).collect::<Option<_>>()?;
                let strokes: Vec<StrokeId> =
                    strokes.into_iter().map(stroke).collect::<Option<_>>()?;
                let moved: BTreeSet<BoxId> = boxes.iter().copied().collect();
                let mut origins: Vec<[f32; 2]> = boxes
                    .iter()
                    .filter_map(|id| doc.textbox(*id))
                    .map(TextBox::origin)
                    .collect();
                let mut reanchored = BTreeSet::new();
                for id in &strokes {
                    match doc.stroke(*id)?.anchor() {
                        InkAnchor::Canvas { origin } => origins.push(origin),
                        anchor => {
                            let block = anchor.point()?.block;
                            let rides = doc
                                .block(block)?
                                .textbox()
                                .is_some_and(|b| moved.contains(&b));
                            if !rides {
                                reanchored.insert(*id);
                            }
                        }
                    }
                }
                let placed: Vec<StrokePlacement> = placed
                    .into_iter()
                    .map(|p| {
                        Some(StrokePlacement {
                            id: stroke(p.id)?,
                            anchor: doc.clamp_anchor(p.anchor)?,
                            points: points(p.points)?,
                        })
                    })
                    .collect::<Option<_>>()?;
                let named: BTreeSet<StrokeId> = placed.iter().map(|p| p.id).collect();
                let exact = named.len() == placed.len()
                    && named == reanchored
                    && finite(&by)
                    && origins.iter().all(|o| finite(&offset(*o, by)));
                exact.then_some(Edit::MoveObjects {
                    by,
                    boxes,
                    strokes,
                    placed,
                })?
            }
            Edit::RemoveStrokes { ids } => Edit::RemoveStrokes {
                ids: ids.into_iter().map(stroke).collect::<Option<_>>()?,
            },
            Edit::ReplaceStrokes { strokes } => Edit::ReplaceStrokes {
                strokes: strokes
                    .into_iter()
                    .map(|placed| {
                        Some(StrokePlacement {
                            id: stroke(placed.id)?,
                            anchor: doc.clamp_anchor(placed.anchor)?,
                            points: points(placed.points)?,
                        })
                    })
                    .collect::<Option<_>>()?,
            },
            Edit::CutStrokes { cuts } => {
                // A stroke removed since the drag began has nothing to cut,
                // and a stroke is cut once.
                let mut seen = BTreeSet::new();
                let cuts = cuts
                    .into_iter()
                    .filter(|cut| doc.stroke(cut.id).is_some() && seen.insert(cut.id))
                    .map(|cut| {
                        let pieces = cut.pieces.into_iter().map(points).collect::<Option<_>>()?;
                        Some(StrokeCut { id: cut.id, pieces })
                    })
                    .collect::<Option<_>>()?;
                Edit::CutStrokes { cuts }
            }
        })
    }
}

/// What an applied edit tells history and the caller.
pub(crate) struct Applied {
    pub(crate) selected: Selected,
    pub(crate) class: Class,
}

/// How an edit groups into undo steps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Class {
    Typing {
        starts_blank: bool,
        ends_blank: bool,
    },
    Composition,
    CompositionUpdate,
    DeleteChar,
    /// Joins the latest step when that step emptied the box.
    EmptyBoxRemoval(BoxId),
    /// Joins the latest step when that step made the line.
    EndLineRemoval(BlockId),
    /// A note link's text taking the new title of the note it names. Joins
    /// the latest step when that was a relabel a moment ago, so a title
    /// typed a letter at a time is one undo step in each note that links.
    Relabel,
    Standalone,
}

/// Applies one validated edit. The caller learns from `Tx::finish` whether
/// anything changed. A text edit needs a text selection and is `None`
/// without one, before it changes anything. Other edits work with any.
pub(crate) fn apply(tx: &mut Tx, at: &Selected, edit: &Edit) -> Option<Applied> {
    let standalone = |selected: Selected| Applied {
        selected,
        class: Class::Standalone,
    };
    let caret = |point| Selected::Text(Selection::caret(point));
    Some(match edit {
        Edit::AddInk {
            anchor,
            width,
            color,
            points,
            look,
        } => {
            tx.add_ink(*anchor, *width, *color, points.clone(), look.clone());
            standalone(at.clone())
        }
        Edit::AddShape(new) => {
            let id = tx.add_shape(new.kind, new.anchor, new.at, new.size, new.angle, new.look);
            if new.kind.is_frame() {
                tx.set_shape_title(id, &new.title);
            }
            standalone(picked_objects(vec![], vec![], vec![id], vec![]))
        }
        Edit::AddLine(new) => {
            let ends = (new.from, new.to);
            let id = tx.add_line(new.anchor, ends, new.line, new.look)?;
            if new.bend.is_some() {
                tx.edit_line(id, |line| line.set_bend(new.bend));
            }
            standalone(picked_objects(vec![], vec![], vec![], vec![id]))
        }
        Edit::BendLine { id, bend } => {
            tx.edit_line(*id, |line| line.set_bend(*bend));
            standalone(at.clone())
        }
        Edit::RemoveDrawn { shapes, lines } => {
            for id in lines {
                tx.remove_connection(*id);
            }
            for id in shapes {
                tx.remove_shape(*id);
            }
            standalone(Selected::Nothing)
        }
        Edit::PlaceObjects {
            boxes,
            strokes,
            shapes,
            lines,
        } => {
            for p in boxes {
                tx.move_box(p.id, p.origin);
            }
            for p in strokes {
                tx.place_stroke(p.id, p.anchor, p.points.clone());
            }
            for p in shapes {
                tx.place_shape(p.id, p.anchor, p.at, p.size, p.angle);
            }
            for p in lines {
                tx.place_line(p.id, p.anchor, (p.from, p.to), p.bend);
            }
            standalone(at.clone())
        }
        Edit::SetLook { objects, change } => {
            set_look(tx, objects, *change);
            standalone(at.clone())
        }
        Edit::Reorder { objects, dir } => {
            let picked: HashSet<Layered> = objects
                .boxes
                .iter()
                .map(|id| Layered::Box(*id))
                .chain(
                    objects
                        .strokes
                        .iter()
                        .map(|id| Layered::Drawn(Held::Stroke(*id))),
                )
                .chain(
                    objects
                        .shapes
                        .iter()
                        .map(|id| Layered::Drawn(Held::Shape(*id))),
                )
                .chain(
                    objects
                        .lines
                        .iter()
                        .map(|id| Layered::Drawn(Held::Line(*id))),
                )
                .collect();
            tx.restack(&picked, *dir);
            standalone(at.clone())
        }
        Edit::GroupObjects { objects } => {
            set_group(tx, objects, Some(GroupId::generate()));
            standalone(at.clone())
        }
        Edit::UngroupObjects { objects } => {
            set_group(tx, objects, None);
            standalone(at.clone())
        }
        Edit::LockObjects { objects, locked } => {
            set_locked(tx, objects, *locked);
            standalone(at.clone())
        }
        Edit::PasteObjects(paste) => standalone(paste_objects(tx, paste)),
        Edit::Many { edits, selected } => {
            for edit in edits {
                apply(tx, at, edit)?;
            }
            standalone(selected.clone())
        }
        Edit::Insert {
            range,
            text,
            marks,
            by,
        } => {
            at.text()?;
            let text = clean(text);
            let start = delete(tx, *range);
            let target = tx.block(tx.ix(start.block)).kind();
            if *by == InsertBy::Paste
                && !target.is_multiline()
                && let Some(table) = pasted_table(&text)
            {
                return Some(standalone(caret(place_table(tx, start, &table))));
            }
            if *by == InsertBy::Paste
                && target.is_table()
                && let Some(end) = spread_in_table(tx, start, &text, *marks)
            {
                return Some(Applied {
                    selected: caret(end),
                    class: inserted(*by, &text),
                });
            }
            let text = match target.is_table() {
                true => text.replace(['\t', '\n'], " "),
                false => text,
            };
            let end = place_text(tx, start, &text, *marks);
            Applied {
                selected: caret(end),
                class: inserted(*by, &text),
            }
        }
        Edit::AddBox {
            origin,
            text,
            kind,
            marks,
            by,
        } => {
            let text = clean(text);
            let ix = tx.add_box_as(*origin, *kind);
            let start = Point {
                block: tx.block(ix).id(),
                offset: 0,
            };
            let applied_marks = if kind.is_code() {
                MarkSet::EMPTY
            } else {
                *marks
            };
            let end = place_text(tx, start, &text, applied_marks);
            if *kind == BlockKind::Card && !text.contains('\n') {
                let len = tx.block(ix).len();
                tx.insert_text(ix, len, "\n", MarkSet::EMPTY);
            }
            // A table made at a click starts as an empty grid, as the
            // Table button makes one on a page.
            if kind.is_table() && text.is_empty() {
                tx.insert_text(ix, 0, TABLE_GRID, MarkSet::EMPTY);
            }
            Applied {
                selected: caret(end),
                class: inserted(*by, &text),
            }
        }
        Edit::FitTextBox { id, width } => {
            tx.text_width_mode(*id, *width, false);
            standalone(at.clone())
        }
        Edit::ResizeBox { id, width, height } => {
            tx.drag_box(*id, *width, *height);
            standalone(at.clone())
        }
        Edit::AddJoinedBox {
            from,
            origin,
            kind,
            side,
        } => {
            let ix = tx.add_box_as(*origin, *kind);
            if *kind == BlockKind::Card {
                tx.insert_text(ix, 0, "\n", MarkSet::EMPTY);
            }
            let block = tx.block(ix).id();
            let id = tx.block(ix).textbox()?;
            match *from {
                EndAt::Box { textbox, side: out } => {
                    tx.add_connection((textbox, out), (id, *side));
                }
                at => {
                    let ends = (
                        End {
                            at,
                            head: Head::None,
                        },
                        End::on_box(id, *side, Head::Arrow),
                    );
                    let canvas = InkAnchor::Canvas { origin: [0., 0.] };
                    let look = Look::plain_line(InkColor::Tint(Tint::Text));
                    tx.add_line(canvas, ends, LineStyle::Curve, look)?;
                }
            }
            standalone(caret(Point { block, offset: 0 }))
        }
        Edit::AddCard {
            card,
            origin,
            width,
            height,
            from,
        } => {
            let id = tx.add_card_box(*origin, *width, *height, card.copied(tx.now()));
            match *from {
                Some((EndAt::Box { textbox, side: out }, side)) => {
                    tx.add_connection((textbox, out), (id, side));
                }
                Some((at, side)) => {
                    let ends = (
                        End {
                            at,
                            head: Head::None,
                        },
                        End::on_box(id, side, Head::Arrow),
                    );
                    let canvas = InkAnchor::Canvas { origin: [0., 0.] };
                    let look = Look::plain_line(InkColor::Tint(Tint::Text));
                    tx.add_line(canvas, ends, LineStyle::Curve, look)?;
                }
                None => {}
            }
            standalone(picked_objects(vec![id], vec![], vec![], vec![]))
        }
        Edit::SetCard { id, card } => {
            tx.set_card(*id, card.copied(tx.now()));
            standalone(at.clone())
        }
        Edit::AddConnection { from, to } => {
            standalone(Selected::Connection(tx.add_connection(*from, *to)))
        }
        Edit::ChangeConnection { id, change } => {
            tx.change_connection(*id, change);
            standalone(Selected::Connection(*id))
        }
        Edit::RemoveConnection { id } => {
            tx.remove_connection(*id);
            standalone(Selected::Nothing)
        }
        Edit::SetBorder { id, border } => {
            tx.set_border(*id, *border);
            standalone(at.clone())
        }
        Edit::SetBoxFill { boxes, change } => {
            for id in boxes {
                let now = tx.document().textbox(*id).and_then(TextBox::fill);
                tx.set_box_fill(*id, change.applied(now));
            }
            standalone(at.clone())
        }
        Edit::SetBoxLook { boxes, change } => {
            for id in boxes {
                match change {
                    BoxLookChange::Border(border) => tx.set_border(*id, *border),
                    BoxLookChange::Frame(frame) => {
                        // A least height is the text's, under the frame's
                        // padding; it changes by as much as the padding
                        // does, so the frame keeps its height.
                        let doc = tx.document();
                        let holds = doc.box_holds(*id);
                        let pdf = doc.layout() == crate::Layout::Pdf;
                        let was = doc.box_pad(*id)[1];
                        let now = crate::textbox::box_pad(*frame, holds, pdf)[1];
                        tx.edit_box(*id, |textbox| {
                            textbox.set_frame(*frame);
                            if let Some(least) = textbox.min_height() {
                                textbox.set_min_height(Some((least + 2. * (was - now)).max(1.)));
                            }
                        });
                    }
                    _ => tx.edit_box(*id, |textbox| {
                        textbox.set_text(change.applied(textbox.text()));
                    }),
                }
            }
            standalone(at.clone())
        }
        Edit::SetFrameTitle { id, title } => {
            tx.set_shape_title(*id, title);
            standalone(at.clone())
        }
        Edit::AddLabel {
            shape,
            text,
            marks,
            by,
        } => {
            let text = clean(text);
            let ix = tx.add_label_box(*shape)?;
            let start = Point {
                block: tx.block(ix).id(),
                offset: 0,
            };
            let end = place_text(tx, start, &text, *marks);
            Applied {
                selected: caret(end),
                class: inserted(*by, &text),
            }
        }
        Edit::AddImages {
            images,
            at: ImageAt::Text(range),
        } => {
            at.text()?;
            let start = delete(tx, *range);
            standalone(land_images(tx, start, images))
        }
        Edit::AddImages {
            images,
            at: ImageAt::Canvas(origins),
        } => {
            let boxes = images
                .iter()
                .zip(origins)
                .map(|(new, origin)| tx.add_image_box(*origin, new.image, new.width))
                .collect();
            standalone(Selected::Objects {
                boxes,
                strokes: BTreeSet::new(),
                shapes: BTreeSet::new(),
                lines: BTreeSet::new(),
            })
        }
        Edit::ResizeImage { block, width } => {
            let ix = tx.ix(*block);
            tx.resize_image(ix, ImageWidth::clamped(*width).expect(FINITE));
            standalone(caret(Point {
                block: *block,
                offset: 0,
            }))
        }
        Edit::MoveImage { block, before } => {
            tx.move_block(*block, *before);
            standalone(caret(Point {
                block: *block,
                offset: 0,
            }))
        }
        Edit::SetColor { block, color } => {
            let ix = tx.ix(*block);
            tx.set_color(ix, *color);
            standalone(at.clone())
        }
        Edit::SetAlt { block, alt } => {
            let ix = tx.ix(*block);
            tx.set_alt(ix, alt);
            standalone(caret(Point {
                block: *block,
                offset: 0,
            }))
        }
        Edit::AddEndLine { after } => {
            let ix = tx.ix(*after);
            let line = tx.insert_after(ix, BlockKind::Paragraph);
            standalone(caret(Point {
                block: tx.block(line).id(),
                offset: 0,
            }))
        }
        Edit::RemoveEndLine { block } => {
            let ix = tx.ix(*block);
            tx.remove_blocks(ix..ix + 1);
            Applied {
                selected: at.clone(),
                class: Class::EndLineRemoval(*block),
            }
        }
        Edit::Delete { range, by } => {
            at.text()?;
            let ix = tx.ix(range.start().block);
            if range.is_empty() && tx.block(ix).kind().is_atom() {
                return Some(standalone(caret(remove_picked(tx, ix))));
            }
            // A key's Delete never reaches into a folded body it can't
            // show: at the end of a folded title it opens the callout.
            let key = !matches!(by, DeleteBy::Selection | DeleteBy::Command);
            if key
                && let Some(callout) = tx.block(ix).kind().callout()
                && callout.folded
                && tx.block(ix).text().contains('\n')
                && range.start().offset >= crate::callout_parts(tx.block(ix).text()).0.end
                && range.end() != range.start()
            {
                tx.set_kind(ix, BlockKind::Callout(callout.with_folded(false)));
                return Some(standalone(caret(range.start())));
            }
            // Delete at the end of a line before a divider takes the
            // divider, as it would join the next line.
            if key && let Some(divider) = divider_after(tx, *range) {
                tx.remove_blocks(divider..divider + 1);
                return Some(standalone(caret(range.start())));
            }
            let covers_end = covers_end(tx, range.end());
            if stops_at_image(tx, *range) && (key || !covers_end) {
                return Some(standalone(caret(range.end())));
            }
            // Only Delete or cut of a selection empties the whole page: a
            // character's delete or a command's keeps a lone table.
            let selected = caret(match by {
                DeleteBy::Selection => delete_or_clear_page(tx, *range),
                _ => delete(tx, *range),
            });
            let one_block = range.start().block == range.end().block;
            Applied {
                selected,
                class: if *by == DeleteBy::Char && one_block {
                    Class::DeleteChar
                } else {
                    Class::Standalone
                },
            }
        }
        Edit::Break { range } => {
            at.text()?;
            standalone(caret(enter(tx, *range)))
        }
        Edit::BackspaceAtStart { block } => {
            at.text()?;
            let ix = tx.ix(*block);
            let first_in_box = ix == 0 || tx.block(ix - 1).textbox() != tx.block(ix).textbox();
            let after_image = !first_in_box && tx.block(ix - 1).kind().is_image();
            let after_divider = !first_in_box && tx.block(ix - 1).kind() == BlockKind::Divider;
            let after_table = !first_in_box && tx.block(ix - 1).kind().is_table();
            let depth = tx.block(ix).depth();
            standalone(match tx.block(ix).kind() {
                BlockKind::Image { .. } | BlockKind::Divider => caret(remove_picked(tx, ix)),
                // An indented item moves out a level before it becomes a
                // paragraph.
                _ if depth > 0 => {
                    tx.set_depth(ix, depth - 1);
                    caret(Point {
                        block: *block,
                        offset: 0,
                    })
                }
                BlockKind::Paragraph if first_in_box => at.clone(),
                // Backspace after a divider removes it.
                BlockKind::Paragraph if after_divider => {
                    tx.remove_blocks(ix - 1..ix);
                    caret(Point {
                        block: *block,
                        offset: 0,
                    })
                }
                BlockKind::Paragraph if after_image => {
                    let image = Point {
                        block: tx.block(ix - 1).id(),
                        offset: 0,
                    };
                    if tx.block(ix).is_blank() {
                        tx.remove_blocks(ix..ix + 1);
                    }
                    caret(image)
                }
                // A line never joins a table's last cell: the caret goes
                // there, and an empty line goes with it.
                BlockKind::Paragraph if after_table => {
                    let table = Point {
                        block: tx.block(ix - 1).id(),
                        offset: tx.block(ix - 1).len(),
                    };
                    if tx.block(ix).is_blank() {
                        tx.remove_blocks(ix..ix + 1);
                    }
                    caret(table)
                }
                BlockKind::Paragraph => caret(merge(tx, ix - 1)),
                BlockKind::Table(_) if !tx.block(ix).is_blank() => at.clone(),
                BlockKind::Table(_) => {
                    let len = tx.block(ix).len();
                    tx.remove_text(ix, 0..len);
                    tx.set_kind(ix, BlockKind::Paragraph);
                    caret(Point {
                        block: *block,
                        offset: 0,
                    })
                }
                _ => {
                    set_kind(tx, ix, BlockKind::Paragraph, &mut []);
                    caret(Point {
                        block: *block,
                        offset: 0,
                    })
                }
            })
        }
        Edit::SetKind { range, kind } => {
            let at = at.text()?;
            let first = tx.ix(range.start().block);
            let last = tx.ix(range.end().block);
            let ids: Vec<BlockId> = (first..=last).map(|ix| tx.block(ix).id()).collect();
            let mut points = [at.anchor, at.head];
            if kind.is_table() {
                return Some(standalone(make_table(tx, first, last, *kind, &mut points)));
            }
            // Lines made a callout together become one callout: the first
            // its title, the rest its body.
            if kind.is_callout()
                && first < last
                && (first..=last).all(|ix| !tx.block(ix).kind().is_atom())
            {
                join_callout(tx, first, last - first, *kind, &mut points);
                return Some(standalone(Selected::Text(Selection {
                    anchor: points[0],
                    head: points[1],
                })));
            }
            // Making several lines code keeps each code block's language;
            // one block alone takes the language asked for, as its label
            // picks it.
            let several = first < last;
            for id in ids {
                let ix = tx.ix(id);
                if tx.block(ix).kind().is_atom()
                    || matches!(
                        (*kind, tx.block(ix).kind()),
                        (BlockKind::Check { .. }, BlockKind::Check { .. })
                    )
                    || (several
                        && matches!(
                            (*kind, tx.block(ix).kind()),
                            (BlockKind::Code(_), BlockKind::Code(_))
                        ))
                {
                    continue;
                }
                set_kind(tx, ix, *kind, &mut points);
            }
            standalone(Selected::Text(Selection {
                anchor: points[0],
                head: points[1],
            }))
        }
        Edit::ToggleMark { range, mark } => {
            at.text()?;
            toggle_mark(tx, *range, *mark);
            standalone(at.clone())
        }
        Edit::Indent { range, out } => {
            at.text()?;
            let (first, last) = (tx.ix(range.start().block), tx.ix(range.end().block));
            for ix in first..=last {
                let block = tx.block(ix);
                if !block.kind().is_list() {
                    continue;
                }
                let depth = match out {
                    true => block.depth().saturating_sub(1),
                    false => (block.depth() + 1).min(MAX_DEPTH),
                };
                tx.set_depth(ix, depth);
            }
            standalone(at.clone())
        }
        Edit::SetLink { range, link } => {
            at.text()?;
            for (ix, bytes) in tx.document().mark_spans(*range) {
                tx.set_link(ix, bytes, link.clone());
            }
            standalone(at.clone())
        }
        Edit::InsertLink { range, text, link } => {
            at.text()?;
            let start = delete(tx, *range);
            let end = place_text(tx, start, text, MarkSet::EMPTY);
            let ix = tx.ix(end.block);
            let len = text.len() as u32;
            tx.set_link(ix, end.offset - len..end.offset, Some(link.clone()));
            standalone(caret(end))
        }
        Edit::PasteFragment { range, fragment } => {
            at.text()?;
            let start = delete(tx, *range);
            standalone(caret(paste_fragment(tx, start, fragment)))
        }
        Edit::MakeCloze { range } => {
            at.text()?;
            let (start, end) = (range.start(), range.end());
            let ix = tx.ix(start.block);
            let next = crate::cloze::cloze_indices(tx.block(ix).text())
                .last()
                .map_or(1, |last| last.saturating_add(1));
            let open = format!("{{{{c{next}::");
            tx.insert_text(ix, end.offset, "}}", MarkSet::EMPTY);
            tx.insert_text(ix, start.offset, &open, MarkSet::EMPTY);
            if tx.block(ix).kind() != BlockKind::Card {
                set_kind(tx, ix, BlockKind::Card, &mut []);
            }
            let shift = open.len() as u32;
            standalone(Selected::Text(Selection {
                anchor: Point {
                    block: start.block,
                    offset: start.offset + shift,
                },
                head: Point {
                    block: start.block,
                    offset: end.offset + shift,
                },
            }))
        }
        // A caret, or on a note space a pick: a click on a picked box's
        // checkbox ticks it without writing, and the pick stays.
        Edit::ToggleDone { block } => {
            let ix = tx.ix(*block);
            if let BlockKind::Check { done } = tx.block(ix).kind() {
                tx.set_kind(ix, BlockKind::Check { done: !done });
            }
            standalone(at.clone())
        }
        Edit::CardsFromCallouts => {
            for card in crate::callout_cards_of(tx.document()).into_iter().rev() {
                let ix = card.question;
                let Some(answer) = card.answer else {
                    tx.set_kind(ix, BlockKind::Card);
                    continue;
                };
                // With code blocks between the question and its answer, the
                // card takes the answer's place, so the code stays above it.
                let past_code = ix + 1 < answer;
                let after = tx.document().get(answer + 1).map(|block| block.id());
                let title_end = crate::callout_parts(tx.block(answer).text()).0.end;
                tx.remove_text(answer, 0..title_end + 1);
                tx.set_kind(ix, BlockKind::Card);
                let len = tx.block(ix).len();
                tx.insert_text(ix, len, "\n", MarkSet::EMPTY);
                let body = tx.remove(answer);
                tx.append(ix, body);
                if past_code {
                    let card = tx.block(ix).id();
                    tx.move_block(card, after);
                }
            }
            standalone(at.clone())
        }
        Edit::Table { at: point, op } => standalone(caret(table_op(tx, *point, *op)?)),
        Edit::ToggleFold { block } => {
            let ix = tx.ix(*block);
            let callout = tx.block(ix).kind().callout()?;
            let folding = !callout.folded;
            tx.set_kind(ix, BlockKind::Callout(callout.with_folded(folding)));
            let title_end = crate::callout_parts(tx.block(ix).text()).0.end;
            let out_of_body = |point: Point| match point.block == *block && point.offset > title_end
            {
                true => Point {
                    block: *block,
                    offset: title_end,
                },
                false => point,
            };
            standalone(match at {
                Selected::Text(selection) if folding => Selected::Text(Selection {
                    anchor: out_of_body(selection.anchor),
                    head: out_of_body(selection.head),
                }),
                other => other.clone(),
            })
        }
        Edit::RemoveBlocks { first, last } => {
            at.text()?;
            let (from, to) = (tx.ix(*first), tx.ix(*last));
            tx.remove_blocks(from..to + 1);
            let lands = match tx.document().get(from) {
                Some(next) => Point {
                    block: next.id(),
                    offset: 0,
                },
                None => landing(tx, from),
            };
            standalone(caret(lands))
        }
        Edit::PutLines {
            at: block,
            below,
            lines,
        } => {
            at.text()?;
            let ix = tx.ix(*block);
            let new = match below {
                true => tx.insert_after(ix, BlockKind::Paragraph),
                false => tx.insert_before(ix, BlockKind::Paragraph),
            };
            let start = Point {
                block: tx.block(new).id(),
                offset: 0,
            };
            paste_fragment(tx, start, lines);
            standalone(caret(start))
        }
        Edit::AddStroke {
            anchor,
            width,
            color,
            points,
        } => {
            tx.add_stroke(*anchor, *width, *color, points.clone());
            standalone(at.clone())
        }
        Edit::RemoveStrokes { ids } => {
            for id in ids {
                tx.remove_stroke(*id);
            }
            standalone(at.clone())
        }
        Edit::ReplaceStrokes { strokes } => {
            for placed in strokes {
                tx.place_stroke(placed.id, placed.anchor, placed.points.clone());
            }
            standalone(at.clone())
        }
        Edit::CutStrokes { cuts } => {
            for StrokeCut { id, pieces } in cuts {
                let Some(stroke) = tx.remove_stroke(*id) else {
                    continue;
                };
                for piece in pieces {
                    let look = StrokeLook {
                        pace: stroke.pace_of(piece),
                        ..stroke.look().clone()
                    };
                    tx.add_stroke_at(
                        stroke.seq(),
                        stroke.anchor(),
                        stroke.width(),
                        stroke.color(),
                        piece.clone(),
                        look,
                    );
                }
            }
            standalone(at.clone())
        }
        Edit::RemoveObjects {
            boxes,
            strokes,
            kept,
        } => {
            for id in strokes {
                tx.remove_stroke(*id);
            }
            for StrokeOrigin { id, origin } in kept {
                tx.pin_to_canvas(*id, *origin);
            }
            for id in boxes {
                tx.remove_box(*id);
            }
            standalone(Selected::Nothing)
        }
        Edit::RemoveEmptyBox { id, kept } => {
            for StrokeOrigin { id, origin } in kept {
                tx.pin_to_canvas(*id, *origin);
            }
            tx.remove_box(*id);
            Applied {
                selected: at.clone(),
                class: Class::EmptyBoxRemoval(*id),
            }
        }
        Edit::MoveObjects {
            by,
            boxes,
            strokes,
            placed,
        } => {
            for id in boxes {
                if let Some(origin) = tx.document().textbox(*id).map(TextBox::origin) {
                    tx.move_box(*id, offset(origin, *by));
                }
            }
            for id in strokes {
                if let Some(InkAnchor::Canvas { origin }) =
                    tx.document().stroke(*id).map(Stroke::anchor)
                {
                    tx.pin_to_canvas(*id, offset(origin, *by));
                }
            }
            for p in placed {
                tx.place_stroke(p.id, p.anchor, p.points.clone());
            }
            standalone(Selected::Objects {
                boxes: boxes.iter().copied().collect(),
                strokes: strokes.iter().copied().collect(),
                shapes: BTreeSet::new(),
                lines: BTreeSet::new(),
            })
        }
    })
}

fn offset(origin: [f32; 2], by: [f32; 2]) -> [f32; 2] {
    [origin[0] + by[0], origin[1] + by[1]]
}

/// A pick of these objects.
fn picked_objects(
    boxes: Vec<BoxId>,
    strokes: Vec<StrokeId>,
    shapes: Vec<ShapeId>,
    lines: Vec<ConnectionId>,
) -> Selected {
    Selected::Objects {
        boxes: boxes.into_iter().collect(),
        strokes: strokes.into_iter().collect(),
        shapes: shapes.into_iter().collect(),
        lines: lines.into_iter().collect(),
    }
}

/// `look` with one setting changed.
fn changed(look: Look, change: LookChange) -> Look {
    match change {
        LookChange::Stroke(stroke) => Look { stroke, ..look },
        LookChange::Fill(fill) => Look { fill, ..look },
        LookChange::FillColor(fill_color) => Look { fill_color, ..look },
        LookChange::Width(width) => Look { width, ..look },
        LookChange::Dash(dash) => Look { dash, ..look },
        LookChange::Rough(rough) => Look { rough, ..look },
        LookChange::Round(round) => Look { round, ..look },
        LookChange::Opacity(opacity) => Look { opacity, ..look },
        LookChange::Gradient(dir) => Look {
            gradient: dir.map(|dir| Gradient {
                to: look
                    .gradient
                    .map_or_else(|| second_color(look.fill_color), |gradient| gradient.to),
                dir,
            }),
            ..look
        },
        LookChange::GradientTo(to) => Look {
            gradient: Some(Gradient {
                to,
                dir: look
                    .gradient
                    .map_or(GradientDir::Down, |gradient| gradient.dir),
            }),
            ..look
        },
        LookChange::Heads { .. } | LookChange::Line(_) => look,
        LookChange::All(all) => all,
    }
}

/// Gives everything named the setting it has of `change`. A stroke has a
/// colour, a width, and an opacity, and a line all but the fill and corners.
fn set_look(tx: &mut Tx, objects: &ObjectIds, change: LookChange) {
    for id in &objects.shapes {
        if let Some(look) = tx.document().shape(*id).map(|shape| shape.look()) {
            tx.set_shape_look(*id, changed(look, change));
        }
    }
    for id in &objects.lines {
        tx.edit_line(*id, |line| match change {
            LookChange::Heads { from, to } => line.set_heads(from, to),
            LookChange::Line(style) => line.set_line(style),
            change => line.set_look(changed(line.look(), change)),
        });
    }
    for id in &objects.strokes {
        tx.edit_stroke(*id, |stroke| match change {
            LookChange::Stroke(color) => stroke.set_color(color),
            LookChange::Width(width) => stroke.set_width(width),
            LookChange::Opacity(opacity) => stroke.set_opacity(opacity),
            LookChange::All(look) => {
                stroke.set_color(look.stroke);
                stroke.set_width(look.width);
                stroke.set_opacity(look.opacity);
            }
            _ => {}
        });
    }
}

fn set_group(tx: &mut Tx, objects: &ObjectIds, group: Option<GroupId>) {
    for id in &objects.boxes {
        tx.edit_box(*id, |textbox| textbox.set_group(group));
    }
    for id in &objects.strokes {
        tx.edit_stroke(*id, |stroke| stroke.set_group(group));
    }
    for id in &objects.shapes {
        tx.set_shape_group(*id, group);
    }
    for id in &objects.lines {
        tx.edit_line(*id, |line| line.set_group(group));
    }
}

fn set_locked(tx: &mut Tx, objects: &ObjectIds, locked: bool) {
    for id in &objects.boxes {
        tx.edit_box(*id, |textbox| textbox.set_locked(locked));
    }
    for id in &objects.strokes {
        tx.edit_stroke(*id, |stroke| stroke.set_locked(locked));
    }
    for id in &objects.shapes {
        tx.set_shape_locked(*id, locked);
    }
    for id in &objects.lines {
        tx.edit_line(*id, |line| line.set_locked(locked));
    }
}

/// Adds the copies and picks them. Each copy of a box is a new box holding
/// a copy of its text at its source's width.
fn paste_objects(tx: &mut Tx, paste: &Paste) -> Selected {
    let mut groups: HashMap<u32, GroupId> = HashMap::new();
    let mut group = |number: Option<u32>| {
        number.map(|number| *groups.entry(number).or_insert_with(GroupId::generate))
    };
    let mut stack: Vec<(u64, Layered)> = vec![];
    let mut boxes: HashMap<BoxId, BoxId> = HashMap::new();
    for copy in &paste.boxes {
        let id = tx.copy_box(copy.source, copy.origin);
        let group = group(copy.group);
        tx.edit_box(id, |textbox| textbox.set_group(group));
        boxes.insert(copy.source, id);
        stack.push((copy.order, Layered::Box(id)));
    }
    let mut strokes = vec![];
    for copy in &paste.strokes {
        let look = StrokeLook {
            group: group(copy.group),
            ..copy.look.clone()
        };
        let id = tx.add_ink(
            copy.anchor,
            copy.width,
            copy.color,
            copy.points.clone(),
            look,
        );
        stack.push((copy.order, Layered::Drawn(Held::Stroke(id))));
        strokes.push(id);
    }
    let mut shapes: HashMap<ShapeId, ShapeId> = HashMap::new();
    for copy in &paste.shapes {
        let new = &copy.shape;
        let id = tx.add_shape(new.kind, new.anchor, new.at, new.size, new.angle, new.look);
        if new.kind.is_frame() {
            tx.set_shape_title(id, &new.title);
        }
        tx.set_shape_group(id, group(copy.group));
        shapes.insert(copy.source, id);
        stack.push((copy.order, Layered::Drawn(Held::Shape(id))));
    }
    let landed = |end: End| End {
        at: match end.at {
            EndAt::Box { textbox, side } => EndAt::Box {
                textbox: boxes[&textbox],
                side,
            },
            EndAt::Shape { shape, side } => EndAt::Shape {
                shape: shapes[&shape],
                side,
            },
            free => free,
        },
        head: end.head,
    };
    let mut lines = vec![];
    for copy in &paste.lines {
        let new = &copy.line;
        let ends = (landed(new.from), landed(new.to));
        if let Some(id) = tx.add_line(new.anchor, ends, new.line, new.look) {
            let group = group(copy.group);
            tx.edit_line(id, |line| {
                line.set_group(group);
                line.set_bend(new.bend);
            });
            lines.push(id);
            stack.push((copy.order, Layered::Drawn(Held::Line(id))));
        }
    }
    stack.sort_by_key(|(order, _)| *order);
    tx.put_on_top(&stack.into_iter().map(|(_, held)| held).collect::<Vec<_>>());
    picked_objects(
        boxes.into_values().collect(),
        strokes,
        shapes.into_values().collect(),
        lines,
    )
}

/// How inserted text groups into undo steps.
fn inserted(by: InsertBy, text: &str) -> Class {
    match by {
        InsertBy::Typing => Class::Typing {
            starts_blank: text.starts_with(char::is_whitespace),
            ends_blank: text.ends_with(char::is_whitespace),
        },
        InsertBy::Composition => Class::Composition,
        InsertBy::CompositionUpdate | InsertBy::CompositionEnd => Class::CompositionUpdate,
        InsertBy::Paste | InsertBy::Rewrite => Class::Standalone,
    }
}

/// `"\r\n"` and `'\r'` become `'\n'`, and other control characters except
/// `'\t'` are dropped.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter_map(|c| match c {
            '\r' => Some('\n'),
            '\n' | '\t' => Some(c),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// The kind Enter gives the next block.
fn continued(kind: BlockKind) -> BlockKind {
    match kind {
        BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Quote => kind,
        BlockKind::Check { .. } => BlockKind::Check { done: false },
        BlockKind::Paragraph
        | BlockKind::Heading(_)
        | BlockKind::Code(_)
        | BlockKind::Card
        | BlockKind::Callout(_)
        | BlockKind::Table(_)
        | BlockKind::Divider
        | BlockKind::Image { .. }
        | BlockKind::NoteCard { .. }
        | BlockKind::LinkCard => BlockKind::Paragraph,
    }
}

const FINITE: &str = "a validated width is finite";

/// The text of a new empty table: three columns, three rows, the first
/// its header.
const TABLE_GRID: &str = "\t\t\n\t\t\n\t\t";

/// `delete`, but a range of the whole page, as a select-all takes it, empties
/// the page to one line. Only Delete and cut of a selection take this; a
/// character's delete, a command's, and text typed or pasted over a
/// selection go through `delete`, so a table they cover keeps its cells.
fn delete_or_clear_page(tx: &mut Tx, range: TextRange) -> Point {
    let (start, end) = (range.start(), range.end());
    if start == end {
        return start;
    }
    let (first, last) = (tx.ix(start.block), tx.ix(end.block));
    // The whole page, as a select-all takes it: from the first line, or the
    // line under a heading that may be the hidden title, to the end. Every
    // block after the first goes whole, a table, a last divider, and an
    // image too, and one empty line is left: the first emptied, or an empty
    // paragraph for a first that is a table or an image. A hidden title
    // above it stays, as the note's head shows it.
    let page_top =
        first == 0 || (first == 1 && matches!(tx.block(0).kind(), BlockKind::Heading(_)));
    let whole_page = page_top
        && start.offset == 0
        && tx.document().end() == Some(end)
        && tx.block(first).textbox().is_none();
    let lone = {
        let kind = tx.block(first).kind();
        kind.is_table() || kind.is_atom()
    };
    if whole_page && (last > first || lone) {
        let line = match lone {
            true => tx.insert_before(first, BlockKind::Paragraph),
            false => first,
        };
        let len = tx.document().iter().len();
        tx.remove_blocks(line + 1..len);
        let len = tx.block(line).len();
        clear_text(tx, line, 0..len);
        return Point {
            block: tx.block(line).id(),
            offset: 0,
        };
    }
    delete(tx, range)
}

/// Removes `range` and returns where the caret goes, which is where the
/// range started. A range covers an image when it starts at or before it
/// and ends after it, and the document's end counts as after its last
/// block, so a select-all covers a last image while a range ending on any
/// other image stops before it. A covered image goes whole, with its ink
/// moved as `Tx::remove_blocks` moves it. Text never merges into or out of
/// an image, so the text removed runs from the first text block in the
/// range to the last. A range of images alone leaves the caret on the
/// image it ends on, which picks it, or where they were when it covers
/// them all.
fn delete(tx: &mut Tx, range: TextRange) -> Point {
    let (start, end) = (range.start(), range.end());
    if start == end {
        return start;
    }
    let (first, last) = (tx.ix(start.block), tx.ix(end.block));
    let through = if covers_end(tx, end) { last + 1 } else { last };
    let image = |ix: usize| tx.block(ix).kind().is_atom();
    let covered: Vec<BlockId> = (first..through)
        .filter(|ix| image(*ix))
        .map(|ix| tx.block(ix).id())
        .collect();
    let texts: Vec<usize> = (first..=last).filter(|ix| !image(*ix)).collect();
    let from = texts.first().map(|&ix| {
        let offset = if ix == first { start.offset } else { 0 };
        Point {
            block: tx.block(ix).id(),
            offset,
        }
    });
    let to = texts.last().map(|&ix| {
        let offset = if ix == last {
            end.offset
        } else {
            tx.block(ix).len()
        };
        Point {
            block: tx.block(ix).id(),
            offset,
        }
    });
    for id in covered {
        let ix = tx.ix(id);
        tx.remove_blocks(ix..ix + 1);
    }
    if let (Some(from), Some(to)) = (from, to) {
        delete_text(tx, from, to);
    }
    match from {
        Some(from) => from,
        None if through > last => landing(tx, first),
        None => end,
    }
}

/// The divider a range from the end of a line to the start of the divider
/// right after it reaches, as Delete at a line's end makes.
fn divider_after(tx: &Tx, range: TextRange) -> Option<usize> {
    let (start, end) = (range.start(), range.end());
    let first = tx.ix(start.block);
    let next = first + 1;
    (tx.ix(end.block) == next
        && end.offset == 0
        && !tx.block(first).kind().is_atom()
        && tx.block(next).kind() == BlockKind::Divider
        && tx.block(next).textbox() == tx.block(first).textbox()
        && start.offset == tx.block(first).len())
    .then_some(next)
}

/// Whether a range ending at `end` reaches past the last block, as a
/// select-all does, so a last image goes with it. The document's end is
/// the caret before a last divider too, so a range ending there stops
/// above the divider, as one ending on any other block does.
fn covers_end(tx: &Tx, end: Point) -> bool {
    tx.document().end() == Some(end)
        && tx
            .document()
            .block(end.block)
            .is_none_or(|block| block.kind() != BlockKind::Divider)
}

fn stops_at_image(tx: &Tx, range: TextRange) -> bool {
    let (start, end) = (range.start(), range.end());
    let first = tx.ix(start.block);
    tx.ix(end.block) == first + 1
        && !tx.block(first).kind().is_image()
        && tx.block(first + 1).kind().is_image()
        && start.offset == tx.block(first).len()
}

/// Removes the text from `start` to `end`, with only text blocks from the
/// one to the other. Across blocks, the first keeps its id and kind and
/// takes the last one's tail. Ink in the removed text, removed blocks
/// included, lands at `start`.
fn delete_text(tx: &mut Tx, start: Point, end: Point) {
    if start == end {
        return;
    }
    let first = tx.ix(start.block);
    let last = tx.ix(end.block);
    if first == last {
        clear_text(tx, first, start.offset..end.offset);
        return;
    }
    // A table keeps its cells: a range into or out of one empties what it
    // covers there, and the blocks either side of it never join.
    if tx.block(first).kind().is_table() || tx.block(last).kind().is_table() {
        clear_text(tx, last, 0..end.offset);
        for ix in (first + 1..last).rev() {
            let len = tx.block(ix).len();
            tx.remove_text(ix, 0..len);
            let emptied = tx.remove(ix);
            tx.append(first, emptied);
        }
        let len = tx.block(first).len();
        clear_text(tx, first, start.offset..len);
        return;
    }
    tx.remove_text(last, 0..end.offset);
    let len = tx.block(first).len();
    tx.remove_text(first, start.offset..len);
    for ix in (first + 1..last).rev() {
        let len = tx.block(ix).len();
        tx.remove_text(ix, 0..len);
        let emptied = tx.remove(ix);
        tx.append(first, emptied);
    }
    merge(tx, first);
}

/// Moves the block after `ix` onto the end of `ix` and returns the seam.
/// One of the two places characters cross blocks.
fn merge(tx: &mut Tx, ix: usize) -> Point {
    let next = tx.remove(ix + 1);
    let seam = Point {
        block: tx.block(ix).id(),
        offset: tx.block(ix).len(),
    };
    // Text joining a folded body would land where nobody sees it, so the
    // callout opens.
    if let Some(callout) = tx.block(ix).kind().callout()
        && callout.folded
        && tx.block(ix).text().contains('\n')
    {
        tx.set_kind(ix, BlockKind::Callout(callout.with_folded(false)));
    }
    if tx.block(ix).kind().is_multiline() {
        tx.append(ix, next);
    } else {
        append_lines(tx, ix, next);
    }
    seam
}

/// Moves `at..` into a new block of `kind` after it and returns the start of
/// that block. The other place characters cross blocks.
fn split(tx: &mut Tx, at: Point, kind: BlockKind) -> Point {
    let ix = tx.ix(at.block);
    let tail = tx.split_off(ix, at.offset);
    let new = tx.insert_after(ix, kind);
    tx.append(new, tail);
    Point {
        block: tx.block(new).id(),
        offset: 0,
    }
}

/// Appends `cut` to the end of `ix`. Each line after the first starts a new
/// block with the kind Enter would give it, so a code block's or a card's
/// lines become blocks of their own. When the first line moved its time
/// into a blank block, the later lines take that time too, so text that
/// was one block stays one capture.
fn append_lines(tx: &mut Tx, ix: usize, cut: Cut) {
    let mut ix = ix;
    let mut moved_in = None;
    for (line_no, line) in cut.lines().into_iter().enumerate() {
        if line_no == 0 {
            moved_in = tx.append(ix, line);
            continue;
        }
        ix = tx.insert_after(ix, continued(tx.block(ix).kind()));
        tx.append(ix, line);
        if let Some(began) = moved_in {
            tx.set_began(ix, began);
        }
    }
}

/// Inserts text at `at` and returns its end. Outside a code block or a card
/// each `'\n'` starts a new block with the kind Enter would give it. Text
/// placed on a picked image starts a new paragraph after it, and text typed
/// before a divider a new paragraph before it.
fn place_text(tx: &mut Tx, at: Point, text: &str, marks: MarkSet) -> Point {
    if text.is_empty() {
        return at;
    }
    let mut ix = tx.ix(at.block);
    let mut caret = at;
    if tx.block(ix).kind() == BlockKind::Divider {
        ix = tx.insert_before(ix, BlockKind::Paragraph);
        caret = Point {
            block: tx.block(ix).id(),
            offset: 0,
        };
    } else if tx.block(ix).kind().is_image() {
        ix = tx.insert_after(ix, BlockKind::Paragraph);
        caret = Point {
            block: tx.block(ix).id(),
            offset: 0,
        };
    }
    // Lines pasted into a folded callout would land in the body it hides,
    // so it opens.
    if let Some(callout) = tx.block(ix).kind().callout()
        && callout.folded
        && text.contains('\n')
    {
        tx.set_kind(ix, BlockKind::Callout(callout.with_folded(false)));
    }
    if tx.block(ix).kind().is_multiline() {
        tx.insert_text(ix, caret.offset, text, marks);
        return Point {
            block: caret.block,
            offset: caret.offset + text.len() as u32,
        };
    }
    for (line_no, line) in text.split('\n').enumerate() {
        if line_no > 0 {
            let kind = continued(tx.block(tx.ix(caret.block)).kind());
            caret = split(tx, caret, kind);
        }
        let ix = tx.ix(caret.block);
        tx.insert_text(ix, caret.offset, line, marks);
        caret.offset += line.len() as u32;
    }
    caret
}

/// Enter. Returns the new caret.
fn enter(tx: &mut Tx, range: TextRange) -> Point {
    let caret = delete(tx, range);
    let ix = tx.ix(caret.block);
    let block = tx.block(ix);
    let (kind, len, depth) = (block.kind(), block.len(), block.depth());
    let on_empty_last_line = caret.offset == len && block.text().ends_with('\n');
    match kind {
        BlockKind::Table(_) => table_op(tx, caret, TableOp::Down).unwrap_or(caret),
        // `|a|b|` then Enter at its end makes a table of that header row,
        // with an empty row under it to write in.
        BlockKind::Paragraph if caret.offset == len && crate::typed_row(block.text()).is_some() => {
            let cells = crate::typed_row(block.text()).unwrap_or_default();
            let blank = vec![String::new(); cells.len()];
            let parsed = table_block(&[cells, blank]);
            tx.remove_text(ix, 0..len);
            let start = Point {
                block: caret.block,
                offset: 0,
            };
            place_table(tx, start, &parsed);
            let row = parsed.text.rfind('\n').map_or(0, |at| at as u32 + 1);
            Point {
                block: caret.block,
                offset: row,
            }
        }
        // The caret sits before a divider, so Enter adds a line before it.
        BlockKind::Divider => {
            tx.insert_before(ix, BlockKind::Paragraph);
            caret
        }
        // `---` then Enter on a line of its own makes a divider.
        BlockKind::Paragraph if block.text() == "---" && caret.offset == len => {
            tx.remove_text(ix, 0..len);
            tx.set_kind(ix, BlockKind::Divider);
            let new = tx.insert_after(ix, BlockKind::Paragraph);
            Point {
                block: tx.block(new).id(),
                offset: 0,
            }
        }
        BlockKind::Image { .. } if ix == 0 => {
            tx.insert_before(ix, BlockKind::Paragraph);
            caret
        }
        BlockKind::Image { .. } => {
            let new = tx.insert_after(ix, BlockKind::Paragraph);
            Point {
                block: tx.block(new).id(),
                offset: 0,
            }
        }
        // A folded body can't be seen: Enter at the end of a folded title
        // goes on below the callout, and anywhere else in it opens it.
        BlockKind::Callout(callout) if callout.folded && caret.offset > 0 => {
            let title_end = crate::callout_parts(block.text()).0.end;
            if caret.offset >= title_end {
                let new = tx.insert_after(ix, BlockKind::Paragraph);
                return Point {
                    block: tx.block(new).id(),
                    offset: 0,
                };
            }
            tx.set_kind(ix, BlockKind::Callout(callout.with_folded(false)));
            tx.insert_text(ix, caret.offset, "\n", MarkSet::EMPTY);
            Point {
                block: caret.block,
                offset: caret.offset + 1,
            }
        }
        // Enter at the end of a card's question, with its answer line
        // still empty, goes to that line: `?? ` made it at once.
        BlockKind::Card
            if caret.offset > 0
                && caret.offset + 1 == len
                && CardParts::of(block.text()).question.end == caret.offset =>
        {
            Point {
                block: caret.block,
                offset: len,
            }
        }
        BlockKind::Code(_) | BlockKind::Card | BlockKind::Callout(_) if on_empty_last_line => {
            tx.remove_text(ix, len - 1..len);
            let new = tx.insert_after(ix, BlockKind::Paragraph);
            Point {
                block: tx.block(new).id(),
                offset: 0,
            }
        }
        // An empty card falls through to become a paragraph, as an empty
        // list item does, and Enter at a card's start inserts a block
        // before it, as in every kind but code.
        BlockKind::Code(_) | BlockKind::Card | BlockKind::Callout(_)
            if kind.is_code() || caret.offset > 0 =>
        {
            tx.insert_text(ix, caret.offset, "\n", MarkSet::EMPTY);
            Point {
                block: caret.block,
                offset: caret.offset + 1,
            }
        }
        // An empty indented item moves out a level, and an empty one at the
        // top level, or an empty quote line, becomes a paragraph.
        _ if len == 0 && depth > 0 => {
            tx.set_depth(ix, depth - 1);
            caret
        }
        _ if len == 0 && kind != BlockKind::Paragraph => {
            tx.set_kind(ix, BlockKind::Paragraph);
            caret
        }
        _ if caret.offset == 0 && len > 0 => {
            tx.insert_before(ix, continued(kind));
            caret
        }
        _ => split(tx, caret, continued(kind)),
    }
}

/// Puts images at `at` on Pages and returns what is selected after. At the
/// start of a one-line block they go before it and the caret stays. Past
/// its start the block splits, they go between the parts, and the caret
/// starts the second part, so typing goes on after a pasted screenshot. A
/// code block or a card never splits for an image, so they go after it, as
/// they go after a picked image, and the last one is picked.
fn land_images(tx: &mut Tx, at: Point, images: &[NewImage]) -> Selected {
    let mut kinds = images.iter().map(|new| BlockKind::Image {
        image: new.image,
        fit: ImageFit::Own(ImageWidth::clamped(new.width).expect(FINITE)),
    });
    let first = kinds.next().expect("a validated AddImages holds an image");
    let ix = tx.ix(at.block);
    let kind = tx.block(ix).kind();
    let (mut last, caret) = if kind == BlockKind::Divider {
        (tx.insert_before(ix, first), Some(at))
    } else if kind.is_image() || kind.is_multiline() {
        (tx.insert_after(ix, first), None)
    } else if at.offset == 0 {
        (tx.insert_before(ix, first), Some(at))
    } else {
        let rest = split(tx, at, continued(kind));
        (tx.insert_after(ix, first), Some(rest))
    };
    for kind in kinds {
        last = tx.insert_after(last, kind);
    }
    Selected::Text(Selection::caret(caret.unwrap_or(Point {
        block: tx.block(last).id(),
        offset: 0,
    })))
}

/// Removes the picked image at `ix` and returns where the caret goes: the
/// end of the block before, else the start of the block after, which is a
/// new empty paragraph when the image was the only block. Its ink goes
/// there too.
fn remove_picked(tx: &mut Tx, ix: usize) -> Point {
    tx.remove_blocks(ix..ix + 1);
    landing(tx, ix)
}

/// Where the caret goes once the blocks from `ix` on are removed: the end
/// of the block before, else the start of the block now at `ix`.
fn landing(tx: &Tx, ix: usize) -> Point {
    match ix.checked_sub(1) {
        Some(before) => Point {
            block: tx.block(before).id(),
            offset: tx.block(before).len(),
        },
        None => Point {
            block: tx.block(0).id(),
            offset: 0,
        },
    }
}

/// Changes one block's kind. Going from a code block or a card to a one-line
/// kind, its lines become blocks through `append_lines`, and `points` inside
/// it move to the block of their line.
/// Gives block `ix` `kind`. A card made from another kind gets its answer
/// line at once, so both parts show while it is written, and a card made
/// into another kind drops an answer line left empty.
fn set_kind(tx: &mut Tx, ix: usize, kind: BlockKind, points: &mut [Point]) {
    let block = tx.block(ix);
    let id = block.id();
    let len = block.len();
    let empty_answer = CardParts::of(block.text())
        .answer
        .is_some_and(|answer| answer.is_empty());
    if block.kind() == BlockKind::Card && kind != BlockKind::Card && empty_answer {
        tx.remove_text(ix, len - 1..len);
        for point in points
            .iter_mut()
            .filter(|p| p.block == id && p.offset == len)
        {
            point.offset = len - 1;
        }
    }
    let block = tx.block(ix);
    if !block.kind().is_multiline() || kind.is_multiline() || !block.text().contains('\n') {
        let made_card = kind == BlockKind::Card
            && block.kind() != BlockKind::Card
            && !block.text().contains('\n');
        tx.set_kind(ix, kind);
        if made_card {
            let len = tx.block(ix).len();
            tx.insert_text(ix, len, "\n", MarkSet::EMPTY);
        }
        return;
    }
    let code = tx.split_off(ix, 0);
    let text = code.text().to_owned();
    tx.set_kind(ix, kind);
    append_lines(tx, ix, code);
    for point in points.iter_mut().filter(|point| point.block == id) {
        let before = &text[..point.offset as usize];
        let line = before.matches('\n').count();
        let line_start = before.rfind('\n').map_or(0, |i| i + 1) as u32;
        *point = Point {
            block: tx.block(ix + line).id(),
            offset: point.offset - line_start,
        };
    }
}

/// Makes block `ix` a callout of `kind` and moves the `count` blocks after
/// it into its body, one line each, with `points` in them.
fn join_callout(tx: &mut Tx, ix: usize, count: usize, kind: BlockKind, points: &mut [Point]) {
    set_kind(tx, ix, kind, points);
    let id = tx.block(ix).id();
    for _ in 0..count {
        let len = tx.block(ix).len();
        tx.insert_text(ix, len, "\n", MarkSet::EMPTY);
        let moved = tx.block(ix + 1).id();
        let cut = tx.remove(ix + 1);
        tx.append(ix, cut);
        for point in points.iter_mut().filter(|point| point.block == moved) {
            *point = Point {
                block: id,
                offset: len + 1 + point.offset,
            };
        }
    }
}

/// Makes the one-line blocks `first..=last` one table, a row each, with
/// their tabs as its cells, and returns the selection after. An empty line
/// alone becomes a table of three columns and three rows, the caret in its
/// first cell. Blocks that aren't one-line text are left as they are.
fn make_table(
    tx: &mut Tx,
    first: usize,
    last: usize,
    kind: BlockKind,
    points: &mut [Point],
) -> Selected {
    let one_line = |ix: usize| {
        let kind = tx.block(ix).kind();
        !kind.is_atom() && !kind.is_multiline()
    };
    let selection = |points: &[Point]| {
        Selected::Text(Selection {
            anchor: points[0],
            head: points[1],
        })
    };
    if !one_line(first) {
        return selection(points);
    }
    let rows = (first..=last).take_while(|ix| one_line(*ix)).count();
    if rows == 1 && tx.block(first).text().is_empty() {
        tx.set_kind(first, kind);
        tx.insert_text(first, 0, TABLE_GRID, MarkSet::EMPTY);
        let at = Point {
            block: tx.block(first).id(),
            offset: 0,
        };
        return Selected::Text(Selection::caret(at));
    }
    join_callout(tx, first, rows - 1, kind, points);
    selection(points)
}

/// Puts a fragment copied inside Flumen at `at` and returns its end. Its
/// text goes in as a paste of its lines would, then each line takes its
/// marks and links, and each line after the first its kind and depth, as
/// does the first when the copy began a line and lands on an empty
/// paragraph. Into code, a card, or onto an image it goes as plain text.
fn paste_fragment(tx: &mut Tx, at: Point, fragment: &Fragment) -> Point {
    let text = fragment.raw_text();
    let target = tx.block(tx.ix(at.block));
    let (kind, empty) = (target.kind(), target.text().is_empty());
    let holds_table = fragment.lines.iter().any(|line| line.kind.is_table());
    if holds_table && !kind.is_table() && !kind.is_multiline() && !kind.is_atom() {
        return paste_with_tables(tx, at, fragment);
    }
    // Into a callout the lines go as its own lines, with their marks.
    if kind.is_callout() {
        let ix = tx.ix(at.block);
        let end = place_text(tx, at, &clean(&text), MarkSet::EMPTY);
        let mut from = at.offset;
        for line in &fragment.lines {
            tx.overlay_marks(ix, from, &line.marks);
            from += line.text.len() as u32 + 1;
        }
        return end;
    }
    // Into a table cell, tab-separated lines go over the cells from it,
    // and other lines go as one line, so no cell or row is made.
    if kind.is_table() {
        if let Some(end) = spread_in_table(tx, at, &clean(&text), MarkSet::EMPTY) {
            return end;
        }
        let flat = clean(&text).replace(['\t', '\n'], " ");
        return place_text(tx, at, &flat, MarkSet::EMPTY);
    }
    if kind.is_multiline() || kind.is_atom() {
        return place_text(tx, at, &clean(&text), MarkSet::EMPTY);
    }
    let mut end = place_text(tx, at, &text, MarkSet::EMPTY);
    let first = tx.ix(at.block);
    for (n, line) in fragment.lines.iter().enumerate() {
        let ix = first + n;
        let from = if n == 0 { at.offset } else { 0 };
        tx.overlay_marks(ix, from, &line.marks);
        let takes_kind = n > 0 || (fragment.starts_line && empty && kind == BlockKind::Paragraph);
        // A divider takes a line only while it is empty; the tail of the
        // line pasted into stays text.
        let fits = line.kind != BlockKind::Divider || tx.block(ix).text().is_empty();
        if takes_kind && fits {
            tx.set_kind(ix, line.kind);
            tx.set_depth(ix, line.depth);
        }
    }
    // A callout's body lines join their title again. One whose title
    // didn't come along stays a paragraph.
    for (n, line) in fragment.lines.iter().enumerate().skip(1).rev() {
        if !line.joins {
            continue;
        }
        let ix = first + n;
        if !tx.block(ix - 1).kind().is_callout() {
            tx.set_kind(ix, BlockKind::Paragraph);
            continue;
        }
        let len = tx.block(ix - 1).len();
        tx.insert_text(ix - 1, len, "\n", MarkSet::EMPTY);
        let moved = tx.block(ix).id();
        let cut = tx.remove(ix);
        tx.append(ix - 1, cut);
        if end.block == moved {
            end = Point {
                block: tx.block(ix - 1).id(),
                offset: len + 1 + end.offset,
            };
        }
    }
    end
}

/// A fragment that holds a table: the lines before it paste as any lines
/// do, the table goes in as a block of its own after the line they end on,
/// splitting it when they end inside, and the lines after it start the
/// line after the table.
fn paste_with_tables(tx: &mut Tx, at: Point, fragment: &Fragment) -> Point {
    let mut at = at;
    let mut end = at;
    let mut run: Vec<FragmentLine> = vec![];
    let mut starts_line = fragment.starts_line;
    let count = fragment.lines.len();
    for (n, line) in fragment.lines.iter().enumerate() {
        let Some(table) = line.kind.table() else {
            run.push(line.clone());
            continue;
        };
        if !run.is_empty() {
            let lines = std::mem::take(&mut run);
            end = paste_fragment(tx, at, &Fragment { lines, starts_line });
            at = end;
        }
        let ix = tx.ix(at.block);
        let (len, kind) = (tx.block(ix).len(), tx.block(ix).kind());
        // The line `at` is in stays after the table when the table goes
        // before it or splits it.
        let tail = !kind.is_atom()
            && ((at.offset == 0 && len > 0)
                || (at.offset > 0 && at.offset < len && !kind.is_multiline()));
        let parsed = crate::ParsedBlock {
            marks: line.marks.clone(),
            ..crate::ParsedBlock::plain(BlockKind::Table(table), line.text.clone())
        };
        end = place_table(tx, at, &parsed);
        starts_line = true;
        if n + 1 < count {
            let table_ix = tx.ix(end.block);
            let next = match tail {
                true => table_ix + 1,
                false => tx.insert_after(table_ix, BlockKind::Paragraph),
            };
            at = Point {
                block: tx.block(next).id(),
                offset: 0,
            };
        }
    }
    if !run.is_empty() {
        end = paste_fragment(
            tx,
            at,
            &Fragment {
                lines: run,
                starts_line,
            },
        );
    }
    end
}

/// Does `op` at `at` in a table and returns where the caret goes. `None`
/// when it can't, as for a thirteenth column.
fn table_op(tx: &mut Tx, at: Point, op: TableOp) -> Option<Point> {
    let ix = tx.ix(at.block);
    let table = tx.block(ix).kind().table()?;
    match crate::table::plan(table, tx.block(ix).text(), at.offset, op)? {
        Plan::Change {
            splices,
            table,
            caret,
        } => {
            for splice in splices {
                if splice.range.end > splice.range.start {
                    tx.remove_text(ix, splice.range.clone());
                }
                if !splice.text.is_empty() {
                    tx.insert_text(ix, splice.range.start, &splice.text, MarkSet::EMPTY);
                }
            }
            tx.set_kind(ix, BlockKind::Table(table));
            Some(Point {
                block: at.block,
                offset: caret,
            })
        }
        Plan::Leave => Some(leave_table(tx, ix)),
        // The text is written again in its new order, and each moved
        // cell's marks and links laid back over it. Ink anchored on a cell
        // goes with the cell.
        Plan::Reorder {
            text,
            moved,
            table,
            caret,
        } => {
            let marks = tx.block(ix).marks().clone();
            let pieces: Vec<(u32, Marks)> = moved
                .iter()
                .filter(|(_, range)| !range.is_empty())
                .map(|(start, range)| (*start, marks.slice(range.clone())))
                .collect();
            let anchors = tx.anchors_in(at.block);
            let len = tx.block(ix).len();
            if len > 0 {
                tx.remove_text(ix, 0..len);
            }
            if !text.is_empty() {
                tx.insert_text(ix, 0, &text, MarkSet::EMPTY);
            }
            for (start, piece) in &pieces {
                tx.overlay_marks(ix, *start, piece);
            }
            for (held, was) in anchors {
                let offset = moved
                    .iter()
                    .find(|(_, range)| range.start <= was && was <= range.end)
                    .map_or(0, |(start, range)| start + (was - range.start));
                let to = Point {
                    block: at.block,
                    offset,
                };
                tx.place_anchor(held, to);
            }
            tx.set_kind(ix, BlockKind::Table(table));
            Some(Point {
                block: at.block,
                offset: caret,
            })
        }
        Plan::Remove => {
            let len = tx.block(ix).len();
            tx.remove_text(ix, 0..len);
            tx.set_kind(ix, BlockKind::Paragraph);
            Some(Point {
                block: at.block,
                offset: 0,
            })
        }
    }
}

/// The start of the line after the table at `ix`, which is a new empty
/// paragraph when the table ends its box or a divider, an image, or
/// another table follows it.
fn leave_table(tx: &mut Tx, ix: usize) -> Point {
    let next = ix + 1;
    let fits = tx.document().get(next).is_some()
        && tx.block(next).textbox() == tx.block(ix).textbox()
        && !tx.block(next).kind().is_atom()
        && !tx.block(next).kind().is_table();
    let line = match fits {
        true => next,
        false => tx.insert_after(ix, BlockKind::Paragraph),
    };
    Point {
        block: tx.block(line).id(),
        offset: 0,
    }
}

/// Removes `range` of block `ix`. In a table the tabs and line breaks in
/// it stay, so a cleared range empties cells and never merges them.
fn clear_text(tx: &mut Tx, ix: usize, range: std::ops::Range<u32>) {
    if range.is_empty() {
        return;
    }
    let kept: String = match tx.block(ix).kind().is_table() {
        true => tx.block(ix).text()[range.start as usize..range.end as usize]
            .chars()
            .filter(|c| matches!(c, '\t' | '\n'))
            .collect(),
        false => String::new(),
    };
    tx.remove_text(ix, range.clone());
    if !kept.is_empty() {
        tx.insert_text(ix, range.start, &kept, MarkSet::EMPTY);
    }
}

/// Pasted text with tabs or line breaks, into a table's cell at `at`: its
/// cells go over the table's from that cell, right and down, each in place
/// of the cell it lands on, the caret's own too, as a sheet takes a paste.
/// A blank piece leaves its cell as it was, so a blank line or a tab
/// pasted alone erases nothing. Rows are added below as it needs, and
/// columns up to `Table::MAX_COLS`; a row's cells past the last column
/// join it, with spaces. One piece left once the blank ones are dropped,
/// as `x` with a line break or a tab after it, is typed at the caret with
/// `marks`, as text of one cell is. Returns the end of the last cell it
/// wrote or of the piece typed, the caret when every piece was blank, or
/// `None` for text of one cell.
fn spread_in_table(tx: &mut Tx, at: Point, text: &str, marks: MarkSet) -> Option<Point> {
    // A line break at the end makes no empty row, and adds nothing to a
    // single value: `x\n` types `x`.
    let trimmed = text.strip_suffix('\n');
    let text = trimmed.unwrap_or(text);
    if !text.contains(['\t', '\n']) {
        return trimmed.map(|text| place_text(tx, at, text, marks));
    }
    let ix = tx.ix(at.block);
    // Blank pieces at a row's end, and blank rows at the end, reach no
    // cell, so they add no column or row.
    let mut pasted: Vec<Vec<&str>> = text
        .split('\n')
        .map(|row| {
            let mut cells: Vec<&str> = row.split('\t').collect();
            while cells.last().is_some_and(|cell| cell.is_empty()) {
                cells.pop();
            }
            cells
        })
        .collect();
    while pasted.last().is_some_and(Vec::is_empty) {
        pasted.pop();
    }
    if pasted.is_empty() {
        return Some(at);
    }
    if let [row] = &pasted[..]
        && let [piece] = row[..]
    {
        return Some(place_text(tx, at, piece, marks));
    }
    let (row0, col0) = crate::cell_at(tx.block(ix).text(), at.offset);
    let rows_now = crate::table_cells(tx.block(ix).text()).len();
    let rows = row0 + pasted.len();
    if rows > rows_now {
        let len = tx.block(ix).len();
        tx.insert_text(ix, len, &"\n".repeat(rows - rows_now), MarkSet::EMPTY);
    }
    let widest = pasted.iter().map(Vec::len).max().unwrap_or(1);
    let cols = (col0 + widest).min(Table::MAX_COLS);
    let cells = crate::table_cells(tx.block(ix).text());
    for row in (row0..rows).rev() {
        let have = cells[row].len();
        if have < cols {
            let end = cells[row][have - 1].end;
            tx.insert_text(ix, end, &"\t".repeat(cols - have), MarkSet::EMPTY);
        }
    }
    // The cells are written from the last, so each range is as it was.
    let cells = crate::table_cells(tx.block(ix).text());
    let mut end = None;
    for (n, line) in pasted.iter().enumerate().rev() {
        let row = row0 + n;
        let mut targets: Vec<(usize, String)> = vec![];
        for (k, cell) in line.iter().enumerate() {
            let col = (col0 + k).min(cols - 1);
            match targets.last_mut() {
                Some((at, text)) if *at == col => {
                    if !cell.is_empty() {
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(cell);
                    }
                }
                _ => targets.push((col, (*cell).to_owned())),
            }
        }
        for (col, cell) in targets.into_iter().rev() {
            if cell.is_empty() {
                continue;
            }
            let range = cells[row][col].clone();
            tx.remove_text(ix, range.clone());
            tx.insert_text(ix, range.start, &cell, MarkSet::EMPTY);
            end.get_or_insert(range.start + cell.len() as u32);
        }
    }
    Some(match end {
        Some(offset) => Point {
            block: tx.block(ix).id(),
            offset,
        },
        None => at,
    })
}

/// A table `rows` of plain cells as one parsed block, with a header row.
fn table_block(rows: &[Vec<String>]) -> crate::ParsedBlock {
    let (text, cols) = crate::table_text(rows);
    crate::ParsedBlock::plain(BlockKind::Table(Table::new(cols, true)), text)
}

/// Puts the table `parsed` at `at`: in place of an empty paragraph, else
/// after the line, splitting it when `at` is inside. Returns the end of
/// the table's text.
fn place_table(tx: &mut Tx, at: Point, parsed: &crate::ParsedBlock) -> Point {
    let mut ix = tx.ix(at.block);
    let block = tx.block(ix);
    let (kind, len) = (block.kind(), block.len());
    let table = if kind == BlockKind::Paragraph && len == 0 {
        tx.set_kind(ix, parsed.kind);
        ix
    } else if at.offset == 0 && len > 0 && !kind.is_atom() {
        tx.insert_before(ix, parsed.kind)
    } else {
        // Code, a card, a callout, a divider, or an image never splits:
        // the table goes after it.
        if at.offset > 0 && at.offset < len && !kind.is_multiline() && !kind.is_atom() {
            split(tx, at, continued(kind));
        }
        ix = tx.ix(at.block);
        tx.insert_after(ix, parsed.kind)
    };
    tx.insert_text(table, 0, &parsed.text, MarkSet::EMPTY);
    tx.overlay_marks(table, 0, &parsed.marks);
    Point {
        block: tx.block(table).id(),
        offset: parsed.text.len() as u32,
    }
}

/// Pasted text a table is made of: tab-separated lines, or a Markdown
/// table and nothing else.
fn pasted_table(text: &str) -> Option<crate::ParsedBlock> {
    if let Some(rows) = crate::tab_separated(text) {
        return Some(table_block(&rows));
    }
    let blocks = crate::markdown_import::parse_markdown(text);
    match blocks.as_slice() {
        [one] if one.kind.is_table() => Some(one.clone()),
        _ => None,
    }
}

fn toggle_mark(tx: &mut Tx, range: TextRange, mark: Mark) {
    let on = !tx.document().marked(range, mark);
    for (ix, bytes) in tx.document().mark_spans(range) {
        tx.set_mark(ix, bytes, mark, on);
    }
}

/// What a typed character asks of a paragraph besides its text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Shortcut {
    /// A Markdown prefix: the block becomes this kind.
    Kind(BlockKind),
    /// `question ?? ` with text before the `??`, whose question ends at
    /// this offset: the paragraph becomes a card, the text before it its
    /// question and the text after the caret its answer.
    CardLine(u32),
    /// A web address typed and ended by a space or `Enter`: these bytes of
    /// this block become a link to it.
    Link {
        block: BlockId,
        bytes: std::ops::Range<u32>,
        url: WebUrl,
    },
    /// `==text==` or `~~text~~` just closed, its opening pair at `open` and
    /// its closing pair at `close`: both pairs go and the text between takes
    /// `mark`.
    Wrap { mark: Mark, open: u32, close: u32 },
}

/// What a character just typed into a paragraph asks for: a Markdown
/// prefix, when the text before the caret is exactly the prefix, or a card
/// when it ends in ` ?? ` after a question.
pub(crate) fn shortcut(doc: &Document, edit: &Edit, caret: Point) -> Option<Shortcut> {
    if let Some(kind) = prefix_shortcut(doc, edit, caret) {
        return Some(Shortcut::Kind(kind));
    }
    if matches!(edit, Edit::Break { .. }) {
        return entered_link(doc, caret);
    }
    let Edit::Insert {
        text,
        by: InsertBy::Typing,
        ..
    } = edit
    else {
        return None;
    };
    let block = doc.block(caret.block)?;
    let before = &block.text()[..caret.offset as usize];
    if text == " "
        && block.kind() == BlockKind::Paragraph
        && let Some(before) = before.strip_suffix("?? ")
    {
        let question = before.trim_end();
        if !question.trim_start().is_empty() {
            return Some(Shortcut::CardLine(question.len() as u32));
        }
    }
    if let Some(wrap) = typed_wrap(block, caret.offset, text) {
        return Some(wrap);
    }
    let typed_space = clean(text).chars().count() == 1 && text.chars().all(char::is_whitespace);
    // A typed line break leaves the caret at the start of the next line,
    // before the text it typed, so there is nothing before it to link. The
    // caret is after the cleaned text, which can be shorter than what was
    // typed ("\r\n" goes in as "\n"), so that length is the one to step back.
    let end = caret.offset.checked_sub(clean(text).len() as u32)?;
    if !block.text().is_char_boundary(end as usize) {
        return None;
    }
    (typed_space && !block.kind().is_code())
        .then(|| typed_link(block, end))
        .flatten()
}

/// The mark a typed `=` or `~` asks for when it closes `==text==` or
/// `~~text~~` before the caret at `end`: an opening pair earlier in the
/// line, text between that neither starts nor ends with white space or the
/// pair's own character, and no code.
fn typed_wrap(block: &Block, end: u32, typed: &str) -> Option<Shortcut> {
    let (ch, mark) = match typed {
        "=" => ('=', Mark::Highlight),
        "~" => ('~', Mark::Strike),
        _ => return None,
    };
    if block.kind().is_code() || block.kind().is_image() {
        return None;
    }
    let pair: String = [ch, ch].iter().collect();
    let before = &block.text()[..end as usize];
    let close = before.strip_suffix(pair.as_str())?.len();
    let open = before[..close].rfind(pair.as_str())?;
    let inner = &before[open + 2..close];
    let edge = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || c == ch);
    if inner.contains('\n')
        || edge(inner.chars().next())
        || edge(inner.chars().next_back())
        || before[..open].ends_with(ch)
        || (open as u32..close as u32).any(|at| block.marks().covers(at..at + 1, Mark::Code))
    {
        return None;
    }
    Some(Shortcut::Wrap {
        mark,
        open: open as u32,
        close: close as u32,
    })
}

/// The link a web address typed right before `end` in `block` asks for,
/// when its text isn't a link already.
fn typed_link(block: &Block, end: u32) -> Option<Shortcut> {
    let (word, url) = WebUrl::typed_at_end(&block.text()[..end as usize])?;
    let bytes = word.start as u32..word.end as u32;
    (!block.marks().links_in(bytes.clone())).then(|| Shortcut::Link {
        block: block.id(),
        bytes,
        url,
    })
}

/// The link `Enter` asks for after a web address typed at the end of the
/// line it ended, when the caret starts the next line of the same box.
fn entered_link(doc: &Document, caret: Point) -> Option<Shortcut> {
    if caret.offset != 0 {
        return None;
    }
    let ix = doc.index_of(caret.block)?;
    let line = doc.get(ix.checked_sub(1)?)?;
    let next = doc.get(ix)?;
    let same_box = line.textbox() == next.textbox();
    // `Enter` inside an address splits it, and links neither half.
    let word_ended = next.text().chars().next().is_none_or(char::is_whitespace);
    (same_box && word_ended && !line.kind().is_multiline() && !line.kind().is_image())
        .then(|| typed_link(line, line.len()))
        .flatten()
}

/// The kind a Markdown prefix typed into a paragraph asks for. It fires
/// after one typed character, when the text before the caret is exactly the
/// prefix. `!! ` is Flumen's own, for a note callout.
fn prefix_shortcut(doc: &Document, edit: &Edit, caret: Point) -> Option<BlockKind> {
    let Edit::Insert {
        text,
        by: InsertBy::Typing,
        ..
    } = edit
    else {
        return None;
    };
    let block = doc.block(caret.block)?;
    if clean(text).chars().count() != 1 {
        return None;
    }
    let before = &block.text()[..caret.offset as usize];
    // `> ` has already made a quote line by the time `[!note] ` is typed.
    let callout = match block.kind() {
        BlockKind::Quote => callout_prefix(before),
        BlockKind::Paragraph => before.strip_prefix("> ").and_then(callout_prefix),
        _ => None,
    };
    if let Some(callout) = callout {
        return Some(BlockKind::Callout(callout));
    }
    if block.kind() != BlockKind::Paragraph {
        return None;
    }
    Some(match before {
        "# " => BlockKind::Heading(HeadingLevel::One),
        "## " => BlockKind::Heading(HeadingLevel::Two),
        "### " => BlockKind::Heading(HeadingLevel::Three),
        "- " => BlockKind::Bulleted,
        "1. " => BlockKind::Numbered,
        "[] " | "[ ] " => BlockKind::Check { done: false },
        "```" => BlockKind::Code(CodeLang::Plain),
        "?? " => BlockKind::Card,
        "!! " => BlockKind::Callout(crate::Callout::new(crate::CalloutLook::Note)),
        "> " => BlockKind::Quote,
        _ => return None,
    })
}

/// The callout `[!type] ` asks for, with `-` before the space for one that
/// starts folded: `[!tip] `, `[!faq]- `.
pub(crate) fn callout_prefix(before: &str) -> Option<crate::Callout> {
    let rest = before.strip_prefix("[!")?.strip_suffix(' ')?;
    let (name, folded) = match rest.strip_suffix("]-") {
        Some(name) => (name, true),
        None => (rest.strip_suffix("]+").or(rest.strip_suffix(']'))?, false),
    };
    crate::CalloutName::new(name)?;
    Some(crate::Callout::of_type(name, folded))
}

/// Does what `shortcut` found. A prefix goes and the block takes its kind.
/// A card line's ` ?? ` becomes the line between the question and the
/// answer, with the caret at the answer's start.
pub(crate) fn apply_shortcut(tx: &mut Tx, caret: Point, shortcut: Shortcut) -> Applied {
    let ix = tx.ix(caret.block);
    let kind = match shortcut {
        Shortcut::Kind(kind) => kind,
        Shortcut::Link { block, bytes, url } => {
            let ix = tx.ix(block);
            tx.set_link(ix, bytes, Some(LinkTarget::Web(url)));
            return Applied {
                selected: Selected::Text(Selection::caret(caret)),
                class: Class::Standalone,
            };
        }
        Shortcut::Wrap { mark, open, close } => {
            tx.remove_text(ix, close..close + 2);
            tx.remove_text(ix, open..open + 2);
            tx.set_mark(ix, open..close - 2, mark, true);
            return Applied {
                selected: Selected::Text(Selection::caret(Point {
                    block: caret.block,
                    offset: close - 2,
                })),
                class: Class::Standalone,
            };
        }
        Shortcut::CardLine(question) => {
            tx.remove_text(ix, question..caret.offset);
            tx.set_kind(ix, BlockKind::Card);
            tx.insert_text(ix, question, "\n", MarkSet::EMPTY);
            return Applied {
                selected: Selected::Text(Selection::caret(Point {
                    block: caret.block,
                    offset: question + 1,
                })),
                class: Class::Standalone,
            };
        }
    };
    tx.remove_text(ix, 0..caret.offset);
    set_kind(tx, ix, kind, &mut []);
    Applied {
        selected: Selected::Text(Selection::caret(Point {
            block: caret.block,
            offset: 0,
        })),
        class: Class::Standalone,
    }
}
