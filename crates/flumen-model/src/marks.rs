use std::ops::Range;

use crate::id::SpaceId;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Mark {
    Bold,
    Italic,
    Code,
    /// A highlight behind the text, `==text==` in Markdown.
    Highlight,
    /// A line through the text, `~~text~~` in Markdown.
    Strike,
}

impl Mark {
    pub const ALL: [Mark; 5] = [
        Mark::Bold,
        Mark::Italic,
        Mark::Code,
        Mark::Highlight,
        Mark::Strike,
    ];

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
    /// A link span that is empty, past the end, inside a character, or
    /// overlapping the one before it.
    BadLink(u32, u32),
}

/// Where a link goes: a web address, or another note by its id. A note
/// link's text is ordinary block text, the note's title when the link was
/// made, which renaming the note keeps up.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum LinkTarget {
    Web(WebUrl),
    Note(SpaceId),
}

impl LinkTarget {
    /// The address of a web link.
    pub fn web(&self) -> Option<&WebUrl> {
        match self {
            LinkTarget::Web(url) => Some(url),
            LinkTarget::Note(_) => None,
        }
    }

    /// The note a note link goes to.
    pub fn note(&self) -> Option<SpaceId> {
        match self {
            LinkTarget::Note(space) => Some(*space),
            LinkTarget::Web(_) => None,
        }
    }
}

/// How long the domain that starts `text` is, with its port, when it is
/// one: two or more names of letters, digits, and `-` joined by dots, the
/// last of two or more letters, and then nothing, or `/`, `?`, or `#`.
fn bare_host(text: &str) -> Option<usize> {
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let host = &text[..end];
    let (domain, port) = match host.split_once(':') {
        Some((domain, port)) => (domain, Some(port)),
        None => (host, None),
    };
    if port.is_some_and(|port| port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let names: Vec<&str> = domain.split('.').collect();
    let named = names.iter().all(|name| {
        !name.is_empty()
            && !name.starts_with('-')
            && !name.ends_with('-')
            && name.chars().all(|c| c.is_alphanumeric() || c == '-')
    });
    let last = names.last()?;
    (names.len() >= 2
        && named
        && last.chars().count() >= 2
        && last.chars().all(char::is_alphabetic))
    .then_some(end)
}

/// A character that shows nothing or turns the text around it, so an
/// address holding one could read as another in the link's tip.
fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

/// An address a link can open: `http://` or `https://` with something after
/// it, or `mailto:` and an address. It holds no white space, no control
/// character, and none of `<`, `>`, or `"`, and is at most `WebUrl::MAX`
/// bytes, so it stays one token in Markdown and in the store.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct WebUrl(String);

impl WebUrl {
    pub const MAX: usize = 2048;

    /// The address in `text`, trimmed, or `None` when it isn't one a link
    /// may open.
    pub fn parse(text: &str) -> Option<WebUrl> {
        let text = text.trim();
        if text.is_empty()
            || text.len() > WebUrl::MAX
            || text.chars().any(|c| {
                c.is_whitespace() || c.is_control() || hidden(c) || matches!(c, '<' | '>' | '"')
            })
        {
            return None;
        }
        let lower = text.to_ascii_lowercase();
        let rest = ["https://", "http://", "mailto:"]
            .into_iter()
            .find_map(|scheme| lower.strip_prefix(scheme))?;
        (!rest.is_empty()).then(|| WebUrl(text.to_owned()))
    }

    /// An address as someone gives it for a link: one [`WebUrl::parse`]
    /// takes, a web address without its scheme, such as `example.com/a` or
    /// `www.x.test`, which opens over `https://`, or a mail address, which
    /// opens with `mailto:`.
    pub fn from_typed(text: &str) -> Option<WebUrl> {
        let text = text.trim();
        if let Some(url) = WebUrl::parse(text) {
            return Some(url);
        }
        // `me@x.test` is a mail address; `x.test/@me` is a page.
        if let Some((name, domain)) = text.split_once('@')
            && !name.is_empty()
            && !name.contains(['/', ':'])
            && !name.chars().any(char::is_whitespace)
        {
            return (bare_host(domain) == Some(domain.len()))
                .then(|| WebUrl::parse(&format!("mailto:{text}")))
                .flatten();
        }
        bare_host(text)?;
        WebUrl::parse(&format!("https://{text}"))
    }

    /// An address found in text nobody asked to link: one with its scheme,
    /// or a web address without it that starts with `www.` or goes on past
    /// its domain, as `example.com/a` does, so a file name such as
    /// `notes.txt` stays text.
    pub fn in_text(word: &str) -> Option<WebUrl> {
        let word = word.trim();
        let lower = word.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return WebUrl::parse(word);
        }
        let host = bare_host(word)?;
        let more = word[host..].trim_start_matches('/');
        (lower.starts_with("www.") || !more.is_empty())
            .then(|| WebUrl::parse(&format!("https://{word}")))
            .flatten()
    }

    /// The address typed as a word that ends at the end of `text`, as
    /// [`WebUrl::in_text`] finds one, with the punctuation a sentence puts
    /// after one left out, and the bytes of the word, which can be shorter
    /// than the address when its scheme was left out. A closing bracket
    /// stays when the address opens one.
    pub fn typed_at_end(text: &str) -> Option<(std::ops::Range<usize>, WebUrl)> {
        let start = text
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(ix, c)| ix + c.len_utf8());
        let open = text[start..]
            .bytes()
            .take_while(|b| matches!(b, b'(' | b'[' | b'\'' | b'"'))
            .count();
        let start = start + open;
        let mut word = &text[start..];
        while let Some(last) = word.chars().next_back() {
            let opens = |open: char| word.matches(open).count() >= word.matches(last).count();
            let keep = match last {
                ')' => opens('('),
                ']' => opens('['),
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' => false,
                _ => true,
            };
            if keep {
                break;
            }
            word = &word[..word.len() - last.len_utf8()];
        }
        WebUrl::in_text(word).map(|url| (start..start + word.len(), url))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it opens a mail app rather than a page.
    pub fn is_mail(&self) -> bool {
        self.0.to_ascii_lowercase().starts_with("mailto:")
    }
}

