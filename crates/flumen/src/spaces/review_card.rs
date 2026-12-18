//! Rich flashcard rendering for the Study overlay: formatted inline marks
//! (bold, italic, inline code), cloze blanks and reveals, fenced
//! syntax-highlighted code blocks, and embedded or attached images.

use crate::i18n::tr;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use flumen_model::{
    Block, BlockKind, CardParts, CodeLang, Document, ImageHash, Mark, Marks, Side,
    render_cloze_card, slice_marks,
};
use gpui::{
    AnyElement, App, Bounds, Corners, FontStyle, FontWeight, HighlightStyle, Pixels, RenderImage,
    SharedString, StyledText, canvas, div, point, prelude::*, px, size,
};

use crate::highlight::{self, Grammar, Token};
use crate::platform::MONO_FONT;
use crate::theme::Theme;

/// Maximum logical height of an image painted inside the Study card.
const IMAGE_MAX_H: f32 = 240.;
/// Maximum logical width of an image painted inside the Study card.
const IMAGE_MAX_W: f32 = 496.;

/// Decode state of one image referenced by a card in the current Study session.
#[derive(Clone)]
pub(super) enum ReviewImage {
    Decoding,
    Ready(Arc<RenderImage>),
    Failed,
}

/// One visual block inside a flashcard face (prose line, syntax-highlighted
/// fenced code block, or embedded image).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum CardSegment {
    Text {
        text: String,
        marks: Marks,
        /// Cloze blank/reveal ranges in `text` to accent.
        clozes: Vec<Range<usize>>,
    },
    Code {
        lang: CodeLang,
        code: String,
    },
    Image {
        hash: ImageHash,
        caption: String,
    },
}

/// Everything rendered for one side of a card in the Study overlay.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct RichCard {
    pub(super) question: Vec<CardSegment>,
    pub(super) answer: Vec<CardSegment>,
    /// All image hashes needed by the visible side(s), in order.
    pub(super) image_hashes: Vec<ImageHash>,
}

/// Builds the rich segments for `block` (standard Q/A or cloze `cloze_index`)
/// on `side`, including any inline image references and attached `Image`
/// blocks in `doc`.
pub(super) fn build_rich_card(
    block: &Block,
    doc: &Document,
    cloze_index: u16,
    side: Side,
) -> RichCard {
    let text = block.text();
    let marks = block.marks();
    let mut question = Vec::new();
    let mut answer = Vec::new();

    if cloze_index > 0 {
        let face = render_cloze_card(text, marks, cloze_index, side == Side::Answer);
        question.extend(parse_segments(
            &face.main.text,
            &face.main.marks,
            &face.main.active_spans,
        ));
        if side == Side::Answer
            && let Some((extra_text, extra_marks)) = face.extra
        {
            answer.extend(parse_segments(&extra_text, &extra_marks, &[]));
        }
    } else {
        let parts = CardParts::of(text);
        let q_range = parts.question.start as usize..parts.question.end as usize;
        let q_text = &text[q_range.clone()];
        let q_marks = slice_marks(marks, q_range, q_text);
        question.extend(parse_segments(q_text, &q_marks, &[]));

        if side == Side::Answer
            && let Some(a_range) = parts.answer
        {
            let range = a_range.start as usize..a_range.end as usize;
            let a_text = &text[range.clone()];
            let a_marks = slice_marks(marks, range, a_text);
            answer.extend(parse_segments(a_text, &a_marks, &[]));
        }
    }

    // Collect hashes already referenced inline so attached blocks aren't duplicated.
    let mut seen_hashes: HashSet<ImageHash> = question
        .iter()
        .chain(answer.iter())
        .filter_map(|seg| match seg {
            CardSegment::Image { hash, .. } => Some(*hash),
            _ => None,
        })
        .collect();

    // Attach adjacent / grouped Image blocks on the Answer side.
    if side == Side::Answer {
        for hash in attached_images(block, doc) {
            if seen_hashes.insert(hash) {
                answer.push(CardSegment::Image {
                    hash,
                    caption: String::new(),
                });
            }
        }
    }

    let mut image_hashes = Vec::new();
    let mut listed = HashSet::new();
    for seg in question.iter().chain(answer.iter()) {
        if let CardSegment::Image { hash, .. } = seg
            && listed.insert(*hash)
        {
            image_hashes.push(*hash);
        }
    }

    RichCard {
        question,
        answer,
        image_hashes,
    }
}

