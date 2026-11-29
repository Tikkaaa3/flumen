//! A folder of Markdown files, as Obsidian keeps one: the front matter at a
//! file's top, `#tags` in its text, and the `[[links]]` that name another
//! file by its name or its path. **Open a folder...** reads them, and
//! **Export all notes...** writes the same shapes back.

use std::borrow::Cow;

use crate::document::BlockKind;
use crate::markdown_import::{ImportNote, ParsedBlock};
use crate::marks::Mark;
use crate::space::{
    DETAILS_MAX, KEY_CHARS_MAX, NAME_CHARS_MAX, NAMES_MAX, VALUE_CHARS_MAX, cut_chars,
};

/// The keys front matter gives meanings of their own: tags, other names,
/// and a title. A detail can't take one, or it would read back as that.
pub const RESERVED_KEYS: [&str; 5] = ["tags", "tag", "aliases", "alias", "title"];

/// What a file's front matter says, as a note takes it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct FrontMatter {
    /// Its `tags:` (or `tag:`), without a leading `#`.
    pub tags: Vec<String>,
    /// Its `aliases:` (or `alias:`), the note's other names.
    pub aliases: Vec<String>,
    /// Its `title:`, when it has one.
    pub title: Option<String>,
    /// Every other key with a plain value, in order, a list's items joined
    /// by commas.
    pub details: Vec<(String, String)>,
    /// The keys whose value is nested, which no detail holds, each with
    /// the file's line it starts on, counting from 1.
    pub left_out: Vec<(usize, String)>,
    /// What was cut to the most a note keeps (`NAMES_MAX`, `DETAILS_MAX`,
    /// and the characters of each), each with its line and what it became.
    pub cut: Vec<(usize, String)>,
    /// How many of the file's lines it took, its two `---` lines too.
    pub lines: usize,
}

impl FrontMatter {
    /// The other names a note titled `title`, after its file, takes: its
    /// aliases, and its `title:` when that is another name, so a link by
    /// the file's name and one by the title both find it.
    pub fn names_for(&self, title: &str) -> Vec<String> {
        let mut names = vec![];
        if let Some(own) = self.title.as_deref().map(str::trim)
            && !own.is_empty()
            && !own.eq_ignore_ascii_case(title.trim())
        {
            names.push(own.to_owned());
        }
        names.extend(self.aliases.iter().cloned());
        names
    }

    /// A note for each key left out and each thing cut, as an import's
    /// notice lists them.
    pub fn notes(&self) -> Vec<ImportNote> {
        let left_out = self.left_out.iter().map(|(line, key)| ImportNote {
            line: *line,
            construct: "nested front matter",
            became: Cow::Owned(format!("left out ({key})")),
        });
        let cut = self.cut.iter().map(|(line, what)| ImportNote {
            line: *line,
            construct: "front matter",
            became: Cow::Owned(what.clone()),
        });
        left_out.chain(cut).collect()
    }
}

/// Whether `lines`, between a `---` pair at a file's top, are front matter:
/// at least one line, no blank one, and each line YAML's shape, `key:` or
/// `key: value`, a `- item`, or an indented line under the one above. Text
/// that only sits between two rules, as `---`, a paragraph, `---`, is not.
pub fn is_front_matter(lines: &[&str]) -> bool {
    !lines.is_empty()
        && lines
            .iter()
            .enumerate()
            .all(|(ix, line)| yaml_line(line.trim_end_matches('\r'), ix > 0))
}

/// One line of front matter's shape; `under` when a line is above it, which
/// an indented line continues.
fn yaml_line(line: &str, under: bool) -> bool {
    if line.trim().is_empty() {
        return false;
    }
    if line.starts_with([' ', '\t']) {
        return under;
    }
    if line == "-" || line.starts_with("- ") {
        return true;
    }
    let Some((key, rest)) = line.split_once(':') else {
        return false;
    };
    let key = key.trim_end();
    let quoted = key.len() >= 2
        && ((key.starts_with('"') && key.ends_with('"'))
            || (key.starts_with('\'') && key.ends_with('\'')));
    let bare = key
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '));
    !key.is_empty() && (quoted || bare) && (rest.is_empty() || rest.starts_with([' ', '\t']))
}

