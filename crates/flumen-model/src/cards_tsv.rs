//! Lightweight Anki-compatible tab-separated (`.tsv` / `.txt`) flashcard
//! export and import.
//!
//! Exported files begin with Anki 2.1.54+ header directives (`#separator:tab`,
//! `#html:true`, `#tags column:3`) so Anki imports them cleanly without
//! treating a header row as a card.

use crate::cloze::{has_clozes, parse_clozes, slice_marks};
use crate::document::{Block, BlockKind, CardParts};
use crate::export::{file_stem, sanitize_file_stem};
use crate::marks::{Mark, MarkSpan, Marks};
use crate::space::Space;

/// Default `<name>-cards.tsv` filename for exporting a Space's flashcards.
pub fn cards_tsv_file_name(space: &Space) -> String {
    format!("{}-cards.tsv", file_stem(space))
}

/// Default `<label>-cards.tsv` filename for exporting a `#tag` or Flumen
/// session's flashcards.
pub fn group_cards_tsv_file_name(label: &str) -> String {
    format!("{}-cards.tsv", sanitize_file_stem(label))
}

/// Exports flashcards as an Anki-compatible UTF-8 tab-separated file with
/// `#separator:tab`, `#html:true`, and `#tags column:3`.
///
/// Each entry pairs a `BlockKind::Card` block with the note's tag names.
pub fn export_cards_tsv(cards: &[(&Block, Vec<String>)]) -> String {
    let mut out = String::from("#separator:tab\n#html:true\n#tags column:3\n");
    for (block, tags) in cards {
        if block.kind() != BlockKind::Card || !block.has_text() {
            continue;
        }
        let text = block.text();
        let marks = block.marks();
        let clozes = parse_clozes(text);
        let (front_html, back_html) = if !clozes.is_empty() {
            if let Some(nl) = text.find('\n') {
                let any_past_nl = clozes.iter().any(|span| span.full.end > nl);
                if !any_past_nl {
                    let head = &text[..nl];
                    let head_marks = slice_marks(marks, 0..nl, head);
                    let tail = &text[nl + 1..];
                    let tail_marks = slice_marks(marks, nl + 1..text.len(), tail);
                    let (norm_head, norm_marks) =
                        normalize_clozes_preserving_marks(head, &head_marks);
                    (
                        to_anki_html(&norm_head, &norm_marks),
                        to_anki_html(tail, &tail_marks),
                    )
                } else {
                    let (norm_text, norm_marks) = normalize_clozes_preserving_marks(text, marks);
                    (to_anki_html(&norm_text, &norm_marks), String::new())
                }
            } else {
                let (norm_text, norm_marks) = normalize_clozes_preserving_marks(text, marks);
                (to_anki_html(&norm_text, &norm_marks), String::new())
            }
        } else {
            let parts = CardParts::of(text);
            let q_range = parts.question.start as usize..parts.question.end as usize;
            let q_text = &text[q_range.clone()];
            let q_marks = slice_marks(marks, q_range, q_text);
            let back = match parts.answer {
                Some(a_range) => {
                    let range = a_range.start as usize..a_range.end as usize;
                    let a_text = &text[range.clone()];
                    let a_marks = slice_marks(marks, range, a_text);
                    to_anki_html(a_text, &a_marks)
                }
                None => String::new(),
            };
            (to_anki_html(q_text, &q_marks), back)
        };

        let tag_field = format_anki_tags(tags);
        let front_field = escape_leading_hash(&sanitize_tsv_field(&front_html));
        out.push_str(&front_field);
        out.push('\t');
        out.push_str(&sanitize_tsv_field(&back_html));
        out.push('\t');
        out.push_str(&sanitize_tsv_field(&tag_field));
        out.push('\n');
    }
    out
}

