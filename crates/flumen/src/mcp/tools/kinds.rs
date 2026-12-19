//! Notes made by kind: a plan, research, a topic note, and a decision,
//! each from its parts, laid out with the section names the top-level
//! `Index` gives for that kind ("- Plan: Goal, Steps (a checklist), Open
//! questions."), or the defaults when its line doesn't parse.

use flumen_model::BlockKind;
use serde_json::Value;

use super::{Call, Host};

/// A kind of note `create_page` makes from parts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Plan,
    Research,
    Topic,
}

impl Kind {
    pub fn from_key(key: &str) -> Option<Kind> {
        match key {
            "plan" => Some(Kind::Plan),
            "research" => Some(Kind::Research),
            "topic" => Some(Kind::Topic),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Kind::Plan => "plan",
            Kind::Research => "research",
            Kind::Topic => "topic",
        }
    }

    /// The fields only this kind takes.
    pub fn fields(self) -> &'static [&'static str] {
        match self {
            Kind::Plan => &["goal", "steps", "open_questions"],
            Kind::Research => &["question", "findings", "sources"],
            Kind::Topic => &["topic", "summary", "points", "sources"],
        }
    }
}

/// Every field a kind takes, to tell a field given for the wrong kind.
pub(super) const KIND_FIELDS: [&str; 9] = [
    "goal",
    "steps",
    "open_questions",
    "question",
    "findings",
    "sources",
    "topic",
    "summary",
    "points",
];

const PLAN: [&str; 3] = ["Goal", "Steps", "Open questions"];
const RESEARCH: [&str; 3] = ["Question", "Findings", "Sources"];
const DECISION: [&str; 4] = ["Context", "Options", "Decision", "Consequences"];
/// The longest a section name from an `Index` line may be.
const NAME_MAX: usize = 40;

/// The text lines of the home's `Index`, which the layout lines are read
/// from. None with notes off.
pub(super) async fn root_lines<H: Host>(
    host: &mut H,
    call: &Call,
    language: Option<&str>,
) -> Vec<String> {
    if !call.settings.notes_access.can_read() {
        return vec![];
    }
    let top = host.lib(|lib| lib.ai_folder_index(None, &call.scope));
    if let Some(top) = top
        && host.lib(|lib| lib.needs_document(top))
    {
        let _ = host.load(top).await;
    }
    let Some(index) = host.lib(|lib| lib.ai_home_index(lib.ai_home(&call.scope), &call.scope))
    else {
        return vec![];
    };
    if host.lib(|lib| lib.needs_document(index)) {
        let _ = host.load(index).await;
    }
    let mut lines: Vec<String> = host.lib(|lib| {
        let Some(doc) = lib.document(index) else {
            return vec![];
        };
        doc.iter()
            .filter(|(block, _)| !matches!(block.kind(), BlockKind::Heading(_)))
            .flat_map(|(block, _)| block.text().lines().map(str::to_owned).collect::<Vec<_>>())
            .collect()
    });
    let l = language
        .map(super::locale::labels)
        .unwrap_or_else(|| super::locale::current(host, call));
    if language.is_some() {
        lines.clear()
    }
    if l.code != "en" {
        for (kind, en, localized) in [
            ("plan", &PLAN[..], &l.plan[..]),
            ("research", &RESEARCH[..], &l.research[..]),
            ("decision", &DECISION[..], &l.decision[..]),
        ] {
            if section_names(&lines, kind, en.len()).is_none_or(|names| names == en) {
                lines.insert(0, format!("{kind}: {}", localized.join(", ")));
            }
        }
    }
    lines
}