/// A file's front matter taken off its text: what follows it, and the tags
/// its `tags:` (or `tag:`) line names, without a leading `#`, as
/// [`read_front_matter`] reads them.
pub fn split_front_matter(text: &str) -> (&str, Vec<String>) {
    let (body, front) = read_front_matter(text);
    (body, front.tags)
}

/// A file's front matter taken off its text: what follows it, and what it
/// says. Text with no front matter comes back whole with nothing said, as
/// does text whose `---` pair holds anything but front matter
/// (`is_front_matter`).
pub fn read_front_matter(text: &str) -> (&str, FrontMatter) {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return (text, FrontMatter::default());
    };
    let mut at = 0;
    let mut lines = vec![];
    let mut body = None;
    for line in rest.split_inclusive('\n') {
        at += line.len();
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare == "---" || bare == "..." {
            body = Some(&rest[at..]);
            break;
        }
        lines.push(bare);
    }
    let Some(body) = body.filter(|_| is_front_matter(&lines)) else {
        return (text, FrontMatter::default());
    };
    let mut front = front_matter_of(&lines);
    front.lines = lines.len() + 2;
    (body, front)
}

/// A value of front matter, as Flumen reads one.
enum Yaml {
    Text(String),
    List(Vec<String>),
    /// A map, a list of maps or lists, or anything else no one line holds.
    Nested,
}

impl FrontMatter {
    /// Keeps another name from line `line`, cut to the most a note keeps.
    fn take_name(&mut self, name: String, line: usize) {
        if self.aliases.len() == NAMES_MAX {
            if !self
                .cut
                .iter()
                .any(|(_, what)| what.starts_with("the first"))
            {
                self.cut.push((
                    line,
                    format!("the first {NAMES_MAX} other names; the rest left out"),
                ));
            }
            return;
        }
        let kept = cut_chars(&name, NAME_CHARS_MAX);
        if kept.len() < name.len() {
            self.cut
                .push((line, format!("a name cut to {NAME_CHARS_MAX} characters")));
        }
        self.aliases.push(kept);
    }

    /// Keeps a detail from line `line`, cut to the most a note keeps.
    fn take_detail(&mut self, key: String, value: String, line: usize) {
        if self.details.len() == DETAILS_MAX {
            if !self
                .cut
                .iter()
                .any(|(_, what)| what.ends_with("details; the rest left out"))
            {
                self.cut.push((
                    line,
                    format!("the first {DETAILS_MAX} details; the rest left out"),
                ));
            }
            return;
        }
        let (k, v) = (
            cut_chars(&key, KEY_CHARS_MAX),
            cut_chars(&value, VALUE_CHARS_MAX),
        );
        if k.len() < key.len() {
            self.cut.push((
                line,
                format!("a key cut to {KEY_CHARS_MAX} characters ({k})"),
            ));
        }
        if v.len() < value.len() {
            self.cut.push((
                line,
                format!("a value cut to {VALUE_CHARS_MAX} characters ({k})"),
            ));
        }
        self.details.push((k, v));
    }
}

/// What front matter's lines say: each key at the left edge, with its
/// value on its line or in the lines indented under it.
fn front_matter_of(lines: &[&str]) -> FrontMatter {
    let mut front = FrontMatter::default();
    let under = |line: &str| line.starts_with([' ', '\t']) || line == "-" || line.starts_with("- ");
    let mut ix = 0;
    while ix < lines.len() {
        let line = lines[ix];
        let at = ix;
        ix += 1;
        if under(line) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let start = ix;
        while ix < lines.len() && under(lines[ix]) {
            ix += 1;
        }
        let key = unquote(key.trim()).trim().to_owned();
        let value = yaml_value(value.trim(), &lines[start..ix]);
        let line = at + 2;
        match key.to_lowercase().as_str() {
            "tags" | "tag" => match value {
                // Each bracket on its own, so `[a, b` names `a` and `b`.
                Yaml::Text(text) => {
                    let text = text.strip_prefix('[').unwrap_or(&text);
                    let text = text.strip_suffix(']').unwrap_or(text);
                    for item in text.split(',') {
                        push_tag(&mut front.tags, item);
                    }
                }
                Yaml::List(items) => items
                    .iter()
                    .for_each(|item| push_tag(&mut front.tags, item)),
                Yaml::Nested => front.left_out.push((at + 2, key)),
            },
            "aliases" | "alias" => match value {
                Yaml::Text(text) if !text.is_empty() => front.take_name(text, line),
                Yaml::Text(_) => {}
                Yaml::List(items) => items
                    .into_iter()
                    .for_each(|item| front.take_name(item, line)),
                Yaml::Nested => front.left_out.push((at + 2, key)),
            },
            "title" => match value {
                Yaml::Text(text) => front.title = Some(text),
                Yaml::List(items) => front.title = Some(items.join(", ")),
                Yaml::Nested => front.left_out.push((at + 2, key)),
            },
            _ => match value {
                Yaml::Text(text) => front.take_detail(key, text, line),
                Yaml::List(items) => front.take_detail(key, items.join(", "), line),
                Yaml::Nested => front.left_out.push((at + 2, key)),
            },
        }
    }
    front
}

