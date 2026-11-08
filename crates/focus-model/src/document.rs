use std::collections::HashSet;
use std::ops::Range;

use crate::id::{BlockId, SpaceId};
use crate::marks::{Mark, MarkSet, Marks};
use crate::order::OrderKey;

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
    Code,
}

/// One row of a document. Only a `Code` block's text contains `'\n'`, a
/// `Code` block has no marks, and `marks` tiles `text` on char boundaries.
/// `id` and `space` never change, so ink anchored to a block survives edits.
#[derive(Clone, PartialEq, Debug)]
pub struct Block {
    id: BlockId,
    space: SpaceId,
    order: OrderKey,
    kind: BlockKind,
    text: String,
    marks: Marks,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BlockError {
    NewlineOutsideCode,
    MarksInCode,
    MarksDontTileText,
}

impl Block {
    /// Rebuilds a stored block, checking every invariant.
    pub fn from_stored(
        id: BlockId,
        space: SpaceId,
        order: OrderKey,
        kind: BlockKind,
        text: String,
        marks: Marks,
    ) -> Result<Block, BlockError> {
        if kind != BlockKind::Code && text.contains('\n') {
            return Err(BlockError::NewlineOutsideCode);
        }
        if kind == BlockKind::Code && marks.runs().any(|(_, set)| !set.is_empty()) {
            return Err(BlockError::MarksInCode);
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
            order,
            kind,
            text,
            marks,
        })
    }

    pub fn id(&self) -> BlockId {
        self.id
    }

    pub fn space(&self) -> SpaceId {
        self.space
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

    pub(crate) fn len(&self) -> u32 {
        self.text.len() as u32
    }

    pub(crate) fn new(space: SpaceId, order: OrderKey, kind: BlockKind) -> Block {
        Block {
            id: BlockId::generate(),
            space,
            order,
            kind,
            text: String::new(),
            marks: Marks::default(),
        }
    }
}

impl Block {
    /// Text inserted into a code block gets no marks.
    pub(crate) fn insert(&mut self, at: u32, text: &str, set: MarkSet) {
        debug_assert!(
            self.kind == BlockKind::Code || !text.contains('\n'),
            "only code holds a line break"
        );
        let set = if self.kind == BlockKind::Code {
            MarkSet::EMPTY
        } else {
            set
        };
        self.text.insert_str(at as usize, text);
        self.marks.insert(at, text.len() as u32, set);
    }

    pub(crate) fn remove(&mut self, range: Range<u32>) {
        self.text
            .replace_range(range.start as usize..range.end as usize, "");
        self.marks.remove(range);
    }

    /// Keeps `..at` and returns the text and marks of `at..`.
    pub(crate) fn split_off(&mut self, at: u32) -> (String, Marks) {
        (self.text.split_off(at as usize), self.marks.split_off(at))
    }

    /// Text appended to a code block loses its marks.
    pub(crate) fn append(&mut self, text: String, marks: Marks) {
        let marks = if self.kind == BlockKind::Code {
            Marks::plain(text.len() as u32)
        } else {
            marks
        };
        self.text.push_str(&text);
        self.marks.append(marks);
    }

    /// Becoming a code block clears the marks.
    pub(crate) fn set_kind(&mut self, kind: BlockKind) {
        debug_assert!(
            kind == BlockKind::Code || !self.text.contains('\n'),
            "split a code block's lines before changing its kind"
        );
        if kind == BlockKind::Code {
            self.marks = Marks::plain(self.len());
        }
        self.kind = kind;
    }

