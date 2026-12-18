//! The only way to change a document. A child of `document`, so it alone
//! reaches the block and stroke mutators, and every text edit moves the
//! anchors in it the same way.

use std::collections::HashSet;
use std::ops::Range;

use super::{Block, BlockKind, Document, Held, Layered, Point};
use crate::connection::{BoxSide, Connection, ConnectionChange, End, EndAt, LineStyle, Tint};
use crate::edit::Reorder;
use crate::id::{BlockId, BoxId, ConnectionId, GroupId, ShapeId, SpaceId, StrokeId};
use crate::image::{Image, ImageFit, ImageWidth};
use crate::ink::{InkAnchor, InkColor, InkWidth, Stroke, StrokeLook};
use crate::marks::{Mark, MarkSet, Marks};
use crate::order::OrderKey;
use crate::shape::{Look, Shape, ShapeKind};
use crate::space::Layout;
use crate::tag::TagColor;
use crate::textbox::{BoxFill, TextBox};
use crate::time::Timestamp;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum RecordId {
    Block(BlockId),
    Stroke(StrokeId),
    TextBox(BoxId),
    Connection(ConnectionId),
    Shape(ShapeId),
}

/// The state of a record before a change touched it, `None` for one that
/// didn't exist.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Record {
    Block(BlockId, Option<Block>),
    Stroke(StrokeId, Option<Stroke>),
    TextBox(BoxId, Option<TextBox>),
    Connection(ConnectionId, Option<Connection>),
    Shape(ShapeId, Option<Shape>),
}

impl Record {
    pub(crate) fn id(&self) -> RecordId {
        match self {
            Record::Block(id, _) => RecordId::Block(*id),
            Record::Stroke(id, _) => RecordId::Stroke(*id),
            Record::TextBox(id, _) => RecordId::TextBox(*id),
            Record::Connection(id, _) => RecordId::Connection(*id),
            Record::Shape(id, _) => RecordId::Shape(*id),
        }
    }
}

pub(crate) type Records = Vec<Record>;

impl Document {
    /// True when `record` is the current state.
    pub(crate) fn holds(&self, record: &Record) -> bool {
        match record {
            Record::Block(id, state) => self.block(*id) == state.as_ref(),
            Record::Stroke(id, state) => self.stroke(*id) == state.as_ref(),
            Record::TextBox(id, state) => self.textbox(*id) == state.as_ref(),
            Record::Connection(id, state) => self.connection(*id) == state.as_ref(),
            Record::Shape(id, state) => self.shape(*id) == state.as_ref(),
        }
    }
}

/// Text lifted out of a block with the strokes anchored in it, at offsets
/// from the start of the text. Only `Tx::append` puts it back.
#[must_use]
pub(crate) struct Cut {
    text: String,
    marks: Marks,
    anchors: Vec<(Held, u32)>,
    /// When the text began, for the whole text of a removed block. `None`
    /// for text split off a block that stays.
    began: Option<Option<Timestamp>>,
}

impl Cut {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// One cut per line, without the line breaks. A stroke on a line break
    /// goes to the end of its line, as a caret there would.
    pub(crate) fn lines(self) -> Vec<Cut> {
        let Cut {
            text,
            mut marks,
            anchors,
            began,
        } = self;
        let starts: Vec<u32> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i as u32 + 1))
            .collect();
        let mut lines: Vec<Cut> = text
            .split('\n')
            .map(|line| {
                let len = line.len() as u32;
                let mut rest = marks.split_off(len);
                let next = if rest.len() > 0 {
                    rest.split_off(1)
                } else {
                    rest
                };
                Cut {
                    text: line.to_owned(),
                    marks: std::mem::replace(&mut marks, next),
                    anchors: vec![],
                    began: None,
                }
            })
            .collect();
        // Only the first line can land in a block that was there before.
        lines[0].began = began;
        for (id, at) in anchors {
            let line = starts.partition_point(|start| *start <= at) - 1;
            lines[line].anchors.push((id, at - starts[line]));
        }
        lines
    }
}

/// What a block holds apart from its id and its place, to write the same
/// block somewhere else.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Copied {
    kind: BlockKind,
    text: String,
    marks: Marks,
    created_at: Option<Timestamp>,
    /// An image's alt text.
    alt: String,
    /// A card's colour.
    color: Option<TagColor>,
    /// A list line's depth.
    depth: u8,
    /// A note card's last title, or a link card's address.
    aside: String,
}

impl Copied {
    /// One plain paragraph whose text began at `created_at`. The text
    /// holds no line break.
    pub(crate) fn paragraph(text: String, created_at: Timestamp) -> Copied {
        debug_assert!(!text.contains('\n'), "a paragraph is one line");
        Copied {
            kind: BlockKind::Paragraph,
            marks: Marks::plain(text.len() as u32),
            text,
            created_at: Some(created_at),
            alt: String::new(),
            color: None,
            depth: 0,
            aside: String::new(),
        }
    }

    /// One block of `kind` with plain text, which began at `created_at`.
    /// Only a kind that holds `'\n'` may be given text with one.
    pub(crate) fn plain(kind: BlockKind, text: String, created_at: Timestamp) -> Copied {
        let marks = Marks::plain(text.len() as u32);
        Copied::with_marks(kind, text, marks, created_at)
    }

    /// One block of `kind` with `text` and `marks`, which began at `created_at`.
    pub(crate) fn with_marks(
        kind: BlockKind,
        text: String,
        marks: Marks,
        created_at: Timestamp,
    ) -> Copied {
        debug_assert!(
            kind.is_multiline() || !text.contains('\n'),
            "only a code block or a card holds a line break"
        );
        debug_assert!(!kind.is_image(), "an image is not text");
        let marks = if kind.is_code() || marks.len() as usize != text.len() {
            Marks::plain(text.len() as u32)
        } else {
            marks
        };
        Copied {
            kind,
            marks,
            text,
            created_at: Some(created_at),
            alt: String::new(),
            color: None,
            depth: 0,
            aside: String::new(),
        }
    }

    /// An image block, already stored, with `alt` text.
    pub(crate) fn image(kind: BlockKind, alt: &str, created_at: Timestamp) -> Copied {
        debug_assert!(kind.is_image(), "only an image");
        Copied {
            kind,
            text: String::new(),
            marks: Marks::default(),
            created_at: Some(created_at),
            alt: crate::clean_alt(alt),
            color: None,
            depth: 0,
            aside: String::new(),
        }
    }

    /// A note card showing `target`, whose title is `title` now.
    pub(crate) fn note_card(target: SpaceId, title: &str, created_at: Timestamp) -> Copied {
        let kind = BlockKind::NoteCard { target };
        Copied {
            kind,
            text: String::new(),
            marks: Marks::default(),
            created_at: Some(created_at),
            alt: String::new(),
            color: None,
            depth: 0,
            aside: crate::document::clean_aside(kind, title),
        }
    }

    /// A link card titled `title` that opens `url`. A blank title shows the
    /// address.
    pub(crate) fn link_card(title: &str, url: &crate::WebUrl, created_at: Timestamp) -> Copied {
        let title = crate::clean_alt(title);
        let text = match title.is_empty() {
            true => crate::clean_alt(url.as_str()),
            false => title,
        };
        Copied {
            kind: BlockKind::LinkCard,
            marks: Marks::plain(text.len() as u32),
            text,
            created_at: Some(created_at),
            alt: String::new(),
            color: None,
            depth: 0,
            aside: crate::document::clean_aside(BlockKind::LinkCard, url.as_str()),
        }
    }

    /// The same copy `depth` levels in, which only a list line keeps.
    /// The copy with a card's colour. Only a card keeps one.
    pub(crate) fn with_color(mut self, color: Option<TagColor>) -> Copied {
        self.color = color.filter(|_| self.kind == BlockKind::Card);
        self
    }

    pub(crate) fn with_depth(mut self, depth: u8) -> Copied {
        self.depth = match self.kind.is_list() {
            true => depth.min(crate::document::MAX_DEPTH),
            false => 0,
        };
        self
    }

    pub(super) fn into_parts(
        self,
    ) -> (
        BlockKind,
        String,
        Marks,
        Option<Timestamp>,
        String,
        Option<TagColor>,
        u8,
        String,
    ) {
        (
            self.kind,
            self.text,
            self.marks,
            self.created_at,
            self.alt,
            self.color,
            self.depth,
            self.aside,
        )
    }
}

impl Block {
    pub(crate) fn copied(&self) -> Copied {
        Copied {
            kind: self.kind(),
            text: self.text().to_owned(),
            marks: self.marks().clone(),
            created_at: self.created_at(),
            alt: self.alt().to_owned(),
            color: self.color(),
            depth: self.depth(),
            aside: self.aside().to_owned(),
        }
    }
}

/// Records each record's state on first touch, so no block, stroke, or box
/// can change without being persisted and undoable. It also gives blocks
/// their time: a block it makes, and a block it takes from empty to text,
/// is created at `now`.
pub(crate) struct Tx<'d> {
    doc: &'d mut Document,
    before: Records,
    seen: HashSet<RecordId>,
    now: Timestamp,
    /// The blocks this transaction gave a time itself: one put back as it
    /// was, or one written from a copy. The empty-to-text rule leaves them
    /// alone.
    timed: HashSet<BlockId>,
}

