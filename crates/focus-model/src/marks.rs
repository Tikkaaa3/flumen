use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Mark {
    Bold,
    Italic,
    Code,
}

impl Mark {
    pub const ALL: [Mark; 3] = [Mark::Bold, Mark::Italic, Mark::Code];

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// A set of marks, one bit each.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct MarkSet(u8);

impl MarkSet {
    pub const EMPTY: MarkSet = MarkSet(0);

    pub fn contains(self, mark: Mark) -> bool {
        self.0 & mark.bit() != 0
    }

    pub fn with(self, mark: Mark, on: bool) -> MarkSet {
        if on {
            MarkSet(self.0 | mark.bit())
        } else {
            MarkSet(self.0 & !mark.bit())
        }
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = Mark> {
        Mark::ALL
            .into_iter()
            .filter(move |mark| self.contains(*mark))
    }
}

/// The stored shape of a mark, over the byte range `start..end` of a block's
/// text. Only the store boundary uses it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MarkSpan {
    pub start: u32,
    pub end: u32,
    pub mark: Mark,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MarksError {
    Empty(MarkSpan),
    OutOfRange(MarkSpan),
    NotCharBoundary(MarkSpan),
}

/// Style runs that tile a block's text. Run lengths sum to the text length,
/// no run is empty, and neighbouring runs have different sets. Each run maps
/// to one GPUI `TextRun`, and a block split or merge is a slice or a concat.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Marks {
    runs: Vec<Run>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Run {
    len: u32,
    set: MarkSet,
}

impl Marks {
    /// Builds the runs for `text` from stored spans. Overlapping or touching
    /// spans of one mark merge.
    pub fn from_spans(text: &str, spans: &[MarkSpan]) -> Result<Marks, MarksError> {
        let mut marks = Marks::plain(text.len() as u32);
        for span in spans {
            if span.start >= span.end {
                return Err(MarksError::Empty(*span));
            }
            if span.end as usize > text.len() {
                return Err(MarksError::OutOfRange(*span));
            }
            if !text.is_char_boundary(span.start as usize)
                || !text.is_char_boundary(span.end as usize)
            {
                return Err(MarksError::NotCharBoundary(*span));
            }
            marks.set(span.start..span.end, span.mark, true);
        }
        Ok(marks)
    }

    /// Spans sorted by mark, then start, with no two of one mark touching.
    pub fn spans(&self) -> Vec<MarkSpan> {
        let mut spans = vec![];
        for mark in Mark::ALL {
            let mut open: Option<MarkSpan> = None;
            for (range, set) in self.runs() {
                match (&mut open, set.contains(mark)) {
                    (Some(span), true) => span.end = range.end,
                    (None, true) => {
                        open = Some(MarkSpan {
                            start: range.start,
                            end: range.end,
                            mark,
                        })
                    }
                    (_, false) => spans.extend(open.take()),
                }
            }
            spans.extend(open);
        }
        spans
    }

    /// Byte range and set of each run, in order, covering the text.
    pub fn runs(&self) -> impl Iterator<Item = (Range<u32>, MarkSet)> + '_ {
        self.runs.iter().scan(0, |start, run| {
            let range = *start..*start + run.len;
            *start = range.end;
            Some((range, run.set))
        })
    }

    /// The marks text typed at `offset` takes: those of the character before
    /// it, or of the first character at offset 0.
    pub fn inherited_at(&self, offset: u32) -> MarkSet {
        let probe = offset.saturating_sub(1);
        self.runs()
            .find(|(range, _)| range.contains(&probe))
            .map_or(MarkSet::EMPTY, |(_, set)| set)
    }

    /// Whether every byte of a non-empty `range` has `mark`.
    pub fn covers(&self, range: Range<u32>, mark: Mark) -> bool {
        !range.is_empty()
            && self
                .runs()
                .filter(|(run, _)| run.start < range.end && range.start < run.end)
                .all(|(_, set)| set.contains(mark))
    }