/// The value written after a key, with the lines indented under it.
fn yaml_value(value: &str, under: &[&str]) -> Yaml {
    // A block of text: `|` keeps its lines, `>` folds them; a note's
    // detail is one line either way.
    if value.starts_with(['|', '>']) {
        let text: Vec<&str> = under.iter().map(|line| line.trim()).collect();
        return Yaml::Text(text.join(" ").trim().to_owned());
    }
    if value.starts_with('{') {
        return Yaml::Nested;
    }
    if let Some(inner) = value.strip_prefix('[') {
        if !under.is_empty() {
            return Yaml::Nested;
        }
        let inner = inner.strip_suffix(']').unwrap_or(inner);
        let raw = flow_items(inner);
        // An item that opens a list or a map of its own is nested; a
        // bracket inside quotes is text.
        if raw
            .iter()
            .any(|item| item.trim_start().starts_with(['[', '{']))
        {
            return Yaml::Nested;
        }
        let items: Vec<String> = raw
            .into_iter()
            .map(|item| unquote(item.trim()))
            .filter(|item| !item.is_empty())
            .collect();
        return Yaml::List(items);
    }
    if !value.is_empty() {
        // A plain value that goes on in the lines under it, folded.
        let mut text = unquote(value);
        for line in under {
            let line = line.trim();
            if line.starts_with("- ") || line == "-" {
                return Yaml::Nested;
            }
            text.push(' ');
            text.push_str(line);
        }
        return Yaml::Text(text);
    }
    if under.is_empty() {
        return Yaml::Text(String::new());
    }
    // A list, `- item` lines, each one line of plain text.
    let mut items = vec![];
    for line in under {
        let Some(item) = line.trim_start().strip_prefix('-') else {
            return Yaml::Nested;
        };
        let item = item.trim();
        let pair = item.split_once(':').is_some_and(|(key, rest)| {
            !key.is_empty() && (rest.is_empty() || rest.starts_with(' '))
        });
        if pair || item.starts_with(['[', '{', '-']) {
            return Yaml::Nested;
        }
        let item = unquote(item);
        if !item.is_empty() {
            items.push(item);
        }
    }
    Yaml::List(items)
}

/// `raw` without the quotes around it, if it has a pair: in double quotes
/// `\\` and `\"` are a backslash and a quote, in single quotes `''` is one
/// quote.
fn unquote(raw: &str) -> String {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let mut out = String::new();
        let mut chars = raw[1..raw.len() - 1].chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                c => out.push(c),
            }
        }
        return out;
    }
    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        return raw[1..raw.len() - 1].replace("''", "'");
    }
    raw.to_owned()
}

/// The items of a `[a, "b, c"]` list, between its brackets, parted by the
/// commas outside quotes.
fn flow_items(inner: &str) -> Vec<&str> {
    let mut items = vec![];
    let mut start = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (ix, c) in inner.char_indices() {
        match (quote, c) {
            (Some('"'), '\\') if !escaped => {
                escaped = true;
                continue;
            }
            (Some(q), c) if c == q && !escaped => quote = None,
            (None, '"' | '\'') if inner[start..ix].trim().is_empty() => quote = Some(c),
            (None, ',') => {
                items.push(&inner[start..ix]);
                start = ix + 1;
            }
            _ => {}
        }
        escaped = false;
    }
    items.push(&inner[start..]);
    items
}

