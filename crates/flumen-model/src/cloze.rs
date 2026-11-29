//! Cloze deletion parsing and rendering for flashcards.
//!
//! Supports both standard Anki syntax (`{{c1::answer}}`, `{{c1::answer::hint}}`)
//! and lightweight shorthand (`{{answer}}`, `{{answer::hint}}`, treated as `c1`).

use std::collections::BTreeSet;
use std::ops::Range;

use crate::marks::{Mark, MarkSpan, Marks};

/// One cloze deletion found in a card's text, as byte offsets into the source.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClozeSpan {
    /// Whole `{{...}}` marker byte range.
    pub full: Range<usize>,
    /// Inner answer byte range.
    pub content: Range<usize>,
    /// Optional hint byte range (after the first `::` following the answer).
    pub hint: Option<Range<usize>>,
    /// 1-based cloze number (`c1` -> `1`).
    pub index: u16,
}

/// Rendered text of one cloze face, with original inline marks re-mapped to
/// the rendered string and byte ranges of the active cloze blanks/answers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RenderedCloze {
    pub text: String,
    pub marks: Marks,
    /// Byte ranges in `text` of the active cloze's `[...]` / `[hint]` blanks
    /// (on the question side) or revealed answers (on the answer side).
    pub active_spans: Vec<Range<usize>>,
}

/// What a cloze card renders for one active cloze index.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClozeFace {
    /// Main cloze text (with the active index blanked or revealed).
    pub main: RenderedCloze,
    /// Optional extra explanation lines after the first `\n` when those lines
    /// hold no cloze markers (like Anki's Extra field). Shown only on the
    /// answer side.
    pub extra: Option<(String, Marks)>,
}

/// Finds all valid cloze deletions in `text`, in order, non-overlapping.
/// Malformed or empty markers (`{{}}`, `{{c1::}}`, unclosed `{{`) are skipped
/// as literal text.
pub fn parse_clozes(text: &str) -> Vec<ClozeSpan> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut pos = 0;
    while pos + 4 <= bytes.len() {
        let Some(rel_open) = text[pos..].find("{{") else {
            break;
        };
        let mut open = pos + rel_open;
        // Skip extra leading `{` in runs like `{{{c1::foo}}}` so the inner
        // valid cloze marker parses cleanly.
        while bytes.get(open + 2) == Some(&b'{') {
            open += 1;
        }
        let inner_start = open + 2;
        let Some(rel_close) = text[inner_start..].find("}}") else {
            break;
        };
        let close = inner_start + rel_close;
        // If another `{{` appears before `}}`, jump forward to the inner `{{`
        // so stray braces earlier on the line don't swallow a valid cloze.
        if let Some(nested) = text[inner_start..close].find("{{") {
            pos = inner_start + nested;
            continue;
        }
        let inner = &text[inner_start..close];
        if let Some(parsed) = parse_inner(inner, open, inner_start, close + 2) {
            out.push(parsed);
            pos = close + 2;
        } else {
            pos = close + 2;
        }
    }
    out
}

fn parse_inner(
    inner: &str,
    full_start: usize,
    inner_start: usize,
    full_end: usize,
) -> Option<ClozeSpan> {
    if inner.trim().is_empty() {
        return None;
    }
    let (index, rest_offset) = match parse_prefix(inner) {
        Some((idx, consumed)) => (idx, consumed),
        None => (1, 0),
    };
    let rest = &inner[rest_offset..];
    if rest.is_empty() {
        return None;
    }
    let (content_rel, hint_rel) = match rest.find("::") {
        Some(sep) => {
            let answer = &rest[..sep];
            let hint = &rest[sep + 2..];
            if answer.trim().is_empty() {
                return None;
            }
            let hint_range = (!hint.trim().is_empty())
                .then_some(inner_start + rest_offset + sep + 2..inner_start + inner.len());
            (
                inner_start + rest_offset..inner_start + rest_offset + sep,
                hint_range,
            )
        }
        None => {
            if rest.trim().is_empty() {
                return None;
            }
            (inner_start + rest_offset..inner_start + inner.len(), None)
        }
    };
    Some(ClozeSpan {
        full: full_start..full_end,
        content: content_rel,
        hint: hint_rel,
        index,
    })
}

/// Parses a `c<N>::` (or `C<N>::`) prefix where `N >= 1`. Returns `(index, bytes_consumed)`.
fn parse_prefix(inner: &str) -> Option<(u16, usize)> {
    let bytes = inner.as_bytes();
    if bytes.len() < 4 || !matches!(bytes[0], b'c' | b'C') {
        return None;
    }
    let sep = inner.find("::")?;
    if sep < 2 {
        return None;
    }
    let digits = &inner[1..sep];
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let idx: u16 = digits.parse().ok()?;
    (idx >= 1).then_some((idx, sep + 2))
}