/// Parses an Anki-compatible `.tsv` or `.txt` file into Flumen flashcard
/// `(text, Marks)` pairs. Honors leading `#separator:` and `#html:` directives
/// and RFC-4180 quoting.
pub fn parse_cards_tsv(input: &str) -> Vec<(String, Marks)> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut sep = '\t';
    let mut html_mode = true;

    // Parse leading `#` directives/comments only before the first data record.
    let mut rest = input;
    while !rest.is_empty() {
        let line_end = rest.find('\n').unwrap_or(rest.len());
        let line = rest[..line_end].trim_end_matches('\r');
        let advance = (line_end + 1).min(rest.len());
        if line.trim().is_empty() {
            rest = &rest[advance..];
            continue;
        }
        if let Some(directive) = line.strip_prefix('#') {
            if let Some(kind) = directive
                .strip_prefix("separator:")
                .or_else(|| directive.strip_prefix("SEPARATOR:"))
            {
                let kind = kind.trim().to_ascii_lowercase();
                sep = match kind.as_str() {
                    "tab" | "\\t" => '\t',
                    "semicolon" | ";" => ';',
                    "comma" | "," => ',',
                    "pipe" | "|" => '|',
                    _ => sep,
                };
            } else if let Some(val) = directive
                .strip_prefix("html:")
                .or_else(|| directive.strip_prefix("HTML:"))
            {
                let val = val.trim().to_ascii_lowercase();
                if val == "false" || val == "0" {
                    html_mode = false;
                } else if val == "true" || val == "1" {
                    html_mode = true;
                }
            }
            rest = &rest[advance..];
            continue;
        }
        break;
    }

    cards_from_records(parse_delimited_records(rest, sep), html_mode)
}

/// Why a `.csv` file gave no flashcards.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CsvCardsError {
    /// No row holds a question in its first column and an answer in its
    /// second.
    NoPairs,
}

/// The words a first row uses to name the front and the back columns, in
/// lower case, which a header row of a flashcard `.csv` file holds instead
/// of a card: English, and the same words in the languages Flumen speaks
/// where they are short and plain.
const FRONT_WORDS: &[&str] = &[
    "front",
    "question",
    "term",
    "q",
    "prompt",
    "word",
    "recto",
    "frage",
    "begriff",
    "vorderseite",
    "pregunta",
    "término",
    "termino",
    "anverso",
    "frente",
    "pergunta",
    "termo",
    "domanda",
    "termine",
    "fronte",
    "vraag",
    "voorkant",
    "pytanie",
    "pojęcie",
    "вопрос",
    "термин",
    "питання",
    "soru",
    "terim",
    "ön",
    "câu hỏi",
    "pertanyaan",
    "istilah",
    "質問",
    "問題",
    "表",
    "问题",
    "正面",
    "질문",
    "앞면",
    "प्रश्न",
    "سؤال",
];
const BACK_WORDS: &[&str] = &[
    "back",
    "answer",
    "definition",
    "a",
    "response",
    "meaning",
    "verso",
    "antwort",
    "rückseite",
    "respuesta",
    "definición",
    "definicion",
    "reverso",
    "resposta",
    "definição",
    "risposta",
    "definizione",
    "retro",
    "antwoord",
    "achterkant",
    "odpowiedź",
    "definicja",
    "ответ",
    "определение",
    "відповідь",
    "cevap",
    "yanıt",
    "tanım",
    "arka",
    "câu trả lời",
    "jawaban",
    "definisi",
    "回答",
    "答え",
    "裏",
    "答案",
    "背面",
    "답",
    "답변",
    "뒷면",
    "उत्तर",
    "جواب",
    "إجابة",
];

/// Whether `row` names the columns, as a header row does, instead of
/// holding a card.
fn is_header(row: &[String]) -> bool {
    let word = |at: usize| {
        row.get(at)
            .map(|cell| cell.trim().trim_end_matches(':').to_lowercase())
            .unwrap_or_default()
    };
    FRONT_WORDS.contains(&word(0).as_str()) && BACK_WORDS.contains(&word(1).as_str())
}