    /// A code block takes no marks.
    pub(crate) fn set_mark(&mut self, range: Range<u32>, mark: Mark, on: bool) {
        if self.kind != BlockKind::Code {
            self.marks.set(range, mark, on);
        }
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
    Bullet,
    Number(u32),
    Check { done: bool },
}

/// The blocks of one Pages Space, sorted by `(order, id)`. Never empty: a
/// document with no stored blocks holds one unsaved empty paragraph, which
/// the first edit persists, so opening a Space writes nothing.
#[derive(Clone, PartialEq, Debug)]
pub struct Document {
    space: SpaceId,
    slots: Vec<Slot>,
    next_rev: u64,
    /// The empty paragraph of a document with no stored blocks.
    unsaved: Option<BlockId>,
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
}

impl Document {
    /// Rebuilds a stored document. Every block must name `space`, and ids
    /// and order keys must be unique.
    pub fn from_stored(space: SpaceId, mut blocks: Vec<Block>) -> Result<Document, DocumentError> {
        if blocks.is_empty() {
            return Ok(Document::empty(space));
        }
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
        Ok(Document {
            space,
            next_rev: slots.len() as u64,
            slots,
            unsaved: None,
        })
    }

    pub(crate) fn empty(space: SpaceId) -> Document {
        let block = Block::new(space, OrderKey::first(), BlockKind::Paragraph);
        Document {
            space,
            unsaved: Some(block.id),
            slots: vec![Slot { block, rev: Rev(0) }],
            next_rev: 1,
        }
    }