/// Finds `BlockKind::Image` blocks naturally attached to `card`:
/// - On Pages: consecutive `Image` blocks immediately following `card`.
/// - On Canvas: `Image` blocks in boxes sharing the same `GroupId` as `card`'s
///   text box, or in the same box right after `card`.
pub(super) fn attached_images(card: &Block, doc: &Document) -> Vec<ImageHash> {
    let mut out = Vec::new();
    if let Some(ix) = doc.index_of(card.id()) {
        let mut next = ix + 1;
        while let Some(block) = doc.get(next) {
            if block.textbox() != card.textbox() {
                break;
            }
            match block.kind() {
                BlockKind::Image { image, .. } => out.push(image.hash),
                _ => break,
            }
            next += 1;
        }
    }
    if let Some(box_id) = card.textbox()
        && let Some(group) = doc.textbox(box_id).and_then(|tb| tb.group())
    {
        let mut boxes: Vec<_> = doc
            .boxes()
            .filter(|tb| tb.id() != box_id && tb.group() == Some(group))
            .collect();
        boxes.sort_by_key(|tb| (tb.seq(), tb.id()));
        for tb in boxes {
            if let Some(range) = doc.box_blocks(tb.id()) {
                for ix in range {
                    if let Some(b) = doc.get(ix)
                        && let BlockKind::Image { image, .. } = b.kind()
                    {
                        out.push(image.hash);
                    }
                }
            }
        }
    }
    out
}

/// Parses `text` (with aligned `marks` and optional `clozes` byte ranges) into
/// text, fenced code, and inline image (`![caption](image:<hash>)` or
/// `![caption](<hash>)`) segments.
pub(super) fn parse_segments(
    text: &str,
    marks: &Marks,
    clozes: &[Range<usize>],
) -> Vec<CardSegment> {
    let mut segments = Vec::new();
    let mut offset = 0usize;
    let mut in_fence = false;
    let mut fence_lang = CodeLang::Plain;
    let mut fence_buf = String::new();

    for raw_line in text.split_inclusive('\n') {
        let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let line_start = offset;
        let line_end = offset + line.len();
        offset += raw_line.len();

        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if !in_fence {
                in_fence = true;
                fence_lang = parse_code_lang(rest.trim());
                fence_buf.clear();
            } else {
                in_fence = false;
                segments.push(CardSegment::Code {
                    lang: fence_lang,
                    code: fence_buf.trim_end_matches('\n').to_owned(),
                });
                fence_buf.clear();
            }
            continue;
        }
        if in_fence {
            fence_buf.push_str(line);
            fence_buf.push('\n');
            continue;
        }
        if let Some((caption, hash)) = parse_inline_image(trimmed) {
            segments.push(CardSegment::Image { hash, caption });
            continue;
        }

        let line_marks = slice_marks(marks, line_start..line_end, line);
        let line_clozes: Vec<Range<usize>> = clozes
            .iter()
            .filter_map(|r| {
                let lo = r.start.max(line_start);
                let hi = r.end.min(line_end);
                (lo < hi).then(|| (lo - line_start)..(hi - line_start))
            })
            .collect();
        // An image a paste put after a line's words shows under them.
        if let Some(shown) = flumen_model::card_display(line, &line_marks) {
            let at = |offset: usize| {
                shown
                    .source
                    .partition_point(|source| (*source as usize) < offset)
            };
            let clozes = line_clozes
                .iter()
                .map(|r| at(r.start)..at(r.end))
                .filter(|r| r.start < r.end)
                .collect();
            if !shown.text.trim().is_empty() {
                segments.push(CardSegment::Text {
                    text: shown.text,
                    marks: shown.marks,
                    clozes,
                });
            }
            segments.extend(
                shown
                    .images
                    .into_iter()
                    .map(|(_, hash)| CardSegment::Image {
                        hash,
                        caption: String::new(),
                    }),
            );
            continue;
        }
        segments.push(CardSegment::Text {
            text: line.to_owned(),
            marks: line_marks,
            clozes: line_clozes,
        });
    }

    if in_fence && !fence_buf.is_empty() {
        segments.push(CardSegment::Code {
            lang: fence_lang,
            code: fence_buf.trim_end_matches('\n').to_owned(),
        });
    }

    if segments.is_empty() {
        segments.push(CardSegment::Text {
            text: String::new(),
            marks: Marks::plain(0),
            clozes: Vec::new(),
        });
    }
    segments
}