/// Parses a flashcard `.csv` file, such as a study tool's flashcard
/// download: the first column is the question and the second the answer,
/// further columns are left out, and a first row that names the columns
/// (Front and Back, Question and Answer, Term and Definition, Q and A, in
/// any letter case) is skipped. Fields may be quoted, with commas, doubled
/// quotes and line breaks inside; lines end in CRLF or LF; a byte order
/// mark and empty lines are skipped. The text is read as plain text. A
/// file that separates its columns with semicolons or tabs, as some
/// spreadsheets save one, is read too. Rows without both a question and an
/// answer are left out; a file with none is refused.
pub fn parse_cards_csv(input: &str) -> Result<Vec<(String, Marks)>, CsvCardsError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let filled = |cols: &Vec<String>| {
        cols.len() >= 2 && !cols[0].trim().is_empty() && !cols[1].trim().is_empty()
    };
    // Commas first; a file whose rows have no second column by them may
    // be separated by semicolons or tabs.
    let records = [',', ';', '\t']
        .into_iter()
        .map(|sep| parse_delimited_records(input, sep))
        .find(|records| records.iter().any(filled))
        .ok_or(CsvCardsError::NoPairs)?;
    let mut rows: Vec<Vec<String>> = records
        .into_iter()
        .filter(|cols| cols.iter().any(|cell| !cell.trim().is_empty()))
        .collect();
    if rows.first().is_some_and(|first| is_header(first)) {
        rows.remove(0);
    }
    let rows: Vec<Vec<String>> = rows
        .into_iter()
        .filter(filled)
        .map(|mut cols| {
            cols.truncate(2);
            cols
        })
        .collect();
    let cards = cards_from_records(rows, false);
    match cards.is_empty() {
        true => Err(CsvCardsError::NoPairs),
        false => Ok(cards),
    }
}

/// Each record's card: its first field the front and its second the back,
/// read as HTML in `html_mode` and as plain text otherwise. An empty
/// record gives none.
fn cards_from_records(records: Vec<Vec<String>>, html_mode: bool) -> Vec<(String, Marks)> {
    let mut cards = Vec::new();
    for cols in records {
        if cols.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let raw_front = cols.first().map(String::as_str).unwrap_or("");
        let raw_back = cols.get(1).map(String::as_str).unwrap_or("");
        let (front_text, front_marks) = if html_mode {
            parse_html_field(raw_front)
        } else {
            let clean = clean_plain_field(raw_front);
            let marks = Marks::plain(clean.len() as u32);
            (clean, marks)
        };
        let (back_text, back_marks) = if html_mode {
            parse_html_field(raw_back)
        } else {
            let clean = clean_plain_field(raw_back);
            let marks = Marks::plain(clean.len() as u32);
            (clean, marks)
        };

        let front_has_clozes = has_clozes(&front_text);
        let front_clean = if front_has_clozes {
            front_text.trim().to_owned()
        } else {
            front_text.replace('\n', " ").trim().to_owned()
        };
        let back_clean = back_text.trim().to_owned();
        if front_clean.is_empty() && back_clean.is_empty() {
            continue;
        }

        let front_trim_start = front_text
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(front_text.len());
        let back_trim_start = back_text
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(back_text.len());

        let mut combined = String::new();
        let mut spans: Vec<MarkSpan> = Vec::new();

        if !front_clean.is_empty() {
            let trimmed = front_text.trim();
            if front_has_clozes || trimmed.len() == front_clean.len() {
                let f_src_end = front_trim_start + trimmed.len();
                for s in front_marks.spans() {
                    let lo = (s.start as usize).max(front_trim_start);
                    let hi = (s.end as usize).min(f_src_end);
                    if lo < hi {
                        spans.push(MarkSpan {
                            start: (lo - front_trim_start) as u32,
                            end: (hi - front_trim_start) as u32,
                            mark: s.mark,
                        });
                    }
                }
            }
            combined.push_str(&front_clean);
        }

        if !back_clean.is_empty() {
            combined.push('\n');
            let base = combined.len() as u32;
            let b_src_end = back_trim_start + back_clean.len();
            for s in back_marks.spans() {
                let lo = (s.start as usize).max(back_trim_start);
                let hi = (s.end as usize).min(b_src_end);
                if lo < hi {
                    spans.push(MarkSpan {
                        start: base + (lo - back_trim_start) as u32,
                        end: base + (hi - back_trim_start) as u32,
                        mark: s.mark,
                    });
                }
            }
            combined.push_str(&back_clean);
        }

        let marks = Marks::from_spans(&combined, &spans)
            .unwrap_or_else(|_| Marks::plain(combined.len() as u32));
        cards.push((combined, marks));
    }
    cards
}

