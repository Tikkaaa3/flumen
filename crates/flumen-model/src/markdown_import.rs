//! Markdown → Flumen block parser for Note Pages and Canvas text boxes.
//!
//! Preserves headings (`#`, `##`, `###`), bulleted lists, numbered lists,
//! checklists (`- [ ]` / `- [x]`), each up to four levels deep, quotes
//! (`> `), fenced code blocks with language detection, inline marks
//! (`**bold**`, `*italic*`, `` `code` ``), web links (`[text](url)` and
//! `<https://...>`), `[[Title]]` links to notes, which
//! [`link_note_titles`] resolves, and flashcards (`**Q:**` / `**A:**` or `?? `
//! shorthand, with cloze syntax preserved).

use std::borrow::Cow;
use std::ops::Range;

use crate::callout::{Callout, CalloutName};
use crate::code_lang::CodeLang;
use crate::document::MAX_DEPTH;
use crate::document::{BlockKind, HeadingLevel};
use crate::id::SpaceId;
use crate::marks::{LinkSpan, LinkTarget, Mark, MarkSpan, Marks, WebUrl};
use crate::table::{ColAlign, Table};
use crate::tag::TagColor;

/// One parsed Flumen block ready to insert into a `Document` via `Tx`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParsedBlock {
    pub kind: BlockKind,
    pub text: String,
    pub marks: Marks,
    /// An image's alt text; empty for every other kind.
    pub alt: String,
    /// How many levels in a list line sits, 0 to `MAX_DEPTH`; 0 for every
    /// other kind.
    pub depth: u8,
    /// Each `[[Title]]` or `[[Title|text]]` in the text, as the bytes of the
    /// whole of it, brackets included. It stays that text until
    /// [`link_note_titles`] makes the ones a note has the title of links.
    pub note_titles: Vec<Range<u32>>,
    /// The colour of a card's edge strip; `None` for every other kind.
    pub color: Option<TagColor>,
}

impl ParsedBlock {
    pub fn plain(kind: BlockKind, text: String) -> ParsedBlock {
        let marks = Marks::plain(text.len() as u32);
        ParsedBlock {
            color: None,
            kind,
            text,
            marks,
            alt: String::new(),
            depth: 0,
            note_titles: vec![],
        }
    }

    /// The same block `depth` levels in, which only a list line keeps.
    /// The block with a card's colour. Only a card keeps one.
    pub fn with_color(mut self, color: Option<TagColor>) -> ParsedBlock {
        self.color = color.filter(|_| self.kind == BlockKind::Card);
        self
    }

    pub fn with_depth(mut self, depth: u8) -> ParsedBlock {
        self.depth = match self.kind.is_list() {
            true => depth.min(MAX_DEPTH),
            false => 0,
        };
        self
    }

    /// A Pages image already stored, shown `width` wide, with `alt` text.
    pub fn image(image: crate::Image, width: f32, alt: &str) -> ParsedBlock {
        let width = crate::ImageWidth::clamped(width)
            .or_else(|| crate::ImageWidth::clamped(crate::ImageWidth::MIN as f32))
            .expect("the smallest width");
        ParsedBlock {
            color: None,
            kind: BlockKind::Image {
                image,
                fit: crate::ImageFit::Own(width),
            },
            text: String::new(),
            marks: Marks::default(),
            alt: crate::clean_alt(alt),
            depth: 0,
            note_titles: vec![],
        }
    }

    pub fn with_marks(kind: BlockKind, text: String, marks: Marks) -> ParsedBlock {
        let marks = if kind.is_code() || marks.len() as usize != text.len() {
            Marks::plain(text.len() as u32)
        } else {
            marks
        };
        ParsedBlock {
            color: None,
            kind,
            text,
            marks,
            alt: String::new(),
            depth: 0,
            note_titles: vec![],
        }
    }

    /// The same block with the `[[Title]]`s inline parsing found in it.
    fn with_note_titles(mut self, found: Vec<Range<u32>>) -> ParsedBlock {
        if !self.kind.is_code() && self.text.len() == self.marks.len() as usize {
            self.note_titles = found;
        }
        self
    }
}

/// The title and the text of a `[[Title]]` or `[[Title|text]]`, given the
/// whole of it. A backslash keeps the next `[`, `]`, `|`, or backslash in
/// the title or the text, as an export writes a note card's title that
/// holds one: `[[\[Draft\] Plan]]`.
fn note_title_parts(whole: &str) -> Option<(String, String)> {
    let inner = whole.strip_prefix("[[")?.strip_suffix("]]")?;
    let mut parts = vec![String::new()];
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(next @ ('[' | ']' | '|' | '\\')) => parts.last_mut()?.push(next),
                Some(next) => {
                    let last = parts.last_mut()?;
                    last.push('\\');
                    last.push(next);
                }
                None => parts.last_mut()?.push('\\'),
            },
            '|' if parts.len() == 1 => parts.push(String::new()),
            c => parts.last_mut()?.push(c),
        }
    }
    let title = parts[0].trim().to_owned();
    let shown = parts
        .get(1)
        .map_or(title.clone(), |shown| shown.trim().to_owned());
    (!title.is_empty() && !shown.is_empty()).then_some((title, shown))
}