/// Parses `![caption](image:<64-hex>)` or `![caption](<64-hex>)`.
fn parse_inline_image(line: &str) -> Option<(String, ImageHash)> {
    let rest = line.strip_prefix("![")?;
    let (caption, after_bracket) = rest.split_once("](")?;
    let target = after_bracket.strip_suffix(')')?.trim();
    let hex = target.strip_prefix("image:").unwrap_or(target);
    let hash = ImageHash::parse(hex)?;
    Some((caption.trim().to_owned(), hash))
}

fn parse_code_lang(tag: &str) -> CodeLang {
    let key = tag
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if let Some(lang) = CodeLang::parse(&key) {
        return lang;
    }
    match key.as_str() {
        "rs" => CodeLang::Rust,
        "py" | "python3" => CodeLang::Python,
        "js" | "jsx" | "mjs" => CodeLang::JavaScript,
        "ts" | "tsx" => CodeLang::TypeScript,
        "c++" | "cxx" | "cc" | "hpp" => CodeLang::Cpp,
        "cs" | "c#" => CodeLang::CSharp,
        "golang" => CodeLang::Go,
        "bash" | "sh" | "zsh" | "pwsh" => CodeLang::Shell,
        "htm" => CodeLang::Html,
        _ => CodeLang::Plain,
    }
}

/// Extracts plain spoken text from rendered segments for accessibility
/// (`aria_description`), ensuring cloze cards never spoil hidden answers.
pub(super) fn segments_spoken(segments: &[CardSegment]) -> String {
    let mut parts = Vec::new();
    for seg in segments {
        match seg {
            CardSegment::Text { text, .. } if !text.is_empty() => parts.push(text.as_str()),
            CardSegment::Code { code, .. } if !code.is_empty() => parts.push(code.as_str()),
            CardSegment::Image { caption, .. } if !caption.is_empty() => {
                parts.push(caption.as_str())
            }
            CardSegment::Image { .. } => parts.push(tr("Image")),
            _ => {}
        }
    }
    parts.join("\n")
}

/// Renders a list of `CardSegment`s for either the Question or Answer section
/// of the Study card.
pub(super) fn render_segments(
    id_prefix: &'static str,
    segments: &[CardSegment],
    font_size: f32,
    line_height: f32,
    images: &HashMap<ImageHash, ReviewImage>,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    segments
        .iter()
        .enumerate()
        .map(|(idx, seg)| match seg {
            CardSegment::Text {
                text,
                marks,
                clozes,
            } => render_text_line(text, marks, clozes, font_size, line_height, theme),
            CardSegment::Code { lang, code } => {
                render_code_block((id_prefix, idx), *lang, code, theme, cx)
            }
            CardSegment::Image { hash, caption } => {
                render_image_segment(*hash, caption, images.get(hash), theme)
            }
        })
        .collect()
}

