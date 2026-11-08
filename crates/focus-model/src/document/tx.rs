//! The only way to change a document. A child of `document`, so it alone
//! reaches the block and stroke mutators, and every text edit moves the
//! anchors in it the same way.

use std::collections::HashSet;
use std::ops::Range;

use super::{Block, BlockKind, Document, Point};
use crate::id::{BlockId, StrokeId};
use crate::ink::{InkAnchor, InkColor, InkWidth, Stroke};
use crate::marks::{Mark, MarkSet, Marks};
use crate::order::OrderKey;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum RecordId {
    Block(BlockId),
    Stroke(StrokeId),
}

/// The state of a record before a change touched it, `None` for one that
/// didn't exist.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Record {
    Block(BlockId, Option<Block>),
    Stroke(StrokeId, Option<Stroke>),
}

impl Record {
    pub(crate) fn id(&self) -> RecordId {
        match self {
            Record::Block(id, _) => RecordId::Block(*id),
            Record::Stroke(id, _) => RecordId::Stroke(*id),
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
        }
    }
}

/// Text lifted out of a block with the strokes anchored in it, at offsets
/// from the start of the text. Only `Tx::append` puts it back.
#[must_use]
pub(crate) struct Cut {
    text: String,
    marks: Marks,
    anchors: Vec<(StrokeId, u32)>,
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
                }
            })
            .collect();
        for (id, at) in anchors {
            let line = starts.partition_point(|start| *start <= at) - 1;
            lines[line].anchors.push((id, at - starts[line]));
        }
        lines
    }
}

/// Records each record's state on first touch, so no block or stroke can
/// change without being persisted and undoable.
pub(crate) struct Tx<'d> {
    doc: &'d mut Document,
    before: Records,
    seen: HashSet<RecordId>,
}

impl<'d> Tx<'d> {
    pub(crate) fn new(doc: &'d mut Document) -> Tx<'d> {
        Tx {
            doc,
            before: vec![],
            seen: HashSet::new(),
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

    fn block_mut(&mut self, ix: usize) -> &mut Block {
        self.touch_block(self.block(ix).id());
        self.doc.slot_mut(ix)
    }

    /// The one place a text edit moves an anchor.
    fn reanchor(&mut self, id: StrokeId, to: Point) {
        self.touch_stroke(id);
        self.doc.set_anchor(id, to);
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
    fn lift_anchors(&mut self, block: BlockId, from: u32) -> Vec<(StrokeId, u32)> {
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

    /// A new empty block right after `ix`, keyed between it and the next.
    pub(crate) fn insert_after(&mut self, ix: usize, kind: BlockKind) -> usize {
        let order = OrderKey::between(
            Some(self.block(ix).order()),
            self.doc.get(ix + 1).map(Block::order),
        );
        self.insert(Block::new(self.doc.space(), order, kind))
    }

    /// A new empty block right before `ix`, keyed between it and the previous.
    pub(crate) fn insert_before(&mut self, ix: usize, kind: BlockKind) -> usize {
        let order = OrderKey::between(
            ix.checked_sub(1).map(|prev| self.block(prev).order()),
            Some(self.block(ix).order()),
        );
        self.insert(Block::new(self.doc.space(), order, kind))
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
        }
    }

    /// Puts a cut at the end of `ix`, and its anchors with it.
    pub(crate) fn append(&mut self, ix: usize, cut: Cut) {
        let Cut {
            text,
            marks,
            anchors,
        } = cut;
        let len = self.block(ix).len();
        self.block_mut(ix).append(text, marks);
        let block = self.block(ix).id();
        for (id, at) in anchors {
            self.reanchor(
                id,
                Point {
                    block,
                    offset: len + at,
                },
            );
        }
    }

    /// Removes block `ix` and lifts out all of its text and anchors.
    pub(crate) fn remove(&mut self, ix: usize) -> Cut {
        let id = self.block(ix).id();
        self.touch_block(id);
        let anchors = self.lift_anchors(id, 0);
        let (text, marks) = self.doc.remove_slot(ix).split_off(0);
        Cut {
            text,
            marks,
            anchors,
        }
    }

    pub(crate) fn set_kind(&mut self, ix: usize, kind: BlockKind) {
        self.block_mut(ix).set_kind(kind);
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
    ) {
        let stroke = Stroke::new(
            self.doc.space(),
            anchor,
            width,
            color,
            self.doc.take_seq(),
            points,
        );
        self.touch_stroke(stroke.id());
        self.doc.put_stroke(stroke);
    }

    pub(crate) fn remove_stroke(&mut self, id: StrokeId) {
        self.touch_stroke(id);
        self.doc.take_stroke(id);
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
        }
    }

    /// The before-states of the records that really changed, in first-touch
    /// order. Gives each changed block a fresh `Rev`.
    pub(crate) fn finish(self) -> Records {
        let Tx { doc, before, .. } = self;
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