/// `title` as `[[` and `]]` hold it: each `[`, `]`, `|`, and backslash
/// after a backslash, which `note_title_parts` takes out again.
pub(crate) fn escape_note_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    for c in title.chars() {
        if matches!(c, '[' | ']' | '|' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Makes each `[[Title]]` in `blocks` a link to the note `resolve` names for
/// its title, showing its text. One `resolve` turns down stays text as it
/// was, brackets and all.
pub fn link_note_titles(blocks: &mut [ParsedBlock], resolve: &dyn Fn(&str) -> Option<SpaceId>) {
    for block in blocks {
        let found = std::mem::take(&mut block.note_titles);
        for range in found.into_iter().rev() {
            let (start, end) = (range.start as usize, range.end as usize);
            let Some(whole) = block.text.get(start..end) else {
                continue;
            };
            let Some((title, shown)) = note_title_parts(whole) else {
                continue;
            };
            let Some(note) = resolve(&title) else {
                continue;
            };
            let len = shown.len() as u32;
            let set = block.marks.inherited_at(range.end);
            block.marks.insert(range.end, len, set);
            block.marks.remove(range.start..range.end);
            block.text.replace_range(start..end, &shown);
            block
                .marks
                .set_link(range.start..range.start + len, Some(LinkTarget::Note(note)));
        }
    }
}

/// Parses a Markdown fence info string (e.g. `rust`, `rs`, `python`, `py`,
/// `typescript`, `ts`, `c++`, `bash`) into a Flumen `CodeLang`.
pub fn parse_code_lang(info: &str) -> CodeLang {
    let token = fence_token(info);
    if let Some(lang) = CodeLang::parse(&token) {
        return lang;
    }
    match token.as_str() {
        "rs" => CodeLang::Rust,
        "py" | "py3" | "python3" => CodeLang::Python,
        "javascript" | "jsx" | "mjs" | "cjs" => CodeLang::JavaScript,
        "typescript" | "tsx" | "mts" | "cts" => CodeLang::TypeScript,
        "h" => CodeLang::C,
        "c++" | "cc" | "cxx" | "hpp" | "hh" => CodeLang::Cpp,
        "c#" | "cs" => CodeLang::CSharp,
        "golang" => CodeLang::Go,
        "jsonc" | "json5" => CodeLang::Json,
        "sqlite" | "postgres" | "postgresql" | "mysql" | "tsql" => CodeLang::Sql,
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "pwsh" | "powershell" => CodeLang::Shell,
        "htm" | "xml" | "svg" => CodeLang::Html,
        "scss" | "sass" | "less" => CodeLang::Css,
        _ => CodeLang::Plain,
    }
}

/// Whether a fence's info string asks for no highlighting: none at all, or
/// a name for plain text.
fn is_plain_info(info: &str) -> bool {
    matches!(
        fence_token(info).as_str(),
        "" | "plain" | "text" | "txt" | "plaintext"
    )
}

/// A fence info string's language word, lowercased (`bash` in "bash {1}").
fn fence_token(info: &str) -> String {
    info.trim()
        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Something written in Markdown that Flumen has no block or mark for, and
/// what the parser made of it instead.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ImportNote {
    /// The input line it starts on, counting from 1.
    pub line: usize,
    /// What was written: `table`, `blockquote`, `link`, ...
    pub construct: &'static str,
    /// What it became.
    pub became: Cow<'static, str>,
}

/// What a web image becomes, as the note says it.
pub const WEB_IMAGE_BECAME: &str =
    "text; Flumen doesn't download images, so save it and pass the file path";

/// Parses UTF-8 Markdown into Flumen blocks using CommonMark paragraph rules
/// (consecutive plain lines join into one paragraph; blank lines start new
/// paragraphs). Used for Note Pages.
pub fn parse_markdown(input: &str) -> Vec<ParsedBlock> {
    parse_markdown_report(input).0
}

/// [`parse_markdown`], with a note for each thing Flumen can't hold as
/// written and so converted: a link that
/// isn't to a web page or a mail address `text (url)`, a list item deeper
/// than four levels the fourth level, and a quote inside a quote one quote.
pub fn parse_markdown_report(input: &str) -> (Vec<ParsedBlock>, Vec<ImportNote>) {
    let mut notes = Notes::default();
    let blocks = parse_markdown_inner(input, false, &mut notes);
    (blocks, notes.0)
}

/// Parses UTF-8 Markdown for Canvas text boxes, preserving single `\n` breaks
/// between plain lines as separate paragraph blocks so stacked short lines
/// (titles, subtitles, key/value captions) stay on separate lines.
pub fn parse_canvas_markdown(input: &str) -> Vec<ParsedBlock> {
    parse_markdown_inner(input, true, &mut Notes::default())
}

#[derive(Default)]
struct Notes(Vec<ImportNote>);

impl Notes {
    fn add(&mut self, line: usize, construct: &'static str, became: impl Into<Cow<'static, str>>) {
        let seen = self
            .0
            .iter()
            .any(|n| n.line == line && n.construct == construct);
        if !seen {
            self.0.push(ImportNote {
                line,
                construct,
                became: became.into(),
            });
        }
    }
}

/// Paragraphs whose lines were joined, which share one note.
struct JoinedRun {
    /// Its note in `Notes`.
    note: usize,
    paragraphs: usize,
    lines: usize,
}

impl Notes {
    /// Counts one more paragraph of `lines` joined lines, starting at input
    /// line `line`, into `run`.
    fn joined(&mut self, run: Option<JoinedRun>, line: usize, lines: usize) -> JoinedRun {
        let mut run = run.unwrap_or_else(|| {
            self.0.push(ImportNote {
                line,
                construct: "lines joined",
                became: Cow::Borrowed(""),
            });
            JoinedRun {
                note: self.0.len() - 1,
                paragraphs: 0,
                lines: 0,
            }
        });
        run.paragraphs += 1;
        run.lines += lines;
        let what = match run.paragraphs {
            1 => format!("one paragraph ({} lines)", run.lines),
            n => format!(
                "one paragraph each ({n} paragraphs from here on, {} lines)",
                run.lines
            ),
        };
        self.0[run.note].became = Cow::Owned(format!(
            "{what}; leave a blank line between lines, or make them list items, to keep them apart"
        ));
        run
    }
}

/// A list's indents, outermost first, and where its last item ended, so
/// an item knows how deep it is.
#[derive(Default)]
struct ListIndents {
    indents: Vec<usize>,
    ends_at: usize,
}

impl ListIndents {
    /// The level of an item indented `indent` that starts block `at`: 1
    /// at the top. A block that isn't an item in between starts a new list.
    fn level(&mut self, indent: usize, at: usize) -> usize {
        if self.ends_at != at {
            self.indents.clear();
        }
        while self.indents.last().is_some_and(|&last| last > indent) {
            self.indents.pop();
        }
        if self.indents.last().is_none_or(|&last| last < indent) {
            self.indents.push(indent);
        }
        self.ends_at = at + 1;
        self.indents.len()
    }
}

/// Inline Markdown at input line `line` as text and marks, noting what it
/// had that Flumen doesn't keep.
fn inline(raw: &str, line: usize, notes: &mut Notes) -> (String, Marks, Vec<Range<u32>>) {
    let raw = without_link_marks(raw);
    let (rewritten, found, urls) = rewrite_inline(&raw);
    if found.links {
        notes.add(line, "link", "text (url)");
    }
    if found.web_images {
        notes.add(line, "web image", WEB_IMAGE_BECAME);
    }
    if found.images {
        notes.add(
            line,
            "image in text",
            "text; put an image on a line of its own to add it",
        );
    }
    if found.footnotes {
        notes.add(line, "footnote", "text");
    }
    if found.html {
        notes.add(line, "html", "text");
    }
    parse_inline_raw(&rewritten, urls)
}

fn parse_markdown_inner(
    input: &str,
    preserve_line_breaks: bool,
    notes: &mut Notes,
) -> Vec<ParsedBlock> {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    // The indents of the list the last block is in.
    let mut list = ListIndents::default();
    // Every paragraph whose lines were joined, under one note.
    let mut joined_run: Option<JoinedRun> = None;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        let line_no = i + 1;

        // 1. Fenced code block (``` or ~~~).
        if let Some((fence_ch, fence_len, info)) = parse_fence_open(trimmed) {
            let lang = parse_code_lang(info);
            let token = fence_token(info);
            if lang == CodeLang::Plain && !is_plain_info(info) {
                notes.add(
                    line_no,
                    "code language",
                    "a plain code block, without highlighting",
                );
            } else if lang != CodeLang::Plain && token != lang.key() {
                // Another name for a language Flumen has reads back by
                // Flumen's name, so say so.
                notes.add(
                    line_no,
                    "code language",
                    format!("a {} code block, Flumen's name for {token}", lang.key()),
                );
            }
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                if is_fence_close(lines[i].trim(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                code_lines.push(clean_code_line(lines[i]));
                i += 1;
            }
            let code = code_lines.join("\n");
            blocks.push(ParsedBlock::plain(BlockKind::Code(lang), code));
            continue;
        }

        // 2. Front matter at the very top (`---` ... `---`): a YAML code
        // block, when what is between holds YAML's shape, as **Open**
        // reads front matter.
        if blocks.is_empty()
            && i == first_content_line(&lines)
            && trimmed == "---"
            && let Some(close) = (i + 1..lines.len()).find(|&j| lines[j].trim() == "---")
            && crate::vault::is_front_matter(&lines[i + 1..close])
        {
            let code: Vec<String> = lines[i + 1..close]
                .iter()
                .map(|l| clean_code_line(l))
                .collect();
            blocks.push(ParsedBlock::plain(
                BlockKind::Code(CodeLang::Plain),
                code.join("\n"),
            ));
            notes.add(line_no, "front matter", "code block");
            i = close + 1;
            continue;
        }

        // 3. GFM table: a table, its alignments kept.
        if is_table_at(&lines, i) {
            let start = i;
            while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') {
                i += 1;
            }
            blocks.push(parse_table(&lines[start..i], start, notes));
            continue;
        }

        // 4. Blockquote: its contents, parsed again without the `>`. Its
        // lines of text become quote lines. A quote holds no list, heading,
        // or code, so those come out as they are, with a note.
        if trimmed.starts_with('>') {
            let start = i;
            let mut inner = Vec::new();
            let mut nested = false;
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let line = lines[i].trim();
                nested |= line[1..].trim_start().starts_with('>');
                inner.push(strip_quote(line));
                i += 1;
            }
            if let Some(made) = parse_callout(&inner, start, notes) {
                blocks.extend(made);
                continue;
            }
            if nested {
                notes.add(line_no, "nested quote", "one quote");
            }
            let mut sub = Notes::default();
            let parsed = parse_markdown_inner(&inner.join("\n"), preserve_line_breaks, &mut sub);
            if parsed.iter().any(|b| b.kind != BlockKind::Paragraph) {
                notes.add(
                    line_no,
                    "blockquote",
                    "quote lines, with its lists, headings, and code out of the quote",
                );
            }
            blocks.extend(parsed.into_iter().map(|block| match block.kind {
                BlockKind::Paragraph => ParsedBlock {
                    color: None,
                    kind: BlockKind::Quote,
                    ..block
                },
                _ => block,
            }));
            for note in sub.0 {
                notes.add(note.line + start, note.construct, note.became);
            }
            continue;
        }

        // 5. Thematic break (`---`, `***`, `___`): a divider.
        if is_thematic_break(trimmed) {
            blocks.push(ParsedBlock::plain(BlockKind::Divider, String::new()));
            i += 1;
            continue;
        }

        // 6. Footnote or link reference definition: its own line of text.
        if let Some(construct) = definition_kind(trimmed) {
            let (text, marks, _) = parse_inline_raw(&without_link_marks(trimmed), vec![]);
            blocks.push(ParsedBlock::with_marks(BlockKind::Paragraph, text, marks));
            notes.add(line_no, construct, "text");
            i += 1;
            continue;
        }

        // 7. Flumen-exported or shorthand flashcard (`**Q:** ...` or `?? ...`).
        if let Some(q_raw) = parse_card_question_prefix(trimmed) {
            let mut card_lines = vec![q_raw.to_owned()];
            i += 1;
            if i < lines.len()
                && let Some(a_raw) = parse_card_answer_prefix(lines[i].trim())
            {
                card_lines.push(a_raw.to_owned());
                i += 1;
                while i < lines.len() {
                    let next_trim = lines[i].trim();
                    if next_trim.is_empty() || starts_new_block_after_card(next_trim) {
                        break;
                    }
                    card_lines.push(next_trim.to_owned());
                    i += 1;
                }
            } else if trimmed.starts_with("?? ") || trimmed == "??" {
                // `?? Question` followed by non-empty answer lines until blank or new block.
                while i < lines.len() {
                    let next_trim = lines[i].trim();
                    if next_trim.is_empty() || starts_new_block_after_card(next_trim) {
                        break;
                    }
                    card_lines.push(next_trim.to_owned());
                    i += 1;
                }
            }
            blocks.push(build_card_block(&card_lines, line_no, notes));
            continue;
        }

        // 8. ATX Heading (`#`, `##`, `###`, ...).
        if let Some((level, body)) = parse_heading(trimmed) {
            if trimmed.starts_with("####") {
                notes.add(line_no, "heading level 4-6", "heading 3");
            }
            let (text, marks, titles) = inline(body, line_no, notes);
            blocks.push(
                ParsedBlock::with_marks(BlockKind::Heading(level), text, marks)
                    .with_note_titles(titles),
            );
            i += 1;
            continue;
        }

        // 9. List items: checklist (`- [ ] `, `- [x] `), bulleted (`- `, `* `,
        // `+ `), numbered (`1. `, `1) `). An indented item sits a level in,
        // up to four levels; lines indented under an item continue it.
        let item = parse_checklist(trimmed)
            .map(|(done, body)| (BlockKind::Check { done }, body))
            .or_else(|| parse_bullet(trimmed).map(|body| (BlockKind::Bulleted, body)))
            .or_else(|| parse_numbered(trimmed).map(|body| (BlockKind::Numbered, body)));
        if let Some((kind, body)) = item {
            let indent = indent_width(line);
            let level = list.level(indent, blocks.len());
            if level > MAX_DEPTH as usize + 1 {
                notes.add(
                    line_no,
                    "deep list",
                    "the fourth level; Flumen lists go four levels deep",
                );
            }
            let depth = (level - 1).min(MAX_DEPTH as usize) as u8;
            let mut raw = body.to_owned();
            i += 1;
            while !preserve_line_breaks && i < lines.len() {
                let next = lines[i];
                let next_trim = next.trim();
                if next_trim.is_empty()
                    || indent_width(next) <= indent
                    || starts_new_block(next_trim)
                    || is_table_at(&lines, i)
                {
                    break;
                }
                raw.push(' ');
                raw.push_str(next_trim);
                i += 1;
            }
            let (text, marks, titles) = inline(&raw, line_no, notes);
            blocks.push(
                ParsedBlock::with_marks(kind, text, marks)
                    .with_depth(depth)
                    .with_note_titles(titles),
            );
            continue;
        }

        // 10. Paragraph: in Note Pages collect consecutive plain lines into one
        // paragraph block (CommonMark soft break); in Canvas boxes keep each
        // single `\n` line as its own paragraph block. A `===` or `---` line
        // under it makes it a heading.
        if preserve_line_breaks {
            let (text, marks, titles) = inline(trimmed, line_no, notes);
            i += 1;
            let kind = match lines.get(i).and_then(|l| setext_level(l.trim())) {
                Some(level) => {
                    i += 1;
                    BlockKind::Heading(level)
                }
                None => BlockKind::Paragraph,
            };
            if !text.is_empty() {
                blocks.push(ParsedBlock::with_marks(kind, text, marks).with_note_titles(titles));
            }
        } else {
            let mut para = String::new();
            let mut kind = BlockKind::Paragraph;
            let mut joined = 0;
            while i < lines.len() {
                let next_trim = lines[i].trim();
                if !para.is_empty()
                    && let Some(level) = setext_level(next_trim)
                {
                    kind = BlockKind::Heading(level);
                    i += 1;
                    break;
                }
                if next_trim.is_empty()
                    || (!para.is_empty() && (starts_new_block(next_trim) || is_table_at(&lines, i)))
                {
                    break;
                }
                if !para.is_empty() {
                    para.push(' ');
                }
                para.push_str(next_trim);
                joined += 1;
                i += 1;
            }
            if joined > 1 {
                joined_run = Some(notes.joined(joined_run.take(), line_no, joined));
            }
            let (text, marks, titles) = inline(&para, line_no, notes);
            if !text.is_empty() {
                blocks.push(ParsedBlock::with_marks(kind, text, marks).with_note_titles(titles));
            }
        }
    }

    blocks
}