fn render_text_line(
    text: &str,
    marks: &Marks,
    clozes: &[Range<usize>],
    font_size: f32,
    line_height: f32,
    theme: &Theme,
) -> AnyElement {
    if text.is_empty() {
        return div().min_h(px(line_height * 0.6)).into_any_element();
    }
    let highlights = build_inline_highlights(text, marks, clozes, theme);
    let content = if highlights.is_empty() {
        div()
            .text_size(px(font_size))
            .line_height(px(line_height))
            .text_center()
            .child(SharedString::from(text.to_owned()))
    } else {
        let styled =
            StyledText::new(SharedString::from(text.to_owned())).with_highlights(highlights);
        let code = code_runs(text, marks, clozes);
        let shaped = styled.layout().clone();
        let color = theme.selected;
        // Inline code paints as a rounded chip behind the text, as it does
        // on the page, round only at its true ends where it wraps.
        let chips = (!code.is_empty()).then(|| {
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    paint_code_chips(&shaped, &code, px(font_size), color, window);
                },
            )
            .absolute()
            .size_full()
        });
        div()
            .relative()
            .text_size(px(font_size))
            .line_height(px(line_height))
            .text_center()
            .children(chips)
            .child(styled)
    };
    content.into_any_element()
}

/// The byte ranges of `text` in inline code and not in a cloze, which
/// paints its own ground.
fn code_runs(text: &str, marks: &Marks, clozes: &[Range<usize>]) -> Vec<Range<usize>> {
    marks
        .runs()
        .filter(|(_, set)| set.contains(Mark::Code))
        .map(|(r, _)| r.start as usize..(r.end as usize).min(text.len()))
        .filter(|r| !clozes.iter().any(|c| c.start <= r.start && r.end <= c.end))
        .collect()
}

/// Paints each run of inline code in `code` as chips behind the centred
/// text `shaped` laid out: one per row it is on, `CHIP_PAD` wider at its
/// true ends and round only there, as tall as a highlight.
fn paint_code_chips(
    shaped: &gpui::TextLayout,
    code: &[Range<usize>],
    font_size: Pixels,
    color: gpui::Hsla,
    window: &mut gpui::Window,
) {
    use crate::editor::{CHIP_PAD, CHIP_RADIUS};
    let bounds = shaped.bounds();
    let line_height = shaped.line_height();
    let mut top = bounds.origin.y;
    let mut line_start = 0usize;
    for line in shaped.line_layouts() {
        let layout = &line.unwrapped_layout;
        let len = layout.len;
        let baseline = (line_height - layout.ascent - layout.descent) / 2. + layout.ascent;
        let mut edges: Vec<Pixels> = vec![px(0.)];
        edges.extend(
            line.wrap_boundaries
                .iter()
                .map(|b| layout.runs[b.run_ix].glyphs[b.glyph_ix].position.x),
        );
        edges.push(layout.width);
        for span in code {
            let (Some(a), Some(b)) = (
                span.start.checked_sub(line_start).filter(|a| *a <= len),
                span.end.checked_sub(line_start).map(|b| b.min(len)),
            ) else {
                continue;
            };
            let (xa, xb) = (layout.x_for_index(a), layout.x_for_index(b));
            for (row, pair) in edges.windows(2).enumerate() {
                let (from, to) = (pair[0], pair[1]);
                let (x0, x1) = (xa.max(from), xb.min(to));
                if x1 <= x0 {
                    continue;
                }
                let (open_left, open_right) = (xa < from, xb > to);
                let shift = (bounds.size.width - (to - from)) / 2. - from;
                let pad = |open: bool| if open { px(0.) } else { CHIP_PAD };
                let round = |open: bool| if open { px(0.) } else { CHIP_RADIUS };
                let left = bounds.origin.x + shift + x0 - pad(open_left);
                let right = bounds.origin.x + shift + x1 + pad(open_right);
                let y = top + line_height * row as f32 + baseline - font_size * 0.95;
                let chip = Bounds::new(point(left, y), size(right - left, font_size * 1.25));
                window.paint_quad(gpui::fill(chip, color).corner_radii(Corners {
                    top_left: round(open_left),
                    bottom_left: round(open_left),
                    top_right: round(open_right),
                    bottom_right: round(open_right),
                }));
            }
        }
        top += line_height * (line.wrap_boundaries.len() + 1) as f32;
        line_start += len + 1;
    }
}