    pub(crate) fn plain(len: u32) -> Marks {
        let mut marks = Marks {
            runs: vec![Run {
                len,
                set: MarkSet::EMPTY,
            }],
        };
        marks.normalize();
        marks
    }

    pub(crate) fn len(&self) -> u32 {
        self.runs.iter().map(|run| run.len).sum()
    }

    pub(crate) fn insert(&mut self, at: u32, len: u32, set: MarkSet) {
        let ix = self.split_at(at);
        self.runs.insert(ix, Run { len, set });
        self.normalize();
    }

    pub(crate) fn remove(&mut self, range: Range<u32>) {
        let start = self.split_at(range.start);
        let end = self.split_at(range.end);
        self.runs.drain(start..end);
        self.normalize();
    }

    pub(crate) fn set(&mut self, range: Range<u32>, mark: Mark, on: bool) {
        let start = self.split_at(range.start);
        let end = self.split_at(range.end);
        for run in &mut self.runs[start..end] {
            run.set = run.set.with(mark, on);
        }
        self.normalize();
    }

    /// Keeps `..at` and returns the marks of `at..`.
    pub(crate) fn split_off(&mut self, at: u32) -> Marks {
        let ix = self.split_at(at);
        let tail = Marks {
            runs: self.runs.split_off(ix),
        };
        self.normalize();
        tail
    }

    pub(crate) fn append(&mut self, other: Marks) {
        self.runs.extend(other.runs);
        self.normalize();
    }

    /// The index of the run that starts at `offset`, splitting one if needed.
    fn split_at(&mut self, offset: u32) -> usize {
        let mut start = 0;
        for ix in 0..self.runs.len() {
            if start == offset {
                return ix;
            }
            let run = self.runs[ix];
            if offset < start + run.len {
                let head = offset - start;
                self.runs[ix].len = head;
                self.runs.insert(
                    ix + 1,
                    Run {
                        len: run.len - head,
                        set: run.set,
                    },
                );
                return ix + 1;
            }
            start += run.len;
        }
        debug_assert_eq!(start, offset, "offset {offset} is past the end");
        self.runs.len()
    }