/// The first line with anything on it.
fn first_content_line(lines: &[&str]) -> usize {
    lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(0)
}

/// Leading whitespace, a tab counting as four spaces.
fn indent_width(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// A quote line without its `>` markers (nested `>>` included) and the one
/// space after them.
fn strip_quote(trimmed: &str) -> &str {
    let mut rest = trimmed;
    while let Some(after) = rest.strip_prefix('>') {
        rest = after.strip_prefix(' ').unwrap_or(after);
        let next = rest.trim_start();
        if !next.starts_with('>') {
            break;
        }
        rest = next;
    }
    rest
}

/// A callout's first line without its `>`: `[!type]`, `-` when it starts
/// folded or `+` when open, then its title. `None` for a quote's line.
pub(crate) fn callout_header(line: &str) -> Option<(Callout, &str)> {
    let rest = line.trim_start().strip_prefix("[!")?;
    let close = rest.find(']')?;
    let name = &rest[..close];
    CalloutName::new(name)?;
    let after = &rest[close + 1..];
    let (folded, title) = match after.as_bytes().first() {
        Some(b'-') => (true, &after[1..]),
        Some(b'+') => (false, &after[1..]),
        _ => (false, after),
    };
    // `[!note]title` with no space is still a callout, as readers take it.
    Some((Callout::of_type(name, folded), title.trim()))
}

/// A quote whose first line is `[!type] Title` as one callout block: its
/// title, then each line of its body as written, with its marks and
/// links. A list line stays a line of text, markers and all, and a heading
/// a bold line, since a callout holds no list or heading. A code block
/// comes out after it, with a note. `inner` is the quote's lines without
/// their `>`, from input line `start` (counting from 0). `None` for a
/// quote that isn't a callout.
fn parse_callout(inner: &[&str], start: usize, notes: &mut Notes) -> Option<Vec<ParsedBlock>> {
    let (callout, title) = callout_header(inner.first()?)?;
    let (text, marks, titles) = inline(title, start + 1, notes);
    let mut block =
        ParsedBlock::with_marks(BlockKind::Callout(callout), text, marks).with_note_titles(titles);
    // Blank lines at its end part it from nothing.
    let end = inner
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .unwrap_or(0)
        + 1;
    let mut out = vec![];
    let mut k = 1;
    while k < end {
        let line_no = start + k + 1;
        let raw = inner[k].trim_end();
        if let Some((fence_ch, fence_len, info)) = parse_fence_open(raw.trim_start()) {
            k += 1;
            let mut code = vec![];
            while k < end {
                if is_fence_close(inner[k].trim(), fence_ch, fence_len) {
                    k += 1;
                    break;
                }
                code.push(clean_code_line(inner[k]));
                k += 1;
            }
            let lang = parse_code_lang(info);
            out.push(ParsedBlock::plain(BlockKind::Code(lang), code.join("\n")));
            notes.add(
                line_no,
                "code in a callout",
                "a code block after the callout",
            );
            continue;
        }
        let (text, mut marks, titles) = match parse_heading(raw.trim_start()) {
            Some((_, body)) => inline(body, line_no, notes),
            None => inline(raw, line_no, notes),
        };
        if parse_heading(raw.trim_start()).is_some() {
            marks.set(0..text.len() as u32, Mark::Bold, true);
        }
        join_line(&mut block, text, marks, titles);
        k += 1;
    }
    out.insert(0, block);
    Some(out)
}

/// Adds a line to `block` after a line break.
fn join_line(block: &mut ParsedBlock, text: String, marks: Marks, titles: Vec<Range<u32>>) {
    let at = block.text.len() as u32 + 1;
    let mut joined = Marks::plain(1);
    joined.append(marks);
    block.text.push('\n');
    block.text.push_str(&text);
    block.marks.append(joined);
    block
        .note_titles
        .extend(titles.into_iter().map(|r| r.start + at..r.end + at));
}

/// A GFM table's lines as one table block: the header row, the row of
/// dashes with each column's alignment, then the other rows. A header with
/// every cell empty is no header. Rows take as many cells as the header
/// has, and columns past `Table::MAX_COLS` join the last one.
fn parse_table(lines: &[&str], start: usize, notes: &mut Notes) -> ParsedBlock {
    let header = table_row(lines[0]);
    let dashes = table_row(lines.get(1).copied().unwrap_or(""));
    let cols = header.len().max(1);
    if cols > Table::MAX_COLS {
        notes.add(
            start + 1,
            "table",
            format!("a table of {} columns, the rest joined", Table::MAX_COLS),
        );
    }
    let mut table = Table::new(cols.min(Table::MAX_COLS), true);
    for (col, cell) in dashes.iter().enumerate().take(Table::MAX_COLS) {
        let align = match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => ColAlign::Center,
            (true, false) => ColAlign::Left,
            (false, true) => ColAlign::Right,
            (false, false) => ColAlign::None,
        };
        table = table.with_align(col, align);
    }
    let mut rows: Vec<(usize, Vec<String>)> = vec![];
    if header.iter().any(|cell| !cell.is_empty()) {
        rows.push((start, header));
    } else {
        table = table.with_header(false);
    }
    for (k, line) in lines.iter().enumerate().skip(2) {
        rows.push((start + k, table_row(line)));
    }
    let mut block =
        ParsedBlock::with_marks(BlockKind::Table(table), String::new(), Marks::default());
    for (n, (line, mut cells)) in rows.into_iter().enumerate() {
        cells.resize(cols, String::new());
        if cells.len() > Table::MAX_COLS {
            let rest = cells.split_off(Table::MAX_COLS - 1).join(" ");
            cells.push(rest);
        }
        for (col, cell) in cells.iter().enumerate() {
            let (text, marks, titles) = inline(cell, line + 1, notes);
            let sep = match (n, col) {
                (0, 0) => None,
                (_, 0) => Some('\n'),
                _ => Some('\t'),
            };
            join_part(
                &mut block,
                sep,
                text.replace(['\t', '\n'], " "),
                marks,
                titles,
            );
        }
    }
    block
}

/// The cells of a GFM table row: what is between its unescaped `|`s,
/// trimmed, with each `\|` a `|` again.
fn table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = match trimmed.strip_suffix('|') {
        Some(rest) if !rest.ends_with('\\') => rest,
        _ => trimmed,
    };
    let mut cells = vec![];
    let mut cell = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    cells.push(cell);
    cells
        .into_iter()
        .map(|cell| cell.trim().to_owned())
        .collect()
}

/// Adds a part to `block` after `sep`, or at its start for none.
fn join_part(
    block: &mut ParsedBlock,
    sep: Option<char>,
    text: String,
    marks: Marks,
    titles: Vec<Range<u32>>,
) {
    if let Some(sep) = sep {
        block.text.push(sep);
        block.marks.append(Marks::plain(1));
    }
    let at = block.text.len() as u32;
    block.text.push_str(&text);
    block.marks.append(marks);
    block
        .note_titles
        .extend(titles.into_iter().map(|r| r.start + at..r.end + at));
}

/// Whether line `i` starts a GFM table: a row with a `|`, then a
/// `---|---` delimiter row.
fn is_table_at(lines: &[&str], i: usize) -> bool {
    let Some(next) = lines.get(i + 1) else {
        return false;
    };
    lines[i].contains('|') && is_table_delimiter(next.trim())
}

fn is_table_delimiter(trimmed: &str) -> bool {
    if !trimmed.contains('|') && !trimmed.contains('-') {
        return false;
    }
    let inner = trimmed.trim_start_matches('|').trim_end_matches('|');
    let cells: Vec<&str> = inner.split('|').map(str::trim).collect();
    (trimmed.contains('|') || cells.len() > 1)
        && cells.iter().all(|cell| {
            let dashes = cell.trim_start_matches(':').trim_end_matches(':');
            !dashes.is_empty() && dashes.bytes().all(|b| b == b'-')
        })
}

/// `***`, `---`, `___`, spaces allowed between.
fn is_thematic_break(trimmed: &str) -> bool {
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    matches!(first, '-' | '*' | '_')
        && trimmed.chars().filter(|c| *c == first).count() >= 3
        && trimmed.chars().all(|c| c == first || c == ' ' || c == '\t')
}

/// A setext heading underline: `===` makes a heading 1, `---` a heading 2.
fn setext_level(trimmed: &str) -> Option<HeadingLevel> {
    if trimmed.len() >= 2 && trimmed.bytes().all(|b| b == b'=') {
        return Some(HeadingLevel::One);
    }
    if trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-') {
        return Some(HeadingLevel::Two);
    }
    None
}

/// `[^1]: ...` or `[name]: url` at the start of a line.
fn definition_kind(trimmed: &str) -> Option<&'static str> {
    let rest = trimmed.strip_prefix('[')?;
    let close = rest.find("]:")?;
    if close == 0 || rest[..close].contains(['[', ']']) {
        return None;
    }
    match rest.starts_with('^') {
        true => Some("footnote"),
        false => Some("link reference"),
    }
}

fn clean_code_line(line: &str) -> String {
    line.chars()
        .filter(|c| *c == '\t' || !c.is_control())
        .collect()
}

fn parse_fence_open(trimmed: &str) -> Option<(char, usize, &str)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.bytes().take_while(|&b| b == first as u8).count();
    if len < 3 {
        return None;
    }
    let rest = &trimmed[len..];
    // Backtick info strings cannot contain backticks (CommonMark).
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, len, rest))
}

fn is_fence_close(trimmed: &str, ch: char, min_len: usize) -> bool {
    let len = trimmed.bytes().take_while(|&b| b == ch as u8).count();
    len >= min_len && trimmed[len..].trim().is_empty()
}

fn parse_card_question_prefix(trimmed: &str) -> Option<&str> {
    if let Some(rest) = trimmed.strip_prefix("**Q:**") {
        return Some(rest.trim_start());
    }
    if let Some(rest) = trimmed.strip_prefix("?? ") {
        return Some(rest.trim_start());
    }
    if trimmed == "??" {
        return Some("");
    }
    None
}

fn parse_card_answer_prefix(trimmed: &str) -> Option<&str> {
    if let Some(rest) = trimmed.strip_prefix("**A:**") {
        return Some(rest.trim_start());
    }
    if let Some(rest) = trimmed.strip_prefix("A:") {
        return Some(rest.trim_start());
    }
    None
}

