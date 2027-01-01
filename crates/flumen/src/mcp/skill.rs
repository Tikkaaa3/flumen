//! The `flumen` skill: `SKILL.md` and its rulebooks, written once as
//! templates in `crates/flumen/skill/flumen/`, and rendered for each
//! connection.
//!
//! A connection reaches Flumen by the `flumen` command or by MCP tools, and
//! may have editing, tasks, the timer, or the Trash off. The templates carry
//! marks the renderer turns into that connection's form and leaves out what
//! it can't use:
//!
//! - `{{t:search}}` is a tool's name: `flumen search`, or `search`.
//! - `{{call:search query="pdf export" folder="Projects/Flumen"}}` is a whole
//!   call: `flumen search query="pdf export" folder=Projects/Flumen`, or
//!   `search {"query": "pdf export", "folder": "Projects/Flumen"}`. A value is
//!   a quoted string (`\"`, `\\`, and `\n` escape), a bare word (`true`,
//!   `false`, and numbers stay JSON literals), or JSON that starts with `[`
//!   or `{`. A list of plain strings is `a,b` in the command form; other JSON
//!   goes in single quotes.
//! - `{{cmd}}` is the command itself, for text inside a command block.
//! - A line `<!-- only command -->` (or `mcp`, `write`, `tasks`, `timer`,
//!   `trash`) starts a block that is kept or dropped as a whole, up to its
//!   line `<!-- end -->`. Blocks nest.
//!
//! Every other `{{`, such as a cloze `{{c1::Paris}}`, is text.

use serde_json::Value;

use super::settings::McpSettings;

/// How a connection reaches Flumen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillVia {
    /// The `flumen` command, for apps with a terminal.
    Command,
    /// MCP tools, for chat apps.
    Mcp,
}

/// What the templates say of Windows, each with what the skill says in its
/// place on a Mac. `\\` is how a quoted value in a mark writes one `\`.
const ON_A_MAC: [(&str, &str); 12] = [
    (r"C:\\Users\\me\\Documents\\", "/Users/me/Documents/"),
    (r"C:\\Users\\me\\Pictures\\", "/Users/me/Pictures/"),
    (r"C:\Users\me\Pictures\", "/Users/me/Pictures/"),
    (r"C:\Users\me\Workspace\", "/Users/me/Workspace/"),
    ("on this PC", "on this Mac"),
    (" in bash, `''` in PowerShell.", "."),
    (
        " In PowerShell 5.1, all JSON and text with a `\"` go in a file.",
        "",
    ),
    (
        "another backslash (a path, code)",
        "another backslash (code)",
    ),
    ("PowerShell", "zsh"),
    ("across PCs", "across computers"),
    ("on two PCs", "on two computers"),
    ("a notes app for Windows", "a notes app"),
];

/// `text` of a template in a Mac's words.
fn for_a_mac(text: &str) -> String {
    ON_A_MAC
        .iter()
        .fold(text.to_owned(), |text, (windows, mac)| {
            text.replace(windows, mac)
        })
}

/// What one connection can use, which decides how the skill reads for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillFlavor {
    pub via: SkillVia,
    /// Notes can be made and changed (Read & Edit).
    pub can_write: bool,
    pub tasks: bool,
    pub timer: bool,
    pub trash: bool,
    /// The command the skill tells the app to run: `flumen`, or a full path.
    pub command: String,
}

impl SkillFlavor {
    /// The flavor for a connection with these settings.
    pub fn for_settings(via: SkillVia, settings: &McpSettings, command: &str) -> SkillFlavor {
        SkillFlavor {
            via,
            can_write: settings.notes_access.can_write(),
            tasks: settings.allow_tasks,
            timer: settings.allow_timer,
            trash: settings.can_trash(),
            command: command.to_owned(),
        }
    }

    fn keeps(&self, block: Block) -> bool {
        match block {
            Block::Command => self.via == SkillVia::Command,
            Block::Mcp => self.via == SkillVia::Mcp,
            Block::Write => self.can_write,
            Block::Tasks => self.tasks,
            Block::Timer => self.timer,
            Block::Trash => self.trash,
        }
    }
}

/// The 22 tools the skill may name.
#[cfg(test)]
pub const SKILL_TOOLS: [&str; 22] = [
    "browse",
    "search",
    "read",
    "cards",
    "context",
    "create_page",
    "create_canvas",
    "edit_page",
    "edit_canvas",
    "organize",
    "trash",
    "restore",
    "tasks",
    "create_task",
    "update_task",
    "board",
    "timer",
    "note",
    "log",
    "decide",
    "tick",
    "setup",
];

/// What a file needs from a connection to be worth writing for it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    Nothing,
    Write,
    TasksOrTimer,
}

/// Every file of the skill: its path inside the skill's folder, its
/// template, and what it needs.
const FILES: [(&str, &str, Needs); 10] = [
    (
        "SKILL.md",
        include_str!("../../skill/flumen/SKILL.md"),
        Needs::Nothing,
    ),
    (
        "rulebooks/setup.md",
        include_str!("../../skill/flumen/rulebooks/setup.md"),
        Needs::Write,
    ),
    (
        "rulebooks/workspace.md",
        include_str!("../../skill/flumen/rulebooks/workspace.md"),
        Needs::Write,
    ),
    (
        "rulebooks/preferences.md",
        include_str!("../../skill/flumen/rulebooks/preferences.md"),
        Needs::Nothing,
    ),
    (
        "rulebooks/skills.md",
        include_str!("../../skill/flumen/rulebooks/skills.md"),
        Needs::Write,
    ),
    (
        "rulebooks/projects.md",
        include_str!("../../skill/flumen/rulebooks/projects.md"),
        Needs::Nothing,
    ),
    (
        "rulebooks/pages.md",
        include_str!("../../skill/flumen/rulebooks/pages.md"),
        Needs::Write,
    ),
    (
        "rulebooks/canvas.md",
        include_str!("../../skill/flumen/rulebooks/canvas.md"),
        Needs::Write,
    ),
    (
        "rulebooks/tidy.md",
        include_str!("../../skill/flumen/rulebooks/tidy.md"),
        Needs::Write,
    ),
    (
        "rulebooks/tasks.md",
        include_str!("../../skill/flumen/rulebooks/tasks.md"),
        Needs::TasksOrTimer,
    ),
];