/// Quote-aware RFC-4180 record splitter supporting `sep`, `""` escapes, and
/// embedded newlines inside quoted fields.
fn parse_delimited_records(input: &str, sep: char) -> Vec<Vec<String>> {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if at_field_start && ch == '"' {
            in_quotes = true;
            at_field_start = false;
            continue;
        }
        if ch == sep {
            row.push(std::mem::take(&mut field));
            at_field_start = true;
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            records.push(std::mem::take(&mut row));
            at_field_start = true;
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            records.push(std::mem::take(&mut row));
            at_field_start = true;
        } else {
            field.push(ch);
            at_field_start = false;
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }
    records
}

fn clean_plain_field(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|&c| !c.is_control() || c == '\n')
        .collect()
}

/// Normalizes shorthand cloze markers (`{{foo}}` -> `{{c1::foo}}`) on prose
/// outside fenced code blocks, shifting `marks` accurately.
fn normalize_clozes_preserving_marks(text: &str, marks: &Marks) -> (String, Marks) {
    let mut out = String::with_capacity(text.len() + 16);
    let mut out_spans: Vec<MarkSpan> = Vec::new();
    let src_spans = marks.spans();
    let mut offset = 0usize;
    let mut in_fence = false;

    for raw_line in text.split_inclusive('\n') {
        let line_end = offset + raw_line.len();
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            copy_with_marks(&mut out, &mut out_spans, text, &src_spans, offset..line_end);
            offset = line_end;
            continue;
        }
        if in_fence {
            copy_with_marks(&mut out, &mut out_spans, text, &src_spans, offset..line_end);
            offset = line_end;
            continue;
        }
        let line_slice = &text[offset..line_end];
        let clozes = parse_clozes(line_slice);
        if clozes.is_empty() {
            copy_with_marks(&mut out, &mut out_spans, text, &src_spans, offset..line_end);
        } else {
            let mut cur = 0usize;
            for cloze in clozes {
                if cloze.full.start > cur {
                    copy_with_marks(
                        &mut out,
                        &mut out_spans,
                        text,
                        &src_spans,
                        offset + cur..offset + cloze.full.start,
                    );
                }
                let prefix = format!("{{{{c{}::", cloze.index);
                out.push_str(&prefix);
                copy_with_marks(
                    &mut out,
                    &mut out_spans,
                    text,
                    &src_spans,
                    offset + cloze.content.start..offset + cloze.content.end,
                );
                if let Some(hint) = &cloze.hint {
                    out.push_str("::");
                    copy_with_marks(
                        &mut out,
                        &mut out_spans,
                        text,
                        &src_spans,
                        offset + hint.start..offset + hint.end,
                    );
                }
                out.push_str("}}");
                cur = cloze.full.end;
            }
            if cur < line_slice.len() {
                copy_with_marks(
                    &mut out,
                    &mut out_spans,
                    text,
                    &src_spans,
                    offset + cur..line_end,
                );
            }
        }
        offset = line_end;
    }

    let remapped =
        Marks::from_spans(&out, &out_spans).unwrap_or_else(|_| Marks::plain(out.len() as u32));
    (out, remapped)
}