/// Splits `text` at every mark and cloze boundary into disjoint styled ranges
/// so GPUI's `StyledText::with_highlights` renders overlapping bold/italic/code
/// and cloze highlights cleanly.
fn build_inline_highlights(
    text: &str,
    marks: &Marks,
    clozes: &[Range<usize>],
    theme: &Theme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut bounds = vec![0usize, text.len()];
    for (r, set) in marks.runs() {
        if !set.is_empty() {
            bounds.push(r.start as usize);
            bounds.push(r.end as usize);
        }
    }
    for r in clozes {
        bounds.push(r.start.min(text.len()));
        bounds.push(r.end.min(text.len()));
    }
    bounds.sort_unstable();
    bounds.dedup();

    let mut out = Vec::new();
    for pair in bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        let in_cloze = clozes.iter().any(|c| c.start <= start && end <= c.end);
        let mark_set = marks
            .runs()
            .find(|(r, _)| (r.start as usize) <= start && end <= (r.end as usize))
            .map(|(_, set)| set)
            .unwrap_or_default();

        if !in_cloze && mark_set.is_empty() {
            continue;
        }
        let mut style = HighlightStyle::default();
        if mark_set.contains(Mark::Bold) || in_cloze {
            style.font_weight = Some(FontWeight::BOLD);
        }
        if mark_set.contains(Mark::Italic) {
            style.font_style = Some(FontStyle::Italic);
        }
        if in_cloze {
            style.color = Some(theme.accent);
            style.background_color = Some(theme.accent_soft);
        }
        out.push((start..end, style));
    }
    out
}