/// The one-call jobs an app does without the skill, `context`, or `help`,
/// each with its example, as templates: what it needs, and its line.
const JOBS: [(Job, &str); 11] = [
    (
        Job::Write,
        r#"- A quick note: `{{call:note text="Ask about conflict colours"}}`"#,
    ),
    (
        Job::Write,
        r#"- A Log line after you change project files: `{{call:log text="Built the sync prototype."}}`"#,
    ),
    (
        Job::Write,
        r#"- A decision: `{{call:decide title="Use SQLite" context="Need history." options=["Files", "SQLite"] decision="Use SQLite." consequences=["One file."]}}`"#,
    ),
    (
        Job::Write,
        r#"- A Roadmap milestone (a plan: `kind=plan`, goal, steps, open_questions): `{{call:create_page kind="roadmap" milestone="M2" steps=["[x] Design", "Ship"]}}`; a step done: `{{call:tick step="Ship"}}`"#,
    ),
    (
        Job::Write,
        r#"- A diagram: `create_canvas` (rulebooks/canvas.md), not text art."#,
    ),
    (
        Job::Write,
        r#"- A preference the user states (no topic: every task): `{{call:create_page kind="preference" topic="Rust" rule="Use anyhow in binaries."}}`"#,
    ),
    (Job::Read, r#"- Find: `{{call:search query="sync plan"}}`"#),
    (
        Job::Read,
        r#"- Read up to 10 notes: `{{call:read note=["AI/Projects/Flumen/Log", "AI/Index"]}}`"#,
    ),
    (
        Job::Tasks,
        r#"- A task: `{{call:create_task title="Renew my passport" due="2026-12-01" reminder="09:00"}}`"#,
    ),
    (
        Job::TimerForTask,
        r#"- The timer: `{{call:timer action="start" minutes=25 task="Renew my passport"}}`"#,
    ),
    (
        Job::TimerAlone,
        r#"- The timer: `{{call:timer action="start" minutes=25}}`"#,
    ),
];

/// What a one-call job needs from a connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Read,
    Write,
    Tasks,
    /// The timer with the task it runs for: the timer and tasks.
    TimerForTask,
    /// The timer with tasks off.
    TimerAlone,
}

/// The one-call jobs `flavor` can do, one line each with its example, for
/// the instructions Connect writes and the MCP server's: an app does these
/// without loading the skill. `reads` is whether notes can be read at all.
pub fn one_call_jobs(flavor: &SkillFlavor, reads: bool) -> String {
    let lines: Vec<&str> = JOBS
        .iter()
        .filter(|(job, _)| match job {
            Job::Read => reads,
            Job::Write => reads && flavor.can_write,
            Job::Tasks => flavor.tasks,
            Job::TimerForTask => flavor.timer && flavor.tasks,
            Job::TimerAlone => flavor.timer && !flavor.tasks,
        })
        .map(|(_, line)| *line)
        .collect();
    match lines.is_empty() {
        true => String::new(),
        false => render_skill(&lines.join("\n"), flavor)
            .trim_end()
            .to_owned(),
    }
}

/// Every call `text` shows, as its tool and its arguments, in order: what
/// the tests check and run against today's tools.
#[cfg(test)]
pub(crate) fn template_calls(text: &str) -> Vec<(String, Value)> {
    let text = text.replace("\r\n", "\n");
    let mut calls = Vec::new();
    for line in text.lines() {
        let Ok(pieces) = pieces(line) else { continue };
        for piece in pieces {
            let Piece::Mark(Mark::Call(name, args)) = piece else {
                continue;
            };
            let mut out = serde_json::Map::new();
            for (key, value) in args {
                let value = match value {
                    Arg::Str(text) => Value::String(text),
                    Arg::Literal(raw) | Arg::Json(raw) => {
                        serde_json::from_str(&raw).unwrap_or(Value::Null)
                    }
                };
                out.insert(key.to_owned(), value);
            }
            calls.push((name.to_owned(), Value::Object(out)));
        }
    }
    calls
}

/// The one-call jobs' templates, every one.
#[cfg(test)]
pub(crate) fn job_templates() -> Vec<&'static str> {
    JOBS.iter().map(|(_, line)| *line).collect()
}

/// Every file of the skill as a template: its path inside the skill's
/// folder (`SKILL.md`, `rulebooks/setup.md`, ...) and its text.
#[cfg(test)]
pub fn skill_files() -> Vec<(&'static str, &'static str)> {
    FILES.iter().map(|&(path, text, _)| (path, text)).collect()
}

/// The skill as one connection gets it: each file it can use, rendered.
/// A rulebook about what the connection can't do is left out, and so is
/// every line of `SKILL.md` that points to it.
pub fn rendered_skill_files(flavor: &SkillFlavor) -> Vec<(&'static str, String)> {
    FILES
        .iter()
        .filter(|(_, _, needs)| match needs {
            Needs::Nothing => true,
            Needs::Write => flavor.can_write,
            Needs::TasksOrTimer => flavor.tasks || flavor.timer,
        })
        .map(|&(path, text, _)| {
            let mut out = match cfg!(target_os = "macos") {
                true => render_skill(&for_a_mac(text), flavor),
                false => render_skill(text, flavor),
            };
            if path == "SKILL.md"
                && flavor.via == SkillVia::Command
                && let Some(note) = powershell_note(&flavor.command)
            {
                out.push_str(&format!("\n{note}\n"));
            }
            (path, out)
        })
        .collect()
}

/// Renders one template for `flavor`: blocks it can't use dropped, every
/// mark written out, runs of blank lines outside code made one, and line
/// ends `\n`. A mark that doesn't parse stays as written, which the tests
/// catch.
pub fn render_skill(text: &str, flavor: &SkillFlavor) -> String {
    let text = text.replace("\r\n", "\n");
    let mut out = String::with_capacity(text.len());
    let mut in_code = false;
    let mut blank_before = false;
    for line in kept_lines(&text, flavor) {
        let line = match pieces(line) {
            Ok(pieces) => pieces
                .iter()
                .map(|piece| match piece {
                    Piece::Text(text) => (*text).to_owned(),
                    Piece::Mark(mark) => mark.render(flavor),
                })
                .collect(),
            Err(_) => line.to_owned(),
        };
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
        }
        let blank = line.trim().is_empty();
        if blank && blank_before && !in_code {
            continue;
        }
        blank_before = blank;
        out.push_str(&line);
        out.push('\n');
    }
    let end = out.trim_end().len();
    out.truncate(end);
    out.push('\n');
    out
}