/// The section names an `Index` line `- <label>: …` gives, when it names
/// exactly `count` of them: after the last "then", split at commas and a
/// last "and", each without what is in brackets.
pub(super) fn section_names(lines: &[String], label: &str, count: usize) -> Option<Vec<String>> {
    let value = lines.iter().find_map(|line| {
        let line = line.trim();
        let line = ["- ", "* ", "+ "]
            .iter()
            .find_map(|mark| line.strip_prefix(mark))
            .unwrap_or(line);
        let (name, value) = line.split_once(':')?;
        name.trim().eq_ignore_ascii_case(label).then_some(value)
    })?;
    let lower = value.to_ascii_lowercase();
    let value = match lower.rfind(" then ") {
        Some(at) => &value[at + " then ".len()..],
        None => value,
    };
    let mut names = vec![];
    for part in value.trim().trim_end_matches('.').split(',') {
        let part = part.trim();
        let part = part.strip_prefix("and ").unwrap_or(part);
        let parts: Vec<&str> = match part.split_once(" and ") {
            Some((a, b)) => vec![a, b],
            None => vec![part],
        };
        for part in parts {
            let bare = match part.find('(') {
                Some(at) => &part[..at],
                None => part,
            }
            .trim();
            if bare.is_empty()
                || bare.chars().count() > NAME_MAX
                || bare.split_whitespace().count() > 4
                || bare.contains(':')
            {
                return None;
            }
            names.push(bare.to_owned());
        }
    }
    (names.len() == count).then_some(names)
}

fn names_or(lines: &[String], label: &str, defaults: &[&str]) -> Vec<String> {
    section_names(lines, label, defaults.len())
        .unwrap_or_else(|| defaults.iter().map(|n| (*n).to_owned()).collect())
}

/// One item of a list field: its text, and whether it was given ticked
/// (`- [x] Done`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    text: String,
    done: bool,
}

/// An item as given: without the list or checklist mark it came with, its
/// later lines joined onto its first, so one item stays one list line
/// and can't add a heading or an item of its own.
fn item(raw: &str) -> Item {
    let joined = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut text = joined.as_str();
    for mark in ["- ", "* ", "+ "] {
        if let Some(rest) = text.strip_prefix(mark) {
            text = rest.trim_start();
            break;
        }
    }
    let mut done = false;
    for (mark, ticked) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
        if let Some(rest) = text.strip_prefix(mark) {
            text = rest.trim_start();
            done = ticked;
            break;
        }
    }
    Item {
        text: text.trim().to_owned(),
        done,
    }
}

/// A list field's items. A text instead of a list is one item per line.
fn items_with_state(args: &Value, key: &str) -> Vec<Item> {
    let given: Vec<Item> = match args.get(key) {
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).map(item).collect(),
        Some(Value::String(one)) => one.lines().map(item).collect(),
        _ => vec![],
    };
    given
        .into_iter()
        .filter(|item| !item.text.is_empty())
        .collect()
}

/// A list field's items' text, each without a list mark it was given with.
fn items(args: &Value, key: &str) -> Vec<String> {
    items_with_state(args, key)
        .into_iter()
        .map(|item| item.text)
        .collect()
}

/// An item's text as the rest of a list line: a start Markdown would read
/// as a heading, a quote, or another list (`## Odd`, `> x`, `1. x`) gets
/// a backslash, so it stays text.
fn item_line(text: &str) -> String {
    let numbered = {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && matches!(text.as_bytes().get(digits), Some(b'.' | b')'))
    };
    let at = match text.chars().next() {
        Some('#' | '>' | '-' | '+' | '*' | '=' | '|') => Some(0),
        _ if numbered => Some(text.bytes().take_while(u8::is_ascii_digit).count()),
        _ => None,
    };
    match at {
        Some(at) => format!("{}\\{}", &text[..at], &text[at..]),
        None => text.to_owned(),
    }
}