fn push_tag(tags: &mut Vec<String>, raw: &str) {
    let raw = raw.trim();
    let unquoted = raw
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .or_else(|| raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
        .unwrap_or(raw);
    let name = unquoted.trim().trim_start_matches('#').trim();
    if !name.is_empty() && !tags.iter().any(|t: &String| t.eq_ignore_ascii_case(name)) {
        tags.push(name.to_owned());
    }
}

/// A character a `#tag` may hold: a letter, a digit, `_`, `-`, or `/`.
fn tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// Each `#tag` in `blocks`' text, outside code, as Obsidian reads one: `#`
/// at a line's start or after white space, then letters, digits, `_`, `-`,
/// or `/`, not all digits. The text keeps them as written.
pub fn hash_tags(blocks: &[ParsedBlock]) -> Vec<String> {
    let mut tags: Vec<String> = vec![];
    for block in blocks {
        if block.kind.is_code() || matches!(block.kind, BlockKind::Image { .. }) {
            continue;
        }
        let text = &block.text;
        let mut prev: Option<char> = None;
        for (ix, c) in text.char_indices() {
            let starts = c == '#' && prev.is_none_or(char::is_whitespace);
            prev = Some(c);
            let at = ix as u32;
            if !starts || block.marks.covers(at..at + 1, Mark::Code) {
                continue;
            }
            let rest = &text[ix + 1..];
            let len = rest.find(|c: char| !tag_char(c)).unwrap_or(rest.len());
            let name = rest[..len].trim_end_matches('/');
            if name.is_empty() || name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if !tags.iter().any(|t| t.eq_ignore_ascii_case(name)) {
                tags.push(name.to_owned());
            }
        }
    }
    tags
}

/// The file a `[[link]]` names, as a path relative to the folder without its
/// extension: `[[Plan#Goals]]`, `[[Plan^ab12]]`, and `[[Plan.md]]` all name
/// `Plan`, and `[[Work/Plan]]` names `Work/Plan`.
pub fn wiki_target(raw: &str) -> String {
    let cut = raw.find(['#', '^']).unwrap_or(raw.len());
    let mut target = raw[..cut].trim().replace('\\', "/");
    for ext in [".md", ".markdown", ".canvas", ".txt"] {
        if target.len() > ext.len() && target.to_ascii_lowercase().ends_with(ext) {
            target.truncate(target.len() - ext.len());
            break;
        }
    }
    while let Some(rest) = target.strip_prefix("./") {
        target = rest.to_owned();
    }
    target.trim_matches('/').to_owned()
}

/// Front matter naming `tags`, `names` as `aliases`, and `details`, for the
/// top of an exported note, or nothing when there is none of them. A tag
/// Obsidian reads as written stays bare; any other is in double quotes, as
/// is a name, a key, or a value YAML would read otherwise.
pub fn front_matter(tags: &[&str], names: &[&str], details: &[(&str, &str)]) -> String {
    if tags.is_empty() && names.is_empty() && details.is_empty() {
        return String::new();
    }
    let mut out = String::from("---\n");
    if !tags.is_empty() {
        let tags: Vec<String> = tags
            .iter()
            .map(
                |tag| match tag.chars().all(tag_char) && !tag.starts_with('-') {
                    true => (*tag).to_owned(),
                    false => quoted(tag),
                },
            )
            .collect();
        out.push_str(&format!("tags: [{}]\n", tags.join(", ")));
    }
    if !names.is_empty() {
        let names: Vec<String> = names
            .iter()
            .map(|name| match plain_scalar(name) {
                true => (*name).to_owned(),
                false => quoted(name),
            })
            .collect();
        out.push_str(&format!("aliases: [{}]\n", names.join(", ")));
    }
    for (key, value) in details {
        let bare_key = key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
            && !key.starts_with(['-', ' '])
            && !key.ends_with(' ');
        let key = match bare_key {
            true => (*key).to_owned(),
            false => quoted(key),
        };
        match value.is_empty() {
            true => out.push_str(&format!("{key}:\n")),
            false if plain_scalar(value) => out.push_str(&format!("{key}: {value}\n")),
            false => out.push_str(&format!("{key}: {}\n", quoted(value))),
        }
    }
    out.push_str("---\n\n");
    out
}

/// `text` in double quotes, YAML's way.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Whether YAML reads `text`, written bare after a key, as that text.
fn plain_scalar(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && !text.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`',
        ])
        && !text.contains(": ")
        && !text.contains(" #")
        && !text.ends_with(':')
        // A flow indicator anywhere ends or nests an item of a `[...]`
        // list, so a name or a value holding one is quoted, wherever it is.
        && !text.contains(['[', ']', '{', '}', ','])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown_import::parse_markdown;

    #[test]
    fn front_matter_gives_its_tags_and_is_taken_off() {
        let (body, tags) =
            split_front_matter("---\ntitle: X\ntags: [plan, \"Deep Work\", #q3]\n---\n# Hi\n");
        assert_eq!(body, "# Hi\n");
        assert_eq!(tags, ["plan", "Deep Work", "q3"]);
        let (body, tags) =
            split_front_matter("---\ntags:\n  - a\n  - b/c\naliases: [x]\n---\ntext");
        assert_eq!(
            (body, tags),
            ("text", vec!["a".to_owned(), "b/c".to_owned()])
        );
        let (_, tags) = split_front_matter("---\ntags: one, two\n---\n");
        assert_eq!(tags, ["one", "two"]);
        // No closing line is no front matter, and a rule later on isn't one.
        assert_eq!(split_front_matter("---\ntags: a\n").1, Vec::<String>::new());
        assert_eq!(split_front_matter("x\n---\ny").0, "x\n---\ny");
    }

    #[test]
    fn text_between_two_rules_is_not_front_matter() {
        // A paragraph between rules, a blank line, nothing, or prose stays.
        for text in [
            "---\n\nIntro\n\n---\n\nBody",
            "---\nIntro\n---\nBody",
            "---\ntags: [a]\n\nmore: x\n---\nBody",
            "---\n---\nBody",
            "---\nA sentence, with: a colon\n---\nBody",
            "---\n  indented first\n---\nBody",
        ] {
            assert_eq!(split_front_matter(text), (text, vec![]), "{text:?}");
        }
        // YAML's shapes: keys, a key with no value, items, and an indented
        // line under a key.
        let text = "---\ntitle: X\naliases:\n  - one\n- two\ndate created: 2024\n\"q\": 1\nnote: >\n  folded\n---\nBody";
        assert_eq!(split_front_matter(text).0, "Body");
        let lines = ["tags: [a]", "-", "  more"];
        assert!(is_front_matter(&lines));
        assert!(!is_front_matter(&[]));
    }

    #[test]
    fn a_tags_line_with_a_missing_bracket_names_its_tags() {
        assert_eq!(split_front_matter("---\ntags: [a, b\n---\n").1, ["a", "b"]);
        assert_eq!(split_front_matter("---\ntags: a, b]\n---\n").1, ["a", "b"]);
        assert_eq!(split_front_matter("---\ntags: [, a,,]\n---\n").1, ["a"]);
        assert_eq!(
            split_front_matter("---\ntags: []\n---\n").1,
            Vec::<String>::new()
        );
    }

    #[test]
    fn hash_tags_are_found_outside_code_and_not_in_words() {
        let blocks = parse_markdown(
            "Plan #work and #q3/goals, not a#b or #123.\n\n`#code` here\n\n```\n#not\n```\n- item #Work",
        );
        assert_eq!(hash_tags(&blocks), ["work", "q3/goals"]);
    }

    #[test]
    fn a_link_names_a_file_by_its_path_without_extension() {
        assert_eq!(wiki_target("Plan#Goals"), "Plan");
        assert_eq!(wiki_target("Work/Plan.md"), "Work/Plan");
        assert_eq!(wiki_target("Board.canvas"), "Board");
        assert_eq!(wiki_target("./a\\b^x1"), "a/b");
    }

    #[test]
    fn front_matter_gives_names_details_and_what_it_left_out() {
        let text = "---
title: Trip
aliases:
  - Holiday
  - \"Summer, trip\"
status: draft
rating: 4
people: [Ann, Bo]
empty:
note: >
  folded
  text
where:
  city: Oslo
list:
  - a: 1
tags: one
---
Body";
        let (body, front) = read_front_matter(text);
        assert_eq!(body, "Body");
        assert_eq!(front.title.as_deref(), Some("Trip"));
        assert_eq!(front.aliases, ["Holiday", "Summer, trip"]);
        assert_eq!(front.tags, ["one"]);
        assert_eq!(
            front.details,
            [
                ("status".to_owned(), "draft".to_owned()),
                ("rating".to_owned(), "4".to_owned()),
                ("people".to_owned(), "Ann, Bo".to_owned()),
                ("empty".to_owned(), String::new()),
                ("note".to_owned(), "folded text".to_owned()),
            ]
        );
        assert_eq!(
            front.left_out,
            [(13, "where".to_owned()), (15, "list".to_owned())],
            "each nested value by the file's line, the opening `---` line 1"
        );
        assert_eq!(front.lines, 18);
        assert_eq!(front.notes()[0].became, "left out (where)");
        assert_eq!(front.names_for("trip"), ["Holiday", "Summer, trip"]);
        assert_eq!(front.names_for("Plan"), ["Trip", "Holiday", "Summer, trip"]);
    }

    #[test]
    fn names_and_details_go_out_and_read_back() {
        let written = front_matter(
            &["plan"],
            &["Holiday", "Summer, trip", "#1"],
            &[
                ("status", "draft"),
                ("due date", "2026-12-01"),
                ("why", "a: b"),
                ("empty", ""),
            ],
        );
        assert_eq!(
            written,
            "---
tags: [plan]
aliases: [Holiday, \"Summer, trip\", \"#1\"]
status: draft
due date: 2026-12-01
why: \"a: b\"
empty:
---

"
        );
        let (_, front) = read_front_matter(&written);
        assert_eq!(front.tags, ["plan"]);
        assert_eq!(front.aliases, ["Holiday", "Summer, trip", "#1"]);
        assert_eq!(front.details.len(), 4);
        assert_eq!(front.details[2], ("why".to_owned(), "a: b".to_owned()));
        assert!(front.left_out.is_empty());
    }

    #[test]
    fn names_and_values_with_flow_indicators_go_out_quoted_and_read_back() {
        let names = [
            "Plan [v2]",
            "{draft}",
            "a, b",
            "x]",
            "Plain",
            "#top",
            "it's",
        ];
        let details = [
            ("version", "Plan [v2]"),
            ("map", "{a: 1}"),
            ("list", "one, two"),
            ("braces", "x } y"),
            ("quote", "say \"hi\" \\ there"),
        ];
        let written = front_matter(&["plan"], &names, &details);
        assert!(
            written.contains(
                r##"aliases: ["Plan [v2]", "{draft}", "a, b", "x]", Plain, "#top", it's]"##
            ),
            "{written}"
        );
        let (_, front) = read_front_matter(&written);
        assert!(front.left_out.is_empty(), "{:?}", front.left_out);
        assert_eq!(front.aliases, names);
        let read: Vec<(&str, &str)> = front
            .details
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(read, details);
        // A real nested item is still nested, a bracket in quotes is not.
        let (_, front) = read_front_matter("---\naliases: [a, [b]]\n---\n");
        assert_eq!(front.left_out, [(2, "aliases".to_owned())]);
    }

    #[test]
    fn front_matter_is_cut_to_what_a_note_keeps_and_says_so() {
        let many: Vec<String> = (0..60).map(|n| format!("name {n}")).collect();
        let mut text = format!("---\naliases: [{}]\n", many.join(", "));
        for n in 0..105 {
            text.push_str(&format!("key{n}: v\n"));
        }
        text.push_str(&format!("long: {}\n---\nBody", "x".repeat(1500)));
        let (_, front) = read_front_matter(&text);
        assert_eq!(front.aliases.len(), NAMES_MAX);
        assert_eq!(front.details.len(), DETAILS_MAX);
        let notes: Vec<String> = front.notes().iter().map(|n| n.became.to_string()).collect();
        assert_eq!(
            notes,
            [
                "the first 50 other names; the rest left out",
                "the first 100 details; the rest left out"
            ]
        );
        assert_eq!(
            front.notes()[1].line,
            103,
            "the first detail left out, key100"
        );
        let (_, front) = read_front_matter(&format!("---\nlong: {}\n---\n", "x".repeat(1500)));
        assert_eq!(front.details[0].1.len(), VALUE_CHARS_MAX);
        assert_eq!(
            front.cut,
            [(2, "a value cut to 1000 characters (long)".to_owned())]
        );
    }

    #[test]
    fn exported_front_matter_reads_back() {
        let written = front_matter(&["plan", "Deep Work", "a/b"], &[], &[]);
        assert_eq!(written, "---\ntags: [plan, \"Deep Work\", a/b]\n---\n\n");
        let (body, tags) = split_front_matter(&written);
        assert_eq!(body, "\n");
        assert_eq!(tags, ["plan", "Deep Work", "a/b"]);
        assert_eq!(front_matter(&[], &[], &[]), "");
    }
}