/// A block a template line can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Command,
    Mcp,
    Write,
    Tasks,
    Timer,
    Trash,
}

const BLOCK_END: &str = "<!-- end -->";

/// What a template line is to the block structure.
enum LineKind<'a> {
    Text,
    Start(Block),
    End,
    /// A line that looks like a block start but names no block. Only
    /// the template checks, which the tests run, read the name.
    Unknown(#[cfg_attr(not(test), allow(dead_code))] &'a str),
}

fn line_kind(line: &str) -> LineKind<'_> {
    let trimmed = line.trim();
    if trimmed == BLOCK_END {
        return LineKind::End;
    }
    let Some(name) = trimmed
        .strip_prefix("<!-- only ")
        .and_then(|rest| rest.strip_suffix(" -->"))
    else {
        return LineKind::Text;
    };
    match name {
        "command" => LineKind::Start(Block::Command),
        "mcp" => LineKind::Start(Block::Mcp),
        "write" => LineKind::Start(Block::Write),
        "tasks" => LineKind::Start(Block::Tasks),
        "timer" => LineKind::Start(Block::Timer),
        "trash" => LineKind::Start(Block::Trash),
        other => LineKind::Unknown(other),
    }
}

/// The lines of `text` that `flavor` keeps, without the block lines.
fn kept_lines<'a>(text: &'a str, flavor: &SkillFlavor) -> Vec<&'a str> {
    let mut open: Vec<bool> = Vec::new();
    let mut kept = Vec::new();
    for line in text.lines() {
        match line_kind(line) {
            LineKind::Start(block) => open.push(flavor.keeps(block)),
            LineKind::End => {
                open.pop();
            }
            LineKind::Text | LineKind::Unknown(_) => {
                if open.iter().all(|&keep| keep) {
                    kept.push(line);
                }
            }
        }
    }
    kept
}

/// One argument value of a `{{call:..}}` mark.
#[derive(Debug, PartialEq)]
enum Arg {
    /// A quoted string, or a bare word that isn't a literal.
    Str(String),
    /// `true`, `false`, or a number, written as it is.
    Literal(String),
    /// JSON as written in the template, starting with `[` or `{`.
    Json(String),
}

/// A mark in a template line.
#[derive(Debug, PartialEq)]
enum Mark<'a> {
    Tool(&'a str),
    Call(&'a str, Vec<(&'a str, Arg)>),
    Cmd,
}

enum Piece<'a> {
    Text(&'a str),
    Mark(Mark<'a>),
}

/// Splits a line into text and marks. An error names the first mark that
/// doesn't parse.
fn pieces(line: &str) -> Result<Vec<Piece<'_>>, String> {
    let mut pieces = Vec::new();
    let mut rest = line;
    let mut text_start = 0;
    let mut at = 0;
    while let Some(found) = rest[at..].find("{{") {
        let start = at + found;
        let candidate = &rest[start..];
        let parsed = if let Some(after) = candidate.strip_prefix("{{t:") {
            Some(parse_tool_mark(after).map(|(name, len)| (Mark::Tool(name), 4 + len)))
        } else if let Some(after) = candidate.strip_prefix("{{call:") {
            Some(parse_call_mark(after).map(|(mark, len)| (mark, 7 + len)))
        } else if candidate.starts_with("{{cmd}}") {
            Some(Ok((Mark::Cmd, 7)))
        } else {
            None
        };
        match parsed {
            Some(Ok((mark, len))) => {
                if start > text_start {
                    pieces.push(Piece::Text(&rest[text_start..start]));
                }
                pieces.push(Piece::Mark(mark));
                rest = &rest[start + len..];
                text_start = 0;
                at = 0;
            }
            Some(Err(error)) => return Err(format!("{error} in `{candidate}`")),
            None => at = start + 2,
        }
    }
    if !rest[text_start..].is_empty() {
        pieces.push(Piece::Text(&rest[text_start..]));
    }
    Ok(pieces)
}

/// A tool name: lowercase letters and `_`.
fn tool_name(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_lowercase() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

/// `name}}` after `{{t:`: the name and the length used.
fn parse_tool_mark(after: &str) -> Result<(&str, usize), String> {
    let name = tool_name(after);
    match after[name.len()..].starts_with("}}") {
        true if !name.is_empty() => Ok((name, name.len() + 2)),
        _ => Err("a tool mark is {{t:name}}".to_owned()),
    }
}

/// `name key=value ...}}` after `{{call:`: the mark and the length used.
fn parse_call_mark(after: &str) -> Result<(Mark<'_>, usize), String> {
    let name = tool_name(after);
    if name.is_empty() {
        return Err("a call mark starts with a tool name".to_owned());
    }
    let mut at = name.len();
    let mut args = Vec::new();
    loop {
        let spaces = after[at..].len() - after[at..].trim_start_matches(' ').len();
        at += spaces;
        if after[at..].starts_with("}}") {
            return Ok((Mark::Call(name, args), at + 2));
        }
        if spaces == 0 {
            return Err(
                "a call mark's arguments are key=value, apart by spaces, then }}".to_owned(),
            );
        }
        let key_len = after[at..]
            .find(|c: char| !(c.is_ascii_lowercase() || c == '_'))
            .unwrap_or(after.len() - at);
        let key = &after[at..at + key_len];
        if key.is_empty() || !after[at + key_len..].starts_with('=') {
            return Err("an argument is key=value".to_owned());
        }
        at += key_len + 1;
        let (value, len) = parse_value(&after[at..])?;
        args.push((key, value));
        at += len;
    }
}

/// One value at the start of `text`, and its length.
fn parse_value(text: &str) -> Result<(Arg, usize), String> {
    match text.chars().next() {
        Some('"') => {
            let mut value = String::new();
            let mut chars = text.char_indices().skip(1);
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => return Ok((Arg::Str(value), i + 1)),
                    '\\' => match chars.next() {
                        Some((_, 'n')) => value.push('\n'),
                        Some((_, c @ ('"' | '\\'))) => value.push(c),
                        _ => {
                            return Err(
                                "a quoted value escapes only \\\", \\\\, and \\n".to_owned()
                            );
                        }
                    },
                    c => value.push(c),
                }
            }
            Err("a quoted value has no closing quote".to_owned())
        }
        Some('[' | '{') => {
            let len = json_len(text).ok_or("a JSON value isn't closed")?;
            let raw = &text[..len];
            serde_json::from_str::<Value>(raw)
                .map_err(|error| format!("a JSON value doesn't parse ({error})"))?;
            Ok((Arg::Json(raw.to_owned()), len))
        }
        Some(_) => {
            let len = text
                .find(|c: char| c.is_whitespace() || c == '}')
                .unwrap_or(text.len());
            if len == 0 {
                return Err("a value is missing".to_owned());
            }
            let word = &text[..len];
            // Only what JSON itself takes as a literal: `inf` or `+1` stay text.
            let literal = serde_json::from_str::<Value>(word)
                .is_ok_and(|value| value.is_boolean() || value.is_number());
            Ok((
                match literal {
                    true => Arg::Literal(word.to_owned()),
                    false => Arg::Str(word.to_owned()),
                },
                len,
            ))
        }
        None => Err("a value is missing".to_owned()),
    }
}