fn starts_new_block(trimmed: &str) -> bool {
    parse_fence_open(trimmed).is_some()
        || trimmed.starts_with('>')
        || is_thematic_break(trimmed)
        || parse_card_question_prefix(trimmed).is_some()
        || parse_heading(trimmed).is_some()
        || parse_checklist(trimmed).is_some()
        || parse_bullet(trimmed).is_some()
        || parse_numbered(trimmed).is_some()
}

fn starts_new_block_after_card(trimmed: &str) -> bool {
    parse_fence_open(trimmed).is_some()
        || parse_card_question_prefix(trimmed).is_some()
        || parse_heading(trimmed).is_some()
}

fn parse_heading(trimmed: &str) -> Option<(HeadingLevel, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    let body = if rest.is_empty() {
        ""
    } else {
        rest.strip_prefix(' ')?.trim()
    };
    let level = match hashes {
        1 => HeadingLevel::One,
        2 => HeadingLevel::Two,
        _ => HeadingLevel::Three,
    };
    Some((level, body))
}

fn parse_checklist(trimmed: &str) -> Option<(bool, &str)> {
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    if let Some(body) = rest.strip_prefix("[ ]") {
        if body.is_empty() || body.starts_with(' ') {
            return Some((false, body.trim_start()));
        }
    } else if let Some(body) = rest
        .strip_prefix("[x]")
        .or_else(|| rest.strip_prefix("[X]"))
        && (body.is_empty() || body.starts_with(' '))
    {
        return Some((true, body.trim_start()));
    }
    None
}

fn parse_bullet(trimmed: &str) -> Option<&str> {
    trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
        .map(str::trim_start)
}

fn parse_numbered(trimmed: &str) -> Option<&str> {
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &trimmed[digits..];
    rest.strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))
        .map(str::trim_start)
}

fn build_card_block(lines: &[String], first_line: usize, notes: &mut Notes) -> ParsedBlock {
    let mut full_text = String::new();
    let mut full_spans: Vec<MarkSpan> = Vec::new();
    let mut full_links: Vec<LinkSpan> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            full_text.push('\n');
        }
        let base = full_text.len() as u32;
        let (text, marks, _) = inline(line, first_line + idx, notes);
        full_text.push_str(&text);
        for span in marks.spans() {
            full_spans.push(MarkSpan {
                start: base + span.start,
                end: base + span.end,
                mark: span.mark,
            });
        }
        for link in marks.links() {
            full_links.push(LinkSpan {
                start: base + link.start,
                end: base + link.end,
                target: link.target.clone(),
            });
        }
    }
    // Trim trailing empty answer line if a card was written with only `**Q:** ...\n**A:**`
    // and empty answer (keep `\n` only if answer was present or non-empty).
    if lines.len() == 2 && lines[1].is_empty() {
        // Keep the question-only or empty-answer structure cleanly.
    }
    let marks = Marks::from_spans(&full_text, &full_spans)
        .and_then(|marks| marks.with_links(&full_text, full_links))
        .unwrap_or_else(|_| Marks::plain(full_text.len() as u32));
    ParsedBlock::with_marks(BlockKind::Card, full_text, marks)
}

/// Parses inline Markdown (`**bold**`, `__bold__`, `*italic*`, `_italic_`,
/// `` `code` ``, links, and backslash escapes) into plain text + Flumen
/// `Marks`. A link to a web page or a mail address keeps its text with a
/// link mark; any other becomes `text (url)`.
/// Newlines and control characters are stripped/replaced with spaces so the
/// result is always safe for single-line Flumen blocks.
pub fn parse_inline_markdown(input: &str) -> (String, Marks) {
    let (rewritten, _, urls) = rewrite_inline(&without_link_marks(input));
    let (text, marks, _) = parse_inline_raw(&rewritten, urls);
    (text, marks)
}

/// Where a link's text starts and ends in rewritten inline Markdown, for
/// `parse_inline_raw`: private-use characters, which no input keeps.
const LINK_OPEN: char = '\u{E000}';
const LINK_CLOSE: char = '\u{E001}';

/// `text` without the two characters that mark a link's text.
fn without_link_marks(text: &str) -> Cow<'_, str> {
    match text.contains([LINK_OPEN, LINK_CLOSE]) {
        true => Cow::Owned(text.replace([LINK_OPEN, LINK_CLOSE], "")),
        false => Cow::Borrowed(text),
    }
}

/// What [`rewrite_inline`] found that Flumen doesn't keep.
#[derive(Default)]
struct Found {
    links: bool,
    web_images: bool,
    images: bool,
    footnotes: bool,
    html: bool,
}

/// Inline Markdown with each web link's text between `LINK_OPEN` and
/// `LINK_CLOSE`, its address in the list returned, in order; every other
/// link and inline image written out as `text (url)`, its url escaped so
/// it stays literal; and a list of the other things Flumen keeps only as
/// text. Code spans are left alone.
fn rewrite_inline(raw: &str) -> (String, Found, Vec<Option<WebUrl>>) {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut found = Found::default();
    let mut urls = vec![];
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_punctuation() {
            out.push_str(&raw[i..i + 2]);
            i += 2;
            continue;
        }
        if b == b'`' {
            let ticks = bytes[i..].iter().take_while(|&&c| c == b'`').count();
            let end = match find_closing_ticks(&bytes[i + ticks..], ticks) {
                Some(close) => i + ticks + close + ticks,
                None => i + ticks,
            };
            out.push_str(&raw[i..end]);
            i = end;
            continue;
        }
        // `[[Title]]` stays its own text, every character literal, between
        // the link's marks with no address, so the parser notes where it is.
        if let Some(end) = note_title_end(raw, i) {
            out.push(LINK_OPEN);
            out.push_str(&escape_literal(&raw[i..end]));
            out.push(LINK_CLOSE);
            urls.push(None);
            i = end;
            continue;
        }
        let image = b == b'!' && bytes.get(i + 1) == Some(&b'[');
        if b == b'[' || image {
            let open = if image { i + 1 } else { i };
            if let Some((text, dest, end)) = link_at(raw, open) {
                let (text, inner, _) = rewrite_inline(text);
                // A link holds no link, so one inside keeps only its text.
                let text = without_link_marks(&text).into_owned();
                found.links |= inner.links;
                found.web_images |= inner.web_images;
                found.images |= inner.images;
                if !image && let Some(url) = WebUrl::parse(&unescape(dest)) {
                    // White space at the text's edges stays, outside the link.
                    let words = text.trim();
                    let before = &text[..text.len() - text.trim_start().len()];
                    let after = &text[text.trim_end().len()..];
                    match words.is_empty() {
                        true => {
                            out.push(LINK_OPEN);
                            out.push_str(&escape_literal(url.as_str()));
                        }
                        false => {
                            out.push_str(before);
                            out.push(LINK_OPEN);
                            out.push_str(words);
                        }
                    }
                    out.push(LINK_CLOSE);
                    if !words.is_empty() {
                        out.push_str(after);
                    }
                    urls.push(Some(url));
                    i = end;
                    continue;
                }
                match image {
                    true if is_web(dest) => found.web_images = true,
                    true => found.images = true,
                    false => found.links = true,
                }
                let url = escape_literal(dest);
                if text.trim().is_empty() || text.trim() == dest {
                    out.push_str(&url);
                } else {
                    out.push_str(text.trim());
                    out.push_str(" (");
                    out.push_str(&url);
                    out.push(')');
                }
                i = end;
                continue;
            }
            if b == b'[' && raw[i..].starts_with("[^") && raw[i..].contains(']') {
                found.footnotes = true;
            }
        }
        if b == b'<' {
            if let Some(end) = autolink_end(raw, i) {
                let dest = &raw[i + 1..end - 1];
                match WebUrl::parse(dest) {
                    Some(url) => {
                        out.push(LINK_OPEN);
                        out.push_str(&escape_literal(dest));
                        out.push(LINK_CLOSE);
                        urls.push(Some(url));
                    }
                    None => {
                        out.push_str(&escape_literal(dest));
                        found.links = true;
                    }
                }
                i = end;
                continue;
            }
            found.html |= is_html_tag(&raw[i..]);
        }
        let Some(ch) = raw[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, found, urls)
}

/// Where a `[[Title]]` or `[[Title|text]]` that starts at `at` ends: just
/// past its `]]`, with no bracket or line break inside, and not the text of
/// a `[...](url)`.
fn note_title_end(raw: &str, at: usize) -> Option<usize> {
    let rest = raw.get(at..)?.strip_prefix("[[")?;
    // The first `]]` that no backslash keeps; a `[` or `]` that none keeps
    // before it, or a line break, ends the search.
    let mut close = None;
    let mut chars = rest.char_indices().peekable();
    while let Some((ix, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            ']' if rest[ix..].starts_with("]]") => {
                close = Some(ix);
                break;
            }
            '[' | ']' | '\n' => return None,
            _ => {}
        }
    }
    let close = close?;
    let end = at + 2 + close + 2;
    if raw[end..].starts_with('(') {
        return None;
    }
    note_title_parts(&raw[at..end]).map(|_| end)
}

/// A link destination with its backslash escapes taken out, as CommonMark
/// reads one.
fn unescape(dest: &str) -> String {
    let mut out = String::with_capacity(dest.len());
    let mut chars = dest.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some(next)) if next.is_ascii_punctuation() => {
                out.push(*next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// A `[text](dest)` starting at the `[` at `open`: its text, its
/// destination without a title, and where it ends.
fn link_at(raw: &str, open: usize) -> Option<(&str, &str, usize)> {
    let bytes = raw.as_bytes();
    let mut depth = 0;
    let mut i = open;
    let close = loop {
        match bytes.get(i)? {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break i;
                }
            }
            _ => {}
        }
        i += 1;
    };
    if bytes.get(close + 1) != Some(&b'(') {
        return None;
    }
    let mut j = close + 2;
    while matches!(bytes.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    // A destination in `<` and `>` ends at its `>`, so brackets in it don't
    // count; then the link ends at the next `)`, past any title.
    if bytes.get(j) == Some(&b'<') {
        let mut k = j + 1;
        let close_angle = loop {
            match bytes.get(k)? {
                b'\\' => k += 1,
                b'>' => break k,
                b'<' | b'\n' => return None,
                _ => {}
            }
            k += 1;
        };
        let paren = close_angle + 1 + raw[close_angle + 1..].find(')')?;
        let dest = &raw[j + 1..close_angle];
        if dest.is_empty() {
            return None;
        }
        return Some((&raw[open + 1..close], dest, paren + 1));
    }
    let mut depth = 0;
    let paren = loop {
        match bytes.get(j)? {
            b'\\' => j += 1,
            b'(' => depth += 1,
            b')' if depth == 0 => break j,
            b')' => depth -= 1,
            _ => {}
        }
        j += 1;
    };
    let inner = raw[close + 2..paren].trim();
    let dest = match inner.strip_prefix('<') {
        Some(rest) => rest.split('>').next().unwrap_or(rest),
        None => inner.split_whitespace().next().unwrap_or(""),
    };
    if dest.is_empty() {
        return None;
    }
    Some((&raw[open + 1..close], dest, paren + 1))
}

/// `<scheme:...>` starting at `at`, ending just past its `>`.
fn autolink_end(raw: &str, at: usize) -> Option<usize> {
    let rest = &raw[at + 1..];
    let colon = rest.find(':')?;
    let scheme = &rest[..colon];
    let scheme_ok = scheme.len() >= 2
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    if !scheme_ok {
        return None;
    }
    let close = rest.find('>')?;
    let body = &rest[..close];
    (!body.contains([' ', '<'])).then_some(at + 1 + close + 1)
}

/// Whether `rest` starts with an HTML tag or comment: `<b>`, `</div>`,
/// `<br/>`, `<!-- -->`.
fn is_html_tag(rest: &str) -> bool {
    let body = &rest[1..];
    if body.starts_with("!--") {
        return true;
    }
    let name = body.strip_prefix('/').unwrap_or(body);
    let len = name
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    len > 0
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name[len..].starts_with([' ', '>', '/', '\t'])
        && name[len..].contains('>')
}

fn is_web(dest: &str) -> bool {
    let lower = dest.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
}

/// `text` with every character inline Markdown would read escaped.
fn escape_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '~') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// [`parse_inline_markdown`] after the link rewrite: each link's text
/// between `LINK_OPEN` and `LINK_CLOSE` takes the next of `urls`. A `==` or
/// `~~` that opened but found no close before the block's end, as when a
/// code span hid it, is read again as the text it is.
fn parse_inline_raw(input: &str, urls: Vec<Option<WebUrl>>) -> (String, Marks, Vec<Range<u32>>) {
    let mut literal = vec![];
    loop {
        match parse_inline_with(input, urls.clone(), &literal) {
            Ok(parsed) => return parsed,
            Err(unclosed) => literal.extend(unclosed),
        }
    }
}