    pub fn space(&self) -> SpaceId {
        self.space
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

    pub fn start(&self) -> Point {
        Point {
            block: self.slots[0].block.id,
            offset: 0,
        }
    }

    pub fn end(&self) -> Point {
        let last = &self.slots[self.slots.len() - 1].block;
        Point {
            block: last.id,
            offset: last.len(),
        }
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
    pub fn text_in(&self, range: TextRange) -> String {
        let (Some(first), Some(last)) = (
            self.index_of(range.start.block),
            self.index_of(range.end.block),
        ) else {
            return String::new();
        };
        let mut out = String::new();
        for ix in first..=last {
            let text = &self.slots[ix].block.text;
            let from = if ix == first {
                range.start.offset as usize
            } else {
                0
            };
            let to = if ix == last {
                range.end.offset as usize
            } else {
                text.len()
            };
            if ix > first {
                out.push('\n');
            }
            out.push_str(&text[from..to]);
        }
        out
    }

    /// The marks text typed at `at` takes.
    pub fn inherited_marks(&self, at: Point) -> MarkSet {
        self.block(at.block)
            .map_or(MarkSet::EMPTY, |block| block.marks.inherited_at(at.offset))
    }

    /// One marker per block, in order. Each run of consecutive `Numbered`
    /// blocks counts from 1, and any other block restarts the count.
    pub fn markers(&self) -> Vec<Marker> {
        let mut number = 0;
        self.slots
            .iter()
            .map(|slot| {
                if slot.block.kind == BlockKind::Numbered {
                    number += 1;
                    return Marker::Number(number);
                }
                number = 0;
                match slot.block.kind {
                    BlockKind::Bulleted => Marker::Bullet,
                    BlockKind::Check { done } => Marker::Check { done },
                    _ => Marker::None,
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
            - 1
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
    /// down, and one past the end is the end.
    pub fn from_utf16(&self, offset: usize) -> Point {
        let mut rest = offset;
        for slot in &self.slots {
            let text = &slot.block.text;
            let len = utf16_len(text);
            if rest <= len {
                return Point {
                    block: slot.block.id,
                    offset: byte_offset(text, rest) as u32,
                };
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

    pub(crate) fn slot_mut(&mut self, ix: usize) -> &mut Block {
        &mut self.slots[ix].block
    }

    /// Inserts at the sorted position and returns its index.
    pub(crate) fn insert_slot(&mut self, block: Block) -> usize {
        let ix = self
            .slots
            .partition_point(|slot| (&slot.block.order, slot.block.id) < (&block.order, block.id));
        let rev = self.fresh_rev();
        self.slots.insert(ix, Slot { block, rev });
        ix
    }

    pub(crate) fn remove_slot(&mut self, ix: usize) -> Block {
        self.slots.remove(ix).block
    }

    pub(crate) fn bump(&mut self, ix: usize) {
        self.slots[ix].rev = self.fresh_rev();
    }

    pub(crate) fn take_unsaved(&mut self) -> Option<BlockId> {
        self.unsaved.take()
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
            OrderKey::from_bytes(order.to_vec()).unwrap(),
            kind,
            text.into(),
            Marks::plain(text.len() as u32),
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
    fn from_stored_checks_block_invariants() {
        let make = |kind, text: &str, marks| {
            Block::from_stored(id(1), space(), OrderKey::first(), kind, text.into(), marks)
                .map(|b| b.text().to_owned())
        };
        let bold = |len| {
            let mut marks = Marks::plain(len);
            marks.set(0..len, Mark::Bold, true);
            marks
        };
        assert_eq!(
            make(BlockKind::Paragraph, "a\nb", Marks::plain(3)),
            Err(BlockError::NewlineOutsideCode),
            "a line break outside code"
        );
        assert_eq!(
            make(BlockKind::Code, "a\nb", Marks::plain(3)),
            Ok("a\nb".into()),
            "a line break in code"
        );
        assert_eq!(
            make(BlockKind::Code, "ab", bold(2)),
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
        let doc = Document::from_stored(
            space(),
            vec![
                block(3, &[0x90], BlockKind::Paragraph, "c"),
                block(2, &[0x88], BlockKind::Paragraph, "b"),
                block(1, &[0x80], BlockKind::Paragraph, "a"),
            ],
        )
        .unwrap();
        assert_eq!(texts(&doc), ["a", "b", "c"], "sorted by order");
        assert_eq!(
            Document::from_stored(
                space(),
                vec![
                    block(2, &[0x80], BlockKind::Paragraph, "b"),
                    block(1, &[0x80], BlockKind::Paragraph, "a")
                ]
            ),
            Err(DocumentError::DuplicateOrder(id(1))),
            "a repeated order key"
        );

        let other = Block::from_stored(
            id(4),
            SpaceId::from_bytes(&[2; 16]).unwrap(),
            OrderKey::first(),
            BlockKind::Paragraph,
            String::new(),
            Marks::default(),
        )
        .unwrap();
        assert_eq!(
            Document::from_stored(space(), vec![other]),
            Err(DocumentError::WrongSpace(id(4))),
            "a block of another Space"
        );
        assert_eq!(
            Document::from_stored(
                space(),
                vec![
                    block(1, &[0x80], BlockKind::Paragraph, "a"),
                    block(1, &[0x90], BlockKind::Paragraph, "a")
                ]
            ),
            Err(DocumentError::DuplicateId(id(1))),
            "a repeated id"
        );
    }

    #[test]
    fn no_stored_blocks_is_one_empty_paragraph() {
        let doc = Document::from_stored(space(), vec![]).unwrap();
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
    }

    #[test]
    fn clamp_and_range_validate_points() {
        let doc = Document::from_stored(
            space(),
            vec![
                block(1, &[0x80], BlockKind::Paragraph, "aé"),
                block(2, &[0x90], BlockKind::Paragraph, "xyz"),
            ],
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
        let doc = Document::from_stored(space(), blocks).unwrap();
        assert_eq!(
            doc.markers(),
            vec![
                Marker::Number(1),
                Marker::Number(2),
                Marker::None,
                Marker::Number(1),
                Marker::Bullet,
                Marker::Check { done: true },
                Marker::Number(1),
                Marker::Number(2),
                Marker::None,
            ],
            "an empty paragraph restarts the count"
        );
    }

    #[test]
    fn utf16_offsets_round_trip() {
        let doc = Document::from_stored(
            space(),
            vec![
                block(1, &[0x10], BlockKind::Paragraph, "ab"),
                block(2, &[0x20], BlockKind::Paragraph, "é漢"),
                block(3, &[0x30], BlockKind::Paragraph, "😀x"),
                block(4, &[0x40], BlockKind::Code, "a\nb"),
            ],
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
            assert_eq!(doc.from_utf16(utf16), point, "{utf16} from UTF-16");
        }
        assert_eq!(doc.from_utf16(7), at(3, 0), "inside a surrogate pair");
        assert_eq!(doc.from_utf16(99), at(4, 3), "past the end");
        assert_eq!(
            doc.to_utf16(at(9, 1)),
            13,
            "a missing block maps to the end"
        );
    }
}
