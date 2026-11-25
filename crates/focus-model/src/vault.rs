//! A folder of Markdown files, as Obsidian keeps one: the front matter at a
//! file's top, `#tags` in its text, and the `[[links]]` that name another
//! file by its name or its path. **Open a folder...** reads them, and
//! **Export all notes...** writes the same shapes back.

use crate::document::BlockKind;
use crate::markdown_import::ParsedBlock;
use crate::marks::Mark;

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
/// its `tags:` (or `tag:`) line names, without a leading `#`. Text with no
/// front matter comes back whole with no tags, as does text whose `---`
/// pair holds anything but front matter (`is_front_matter`). Everything
/// else front matter holds is dropped.
pub fn split_front_matter(text: &str) -> (&str, Vec<String>) {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return (text, vec![]);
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
        return (text, vec![]);
    };
    (body, front_matter_tags(&lines))
}

/// The tags of front matter's lines: `tags: [a, b]`, `tags: a, b`, or
/// `tags:` with `- a` lines under it.
fn front_matter_tags(lines: &[&str]) -> Vec<String> {
    let mut tags = vec![];
    let mut listing = false;
    for line in lines {
        if listing {
            match line.trim_start().strip_prefix('-') {
                Some(item) if line.starts_with([' ', '\t', '-']) => {
                    push_tag(&mut tags, item);
                    continue;
                }
                _ => listing = false,
            }
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if line.starts_with([' ', '\t']) || !matches!(key.trim(), "tags" | "tag" | "Tags") {
            continue;
        }
        let value = value.trim();
        if value.is_empty() {
            listing = true;
            continue;
        }
        // Each bracket on its own, so `[a, b` names `a` and `b`.
        let value = value.strip_prefix('[').unwrap_or(value);
        let value = value.strip_suffix(']').unwrap_or(value);
        for item in value.split(',') {
            push_tag(&mut tags, item);
        }
    }
    tags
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

/// Front matter naming `tags`, for the top of an exported note, or nothing
/// for none. A name Obsidian reads as written stays bare; any other is in
/// double quotes.
pub fn front_matter(tags: &[&str]) -> String {
    if tags.is_empty() {
        return String::new();
    }
    let names: Vec<String> = tags
        .iter()
        .map(|tag| match tag.chars().all(tag_char) && !tag.starts_with('-') {
            true => (*tag).to_owned(),
            false => format!("\"{}\"", tag.replace('\\', "\\\\").replace('"', "\\\"")),
        })
        .collect();
    format!("---\ntags: [{}]\n---\n\n", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown_import::parse_markdown;

    #[test]
    fn front_matter_gives_its_tags_and_is_taken_off() {
        let (body, tags) = split_front_matter("---\ntitle: X\ntags: [plan, \"Deep Work\", #q3]\n---\n# Hi\n");
        assert_eq!(body, "# Hi\n");
        assert_eq!(tags, ["plan", "Deep Work", "q3"]);
        let (body, tags) = split_front_matter("---\ntags:\n  - a\n  - b/c\naliases: [x]\n---\ntext");
        assert_eq!((body, tags), ("text", vec!["a".to_owned(), "b/c".to_owned()]));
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
        let blocks = parse_markdown("Plan #work and #q3/goals, not a#b or #123.\n\n`#code` here\n\n```\n#not\n```\n- item #Work");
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
    fn exported_front_matter_reads_back() {
        let written = front_matter(&["plan", "Deep Work", "a/b"]);
        assert_eq!(written, "---\ntags: [plan, \"Deep Work\", a/b]\n---\n\n");
        let (body, tags) = split_front_matter(&written);
        assert_eq!(body, "\n");
        assert_eq!(tags, ["plan", "Deep Work", "a/b"]);
        assert_eq!(front_matter(&[]), "");
    }
}