/// A block's text read from inline Markdown, its marks, and the ranges of
/// its `[[Title]]`s.
type Inline = (String, Marks, Vec<Range<u32>>);

/// `parse_inline_raw`, with each `==` or `~~` at a byte of `literal` plain
/// text. Fails with where each `==` and `~~` left open began.
fn parse_inline_with(
    input: &str,
    urls: Vec<Option<WebUrl>>,
    literal: &[usize],
) -> Result<Inline, Vec<usize>> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut spans: Vec<MarkSpan> = Vec::new();
    let mut links: Vec<LinkSpan> = Vec::new();
    let mut titles: Vec<Range<u32>> = Vec::new();
    let mut urls = urls.into_iter();
    let mut link_start: Option<u32> = None;
    let mut active_bold: Option<(char, u32)> = None;
    let mut active_italic: Option<(char, u32)> = None;
    let mut active_highlight: Option<(u32, usize)> = None;
    let mut active_strike: Option<(u32, usize)> = None;
    let mut i = 0;

    while i < len {
        let b = bytes[i];

        if input[i..].starts_with(LINK_OPEN) {
            link_start = Some(out.len() as u32);
            i += LINK_OPEN.len_utf8();
            continue;
        }
        if input[i..].starts_with(LINK_CLOSE) {
            let end = out.len() as u32;
            match (link_start.take(), urls.next()) {
                (Some(start), Some(Some(url))) if start < end => links.push(LinkSpan {
                    start,
                    end,
                    target: LinkTarget::Web(url),
                }),
                (Some(start), Some(None)) if start < end => titles.push(start..end),
                _ => {}
            }
            i += LINK_CLOSE.len_utf8();
            continue;
        }

        // Backslash escape for ASCII punctuation.
        if b == b'\\' && i + 1 < len && bytes[i + 1].is_ascii_punctuation() {
            out.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }

        // Inline code span: N backticks matched by exact N backticks.
        if b == b'`' {
            let ticks = bytes[i..].iter().take_while(|&&c| c == b'`').count();
            // A code span never crosses a link's edge, so each link keeps
            // its own address.
            let edge = input[i + ticks..]
                .find([LINK_OPEN, LINK_CLOSE])
                .map_or(len, |at| i + ticks + at);
            if let Some(close_rel) = find_closing_ticks(&bytes[i + ticks..edge], ticks) {
                let raw = &input[i + ticks..i + ticks + close_rel];
                let content = if raw.len() >= 2
                    && raw.starts_with(' ')
                    && raw.ends_with(' ')
                    && raw.bytes().any(|c| c != b' ')
                {
                    &raw[1..raw.len() - 1]
                } else {
                    raw
                };
                let start = out.len() as u32;
                push_sanitized(&mut out, content);
                let end = out.len() as u32;
                if end > start {
                    spans.push(MarkSpan {
                        start,
                        end,
                        mark: Mark::Code,
                    });
                }
                i += ticks + close_rel + ticks;
                continue;
            }
            for _ in 0..ticks {
                out.push('`');
            }
            i += ticks;
            continue;
        }

        // Highlight (`==text==`) and strikethrough (`~~text~~`): a pair opens
        // before text that isn't white space when a pair closes it later,
        // and the next pair closes it.
        if (b == b'=' || b == b'~') && bytes.get(i + 1) == Some(&b) {
            let (mark, active) = match b {
                b'=' => (Mark::Highlight, &mut active_highlight),
                _ => (Mark::Strike, &mut active_strike),
            };
            if let Some((start, _)) = active.take() {
                let end = out.len() as u32;
                if end > start {
                    spans.push(MarkSpan { start, end, mark });
                }
                i += 2;
                continue;
            }
            let opens = !literal.contains(&i)
                && input[i + 2..]
                    .chars()
                    .next()
                    .is_some_and(|c| !c.is_whitespace() && c as u32 != b as u32)
                && has_closing_delim(&input[i + 2..], b as char, 2);
            if opens {
                *active = Some((out.len() as u32, i));
                i += 2;
                continue;
            }
            out.push(b as char);
            out.push(b as char);
            i += 2;
            continue;
        }

        // Emphasis delimiters (`*` or `_`).
        if b == b'*' || b == b'_' {
            let ch = b as char;
            // Underscores inside words (like `foo_bar_baz`) are literal.
            let prev_alnum = i > 0
                && input[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric);
            let run = bytes[i..].iter().take_while(|&&c| c == b).count();
            let next_alnum = i + run < len
                && input[i + run..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric);
            if ch == '_' && prev_alnum && next_alnum {
                for _ in 0..run {
                    out.push('_');
                }
                i += run;
                continue;
            }

            let mut rem = run;
            // Handle triple (`***`) or double (`**`) + single (`*`) greedily.
            while rem >= 2 {
                if let Some((open_ch, start)) = active_bold
                    && open_ch == ch
                {
                    let end = out.len() as u32;
                    if end > start {
                        spans.push(MarkSpan {
                            start,
                            end,
                            mark: Mark::Bold,
                        });
                    }
                    active_bold = None;
                    rem -= 2;
                    continue;
                }
                if active_bold.is_none() && has_closing_delim(&input[i + run - rem + 2..], ch, 2) {
                    active_bold = Some((ch, out.len() as u32));
                    rem -= 2;
                    continue;
                }
                break;
            }
            if rem == 1 {
                if let Some((open_ch, start)) = active_italic
                    && open_ch == ch
                {
                    let end = out.len() as u32;
                    if end > start {
                        spans.push(MarkSpan {
                            start,
                            end,
                            mark: Mark::Italic,
                        });
                    }
                    active_italic = None;
                    rem = 0;
                } else if active_italic.is_none() && has_closing_delim(&input[i + run..], ch, 1) {
                    active_italic = Some((ch, out.len() as u32));
                    rem = 0;
                }
            }
            for _ in 0..rem {
                out.push(ch);
            }
            i += run;
            continue;
        }

        // Ordinary character.
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        if ch == '\n' || ch == '\r' || ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
        i += ch.len_utf8();
    }

    let unclosed: Vec<usize> = [active_highlight, active_strike]
        .into_iter()
        .flatten()
        .map(|(_, at)| at)
        .collect();
    if !unclosed.is_empty() {
        return Err(unclosed);
    }
    let marks = Marks::from_spans(&out, &spans).unwrap_or_else(|_| Marks::plain(out.len() as u32));
    let marks = marks.clone().with_links(&out, links).unwrap_or(marks);
    Ok((out, marks, titles))
}

fn push_sanitized(out: &mut String, text: &str) {
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' || ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
}