/// Distinct 1-based cloze indices present in `text`, sorted ascending.
/// Empty when `text` is a normal Q/A card without cloze deletions.
pub fn cloze_indices(text: &str) -> Vec<u16> {
    let set: BTreeSet<u16> = parse_clozes(text).into_iter().map(|c| c.index).collect();
    set.into_iter().collect()
}

/// True when `text` holds at least one valid cloze deletion.
pub fn has_clozes(text: &str) -> bool {
    !parse_clozes(text).is_empty()
}

/// Renders a cloze card's question or answer face for `active` (1-based).
/// If the text has lines after the first `\n` containing no cloze markers,
/// those lines are returned as `extra` (shown on the answer side, like Anki's
/// Extra field).
pub fn render_cloze_card(text: &str, marks: &Marks, active: u16, revealed: bool) -> ClozeFace {
    let spans = parse_clozes(text);
    if let Some(nl) = text.find('\n') {
        let any_in_tail = spans.iter().any(|span| span.full.end > nl);
        if !any_in_tail {
            let head_text = &text[..nl];
            let head_marks = slice_marks(marks, 0..nl, head_text);
            let tail_text = &text[nl + 1..];
            let tail_marks = slice_marks(marks, nl + 1..text.len(), tail_text);
            let extra = (!tail_text.trim().is_empty()).then(|| (tail_text.to_owned(), tail_marks));
            return ClozeFace {
                main: render_cloze_slice(head_text, &head_marks, active, revealed),
                extra,
            };
        }
    }
    ClozeFace {
        main: render_cloze_slice(text, marks, active, revealed),
        extra: None,
    }
}

/// Renders `text` with cloze index `active` either blanked (`[...]` / `[hint]`)
/// or revealed inline, while keeping all other cloze indices as their inner
/// text and preserving inline `Marks`.
pub fn render_cloze_slice(text: &str, marks: &Marks, active: u16, revealed: bool) -> RenderedCloze {
    let spans = parse_clozes(text);
    if spans.is_empty() {
        return RenderedCloze {
            text: text.to_owned(),
            marks: marks.clone(),
            active_spans: Vec::new(),
        };
    }

    let mut out = String::with_capacity(text.len());
    let mut out_spans: Vec<MarkSpan> = Vec::new();
    let mut active_spans: Vec<Range<usize>> = Vec::new();
    let src_spans = marks.spans();

    let mut cursor = 0usize;
    for cloze in spans {
        if cloze.full.start > cursor {
            append_mapped(
                &mut out,
                &mut out_spans,
                text,
                &src_spans,
                cursor..cloze.full.start,
            );
        }
        if cloze.index == active {
            let start = out.len();
            if revealed {
                append_mapped(
                    &mut out,
                    &mut out_spans,
                    text,
                    &src_spans,
                    cloze.content.clone(),
                );
            } else {
                out.push('[');
                if let Some(hint) = &cloze.hint {
                    out.push_str(text[hint.clone()].trim());
                } else {
                    out.push_str("...");
                }
                out.push(']');
            }
            active_spans.push(start..out.len());
        } else {
            append_mapped(
                &mut out,
                &mut out_spans,
                text,
                &src_spans,
                cloze.content.clone(),
            );
        }
        cursor = cloze.full.end;
    }
    if cursor < text.len() {
        append_mapped(
            &mut out,
            &mut out_spans,
            text,
            &src_spans,
            cursor..text.len(),
        );
    }

    let rendered_marks =
        Marks::from_spans(&out, &out_spans).unwrap_or_else(|_| Marks::plain(out.len() as u32));
    RenderedCloze {
        text: out,
        marks: rendered_marks,
        active_spans,
    }
}

/// A cloze card's face where it sits in a note: on the question side every
/// cloze blanked, as `[...]` or `[hint]`, and on the answer side every
/// cloze's words, in bold, followed by any extra lines (as
/// `render_cloze_card` takes them).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NoteFace {
    pub text: String,
    pub marks: Marks,
    /// For each byte offset of `text`, `0..=text.len()`, the offset in the
    /// card's own text it stands for: a blank stands for the start of the
    /// words it hides.
    pub source: Vec<u32>,
}