/// The length of the JSON array or object at the start of `text`: up to
/// the bracket that closes the first, outside strings.
fn json_len(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '[' | '{' => depth += 1,
            ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

impl Mark<'_> {
    fn render(&self, flavor: &SkillFlavor) -> String {
        match (self, flavor.via) {
            (Mark::Cmd, _) => command_word(&flavor.command),
            (Mark::Tool(name), SkillVia::Command) => {
                format!("{} {name}", command_word(&flavor.command))
            }
            (Mark::Tool(name), SkillVia::Mcp) => (*name).to_owned(),
            (Mark::Call(name, args), SkillVia::Command) => {
                let mut out = format!("{} {name}", command_word(&flavor.command));
                for (key, value) in args {
                    out.push(' ');
                    out.push_str(key);
                    out.push('=');
                    out.push_str(&command_value(value));
                }
                out
            }
            (Mark::Call(name, args), SkillVia::Mcp) => {
                let fields: Vec<String> = args
                    .iter()
                    .map(|(key, value)| {
                        let value = match value {
                            Arg::Str(text) => Value::String(text.clone()).to_string(),
                            Arg::Literal(raw) | Arg::Json(raw) => raw.clone(),
                        };
                        format!("\"{key}\": {value}")
                    })
                    .collect();
                format!("{name} {{{}}}", fields.join(", "))
            }
        }
    }
}

/// Whether `text` can go on a command line as it is, in bash and in
/// PowerShell alike.
fn is_plain_word(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | ',' | '+' | '@')
        })
}

/// A string on the command line: as it is when plain, else in double quotes.
fn command_string(text: &str) -> String {
    match is_plain_word(text) {
        true => text.to_owned(),
        false => format!("\"{text}\""),
    }
}

/// `path` as one word for zsh and bash, a Mac's shells: as it is when plain,
/// else in double quotes, with what those shells read inside them escaped.
pub fn shell_word(path: &str) -> String {
    if is_plain_word(path) {
        return path.to_owned();
    }
    let mut out = String::from('"');
    for c in path.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// The command to run. A path is written with `/`, which bash and
/// PowerShell both take (bash would eat a bare `\`), and quoted only when
/// it holds a space.
fn command_word(command: &str) -> String {
    // `shell_word` quoted it.
    if cfg!(target_os = "macos") && command.starts_with('"') {
        return command.to_owned();
    }
    // A path that comes quoted already is quoted once.
    let command = command.trim().trim_matches('"');
    // A short 8.3 path's `~` sits mid-word, where no shell expands it.
    let plain = !command.starts_with('~') && is_plain_word(&command.replace('~', "-"));
    match plain {
        true => command.to_owned(),
        false => command_string(&command.replace('\\', "/")),
    }
}

/// What a command that must be quoted needs said: PowerShell runs a quoted
/// path only after `& `, which bash and cmd don't take, so the skill says
/// it rather than writing it into every call. `None` for a plain command,
/// and on a Mac, whose shells take it in quotes.
pub fn powershell_note(command: &str) -> Option<String> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let word = command_word(command);
    word.starts_with('"').then(|| {
        format!("The command's path holds a space, so it is in quotes. In PowerShell, put `& ` before it, as in `& {word} help`.")
    })
}

fn command_value(value: &Arg) -> String {
    match value {
        Arg::Str(text) => command_string(text),
        Arg::Literal(raw) => raw.clone(),
        Arg::Json(raw) => match serde_json::from_str::<Value>(raw) {
            Ok(Value::Array(items)) if !items.is_empty() && items.iter().all(is_list_item) => {
                let items: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
                command_string(&items.join(","))
            }
            _ => format!("'{raw}'"),
        },
    }
}

/// A list item the command's `a,b,c` form shows: a plain word. A list of
/// words with spaces is shown as JSON, the form that keeps its commas.
fn is_list_item(item: &Value) -> bool {
    item.as_str()
        .is_some_and(|text| is_plain_word(text) && !text.contains(','))
}

/// Checks a template: blocks open and close in pairs and name a known
/// block; every mark parses and names one of [`SKILL_TOOLS`]; `{{cmd}}`
/// sits in a command block; and a call the command form can reach has no
/// value the command line can't carry (a line break, a `"`, `$`, or a
/// backtick in a string, or a `'` in JSON). An error names the line.
#[cfg(test)]
pub fn check_template(text: &str) -> Result<(), String> {
    let text = text.replace("\r\n", "\n");
    let mut open: Vec<Block> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        match line_kind(line) {
            LineKind::Start(block) => {
                open.push(block);
                continue;
            }
            LineKind::End => {
                open.pop()
                    .ok_or_else(|| format!("line {number}: {BLOCK_END} with no block open"))?;
                continue;
            }
            LineKind::Unknown(name) => {
                return Err(format!("line {number}: no block is named \"{name}\""));
            }
            LineKind::Text => {}
        }
        let in_command = open.contains(&Block::Command);
        let in_mcp = open.contains(&Block::Mcp);
        for piece in pieces(line).map_err(|error| format!("line {number}: {error}"))? {
            let Piece::Mark(mark) = piece else { continue };
            match &mark {
                Mark::Cmd if !in_command => {
                    return Err(format!(
                        "line {number}: {{{{cmd}}}} outside a command block"
                    ));
                }
                Mark::Cmd => {}
                Mark::Tool(name) | Mark::Call(name, _) if !SKILL_TOOLS.contains(name) => {
                    return Err(format!("line {number}: no tool is named \"{name}\""));
                }
                Mark::Tool(_) => {}
                Mark::Call(_, args) => {
                    if !in_mcp {
                        for (key, value) in args {
                            check_command_value(key, value)
                                .map_err(|error| format!("line {number}: {error}"))?;
                        }
                    }
                }
            }
        }
    }
    match open.last() {
        Some(block) => Err(format!("a {block:?} block is never closed")),
        None => Ok(()),
    }
}