fn copy_with_marks(
    out: &mut String,
    out_spans: &mut Vec<MarkSpan>,
    src: &str,
    src_spans: &[MarkSpan],
    range: std::ops::Range<usize>,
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

fn format_anki_tags(tags: &[String]) -> String {
    let mut cleaned: Vec<String> = tags
        .iter()
        .map(|t| {
            t.trim()
                .chars()
                .map(|c| if c.is_whitespace() { '_' } else { c })
                .filter(|c| !c.is_control())
                .collect::<String>()
        })
        .filter(|t| !t.is_empty())
        .collect();
    cleaned.sort();
    cleaned.dedup();
    cleaned.join(" ")
}

fn sanitize_tsv_field(field: &str) -> String {
    field
        .replace('\t', "    ")
        .replace("\r\n", "<br>")
        .replace(['\r', '\n'], "<br>")
}

fn escape_leading_hash(field: &str) -> String {
    if let Some(rest) = field.strip_prefix('#') {
        format!("&#35;{rest}")
    } else {
        field.to_owned()
    }
}

/// Converts a card slice and its inline marks into clean Anki HTML. Fenced
/// code blocks (` ```lang ... ``` `) become `<pre><code>...</code></pre>`.
fn to_anki_html(text: &str, marks: &Marks) -> String {
    if !text.contains("```") {
        return inline_to_html(text, marks);
    }
    let mut out = String::new();
    let mut offset = 0usize;
    let mut in_fence = false;
    let mut code_buf = String::new();
    let mut first_part = true;

    for raw_line in text.split_inclusive('\n') {
        let line_no_nl = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let trimmed = line_no_nl.trim();
        if trimmed.starts_with("```") {
            if !in_fence {
                in_fence = true;
                code_buf.clear();
            } else {
                in_fence = false;
                if !first_part {
                    out.push_str("<br>");
                }
                first_part = false;
                out.push_str("<pre><code>");
                push_escaped_html(&mut out, code_buf.trim_end_matches('\n'));
                out.push_str("</code></pre>");
                code_buf.clear();
            }
            offset += raw_line.len();
            continue;
        }
        if in_fence {
            code_buf.push_str(line_no_nl);
            code_buf.push('\n');
        } else {
            if !first_part {
                out.push_str("<br>");
            }
            first_part = false;
            let line_marks = slice_marks(marks, offset..offset + line_no_nl.len(), line_no_nl);
            out.push_str(&inline_to_html(line_no_nl, &line_marks));
        }
        offset += raw_line.len();
    }
    if in_fence && !code_buf.is_empty() {
        if !first_part {
            out.push_str("<br>");
        }
        out.push_str("<pre><code>");
        push_escaped_html(&mut out, code_buf.trim_end_matches('\n'));
        out.push_str("</code></pre>");
    }
    out
}

fn inline_to_html(text: &str, marks: &Marks) -> String {
    let mut out = String::with_capacity(text.len());
    for (range, set) in marks.runs() {
        let piece = &text[range.start as usize..range.end as usize];
        if set.contains(Mark::Bold) {
            out.push_str("<b>");
        }
        if set.contains(Mark::Italic) {
            out.push_str("<i>");
        }
        if set.contains(Mark::Code) {
            out.push_str("<code>");
        }
        for (i, line) in piece.split('\n').enumerate() {
            if i > 0 {
                out.push_str("<br>");
            }
            push_escaped_html(&mut out, line);
        }
        if set.contains(Mark::Code) {
            out.push_str("</code>");
        }
        if set.contains(Mark::Italic) {
            out.push_str("</i>");
        }
        if set.contains(Mark::Bold) {
            out.push_str("</b>");
        }
    }
    out
}

fn push_escaped_html(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("<br>"),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
}

/// Known HTML tag names interpreted by `parse_html_field`. Everything else
/// (e.g. `x < 3 and y > 5` or `Vec<String>`) is left untouched as literal text.
fn recognized_html_tag(tag_raw: &str) -> Option<&'static str> {
    let tag = tag_raw.trim();
    if tag.is_empty() {
        return None;
    }
    let first = tag.split_whitespace().next()?;
    let lower = first.trim_end_matches('/').to_ascii_lowercase();
    match lower.as_str() {
        "br" => Some("br"),
        "p" => Some("p"),
        "/p" => Some("/p"),
        "div" => Some("div"),
        "/div" => Some("/div"),
        "pre" => Some("pre"),
        "/pre" => Some("/pre"),
        "b" | "strong" => Some("b"),
        "/b" | "/strong" => Some("/b"),
        "i" | "em" => Some("i"),
        "/i" | "/em" => Some("/i"),
        "code" => Some("code"),
        "/code" => Some("/code"),
        "span" | "/span" | "u" | "/u" | "sub" | "/sub" | "sup" | "/sup" => Some("noop"),
        _ => None,
    }
}