fn find_closing_ticks(haystack: &[u8], ticks: usize) -> Option<usize> {
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i] == b'`' {
            let run = haystack[i..].iter().take_while(|&&c| c == b'`').count();
            if run == ticks {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// Checks whether a matching closing delimiter of length `need` appears later
/// in `rest` (skipping backslash escapes and inline code spans).
fn has_closing_delim(rest: &str, ch: char, need: usize) -> bool {
    let bytes = rest.as_bytes();
    let needle = ch as u8;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if b == b'`' {
            let ticks = bytes[i..].iter().take_while(|&&c| c == b'`').count();
            if let Some(close_rel) = find_closing_ticks(&bytes[i + ticks..], ticks) {
                i += ticks + close_rel + ticks;
                continue;
            }
            i += ticks;
            continue;
        }
        if b == needle {
            let run = bytes[i..].iter().take_while(|&&c| c == needle).count();
            // Underscore inside a word cannot close emphasis.
            if ch == '_' {
                let next_alnum = i + run < bytes.len()
                    && rest[i + run..]
                        .chars()
                        .next()
                        .is_some_and(char::is_alphanumeric);
                if next_alnum {
                    i += run;
                    continue;
                }
            }
            if run >= need {
                return true;
            }
            i += run;
            continue;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CalloutLook;
    use crate::Document;
    use crate::export::markdown;
    use crate::id::{BlockId, SpaceId};
    use crate::order::OrderKey;

    #[test]
    fn parses_headings_lists_checklists_code_paragraphs_and_cards() {
        let md = "\
# Heading One
## Heading Two
### Heading Three
#### Heading Four clamps to Three

A plain paragraph with **bold**, *italic*, and `code`.

- First bullet
- Second **bold** bullet

1. First numbered
2. Second numbered

- [ ] Open item
- [x] Done item

```rs
fn main() {
    println!(\"hi\");
}
```

**Q:** What is {{c1::Rust}}?
**A:** A **systems** language.
Second answer line.
";
        let blocks = parse_markdown(md);
        assert_eq!(blocks.len(), 13);
        assert_eq!(blocks[0].kind, BlockKind::Heading(HeadingLevel::One));
        assert_eq!(blocks[0].text, "Heading One");
        assert_eq!(blocks[1].kind, BlockKind::Heading(HeadingLevel::Two));
        assert_eq!(blocks[2].kind, BlockKind::Heading(HeadingLevel::Three));
        assert_eq!(blocks[3].kind, BlockKind::Heading(HeadingLevel::Three));
        assert_eq!(blocks[3].text, "Heading Four clamps to Three");

        assert_eq!(blocks[4].kind, BlockKind::Paragraph);
        assert_eq!(
            blocks[4].text,
            "A plain paragraph with bold, italic, and code."
        );
        let spans = blocks[4].marks.spans();
        assert!(spans.contains(&MarkSpan {
            start: 23,
            end: 27,
            mark: Mark::Bold,
        }));
        assert!(spans.contains(&MarkSpan {
            start: 29,
            end: 35,
            mark: Mark::Italic,
        }));
        assert!(spans.contains(&MarkSpan {
            start: 41,
            end: 45,
            mark: Mark::Code,
        }));

        assert_eq!(blocks[5].kind, BlockKind::Bulleted);
        assert_eq!(blocks[6].kind, BlockKind::Bulleted);
        assert_eq!(blocks[6].text, "Second bold bullet");

        assert_eq!(blocks[7].kind, BlockKind::Numbered);
        assert_eq!(blocks[8].kind, BlockKind::Numbered);

        assert_eq!(blocks[9].kind, BlockKind::Check { done: false });
        assert_eq!(blocks[10].kind, BlockKind::Check { done: true });

        assert_eq!(blocks[11].kind, BlockKind::Code(CodeLang::Rust));
        assert_eq!(blocks[11].text, "fn main() {\n    println!(\"hi\");\n}");

        assert_eq!(blocks[12].kind, BlockKind::Card);
        assert_eq!(
            blocks[12].text,
            "What is {{c1::Rust}}?\nA systems language.\nSecond answer line."
        );
        assert!(blocks[12].marks.spans().contains(&MarkSpan {
            start: 24,
            end: 31,
            mark: Mark::Bold,
        }));
    }

    #[test]
    fn parses_shorthand_flashcards_and_snake_case_identifiers() {
        let md = "Use snake_case_ident in _italic_ text.\n\n?? Capital of France?\nParis";
        let blocks = parse_markdown(md);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "Use snake_case_ident in italic text.");
        assert_eq!(
            blocks[0].marks.spans(),
            vec![MarkSpan {
                start: 24,
                end: 30,
                mark: Mark::Italic,
            }]
        );
        assert_eq!(blocks[1].kind, BlockKind::Card);
        assert_eq!(blocks[1].text, "Capital of France?\nParis");
    }

    #[test]
    fn round_trips_flumen_markdown_export() {
        let space = SpaceId::from_bytes(&[9; 16]).unwrap();
        let make = |n: u8, kind: BlockKind, text: &str, spans: &[MarkSpan]| {
            crate::Block::from_stored(
                BlockId::from_bytes(&[n; 16]).unwrap(),
                space,
                None,
                OrderKey::from_bytes(vec![n]).unwrap(),
                kind,
                text.to_owned(),
                Marks::from_spans(text, spans).unwrap(),
                None,
            )
            .unwrap()
        };
        let doc = Document::pages(
            space,
            vec![
                make(1, BlockKind::Heading(HeadingLevel::One), "Title", &[]),
                make(
                    2,
                    BlockKind::Paragraph,
                    "hello brave world",
                    &[
                        MarkSpan {
                            start: 0,
                            end: 17,
                            mark: Mark::Bold,
                        },
                        MarkSpan {
                            start: 6,
                            end: 11,
                            mark: Mark::Italic,
                        },
                    ],
                ),
                make(3, BlockKind::Check { done: true }, "Ship M24", &[]),
                make(4, BlockKind::Code(CodeLang::Python), "x = 1\ny = 2", &[]),
                make(5, BlockKind::Card, "Q1?\nA1", &[]),
            ],
            vec![],
        )
        .unwrap();

        let (exported, _) = markdown(&doc, "Test", vec![], |_| "png");
        let parsed = parse_markdown(&exported);
        assert_eq!(parsed.len(), 5);
        assert_eq!(parsed[0].kind, BlockKind::Heading(HeadingLevel::One));
        assert_eq!(parsed[0].text, "Title");
        assert_eq!(parsed[1].text, "hello brave world");
        assert_eq!(parsed[1].marks, doc.get(1).unwrap().marks().clone());
        assert_eq!(parsed[2].kind, BlockKind::Check { done: true });
        assert_eq!(parsed[3].kind, BlockKind::Code(CodeLang::Python));
        assert_eq!(parsed[3].text, "x = 1\ny = 2");
        assert_eq!(parsed[4].kind, BlockKind::Card);
        assert_eq!(parsed[4].text, "Q1?\nA1");
    }

    fn constructs(notes: &[ImportNote]) -> Vec<(usize, &'static str)> {
        notes.iter().map(|n| (n.line, n.construct)).collect()
    }

    #[test]
    fn supported_markdown_gives_no_notes() {
        let md = "# T\n\nPara **b** *i* `c` a_b.\n\n- a\n- [x] b\n1. c\n\n```rust\nlet x = [1](2);\n| a | b |\n|---|---|\n```\n\n?? Q\nA";
        let (blocks, notes) = parse_markdown_report(md);
        assert_eq!(blocks.len(), 7);
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_table_comes_in_as_a_table_with_its_alignments() {
        let md =
            "Intro\n| Name | Age |\n|:-----|----:|\n| Ann  | 30  |\n| `a\\|b` | [[Bo]] |\n\nAfter";
        let (blocks, notes) = parse_markdown_report(md);
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        assert_eq!(blocks[0].text, "Intro");
        let table = blocks[1].kind.table().expect("a table");
        assert_eq!(
            (table.cols(), table.header, table.align_key()),
            (2, true, "lr".to_owned())
        );
        assert_eq!(blocks[1].text, "Name\tAge\nAnn\t30\na|b\t[[Bo]]");
        assert_eq!(blocks[1].note_titles, vec![20..26], "a link in a cell");
        assert!(notes.is_empty(), "{notes:?}");
        let wide = format!("|{}|\n|{}|", "a|".repeat(13), "-|".repeat(13));
        let (blocks, notes) = parse_markdown_report(&wide);
        assert_eq!(
            blocks[0].kind.table().map(|t| t.cols()),
            Some(Table::MAX_COLS)
        );
        assert_eq!(constructs(&notes), vec![(1, "table")]);
    }

    #[test]
    fn a_quote_keeps_its_lines_and_puts_a_list_out_of_it() {
        let md = "> **Note:** first\n> second\n>\n> - item [x](https://x.test)\n\nAfter";
        let (blocks, notes) = parse_markdown_report(md);
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        assert_eq!(blocks[0].kind, BlockKind::Quote);
        assert_eq!(blocks[0].text, "Note: first second");
        assert_eq!(blocks[1].kind, BlockKind::Bulleted);
        assert_eq!(blocks[1].text, "item x");
        assert_eq!(blocks[1].marks.links().len(), 1);
        assert_eq!(blocks[2].kind, BlockKind::Paragraph);
        assert_eq!(
            constructs(&notes),
            vec![(1, "blockquote"), (1, "lines joined")]
        );
        let (blocks, notes) = parse_markdown_report("> one\n\n> two\n>> three");
        let kinds: Vec<BlockKind> = blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, vec![BlockKind::Quote, BlockKind::Quote]);
        assert_eq!(blocks[1].text, "two three");
        assert_eq!(
            constructs(&notes),
            vec![(3, "nested quote"), (3, "lines joined")]
        );
    }

    fn link_texts(block: &ParsedBlock) -> Vec<(&str, &str)> {
        block
            .marks
            .links()
            .iter()
            .map(|link| {
                (
                    &block.text[link.start as usize..link.end as usize],
                    link.target.web().unwrap().as_str(),
                )
            })
            .collect()
    }

    #[test]
    fn web_links_keep_their_text_and_others_become_text_and_url() {
        let md = "See [the docs](https://x.test/a_b_c \"Title\"), <https://y.test>, and [https://z.test](https://z.test).\n\n`[not](a link)`\n\n[a file](file:///C:/x) and <ftp://f.test>";
        let (blocks, notes) = parse_markdown_report(md);
        assert_eq!(
            blocks[0].text,
            "See the docs, https://y.test, and https://z.test."
        );
        assert_eq!(
            link_texts(&blocks[0]),
            vec![
                ("the docs", "https://x.test/a_b_c"),
                ("https://y.test", "https://y.test"),
                ("https://z.test", "https://z.test"),
            ]
        );
        assert!(blocks[0].marks.spans().is_empty());
        assert_eq!(blocks[1].text, "[not](a link)");
        assert!(blocks[1].marks.links().is_empty(), "code holds no link");
        assert_eq!(blocks[2].text, "a file (file:///C:/x) and ftp://f.test");
        assert!(blocks[2].marks.links().is_empty());
        assert_eq!(constructs(&notes), vec![(5, "link")]);
        let (text, marks) = parse_inline_markdown("[**bold** link](mailto:me@x.test)");
        assert_eq!(text, "bold link");
        assert_eq!(marks.links()[0].range(), 0..9);
        assert_eq!(
            marks.spans(),
            vec![MarkSpan {
                start: 0,
                end: 4,
                mark: Mark::Bold,
            }]
        );
        let (text, _) = parse_inline_markdown("[x](u)");
        assert_eq!(text, "x (u)");
        let (text, marks) = parse_inline_markdown("a\u{E000}b\u{E001}c [d](https://d.test)");
        assert_eq!(text, "abc d", "stray link marks in the input are dropped");
        assert_eq!(marks.links()[0].range(), 4..5);
    }

    #[test]
    fn nested_items_sit_a_level_in_up_to_four_levels() {
        let md = "- a\n  - b\n\n    - c\n- d\n  continued\n1. e\n\t1. f\n- g\n  - h\n    - i\n      - j\n        - k";
        let (blocks, notes) = parse_markdown_report(md);
        let items: Vec<(&str, u8)> = blocks.iter().map(|b| (b.text.as_str(), b.depth)).collect();
        assert_eq!(
            items,
            vec![
                ("a", 0),
                ("b", 1),
                ("c", 2),
                ("d continued", 0),
                ("e", 0),
                ("f", 1),
                ("g", 0),
                ("h", 1),
                ("i", 2),
                ("j", 3),
                ("k", 3),
            ]
        );
        assert_eq!(blocks[5].kind, BlockKind::Numbered);
        assert_eq!(constructs(&notes), vec![(13, "deep list")]);
    }

    #[test]
    fn a_three_level_list_a_link_and_a_quote_come_back_from_an_export() {
        let space = SpaceId::from_bytes(&[9; 16]).unwrap();
        let make = |n: u8, kind: BlockKind, text: &str, depth: u8| {
            crate::Block::from_stored(
                BlockId::from_bytes(&[n; 16]).unwrap(),
                space,
                None,
                OrderKey::from_bytes(vec![n]).unwrap(),
                kind,
                text.to_owned(),
                Marks::plain(text.len() as u32),
                None,
            )
            .unwrap()
            .with_depth(depth)
        };
        let url = |u: &str| LinkTarget::Web(WebUrl::parse(u).unwrap());
        let mut linked = make(9, BlockKind::Paragraph, "Read the guide (v2) now", 0);
        let mut marks = linked.marks().clone();
        marks.set_link(5..19, Some(url("https://x.test/a_(b)")));
        marks.set(9..14, Mark::Bold, true);
        linked = crate::Block::from_stored(
            linked.id(),
            space,
            None,
            linked.order().clone(),
            linked.kind(),
            linked.text().to_owned(),
            marks,
            None,
        )
        .unwrap();
        let blocks = vec![
            make(1, BlockKind::Numbered, "Plan", 0),
            make(2, BlockKind::Bulleted, "Draft", 1),
            make(3, BlockKind::Check { done: true }, "Outline", 2),
            make(4, BlockKind::Numbered, "Sources", 2),
            make(5, BlockKind::Numbered, "Notes", 2),
            make(6, BlockKind::Bulleted, "Review", 1),
            make(7, BlockKind::Numbered, "Ship", 0),
            make(8, BlockKind::Quote, "Less is more.", 0),
            linked,
            make(10, BlockKind::Quote, "# not a heading", 0),
        ];
        let doc = Document::pages(space, blocks, vec![]).unwrap();
        let (exported, _) = markdown(&doc, "Test", vec![], |_| "png");
        assert_eq!(
            exported,
            "1. Plan\n   - Draft\n     - [x] Outline\n     1. Sources\n     2. Notes\n   - Review\n2. Ship\n\n> Less is more.\n\nRead [the **guide** (v2)](<https://x.test/a_(b)>) now\n\n> \\# not a heading\n"
        );
        let (parsed, notes) = parse_markdown_report(&exported);
        assert!(notes.is_empty(), "{notes:?}");
        let back: Vec<(BlockKind, &str, u8, &Marks)> = parsed
            .iter()
            .map(|b| (b.kind, b.text.as_str(), b.depth, &b.marks))
            .collect();
        let wanted: Vec<(BlockKind, &str, u8, &Marks)> = doc
            .iter()
            .map(|(b, _)| (b.kind(), b.text(), b.depth(), b.marks()))
            .collect();
        assert_eq!(back, wanted);
    }

    #[test]
    fn link_edges_brackets_and_code_spans_keep_text_and_addresses() {
        // White space at a link's edges stays, outside the link.
        let (text, marks) =
            parse_inline_markdown("see [foo ](https://x.test)bar and[  baz](https://y.test)");
        assert_eq!(text, "see foo bar and  baz");
        let links: Vec<_> = marks
            .links()
            .iter()
            .map(|l| (l.range(), l.target.web().unwrap().as_str()))
            .collect();
        assert_eq!(
            links,
            vec![(4..7, "https://x.test"), (17..20, "https://y.test")]
        );

        // A backtick in a link's text pairs with nothing past the link.
        let (text, marks) =
            parse_inline_markdown("[a `b](https://one.test) and `c` [d](https://two.test)");
        assert_eq!(text, "a `b and c d");
        let links: Vec<_> = marks
            .links()
            .iter()
            .map(|l| (l.range(), l.target.web().unwrap().as_str()))
            .collect();
        assert_eq!(
            links,
            vec![(0..4, "https://one.test"), (11..12, "https://two.test")]
        );

        // Brackets inside `<` and `>` don't end the address.
        for url in ["https://x.test/a(b", "https://x.test/a)b"] {
            let md = format!("see [here](<{url}>) now (note) ok");
            let (text, marks) = parse_inline_markdown(&md);
            assert_eq!(text, "see here now (note) ok", "{url}");
            assert_eq!(marks.links()[0].target.web().unwrap().as_str(), url);
            assert_eq!(marks.links()[0].range(), 4..8);
        }
    }

    #[test]
    fn a_link_with_spaces_at_its_edges_and_a_deep_line_with_no_parent_export_as_markdown_reads_them()
     {
        let space = SpaceId::from_bytes(&[9; 16]).unwrap();
        let block = |n: u8, kind: BlockKind, text: &str, marks: Marks, depth: u8| {
            crate::Block::from_stored(
                BlockId::from_bytes(&[n; 16]).unwrap(),
                space,
                None,
                OrderKey::from_bytes(vec![n]).unwrap(),
                kind,
                text.to_owned(),
                marks,
                None,
            )
            .unwrap()
            .with_depth(depth)
        };
        let mut marks = Marks::plain(11);
        marks.set_link(
            4..8,
            Some(LinkTarget::Web(WebUrl::parse("https://x.test").unwrap())),
        );
        let mut blank = Marks::plain(1);
        blank.set_link(
            0..1,
            Some(LinkTarget::Web(WebUrl::parse("https://y.test").unwrap())),
        );
        let doc = Document::pages(
            space,
            vec![
                block(1, BlockKind::Paragraph, "see foo bar", marks, 0),
                block(2, BlockKind::Paragraph, " ", blank, 0),
                block(3, BlockKind::Bulleted, "deep", Marks::plain(4), 2),
                block(4, BlockKind::Bulleted, "a", Marks::plain(1), 0),
                block(5, BlockKind::Bulleted, "three in", Marks::plain(8), 3),
            ],
            vec![],
        )
        .unwrap();
        let (exported, _) = markdown(&doc, "Test", vec![], |_| "png");
        assert!(
            exported.starts_with("see [foo](https://x.test) bar\n"),
            "{exported}"
        );
        assert!(
            !exported.contains("https://y.test"),
            "a link of only a space is text"
        );
        assert!(
            exported.ends_with("- deep\n- a\n  - three in\n"),
            "{exported}"
        );
    }

    #[test]
    fn joined_lines_get_one_note_for_every_paragraph() {
        let md = "One\ntwo\n\nAlone\n\nThree\nfour\nfive";
        let (blocks, notes) = parse_markdown_report(md);
        let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, vec!["One two", "Alone", "Three four five"]);
        assert_eq!(constructs(&notes), vec![(1, "lines joined")]);
        assert!(
            notes[0]
                .became
                .starts_with("one paragraph each (2 paragraphs from here on, 5 lines)"),
            "{}",
            notes[0].became
        );
        // A canvas box keeps each line, so it has nothing to note.
        let (_, none) = parse_markdown_report("Single line");
        assert!(none.is_empty());
    }

    #[test]
    fn callouts_come_in_with_their_type_and_fold_and_go_out_as_they_came() {
        let md = "> [!success]- Shipped **today**\n> First line\n> - a list line\n> ## Sub\n>\n> Last\n\n> [!NOTE]\n> Plain\n\n> [!faq]+ Why?\n\n> plain quote";
        let (blocks, notes) = parse_markdown_report(md);
        assert!(notes.is_empty(), "{notes:?}");
        let callout = blocks[0].kind.callout().unwrap();
        assert_eq!(
            (callout.look, callout.folded, callout.type_name()),
            (CalloutLook::Tip, true, "success")
        );
        assert_eq!(
            blocks[0].text,
            "Shipped today\nFirst line\n- a list line\nSub\n\nLast"
        );
        assert!(blocks[0].marks.covers(8..13, Mark::Bold));
        assert!(
            blocks[0].marks.covers(39..42, Mark::Bold),
            "a heading is a bold line"
        );
        let plain = blocks[1].kind.callout().unwrap();
        assert_eq!(
            (plain.type_name(), plain.folded, blocks[1].text.as_str()),
            ("NOTE", false, "\nPlain")
        );
        let open = blocks[2].kind.callout().unwrap();
        assert_eq!(
            (open.look, open.folded, blocks[2].text.as_str()),
            (CalloutLook::Question, false, "Why?")
        );
        assert_eq!(blocks[3].kind, BlockKind::Quote);

        let space = SpaceId::from_bytes(&[9; 16]).unwrap();
        let doc = Document::pages(
            space,
            blocks
                .iter()
                .enumerate()
                .map(|(n, b)| {
                    crate::Block::from_stored(
                        BlockId::from_bytes(&[n as u8 + 1; 16]).unwrap(),
                        space,
                        None,
                        OrderKey::from_bytes(vec![n as u8 + 1]).unwrap(),
                        b.kind,
                        b.text.clone(),
                        b.marks.clone(),
                        None,
                    )
                    .unwrap()
                })
                .collect(),
            vec![],
        )
        .unwrap();
        let (exported, _) = markdown(&doc, "Test", vec![], |_| "png");
        assert_eq!(
            exported,
            "> [!success]- Shipped **today**\n> First line\n> \\- a list line\n> **Sub**\n>\n> Last\n\n> [!NOTE]\n> Plain\n\n> [!faq] Why?\n\n> plain quote\n"
        );
        let back = parse_markdown(&exported);
        assert_eq!(back[0].text, blocks[0].text);
        assert_eq!(back[0].kind, blocks[0].kind);
        assert_eq!(back[1].kind, blocks[1].kind);
    }

    /// A page of `blocks`, as stored, for an export.
    fn page_of(blocks: &[(BlockKind, &str)]) -> Document {
        let space = SpaceId::from_bytes(&[9; 16]).unwrap();
        let stored = blocks
            .iter()
            .enumerate()
            .map(|(n, (kind, text))| {
                crate::Block::from_stored(
                    BlockId::from_bytes(&[n as u8 + 1; 16]).unwrap(),
                    space,
                    None,
                    OrderKey::from_bytes(vec![n as u8 + 1]).unwrap(),
                    *kind,
                    (*text).to_owned(),
                    Marks::plain(text.len() as u32),
                    None,
                )
                .unwrap()
            })
            .collect();
        Document::pages(space, stored, vec![]).unwrap()
    }

    #[test]
    fn block_syntax_in_a_callout_body_and_a_callout_word_in_a_quote_read_back_as_text() {
        let note = BlockKind::Callout(crate::Callout::new(CalloutLook::Note));
        let body = "Title\n# not a heading\n```\n- not a list\n1. not a number\n> not a quote";
        let doc = page_of(&[
            (note, body),
            (BlockKind::Quote, "[!note] not a callout"),
            (BlockKind::Paragraph, "after"),
        ]);
        let (exported, _) = markdown(&doc, "Test", vec![], |_| "png");
        let back = parse_markdown(&exported);
        let got: Vec<(BlockKind, &str)> = back.iter().map(|b| (b.kind, b.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (note, body),
                (BlockKind::Quote, "[!note] not a callout"),
                (BlockKind::Paragraph, "after"),
            ],
            "{exported}"
        );
    }

    #[test]
    fn code_in_a_callout_comes_out_after_it_and_the_cards_it_reads_as_are_counted() {
        let md = "> [!question]- Two plus two?\n> Four\n> ```\n> x = 1\n> ```\n\nCapital of France\n\n> [!info]- Answer\n> Paris";
        let (blocks, notes) = parse_markdown_report(md);
        assert_eq!(blocks[0].text, "Two plus two?\nFour");
        assert_eq!(blocks[1].kind, BlockKind::Code(CodeLang::Plain));
        assert_eq!(blocks[1].text, "x = 1");
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].line, 3);
        assert_eq!(
            crate::parsed_callout_cards(&blocks),
            2,
            "nothing changes yet"
        );
        assert!(blocks[3].kind.is_callout());
    }

    #[test]
    fn a_title_heading_the_page_leaves_out_still_exports_and_reads_back_byte_for_byte() {
        let md = "# Rust Ownership\n\nWhat moves?\n";
        let blocks = parse_markdown(md);
        let doc = page_of(
            &blocks
                .iter()
                .map(|block| (block.kind, block.text.as_str()))
                .collect::<Vec<_>>(),
        );
        let heading = doc.title_heading("Rust Ownership");
        assert_eq!(
            heading,
            doc.get(0).map(|block| block.id()),
            "the page hides it"
        );
        let (exported, _) = markdown(&doc, "Rust Ownership", vec![], |_| "png");
        assert_eq!(exported, md, "the file keeps it");
        let back: Vec<(BlockKind, String)> = parse_markdown(&exported)
            .into_iter()
            .map(|block| (block.kind, block.text))
            .collect();
        let first: Vec<(BlockKind, String)> = blocks
            .into_iter()
            .map(|block| (block.kind, block.text))
            .collect();
        assert_eq!(back, first);
    }

    #[test]
    fn a_question_with_code_before_its_answer_counts_as_a_card() {
        let md = "## Card 2\n\nDoes this compile?\n\n```rust\nlet x = 42;\n```\n\n> [!success]- Answer\n> Yes.\n\n---";
        let blocks = parse_markdown(md);
        assert_eq!(crate::parsed_callout_cards(&blocks), 1);
    }

    #[test]
    fn rules_come_in_as_dividers_and_go_out_after_a_blank_line() {
        let md = "One\n\n---\n\n***\n\n___\nTwo\n---";
        let kinds: Vec<BlockKind> = parse_markdown(md).iter().map(|b| b.kind).collect();
        assert_eq!(
            kinds,
            vec![
                BlockKind::Paragraph,
                BlockKind::Divider,
                BlockKind::Divider,
                BlockKind::Divider,
                BlockKind::Heading(HeadingLevel::Two),
            ],
            "`---` right under a line makes that line a heading"
        );
        let space = SpaceId::from_bytes(&[9; 16]).unwrap();
        let block = |n: u8, kind: BlockKind, text: &str| {
            crate::Block::from_stored(
                BlockId::from_bytes(&[n; 16]).unwrap(),
                space,
                None,
                OrderKey::from_bytes(vec![n]).unwrap(),
                kind,
                text.to_owned(),
                Marks::plain(text.len() as u32),
                None,
            )
            .unwrap()
        };
        let doc = Document::pages(
            space,
            vec![
                block(1, BlockKind::Paragraph, "One"),
                block(2, BlockKind::Divider, ""),
                block(3, BlockKind::Paragraph, "Two"),
            ],
            vec![],
        )
        .unwrap();
        let (exported, _) = markdown(&doc, "Test", vec![], |_| "png");
        assert_eq!(exported, "One\n\n---\n\nTwo\n");
        let back: Vec<BlockKind> = parse_markdown(&exported).iter().map(|b| b.kind).collect();
        assert_eq!(
            back,
            vec![
                BlockKind::Paragraph,
                BlockKind::Divider,
                BlockKind::Paragraph
            ]
        );
    }

    #[test]
    fn other_constructs_stay_text_with_a_note() {
        let md = "---\ntitle: x\n---\n\nA<br>b ~~gone~~ [^1]\n\n***\n\n#### Deep\n\n[^1]: The note.\n\n![web](https://x.test/a.png)";
        let (blocks, notes) = parse_markdown_report(md);
        assert_eq!(blocks[0].kind, BlockKind::Code(CodeLang::Plain));
        assert_eq!(blocks[0].text, "title: x");
        assert_eq!(blocks[1].text, "A<br>b gone [^1]");
        assert!(blocks[1].marks.covers(7..11, Mark::Strike));
        assert_eq!(
            (blocks[2].kind, blocks[2].text.as_str()),
            (BlockKind::Divider, "")
        );
        assert_eq!(blocks[3].kind, BlockKind::Heading(HeadingLevel::Three));
        assert_eq!(blocks[5].text, "web (https://x.test/a.png)");
        assert_eq!(
            constructs(&notes),
            vec![
                (1, "front matter"),
                (5, "footnote"),
                (5, "html"),
                (9, "heading level 4-6"),
                (11, "footnote"),
                (13, "web image"),
            ]
        );
    }

    #[test]
    fn an_unclosed_highlight_or_strike_keeps_its_delimiter() {
        // A code span that a link's edge splits hides the `==` the opener
        // counted on, so the opener stays text.
        for (md, text) in [
            ("==a [`l](https://x.test) `b==` c", "==a `l b== c"),
            ("~~a [`l](https://x.test) `b~~` c", "~~a `l b~~ c"),
            ("x ==y", "x ==y"),
            ("x ~~y", "x ~~y"),
        ] {
            let blocks = parse_markdown(md);
            assert_eq!(blocks[0].text, text, "{md:?}");
            let len = text.len() as u32;
            assert!(!blocks[0].marks.covers(0..len, Mark::Highlight), "{md:?}");
            assert!(!blocks[0].marks.covers(0..len, Mark::Strike), "{md:?}");
        }
        // A pair still marks its text, even with one left open after it.
        let blocks = parse_markdown("==a== and ==b [`l](https://x.test) `c==`");
        assert!(
            blocks[0].text.starts_with("a and ==b"),
            "{:?}",
            blocks[0].text
        );
        assert!(blocks[0].marks.covers(0..1, Mark::Highlight));
    }

    #[test]
    fn front_matter_with_prose_between_its_rules_is_text() {
        let blocks = parse_markdown("---\n\nIntro\n\n---\n\nBody");
        assert!(blocks.iter().any(|b| b.text == "Intro"), "{blocks:?}");
        let blocks = parse_markdown("---\nIntro line\n---\nBody");
        assert!(blocks.iter().all(|b| !b.kind.is_code()), "{blocks:?}");
        let blocks = parse_markdown("---\ntitle: x\n---\nBody");
        assert_eq!(blocks[0].kind, BlockKind::Code(CodeLang::Plain));
    }

    #[test]
    fn line_numbers_count_the_lines_a_fence_spans() {
        let md = "```\none\ntwo\nthree\n```\n> quoted\n\n```python\nx\n```\n> > deep";
        let (_, notes) = parse_markdown_report(md);
        assert_eq!(constructs(&notes), vec![(11, "nested quote")]);
    }

    #[test]
    fn a_code_language_flumen_lacks_is_noted() {
        let md = "```yaml\na: 1\n```\n\n```text\nx\n```\n\n```rs\nfn f() {}\n```\n\n```rust\nfn g() {}\n```";
        let (blocks, notes) = parse_markdown_report(md);
        assert_eq!(blocks[0].kind, BlockKind::Code(CodeLang::Plain));
        assert_eq!(blocks[2].kind, BlockKind::Code(CodeLang::Rust));
        // A language Flumen has under another name is noted too, so a read
        // that says `rust` where the call said `rs` is no surprise.
        assert_eq!(
            constructs(&notes),
            vec![(1, "code language"), (9, "code language")]
        );
        assert_eq!(notes[1].became, "a rust code block, Flumen's name for rs");
    }

    #[test]
    fn numbered_text_in_checklists_and_headings_exports_unescaped() {
        let space = SpaceId::from_bytes(&[9; 16]).unwrap();
        let make = |n: u8, kind: BlockKind, text: &str| {
            crate::Block::from_stored(
                BlockId::from_bytes(&[n; 16]).unwrap(),
                space,
                None,
                OrderKey::from_bytes(vec![n]).unwrap(),
                kind,
                text.to_owned(),
                Marks::plain(text.len() as u32),
                None,
            )
            .unwrap()
        };
        let doc = Document::pages(
            space,
            vec![
                make(1, BlockKind::Check { done: false }, "1. Ship"),
                make(2, BlockKind::Heading(HeadingLevel::Two), "2. Intro"),
                make(3, BlockKind::Paragraph, "3. Not a list"),
            ],
            vec![],
        )
        .unwrap();
        let (exported, _) = markdown(&doc, "Test", vec![], |_| "png");
        assert!(exported.contains("- [ ] 1. Ship\n"), "{exported}");
        assert!(exported.contains("## 2. Intro\n"), "{exported}");
        assert!(exported.contains("3\\. Not a list"), "{exported}");
        let parsed = parse_markdown(&exported);
        let texts: Vec<&str> = parsed.iter().map(|b| b.text.as_str()).collect();
        assert!(
            texts.ends_with(&["1. Ship", "2. Intro", "3. Not a list"]),
            "{texts:?}"
        );
        assert_eq!(
            parsed[parsed.len() - 3].kind,
            BlockKind::Check { done: false }
        );
    }

    #[test]
    fn setext_underlines_make_headings() {
        let blocks = parse_markdown("Title\n===\n\nSub\n---\nText");
        assert_eq!(blocks[0].kind, BlockKind::Heading(HeadingLevel::One));
        assert_eq!(blocks[1].kind, BlockKind::Heading(HeadingLevel::Two));
        assert_eq!(blocks[1].text, "Sub");
        assert_eq!(blocks[2].text, "Text");
    }

    #[test]
    fn canvas_markdown_preserves_single_newline_breaks_while_pages_join_soft_wraps() {
        let md = "## 3. TCP handshake\n`SYN` → `SYN-ACK` → `ACK`\nOne round trip to port 443";

        let page_blocks = parse_markdown(md);
        assert_eq!(page_blocks.len(), 2);
        assert_eq!(page_blocks[0].kind, BlockKind::Heading(HeadingLevel::Two));
        assert_eq!(page_blocks[1].kind, BlockKind::Paragraph);
        assert_eq!(
            page_blocks[1].text,
            "SYN → SYN-ACK → ACK One round trip to port 443"
        );

        let canvas_blocks = parse_canvas_markdown(md);
        assert_eq!(canvas_blocks.len(), 3);
        assert_eq!(canvas_blocks[0].kind, BlockKind::Heading(HeadingLevel::Two));
        assert_eq!(canvas_blocks[1].kind, BlockKind::Paragraph);
        assert_eq!(canvas_blocks[1].text, "SYN → SYN-ACK → ACK");
        assert_eq!(canvas_blocks[2].kind, BlockKind::Paragraph);
        assert_eq!(canvas_blocks[2].text, "One round trip to port 443");
    }
}