fn text(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A source as a list line: "Title https://…" becomes a link.
fn source_line(raw: &str) -> String {
    if raw.contains("](") || raw.starts_with('<') {
        return format!("- {}", item_line(raw));
    }
    let words: Vec<&str> = raw.split_whitespace().collect();
    let url_at = words
        .iter()
        .rposition(|w| w.starts_with("http://") || w.starts_with("https://"));
    match url_at {
        Some(at) => {
            let url = words[at];
            let title: Vec<&str> = words
                .iter()
                .enumerate()
                .filter(|(ix, _)| *ix != at)
                .map(|(_, w)| *w)
                .collect();
            let title = title.join(" ");
            let title = title.trim_end_matches([':', '-', '–', '—', ',']).trim();
            match title.is_empty() {
                true => format!("- <{url}>"),
                false => format!("- [{title}]({url})"),
            }
        }
        None => format!("- {}", item_line(raw)),
    }
}

/// The page's sections: each named one with its text, left out when it
/// has none.
fn sections(parts: &[(&str, String)]) -> String {
    parts
        .iter()
        .filter(|(_, body)| !body.trim().is_empty())
        .map(|(name, body)| format!("## {name}\n{}", body.trim_end()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn list(items: &[String], mark: &str) -> String {
    items
        .iter()
        .map(|item| format!("{mark}{}\n", item_line(item)))
        .collect()
}

/// A checklist of `key`'s items, each ticked as it was given.
fn checklist(args: &Value, key: &str) -> String {
    items_with_state(args, key)
        .iter()
        .map(|item| {
            let mark = if item.done { "- [x] " } else { "- [ ] " };
            format!("{mark}{}\n", item_line(&item.text))
        })
        .collect()
}

/// `key`'s items as checklist lines, each ticked as it was given, with its
/// words and whether it is done: a roadmap milestone's steps.
pub(super) fn checklist_items(args: &Value, key: &str) -> Vec<(String, String, bool)> {
    items_with_state(args, key)
        .into_iter()
        .map(|item| {
            let mark = if item.done { "- [x] " } else { "- [ ] " };
            (
                format!("{mark}{}", item_line(&item.text)),
                item.text,
                item.done,
            )
        })
        .collect()
}

fn sources(args: &Value) -> String {
    items(args, "sources")
        .iter()
        .map(|source| source_line(source) + "\n")
        .collect()
}

/// The Markdown of a note of `kind` from the call's parts, then the
/// call's own `markdown`. `None` when no part was given.
pub(super) fn kind_markdown(
    template: Option<&str>,
    kind: Kind,
    args: &Value,
    lines: &[String],
) -> Option<String> {
    if let Some(template) = template {
        return join(render(template, args), args);
    }
    let body = match kind {
        Kind::Plan => {
            let names = names_or(lines, "plan", &PLAN);
            sections(&[
                (&names[0], text(args, "goal").unwrap_or_default()),
                (&names[1], checklist(args, "steps")),
                (&names[2], list(&items(args, "open_questions"), "- ")),
            ])
        }
        Kind::Research => {
            let names = names_or(lines, "research", &RESEARCH);
            sections(&[
                (&names[0], text(args, "question").unwrap_or_default()),
                (&names[1], text(args, "findings").unwrap_or_default()),
                (&names[2], sources(args)),
            ])
        }
        Kind::Topic => {
            let mut out = text(args, "summary").unwrap_or_default();
            let points = list(&items(args, "points"), "- ");
            if !points.is_empty() {
                out = format!("{out}\n\n{points}");
            }
            let sources = sources(args);
            if !sources.is_empty() {
                let names = names_or(lines, "research", &RESEARCH);
                out = format!("{}\n\n## {}\n{sources}", out.trim_end(), names[2]);
            }
            out.trim().to_owned()
        }
    };
    join(body, args)
}

/// A decision's Markdown: its Status line, then its sections, then the
/// call's own `markdown`. A `Status:` line at the start of the call's own
/// `markdown` is the caller's Status line and goes first in place of
/// Flumen's; a field's text that starts with "Status" is only text.
pub(super) fn decision_markdown(
    template: Option<&str>,
    args: &Value,
    lines: &[String],
    status_line: &str,
) -> Option<String> {
    let names = names_or(lines, "decision", &DECISION);
    let body = sections(&[
        (&names[0], text(args, "context").unwrap_or_default()),
        (&names[1], list(&items(args, "options"), "- ")),
        (&names[2], text(args, "decision").unwrap_or_default()),
        (&names[3], list(&items(args, "consequences"), "- ")),
    ]);
    let body = template.map_or(body, |t| render(t, args));
    let markdown = text(args, "markdown");
    let (status, rest) = match markdown.as_deref().map(own_status) {
        Some(Some((theirs, rest))) => (theirs.to_owned(), rest.trim().to_owned()),
        _ => (status_line.to_owned(), markdown.unwrap_or_default()),
    };
    let parts: Vec<&str> = [status.as_str(), body.trim_end(), rest.as_str()]
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect();
    // Only a Status line is no decision.
    (!body.trim().is_empty() || !rest.trim().is_empty()).then(|| parts.join("\n\n"))
}

/// The `Status:` line `markdown` starts with, as `**Status:** accepted`
/// or `Status: accepted, 2026-11-27.`, and the text after it.
fn own_status(markdown: &str) -> Option<(&str, &str)> {
    let markdown = markdown.trim_start();
    let (first, rest) = markdown.split_once('\n').unwrap_or((markdown, ""));
    let bare = first
        .trim_start_matches(['*', '_', '#', ' '])
        .to_ascii_lowercase();
    let (label, _) = bare.split_once([':', '：'])?;
    super::locale::status_heading(label.trim_end_matches(['*', '_', ' ']))
        .then_some((first.trim_end(), rest))
}

fn join(body: String, args: &Value) -> Option<String> {
    let markdown = text(args, "markdown");
    match (body.trim().is_empty(), markdown) {
        (true, None) => None,
        (true, Some(markdown)) => Some(markdown),
        (false, None) => Some(body),
        (false, Some(markdown)) => Some(format!("{body}\n\n{markdown}")),
    }
}

fn render(template: &str, args: &Value) -> String {
    let mut rest = template;
    let mut result = String::new();
    let mut filled = false;
    while let Some((before, tail)) = rest.split_once('{') {
        let (key, after) = tail.split_once('}').expect("validated workspace template");
        let value = match key {
            "steps" => checklist(args, key),
            "sources" => sources(args),
            "options" | "consequences" | "open_questions" => list(&items(args, key), "- "),
            _ => text(args, key).unwrap_or_default(),
        };
        filled |= !value.is_empty();
        result.push_str(before);
        result.push_str(&value);
        rest = after;
    }
    result.push_str(rest);
    if filled { result } else { String::new() }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn the_index_line_names_the_sections() {
        let index = lines(
            "- Plan: Goal, Steps (a checklist), Open questions.\n- Decision: a Status line with its date, then Context, Options, Decision, Consequences.\n- Research: Question, Findings, Sources (with links).\n- Topic note: one line on what it is, the key points as a list, then sources.",
        );
        assert_eq!(
            section_names(&index, "plan", 3).unwrap(),
            ["Goal", "Steps", "Open questions"]
        );
        assert_eq!(
            section_names(&index, "decision", 4).unwrap(),
            ["Context", "Options", "Decision", "Consequences"]
        );
        assert_eq!(
            section_names(&index, "research", 3).unwrap(),
            ["Question", "Findings", "Sources"]
        );
        let renamed = lines("- Plan: Aim, Tasks and Risks.");
        assert_eq!(
            section_names(&renamed, "plan", 3).unwrap(),
            ["Aim", "Tasks", "Risks"]
        );
        // A line that doesn't parse gives the defaults.
        for odd in [
            "- Plan: whatever the user feels like writing about it today, really",
            "- Plan: Goal, Steps",
            "Plan only",
        ] {
            assert_eq!(section_names(&lines(odd), "plan", 3), None, "{odd}");
        }
    }

    #[test]
    fn each_kind_is_laid_out_from_its_parts() {
        let plan = kind_markdown(None,
            Kind::Plan,
            &json!({ "goal": "Keep notes the same on two PCs.", "steps": ["Pick a sync format", "- [ ] Upload changes"], "open_questions": ["How are conflicts shown?"] }),
            &lines("- Plan: Aim, Tasks (a checklist), Risks."),
        )
        .unwrap();
        assert_eq!(
            plan,
            "## Aim\nKeep notes the same on two PCs.\n\n## Tasks\n- [ ] Pick a sync format\n- [ ] Upload changes\n\n## Risks\n- How are conflicts shown?"
        );
        let research = kind_markdown(None,
            Kind::Research,
            &json!({ "question": "Which sync?", "findings": "CRDTs merge.", "sources": ["Automerge https://automerge.org", "https://example.com/x", "[Done](https://a.b)"], "markdown": "More." }),
            &[],
        )
        .unwrap();
        assert_eq!(
            research,
            "## Question\nWhich sync?\n\n## Findings\nCRDTs merge.\n\n## Sources\n- [Automerge](https://automerge.org)\n- <https://example.com/x>\n- [Done](https://a.b)\n\nMore."
        );
        let topic = kind_markdown(None,
            Kind::Topic,
            &json!({ "topic": "Rust", "summary": "How errors work.", "points": ["Use ?", "Use thiserror"] }),
            &[],
        )
        .unwrap();
        assert_eq!(topic, "How errors work.\n\n- Use ?\n- Use thiserror");
        assert_eq!(kind_markdown(None, Kind::Plan, &json!({}), &[]), None);
        assert_eq!(
            kind_markdown(None, Kind::Plan, &json!({ "markdown": "Mine." }), &[]).as_deref(),
            Some("Mine.")
        );
    }

    #[test]
    fn a_decision_starts_with_its_status_line() {
        let made = decision_markdown(None,
            &json!({ "context": "Restores must be atomic.", "options": ["Files", "SQLite"], "decision": "Use SQLite.", "consequences": ["One file to back up."] }),
            &[],
            "Status: accepted, 2026-11-27.",
        )
        .unwrap();
        assert_eq!(
            made,
            "Status: accepted, 2026-11-27.\n\n## Context\nRestores must be atomic.\n\n## Options\n- Files\n- SQLite\n\n## Decision\nUse SQLite.\n\n## Consequences\n- One file to back up."
        );
        let given = decision_markdown(
            None,
            &json!({ "markdown": "Status: accepted, 26 Nov 2026.\n\nYes." }),
            &[],
            "Status: accepted, 2026-11-27.",
        );
        assert_eq!(
            given.as_deref(),
            Some("Status: accepted, 26 Nov 2026.\n\nYes.")
        );
        let bare = decision_markdown(
            None,
            &json!({ "markdown": "Because." }),
            &[],
            "Status: accepted, 2026-11-27.",
        );
        assert_eq!(
            bare.as_deref(),
            Some("Status: accepted, 2026-11-27.\n\nBecause.")
        );
        assert_eq!(decision_markdown(None, &json!({}), &[], "x"), None);
    }

    #[test]
    fn only_a_status_line_at_the_start_of_the_callers_markdown_is_theirs() {
        let made = decision_markdown(
            None,
            &json!({ "context": "Status bar takes too much room.", "status": "proposed" }),
            &[],
            "Status: proposed, 2026-11-27.",
        )
        .unwrap();
        assert_eq!(
            made,
            "Status: proposed, 2026-11-27.\n\n## Context\nStatus bar takes too much room."
        );
        let theirs = decision_markdown(
            None,
            &json!({ "context": "Why.", "markdown": "**Status:** superseded\n\nMore." }),
            &[],
            "Status: accepted, 2026-11-27.",
        )
        .unwrap();
        assert_eq!(
            theirs,
            "**Status:** superseded\n\n## Context\nWhy.\n\nMore."
        );
        let later = decision_markdown(
            None,
            &json!({ "markdown": "Why.\n\nStatus: ok" }),
            &[],
            "Status: accepted, 2026-11-27.",
        )
        .unwrap();
        assert_eq!(later, "Status: accepted, 2026-11-27.\n\nWhy.\n\nStatus: ok");
    }

    #[test]
    fn a_step_keeps_its_done_state_and_adds_no_structure() {
        let plan = kind_markdown(None,
            Kind::Plan,
            &json!({ "steps": ["- [x] Already done", "[X] Also done", "Pick it\n## Not a heading\n- extra", "## Odd start"] }),
            &[],
        )
        .unwrap();
        assert_eq!(
            plan,
            "## Steps\n- [x] Already done\n- [x] Also done\n- [ ] Pick it ## Not a heading - extra\n- [ ] \\## Odd start"
        );
        let decision = decision_markdown(
            None,
            &json!({ "options": ["One\n# Two"], "consequences": "First\nSecond" }),
            &[],
            "Status: accepted, 2026-11-27.",
        )
        .unwrap();
        assert!(decision.contains("## Options\n- One # Two\n"), "{decision}");
        assert!(
            decision.contains("## Consequences\n- First\n- Second"),
            "{decision}"
        );
    }
}