/// Parses a single HTML-mode TSV field, turning `<br>` into `\n`, unescaping
/// HTML entities, and capturing `<b>`/`<strong>`, `<i>`/`<em>`, and `<code>`
/// as Flumen `Marks` (supporting nested tags with depth counters).
fn parse_html_field(raw: &str) -> (String, Marks) {
    let mut text = String::with_capacity(raw.len());
    let mut spans: Vec<MarkSpan> = Vec::new();
    let mut bold_depth: usize = 0;
    let mut bold_start: Option<u32> = None;
    let mut italic_depth: usize = 0;
    let mut italic_start: Option<u32> = None;
    let mut code_depth: usize = 0;
    let mut code_start: Option<u32> = None;
    let mut in_pre = false;

    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(end_rel) = raw[i + 1..].find('>')
        {
            let tag_raw = &raw[i + 1..i + 1 + end_rel];
            if !tag_raw.contains('<')
                && let Some(name) = recognized_html_tag(tag_raw)
            {
                let pos = text.len() as u32;
                match name {
                    "br" => text.push('\n'),
                    "p" | "/p" | "div" | "/div" => {
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                    }
                    "pre" => {
                        in_pre = true;
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push_str("```\n");
                    }
                    "/pre" => {
                        in_pre = false;
                        if !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push_str("```");
                    }
                    "b" => {
                        if bold_depth == 0 {
                            bold_start = Some(pos);
                        }
                        bold_depth += 1;
                    }
                    "/b" => {
                        if bold_depth > 0 {
                            bold_depth -= 1;
                            if bold_depth == 0
                                && let Some(start) = bold_start.take()
                                && start < pos
                            {
                                spans.push(MarkSpan {
                                    start,
                                    end: pos,
                                    mark: Mark::Bold,
                                });
                            }
                        }
                    }
                    "i" => {
                        if italic_depth == 0 {
                            italic_start = Some(pos);
                        }
                        italic_depth += 1;
                    }
                    "/i" => {
                        if italic_depth > 0 {
                            italic_depth -= 1;
                            if italic_depth == 0
                                && let Some(start) = italic_start.take()
                                && start < pos
                            {
                                spans.push(MarkSpan {
                                    start,
                                    end: pos,
                                    mark: Mark::Italic,
                                });
                            }
                        }
                    }
                    "code" if !in_pre => {
                        if code_depth == 0 {
                            code_start = Some(pos);
                        }
                        code_depth += 1;
                    }
                    "/code" if !in_pre && code_depth > 0 => {
                        code_depth -= 1;
                        if code_depth == 0
                            && let Some(start) = code_start.take()
                            && start < pos
                        {
                            spans.push(MarkSpan {
                                start,
                                end: pos,
                                mark: Mark::Code,
                            });
                        }
                    }
                    _ => {}
                }
                i += end_rel + 2;
                continue;
            }
        }
        if bytes[i] == b'&'
            && let Some((decoded, consumed)) = decode_entity(&raw[i..])
        {
            if !decoded.is_control() || decoded == '\n' {
                text.push(decoded);
            }
            i += consumed;
            continue;
        }
        let Some(ch) = raw[i..].chars().next() else {
            break;
        };
        if !ch.is_control() || ch == '\n' {
            text.push(ch);
        }
        i += ch.len_utf8();
    }

    let end = text.len() as u32;
    if let Some(start) = bold_start
        && start < end
    {
        spans.push(MarkSpan {
            start,
            end,
            mark: Mark::Bold,
        });
    }
    if let Some(start) = italic_start
        && start < end
    {
        spans.push(MarkSpan {
            start,
            end,
            mark: Mark::Italic,
        });
    }
    if let Some(start) = code_start
        && start < end
    {
        spans.push(MarkSpan {
            start,
            end,
            mark: Mark::Code,
        });
    }

    let marks =
        Marks::from_spans(&text, &spans).unwrap_or_else(|_| Marks::plain(text.len() as u32));
    (text, marks)
}

