use std::ops::Range;

use crate::document::{BlockKind, Cut, Document, HeadingLevel, Point, Selection, TextRange, Tx};
use crate::id::{BlockId, StrokeId};
use crate::ink::{InkAnchor, InkColor, InkWidth, check_points};
use crate::marks::{Mark, MarkSet};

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
    /// A pen stroke, with its points relative to `anchor`'s origin. It
    /// paints above every stroke drawn before it.
    AddStroke {
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        points: Vec<[f32; 2]>,
    },
    /// The eraser or a lasso's `Delete`.
    RemoveStrokes {
        ids: Vec<StrokeId>,
    },
    /// A lasso move: each stroke gets a new anchor and new points.
    ReplaceStrokes {
        strokes: Vec<StrokePlacement>,
    },
}

/// Where a moved stroke now sits, in the form `Edit::AddStroke` takes.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokePlacement {
    pub id: StrokeId,
    pub anchor: InkAnchor,
    pub points: Vec<[f32; 2]>,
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
    /// Re-checks every position against `doc`, and every stroke's points.
    /// `None` when a position or stroke is gone or the points are empty or
    /// not finite.
    pub(crate) fn validated(self, doc: &Document) -> Option<Edit> {
        let range = |r: TextRange| doc.range(r.start(), r.end());
        let block = |id: BlockId| doc.block(id).map(|_| id);
        let stroke = |id: StrokeId| doc.stroke(id).map(|_| id);
        let points = |points: Vec<[f32; 2]>| check_points(&points).ok().map(|()| points);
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
        })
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
                tx.set_kind(ix, BlockKind::Check { done: !done });
            }
            standalone(at)
        }
        Edit::AddStroke {
            anchor,
            width,
            color,
            points,
        } => {
            tx.add_stroke(*anchor, *width, *color, points.clone());
            standalone(at)
        }
        Edit::RemoveStrokes { ids } => {
            for id in ids {
                tx.remove_stroke(*id);
            }
            standalone(at)
        }
        Edit::ReplaceStrokes { strokes } => {
            for placed in strokes {
                tx.place_stroke(placed.id, placed.anchor, placed.points.clone());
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
/// block keeps its id and kind and takes the last block's tail. Ink in the
/// removed text, removed blocks included, lands where the range started.
fn delete(tx: &mut Tx, range: TextRange) -> Point {
    let (start, end) = (range.start(), range.end());
    if start == end {
        return start;
    }
    let first = tx.ix(start.block);
    let last = tx.ix(end.block);
    if first == last {
        tx.remove_text(first, start.offset..end.offset);
        return start;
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
    start
}

/// Moves the block after `ix` onto the end of `ix` and returns the seam.
/// One of the two places characters cross blocks.
fn merge(tx: &mut Tx, ix: usize) -> Point {
    let next = tx.remove(ix + 1);
    let seam = Point {
        block: tx.block(ix).id(),
        offset: tx.block(ix).len(),
    };
    if tx.block(ix).kind() == BlockKind::Code {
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
/// block with the kind Enter would give it, so a code block's lines become
/// blocks outside code.
fn append_lines(tx: &mut Tx, ix: usize, cut: Cut) {
    let mut ix = ix;
    for (line_no, line) in cut.lines().into_iter().enumerate() {
        if line_no > 0 {
            ix = tx.insert_after(ix, continued(tx.block(ix).kind()));
        }
        tx.append(ix, line);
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
        tx.insert_text(ix, at.offset, text, MarkSet::EMPTY);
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
    let (kind, len) = (block.kind(), block.len());
    let on_empty_last_line = caret.offset == len && block.text().ends_with('\n');
    match kind {
        BlockKind::Code if on_empty_last_line => {
            tx.remove_text(ix, len - 1..len);
            let new = tx.insert_after(ix, BlockKind::Paragraph);
            Point {
                block: tx.block(new).id(),
                offset: 0,
            }
        }
        BlockKind::Code => {
            tx.insert_text(ix, caret.offset, "\n", MarkSet::EMPTY);
            Point {
                block: caret.block,
                offset: caret.offset + 1,
            }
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

/// Changes one block's kind. A code block's lines become blocks through
/// `append_lines`, and `points` inside it move to the block of their line.
fn set_kind(tx: &mut Tx, ix: usize, kind: BlockKind, points: &mut [Point]) {
    let block = tx.block(ix);
    let id = block.id();
    if block.kind() != BlockKind::Code || kind == BlockKind::Code || !block.text().contains('\n') {
        tx.set_kind(ix, kind);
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
        tx.set_mark(ix, bytes, mark, on);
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
    tx.remove_text(ix, 0..caret.offset);
    set_kind(tx, ix, kind, &mut []);
    Applied {
        selection: Selection::caret(Point {
            block: caret.block,
            offset: 0,
        }),
        class: Class::Standalone,
    }
}