fn render_code_block(
    id: (&'static str, usize),
    lang: CodeLang,
    code: &str,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let spans = match highlight::grammar(lang, cx) {
        Grammar::Ready(config) => highlight::spans(config, code),
        Grammar::None | Grammar::Building => Vec::new(),
    };
    let highlights: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .filter_map(|span| {
            let start = span.bytes.start as usize;
            let end = span.bytes.end as usize;
            (start < end
                && end <= code.len()
                && code.is_char_boundary(start)
                && code.is_char_boundary(end))
            .then(|| {
                (
                    start..end,
                    HighlightStyle {
                        color: Some(token_color(theme, span.token)),
                        ..Default::default()
                    },
                )
            })
        })
        .collect();

    let badge = (lang != CodeLang::Plain).then(|| {
        div()
            .flex()
            .justify_end()
            .pb(px(4.))
            .text_size(px(10.5))
            .text_color(theme.faint)
            .child(lang.name())
    });

    let body = if highlights.is_empty() {
        div()
            .font_family(MONO_FONT)
            .text_size(px(13.5))
            .line_height(px(20.))
            .text_color(theme.text)
            .child(SharedString::from(code.to_owned()))
            .into_any_element()
    } else {
        div()
            .font_family(MONO_FONT)
            .text_size(px(13.5))
            .line_height(px(20.))
            .text_color(theme.text)
            .child(StyledText::new(SharedString::from(code.to_owned())).with_highlights(highlights))
            .into_any_element()
    };

    div()
        .id(id)
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .px(px(14.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.code_border)
        .bg(theme.code)
        .flex()
        .flex_col()
        .text_left()
        .children(badge)
        .child(body)
        .into_any_element()
}

fn token_color(theme: &Theme, token: Token) -> gpui::Hsla {
    match token {
        Token::Keyword => theme.syntax.keyword,
        Token::String => theme.syntax.string,
        Token::Comment => theme.syntax.comment,
        Token::Number => theme.syntax.number,
        Token::Type => theme.syntax.type_,
        Token::Function => theme.syntax.function,
        Token::Constant => theme.syntax.constant,
        Token::Operator => theme.syntax.operator,
        Token::Punctuation => theme.syntax.punctuation,
    }
}

fn render_image_segment(
    _hash: ImageHash,
    caption: &str,
    state: Option<&ReviewImage>,
    theme: &Theme,
) -> AnyElement {
    let media = match state {
        Some(ReviewImage::Ready(image)) => {
            let nat = image.size(0);
            let nat_w = (nat.width.0.max(1)) as f32;
            let nat_h = (nat.height.0.max(1)) as f32;
            let scale = (IMAGE_MAX_W / nat_w).min(IMAGE_MAX_H / nat_h).min(1.0);
            let draw_w = (nat_w * scale).max(24.);
            let draw_h = (nat_h * scale).max(24.);
            let image = image.clone();
            div()
                .w(px(draw_w))
                .h(px(draw_h))
                .rounded(px(6.))
                .overflow_hidden()
                .border_1()
                .border_color(theme.border)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds: Bounds<Pixels>, _, window, _| {
                            let rect = Bounds::new(
                                point(bounds.origin.x, bounds.origin.y),
                                size(bounds.size.width, bounds.size.height),
                            );
                            let _ = window.paint_image(
                                rect,
                                rect,
                                Corners::all(px(5.)),
                                image.clone(),
                                0,
                                false,
                            );
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        }
        Some(ReviewImage::Failed) => div()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .text_size(px(12.))
            .text_color(theme.muted)
            .child(tr("Image unavailable"))
            .into_any_element(),
        None | Some(ReviewImage::Decoding) => div()
            .w(px(220.))
            .h(px(120.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.))
            .text_color(theme.faint)
            .child(tr("Loading image\u{2026}"))
            .into_any_element(),
    };

    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .w_full()
        .child(media)
        .when(!caption.is_empty(), |wrap| {
            wrap.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(SharedString::from(caption.to_owned())),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{BlockId, Image, ImageFit, ImageWidth, OrderKey, PixelSize, SpaceId};
    use std::num::NonZeroU32;

    const HASH: &str = "919297fff5c8b79844d4e888db05983b1dba339fb4485112b6dbd65fa4e18223";

    #[test]
    fn parses_fenced_code_and_inline_image_segments() {
        let text = format!("Header\n```rs\nlet x = 1;\n```\n![Diagram](image:{HASH})");
        let marks = Marks::plain(text.len() as u32);
        let segs = parse_segments(&text, &marks, &[]);
        assert_eq!(segs.len(), 3);
        assert!(matches!(&segs[0], CardSegment::Text { text, .. } if text == "Header"));
        assert_eq!(
            segs[1],
            CardSegment::Code {
                lang: CodeLang::Rust,
                code: "let x = 1;".into(),
            }
        );
        assert_eq!(
            segs[2],
            CardSegment::Image {
                hash: ImageHash::parse(HASH).unwrap(),
                caption: "Diagram".into(),
            }
        );
    }

    #[test]
    fn attaches_following_image_block_to_answer_side() {
        let space = SpaceId::from_bytes(&[1; 16]).unwrap();
        let card = Block::from_stored(
            BlockId::from_bytes(&[1; 16]).unwrap(),
            space,
            None,
            OrderKey::from_bytes(vec![0x80]).unwrap(),
            BlockKind::Card,
            "What is shown?\nA cell".into(),
            Marks::plain(21),
            None,
        )
        .unwrap();
        let img = Block::from_stored(
            BlockId::from_bytes(&[2; 16]).unwrap(),
            space,
            None,
            OrderKey::from_bytes(vec![0x81]).unwrap(),
            BlockKind::Image {
                image: Image {
                    hash: ImageHash::parse(HASH).unwrap(),
                    size: PixelSize {
                        width: NonZeroU32::new(640).unwrap(),
                        height: NonZeroU32::new(480).unwrap(),
                    },
                },
                fit: ImageFit::Own(ImageWidth::from_stored(400).unwrap()),
            },
            String::new(),
            Marks::plain(0),
            None,
        )
        .unwrap();
        let doc = Document::pages(space, vec![card.clone(), img], vec![]).unwrap();
        let rich = build_rich_card(&card, &doc, 0, Side::Answer);
        assert_eq!(rich.image_hashes, vec![ImageHash::parse(HASH).unwrap()]);
    }

    #[test]
    fn an_image_after_a_lines_words_shows_under_them() {
        let text = format!("What is this? ![image](image:{HASH})");
        let segments = parse_segments(&text, &Marks::plain(text.len() as u32), &[]);
        assert!(
            matches!(&segments[..], [CardSegment::Text { text, .. }, CardSegment::Image { hash, .. }]
                if text == "What is this?" && *hash == ImageHash::parse(HASH).unwrap()),
            "{segments:?}"
        );
    }
}