fn decode_entity(s: &str) -> Option<(char, usize)> {
    const NAMED: &[(&str, char)] = &[
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&#39;", '\''),
        ("&apos;", '\''),
        ("&nbsp;", ' '),
    ];
    for &(pat, ch) in NAMED {
        if s.starts_with(pat) {
            return Some((ch, pat.len()));
        }
    }
    if let Some(rest) = s.strip_prefix("&#")
        && let Some(semi) = rest.find(';')
        && semi <= 8
    {
        let num = &rest[..semi];
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        let ch = char::from_u32(code)?;
        return Some((ch, 2 + semi + 1));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flashcard download shaped as a study tool gives one: a header,
    /// quoted fields with commas, doubled quotes and a line break, CRLF
    /// line ends, a byte order mark, an empty line and a third column.
    #[test]
    fn a_csv_download_reads_as_question_and_answer() {
        let csv = "\u{feff}\"Front\",\"Back\"\r\n\
                   \"What is 2, plus 2?\",\"4\"\r\n\
                   \r\n\
                   \"Who said \"\"hello\"\"?\",\"A friend,\r\nat the door\",extra\r\n\
                   Plain question,Plain answer\r\n";
        let cards = parse_cards_csv(csv).unwrap();
        let texts: Vec<&str> = cards.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "What is 2, plus 2?\n4",
                "Who said \"hello\"?\nA friend,\nat the door",
                "Plain question\nPlain answer",
            ]
        );
    }

    #[test]
    fn a_csv_header_is_skipped_in_any_case_and_a_card_row_is_kept() {
        for header in ["question,answer", "TERM,Definition", "Q,A", "Frage,Antwort"] {
            let cards = parse_cards_csv(&format!("{header}\nsun,star\n")).unwrap();
            assert_eq!(cards.len(), 1, "{header}");
            assert_eq!(cards[0].0, "sun\nstar");
        }
        // A first row that is a card stays one.
        let cards = parse_cards_csv("Front of house,Back of house\nsun,star").unwrap();
        assert_eq!(cards.len(), 2);
    }

    #[test]
    fn a_csv_with_lf_ends_or_semicolons_reads_too() {
        assert_eq!(parse_cards_csv("a,b\nc,d").unwrap().len(), 2);
        let cards = parse_cards_csv("Vraag;Antwoord\nzon;ster\n").unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].0, "zon\nster");
    }

    #[test]
    fn a_csv_without_two_filled_columns_is_refused() {
        assert_eq!(parse_cards_csv(""), Err(CsvCardsError::NoPairs));
        assert_eq!(
            parse_cards_csv("one column\nanother\n"),
            Err(CsvCardsError::NoPairs)
        );
        assert_eq!(
            parse_cards_csv("Front,Back\nonly a question,\n,only an answer\n"),
            Err(CsvCardsError::NoPairs)
        );
        // Rows without both are left out of a file that has others.
        let cards = parse_cards_csv("q1,a1\nq2,\nq3,a3").unwrap();
        assert_eq!(cards.len(), 2);
    }
    use crate::id::{BlockId, SpaceId};
    use crate::order::OrderKey;

    fn card_block(n: u8, text: &str, spans: &[MarkSpan]) -> Block {
        Block::from_stored(
            BlockId::from_bytes(&[n; 16]).unwrap(),
            SpaceId::from_bytes(&[1; 16]).unwrap(),
            None,
            OrderKey::from_bytes(vec![0x80 + n]).unwrap(),
            BlockKind::Card,
            text.to_owned(),
            Marks::from_spans(text, spans).unwrap(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn exports_and_round_trips_formatted_and_cloze_cards() {
        let q_a = card_block(
            1,
            "What is a & b?\nBold and code\nSecond line",
            &[
                MarkSpan {
                    start: 15,
                    end: 19,
                    mark: Mark::Bold,
                },
                MarkSpan {
                    start: 24,
                    end: 28,
                    mark: Mark::Code,
                },
            ],
        );
        let cloze = card_block(2, "The {{mitochondria}} powers cells.\nExtra note", &[]);
        let tsv = export_cards_tsv(&[
            (&q_a, vec!["Bio 101".into(), "Exam".into()]),
            (&cloze, vec!["Bio 101".into()]),
        ]);

        assert!(tsv.starts_with("#separator:tab\n#html:true\n#tags column:3\n"));
        assert!(tsv.contains(
            "What is a &amp; b?\t<b>Bold</b> and <code>code</code><br>Second line\tBio_101 Exam\n"
        ));
        assert!(tsv.contains("The {{c1::mitochondria}} powers cells.\tExtra note\tBio_101\n"));

        let imported = parse_cards_tsv(&tsv);
        assert_eq!(imported.len(), 2);
        assert_eq!(imported[0].0, "What is a & b?\nBold and code\nSecond line");
        assert_eq!(imported[0].1.spans().len(), 2);
        assert_eq!(
            imported[1].0,
            "The {{c1::mitochondria}} powers cells.\nExtra note"
        );
    }

    #[test]
    fn preserves_multiline_code_quotes_leading_hash_and_angle_brackets() {
        let code_card = card_block(
            1,
            "#include \"stdio.h\"\n```c\nint a = 1;\nint b = 2;\n```",
            &[],
        );
        let tsv = export_cards_tsv(&[(&code_card, vec![])]);
        assert!(tsv.contains("&#35;include &quot;stdio.h&quot;"));
        assert!(tsv.contains("<pre><code>int a = 1;<br>int b = 2;</code></pre>"));

        let imported = parse_cards_tsv(&tsv);
        assert_eq!(imported.len(), 1);
        assert_eq!(
            imported[0].0,
            "#include \"stdio.h\"\n```\nint a = 1;\nint b = 2;\n```"
        );

        // Math inequalities, Rust generics, quoted comma fields, and #html:false.
        let tricky = "#separator:comma\n#html:true\n\"x < 3 and y > 5\",\"Vec<String>\"\n";
        let parsed = parse_cards_tsv(tricky);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "x < 3 and y > 5\nVec<String>");

        let plain_mode = "#separator:tab\n#html:false\n<b>literal</b>\t<i>tags</i>\n";
        let parsed_plain = parse_cards_tsv(plain_mode);
        assert_eq!(parsed_plain.len(), 1);
        assert_eq!(parsed_plain[0].0, "<b>literal</b>\n<i>tags</i>");
    }

    #[test]
    fn handles_bold_wrapping_cloze_and_multiline_cloze() {
        let text = "{{c1::answer}}";
        let bold_cloze = card_block(
            1,
            text,
            &[MarkSpan {
                start: 0,
                end: text.len() as u32,
                mark: Mark::Bold,
            }],
        );
        let multiline = card_block(2, "Line {{c1::one\ntwo}}", &[]);
        let tsv = export_cards_tsv(&[(&bold_cloze, vec![]), (&multiline, vec![])]);
        assert!(tsv.contains("{{c1::<b>answer</b>}}\t\t\n"));
        assert!(tsv.contains("Line {{c1::one<br>two}}\t\t\n"));
    }

    #[test]
    fn parses_plain_tsv_with_bom_crlf_and_nested_bold() {
        let raw = "\u{feff}# comment\r\nQ1\t<b>a <b>b</b> c</b>&#0;\r\n\r\nQ2\tLine 1<br>Line 2\ttag1\r\n";
        let imported = parse_cards_tsv(raw);
        assert_eq!(imported.len(), 2);
        assert_eq!(imported[0].0, "Q1\na b c");
        assert_eq!(imported[0].1.spans().len(), 1);
        assert_eq!(imported[1].0, "Q2\nLine 1\nLine 2");
    }
}