/// A link over the byte range `start..end` of a block's text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinkSpan {
    pub start: u32,
    pub end: u32,
    pub target: LinkTarget,
}

impl LinkSpan {
    pub fn range(&self) -> Range<u32> {
        self.start..self.end
    }
}

/// Style runs that tile a block's text. Run lengths sum to the text length,
/// no run is empty, and neighbouring runs have different sets. Each run maps
/// to one GPUI `TextRun`, and a block split or merge is a slice or a concat.
/// Beside them, the block's links: sorted, apart, none empty, and two that
/// touch go to different places. Every edit of the runs moves them too.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Marks {
    runs: Vec<Run>,
    links: Vec<LinkSpan>,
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

    pub fn plain(len: u32) -> Marks {
        let mut marks = Marks {
            runs: vec![Run {
                len,
                set: MarkSet::EMPTY,
            }],
            links: vec![],
        };
        marks.normalize();
        marks
    }

    /// The same runs with `links`, checked against `text`: each one
    /// non-empty, inside the text on char boundaries, and after the one
    /// before it.
    pub fn with_links(mut self, text: &str, links: Vec<LinkSpan>) -> Result<Marks, MarksError> {
        let mut end = 0;
        for link in &links {
            if link.start >= link.end
                || link.end as usize > text.len()
                || link.start < end
                || !text.is_char_boundary(link.start as usize)
                || !text.is_char_boundary(link.end as usize)
            {
                return Err(MarksError::BadLink(link.start, link.end));
            }
            end = link.end;
        }
        self.links = links;
        self.normalize();
        Ok(self)
    }

    /// The links, in order.
    pub fn links(&self) -> &[LinkSpan] {
        &self.links
    }

    /// The link over the byte at `offset`.
    pub fn link_at(&self, offset: u32) -> Option<&LinkSpan> {
        self.links
            .iter()
            .find(|link| link.start <= offset && offset < link.end)
    }

    /// The link a caret at `offset` is in or at either edge of.
    pub fn link_around(&self, offset: u32) -> Option<&LinkSpan> {
        self.links
            .iter()
            .find(|link| link.start <= offset && offset <= link.end)
    }

    /// Whether any byte of `range` is in a link.
    pub fn links_in(&self, range: Range<u32>) -> bool {
        self.links
            .iter()
            .any(|link| link.start < range.end && range.start < link.end)
    }

    pub(crate) fn len(&self) -> u32 {
        self.runs.iter().map(|run| run.len).sum()
    }

    /// Text inserted inside a link joins it. At a link's either edge it
    /// stays out, so typing after a link doesn't make it longer.
    pub(crate) fn insert(&mut self, at: u32, len: u32, set: MarkSet) {
        let ix = self.split_at(at);
        self.runs.insert(ix, Run { len, set });
        for link in &mut self.links {
            if link.start >= at {
                link.start += len;
                link.end += len;
            } else if at < link.end {
                link.end += len;
            }
        }
        self.normalize();
    }

    pub(crate) fn remove(&mut self, range: Range<u32>) {
        let start = self.split_at(range.start);
        let end = self.split_at(range.end);
        self.runs.drain(start..end);
        let gone = range.end - range.start;
        let moved = |offset: u32| match offset {
            _ if offset >= range.end => offset - gone,
            _ if offset >= range.start => range.start,
            _ => offset,
        };
        for link in &mut self.links {
            link.start = moved(link.start);
            link.end = moved(link.end);
        }
        self.normalize();
    }

    /// Links `range` to `target`, or takes any link off it with `None`. A
    /// link the range cuts keeps the part outside it.
    pub(crate) fn set_link(&mut self, range: Range<u32>, target: Option<LinkTarget>) {
        if range.is_empty() {
            return;
        }
        let mut links = Vec::with_capacity(self.links.len() + 2);
        for link in self.links.drain(..) {
            if link.end <= range.start || range.end <= link.start {
                links.push(link);
                continue;
            }
            if link.start < range.start {
                links.push(LinkSpan {
                    start: link.start,
                    end: range.start,
                    target: link.target.clone(),
                });
            }
            if range.end < link.end {
                links.push(LinkSpan {
                    start: range.end,
                    end: link.end,
                    target: link.target,
                });
            }
        }
        if let Some(target) = target {
            links.push(LinkSpan {
                start: range.start,
                end: range.end,
                target,
            });
        }
        links.sort_by_key(|link| link.start);
        self.links = links;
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

    /// Keeps `..at` and returns the marks of `at..`. A link across `at`
    /// goes on in both parts.
    pub(crate) fn split_off(&mut self, at: u32) -> Marks {
        let ix = self.split_at(at);
        let mut tail_links = vec![];
        let mut kept = vec![];
        for link in self.links.drain(..) {
            if link.end <= at {
                kept.push(link);
                continue;
            }
            if link.start < at {
                kept.push(LinkSpan {
                    start: link.start,
                    end: at,
                    target: link.target.clone(),
                });
            }
            tail_links.push(LinkSpan {
                start: link.start.max(at) - at,
                end: link.end - at,
                target: link.target,
            });
        }
        self.links = kept;
        let mut tail = Marks {
            runs: self.runs.split_off(ix),
            links: tail_links,
        };
        tail.normalize();
        self.normalize();
        tail
    }

    /// The marks and links of `range` alone, counted from its start.
    pub(crate) fn slice(&self, range: Range<u32>) -> Marks {
        let mut tail = self.clone().split_off(range.start);
        tail.split_off(range.end - range.start);
        tail
    }

    pub(crate) fn append(&mut self, other: Marks) {
        let shift = self.len();
        self.runs.extend(other.runs);
        self.links
            .extend(other.links.into_iter().map(|link| LinkSpan {
                start: link.start + shift,
                end: link.end + shift,
                target: link.target,
            }));
        self.normalize();
    }

    /// Lays `other`'s marks and links over `at..at + other.len()`, which
    /// holds the same text, in place of the ones there.
    pub(crate) fn overlay(&mut self, at: u32, other: &Marks) {
        let end = at + other.len();
        for mark in Mark::ALL {
            self.set(at..end, mark, false);
        }
        for (range, set) in other.runs() {
            for mark in set.iter() {
                self.set(at + range.start..at + range.end, mark, true);
            }
        }
        self.set_link(at..end, None);
        for link in &other.links {
            self.set_link(at + link.start..at + link.end, Some(link.target.clone()));
        }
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
        let mut links: Vec<LinkSpan> = Vec::with_capacity(self.links.len());
        for link in self.links.drain(..).filter(|link| link.start < link.end) {
            match links.last_mut() {
                Some(last) if last.end == link.start && last.target == link.target => {
                    last.end = link.end
                }
                _ => links.push(link),
            }
        }
        self.links = links;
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

    fn web(n: u8) -> LinkTarget {
        LinkTarget::Web(WebUrl::parse(&format!("https://x.test/{n}")).unwrap())
    }

    /// The link of every byte, by its number in `web`.
    fn link_bytes(marks: &Marks) -> Vec<Option<u8>> {
        let mut bytes = vec![None; marks.len() as usize];
        for link in marks.links() {
            let n = (0..4).find(|n| web(*n) == link.target).unwrap();
            for byte in &mut bytes[link.start as usize..link.end as usize] {
                *byte = Some(n);
            }
        }
        bytes
    }

    #[test]
    fn links_move_with_every_edit_as_a_per_byte_oracle_says() {
        let mut rng = fastrand::Rng::with_seed(7);
        let mut marks = Marks::plain(0);
        let mut oracle: Vec<Option<u8>> = vec![];
        for step in 0..5_000 {
            let len = oracle.len() as u32;
            let a = rng.u32(0..=len);
            let b = rng.u32(0..=len);
            let range = a.min(b)..a.max(b);
            match rng.u8(0..5) {
                0 => {
                    let n = rng.u32(1..4);
                    marks.insert(a, n, MarkSet::EMPTY);
                    let (before, after) = (
                        a.checked_sub(1).and_then(|i| oracle[i as usize]),
                        oracle.get(a as usize).copied().flatten(),
                    );
                    let joins = before.filter(|_| before == after);
                    oracle.splice(a as usize..a as usize, (0..n).map(|_| joins));
                }
                1 => {
                    marks.remove(range.clone());
                    oracle.drain(range.start as usize..range.end as usize);
                }
                2 => {
                    let target = rng.bool().then(|| rng.u8(0..4));
                    marks.set_link(range.clone(), target.map(web));
                    for byte in &mut oracle[range.start as usize..range.end as usize] {
                        *byte = target;
                    }
                }
                _ => {
                    let tail = marks.split_off(a);
                    let oracle_tail = oracle.split_off(a as usize);
                    assert_eq!(link_bytes(&tail), oracle_tail, "step {step}: tail");
                    assert_eq!(link_bytes(&marks), oracle, "step {step}: head");
                    marks.append(tail);
                    oracle.extend(oracle_tail);
                }
            }
            assert_eq!(link_bytes(&marks), oracle, "step {step}: bytes agree");
            assert!(
                marks
                    .links()
                    .windows(2)
                    .all(|pair| pair[0].end < pair[1].start
                        || (pair[0].end == pair[1].start && pair[0].target != pair[1].target)),
                "step {step}: apart, and touching ones differ"
            );
            let text = "x".repeat(oracle.len());
            assert_eq!(
                Marks::from_spans(&text, &marks.spans())
                    .and_then(|m| m.with_links(&text, marks.links().to_vec())),
                Ok(marks.clone()),
                "step {step}: links round-trip"
            );
        }
    }

    #[test]
    fn web_addresses_parse_and_typed_ones_leave_trailing_punctuation_out() {
        assert!(WebUrl::parse("https://example.com/a?b=c").is_some());
        assert!(
            WebUrl::parse("  HTTP://x.test  ").is_some(),
            "trimmed, any case"
        );
        assert!(WebUrl::parse("mailto:me@x.test").is_some());
        for bad in [
            "https://",
            "ftp://x.test",
            "file:///C:/a",
            "javascript:alert(1)",
            "x.test",
            "https://a b",
            "https://a<b",
        ] {
            assert_eq!(WebUrl::parse(bad), None, "{bad}");
        }
        let typed = |text: &str| WebUrl::typed_at_end(text).map(|(at, url)| (at.start, url.0));
        assert_eq!(
            typed("see https://x.test/a."),
            Some((4, "https://x.test/a".into()))
        );
        assert_eq!(
            typed("(https://x.test/wiki/A_(b))"),
            Some((1, "https://x.test/wiki/A_(b)".into())),
            "a bracket the address opens stays"
        );
        assert_eq!(typed("mailto:me@x.test"), None, "only typed web addresses");
        assert_eq!(typed("https://x.test then"), None, "the last word only");
        assert_eq!(
            typed("go to www.x.test."),
            Some((6, "https://www.x.test".into()))
        );
        assert_eq!(
            WebUrl::typed_at_end("go to www.x.test.").map(|(at, _)| at),
            Some(6..16),
            "the word's own bytes, not the longer address"
        );
        assert_eq!(
            typed("see github.com/a/b"),
            Some((4, "https://github.com/a/b".into()))
        );
        assert_eq!(typed("open notes.txt"), None, "a file name stays text");
        assert_eq!(
            typed("see example.com"),
            None,
            "a bare domain needs www. or a path"
        );
    }

    #[test]
    fn an_address_given_for_a_link_may_leave_out_its_scheme() {
        let given = |text: &str| WebUrl::from_typed(text).map(|url| url.0);
        assert_eq!(given("example.com"), Some("https://example.com".into()));
        assert_eq!(
            given(" www.x.test/a?b=c#d "),
            Some("https://www.x.test/a?b=c#d".into())
        );
        assert_eq!(
            given("localhost.test:8080/x"),
            Some("https://localhost.test:8080/x".into())
        );
        assert_eq!(
            given("http://x.test"),
            Some("http://x.test".into()),
            "a scheme stays"
        );
        assert_eq!(given("me@x.test"), Some("mailto:me@x.test".into()));
        assert_eq!(given("münchen.de"), Some("https://münchen.de".into()));
        for bad in [
            "javascript:alert(1)",
            "ftp://x.test",
            "file:///C:/a",
            "localhost",
            "x.test:port",
            "x.1",
            "-x.test",
            "a b.test",
            "C:/notes.txt",
            "me@x",
            "@x.test",
            "",
        ] {
            assert_eq!(given(bad), None, "{bad}");
        }
    }
}