    fn normalize(&mut self) {
        let mut runs: Vec<Run> = Vec::with_capacity(self.runs.len());
        for run in self.runs.drain(..).filter(|run| run.len > 0) {
            match runs.last_mut() {
                Some(last) if last.set == run.set => last.len += run.len,
                _ => runs.push(run),
            }
        }
        self.runs = runs;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> MarkSet {
        MarkSet::EMPTY.with(Mark::Bold, true)
    }

    fn span(mark: Mark, start: u32, end: u32) -> MarkSpan {
        MarkSpan { start, end, mark }
    }

    fn runs(marks: &Marks) -> Vec<(Range<u32>, MarkSet)> {
        marks.runs().collect()
    }

    #[test]
    fn spans_build_runs_and_come_back_canonical() {
        let marks = Marks::from_spans(
            "hello world",
            &[
                span(Mark::Italic, 3, 9),
                span(Mark::Bold, 0, 2),
                span(Mark::Bold, 2, 5),
            ],
        )
        .unwrap();

        let italic = MarkSet::EMPTY.with(Mark::Italic, true);
        assert_eq!(
            runs(&marks),
            vec![
                (0..3, bold()),
                (3..5, bold().with(Mark::Italic, true)),
                (5..9, italic),
                (9..11, MarkSet::EMPTY),
            ],
            "runs tile the text"
        );
        assert_eq!(
            marks.spans(),
            vec![span(Mark::Bold, 0, 5), span(Mark::Italic, 3, 9)],
            "touching bold spans merge, sorted by mark"
        );
    }

    #[test]
    fn from_spans_rejects_bad_spans() {
        assert_eq!(
            Marks::from_spans("abc", &[span(Mark::Bold, 2, 2)]),
            Err(MarksError::Empty(span(Mark::Bold, 2, 2))),
            "empty span"
        );
        assert_eq!(
            Marks::from_spans("abc", &[span(Mark::Code, 1, 4)]),
            Err(MarksError::OutOfRange(span(Mark::Code, 1, 4))),
            "past the end"
        );
        assert_eq!(
            Marks::from_spans("é", &[span(Mark::Italic, 0, 1)]),
            Err(MarksError::NotCharBoundary(span(Mark::Italic, 0, 1))),
            "inside a character"
        );
    }

    #[test]
    fn typed_text_inherits_the_previous_character() {
        let marks = Marks::from_spans("abcd", &[span(Mark::Bold, 0, 2)]).unwrap();
        assert_eq!(
            marks.inherited_at(0),
            bold(),
            "offset 0 takes the first char"
        );
        assert_eq!(marks.inherited_at(2), bold(), "after a bold char");
        assert_eq!(marks.inherited_at(3), MarkSet::EMPTY, "after a plain char");
        assert_eq!(
            Marks::plain(0).inherited_at(0),
            MarkSet::EMPTY,
            "empty text has no marks"
        );
    }

    #[test]
    fn covers_needs_every_byte() {
        let marks = Marks::from_spans("abcd", &[span(Mark::Bold, 1, 3)]).unwrap();
        assert!(marks.covers(1..3, Mark::Bold), "exactly the bold range");
        assert!(!marks.covers(0..3, Mark::Bold), "one plain byte");
        assert!(!marks.covers(2..2, Mark::Bold), "an empty range");
    }

    /// The marks of every byte, the obvious model `Marks` must agree with.
    fn expand(marks: &Marks) -> Vec<MarkSet> {
        marks
            .runs()
            .flat_map(|(range, set)| range.map(move |_| set))
            .collect()
    }

    fn random_set(rng: &mut fastrand::Rng) -> MarkSet {
        MarkSet(rng.u8(0..8))
    }

    #[test]
    fn edits_agree_with_a_per_byte_oracle() {
        let mut rng = fastrand::Rng::with_seed(11);
        let mut marks = Marks::plain(0);
        let mut oracle: Vec<MarkSet> = vec![];
        for step in 0..5_000 {
            let len = oracle.len() as u32;
            let a = rng.u32(0..=len);
            let b = rng.u32(0..=len);
            let range = a.min(b)..a.max(b);
            match rng.u8(0..5) {
                0 => {
                    let n = rng.u32(1..6);
                    let set = random_set(&mut rng);
                    marks.insert(a, n, set);
                    oracle.splice(a as usize..a as usize, (0..n).map(|_| set));
                }
                1 => {
                    marks.remove(range.clone());
                    oracle.drain(range.start as usize..range.end as usize);
                }
                2 => {
                    let mark = Mark::ALL[rng.usize(0..3)];
                    let on = rng.bool();
                    marks.set(range.clone(), mark, on);
                    for set in &mut oracle[range.start as usize..range.end as usize] {
                        *set = set.with(mark, on);
                    }
                }
                3 => {
                    let tail = marks.split_off(a);
                    let oracle_tail = oracle.split_off(a as usize);
                    assert_eq!(expand(&tail), oracle_tail, "step {step}: split tail");
                    assert_eq!(expand(&marks), oracle, "step {step}: split head");
                    marks.append(tail);
                    oracle.extend(oracle_tail);
                }
                _ => {
                    let n = rng.u32(1..6);
                    let set = random_set(&mut rng);
                    let mut other = Marks::plain(n);
                    for mark in set.iter() {
                        other.set(0..n, mark, true);
                    }
                    marks.append(other);
                    oracle.extend((0..n).map(|_| set));
                }
            }
            assert_eq!(expand(&marks), oracle, "step {step}: bytes agree");
            assert_eq!(marks.len(), oracle.len() as u32, "step {step}: length");
            assert!(
                marks.runs.iter().all(|run| run.len > 0),
                "step {step}: no empty run"
            );
            assert!(
                marks.runs.windows(2).all(|pair| pair[0].set != pair[1].set),
                "step {step}: neighbours differ"
            );
            let text = "x".repeat(oracle.len());
            assert_eq!(
                Marks::from_spans(&text, &marks.spans()).as_ref(),
                Ok(&marks),
                "step {step}: spans round-trip"
            );
        }
    }
}