#[cfg(test)]
fn check_command_value(key: &str, value: &Arg) -> Result<(), String> {
    match value {
        Arg::Str(text) if text.contains(['\n', '"', '$', '`']) => Err(format!(
            "{key}: the command form can't carry a line break, \", $, or ` (put it in an mcp block)"
        )),
        // Git Bash rewrites a word that starts with `/` into a Windows path.
        Arg::Str(text) if text.starts_with('/') => Err(format!(
            "{key}: Git Bash rewrites a value that starts with / (use \"\" for the top level)"
        )),
        Arg::Json(raw) if raw.contains('\'') => Err(format!(
            "{key}: JSON in the command form goes in single quotes, so it can't hold one"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flavor(via: SkillVia) -> SkillFlavor {
        SkillFlavor {
            via,
            can_write: true,
            tasks: true,
            timer: true,
            trash: true,
            command: "flumen".to_owned(),
        }
    }

    /// Every flavor: both ways in, each switch on and off, and a command
    /// given as a full path as well as `flumen`.
    fn every_flavor() -> Vec<SkillFlavor> {
        let mut all = Vec::new();
        for via in [SkillVia::Command, SkillVia::Mcp] {
            for bits in 0..16u8 {
                for command in [
                    "flumen",
                    r"C:\Users\me\AppData\Local\Programs\Flumen\bin\flumen.exe",
                ] {
                    all.push(SkillFlavor {
                        via,
                        can_write: bits & 1 != 0,
                        tasks: bits & 2 != 0,
                        timer: bits & 4 != 0,
                        trash: bits & 8 != 0 && bits & 1 != 0,
                        command: command.to_owned(),
                    });
                }
            }
        }
        all
    }

    /// The tool names in the marks `flavor` keeps.
    fn tools_kept(text: &str, flavor: &SkillFlavor) -> Vec<String> {
        let text = text.replace("\r\n", "\n");
        let mut tools = Vec::new();
        for line in kept_lines(&text, flavor) {
            for piece in pieces(line).unwrap() {
                if let Piece::Mark(Mark::Tool(name) | Mark::Call(name, _)) = piece {
                    tools.push(name.to_owned());
                }
            }
        }
        tools
    }

    fn render_line(line: &str, flavor: &SkillFlavor) -> String {
        render_skill(line, flavor).trim_end().to_owned()
    }

    #[test]
    fn every_template_checks_out() {
        for (path, text) in skill_files() {
            if let Err(error) = check_template(text) {
                panic!("{path}: {error}");
            }
        }
    }

    #[test]
    fn every_file_renders_in_every_flavor_with_no_mark_left() {
        for flavor in every_flavor() {
            for (path, text) in skill_files() {
                let out = render_skill(text, &flavor);
                for left in ["{{t:", "{{call:", "{{cmd}}"] {
                    assert!(!out.contains(left), "{path} keeps {left} in {flavor:?}");
                }
                for line in out.lines() {
                    let line = line.trim();
                    assert!(
                        !line.starts_with("<!-- only") && line != BLOCK_END,
                        "{path} keeps the block line {line:?} in {flavor:?}"
                    );
                }
                assert!(!out.contains('\r'), "{path} keeps a \\r");
                assert!(
                    !out.contains("\n\n\n"),
                    "{path} keeps two blank lines in a row"
                );
            }
        }
    }

    #[test]
    fn every_mark_names_one_of_the_tools_and_every_tool_is_taught() {
        let all_on = flavor(SkillVia::Mcp);
        let mut taught = Vec::new();
        for (path, text) in skill_files() {
            for via in [SkillVia::Command, SkillVia::Mcp] {
                for name in tools_kept(
                    text,
                    &SkillFlavor {
                        via,
                        ..all_on.clone()
                    },
                ) {
                    assert!(SKILL_TOOLS.contains(&name.as_str()), "{path} names {name}");
                    taught.push(name);
                }
            }
        }
        for tool in SKILL_TOOLS {
            assert!(
                taught.iter().any(|name| name == tool),
                "no file teaches {tool}"
            );
        }
    }

    #[test]
    fn a_connection_is_shown_no_tool_it_cannot_use() {
        const WRITES: [&str; 12] = [
            "setup",
            "note",
            "log",
            "decide",
            "tick",
            "create_page",
            "create_canvas",
            "edit_page",
            "edit_canvas",
            "organize",
            "trash",
            "restore",
        ];
        for flavor in every_flavor() {
            for (path, text) in FILES
                .iter()
                .filter(|(path, _, _)| rendered_skill_files(&flavor).iter().any(|(p, _)| p == path))
                .map(|&(path, text, _)| (path, text))
            {
                for name in tools_kept(text, &flavor) {
                    let usable = match name.as_str() {
                        "trash" | "restore" => flavor.trash,
                        name if WRITES.contains(&name) => flavor.can_write,
                        "tasks" | "create_task" | "update_task" => flavor.tasks,
                        "timer" => flavor.timer,
                        _ => true,
                    };
                    assert!(usable, "{path} shows {name} to {flavor:?}");
                }
            }
        }
    }

    #[test]
    fn every_rulebook_named_is_there_and_skill_md_names_every_one() {
        for flavor in every_flavor() {
            let files = rendered_skill_files(&flavor);
            let paths: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
            for (path, text) in &files {
                for (at, _) in text.match_indices("rulebooks/") {
                    let name = &text[at..];
                    let end = name.find(".md").expect("a rulebook path ends in .md") + 3;
                    assert!(
                        paths.contains(&&name[..end]),
                        "{path} names {} for {flavor:?}, which doesn't get it",
                        &name[..end]
                    );
                }
            }
            let skill = &files[0].1;
            for path in &paths[1..] {
                assert!(
                    skill.contains(path),
                    "SKILL.md doesn't name {path} for {flavor:?}"
                );
            }
        }
    }

    #[test]
    fn a_connection_gets_the_rulebooks_it_can_use() {
        let mut read_only = flavor(SkillVia::Command);
        read_only.can_write = false;
        read_only.trash = false;
        read_only.tasks = false;
        read_only.timer = false;
        let paths: Vec<&str> = rendered_skill_files(&read_only)
            .iter()
            .map(|(p, _)| *p)
            .collect();
        assert_eq!(
            paths,
            [
                "SKILL.md",
                "rulebooks/preferences.md",
                "rulebooks/projects.md"
            ]
        );
        read_only.timer = true;
        let paths: Vec<&str> = rendered_skill_files(&read_only)
            .iter()
            .map(|(p, _)| *p)
            .collect();
        assert!(paths.contains(&"rulebooks/tasks.md"));
        assert_eq!(rendered_skill_files(&flavor(SkillVia::Mcp)).len(), 10);
    }

    #[test]
    fn the_command_flavor_uses_the_given_command_path() {
        let mut flavor = flavor(SkillVia::Command);
        flavor.command = r"C:\Tools\Flumen\bin\flumen.exe".to_owned();
        let files = rendered_skill_files(&flavor);
        let skill = &files[0].1;
        assert!(skill.contains(
            "`C:/Tools/Flumen/bin/flumen.exe search query=\"pdf export\" folder=AI/Projects/Flumen`"
        ));
        assert!(skill.contains("`C:/Tools/Flumen/bin/flumen.exe help <tool>`"));
        for (path, text) in &files {
            assert!(!text.contains("`flumen "), "{path} runs plain `flumen`");
        }
        flavor.command = r"C:\Program Files\Flumen\bin\flumen.exe".to_owned();
        assert_eq!(
            render_line("{{t:browse}}", &flavor),
            "\"C:/Program Files/Flumen/bin/flumen.exe\" browse"
        );
    }

    #[test]
    fn calls_render_as_the_contract_shows() {
        let command = flavor(SkillVia::Command);
        let mcp = flavor(SkillVia::Mcp);
        let call = r#"{{call:search query="pdf export" folder="Projects/Flumen"}}"#;
        assert_eq!(
            render_line(call, &command),
            r#"flumen search query="pdf export" folder=Projects/Flumen"#
        );
        assert_eq!(
            render_line(call, &mcp),
            r#"search {"query": "pdf export", "folder": "Projects/Flumen"}"#
        );
        assert_eq!(render_line("{{t:search}}", &command), "flumen search");
        assert_eq!(render_line("{{t:search}}", &mcp), "search");
        assert_eq!(render_line("{{call:context}}", &command), "flumen context");
        assert_eq!(render_line("{{call:context}}", &mcp), "context {}");
    }

    #[test]
    fn values_take_the_form_each_way_in_needs() {
        let command = flavor(SkillVia::Command);
        let mcp = flavor(SkillVia::Mcp);
        let call = r#"{{call:create_task title="Write notes" labels=["work", "home"] done=true depth=2 checklist=["A, then B"]}}"#;
        assert_eq!(
            render_line(call, &command),
            r#"flumen create_task title="Write notes" labels=work,home done=true depth=2 checklist='["A, then B"]'"#
        );
        assert_eq!(
            render_line(call, &mcp),
            r#"create_task {"title": "Write notes", "labels": ["work", "home"], "done": true, "depth": 2, "checklist": ["A, then B"]}"#
        );
        // Items with spaces show as JSON, the form that keeps their commas.
        let spaced =
            r#"{{call:decide title="X" options=["Files", "SQLite"] consequences=["One file."]}}"#;
        assert_eq!(
            render_line(spaced, &command),
            r#"flumen decide title=X options=Files,SQLite consequences='["One file."]'"#
        );
        let ops = r#"{{call:edit_page note="Topics/Rust/Cards" ops=[{"op": "cards", "cards": [{"cloze": "A {{c1::Result}}."}]}]}}"#;
        assert_eq!(
            render_line(ops, &command),
            r#"flumen edit_page note=Topics/Rust/Cards ops='[{"op": "cards", "cards": [{"cloze": "A {{c1::Result}}."}]}]'"#
        );
        assert_eq!(
            render_line(ops, &mcp),
            r#"edit_page {"note": "Topics/Rust/Cards", "ops": [{"op": "cards", "cards": [{"cloze": "A {{c1::Result}}."}]}]}"#
        );
        let path = r#"{{call:create_page file="C:\\Users\\me\\a.md" markdown="Line 1\nLine 2"}}"#;
        assert_eq!(
            render_line(path, &mcp),
            r#"create_page {"file": "C:\\Users\\me\\a.md", "markdown": "Line 1\nLine 2"}"#
        );
        assert_eq!(
            render_line(
                r#"{{call:create_page markdown="@plan.md" folder=""}}"#,
                &command
            ),
            r#"flumen create_page markdown=@plan.md folder="""#
        );
        assert_eq!(
            render_line("{{call:browse depth=inf folder=+1}}", &mcp),
            r#"browse {"depth": "inf", "folder": "+1"}"#
        );
    }

    #[test]
    fn blocks_are_kept_or_dropped_whole_and_nest() {
        let text = "a\n<!-- only write -->\nb\n<!-- only trash -->\nc\n<!-- end -->\nd\n<!-- end -->\n\n<!-- only mcp -->\ne\n<!-- end -->\n\nf\r\n";
        let mut flavor = flavor(SkillVia::Command);
        assert_eq!(render_skill(text, &flavor), "a\nb\nc\nd\n\nf\n");
        flavor.trash = false;
        assert_eq!(render_skill(text, &flavor), "a\nb\nd\n\nf\n");
        flavor.can_write = false;
        assert_eq!(render_skill(text, &flavor), "a\n\nf\n");
        flavor.via = SkillVia::Mcp;
        assert_eq!(render_skill(text, &flavor), "a\n\ne\n\nf\n");
    }

    #[test]
    fn text_that_only_looks_like_a_mark_is_left_alone() {
        let flavor = flavor(SkillVia::Mcp);
        let line =
            "?? The capital of France is {{c1::Paris::a city}}, see `<!-- flumen:start -->`.";
        assert_eq!(render_line(line, &flavor), line);
        let pages = render_skill(
            include_str!("../../skill/flumen/rulebooks/pages.md"),
            &flavor,
        );
        assert!(pages.contains("`?? The capital of France is {{c1::Paris}}.`"));
        let setup = render_skill(
            include_str!("../../skill/flumen/rulebooks/setup.md"),
            &flavor,
        );
        assert!(setup.contains("`<!-- flumen:start -->`"));
    }

    #[test]
    fn a_bad_template_is_refused_with_its_line() {
        for (text, error) in [
            (
                "{{t:delete_note}}",
                "line 1: no tool is named \"delete_note\"",
            ),
            (
                "{{call:read}}\n{{call:remove note=x}}",
                "line 2: no tool is named \"remove\"",
            ),
            ("<!-- only write -->\nx", "a Write block is never closed"),
            ("x\n<!-- end -->", "line 2: <!-- end --> with no block open"),
            ("<!-- only admin -->", "line 1: no block is named \"admin\""),
            ("{{cmd}} help", "line 1: {{cmd}} outside a command block"),
            (
                "{{call:read note=\"a\\nb\"}}",
                "line 1: note: the command form",
            ),
            (
                "{{call:edit_page ops=[{\"with\": \"don't\"}]}}",
                "line 1: ops: JSON in the command form",
            ),
            ("{{call:read note=\"x\"", "line 1: a call mark's arguments"),
            (
                "{{call:read ops=[{\"a\": }]}}",
                "line 1: a JSON value doesn't parse",
            ),
            (
                "{{call:create_page folder=\"/\"}}",
                "line 1: folder: Git Bash rewrites",
            ),
        ] {
            let got = check_template(text).unwrap_err();
            assert!(got.starts_with(error), "{text:?} gave {got:?}");
        }
        assert!(
            check_template("<!-- only mcp -->\n{{call:read note=\"a\\nb\"}}\n<!-- end -->").is_ok()
        );
        assert!(check_template("<!-- only command -->\n{{cmd}} help\n<!-- end -->").is_ok());
    }

    /// What each file may take as served: `SKILL.md` and each
    /// rulebook 5,000 characters, the setup rulebook 3,000, with the
    /// command as Connect writes it when it is on `PATH`, `flumen`. A full
    /// path, when it isn't, adds its length to every call; that size is
    /// printed too.
    #[test]
    fn every_file_fits_its_budget_as_served_in_every_flavor() {
        // Each file's largest size: by `flumen`, by MCP, and by a full path.
        let mut largest: Vec<(&str, [usize; 3])> = Vec::new();
        for flavor in every_flavor() {
            for (path, text) in rendered_skill_files(&flavor) {
                let size = text.chars().count();
                let way = match (flavor.via, flavor.command.as_str()) {
                    (SkillVia::Mcp, _) => 1,
                    (SkillVia::Command, "flumen") => 0,
                    (SkillVia::Command, _) => 2,
                };
                let most = match path {
                    "rulebooks/setup.md" => 3_000,
                    _ => 5_000,
                };
                assert!(
                    way == 2 || size <= most,
                    "{path} is {size} characters in {flavor:?}"
                );
                let index = match largest.iter().position(|(p, _)| *p == path) {
                    Some(index) => index,
                    None => {
                        largest.push((path, [0; 3]));
                        largest.len() - 1
                    }
                };
                let sizes = &mut largest[index].1;
                sizes[way] = sizes[way].max(size);
            }
        }
        for (path, [command, mcp, full]) in largest {
            eprintln!("{path}: command {command}, mcp {mcp}, command by full path {full}");
        }
    }

    /// Rules the tools keep now, and calls that are gone, are in no file.
    #[test]
    fn no_file_teaches_what_the_tools_keep_or_a_call_that_is_gone() {
        for flavor in every_flavor() {
            for (path, text) in rendered_skill_files(&flavor) {
                for gone in [
                    "root_index",
                    "At the start of each task",
                    "first Flumen call",
                    "context first",
                    "flumen view",
                    "`view`",
                    "`view {",
                    "Look before you write",
                    "at least 200 wide",
                ] {
                    assert!(!text.contains(gone), "{path} says {gone:?} in {flavor:?}");
                }
            }
        }
    }

    #[test]
    fn the_one_call_jobs_follow_the_switches() {
        let all = flavor(SkillVia::Command);
        let jobs = one_call_jobs(&all, true);
        assert_eq!(jobs.lines().count(), 10, "{jobs}");
        assert!(
            jobs.contains(
                "- Read up to 10 notes: `flumen read note=AI/Projects/Flumen/Log,AI/Index`"
            )
        );
        let mcp = one_call_jobs(&flavor(SkillVia::Mcp), true);
        assert!(mcp.contains(
            r#"- The timer: `timer {"action": "start", "minutes": 25, "task": "Renew my passport"}`"#
        ));
        assert!(mcp.contains(
            r#"`create_page {"kind": "preference", "topic": "Rust", "rule": "Use anyhow in binaries."}`"#
        ));
        assert!(jobs.contains("- A Log line after you change project files:"));
        // The MCP instructions hold this list and stay within 4,096.
        eprintln!("MCP jobs: {} characters", mcp.chars().count());
        assert!(mcp.chars().count() <= 1_500, "{mcp}");
        let read_only = SkillFlavor {
            can_write: false,
            trash: false,
            tasks: false,
            ..all.clone()
        };
        let jobs = one_call_jobs(&read_only, true);
        assert!(
            !jobs.contains("note text=") && !jobs.contains("task="),
            "{jobs}"
        );
        assert!(jobs.contains("`flumen timer action=start minutes=25`"));
        let none = SkillFlavor {
            timer: false,
            ..read_only
        };
        assert_eq!(one_call_jobs(&none, false), "");
    }

    #[test]
    fn skill_md_has_what_apps_need_to_load_it() {
        let template = skill_files()[0].1.replace("\r\n", "\n");
        let lines = template.lines().count();
        assert!((40..=110).contains(&lines), "SKILL.md is {lines} lines");
        for flavor in every_flavor() {
            let skill = &rendered_skill_files(&flavor)[0].1;
            let front = skill
                .strip_prefix("---\nname: flumen\ndescription: ")
                .expect("frontmatter");
            let description = &front[..front.find('\n').unwrap()];
            assert!(description.len() <= 1024);
            assert!(!description.contains(['<', '>']));
            assert!(front[description.len()..].starts_with("\n---\n"));
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_quoted_command_is_quoted_once_and_powershell_is_told_about_it() {
        assert_eq!(command_word("flumen"), "flumen");
        assert_eq!(
            command_word(r#""C:/Program Files/Flumen/bin/flumen.exe""#),
            r#""C:/Program Files/Flumen/bin/flumen.exe""#
        );
        assert_eq!(
            command_word(r"C:\Program Files\Flumen\bin\flumen.exe"),
            r#""C:/Program Files/Flumen/bin/flumen.exe""#
        );
        assert_eq!(powershell_note("flumen"), None);
        assert_eq!(powershell_note("C:/PROGRA~1/Flumen/bin/flumen.exe"), None);
        let note = powershell_note(r#""C:/Program Files/Flumen/bin/flumen.exe""#).unwrap();
        assert!(
            note.contains(r#"`& "C:/Program Files/Flumen/bin/flumen.exe" help`"#),
            "{note}"
        );
        let mut flavor = SkillFlavor::for_settings(
            SkillVia::Command,
            &McpSettings::default(),
            r#""C:/Program Files/Flumen/bin/flumen.exe""#,
        );
        let skill = &rendered_skill_files(&flavor)[0].1;
        assert!(skill.contains("In PowerShell, put `& `"), "{skill}");
        assert!(!skill.contains(r#""""#), "quoted once");
        flavor.via = SkillVia::Mcp;
        assert!(
            !rendered_skill_files(&flavor)[0]
                .1
                .contains("PowerShell, put")
        );
    }

    /// Runs on both systems, as a template is mostly changed on Windows.
    #[test]
    fn on_a_mac_the_skill_names_no_windows() {
        let mut all: String = skill_files().iter().map(|(_, text)| *text).collect();
        for (windows, mac) in ON_A_MAC {
            assert!(all.contains(windows), "no file says {windows:?} any more");
            all = all.replace(windows, mac);
        }
        for (path, text) in skill_files() {
            let text = for_a_mac(text);
            for word in ["Windows", "PowerShell", "PC", "C:", "Ctrl", "tray"] {
                let line = text.lines().find(|line| line.contains(word));
                assert_eq!(line, None, "{path} says {word}");
            }
            for flavor in every_flavor() {
                let out = render_skill(&text, &flavor);
                assert!(!out.contains("{{t:") && !out.contains("{{call:"), "{path}");
            }
        }
        // An app is given the one for the system it runs on.
        let given = &rendered_skill_files(&flavor(SkillVia::Command))[0].1;
        assert_eq!(given.contains("PowerShell"), !cfg!(target_os = "macos"));
    }

    #[test]
    fn a_path_is_one_word_for_a_mac_s_shells() {
        assert_eq!(shell_word("/Applications/F.app/f"), "/Applications/F.app/f");
        assert_eq!(shell_word("/My Apps/f"), r#""/My Apps/f""#);
        assert_eq!(shell_word(r#"/a$b`c"d\e"#), r#""/a\$b\`c\"d\\e""#);
    }

    /// Every call the skill shows, run by the shells an AI app has on a Mac:
    /// the command is found, and gets each value as it was meant.
    #[cfg(target_os = "macos")]
    #[test]
    fn every_call_reaches_the_command_whole_from_a_mac_s_shells() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("flumen-shells-{}", std::process::id()));
        let dir = root.join("My $HOME `x` \"Apps\"");
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("flumen");
        std::fs::write(&program, "#!/bin/sh\nprintf '%s\\0' \"$@\" '=='\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let flavor = SkillFlavor {
            command: shell_word(&program.to_string_lossy()),
            ..flavor(SkillVia::Command)
        };
        let command = command_word(&flavor.command);

        let mut script = Vec::new();
        let mut meant = Vec::new();
        for (_, text) in skill_files() {
            let text = for_a_mac(&text.replace("\r\n", "\n"));
            for line in kept_lines(&text, &flavor) {
                for piece in pieces(line).unwrap() {
                    let Piece::Mark(mark @ Mark::Call(..)) = piece else {
                        continue;
                    };
                    script.push(mark.render(&flavor));
                    let Mark::Call(name, args) = mark else {
                        unreachable!()
                    };
                    meant.push(name.to_owned());
                    meant.extend(args.iter().map(|(key, value)| {
                        let value = match value {
                            Arg::Str(text) => text.clone(),
                            Arg::Literal(raw) => raw.clone(),
                            Arg::Json(raw) => match command_value(value) {
                                quoted if quoted.starts_with('\'') => raw.clone(),
                                list => list.trim_matches('"').to_owned(),
                            },
                        };
                        format!("{key}={value}")
                    }));
                    meant.push("==".to_owned());
                }
            }
        }
        assert!(script.len() > 40, "{} calls", script.len());
        // What SKILL.md says of line breaks and of an apostrophe.
        script.push(format!(r"{command} note text='## It'\''s\n- [ ] $5'"));
        meant.extend(["note", r"text=## It's\n- [ ] $5", "=="].map(str::to_owned));

        for (shell, args) in [("/bin/zsh", vec!["-f", "-c"]), ("/bin/bash", vec!["-c"])] {
            let out = std::process::Command::new(shell)
                .args(args)
                .arg(script.join("\n"))
                .current_dir(&root)
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{shell}");
            let got = String::from_utf8(out.stdout).unwrap();
            let got: Vec<&str> = got.split_terminator('\0').collect();
            assert_eq!(got, meant, "{shell}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_flavor_follows_the_settings() {
        let settings = McpSettings {
            notes_access: super::super::NotesAccess::ReadWrite,
            allow_tasks: true,
            allow_timer: false,
            allow_trash: true,
            ..McpSettings::default()
        };
        let flavor = SkillFlavor::for_settings(SkillVia::Mcp, &settings, "flumen");
        assert!(flavor.can_write && flavor.tasks && !flavor.timer);
        assert_eq!(flavor.trash, settings.can_trash());
    }
}
