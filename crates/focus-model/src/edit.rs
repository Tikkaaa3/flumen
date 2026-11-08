use std::collections::HashSet;
use std::ops::Range;

use crate::document::{Block, BlockKind, Document, HeadingLevel, Point, Selection, TextRange};
use crate::id::BlockId;
use crate::marks::{Mark, MarkSet};
use crate::order::OrderKey;

/// One user intent. The view turns geometry, graphemes, and words into
/// explicit ranges. What an intent does to blocks is decided here.
#[derive(Clone, PartialEq, Debug)]
pub enum Edit {
    /// Replaces `range` with `text`. Outside a code block each `'\n'` starts
    /// a new block.
    Insert {
        range: TextRange,
        text: String,
        marks: MarkSet,
        by: InsertBy,
    },
    Delete {
        range: TextRange,
        by: DeleteBy,
    },
    /// Enter, replacing `range` first.
    Break {
        range: TextRange,
    },
    /// Backspace with the caret at offset 0 of `block`.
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
    ToggleDone {
        block: BlockId,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InsertBy {
    Typing,
    /// Starts an IME composition.
    Composition,
    /// Replaces the composition in progress: the next reading, a conversion,
    /// the commit, or a cancel. It joins the composition's undo step however
    /// long the person took to pick a candidate.
    CompositionUpdate,
    Paste,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeleteBy {
    Char,
    Word,
    Selection,
}

impl Edit {
    /// Re-checks every position against `doc`. `None` when one is gone.
    pub(crate) fn validated(self, doc: &Document) -> Option<Edit> {
        let range = |r: TextRange| doc.range(r.start(), r.end());
        let block = |id: BlockId| doc.block(id).map(|_| id);
        Some(match self {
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
            Edit::BackspaceAtStart { block: b } => Edit::BackspaceAtStart { block: block(b)? },
            Edit::SetKind { range: r, kind } => Edit::SetKind {
                range: range(r)?,
                kind,
            },
            Edit::ToggleMark { range: r, mark } => Edit::ToggleMark {
                range: range(r)?,
                mark,
            },
            Edit::ToggleDone { block: b } => Edit::ToggleDone { block: block(b)? },
        })
    }
}

/// The state of every block a change touched before it touched it, `None`
/// for a block that didn't exist.
pub(crate) type Records = Vec<(BlockId, Option<Block>)>;

/// The only way to change a block. It records each block's state on first
/// touch, so no block can change without being persisted and undoable.
pub(crate) struct Tx<'d> {
    doc: &'d mut Document,
    before: Records,
    seen: HashSet<BlockId>,
}

impl<'d> Tx<'d> {
    pub(crate) fn new(doc: &'d mut Document) -> Tx<'d> {
        Tx {
            doc,
            before: vec![],
            seen: HashSet::new(),
        }
    }

    fn ix(&self, id: BlockId) -> usize {
        self.doc
            .index_of(id)
            .expect("edit positions are validated and track the blocks they create")
    }

    fn block(&self, ix: usize) -> &Block {
        self.doc.get(ix).expect("a block index from this Tx")
    }

    fn capture(&mut self, id: BlockId, state: Option<Block>) {
        if self.seen.insert(id) {
            self.before.push((id, state));
        }
    }

    fn block_mut(&mut self, ix: usize) -> &mut Block {
        let block = self.block(ix);
        if !self.seen.contains(&block.id()) {
            let state = Some(block.clone());
            self.capture(block.id(), state);
        }
        self.doc.slot_mut(ix)
    }

    /// A new empty block right after `ix`, keyed between it and the next.
    fn insert_after(&mut self, ix: usize, kind: BlockKind) -> usize {
        let order = OrderKey::between(
            Some(self.block(ix).order()),
            self.doc.get(ix + 1).map(Block::order),
        );
        self.insert(Block::new(self.doc.space(), order, kind))
    }

    /// A new empty block right before `ix`, keyed between it and the previous.
    fn insert_before(&mut self, ix: usize, kind: BlockKind) -> usize {
        let order = OrderKey::between(
            ix.checked_sub(1).map(|prev| self.block(prev).order()),
            Some(self.block(ix).order()),
        );
        self.insert(Block::new(self.doc.space(), order, kind))
    }

    fn insert(&mut self, block: Block) -> usize {
        self.capture(block.id(), None);
        self.doc.insert_slot(block)
    }

    fn remove(&mut self, ix: usize) -> Block {
        let block = self.block(ix).clone();
        self.capture(block.id(), Some(block));
        self.doc.remove_slot(ix)
    }

    /// Puts a block back exactly as recorded, or removes it for `None`.
    pub(crate) fn restore(&mut self, id: BlockId, record: Option<Block>) {
        let current = self.doc.index_of(id);
        self.capture(id, current.map(|ix| self.block(ix).clone()));
        if let Some(ix) = current {
            self.doc.remove_slot(ix);
        }
        if let Some(block) = record {
            self.doc.insert_slot(block);
        }
    }

    /// The before-states of the blocks that really changed, in first-touch
    /// order. Gives each changed block a fresh `Rev`.
    pub(crate) fn finish(self) -> Records {
        let Tx { doc, before, .. } = self;
        let mut changed: Records = before
            .into_iter()
            .filter(|(id, state)| doc.block(*id) != state.as_ref())
            .collect();
        if !changed.is_empty()
            && let Some(id) = doc.take_unsaved()
            && !changed.iter().any(|(changed, _)| *changed == id)
            && let Some(block) = doc.block(id)
        {
            changed.push((id, Some(block.clone())));
        }
        for (id, _) in &changed {
            if let Some(ix) = doc.index_of(*id) {
                doc.bump(ix);
            }
        }
        changed
    }
}

/// What an applied edit tells history and the caller.
pub(crate) struct Applied {
    pub(crate) selection: Selection,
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
    Standalone,
}

/// Applies one validated edit. The caller learns from `Tx::finish` whether
/// anything changed.
pub(crate) fn apply(tx: &mut Tx, at: Selection, edit: &Edit) -> Applied {
    let standalone = |selection| Applied {
        selection,
        class: Class::Standalone,
    };
    match edit {
        Edit::Insert {
            range,
            text,
            marks,
            by,
        } => {
            let text = clean(text);
            let caret = delete(tx, *range);
            let end = place_text(tx, caret, &text, *marks);
            let class = match by {
                InsertBy::Typing => Class::Typing {
                    starts_blank: text.starts_with(char::is_whitespace),
                    ends_blank: text.ends_with(char::is_whitespace),
                },
                InsertBy::Composition => Class::Composition,
                InsertBy::CompositionUpdate => Class::CompositionUpdate,
                InsertBy::Paste => Class::Standalone,
            };
            Applied {
                selection: Selection::caret(end),
                class,
            }
        }
        Edit::Delete { range, by } => {
            let caret = Selection::caret(delete(tx, *range));
            let one_block = range.start().block == range.end().block;
            Applied {
                selection: caret,
                class: if *by == DeleteBy::Char && one_block {
                    Class::DeleteChar
                } else {
                    Class::Standalone
                },
            }
        }
        Edit::Break { range } => standalone(Selection::caret(enter(tx, *range))),
        Edit::BackspaceAtStart { block } => {
            let ix = tx.ix(*block);
            standalone(match tx.block(ix).kind() {
                BlockKind::Paragraph if ix == 0 => at,
                BlockKind::Paragraph => Selection::caret(merge(tx, ix - 1)),
                _ => {
                    set_kind(tx, ix, BlockKind::Paragraph, &mut []);
                    Selection::caret(Point {
                        block: *block,
                        offset: 0,
                    })
                }
            })
        }
        Edit::SetKind { range, kind } => {
            let first = tx.ix(range.start().block);
            let last = tx.ix(range.end().block);
            let ids: Vec<BlockId> = (first..=last).map(|ix| tx.block(ix).id()).collect();
            let mut points = [at.anchor, at.head];
            for id in ids {
                let ix = tx.ix(id);
                set_kind(tx, ix, *kind, &mut points);
            }
            standalone(Selection {
                anchor: points[0],
                head: points[1],
            })
        }
        Edit::ToggleMark { range, mark } => {
            toggle_mark(tx, *range, *mark);
            standalone(at)
        }
        Edit::ToggleDone { block } => {
            let ix = tx.ix(*block);
            if let BlockKind::Check { done } = tx.block(ix).kind() {
                tx.block_mut(ix).set_kind(BlockKind::Check { done: !done });
            }
            standalone(at)
        }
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
        BlockKind::Bulleted | BlockKind::Numbered => kind,
        BlockKind::Check { .. } => BlockKind::Check { done: false },
        BlockKind::Paragraph | BlockKind::Heading(_) | BlockKind::Code => BlockKind::Paragraph,
    }
}

/// Removes `range` and returns where it started. Across blocks, the first
/// block keeps its id and kind and takes the last block's tail.
fn delete(tx: &mut Tx, range: TextRange) -> Point {
    let (start, end) = (range.start(), range.end());
    if start == end {
        return start;
    }
    let first = tx.ix(start.block);
    let last = tx.ix(end.block);
    if first == last {
        tx.block_mut(first).remove(start.offset..end.offset);
        return start;
    }
    tx.block_mut(last).remove(0..end.offset);
    let len = tx.block(first).len();
    tx.block_mut(first).remove(start.offset..len);
    for ix in (first + 1..last).rev() {
        tx.remove(ix);
    }
    merge(tx, first);
    start
}

/// Moves the block after `ix` onto the end of `ix` and returns the seam.
/// One of the two places characters cross blocks.
fn merge(tx: &mut Tx, ix: usize) -> Point {
    let (text, marks) = tx.remove(ix + 1).split_off(0);
    let seam = Point {
        block: tx.block(ix).id(),
        offset: tx.block(ix).len(),
    };
    if text.contains('\n') && tx.block(ix).kind() != BlockKind::Code {
        place_text(tx, seam, &text, MarkSet::EMPTY);
    } else {
        tx.block_mut(ix).append(text, marks);
    }
    seam
}

/// Moves `at..` into a new block of `kind` after it and returns the start of
/// that block. The other place characters cross blocks.
fn split(tx: &mut Tx, at: Point, kind: BlockKind) -> Point {
    let ix = tx.ix(at.block);
    let (text, marks) = tx.block_mut(ix).split_off(at.offset);
    let new = tx.insert_after(ix, kind);
    tx.block_mut(new).append(text, marks);
    Point {
        block: tx.block(new).id(),
        offset: 0,
    }
}

/// Inserts text at `at` and returns its end. Outside a code block each
/// `'\n'` starts a new block with the kind Enter would give it.
fn place_text(tx: &mut Tx, at: Point, text: &str, marks: MarkSet) -> Point {
    if text.is_empty() {
        return at;
    }
    let ix = tx.ix(at.block);
    if tx.block(ix).kind() == BlockKind::Code {
        tx.block_mut(ix).insert(at.offset, text, MarkSet::EMPTY);
        return Point {
            block: at.block,
            offset: at.offset + text.len() as u32,
        };
    }
    let mut caret = at;
    for (line_no, line) in text.split('\n').enumerate() {
        if line_no > 0 {
            let kind = continued(tx.block(tx.ix(caret.block)).kind());
            caret = split(tx, caret, kind);
        }
        let ix = tx.ix(caret.block);
        tx.block_mut(ix).insert(caret.offset, line, marks);
        caret.offset += line.len() as u32;
    }
    caret
}

/// Enter. Returns the new caret.
fn enter(tx: &mut Tx, range: TextRange) -> Point {
    let caret = delete(tx, range);
    let ix = tx.ix(caret.block);
    let block = tx.block(ix);
    let (kind, len) = (block.kind(), block.len());
    let on_empty_last_line = caret.offset == len && block.text().ends_with('\n');
    match kind {
        BlockKind::Code if on_empty_last_line => {
            tx.block_mut(ix).remove(len - 1..len);
            let new = tx.insert_after(ix, BlockKind::Paragraph);
            Point {
                block: tx.block(new).id(),
                offset: 0,
            }
        }
        BlockKind::Code => {
            tx.block_mut(ix).insert(caret.offset, "\n", MarkSet::EMPTY);
            Point {
                block: caret.block,
                offset: caret.offset + 1,
            }
        }
        _ if len == 0 && kind != BlockKind::Paragraph => {
            tx.block_mut(ix).set_kind(BlockKind::Paragraph);
            caret
        }
        _ if caret.offset == 0 && len > 0 => {
            tx.insert_before(ix, continued(kind));
            caret
        }
        _ => split(tx, caret, continued(kind)),
    }
}

/// Changes one block's kind. A code block's lines become blocks through
/// `place_text`, and `points` inside it move to the block of their line.
fn set_kind(tx: &mut Tx, ix: usize, kind: BlockKind, points: &mut [Point]) {
    let block = tx.block(ix);
    let id = block.id();
    if block.kind() != BlockKind::Code || kind == BlockKind::Code || !block.text().contains('\n') {
        tx.block_mut(ix).set_kind(kind);
        return;
    }
    let (text, _) = tx.block_mut(ix).split_off(0);
    tx.block_mut(ix).set_kind(kind);
    place_text(
        tx,
        Point {
            block: id,
            offset: 0,
        },
        &text,
        MarkSet::EMPTY,
    );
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

fn toggle_mark(tx: &mut Tx, range: TextRange, mark: Mark) {
    let first = tx.ix(range.start().block);
    let last = tx.ix(range.end().block);
    let segments: Vec<(usize, Range<u32>)> = (first..=last)
        .filter(|ix| tx.block(*ix).kind() != BlockKind::Code)
        .map(|ix| {
            let start = if ix == first { range.start().offset } else { 0 };
            let end = if ix == last {
                range.end().offset
            } else {
                tx.block(ix).len()
            };
            (ix, start..end)
        })
        .filter(|(_, bytes)| !bytes.is_empty())
        .collect();
    let on = !segments
        .iter()
        .all(|(ix, bytes)| tx.block(*ix).marks().covers(bytes.clone(), mark));
    for (ix, bytes) in segments {
        tx.block_mut(ix).set_mark(bytes, mark, on);
    }
}

/// The kind a Markdown prefix typed into a paragraph asks for. It fires
/// after one typed character, when the text before the caret is exactly the
/// prefix.
pub(crate) fn shortcut(doc: &Document, edit: &Edit, caret: Point) -> Option<BlockKind> {
    let Edit::Insert {
        text,
        by: InsertBy::Typing,
        ..
    } = edit
    else {
        return None;
    };
    let block = doc.block(caret.block)?;
    if clean(text).chars().count() != 1 || block.kind() != BlockKind::Paragraph {
        return None;
    }
    Some(match &block.text()[..caret.offset as usize] {
        "# " => BlockKind::Heading(HeadingLevel::One),
        "## " => BlockKind::Heading(HeadingLevel::Two),
        "### " => BlockKind::Heading(HeadingLevel::Three),
        "- " => BlockKind::Bulleted,
        "1. " => BlockKind::Numbered,
        "[] " | "[ ] " => BlockKind::Check { done: false },
        "```" => BlockKind::Code,
        _ => return None,
    })
}

/// Removes the prefix before `caret` and gives the block `kind`.
pub(crate) fn apply_shortcut(tx: &mut Tx, caret: Point, kind: BlockKind) -> Applied {
    let ix = tx.ix(caret.block);
    tx.block_mut(ix).remove(0..caret.offset);
    set_kind(tx, ix, kind, &mut []);
    Applied {
        selection: Selection::caret(Point {
            block: caret.block,
            offset: 0,
        }),
        class: Class::Standalone,
    }
}