impl<'d> Tx<'d> {
    /// `now` is the time of the edit this transaction applies.
    pub(crate) fn new(doc: &'d mut Document, now: Timestamp) -> Tx<'d> {
        Tx {
            doc,
            before: vec![],
            seen: HashSet::new(),
            now,
            timed: HashSet::new(),
        }
    }

    pub(crate) fn ix(&self, id: BlockId) -> usize {
        self.doc
            .index_of(id)
            .expect("edit positions are validated and track the blocks they create")
    }

    pub(crate) fn block(&self, ix: usize) -> &Block {
        self.doc.get(ix).expect("a block index from this Tx")
    }

    pub(crate) fn document(&self) -> &Document {
        self.doc
    }

    fn touch_block(&mut self, id: BlockId) {
        if self.seen.insert(RecordId::Block(id)) {
            let state = self.doc.block(id).cloned();
            self.before.push(Record::Block(id, state));
        }
    }

    fn touch_stroke(&mut self, id: StrokeId) {
        if self.seen.insert(RecordId::Stroke(id)) {
            let state = self.doc.stroke(id).cloned();
            self.before.push(Record::Stroke(id, state));
        }
    }

    fn touch_box(&mut self, id: BoxId) {
        if self.seen.insert(RecordId::TextBox(id)) {
            let state = self.doc.textbox(id).cloned();
            self.before.push(Record::TextBox(id, state));
        }
    }

    fn touch_connection(&mut self, id: ConnectionId) {
        if self.seen.insert(RecordId::Connection(id)) {
            let state = self.doc.connection(id).cloned();
            self.before.push(Record::Connection(id, state));
        }
    }

    fn touch_shape(&mut self, id: ShapeId) {
        if self.seen.insert(RecordId::Shape(id)) {
            let state = self.doc.shape(id).cloned();
            self.before.push(Record::Shape(id, state));
        }
    }

    fn block_mut(&mut self, ix: usize) -> &mut Block {
        self.touch_block(self.block(ix).id());
        self.doc.slot_mut(ix)
    }

    /// The one place a text edit moves an anchor.
    fn reanchor(&mut self, id: Held, to: Point) {
        match id {
            Held::Stroke(id) => self.touch_stroke(id),
            Held::Shape(id) => self.touch_shape(id),
            Held::Line(id) => self.touch_connection(id),
        }
        self.doc.set_anchor(id, to);
    }

    /// What is anchored in `block`, and where.
    pub(crate) fn anchors_in(&self, block: BlockId) -> Vec<(Held, u32)> {
        self.doc.anchored_in(block)
    }

    /// Anchors `id` at `to`, as a table moving its cells carries the ink
    /// on them.
    pub(crate) fn place_anchor(&mut self, id: Held, to: Point) {
        self.reanchor(id, to);
    }

    /// Moves each anchor in `block` that `to` maps to a new offset.
    fn shift_anchors(&mut self, block: BlockId, to: impl Fn(u32) -> Option<u32>) {
        for (id, at) in self.doc.anchored_in(block) {
            if let Some(offset) = to(at).filter(|offset| *offset != at) {
                self.reanchor(id, Point { block, offset });
            }
        }
    }

    /// Lifts the anchors at or after `from` out of `block`, at offsets from
    /// `from`.
    fn lift_anchors(&mut self, block: BlockId, from: u32) -> Vec<(Held, u32)> {
        self.doc
            .anchored_in(block)
            .into_iter()
            .filter(|(_, at)| *at >= from)
            .map(|(id, at)| {
                self.doc.unindex(id);
                (id, at - from)
            })
            .collect()
    }

    /// A new empty block right after `ix`, keyed between it and the next,
    /// in the text box of `ix`. A list line beside a list line sits at its
    /// depth, so `Enter` and pasted lines stay at their level.
    pub(crate) fn insert_after(&mut self, ix: usize, kind: BlockKind) -> usize {
        let order = OrderKey::between(
            Some(self.block(ix).order()),
            self.doc.get(ix + 1).map(Block::order),
        );
        let textbox = self.block(ix).textbox();
        let depth = self.beside_depth(ix, kind);
        self.insert(
            Block::new(self.doc.space(), textbox, order, kind, Some(self.now)).with_depth(depth),
        )
    }

    /// A new empty block right before `ix`, keyed between it and the
    /// previous, in the text box of `ix`, at its depth as `insert_after`
    /// gives it.
    pub(crate) fn insert_before(&mut self, ix: usize, kind: BlockKind) -> usize {
        let order = OrderKey::between(
            ix.checked_sub(1).map(|prev| self.block(prev).order()),
            Some(self.block(ix).order()),
        );
        let textbox = self.block(ix).textbox();
        let depth = self.beside_depth(ix, kind);
        self.insert(
            Block::new(self.doc.space(), textbox, order, kind, Some(self.now)).with_depth(depth),
        )
    }

    /// The depth a new block of `kind` takes beside block `ix`: its depth
    /// when both are list lines, else none.
    fn beside_depth(&self, ix: usize, kind: BlockKind) -> u8 {
        let beside = self.block(ix);
        match kind.is_list() && beside.kind().is_list() {
            true => beside.depth(),
            false => 0,
        }
    }

    /// A new box at `origin`, above every other box, holding one empty
    /// paragraph keyed after every block. Returns the paragraph's index.
    pub(crate) fn add_box(&mut self, origin: [f32; 2]) -> usize {
        self.add_box_holding(origin, TextBox::NEW_WIDTH, BlockKind::Paragraph)
    }

    /// A new box at `origin`, above every other box, holding one empty block
    /// of `kind` keyed after every block. Returns the block's index.
    pub(crate) fn add_box_as(&mut self, origin: [f32; 2], kind: BlockKind) -> usize {
        self.add_box_holding(origin, TextBox::NEW_WIDTH, kind)
    }

    /// The time of the edit this transaction applies.
    pub(crate) fn now(&self) -> Timestamp {
        self.now
    }

    /// A new box at `origin`, above every other box, holding only `card`, a
    /// note card's or a link card's copy, `width` wide, clamped to a box's
    /// range, and keeping `height` as its least height.
    pub(crate) fn add_card_box(
        &mut self,
        origin: [f32; 2],
        width: f32,
        height: Option<f32>,
        card: Copied,
    ) -> BoxId {
        debug_assert!(card.kind.is_embed(), "only a note card or a link card");
        let widths = TextBox::widths(false);
        let width = width.clamp(*widths.start(), *widths.end());
        let first = self.add_box_holding(origin, width, BlockKind::Paragraph);
        let id = self.block(first).textbox().expect("the box just made");
        self.write(first, vec![card]);
        if height.is_some() {
            self.edit_box(id, |textbox| textbox.set_min_height(height));
        }
        id
    }

    /// The card alone in box `id` shows what `card` holds: another note,
    /// or another title and address. Ink anchored in a link card's title
    /// moves to its start.
    pub(crate) fn set_card(&mut self, id: BoxId, card: Copied) {
        let Some(ix) = self.doc.box_blocks(id).map(|run| run.start) else {
            return;
        };
        let block = self.block(ix);
        if !block.kind().is_embed() || block.kind().is_embed() != card.kind.is_embed() {
            return;
        }
        let bid = block.id();
        let start = Point {
            block: bid,
            offset: 0,
        };
        for (held, at) in self.doc.anchored_in(bid) {
            if at > 0 {
                self.reanchor(held, start);
            }
        }
        self.block_mut(ix).put_card(card);
    }

    /// A new box at `origin`, above every other box, holding only `image`
    /// keyed after every block. `width` is clamped to an image box's range.
    pub(crate) fn add_image_box(&mut self, origin: [f32; 2], image: Image, width: f32) -> BoxId {
        let widths = TextBox::widths(true);
        let kind = BlockKind::Image {
            image,
            fit: ImageFit::Box,
        };
        let ix = self.add_box_holding(origin, width.clamp(*widths.start(), *widths.end()), kind);
        self.block(ix)
            .textbox()
            .expect("the block of the box just made")
    }

    fn add_box_holding(&mut self, origin: [f32; 2], width: f32, kind: BlockKind) -> usize {
        let seq = self.doc.take_seq();
        let textbox = TextBox::new(self.doc.space(), origin, width, seq);
        let id = textbox.id();
        self.touch_box(id);
        self.doc.put_box(textbox);
        let last = self.doc.slots.last().map(|slot| slot.block.order());
        let order = OrderKey::between(last, None);
        self.insert(Block::new(
            self.doc.space(),
            Some(id),
            order,
            kind,
            Some(self.now),
        ))
    }

    /// A new connection above every other one, and its id.
    pub(crate) fn add_connection(
        &mut self,
        from: (BoxId, BoxSide),
        to: (BoxId, BoxSide),
    ) -> ConnectionId {
        let seq = self.doc.take_seq();
        let connection = Connection::new(self.doc.space(), from, to, seq);
        let id = connection.id();
        self.touch_connection(id);
        self.doc.put_line(connection);
        id
    }

    /// A new line or arrow above everything drawn before it, and its id.
    /// `None` when both ends sit on one box or shape.
    pub(crate) fn add_line(
        &mut self,
        anchor: InkAnchor,
        ends: (End, End),
        line: LineStyle,
        look: Look,
    ) -> Option<ConnectionId> {
        let seq = self.doc.take_seq();
        let connection = Connection::drawn(self.doc.space(), anchor, ends, line, look, seq)?;
        let id = connection.id();
        self.touch_connection(id);
        self.doc.put_line(connection);
        Some(id)
    }

    /// A new shape above everything drawn before it, and its id.
    pub(crate) fn add_shape(
        &mut self,
        kind: ShapeKind,
        anchor: InkAnchor,
        at: [f32; 2],
        size: [f32; 2],
        angle: f32,
        look: Look,
    ) -> ShapeId {
        let seq = self.doc.take_seq();
        let shape = Shape::new(self.doc.space(), kind, anchor, at, size, angle, look, seq);
        let id = shape.id();
        self.touch_shape(id);
        self.doc.put_shape(shape);
        id
    }

    /// Removes a shape and every line that touches it, so one undo step
    /// brings them all back.
    pub(crate) fn remove_shape(&mut self, id: ShapeId) {
        let joined: Vec<ConnectionId> = self
            .doc
            .connections()
            .filter(|connection| connection.touches_shape(id))
            .map(Connection::id)
            .collect();
        for line in joined {
            self.remove_connection(line);
        }
        self.touch_shape(id);
        self.doc.take_shape(id);
    }

    /// Gives a shape a new place.
    pub(crate) fn place_shape(
        &mut self,
        id: ShapeId,
        anchor: InkAnchor,
        at: [f32; 2],
        size: [f32; 2],
        angle: f32,
    ) {
        self.touch_shape(id);
        if let Some(mut shape) = self.doc.take_shape(id) {
            shape.place(anchor, at, size, angle);
            self.doc.put_shape(shape);
        }
    }

    pub(crate) fn set_shape_look(&mut self, id: ShapeId, look: Look) {
        self.touch_shape(id);
        if let Some(shape) = self.doc.shapes.get_mut(&id) {
            shape.set_look(look);
        }
    }

    /// A frame's title, cleaned. Another shape keeps none.
    pub(crate) fn set_shape_title(&mut self, id: ShapeId, title: &str) {
        self.touch_shape(id);
        if let Some(shape) = self.doc.shapes.get_mut(&id) {
            shape.set_title(title);
        }
    }

    /// A new empty box for `shape`'s label, as wide as a label has room for,
    /// across the shape's middle and down from its middle line, so it reads as
    /// a label in the middle. It joins the shape's group, which gets one if
    /// it has none. The index of its block. `None` for a shape not on the
    /// canvas.
    pub(crate) fn add_label_box(&mut self, shape: ShapeId) -> Option<usize> {
        let on = self.doc.shape(shape)?;
        let InkAnchor::Canvas { origin } = on.anchor() else {
            return None;
        };
        let [x, y] = on.at();
        let [w, h] = on.size();
        let room = crate::library::label_room(on.kind(), w);
        let at = [
            origin[0] + x + ((w - room) / 2.).max(0.),
            origin[1] + y + h / 2.,
        ];
        let group = match on.group() {
            Some(group) => group,
            None => {
                let group = GroupId::generate();
                self.set_shape_group(shape, Some(group));
                group
            }
        };
        let ix = self.add_box_holding(at, room, BlockKind::Paragraph);
        let id = self.block(ix).textbox()?;
        self.edit_box(id, |textbox| textbox.set_group(Some(group)));
        Some(ix)
    }

    pub(crate) fn set_shape_group(&mut self, id: ShapeId, group: Option<GroupId>) {
        self.touch_shape(id);
        if let Some(shape) = self.doc.shapes.get_mut(&id) {
            shape.set_group(group);
        }
    }

    pub(crate) fn set_shape_locked(&mut self, id: ShapeId, locked: bool) {
        self.touch_shape(id);
        if let Some(shape) = self.doc.shapes.get_mut(&id) {
            shape.set_locked(locked);
        }
    }

    pub(crate) fn set_shape_seq(&mut self, id: ShapeId, seq: u64) {
        self.touch_shape(id);
        if let Some(shape) = self.doc.shapes.get_mut(&id) {
            shape.set_seq(seq);
        }
    }

    /// Gives a line a new place.
    pub(crate) fn place_line(
        &mut self,
        id: ConnectionId,
        anchor: InkAnchor,
        (from, to): (EndAt, EndAt),
        bend: Option<[f32; 2]>,
    ) {
        self.touch_connection(id);
        if let Some(mut line) = self.doc.take_line(id) {
            line.place(anchor, from, to);
            line.set_bend(bend);
            self.doc.put_line(line);
        }
    }

    /// Changes a line in `change`, recording it for undo.
    pub(crate) fn edit_line(&mut self, id: ConnectionId, change: impl FnOnce(&mut Connection)) {
        self.touch_connection(id);
        if let Some(line) = self.doc.connections.get_mut(&id) {
            change(line);
        }
    }

    /// Changes a stroke in `change`, recording it for undo.
    pub(crate) fn edit_stroke(&mut self, id: StrokeId, change: impl FnOnce(&mut Stroke)) {
        self.touch_stroke(id);
        self.doc.ink_rev = self.doc.fresh_rev();
        if let Some(stroke) = self.doc.strokes.get_mut(&id) {
            change(stroke);
        }
    }

    /// Changes a box in `change`, recording it for undo.
    pub(crate) fn edit_box(&mut self, id: BoxId, change: impl FnOnce(&mut TextBox)) {
        self.touch_box(id);
        if let Some(textbox) = self.doc.box_mut(id) {
            change(textbox);
        }
    }

    /// Everything in the note with a place in its paint order, oldest first.
    fn paint_order(&self) -> Vec<(u64, Layered)> {
        let mut order: Vec<(u64, Layered)> = self
            .doc
            .boxes()
            .map(|textbox| (textbox.seq(), Layered::Box(textbox.id())))
            .chain(
                self.doc
                    .strokes()
                    .map(|stroke| (stroke.seq(), Layered::Drawn(Held::Stroke(stroke.id())))),
            )
            .chain(
                self.doc
                    .shapes()
                    .map(|shape| (shape.seq(), Layered::Drawn(Held::Shape(shape.id())))),
            )
            .chain(
                self.doc
                    .connections()
                    .map(|line| (line.seq(), Layered::Drawn(Held::Line(line.id())))),
            )
            .collect();
        order.sort();
        order
    }

    /// Moves `picked` in the paint order of everything in the note, boxes
    /// and drawings alike: one place forward or back, each past the nearest
    /// thing not moving with it, or all the way to the front or the back,
    /// keeping their order among themselves. Paint orders are spaced again
    /// only as far as the move needs, so the rows of everything else stay
    /// as they were where they can.
    pub(crate) fn restack(&mut self, picked: &HashSet<Layered>, to: Reorder) {
        let mut order = self.paint_order();
        let n = order.len();
        let floor = order.first().map_or(0, |(seq, _)| *seq);
        match to {
            Reorder::Forward => {
                for ix in (0..n.saturating_sub(1)).rev() {
                    if picked.contains(&order[ix].1) && !picked.contains(&order[ix + 1].1) {
                        order.swap(ix, ix + 1);
                    }
                }
            }
            Reorder::Backward => {
                for ix in 1..n {
                    if picked.contains(&order[ix].1) && !picked.contains(&order[ix - 1].1) {
                        order.swap(ix, ix - 1);
                    }
                }
            }
            Reorder::ToFront => {
                let (moving, staying): (Vec<_>, Vec<_>) = order
                    .into_iter()
                    .partition(|(_, held)| picked.contains(held));
                order = staying.into_iter().chain(moving).collect();
            }
            Reorder::Above(item) | Reorder::Below(item) => {
                let target = item.layered();
                if picked.contains(&target) {
                    return;
                }
                let (moving, mut staying): (Vec<_>, Vec<_>) = order
                    .into_iter()
                    .partition(|(_, held)| picked.contains(held));
                let Some(at) = staying.iter().position(|(_, held)| *held == target) else {
                    return;
                };
                let at = match to {
                    Reorder::Above(_) => at + 1,
                    _ => at,
                };
                let rest = staying.split_off(at);
                order = staying.into_iter().chain(moving).chain(rest).collect();
            }
            Reorder::ToBack => {
                let (moving, staying): (Vec<_>, Vec<_>) = order
                    .into_iter()
                    .partition(|(_, held)| picked.contains(held));
                // With room under the bottom, only what moves changes.
                let below = staying.first().map_or(floor, |(seq, _)| *seq);
                if let Some(start) = below.checked_sub(moving.len() as u64)
                    && !staying.is_empty()
                {
                    for (ix, (seq, held)) in moving.into_iter().enumerate() {
                        let want = start + ix as u64;
                        if want != seq {
                            self.set_seq(held, want);
                        }
                    }
                    return;
                }
                order = moving.into_iter().chain(staying).collect();
            }
        }
        let mut next = floor;
        for (seq, held) in order {
            let want = seq.max(next);
            next = want + 1;
            if want != seq {
                self.set_seq(held, want);
            }
        }
        self.doc.next_seq = self.doc.next_seq.max(next);
    }

    /// Puts `items` above everything else in the note, in the order given,
    /// as though each were made just now.
    pub(crate) fn put_on_top(&mut self, items: &[Layered]) {
        for held in items {
            let seq = self.doc.take_seq();
            self.set_seq(*held, seq);
        }
    }

    fn set_seq(&mut self, held: Layered, seq: u64) {
        match held {
            Layered::Box(id) => self.edit_box(id, |textbox| textbox.set_seq(seq)),
            Layered::Drawn(Held::Stroke(id)) => self.edit_stroke(id, |stroke| stroke.set_seq(seq)),
            Layered::Drawn(Held::Shape(id)) => self.set_shape_seq(id, seq),
            Layered::Drawn(Held::Line(id)) => self.edit_line(id, |line| line.set_seq(seq)),
        }
    }

    pub(crate) fn change_connection(&mut self, id: ConnectionId, change: &ConnectionChange) {
        self.touch_connection(id);
        if let Some(connection) = self.doc.connections.get_mut(&id) {
            connection.change(change);
        }
    }

    pub(crate) fn remove_connection(&mut self, id: ConnectionId) {
        self.touch_connection(id);
        self.doc.take_line(id);
    }

    pub(crate) fn set_border(&mut self, id: BoxId, border: Option<Tint>) {
        self.touch_box(id);
        if let Some(textbox) = self.doc.box_mut(id) {
            textbox.set_border(border);
        }
    }

    pub(crate) fn set_box_fill(&mut self, id: BoxId, fill: Option<BoxFill>) {
        self.touch_box(id);
        if let Some(textbox) = self.doc.box_mut(id) {
            textbox.set_fill(fill);
        }
    }

    /// Removes a box, every block in it, and every connection that touches
    /// it, so one undo step brings them all back. The caller has already
    /// removed or moved out every stroke anchored in its blocks.
    pub(crate) fn remove_box(&mut self, id: BoxId) {
        let joined: Vec<ConnectionId> = self
            .doc
            .connections()
            .filter(|connection| connection.touches(id))
            .map(Connection::id)
            .collect();
        for connection in joined {
            self.remove_connection(connection);
        }
        if let Some(run) = self.doc.box_blocks(id) {
            for ix in run.rev() {
                let cut = self.remove(ix);
                assert!(
                    cut.anchors.is_empty(),
                    "a removed box's ink is converted or removed first"
                );
            }
        }
        self.touch_box(id);
        self.doc.take_box(id);
    }

    pub(crate) fn move_box(&mut self, id: BoxId, origin: [f32; 2]) {
        self.touch_box(id);
        if let Some(textbox) = self.doc.box_mut(id) {
            textbox.move_to(origin);
        }
    }

    /// Clamps `width` to the range the box may have, which depends on what
    /// it holds. A box already narrower than that range's least, as a short
    /// one that fits its text is, may stay as narrow. Ink on an image box's
    /// image scales with it. `height`, when given, is the least height its
    /// text's rectangle keeps from now, or none to let its text alone set
    /// its height; an image box keeps none, since its image sets it.
    pub(crate) fn resize_box(&mut self, id: BoxId, width: f32, height: Option<Option<f32>>) {
        let image = self
            .doc
            .box_blocks(id)
            .map(|run| self.block(run.start))
            .filter(|block| block.kind().is_image())
            .map(Block::id);
        self.touch_box(id);
        let Some(textbox) = self.doc.box_mut(id) else {
            return;
        };
        let from = textbox.width();
        let widths = TextBox::widths(image.is_some());
        textbox.resize(width, widths.start().min(from)..=*widths.end());
        if let Some(height) = height
            && image.is_none()
        {
            textbox.set_min_height(height);
        }
        let to = textbox.width();
        if let Some(block) = image {
            self.scale_ink(block, from, to);
        }
    }

    /// Sets a box to `width`, below the narrowest a box may be dragged to:
    /// a shape label's box, so a short label fits its text and centres on
    /// the shape the way its text does, and a box being typed in that fits
    /// its text.
    pub(crate) fn fit_label_box(&mut self, id: BoxId, width: f32) {
        self.touch_box(id);
        if let Some(textbox) = self.doc.box_mut(id) {
            textbox.resize(width, 1.0..=TextBox::MAX_WIDTH);
        }
    }

    pub(crate) fn drag_box(&mut self, id: BoxId, width: f32, height: Option<Option<f32>>) {
        self.resize_box(id, width, height);
        if !self
            .doc
            .box_blocks(id)
            .is_some_and(|run| self.block(run.start).kind().is_image())
            && let Some(textbox) = self.doc.box_mut(id)
        {
            textbox.set_fixed_width(Some(true));
        }
    }

    pub(crate) fn text_width_mode(&mut self, id: BoxId, width: f32, fixed: bool) {
        self.fit_label_box(id, width);
        if let Some(textbox) = self.doc.box_mut(id) {
            textbox.set_fixed_width(Some(fixed));
            if !fixed {
                textbox.set_min_height(None);
            }
        }
    }

    pub(crate) fn resize_image(&mut self, ix: usize, width: ImageWidth) {
        let block = self.block(ix);
        let (
            id,
            BlockKind::Image {
                image,
                fit: ImageFit::Own(from),
            },
        ) = (block.id(), block.kind())
        else {
            return;
        };
        let fit = ImageFit::Own(width);
        self.set_kind(ix, BlockKind::Image { image, fit });
        self.scale_ink(id, from.get(), width.get());
    }

    /// Moves block `id` right before block `before`, or after the last
    /// block when it is `None`, by giving it a key between its new
    /// neighbours. Its id, text, and time stay, so everything anchored in
    /// it moves with it, and no other block is touched.
    pub(crate) fn move_block(&mut self, id: BlockId, before: Option<BlockId>) {
        self.touch_block(id);
        let ix = self.ix(id);
        let mut block = self.doc.remove_slot(ix);
        let hi = before.map(|before| self.ix(before));
        let lo = match hi {
            Some(hi) => hi.checked_sub(1),
            None => self.doc.slots.len().checked_sub(1),
        };
        block.order = OrderKey::between(
            lo.map(|lo| self.block(lo).order()),
            hi.map(|hi| self.block(hi).order()),
        );
        self.doc.insert_slot(block);
    }

    /// Ink drawn over an image grows and shrinks with it about its top-left
    /// corner, where a `Text` anchor on it resolves. The pen's width stays,
    /// and margin ink keeps its size.
    fn scale_ink(&mut self, block: BlockId, from: f32, to: f32) {
        if from == to {
            return;
        }
        let scale = to / from;
        let scaled: Vec<(StrokeId, InkAnchor, Vec<[f32; 2]>)> = self
            .doc
            .strokes_in(block)
            .filter(|stroke| matches!(stroke.anchor(), InkAnchor::Text { .. }))
            .map(|stroke| {
                let points = stroke.points().iter();
                let points = points.map(|[x, y]| [x * scale, y * scale]).collect();
                (stroke.id(), stroke.anchor(), points)
            })
            .collect();
        for (id, anchor, points) in scaled {
            self.place_stroke(id, anchor, points);
        }
    }

    fn insert(&mut self, block: Block) -> usize {
        self.touch_block(block.id());
        self.doc.insert_slot(block)
    }

    /// Anchors at or after `at` move with the text after it, so typing right
    /// before a circled word moves the circle with the word.
    pub(crate) fn insert_text(&mut self, ix: usize, at: u32, text: &str, set: MarkSet) {
        self.block_mut(ix).insert(at, text, set);
        let n = text.len() as u32;
        let id = self.block(ix).id();
        self.shift_anchors(id, |offset| (offset >= at).then_some(offset + n));
    }

    /// Anchors inside the removed text move to its start. Deleting text never
    /// deletes its ink.
    pub(crate) fn remove_text(&mut self, ix: usize, range: Range<u32>) {
        let Range { start, end } = range;
        self.block_mut(ix).remove(start..end);
        let id = self.block(ix).id();
        self.shift_anchors(id, |offset| match offset {
            _ if offset >= end => Some(offset - (end - start)),
            _ if offset >= start => Some(start),
            _ => None,
        });
    }

    /// Keeps `..at` and lifts out `at..` with the anchors in it.
    pub(crate) fn split_off(&mut self, ix: usize, at: u32) -> Cut {
        let (text, marks) = self.block_mut(ix).split_off(at);
        let id = self.block(ix).id();
        Cut {
            text,
            marks,
            anchors: self.lift_anchors(id, at),
            began: None,
        }
    }

    /// Puts a cut at the end of `ix`, and its anchors with it. A blank
    /// block that takes the text of a removed block takes its time too:
    /// the text began when it began, not when the blocks merged. Returns
    /// the time that moved in with the text, when one did.
    pub(crate) fn append(&mut self, ix: usize, cut: Cut) -> Option<Option<Timestamp>> {
        let Cut {
            text,
            marks,
            anchors,
            began,
        } = cut;
        let len = self.block(ix).len();
        let moved_in = began.filter(|_| !self.block(ix).has_text());
        self.block_mut(ix).append(text, marks);
        let block = self.block(ix).id();
        if let Some(began) = moved_in {
            self.set_began(ix, began);
        }
        for (id, at) in anchors {
            self.reanchor(
                id,
                Point {
                    block,
                    offset: len + at,
                },
            );
        }
        moved_in
    }

    /// Says when the text of `ix` began, for text that moved in from a
    /// block with a time of its own.
    pub(crate) fn set_began(&mut self, ix: usize, began: Option<Timestamp>) {
        self.timed.insert(self.block(ix).id());
        self.doc.set_created_at(ix, began);
    }

    /// Removes block `ix` and lifts out all of its text and anchors.
    pub(crate) fn remove(&mut self, ix: usize) -> Cut {
        let id = self.block(ix).id();
        self.touch_block(id);
        let anchors = self.lift_anchors(id, 0);
        let mut removed = self.doc.remove_slot(ix);
        let began = Some(removed.created_at());
        let (text, marks) = removed.split_off(0);
        Cut {
            text,
            marks,
            anchors,
            began,
        }
    }

    /// Removes the blocks of `run` whole, on Pages. No neighbour is merged
    /// or changed, so the blocks around the run keep their ids, text, and
    /// times. A document that would be left empty first gets one new empty
    /// paragraph, never an emptied old block, which could be a tracked
    /// line. Ink on a removed block stays in the document, as ink on
    /// deleted text does: it moves to the end of the nearest block before
    /// the run, else to the start of the nearest one after it, which the
    /// new paragraph is when nothing else is left.
    pub(crate) fn remove_blocks(&mut self, run: Range<usize>) {
        if run.is_empty() {
            return;
        }
        if run.len() == self.doc.slots.len() {
            self.insert_after(run.end - 1, BlockKind::Paragraph);
        }
        let landing = match run.start.checked_sub(1) {
            Some(before) => Point {
                block: self.block(before).id(),
                offset: self.block(before).len(),
            },
            None => Point {
                block: self.block(run.end).id(),
                offset: 0,
            },
        };
        let mut removed = HashSet::new();
        for ix in run.rev() {
            removed.insert(self.block(ix).id());
            for (stroke, _) in self.remove(ix).anchors {
                self.reanchor(stroke, landing);
            }
        }
        // A stroke row that names a deleted block fails the commit's
        // foreign key, and the writer would retry that batch forever.
        assert!(
            self.doc.strokes().all(|stroke| stroke
                .anchor()
                .point()
                .is_none_or(|at| !removed.contains(&at.block))),
            "every stroke on a removed block is anchored again"
        );
    }

    /// Writes `copies` at the end of a Pages document, each as a block of
    /// its own with a new id. When the copies start with a paragraph and
    /// the document ends in an empty one, the first copy fills it, so no
    /// blank line is left between. Returns where the copies are.
    pub(crate) fn append_blocks(&mut self, copies: Vec<Copied>) -> Range<usize> {
        let last = self.doc.slots.len() - 1;
        let fills = self.block(last).kind() == BlockKind::Paragraph
            && self.block(last).text().is_empty()
            && copies
                .first()
                .is_some_and(|copy| copy.kind == BlockKind::Paragraph);
        let first = if fills {
            last
        } else {
            self.insert_after(last, BlockKind::Paragraph)
        };
        self.write(first, copies)
    }

    /// Writes `copies` after the last block, into the last block itself
    /// when that is an empty paragraph, whatever kind the first copy is.
    /// Every block with text stays as it was.
    pub(crate) fn append_filling(&mut self, copies: Vec<Copied>) -> Range<usize> {
        let last = self.doc.slots.len() - 1;
        let id = self.block(last).id();
        // Ink drawn on an empty line belongs to that line, so it stays a
        // paragraph.
        let fills = self.block(last).kind() == BlockKind::Paragraph
            && self.block(last).text().is_empty()
            && self.doc.strokes_in(id).next().is_none()
            && self.doc.shapes_in(id).next().is_none();
        let first = if fills {
            last
        } else {
            self.insert_after(last, BlockKind::Paragraph)
        };
        self.write(first, copies)
    }

    /// Writes `copies` into a new text box at `origin`, above every other
    /// box.
    pub(crate) fn add_box_of(&mut self, origin: [f32; 2], copies: Vec<Copied>) {
        let first = self.add_box(origin);
        self.write(first, copies);
    }

    /// Writes `copies` into a new text box at `origin` with clamped `width`
    /// and optional `border`, returning the new box's id.
    pub(crate) fn add_box_with_width(
        &mut self,
        origin: [f32; 2],
        width: f32,
        border: Option<Tint>,
        copies: Vec<Copied>,
    ) -> BoxId {
        let widths = TextBox::widths(false);
        let width = width.clamp(*widths.start(), *widths.end());
        let first = self.add_box_holding(origin, width, BlockKind::Paragraph);
        let id = self.block(first).textbox().expect("the box just made");
        if border.is_some() {
            self.set_border(id, border);
        }
        if !copies.is_empty() {
            self.write(first, copies);
        }
        id
    }

    /// Inserts `copies` right after `ix` in the same text box (or on Pages),
    /// returning the inserted block ids in order.
    pub(crate) fn insert_copies_after(&mut self, ix: usize, copies: Vec<Copied>) -> Vec<BlockId> {
        let mut cursor = ix;
        let mut ids = Vec::with_capacity(copies.len());
        for copy in copies {
            cursor = self.insert_after(cursor, BlockKind::Paragraph);
            let id = self.block(cursor).id();
            self.timed.insert(id);
            self.block_mut(cursor).put(copy);
            ids.push(id);
        }
        ids
    }

    /// Inserts `copies` right before `ix` in the same text box (or on Pages),
    /// returning the inserted block ids in order.
    pub(crate) fn insert_copies_before(&mut self, ix: usize, copies: Vec<Copied>) -> Vec<BlockId> {
        let mut ids = Vec::with_capacity(copies.len());
        let mut iter = copies.into_iter();
        let Some(first) = iter.next() else {
            return ids;
        };
        let mut cursor = self.insert_before(ix, BlockKind::Paragraph);
        let id = self.block(cursor).id();
        self.timed.insert(id);
        self.block_mut(cursor).put(first);
        ids.push(id);
        for copy in iter {
            cursor = self.insert_after(cursor, BlockKind::Paragraph);
            let id = self.block(cursor).id();
            self.timed.insert(id);
            self.block_mut(cursor).put(copy);
            ids.push(id);
        }
        ids
    }

    /// Replaces a non-image block's kind, text, and marks in place while
    /// keeping the exact same `BlockId` and shifting hand-drawn ink anchors
    /// via a minimal char-boundary prefix/suffix diff.
    pub(crate) fn replace_block_in_place(
        &mut self,
        ix: usize,
        kind: BlockKind,
        text: String,
        marks: Marks,
    ) {
        debug_assert!(!self.block(ix).kind().is_image() && !kind.is_image());
        // A divider holds no text, so it takes its new kind before any.
        if self.block(ix).kind() == BlockKind::Divider && kind != BlockKind::Divider {
            self.set_kind(ix, kind);
        }
        let old = self.block(ix).text().to_owned();
        if old != text {
            let prefix = common_prefix_chars(&old, &text);
            let suffix = common_suffix_chars(&old[prefix..], &text[prefix..]);
            let old_end = old.len() - suffix;
            let new_end = text.len() - suffix;
            if prefix < old_end {
                self.remove_text(ix, prefix as u32..old_end as u32);
            }
            if prefix < new_end {
                // Temporarily allow multiline insertion if switching to Code/Card.
                if kind.is_multiline() && !self.block(ix).kind().is_multiline() {
                    self.set_kind(ix, kind);
                }
                self.insert_text(ix, prefix as u32, &text[prefix..new_end], MarkSet::EMPTY);
            }
        }
        if self.block(ix).kind() != kind {
            self.set_kind(ix, kind);
        }
        self.block_mut(ix).set_marks(marks);
    }

    /// Replaces a text box's blocks in place, keeping existing `BlockId`s and
    /// ink anchors wherever possible. Refuses image boxes so `ImageNotAlone`
    /// can never be violated.
    ///
    /// A card whose text the copies keep keeps its block, wherever it moves
    /// to among them, and with it its study schedule and colour; a copy
    /// with a colour gives the card it lands on that colour.
    pub(crate) fn replace_box_blocks(&mut self, id: BoxId, copies: Vec<Copied>) {
        let Some(run) = self.doc.box_blocks(id) else {
            return;
        };
        let existing_ids: Vec<BlockId> = run.map(|ix| self.block(ix).id()).collect();
        if existing_ids.is_empty()
            || existing_ids
                .iter()
                .any(|bid| self.block(self.ix(*bid)).kind().is_lone())
        {
            return;
        }
        let copies = if copies.is_empty() {
            vec![Copied::paragraph(String::new(), self.now)]
        } else {
            copies
        };
        let is_card = |tx: &Self, bid: BlockId| tx.block(tx.ix(bid)).kind() == BlockKind::Card;
        if existing_ids.iter().any(|bid| is_card(self, *bid)) {
            self.replace_box_blocks_keeping_cards(id, &existing_ids, copies);
            return;
        }
        let reuse = existing_ids.len().min(copies.len());
        let mut iter = copies.into_iter();
        for &bid in &existing_ids[..reuse] {
            let copy = iter.next().unwrap();
            let ix = self.ix(bid);
            if self.block(ix).kind().is_image() {
                continue;
            }
            let (kind, text, marks, _, _, _, depth, _) = copy.into_parts();
            self.replace_block_in_place(ix, kind, text, marks);
            self.set_depth(ix, depth);
        }
        // Append extra blocks after the last reused block.
        let extra: Vec<Copied> = iter.collect();
        if !extra.is_empty() {
            let last_ix = self.ix(existing_ids[reuse - 1]);
            self.insert_copies_after(last_ix, extra);
        }
        // Remove any surplus trailing blocks, reanchoring their ink to the last kept block.
        if existing_ids.len() > reuse {
            let keep_id = existing_ids[reuse - 1];
            for &bid in existing_ids[reuse..].iter().rev() {
                let ix = self.ix(bid);
                let landing = Point {
                    block: keep_id,
                    offset: self.block(self.ix(keep_id)).len(),
                };
                for (held, _) in self.remove(ix).anchors {
                    self.reanchor(held, landing);
                }
            }
        }
    }

    /// `replace_box_blocks` for a box that holds a card. A card in the
    /// copies keeps the block of a card there with the same text, wherever
    /// it moves to; failing that, the card whose text is nearest its own.
    /// The other copies take the blocks of their kind there in order, then
    /// any left. Blocks are moved into the copies' order, new ones are
    /// added, and the rest are removed, their ink moving to the nearest
    /// block kept before them.
    fn replace_box_blocks_keeping_cards(
        &mut self,
        id: BoxId,
        existing: &[BlockId],
        copies: Vec<Copied>,
    ) {
        let card_text = |tx: &Self, bid: BlockId| {
            let block = tx.block(tx.ix(bid));
            (block.kind() == BlockKind::Card).then(|| block.text().to_owned())
        };
        let texts: Vec<Option<String>> = existing.iter().map(|&b| card_text(self, b)).collect();
        let mut target: Vec<Option<usize>> = vec![None; copies.len()];
        let mut used = vec![false; existing.len()];
        // A card with the same text, the first one left.
        for (j, copy) in copies.iter().enumerate() {
            if copy.kind != BlockKind::Card {
                continue;
            }
            if let Some(p) =
                (0..existing.len()).find(|&p| !used[p] && texts[p].as_deref() == Some(&*copy.text))
            {
                target[j] = Some(p);
                used[p] = true;
            }
        }
        // A card whose question changed but whose answer didn't: the one
        // card left with that answer, when only one copy has it too. Not a
        // common answer (yes, no, true, false, a number), and not a card
        // whose question another copy left has kept, which is that card.
        let answer = |text: &str| bare_answer(&card_parts(text).1);
        let old_answers: Vec<Option<Vec<char>>> = texts
            .iter()
            .map(|text| text.as_deref().map(answer))
            .collect();
        let new_answers: Vec<Option<Vec<char>>> = copies
            .iter()
            .map(|copy| (copy.kind == BlockKind::Card).then(|| answer(&copy.text)))
            .collect();
        let question = |text: &str| card_parts(text).0;
        let old_questions: Vec<Option<Vec<char>>> = texts
            .iter()
            .map(|text| text.as_deref().map(question))
            .collect();
        let new_questions: Vec<Option<Vec<char>>> = copies
            .iter()
            .map(|copy| (copy.kind == BlockKind::Card).then(|| question(&copy.text)))
            .collect();
        for j in 0..copies.len() {
            let Some(mine) = new_answers[j]
                .as_ref()
                .filter(|a| !a.is_empty() && !common_answer(a))
            else {
                continue;
            };
            if target[j].is_some() {
                continue;
            }
            let copies_with = (0..copies.len())
                .filter(|&k| target[k].is_none() && new_answers[k].as_ref() == Some(mine))
                .count();
            let kept_by_another = |p: usize| {
                old_questions[p]
                    .as_ref()
                    .filter(|q| !q.is_empty())
                    .is_some_and(|old| {
                        (0..copies.len()).any(|k| {
                            k != j
                                && target[k].is_none()
                                && new_questions[k]
                                    .as_ref()
                                    .is_some_and(|new| likeness(old, new) >= SAME_QUESTION_LIKENESS)
                        })
                    })
            };
            let mut cards_with = (0..existing.len()).filter(|&p| {
                !used[p] && old_answers[p].as_ref() == Some(mine) && !kept_by_another(p)
            });
            if let (1, Some(p), None) = (copies_with, cards_with.next(), cards_with.next()) {
                target[j] = Some(p);
                used[p] = true;
            }
        }
        // Any other edited card: the card left whose question and answer
        // together are most like its own. A card like none of them is a
        // new card and takes no card's block, so no card's schedule.
        let mut pairs: Vec<(CardLikeness, usize, usize, usize)> = Vec::new();
        for (j, copy) in copies.iter().enumerate() {
            if copy.kind != BlockKind::Card || target[j].is_some() {
                continue;
            }
            for (p, text) in texts.iter().enumerate() {
                if let (false, Some(text)) = (used[p], text)
                    && let Some(likeness) = card_likeness(text, &copy.text)
                {
                    pairs.push((likeness, j.abs_diff(p), j, p));
                }
            }
        }
        pairs.sort_by(|a, b| {
            (b.0.both.total_cmp(&a.0.both))
                .then(b.0.question.total_cmp(&a.0.question))
                .then(a.1.cmp(&b.1))
        });
        for (_, _, j, p) in pairs {
            if target[j].is_none() && !used[p] {
                target[j] = Some(p);
                used[p] = true;
            }
        }
        // The other copies: blocks that aren't cards, in order, then any.
        // A card's block goes only to a copy that isn't a card, so a new
        // card never takes over an old card's schedule.
        for cards_too in [false, true] {
            for j in 0..copies.len() {
                if target[j].is_some() || (!cards_too && copies[j].kind == BlockKind::Card) {
                    continue;
                }
                let skip_cards = !cards_too || copies[j].kind == BlockKind::Card;
                if let Some(p) =
                    (0..existing.len()).find(|&p| !used[p] && !(skip_cards && texts[p].is_some()))
                {
                    target[j] = Some(p);
                    used[p] = true;
                }
            }
        }
        // Each kept block takes its copy, in place.
        let mut news: Vec<(usize, Copied)> = Vec::new();
        for (j, (copy, at)) in copies.into_iter().zip(&target).enumerate() {
            let Some(p) = *at else {
                news.push((j, copy));
                continue;
            };
            let ix = self.ix(existing[p]);
            if !self.block(ix).kind().is_image() {
                let (kind, text, marks, _, _, color, depth, _) = copy.into_parts();
                self.replace_block_in_place(ix, kind, text, marks);
                self.set_depth(ix, depth);
                if color.is_some() {
                    self.set_color(ix, color);
                }
            }
        }
        // No block kept: the copies go in after the last block first, so
        // the box is never left empty and the ink has a block to move to.
        let mut slots: Vec<Option<BlockId>> =
            target.iter().map(|at| at.map(|p| existing[p])).collect();
        let mut first_kept = (0..existing.len()).find(|&p| used[p]).map(|p| existing[p]);
        if first_kept.is_none()
            && let Some(&last) = existing.last()
        {
            let (at, copies): (Vec<usize>, Vec<Copied>) =
                std::mem::take(&mut news).into_iter().unzip();
            let made = self.insert_copies_after(self.ix(last), copies);
            for (j, bid) in at.into_iter().zip(&made) {
                slots[j] = Some(*bid);
            }
            first_kept = made.first().copied();
        }
        // The blocks no copy took, their ink to the block kept before them.
        let mut landing_on: Option<BlockId> = None;
        for (p, &bid) in existing.iter().enumerate() {
            if used[p] {
                landing_on = Some(bid);
                continue;
            }
            // With no block kept to move its ink to, the block stays, so
            // the box is never left empty and no ink is lost, in a release
            // build too.
            let Some(keep) = landing_on.or(first_kept) else {
                landing_on = Some(bid);
                continue;
            };
            let ix = self.ix(bid);
            let anchors = self.remove(ix).anchors;
            let landing = Point {
                block: keep,
                offset: match landing_on {
                    Some(_) => self.block(self.ix(keep)).len(),
                    None => 0,
                },
            };
            for (held, _) in anchors {
                self.reanchor(held, landing);
            }
        }
        // The kept blocks into the copies' order, moving only those out of
        // place.
        let order: Vec<BlockId> = target.iter().flatten().map(|&p| existing[p]).collect();
        for (k, &bid) in order.iter().enumerate() {
            let Some(run) = self.doc.box_blocks(id) else {
                break;
            };
            let here = run.start + k;
            if self.block(here).id() != bid {
                let before = self.block(here).id();
                self.move_block(bid, Some(before));
            }
        }
        // New blocks after the copy before them, or before the first.
        for (j, copy) in news {
            let made = match (j.checked_sub(1).and_then(|i| slots[i]), order.first()) {
                (Some(before), _) => self.insert_copies_after(self.ix(before), vec![copy]),
                (None, Some(&after)) => self.insert_copies_before(self.ix(after), vec![copy]),
                (None, None) => Vec::new(),
            };
            slots[j] = made.first().copied();
        }
        debug_assert!(
            self.doc.box_blocks(id).is_some_and(|run| !run.is_empty()),
            "replacing a box's blocks left it empty"
        );
    }

    /// Pins any strokes, shapes, or lines anchored inside `id`'s blocks to the
    /// canvas at the box's origin, then removes the box so deleting text never
    /// deletes hand-drawn ink.
    pub(crate) fn remove_box_pinning_ink(&mut self, id: BoxId) {
        let origin = self.doc.textbox(id).map_or([0., 0.], TextBox::origin);
        let block_ids: Vec<BlockId> = self
            .doc
            .box_blocks(id)
            .map(|run| run.map(|ix| self.block(ix).id()).collect())
            .unwrap_or_default();
        for bid in block_ids {
            let anchored = self.doc.anchored_in(bid);
            for (held, _) in anchored {
                match held {
                    Held::Stroke(sid) => self.pin_to_canvas(sid, origin),
                    Held::Shape(shid) => {
                        if let Some(shape) = self.doc.shape(shid).cloned() {
                            self.place_shape(
                                shid,
                                InkAnchor::Canvas { origin },
                                shape.at(),
                                shape.size(),
                                shape.angle(),
                            );
                        }
                    }
                    Held::Line(lid) => {
                        if let Some(line) = self.doc.connection(lid).cloned() {
                            self.place_line(
                                lid,
                                InkAnchor::Canvas { origin },
                                (line.from().at, line.to().at),
                                line.bend(),
                            );
                        }
                    }
                }
            }
        }
        self.remove_box(id);
    }

    /// A new box at `origin` holding a copy of the text of `source`, at its
    /// width and least height, with its border, background, frame, and look
    /// of its text, above every other box. An image box copies its image.
    /// Ink on the source stays with the source.
    pub(crate) fn copy_box(&mut self, source: BoxId, origin: [f32; 2]) -> BoxId {
        let width = self
            .doc
            .textbox(source)
            .map_or(TextBox::NEW_WIDTH, TextBox::width);
        let fixed = self.doc.textbox(source).and_then(TextBox::fixed_width);
        let (border, fill, text, frame, min_height) = self.doc.textbox(source).map_or(
            (None, None, Default::default(), Default::default(), None),
            |textbox| {
                (
                    textbox.border(),
                    textbox.fill(),
                    textbox.text(),
                    textbox.frame(),
                    textbox.min_height(),
                )
            },
        );
        let copies: Vec<Copied> = self
            .doc
            .box_blocks(source)
            .map(|run| run.map(|ix| self.block(ix).copied()).collect())
            .unwrap_or_default();
        let first = self.add_box_holding(origin, width, BlockKind::Paragraph);
        let id = self.block(first).textbox().expect("the box just made");
        self.write(first, copies);
        self.edit_box(id, |textbox| {
            textbox.set_border(border);
            textbox.set_fill(fill);
            textbox.set_text(text);
            textbox.set_frame(frame);
            textbox.set_min_height(min_height);
            textbox.set_fixed_width(fixed);
        });
        id
    }

    /// Block `first`, an empty paragraph, takes the first copy, and each
    /// later copy a new block after the one before. A copy keeps its own
    /// time.
    fn write(&mut self, first: usize, copies: Vec<Copied>) -> Range<usize> {
        let mut ix = first;
        for (n, copy) in copies.into_iter().enumerate() {
            if n > 0 {
                ix = self.insert_after(ix, BlockKind::Paragraph);
            }
            self.timed.insert(self.block(ix).id());
            self.block_mut(ix).put(copy);
        }
        first..ix + 1
    }

    pub(crate) fn set_kind(&mut self, ix: usize, kind: BlockKind) {
        self.block_mut(ix).set_kind(kind);
    }

    /// Sets a list line's depth, which a block of another kind never has.
    pub(crate) fn set_depth(&mut self, ix: usize, depth: u8) {
        if self.block(ix).depth() != depth {
            self.block_mut(ix).set_depth(depth);
        }
    }

    /// Links `range` of block `ix` to `target`, or unlinks it.
    pub(crate) fn set_link(
        &mut self,
        ix: usize,
        range: Range<u32>,
        target: Option<crate::marks::LinkTarget>,
    ) {
        self.block_mut(ix).set_link(range, target);
    }

    /// Lays `marks` over the text of block `ix` from `at`.
    pub(crate) fn overlay_marks(&mut self, ix: usize, at: u32, marks: &Marks) {
        self.block_mut(ix).overlay_marks(at, marks);
    }

    /// Gives an image its alt text, cleaned; empty clears it.
    pub(crate) fn set_alt(&mut self, ix: usize, alt: &str) {
        self.block_mut(ix).set_alt(alt);
    }

    /// Gives a note card the title it shows now, or a link card its
    /// address.
    pub(crate) fn set_aside(&mut self, ix: usize, aside: &str) {
        if self.block(ix).aside() != aside {
            self.block_mut(ix).set_aside(aside);
        }
    }

    /// Gives a card its colour; `None` clears it.
    pub(crate) fn set_color(&mut self, ix: usize, color: Option<TagColor>) {
        self.block_mut(ix).set_color(color);
    }

    pub(crate) fn set_mark(&mut self, ix: usize, range: Range<u32>, mark: Mark, on: bool) {
        self.block_mut(ix).set_mark(range, mark, on);
    }

    /// A new stroke above every other one in the Space.
    pub(crate) fn add_stroke(
        &mut self,
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        points: Vec<[f32; 2]>,
    ) -> StrokeId {
        let seq = self.doc.take_seq();
        self.add_stroke_at(seq, anchor, width, color, points, StrokeLook::default())
    }

    /// A new stroke with a look of its own, above every other one.
    pub(crate) fn add_ink(
        &mut self,
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        points: Vec<[f32; 2]>,
        look: StrokeLook,
    ) -> StrokeId {
        let seq = self.doc.take_seq();
        self.add_stroke_at(seq, anchor, width, color, points, look)
    }

    /// A new stroke that paints at `seq`, as a piece of a cut stroke keeps
    /// that stroke's place.
    pub(crate) fn add_stroke_at(
        &mut self,
        seq: u64,
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        points: Vec<[f32; 2]>,
        look: StrokeLook,
    ) -> StrokeId {
        let mut stroke = Stroke::new(self.doc.space(), anchor, width, color, seq, points);
        stroke.set_look(look);
        let id = stroke.id();
        self.touch_stroke(id);
        self.doc.put_stroke(stroke);
        id
    }

    pub(crate) fn remove_stroke(&mut self, id: StrokeId) -> Option<Stroke> {
        self.touch_stroke(id);
        self.doc.take_stroke(id)
    }

    /// Anchors an existing stroke on the canvas at `origin`, keeping its
    /// points, so it shows where it did when its origin is where it
    /// resolved.
    pub(crate) fn pin_to_canvas(&mut self, id: StrokeId, origin: [f32; 2]) {
        self.touch_stroke(id);
        if let Some(stroke) = self.doc.take_stroke(id) {
            let points = stroke.points().to_vec();
            self.doc
                .put_stroke(stroke.placed(InkAnchor::Canvas { origin }, points));
        }
    }

    /// Gives an existing stroke a new anchor and new points.
    pub(crate) fn place_stroke(&mut self, id: StrokeId, anchor: InkAnchor, points: Vec<[f32; 2]>) {
        self.touch_stroke(id);
        if let Some(stroke) = self.doc.take_stroke(id) {
            self.doc.put_stroke(stroke.placed(anchor, points));
        }
    }

    /// Puts a record back exactly as it was. Anchors don't move here: the
    /// strokes an edit moved are records of their own.
    pub(crate) fn restore(&mut self, record: Record) {
        match record {
            Record::Block(id, state) => {
                self.touch_block(id);
                self.timed.insert(id);
                if let Some(ix) = self.doc.index_of(id) {
                    self.doc.remove_slot(ix);
                }
                if let Some(block) = state {
                    self.doc.insert_slot(block);
                }
            }
            Record::Stroke(id, state) => {
                self.touch_stroke(id);
                self.doc.take_stroke(id);
                if let Some(stroke) = state {
                    self.doc.put_stroke(stroke);
                }
            }
            Record::TextBox(id, state) => {
                self.touch_box(id);
                self.doc.take_box(id);
                if let Some(textbox) = state {
                    self.doc.put_box(textbox);
                }
            }
            Record::Connection(id, state) => {
                self.touch_connection(id);
                self.doc.take_line(id);
                if let Some(connection) = state {
                    self.doc.put_line(connection);
                }
            }
            Record::Shape(id, state) => {
                self.touch_shape(id);
                self.doc.take_shape(id);
                if let Some(shape) = state {
                    self.doc.put_shape(shape);
                }
            }
        }
    }

    /// Removes any line left without the box or shape at one of its ends.
    /// Every edit keeps them joined, so this only guards a stored note from
    /// a bug.
    /// Every table this transaction touched has as many cells in each row
    /// as it has columns, and as many columns as its widest row, up to
    /// `Table::MAX_COLS`: a short row gets empty cells at its end, and a
    /// row's tabs past the last column become spaces.
    fn fit_tables(&mut self) {
        let ids: Vec<BlockId> = self
            .before
            .iter()
            .filter_map(|record| match record {
                Record::Block(id, _) => Some(*id),
                _ => None,
            })
            .collect();
        for id in ids {
            let Some(ix) = self.doc.index_of(id) else {
                continue;
            };
            let Some(table) = self.block(ix).kind().table() else {
                continue;
            };
            let text = self.block(ix).text().to_owned();
            let cols = table
                .cols()
                .max(crate::widest_row(&text))
                .min(crate::Table::MAX_COLS);
            for cells in crate::table_cells(&text).iter().rev() {
                if cells.len() > cols {
                    for cell in cells[cols..].iter().rev() {
                        let tab = cell.start - 1;
                        self.remove_text(ix, tab..tab + 1);
                        self.insert_text(ix, tab, " ", MarkSet::EMPTY);
                    }
                } else if cells.len() < cols {
                    let end = cells[cells.len() - 1].end;
                    let tabs = "\t".repeat(cols - cells.len());
                    self.insert_text(ix, end, &tabs, MarkSet::EMPTY);
                }
            }
            if cols != table.cols() {
                self.set_kind(ix, BlockKind::Table(table.with_cols(cols)));
            }
        }
    }

    fn drop_loose_connections(&mut self) {
        let loose: Vec<ConnectionId> = self
            .doc
            .connections()
            .filter(|c| !self.doc.holds_end(c.from()) || !self.doc.holds_end(c.to()))
            .map(Connection::id)
            .collect();
        for id in loose {
            self.remove_connection(id);
        }
    }

    /// Reverts every mutation recorded by this transaction back to its exact
    /// pre-transaction state, leaving the document untouched if a fallible
    /// batch errors partway through.
    pub(crate) fn rollback(self) {
        let Tx { doc, before, .. } = self;
        for record in before.into_iter().rev() {
            match record {
                Record::Block(id, state) => {
                    if let Some(ix) = doc.index_of(id) {
                        doc.remove_slot(ix);
                    }
                    if let Some(block) = state {
                        doc.insert_slot(block);
                    }
                }
                Record::Stroke(id, state) => {
                    doc.take_stroke(id);
                    if let Some(stroke) = state {
                        doc.put_stroke(stroke);
                    }
                }
                Record::TextBox(id, state) => {
                    doc.take_box(id);
                    if let Some(textbox) = state {
                        doc.put_box(textbox);
                    }
                }
                Record::Connection(id, state) => {
                    doc.take_line(id);
                    if let Some(connection) = state {
                        doc.put_line(connection);
                    }
                }
                Record::Shape(id, state) => {
                    doc.take_shape(id);
                    if let Some(shape) = state {
                        doc.put_shape(shape);
                    }
                }
            }
        }
    }

    /// The before-states of the records that really changed, in first-touch
    /// order. Gives each changed block a fresh `Rev`, and each block that
    /// went from empty to text the transaction's time. Panics when the
    /// transaction broke a box's run of blocks or emptied a Pages document,
    /// which is a bug.
    pub(crate) fn finish(mut self) -> Records {
        self.fit_tables();
        self.drop_loose_connections();
        let Tx {
            doc,
            before,
            now,
            timed,
            ..
        } = self;
        if let Err(error) = doc.check_layout() {
            panic!("a transaction left the text boxes inconsistent: {error:?}");
        }
        assert!(
            doc.layout != Layout::Pages || !doc.slots.is_empty(),
            "a transaction left a Pages document with no block"
        );
        for record in &before {
            if let Record::Block(id, Some(was)) = record
                && !was.has_text()
                && !timed.contains(id)
                && let Some(ix) = doc.index_of(*id)
                && doc.slots[ix].block.has_text()
            {
                doc.set_created_at(ix, Some(now));
            }
        }
        let mut changed: Records = before
            .into_iter()
            .filter(|record| !doc.holds(record))
            .collect();
        if !changed.is_empty()
            && let Some(id) = doc.take_unsaved()
            && !changed
                .iter()
                .any(|record| record.id() == RecordId::Block(id))
            && let Some(block) = doc.block(id)
        {
            changed.push(Record::Block(id, Some(block.clone())));
        }
        if !changed.is_empty() {
            doc.touched();
        }
        for record in &changed {
            if let Record::Block(id, _) = record
                && let Some(ix) = doc.index_of(*id)
            {
                doc.bump(ix);
            }
        }
        changed
    }
}

/// How alike two cards' questions and answers together must be for an
/// edited card to keep the old one's block and schedule.
const SAME_CARD_LIKENESS: f32 = 0.5;

/// How alike two cards' question lines must be for an edited card to keep
/// the old one's block when its answer is wholly unlike the old one's.
const SAME_QUESTION_LIKENESS: f32 = 0.9;

/// Below this, two answers are wholly unlike.
const UNLIKE_ANSWER: f32 = 0.25;

/// How alike an old card and an edited one are: their question lines, and
/// both lines together.
#[derive(Clone, Copy, Debug)]
struct CardLikeness {
    both: f32,
    question: f32,
}

/// How alike card text `new` is to card text `old`, or `None` when it is
/// a new card: its answer is wholly unlike and its question not nearly the
/// same, or question and answer together are too unlike.
fn card_likeness(old: &str, new: &str) -> Option<CardLikeness> {
    let (old_question, old_answer) = card_parts(old);
    let (new_question, new_answer) = card_parts(new);
    if old_question.is_empty() && new_question.is_empty() {
        // No question line: the answers alone say which card it is.
        let answer = likeness(&old_answer, &new_answer);
        return (answer >= SAME_CARD_LIKENESS).then_some(CardLikeness {
            both: answer,
            question: answer,
        });
    }
    let question = likeness(&old_question, &new_question);
    // No answer, or the same common one (yes, a number) on both: the
    // questions alone say which card it is.
    let (old_bare, new_bare) = (bare_answer(&old_answer), bare_answer(&new_answer));
    if old_bare == new_bare && (old_bare.is_empty() || common_answer(&old_bare)) {
        return (question >= SAME_CARD_LIKENESS).then_some(CardLikeness {
            both: question,
            question,
        });
    }
    let answer = likeness(&old_answer, &new_answer);
    let both = (question + answer) / 2.;
    let same = if answer < UNLIKE_ANSWER {
        question >= SAME_QUESTION_LIKENESS
    } else {
        both >= SAME_CARD_LIKENESS
    };
    same.then_some(CardLikeness { both, question })
}

/// A card's text as its question line and its answer (the lines after),
/// each in lower case with every run of spaces and line breaks one space.
fn card_parts(text: &str) -> (Vec<char>, Vec<char>) {
    fn normal(text: &str) -> Vec<char> {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .flat_map(char::to_lowercase)
            .collect()
    }
    let (question, answer) = text.split_once('\n').unwrap_or((text, ""));
    (normal(question), normal(answer))
}

/// An answer from `card_parts` without the stop it may end in, so
/// `Madrid.` is the same answer as `Madrid`.
fn bare_answer(answer: &[char]) -> Vec<char> {
    let end = answer
        .iter()
        .rposition(|c| !matches!(c, '.' | '!' | '?' | ',' | ';' | ':' | ' '))
        .map_or(0, |end| end + 1);
    answer[..end].to_vec()
}

/// Whether an answer from `bare_answer` is one many unrelated cards share:
/// yes, no, true, false, or a bare number.
fn common_answer(answer: &[char]) -> bool {
    let text: String = answer.iter().collect();
    matches!(text.as_str(), "yes" | "no" | "true" | "false")
        || (answer.iter().any(char::is_ascii_digit)
            && answer
                .iter()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-' | '+' | ' ')))
}

/// How alike two normalised lines are, from 0 to 1: the Dice coefficient
/// of their character pairs.
fn likeness(a: &[char], b: &[char]) -> f32 {
    fn pairs(chars: &[char]) -> Vec<(char, char)> {
        let mut pairs: Vec<(char, char)> = chars.windows(2).map(|w| (w[0], w[1])).collect();
        pairs.sort_unstable();
        pairs
    }
    if a.len() < 2 || b.len() < 2 {
        return if a == b { 1.0 } else { 0.0 };
    }
    let (a, b) = (pairs(a), pairs(b));
    // Count the pairs both share, each as often as both have it.
    let (mut i, mut j, mut shared) = (0, 0, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                i += 1;
                j += 1;
            }
        }
    }
    (2 * shared) as f32 / (a.len() + b.len()) as f32
}

/// Byte length of the longest common UTF-8 prefix of `a` and `b`.
fn common_prefix_chars(a: &str, b: &str) -> usize {
    a.chars()
        .zip(b.chars())
        .take_while(|(ca, cb)| ca == cb)
        .map(|(c, _)| c.len_utf8())
        .sum()
}

/// Byte length of the longest common UTF-8 suffix of `a` and `b`.
fn common_suffix_chars(a: &str, b: &str) -> usize {
    a.chars()
        .rev()
        .zip(b.chars().rev())
        .take_while(|(ca, cb)| ca == cb)
        .map(|(c, _)| c.len_utf8())
        .sum()
}
