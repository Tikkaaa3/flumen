//! A note page's shown text as one string of lines, the way Vim sees a
//! buffer: each block is a line, a code block's or callout's own lines are
//! lines too, and a `'\n'` stands between blocks. Positions are byte
//! offsets into it, always on a grapheme's edge.

use std::ops::Range;

use flumen_model::{BlockId, Document, Point};
use unicode_segmentation::UnicodeSegmentation;

use crate::editor::motion::shown_len;

/// Where one block's shown text sits in the flat string.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Span {
    pub block: BlockId,
    pub at: usize,
    pub len: usize,
}

impl Span {
    pub fn end(&self) -> usize {
        self.at + self.len
    }
}

#[derive(Debug)]
pub struct Flat {
    pub text: String,
    pub spans: Vec<Span>,
    /// Each grapheme's start, so moves step whole characters.
    starts: Vec<usize>,
}

/// What kind of character a word motion sees.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Blank,
    Word,
    Punct,
}

impl Flat {
    pub fn of(doc: &Document, blocks: Range<usize>) -> Flat {
        let mut text = String::new();
        let mut spans = vec![];
        for ix in blocks {
            let Some(block) = doc.get(ix) else {
                break;
            };
            if !spans.is_empty() {
                text.push('\n');
            }
            let len = shown_len(block) as usize;
            spans.push(Span {
                block: block.id(),
                at: text.len(),
                len,
            });
            text.push_str(&block.text()[..len]);
        }
        let starts = text.grapheme_indices(true).map(|(at, _)| at).collect();
        Flat {
            text,
            spans,
            starts,
        }
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// The span `at` falls in: a `'\n'` between blocks ends the block
    /// before it.
    pub fn span_of(&self, at: usize) -> Span {
        let ix = self.spans.partition_point(|span| span.at <= at);
        self.spans[ix.saturating_sub(1)]
    }

    pub fn point(&self, at: usize) -> Point {
        let span = self.span_of(at.min(self.len()));
        Point {
            block: span.block,
            offset: (at.saturating_sub(span.at)).min(span.len) as u32,
        }
    }

    /// `None` for a block outside the string.
    pub fn at(&self, point: Point) -> Option<usize> {
        let span = self.spans.iter().find(|span| span.block == point.block)?;
        Some(self.snap(span.at + (point.offset as usize).min(span.len)))
    }

    /// `at` moved back to a grapheme's start.
    pub fn snap(&self, at: usize) -> usize {
        if at >= self.len() {
            return self.len();
        }
        let ix = self.starts.partition_point(|start| *start <= at);
        self.starts[ix.saturating_sub(1)]
    }

    /// The grapheme after the one at `at`, or the end.
    pub fn next(&self, at: usize) -> usize {
        let ix = self.starts.partition_point(|start| *start <= at);
        self.starts.get(ix).copied().unwrap_or(self.len())
    }

    /// The grapheme before `at`, or 0.
    pub fn prev(&self, at: usize) -> usize {
        let ix = self.starts.partition_point(|start| *start < at);
        ix.checked_sub(1).map_or(0, |ix| self.starts[ix])
    }

    /// The grapheme at `at`, empty at the end.
    pub fn grapheme(&self, at: usize) -> &str {
        &self.text[at.min(self.len())..self.next(at)]
    }

    pub fn class(&self, at: usize, big: bool) -> Class {
        let Some(c) = self.text[at.min(self.len())..].chars().next() else {
            return Class::Blank;
        };
        match c {
            c if c.is_whitespace() => Class::Blank,
            _ if big => Class::Word,
            c if c.is_alphanumeric() || c == '_' => Class::Word,
            _ => Class::Punct,
        }
    }

    pub fn line_start(&self, at: usize) -> usize {
        self.text[..at.min(self.len())]
            .rfind('\n')
            .map_or(0, |n| n + 1)
    }

    /// Where the line holding `at` ends, before its `'\n'`.
    pub fn line_end(&self, at: usize) -> usize {
        let at = at.min(self.len());
        self.text[at..].find('\n').map_or(self.len(), |n| at + n)
    }

    pub fn is_line_start(&self, at: usize) -> bool {
        at == 0 || self.text.as_bytes().get(at - 1) == Some(&b'\n')
    }

    pub fn is_empty_line(&self, at: usize) -> bool {
        self.line_start(at) == self.line_end(at)
    }

    /// The last character of the line, where Normal's caret may go
    /// furthest, or the line's start when it is empty.
    pub fn last_char(&self, at: usize) -> usize {
        let (start, end) = (self.line_start(at), self.line_end(at));
        match end > start {
            true => self.prev(end),
            false => start,
        }
    }

    /// The line's first character that isn't a space or a tab.
    pub fn first_blank_free(&self, at: usize) -> usize {
        let (start, end) = (self.line_start(at), self.line_end(at));
        let skipped = self.text[start..end]
            .find(|c: char| c != ' ' && c != '\t')
            .unwrap_or(end - start);
        start + skipped
    }

    /// The line `lines` after (or before, when negative) the one at `at`,
    /// by its start, kept within the string.
    pub fn line_by(&self, at: usize, lines: isize) -> usize {
        let mut start = self.line_start(at);
        if lines >= 0 {
            for _ in 0..lines {
                let end = self.line_end(start);
                if end >= self.len() {
                    break;
                }
                start = end + 1;
            }
        } else {
            for _ in 0..lines.unsigned_abs() {
                if start == 0 {
                    break;
                }
                start = self.line_start(start - 1);
            }
        }
        start
    }

    pub fn last_line(&self) -> usize {
        self.line_start(self.len())
    }

    /// The start of line `n`, from 0, or of the last line.
    pub fn line_at(&self, n: usize) -> usize {
        self.line_by(0, n.min(isize::MAX as usize) as isize)
    }
}