/// The face a cloze card shows in a note, on the answer side when
/// `revealed`. A card without clozes shows its text as it is.
pub fn note_face(text: &str, marks: &Marks, revealed: bool) -> NoteFace {
    let spans = parse_clozes(text);
    // Lines after the first that hold no cloze are extra, shown only once
    // the card is turned, as in Study.
    let main_end = match text.find('\n') {
        Some(nl) if spans.iter().all(|span| span.full.end <= nl) => nl,
        _ => text.len(),
    };
    let src_spans = marks.spans();
    let mut out = String::with_capacity(text.len());
    let mut out_spans: Vec<MarkSpan> = Vec::new();
    let mut source: Vec<u32> = Vec::with_capacity(text.len() + 1);
    let copy = |out: &mut String,
                out_spans: &mut Vec<MarkSpan>,
                source: &mut Vec<u32>,
                range: Range<usize>| {
        source.extend(range.start as u32..range.end as u32);
        append_mapped(out, out_spans, text, &src_spans, range);
    };
    let mut cursor = 0;
    for cloze in spans {
        copy(
            &mut out,
            &mut out_spans,
            &mut source,
            cursor..cloze.full.start,
        );
        if revealed {
            let start = out.len() as u32;
            copy(&mut out, &mut out_spans, &mut source, cloze.content.clone());
            let end = out.len() as u32;
            if end > start {
                out_spans.push(MarkSpan {
                    start,
                    end,
                    mark: Mark::Bold,
                });
            }
        } else {
            let blank = match &cloze.hint {
                Some(hint) => format!("[{}]", text[hint.clone()].trim()),
                None => "[...]".to_owned(),
            };
            source.extend(std::iter::repeat_n(cloze.content.start as u32, blank.len()));
            out.push_str(&blank);
        }
        cursor = cloze.full.end;
    }
    let end = if revealed { text.len() } else { main_end };
    copy(&mut out, &mut out_spans, &mut source, cursor..end);
    source.push(end as u32);
    let marks =
        Marks::from_spans(&out, &out_spans).unwrap_or_else(|_| Marks::plain(out.len() as u32));
    NoteFace {
        text: out,
        marks,
        source,
    }
}

/// Normalizes shorthand cloze deletions (`{{answer}}` / `{{answer::hint}}`)
/// into Anki's explicit `{{c1::answer}}` / `{{c1::answer::hint}}` form while
/// leaving explicit `{{cN::...}}` markers untouched.
pub fn normalize_clozes_for_anki(text: &str) -> String {
    let spans = parse_clozes(text);
    if spans.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + spans.len() * 4);
    let mut cursor = 0;
    for cloze in spans {
        out.push_str(&text[cursor..cloze.full.start]);
        out.push_str(&format!("{{{{c{}::", cloze.index));
        out.push_str(&text[cloze.content.clone()]);
        if let Some(hint) = &cloze.hint {
            out.push_str("::");
            out.push_str(&text[hint.clone()]);
        }
        out.push_str("}}");
        cursor = cloze.full.end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Slices `marks` to the byte range `range` of the source text, returning a
/// `Marks` tiling `slice`.
pub fn slice_marks(marks: &Marks, range: Range<usize>, slice: &str) -> Marks {
    let mut spans = Vec::new();
    let start = range.start as u32;
    let end = range.end as u32;
    for span in marks.spans() {
        let lo = span.start.max(start);
        let hi = span.end.min(end);
        if lo < hi {
            spans.push(MarkSpan {
                start: lo - start,
                end: hi - start,
                mark: span.mark,
            });
        }
    }
    Marks::from_spans(slice, &spans).unwrap_or_else(|_| Marks::plain(slice.len() as u32))
}

fn append_mapped(
    out: &mut String,
    out_spans: &mut Vec<MarkSpan>,
    src: &str,
    src_spans: &[MarkSpan],
    range: Range<usize>,
) {
    let dst_base = out.len() as u32;
    let src_start = range.start as u32;
    let src_end = range.end as u32;
    out.push_str(&src[range]);
    for span in src_spans {
        let lo = span.start.max(src_start);
        let hi = span.end.min(src_end);
        if lo < hi {
            out_spans.push(MarkSpan {
                start: dst_base + (lo - src_start),
                end: dst_base + (hi - src_start),
                mark: span.mark,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks::Mark;

    #[test]
    fn a_note_face_blanks_every_cloze_and_turns_to_show_them_in_bold() {
        let text = "{{c1::Paris}} is in {{c2::France::country}}\nCapital since 508";
        let plain = Marks::plain(text.len() as u32);
        let question = note_face(text, &plain, false);
        assert_eq!(question.text, "[...] is in [country]");
        assert_eq!(question.source.len(), question.text.len() + 1);
        assert_eq!(question.source[0], 6, "a blank stands for its hidden words");
        assert_eq!(question.source[5], 13, "the text after it, for itself");
        assert_eq!(question.source[12], 26, "the second blank, for France");

        let answer = note_face(text, &plain, true);
        assert_eq!(answer.text, "Paris is in France\nCapital since 508");
        assert_eq!(answer.source.len(), answer.text.len() + 1);
        assert_eq!(answer.source[0], 6);
        assert_eq!(answer.source[12], 26);
        assert_eq!(*answer.source.last().unwrap(), text.len() as u32);
        assert!(answer.marks.covers(0..5, Mark::Bold));
        assert!(answer.marks.covers(12..18, Mark::Bold));
        assert!(!answer.marks.covers(5..12, Mark::Bold));
    }

    #[test]
    fn a_note_face_keeps_the_marks_around_its_clozes() {
        let text = "x {{c1::y}} z";
        let marks = Marks::from_spans(
            text,
            &[MarkSpan {
                start: 0,
                end: 1,
                mark: Mark::Italic,
            }],
        )
        .unwrap();
        let face = note_face(text, &marks, false);
        assert_eq!(face.text, "x [...] z");
        assert!(face.marks.covers(0..1, Mark::Italic));
        assert_eq!(
            note_face("no clozes", &Marks::plain(9), true).text,
            "no clozes"
        );
    }

    #[test]
    fn parses_anki_and_shorthand_clozes_with_hints() {
        let text = "The {{c1::mitochondria::organelle}} makes {{c2::ATP}} and {{energy}}.";
        let spans = parse_clozes(text);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].index, 1);
        assert_eq!(&text[spans[0].content.clone()], "mitochondria");
        assert_eq!(
            spans[0].hint.as_ref().map(|r| &text[r.clone()]),
            Some("organelle")
        );
        assert_eq!(spans[1].index, 2);
        assert_eq!(&text[spans[1].content.clone()], "ATP");
        assert_eq!(spans[1].hint, None);
        assert_eq!(spans[2].index, 1);
        assert_eq!(&text[spans[2].content.clone()], "energy");
        assert_eq!(cloze_indices(text), vec![1, 2]);
    }

    #[test]
    fn malformed_and_empty_braces_are_ignored_safely() {
        assert!(parse_clozes("Just {{ unclosed").is_empty());
        assert!(parse_clozes("Empty {{}} and {{c1::}}").is_empty());
        let text = "Stray {{ before {{c1::real}}";
        let spans = parse_clozes(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(&text[spans[0].content.clone()], "real");
    }

    #[test]
    fn renders_question_and_answer_preserving_marks_and_unicode() {
        let text = "Café {{c1::crème::sweet}} with {{c2::café}}";
        let bold_start = text.find("crème").unwrap() as u32;
        let bold_end = bold_start + "crème".len() as u32;
        let marks = Marks::from_spans(
            text,
            &[MarkSpan {
                start: bold_start,
                end: bold_end,
                mark: Mark::Bold,
            }],
        )
        .unwrap();

        let q = render_cloze_slice(text, &marks, 1, false);
        assert_eq!(q.text, "Café [sweet] with café");
        assert_eq!(q.active_spans.len(), 1);
        assert_eq!(&q.text[q.active_spans[0].clone()], "[sweet]");

        let a = render_cloze_slice(text, &marks, 1, true);
        assert_eq!(a.text, "Café crème with café");
        assert_eq!(&a.text[a.active_spans[0].clone()], "crème");
        let bolds = a.marks.spans();
        assert_eq!(bolds.len(), 1);
        assert_eq!(
            &a.text[bolds[0].start as usize..bolds[0].end as usize],
            "crème"
        );
    }

    #[test]
    fn extra_lines_without_clozes_wait_for_answer_side() {
        let text = "Rust uses {{c1::ownership}}.\nNo garbage collector needed.";
        let marks = Marks::plain(text.len() as u32);
        let face = render_cloze_card(text, &marks, 1, false);
        assert_eq!(face.main.text, "Rust uses [...].");
        assert_eq!(
            face.extra.as_ref().map(|(s, _)| s.as_str()),
            Some("No garbage collector needed.")
        );
    }

    #[test]
    fn normalizes_shorthand_clozes_for_anki() {
        assert_eq!(
            normalize_clozes_for_anki("{{Rust}} is {{fast::speed}} and {{c2::safe}}"),
            "{{c1::Rust}} is {{c1::fast::speed}} and {{c2::safe}}"
        );
    }
}
