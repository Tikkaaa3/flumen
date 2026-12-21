//! The common jobs in one call each: `note` (a quick note), `log` (an
//! entry in a project's Log), `decide` (the next numbered decision), and
//! `tick` (a checklist step done, with a step added beside it). Where each
//! goes and how it is named come from the `## Places` section, so an agent
//! never browses for it or numbers anything. A Log line gets its date and
//! the app's name from Flumen, and a decision, a ticked step, and a note
//! made by kind add their own Log line.

use flumen_model::{
    AiScope, Block, BlockId, BlockKind, Day, Document, FolderId, HeadingLevel, InsertAt, Layout,
    PREFERENCES_FOLDER, PageOp, ParsedBlock, PathError, SpaceId, link_title,
};
use serde_json::{Map, Value, json};

use super::cards::check_markdown_cards;
use super::create::{converted_json, note_error, page_blocks, title_arg};
use super::dates::{DateForm, form_in_preferences, leading_date};
use super::edit_page::{unescaped, unmarked};
use super::kinds::{decision_markdown, root_lines};
use super::places::{Places, Quick, naming_in, next_decision, places, project_places};
use super::{
    Call, Host, Reply, call_text, keep_after, load_visible, open_note, require_write, str_arg,
    tag_names, text,
};
use crate::shell::AppLibrary;

/// The tag a scratch note gets.
const SCRATCH: &str = "scratch";
/// How many checklist items an error about `step` names.
const ITEMS_SHOWN: usize = 8;
/// The longest a separator after a Log line's date may be, as `: `.
const SEPARATOR_MAX: usize = 4;

/// `field`'s text, which can't be empty.
fn needed<'a>(args: &'a Value, field: &str, what: &str) -> Result<&'a str, String> {
    match str_arg(args, field) {
        Some(value) if !value.trim().is_empty() => Ok(value),
        _ => Err(format!("{field}: it is empty; give {what}")),
    }
}

/// `{path}` and more, as one JSON text part. Paths name notes, so the
/// reply holds no id.
fn reply(lib: &AppLibrary, scope: &AiScope, id: SpaceId, more: Map<String, Value>) -> Vec<Value> {
    let mut out = Map::new();
    out.insert(
        "path".into(),
        json!(lib.ai_note_path(id, scope).unwrap_or_default()),
    );
    out.extend(more);
    text(Value::Object(out))
}

/// Markdown as blocks, its cards checked, with what the import changed.
async fn blocks_of<H: Host>(
    host: &mut H,
    field: &str,
    markdown: &str,
) -> Result<(Vec<ParsedBlock>, Vec<Value>), String> {
    let (blocks, notes) = page_blocks(host, markdown)
        .await
        .map_err(|why| format!("{field}: {why}"))?;
    check_markdown_cards(&blocks).map_err(|why| format!("{field}: {why}"))?;
    Ok((blocks, converted_json(Some(field), &notes)))
}

/// A page path inside `base`, as `Projects/Orbit` and `Log`; the name may
/// hold a folder of its own (`Notes/Log`).
fn split_page(call: &Call, base: &str, name: &str) -> (String, String) {
    let path = call.destination(base, name);
    let (folder, title) = path
        .rsplit_once('/')
        .expect("a destination always holds a folder");
    (folder.into(), title.into())
}

pub(super) async fn note<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let words = needed(args, "text", "the note's words")?;
    let title = title_arg(args, "title")?;
    let mut tags = tag_names(args, "tags")?;
    let project = host.lib(|lib| lib.ai_project(&call.scope));
    let places = places(host, call, project).await;
    let (blocks, converted) = blocks_of(host, "text", words).await?;
    let now = host.now();
    let scope = &call.scope;
    let date = super::day_text(host.today());
    let daily = call
        .workspace
        .as_ref()
        .is_some_and(|w| w.quick_mode == "daily")
        && title.is_none();
    let formatted = call.workspace.as_ref().and_then(|w| {
        if daily {
            let has_date = w.naming.get("quick").is_some_and(|p| p.contains("{date}"));
            return Some(if has_date {
                date.clone()
            } else {
                w.title("quick", &date, &date)
            });
        }
        if w.naming.contains_key("quick") || !w.capitalization.is_empty() {
            Some(w.title(
                "quick",
                title.unwrap_or_else(|| words.lines().next().unwrap_or(words)),
                &date,
            ))
        } else {
            None
        }
    });
    let title = formatted.as_deref().or(title);
    if daily && let Quick::Folder(folder) = &places.quick {
        let path = format!(
            "{folder}/{}",
            title.expect("a daily note always has a formatted title")
        );
        if let Some(id) = host.lib(|lib| find_log(lib, scope, &path))? {
            if !tags.is_empty() {
                return Err("daily note exists: set tags with organize".into());
            }
            load_visible(host, call, id).await?;
            super::keep_before(host, id);
            host.lib_mut(|lib| {
                lib.ai_apply_page_ops(
                    id,
                    scope,
                    None,
                    vec![PageOp::InsertBlocks {
                        at: InsertAt::End,
                        blocks,
                    }],
                    now,
                )
                .map_err(|e| note_error(e, "text"))
            })?;
            keep_after(host, call, id);
            return Ok(host.lib(|lib| reply(lib, scope, id, Map::new())));
        }
    }
    let (id, out) = host.lib_mut(|lib| -> Result<_, String> {
        let folder = match &places.quick {
            Quick::Scratch => None,
            Quick::Folder(path) => lib
                .ai_ensure_folder(path, scope, now)
                .map_err(|err| format!("text: quick notes go in {path}: {err}"))?,
        };
        if places.quick == Quick::Scratch {
            let scratch = flumen_model::parse_allowlist_tag(SCRATCH).expect("a tag name");
            if !tags.iter().any(|tag| tag.key() == scratch.key()) {
                tags.push(scratch);
            }
        }
        let (id, _) = lib
            .create_ai_page_in(title, blocks, folder, scope, &tags, now)
            .map_err(|err| note_error(err, "text"))?;
        let mut more = Map::new();
        let shown = super::shown_tags(lib, lib.space(id).expect("just made"), call.tag());
        if !shown.is_empty() {
            more.insert("tags".into(), json!(shown));
        }
        if !converted.is_empty() {
            more.insert("converted".into(), Value::Array(converted));
        }
        Ok((id, reply(lib, scope, id, more)))
    })?;
    keep_after(host, call, id);
    Ok(out)
}

/// Whether `block` is a list line: a Log entry, or a checklist item.
fn is_list(block: &Block) -> bool {
    matches!(
        block.kind(),
        BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Check { .. }
    )
}

/// The entries of a Log: its list lines at the top level.
fn entries(doc: &Document) -> Vec<&Block> {
    doc.iter()
        .map(|(block, _)| block)
        .filter(|block| is_list(block) && block.depth() == 0)
        .collect()
}

/// Where a new Log entry goes: before the first entry when the entries run
/// newest first (their dates say so), else after the last list line, or
/// at the end of a page with none.
fn log_place(doc: &Document) -> (InsertAt, &'static str) {
    let entries = entries(doc);
    if let [first, .., last] = entries.as_slice()
        && let (Some(newest), Some(oldest)) = (date_key(first.text()), date_key(last.text()))
        && newest > oldest
    {
        return (InsertAt::Before(first.id()), "top");
    }
    let last_line = doc
        .iter()
        .map(|(block, _)| block)
        .filter(|block| is_list(block))
        .last();
    match last_line {
        Some(block) => (InsertAt::After(block.id()), "end"),
        None => (InsertAt::End, "end"),
    }
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const MONTH_NAMES: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
/// The years a Log entry's date can name.
const YEARS: std::ops::RangeInclusive<u32> = 1900..=2199;

/// The date a Log entry starts with, as `(year, month, day)`: `2026-11-26`,
/// `26 Nov 2026`, `Nov 26, 2026`, `26.11.2026`, or `11/26/2026`. Only to
/// compare entries with, so a day-month mix-up between two dates of the
/// same form is the only thing that can go wrong.
pub(super) fn date_key(text: &str) -> Option<(u32, u32, u32)> {
    let head: String = text.trim().chars().take(24).collect();
    let words: Vec<String> = head
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | '-' | '/' | '.' | '(' | ')'))
        .filter(|word| !word.is_empty())
        .take(3)
        .map(str::to_lowercase)
        .collect();
    let [a, b, c] = words.as_slice() else {
        return None;
    };
    let num = |w: &str| w.parse::<u32>().ok();
    // A month is its whole name or its standard short name, as a word of
    // its own: "Decreased" is no December.
    let month = |w: &str| {
        MONTHS
            .iter()
            .zip(MONTH_NAMES)
            .position(|(short, long)| w == *short || w == long || (*short == "sep" && w == "sept"))
            .map(|ix| ix as u32 + 1)
    };
    let year = |w: &str| num(w).filter(|y| YEARS.contains(y) && w.len() == 4);
    let (year, month, day) = match (year(a), num(b), num(c)) {
        (Some(y), Some(m), Some(d)) => (y, m, d),
        _ => match (num(a), num(b), year(c)) {
            (Some(x), Some(y), Some(z)) => match (x > 12, y > 12) {
                (false, true) => (z, x, y),
                _ => (z, y, x),
            },
            (Some(d), None, Some(y)) => (y, month(b)?, d),
            (None, Some(d), Some(y)) => (y, month(a)?, d),
            _ => return None,
        },
    };
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some((year, month, day))
}

/// An entry's Markdown: `text` as a list line, its later lines inside it.
fn entry_markdown(text: &str) -> String {
    let text = text.trim();
    let listed = ["- ", "* ", "+ "].iter().any(|mark| text.starts_with(mark));
    let mut out = String::new();
    for (ix, line) in text.lines().enumerate() {
        match ix {
            0 if listed => out.push_str(line),
            0 => {
                out.push_str("- ");
                out.push_str(line);
            }
            _ => {
                out.push_str("\n  ");
                out.push_str(line);
            }
        }
    }
    out
}

/// How dates are written in a Log line: the form, and what follows the
/// date, as `: `.
pub(super) type DateStyle = (DateForm, String);

/// How the Log's newest dated line writes its date.
fn log_style(doc: &Document) -> Option<DateStyle> {
    let entries = entries(doc);
    let newest_first = log_place(doc).1 == "top";
    let style = |block: &&Block| -> Option<DateStyle> {
        let text = block.text().trim_start();
        let (form, used) = leading_date(text)?;
        // Only what separates: `#42` or `.gitignore` after it is the
        // entry's own text.
        let separator: String = text[used..]
            .chars()
            .take_while(|c| matches!(c, ' ' | ':' | '-' | '–' | '—' | '|'))
            .take(SEPARATOR_MAX)
            .collect();
        // A dash cut off from its space would join the next words.
        let separator = match separator.trim_end().len() < separator.len() {
            true => separator,
            false => separator.trim_end_matches(['-', '–', '—']).to_owned(),
        };
        Some((
            form,
            match separator.is_empty() {
                true => " ".into(),
                false => separator,
            },
        ))
    };
    match newest_first {
        true => entries.iter().find_map(style),
        false => entries.iter().rev().find_map(style),
    }
}

/// The date form an Always line asks for ("Write dates like 27 Nov
/// 2026"), else ISO.
pub(super) async fn preferred_form<H: Host>(host: &mut H, call: &Call) -> DateForm {
    if !call.settings.notes_access.can_read() {
        return DateForm::Iso;
    }
    let needed: Vec<SpaceId> = host.lib(|lib| {
        lib.ai_context_notes(&call.scope)
            .into_iter()
            .filter(|note| lib.needs_document(*note))
            .collect()
    });
    for note in needed {
        let _ = host.load(note).await;
    }
    let always = host.lib(|lib| call.ai_context(lib).always);
    super::dates::configured(&always)
        .or_else(|| form_in_preferences(always.iter().map(String::as_str)))
        .unwrap_or_default()
}

/// The user's dates: as the Log's newest dated line writes them, else as
/// an Always line says, else ISO, followed by `: `.
async fn date_style<H: Host>(host: &mut H, call: &Call, log: Option<SpaceId>) -> DateStyle {
    let from_log = log.and_then(|id| host.lib(|lib| lib.document(id).and_then(log_style)));
    let preferred = preferred_form(host, call).await;
    if matches!(preferred, DateForm::Regional { .. }) {
        return (
            preferred,
            from_log.map(|s| s.1).unwrap_or_else(|| ": ".into()),
        );
    }
    match from_log {
        Some(style) => style,
        None => (preferred, ": ".into()),
    }
}

/// Whether a line already ends with the app's name in brackets, as
/// `(Claude Code)` or `(2026-11-27, Claude Code)`.
fn names_app(line: &str, app: &str) -> bool {
    let line = line.trim_end().trim_end_matches('.').trim_end();
    let Some(open) = line.rfind('(') else {
        return false;
    };
    line.ends_with(')') && line[open..].to_lowercase().contains(&app.to_lowercase())
}

/// A Log line from what happened: today's date in front, unless it
/// already starts with a date, and ` (<app>)` at the end of its first
/// line, unless it names the app there.
pub(super) fn log_line(words: &str, style: &DateStyle, today: Day, app: &str) -> String {
    let text = words.trim();
    let text = ["- ", "* ", "+ "]
        .iter()
        .find_map(|mark| text.strip_prefix(mark))
        .unwrap_or(text)
        .trim_start();
    let (first, rest) = match text.split_once('\n') {
        Some((first, rest)) => (first.trim_end(), Some(rest)),
        None => (text, None),
    };
    let dated = leading_date(first).is_some() || date_key(first).is_some();
    let mut line = match dated {
        true => first.to_owned(),
        false => format!("{}{}{first}", style.0.write(today), style.1),
    };
    if !names_app(&line, app) {
        line.push_str(&format!(" ({app})"));
    }
    match rest {
        Some(rest) => format!("{line}\n{rest}"),
        None => line,
    }
}

/// What a Log write did.
pub(super) struct Logged {
    /// The Log's path.
    pub path: String,
    /// The line as it was written.
    pub entry: String,
    /// The Log was made for it.
    pub made: bool,
    pub converted: Vec<Value>,
}

/// The Log of the project at `base`, when the call sees one. Several is
/// an error, not a reason to make another.
fn find_log(lib: &AppLibrary, scope: &AiScope, path: &str) -> Result<Option<SpaceId>, String> {
    match lib.ai_resolve_note(path, scope) {
        Ok(id) => Ok(Some(id)),
        Err(err @ PathError::Several { .. }) => Err(format!("project: {err}")),
        Err(_) => Ok(None),
    }
}

/// Adds `words` as a line of the Log of the project at `base`, with its
/// date and the app's name, making the Log when there is none.
async fn write_log<H: Host>(
    host: &mut H,
    call: &Call,
    base: &str,
    places: &Places,
    words: &str,
) -> Result<Logged, String> {
    let (folder_path, title) = split_page(call, base, &places.log);
    let path = format!("{folder_path}/{title}");
    let scope = &call.scope;
    let existing = host.lib(|lib| find_log(lib, scope, &path))?;
    if let Some(id) = existing {
        load_visible(host, call, id).await?;
    }
    let style = date_style(host, call, existing).await;
    let today = host.today();
    let line = log_line(words, &style, today, &call.client.app_name);
    let (blocks, converted) = blocks_of(host, "text", &entry_markdown(&line)).await?;
    let now = host.now();
    let entry_text = |lib: &AppLibrary, id: SpaceId, added: &[BlockId]| {
        let doc = lib.document(id)?;
        let first = added.first().and_then(|block| doc.block(*block))?;
        Some(first.text().to_owned())
    };
    let Some(id) = existing else {
        // No Log yet: one is made with its heading and this entry.
        let mut page = vec![ParsedBlock::plain(
            BlockKind::Heading(flumen_model::HeadingLevel::One),
            title.clone(),
        )];
        page.extend(blocks);
        let logged = host.lib_mut(|lib| -> Result<_, String> {
            let folder = lib
                .ai_ensure_folder(&folder_path, scope, now)
                .map_err(|err| format!("project: {err}"))?;
            let (id, block_ids) = lib
                .create_ai_page_in(Some(&title), page, folder, scope, &[], now)
                .map_err(|err| note_error(err, "project"))?;
            Ok((
                id,
                Logged {
                    path: lib.ai_note_path(id, scope).unwrap_or_default(),
                    entry: entry_text(lib, id, &block_ids[1..]).unwrap_or_default(),
                    made: true,
                    converted,
                },
            ))
        })?;
        keep_after(host, call, logged.0);
        return Ok(logged.1);
    };
    let logged = host.lib_mut(|lib| -> Result<_, String> {
        let doc = lib.document(id).ok_or_else(super::gone)?;
        if doc.layout() != Layout::Pages {
            return Err(format!(
                "project: \"{path}\" is a note space, not a page; the Log must be a page"
            ));
        }
        let (at, _) = log_place(doc);
        let edits = lib
            .ai_apply_page_ops(
                id,
                scope,
                None,
                vec![PageOp::InsertBlocks { at, blocks }],
                now,
            )
            .map_err(|err| note_error(err, "text"))?;
        Ok(Logged {
            path: lib.ai_note_path(id, scope).unwrap_or_default(),
            entry: entry_text(lib, id, &edits.added).unwrap_or_default(),
            made: false,
            converted,
        })
    })?;
    keep_after(host, call, id);
    Ok(logged)
}

pub(super) async fn log<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    if call.workspace.as_ref().is_some_and(|w| w.logging == "off") {
        return Err("Workspace logging is off".into());
    }
    require_write(&call.settings)?;
    let words = needed(
        args,
        "text",
        "what happened, such as \"Saved the sync plan\"",
    )?;
    let named = str_arg(args, "project");
    let (base, places) = if named.is_none()
        && call
            .workspace
            .as_ref()
            .is_some_and(|w| w.logging == "central")
    {
        (call.home.clone(), places(host, call, None).await)
    } else {
        let (_, base, places) = project_places(host, call, named).await?;
        (base, places)
    };
    let logged = write_log(host, call, &base, &places, words).await?;
    let mut out = json!({ "path": logged.path, "entry": logged.entry });
    if logged.made {
        out["made"] = json!(true);
    }
    if !logged.converted.is_empty() {
        out["converted"] = Value::Array(logged.converted);
    }
    Ok(text(out))
}

/// Adds one line to `project`'s Log for work a tool just did, in Flumen or
/// on a note space: `what` is what happened, such as `Saved the plan
/// [[Projects/Flumen/Plans/Sync plan|Sync plan]].`, and the date and the
/// app's name are added as `log` adds them. For the diagram tools too.
pub(super) async fn log_for<H: Host>(
    host: &mut H,
    call: &Call,
    project: FolderId,
    what: &str,
) -> Result<Logged, String> {
    let places = places(host, call, Some(project)).await;
    let base = host.lib(|lib| lib.folder_path(project));
    write_log(host, call, &base, &places, what).await
}

/// `log_for`, unless the call says `log: false`, with what it did in the
/// reply's fields: `logged: true`, or `logged: false` and why.
pub(super) async fn auto_log<H: Host>(
    host: &mut H,
    call: &Call,
    args: &Value,
    project: Option<FolderId>,
    what: &str,
    out: &mut Map<String, Value>,
) {
    if call.workspace.as_ref().is_some_and(|w| {
        w.logging == "off"
            || w.logging == "manual" && args.get("log").and_then(Value::as_bool) != Some(true)
    }) {
        return;
    }
    if args.get("log").and_then(Value::as_bool) == Some(false) {
        return;
    }
    let Some(project) = project else {
        return;
    };
    match log_for(host, call, project, what).await {
        Ok(_) => {
            out.insert("logged".into(), json!(true));
        }
        Err(why) => {
            out.insert("logged".into(), json!(false));
            out.insert("log_error".into(), json!(why));
        }
    }
}

/// A note as a Log line links it: `[[path|title]]`, which keeps every
/// character of both as written. A path or title such a link can't hold
/// (a bracket, a `|` in the path, a line break) is the title in quotes,
/// escaped, so it still reads as written.
pub(super) fn link_to(lib: &AppLibrary, scope: &AiScope, id: SpaceId) -> String {
    let path = lib.ai_note_path(id, scope).unwrap_or_default();
    let title = lib.space(id).map(link_title).unwrap_or_default();
    let linkable = !path.contains(['[', ']', '|', '\n'])
        && !title.contains(['[', ']', '\n'])
        && !path.trim().is_empty()
        && !title.trim().is_empty();
    match linkable {
        true => format!("[[{path}|{title}]]"),
        false => format!("\"{}\"", literal(&title)),
    }
}

/// `text` with every character inline Markdown would read escaped, so a
/// tool's own words in a line (a step's text, a title) come out as
/// written.
pub(super) fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut last = None;
    while let Some(ch) = chars.next() {
        // `==` would read back as a highlight.
        let paired = ch == '=' && (last == Some('=') || chars.peek() == Some(&'='));
        if paired || matches!(ch, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '~') {
            out.push('\\');
        }
        out.push(ch);
        last = Some(ch);
    }
    out
}

/// The project a note is in: the connection's when it holds the note,
/// else the folder in the projects folder the note sits in.
pub(super) fn project_of(
    lib: &AppLibrary,
    scope: &AiScope,
    note: SpaceId,
    projects: &str,
) -> Option<FolderId> {
    let folder = lib.space_folder(note)?;
    if let Some(project) = lib.ai_project(scope)
        && lib.folder_within(folder, project)
    {
        return Some(project);
    }
    let mut at = Some(folder);
    let mut steps = 0;
    while let Some(id) = at {
        let parent = lib.folder(id).and_then(|f| f.parent());
        if let Some(parent) = parent
            && lib.folder_path(parent).eq_ignore_ascii_case(projects)
        {
            return Some(id);
        }
        at = parent;
        steps += 1;
        if steps > flumen_model::AI_PATH_DEPTH_MAX + 64 {
            return None;
        }
    }
    None
}

pub(super) async fn decide<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let title = needed(
        args,
        "title",
        "what was decided, in a few words, without a number",
    )?
    .trim();
    let (project, base, places) = project_places(host, call, str_arg(args, "project")).await?;
    let formatted = call
        .workspace
        .as_ref()
        .map(|w| w.title("decision", title, &super::day_text(host.today())));
    let title = formatted.as_deref().unwrap_or(title);
    let destination = call.destination(&base, &places.decisions);
    let language = call.language("decision", &destination);
    let lines = root_lines(host, call, language).await;
    let (log_folder, log_title) = split_page(call, &base, &places.log);
    let log_path = format!("{log_folder}/{log_title}");
    let log_note = host.lib(|lib| find_log(lib, &call.scope, &log_path).ok().flatten());
    if let Some(log) = log_note {
        let _ = load_visible(host, call, log).await;
    }
    let style = date_style(host, call, log_note).await;
    let today = host.today();
    let l = language
        .map(super::locale::labels)
        .unwrap_or_else(|| super::locale::current(host, call));
    let status = str_arg(args, "status")
        .map(str::trim)
        .filter(|status| !status.is_empty())
        .unwrap_or(l.accepted);
    let status_line = format!("{}: {status}, {}.", l.status, style.0.write(today));
    let markdown = decision_markdown(call.workspace.as_ref().and_then(|w|w.templates.get("decision")).map(String::as_str),args, &lines, &status_line).ok_or_else(|| {
        format!(
            "decision: give what was decided, as in {}",
            call_text(
                call,
                "decide",
                json!({ "title": title, "context": "Why it came up.", "decision": "What was decided." })
            )
        )
    })?;
    let (blocks, converted) = blocks_of(host, "markdown", &markdown).await?;
    let path = call.destination(&base, &places.decisions);
    let scope = &call.scope;
    let now = host.now();
    let (id, mut more) = host.lib_mut(|lib| -> Result<_, String> {
        let folder: Option<FolderId> = lib
            .ai_ensure_folder(&path, scope, now)
            .map_err(|err| format!("project: {err}"))?;
        let naming = &naming_in(lib, scope, folder, &places);
        let mut more = Map::new();
        let full_title = match naming.carries_number(title) {
            true => {
                more.insert(
                    "numbered".into(),
                    json!("the title's own number was used as given; give the title alone and Flumen numbers it"),
                );
                title.to_owned()
            }
            false => {
                let number = next_decision(lib, scope, folder, naming);
                more.insert("number".into(), json!(naming.label(number)));
                naming.title(number, title)
            }
        };
        let (id, _) = lib
            .create_ai_page_in(Some(&full_title), blocks, folder, scope, &[], now)
            .map_err(|err| note_error(err, "project"))?;
        if !converted.is_empty() {
            more.insert("converted".into(), Value::Array(converted));
        }
        Ok((id, more))
    })?;
    keep_after(host, call, id);
    let link = host.lib(|lib| link_to(lib, scope, id));
    let what = if l.code == "en" {
        format!("Decided {link}.")
    } else {
        format!("{}: {link}", l.decision[2])
    };
    auto_log(host, call, args, Some(project), &what, &mut more).await;
    Ok(host.lib(|lib| reply(lib, scope, id, more)))
}

/// The checklist item `step` names: its text exactly (marks and
/// backslashes taken off), then ignoring case, then the one item that
/// holds it. Several at any of those is an error that lists them.
fn find_step(doc: &Document, step: &str, path: &str) -> Result<BlockId, String> {
    let items: Vec<&Block> = doc
        .iter()
        .map(|(block, _)| block)
        .filter(|block| matches!(block.kind(), BlockKind::Check { .. }))
        .collect();
    if items.is_empty() {
        return Err(format!(
            "note: \"{path}\" has no checklist items; give note, the page whose step this is"
        ));
    }
    let wanted = unescaped(&unmarked(step)).trim().to_owned();
    if wanted.is_empty() {
        return Err("step: it holds only Markdown marks; give the item's text".into());
    }
    let lower = wanted.to_lowercase();
    let tries: [&dyn Fn(&str) -> bool; 3] = [
        &|text| text.trim() == wanted,
        &|text| text.trim().to_lowercase() == lower,
        &|text| text.to_lowercase().contains(&lower),
    ];
    let quote = |blocks: &[&Block], ids: bool| {
        blocks
            .iter()
            .take(ITEMS_SHOWN)
            .map(|block| match ids {
                true => format!("{:?} (block {})", block.text(), block.id()),
                false => format!("{:?}", block.text()),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    for matches in tries {
        let hits: Vec<&Block> = items
            .iter()
            .copied()
            .filter(|block| matches(block.text()))
            .collect();
        match hits.as_slice() {
            [] => continue,
            [only] => return Ok(only.id()),
            many => {
                // Items with the same text can only be told apart by id.
                let same = many
                    .iter()
                    .all(|block| block.text().trim() == many[0].text().trim());
                let how = match same {
                    true => "give block, the id of the one to tick",
                    false => "give one's whole text, or block, its id",
                };
                return Err(format!(
                    "step: {} checklist items in \"{path}\" match {wanted:?}: {}; {how}",
                    many.len(),
                    quote(many, true)
                ));
            }
        }
    }
    Err(format!(
        "step: no checklist item in \"{path}\" matches {wanted:?}; its items are {}",
        quote(&items, false)
    ))
}

/// The checklist item whose block id is `raw`.
fn step_by_id(doc: &Document, raw: &str, path: &str) -> Result<BlockId, String> {
    BlockId::parse_str(raw.trim())
        .filter(|id| {
            doc.block(*id)
                .is_some_and(|block| matches!(block.kind(), BlockKind::Check { .. }))
        })
        .ok_or_else(|| {
            format!(
                "block: no checklist item {raw:?} is in \"{path}\"; give step, its text, or an id a read with blocks: true lists"
            )
        })
}

/// A new unticked item from `field`'s text, at `depth` like the item it
/// goes beside.
async fn new_item<H: Host>(
    host: &mut H,
    field: &str,
    raw: &str,
    depth: u8,
) -> Result<ParsedBlock, String> {
    let words = unmarked(raw);
    if words.trim().is_empty() || words.contains(['\n', '\r']) {
        return Err(format!("{field}: give the new step as one line of text"));
    }
    let (mut blocks, _) = blocks_of(host, field, &format!("- [ ] {}", words.trim())).await?;
    match (blocks.len(), blocks.first().map(|b| b.kind)) {
        (1, Some(BlockKind::Check { .. })) => {
            let mut item = blocks.remove(0);
            item.depth = depth;
            Ok(item)
        }
        _ => Err(format!("{field}: give the new step as one line of text")),
    }
}

pub(super) async fn tick<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let by_id = str_arg(args, "block");
    let step = match (by_id, str_arg(args, "step")) {
        (Some(_), Some(_)) => return Err("step: give step or block, not both".into()),
        (Some(_), None) => "",
        (None, _) => needed(args, "step", "the checklist item's text, or block, its id")?,
    };
    let done = args.get("done").and_then(Value::as_bool).unwrap_or(true);
    let scope = &call.scope;
    let root = places(host, call, None).await;
    let (note, project) = match str_arg(args, "note") {
        Some(raw) => {
            // A project named for the Log line is checked before anything
            // is ticked, so a typo is never a tick without its line.
            let named = match str_arg(args, "project") {
                Some(project) => Some(
                    host.lib(|lib| {
                        super::places::project_folder(lib, call, &root.projects, Some(project))
                    })
                    .map_err(|why| {
                        let mut fixed = json!({ "note": raw, "step": step });
                        if let Some(block) = by_id {
                            fixed = json!({ "note": raw, "block": block });
                        }
                        format!(
                            "{why}; give a project that exists, or leave project out to log in the note's own project: {}",
                            call_text(call, "tick", fixed)
                        )
                    })?,
                ),
                None => None,
            };
            let note = open_note(host, call, "note", raw).await?;
            let project =
                named.or_else(|| host.lib(|lib| project_of(lib, scope, note, &root.projects)));
            (note, project)
        }
        None => {
            let (project, base, places) =
                project_places(host, call, str_arg(args, "project")).await?;
            let (folder, title) = split_page(call, &base, &places.roadmap);
            let path = format!("{folder}/{title}");
            let found = host.lib(|lib| lib.ai_resolve_note(&path, scope));
            let id = found.map_err(|_| {
                format!(
                    "note: the project has no {title} page at \"{path}\"; give note, the page with the checklist, as in {}",
                    call_text(call, "tick", json!({ "step": step, "note": "<the page's path>" }))
                )
            })?;
            load_visible(host, call, id).await?;
            (id, Some(project))
        }
    };
    let (block, depth, was, item_text) = host.lib(|lib| -> Result<_, String> {
        let path = lib.ai_note_path(note, scope).ok_or_else(super::gone)?;
        let real = lib.document(note).ok_or_else(super::gone)?;
        // Its steps as this agent reads them: a link's words never name a
        // note it can't see, in a refusal or in the Log.
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let shown = real.hiding_links(&hidden);
        let doc = shown.as_ref().unwrap_or(real);
        if doc.layout() != Layout::Pages {
            return Err(format!(
                "note: \"{path}\" is a note space; tick changes a page's checklist"
            ));
        }
        let block = match by_id {
            Some(raw) => step_by_id(doc, raw, &path)?,
            None => find_step(doc, step, &path)?,
        };
        let item = doc.block(block).ok_or_else(super::gone)?;
        let was = matches!(item.kind(), BlockKind::Check { done: true });
        Ok((block, item.depth(), was, item.text().trim().to_owned()))
    })?;
    let mut ops = vec![PageOp::UpdateBlock {
        block_id: block,
        kind: None,
        markdown: None,
        done: Some(done),
        lang: None,
    }];
    let mut adds = vec![];
    for (field, after) in [("add_after", true), ("add_before", false)] {
        if let Some(raw) = str_arg(args, field) {
            // The new step's text, not the step being ticked: the same
            // text would add a copy of it.
            let words = unescaped(&unmarked(raw));
            if words.trim().to_lowercase() == item_text.to_lowercase() {
                return Err(format!(
                    "{field}: it is the ticked step's own text, {item_text:?}; {field} is the text of a new step to add, so leave it out to only tick"
                ));
            }
            let item = new_item(host, field, raw, depth).await?;
            let at = match after {
                true => InsertAt::After(block),
                false => InsertAt::Before(block),
            };
            ops.push(PageOp::InsertBlocks {
                at,
                blocks: vec![item],
            });
            adds.push(if after { "after" } else { "before" });
        }
    }
    let now = host.now();
    let (mut more, added_texts) = host.lib_mut(|lib| -> Result<_, String> {
        let edits = lib
            .ai_apply_page_ops(note, scope, None, ops, now)
            .map_err(|err| note_error(err, "step"))?;
        let doc = lib.document(note).ok_or_else(super::gone)?;
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let text_of = |id: BlockId| {
            doc.block(id)
                .map(|b| flumen_model::hide_links(b.text(), b.marks(), &hidden).into_owned())
        };
        let mut more = Map::new();
        more.insert(
            "item".into(),
            json!({ "text": text_of(block), "done": done, "was_done": was }),
        );
        let added: Vec<Value> = edits
            .added
            .iter()
            .zip(&adds)
            .map(|(id, at)| json!({ "text": text_of(*id), "done": false, "at": at }))
            .collect();
        let texts: Vec<String> = edits.added.iter().filter_map(|id| text_of(*id)).collect();
        match added.len() {
            0 => {}
            1 => {
                more.insert("added".into(), added[0].clone());
            }
            _ => {
                more.insert("added".into(), Value::Array(added));
            }
        }
        Ok((more, texts))
    })?;
    keep_after(host, call, note);
    // A step whose state didn't change, and no new step, is no news.
    if was != done || !added_texts.is_empty() {
        let l = super::locale::current(host, call);
        let what = host.lib(|lib| {
            if l.code != "en" {
                let state = if done { "☑" } else { "☐" };
                let mut line = format!(
                    "{}: {} {state} {}",
                    l.update,
                    link_to(lib, scope, note),
                    literal(&item_text)
                );
                for added in &added_texts {
                    line.push_str(&format!(" + {}", literal(added)));
                }
                return line;
            }
            let verb = match (was, done) {
                (false, true) => "Ticked",
                (true, false) => "Unticked",
                _ => "Changed",
            };
            let mut what = format!(
                "{verb} {} in {}",
                literal(&item_text),
                link_to(lib, scope, note)
            );
            if !added_texts.is_empty() {
                let added: Vec<String> = added_texts.iter().map(|t| literal(t)).collect();
                what.push_str(&format!("; added {}", added.join(", ")));
            }
            what.push('.');
            what
        });
        auto_log(host, call, args, project, &what, &mut more).await;
    }
    Ok(host.lib(|lib| reply(lib, scope, note, more)))
}

/// Where a milestone is on a Roadmap page: its heading and the last block
/// of its section, the steps it holds by their words, and the heading
/// level milestones have there.
struct Milestone {
    found: bool,
    last: Option<BlockId>,
    steps: Vec<(String, BlockId, bool)>,
    level: HeadingLevel,
}

/// A step's words to tell it again: without marks, escapes, or case.
fn step_key(text: &str) -> String {
    unescaped(&unmarked(text)).trim().to_lowercase()
}

fn milestone_in(doc: &Document, name: &str) -> Milestone {
    let level_of = |block: &Block| match block.kind() {
        BlockKind::Heading(level) => Some(level),
        _ => None,
    };
    let rank = |level: HeadingLevel| match level {
        HeadingLevel::One => 1,
        HeadingLevel::Two => 2,
        HeadingLevel::Three => 3,
    };
    let blocks: Vec<&Block> = doc.iter().map(|(block, _)| block).collect();
    // Milestones are the headings a checklist item comes right after.
    let level = blocks
        .windows(2)
        .filter(|pair| matches!(pair[1].kind(), BlockKind::Check { .. }))
        .filter_map(|pair| level_of(pair[0]))
        .next_back()
        .unwrap_or(HeadingLevel::Two);
    let wanted = step_key(name);
    let mut out = Milestone {
        found: false,
        last: None,
        steps: vec![],
        level,
    };
    let Some(start) = blocks
        .iter()
        .position(|block| level_of(block).is_some() && step_key(block.text()) == wanted)
    else {
        return out;
    };
    let own = rank(level_of(blocks[start]).unwrap_or(level));
    out.found = true;
    out.last = Some(blocks[start].id());
    for block in &blocks[start + 1..] {
        if level_of(block).is_some_and(|level| rank(level) <= own) {
            break;
        }
        out.last = Some(block.id());
        if let BlockKind::Check { done } = block.kind() {
            out.steps.push((step_key(block.text()), block.id(), done));
        }
    }
    out
}

/// A milestone and its steps on the project's Roadmap, which is made when
/// there is none. A new milestone goes at the end, a heading and its
/// checklist; steps for one already there go at the end of its section,
/// and a step it holds is ticked when given done, never added twice.
pub(super) async fn roadmap<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let example = || {
        call_text(
            call,
            "create_page",
            json!({ "kind": "roadmap", "milestone": "M2. Sync", "steps": ["[x] Pick a format", "Upload changes"] }),
        )
    };
    let others = ["folder", "markdown", "file", "if_exists", "tags"];
    let parts = super::kinds::KIND_FIELDS
        .into_iter()
        .filter(|f| *f != "steps");
    for field in others.into_iter().chain(parts) {
        if args.get(field).is_some() {
            return Err(format!(
                "{field}: a roadmap milestone takes milestone and steps, and Flumen puts it on the project's Roadmap; as in {}",
                example()
            ));
        }
    }
    let name = str_arg(args, "milestone")
        .or_else(|| str_arg(args, "title"))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("milestone: give the milestone's name, as in {}", example()))?;
    if name.contains(['\n', '\r']) {
        return Err("milestone: give its name as one line".into());
    }
    let steps = super::kinds::checklist_items(args, "steps");
    let (project, base, places) = project_places(host, call, str_arg(args, "project")).await?;
    let (folder_path, title) = split_page(call, &base, &places.roadmap);
    let path = format!("{folder_path}/{title}");
    let scope = &call.scope;
    let existing = host.lib(|lib| find_log(lib, scope, &path))?;
    if let Some(id) = existing {
        load_visible(host, call, id).await?;
    }
    let at = match existing {
        Some(id) => Some(host.lib(|lib| -> Result<Milestone, String> {
            let doc = lib.document(id).ok_or_else(super::gone)?;
            if doc.layout() != Layout::Pages {
                return Err(format!(
                    "note: \"{path}\" is a note space; a Roadmap is a page"
                ));
            }
            Ok(milestone_in(doc, name))
        })?),
        None => None,
    };
    // The steps to add, and the ones held to tick.
    let mut lines = vec![];
    let mut ticks = vec![];
    let mut already = 0;
    let mut seen: Vec<String> = vec![];
    for (line, words, done) in &steps {
        let key = step_key(words);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key.clone());
        let held = at
            .as_ref()
            .and_then(|at| at.steps.iter().find(|(text, _, _)| *text == key));
        match held {
            Some((_, id, false)) if *done => ticks.push(*id),
            Some(_) => already += 1,
            None => lines.push(line.clone()),
        }
    }
    let found = at.as_ref().is_some_and(|at| at.found);
    let level = at.as_ref().map_or(HeadingLevel::Two, |at| at.level);
    let hashes = match level {
        HeadingLevel::One => "#",
        HeadingLevel::Two => "##",
        HeadingLevel::Three => "###",
    };
    let markdown = match found {
        true => lines.join("\n"),
        false => format!("{hashes} {}\n\n{}", literal(name), lines.join("\n")),
    };
    let blocks = match markdown.trim().is_empty() {
        true => vec![],
        false => blocks_of(host, "steps", &markdown).await?.0,
    };
    let now = host.now();
    let added = lines.len();
    let mut more = Map::new();
    more.insert("milestone".into(), json!(name));
    let id = host.lib_mut(|lib| -> Result<SpaceId, String> {
        match existing {
            Some(id) => {
                let mut ops: Vec<PageOp> = ticks
                    .iter()
                    .map(|block| PageOp::UpdateBlock {
                        block_id: *block,
                        kind: None,
                        markdown: None,
                        done: Some(true),
                        lang: None,
                    })
                    .collect();
                if !blocks.is_empty() {
                    let at = match (found, at.as_ref().and_then(|at| at.last)) {
                        (true, Some(last)) => InsertAt::After(last),
                        _ => InsertAt::End,
                    };
                    ops.push(PageOp::InsertBlocks { at, blocks });
                }
                if !ops.is_empty() {
                    lib.ai_apply_page_ops(id, scope, None, ops, now)
                        .map_err(|err| note_error(err, "steps"))?;
                }
                Ok(id)
            }
            None => {
                let folder = lib
                    .ai_ensure_folder(&folder_path, scope, now)
                    .map_err(|err| format!("project: {err}"))?;
                let (id, _) = lib
                    .create_ai_page_in(Some(&title), blocks, folder, scope, &[], now)
                    .map_err(|err| note_error(err, "steps"))?;
                more.insert("made".into(), json!(true));
                Ok(id)
            }
        }
    })?;
    keep_after(host, call, id);
    more.insert("added".into(), json!(added));
    if !ticks.is_empty() {
        more.insert("ticked".into(), json!(ticks.len()));
    }
    if already > 0 {
        more.insert("already".into(), json!(already));
    }
    if !found || added > 0 || !ticks.is_empty() {
        let l = super::locale::current(host, call);
        let what = host.lib(|lib| {
            let link = link_to(lib, scope, id);
            if l.code != "en" {
                return format!(
                    "{}: {} · {} +{added} ☑ {} · {link}",
                    l.kinds[4],
                    literal(name),
                    l.plan[1],
                    ticks.len()
                );
            }
            let steps = match added {
                1 => "1 step".to_owned(),
                n => format!("{n} steps"),
            };
            match found {
                false => format!("Added the milestone {} ({steps}) to {link}.", literal(name)),
                true if added > 0 => format!("Added {steps} to {} in {link}.", literal(name)),
                true => format!("Ticked steps of {} in {link}.", literal(name)),
            }
        });
        auto_log(host, call, args, Some(project), &what, &mut more).await;
    }
    Ok(host.lib(|lib| reply(lib, scope, id, more)))
}

/// A preference line's words, to tell a line already saved: without its
/// list mark, the bracket of its date and app at the end, a last full
/// stop, and case.
fn preference_core(line: &str) -> String {
    let line = line.trim();
    let line = ["- ", "* ", "+ "]
        .iter()
        .find_map(|mark| line.strip_prefix(mark))
        .unwrap_or(line)
        .trim();
    let line = match (line.ends_with(')'), line.rfind(" (")) {
        (true, Some(open)) => &line[..open],
        _ => line,
    };
    line.trim().trim_end_matches('.').trim().to_lowercase()
}

/// A preference call as it should be made, for a refusal to show.
fn preference_example(call: &Call, topic: &str, rule: &str) -> String {
    call_text(
        call,
        "create_page",
        json!({ "kind": "preference", "topic": topic, "rule": rule }),
    )
}

/// The rules a preference call gives: `rule`, one line, or `rules`, a
/// list; each without a list mark, and none empty.
fn preference_rules(call: &Call, args: &Value) -> Result<Vec<String>, String> {
    let example = || preference_example(call, "Rust", "Use anyhow for errors in binaries.");
    let raw: Vec<(&str, String)> = match (args.get("rule"), args.get("rules")) {
        (Some(_), Some(_)) => return Err("rules: give rule or rules, not both".into()),
        (Some(Value::String(rule)), None) => vec![("rule", rule.clone())],
        (None, Some(Value::Array(list))) => list
            .iter()
            .map(|item| ("rules", item.as_str().unwrap_or_default().to_owned()))
            .collect(),
        (None, Some(Value::String(rule))) => vec![("rules", rule.clone())],
        _ => {
            return Err(format!(
                "rule: give the preference in one line, as in {}",
                example()
            ));
        }
    };
    let mut rules = vec![];
    for (field, rule) in raw {
        let rule = rule.trim();
        let rule = ["- ", "* ", "+ "]
            .iter()
            .find_map(|mark| rule.strip_prefix(mark))
            .unwrap_or(rule)
            .trim();
        if rule.is_empty() {
            return Err(format!(
                "{field}: it is empty; give the preference in one line"
            ));
        }
        if rule.contains(['\n', '\r']) {
            return Err(format!(
                "{field}: a preference is one line; give several as rules, a list"
            ));
        }
        rules.push(rule.to_owned());
    }
    if rules.is_empty() {
        return Err(format!("rules: the list is empty; as in {}", example()));
    }
    Ok(rules)
}

/// The text lines of a page, as Always counts them: its paragraphs, list
/// lines, quotes, and callouts' lines, each line trimmed and none empty.
fn text_lines(doc: &Document) -> Vec<String> {
    doc.iter()
        .map(|(block, _)| block)
        .filter(|block| {
            matches!(
                block.kind(),
                BlockKind::Paragraph
                    | BlockKind::Bulleted
                    | BlockKind::Numbered
                    | BlockKind::Check { .. }
                    | BlockKind::Quote
                    | BlockKind::Callout(_)
            )
        })
        .flat_map(|block| {
            block
                .text()
                .split('\n')
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The list lines of `rules` not already in `held`, each dated in the
/// user's form and signed with the app, and how many were held already.
async fn preference_lines<H: Host>(
    host: &mut H,
    call: &Call,
    rules: &[String],
    held: &[String],
) -> (Vec<String>, usize) {
    let date = preferred_form(host, call).await.write(host.today());
    let app = call.client.app_name.clone();
    let mut seen: Vec<String> = held.iter().map(|line| preference_core(line)).collect();
    let mut lines = vec![];
    let mut already = 0;
    for rule in rules {
        let core = preference_core(rule);
        if seen.contains(&core) {
            already += 1;
            continue;
        }
        seen.push(core);
        let mut line = rule.clone();
        if !names_app(&line, &app) {
            if line.ends_with(|c: char| c.is_alphanumeric()) {
                line.push('.');
            }
            line.push_str(&format!(" ({date}, {app})"));
        }
        lines.push(format!("- {line}"));
    }
    (lines, already)
}

/// `create_page kind=preference project=…`: each rule as a line at the end
/// of the `## Preferences` section of the project's `Index`, the heading
/// made after what the Index holds when it has none, and the Index made
/// when the project has none. A line already in the Index isn't added.
async fn project_preference<H: Host>(
    host: &mut H,
    call: &Call,
    raw: &str,
    rules: &[String],
) -> Reply {
    let scope = &call.scope;
    let (project, base, _) = project_places(host, call, Some(raw)).await?;
    let path = format!("{base}/Index");
    let existing = host.lib(|lib| find_log(lib, scope, &path))?;
    if let Some(id) = existing {
        load_visible(host, call, id).await?;
    }
    let held: Vec<String> = match existing {
        Some(id) => host.lib(|lib| lib.document(id).map(text_lines).unwrap_or_default()),
        None => vec![],
    };
    let (lines, already) = preference_lines(host, call, rules, &held).await;
    if lines.is_empty() {
        let path = host.lib(|lib| {
            existing
                .and_then(|id| lib.ai_note_path(id, scope))
                .unwrap_or_else(|| path.clone())
        });
        return Ok(text(
            json!({ "path": path, "added": 0, "already": already }),
        ));
    }
    // The end of the Preferences section, when the Index has one.
    let section = host.lib(|lib| {
        let doc = lib.document(existing?)?;
        let heading = doc.iter().map(|(block, _)| block).find(|block| {
            matches!(block.kind(), BlockKind::Heading(_))
                && super::locale::preferences_heading(unmarked(block.text()).trim())
        })?;
        super::edit_page::section_end(doc, heading.id()).ok()
    });
    let markdown = match section {
        Some(_) => lines.join("\n"),
        None => format!(
            "## {}\n\n{}",
            super::locale::current(host, call).preferences,
            lines.join("\n")
        ),
    };
    let (blocks, _) = blocks_of(host, "rule", &markdown).await?;
    let now = host.now();
    let added = lines.len();
    let mut more = Map::new();
    let id = host.lib_mut(|lib| -> Result<SpaceId, String> {
        match existing {
            Some(id) => {
                let at = section.map_or(InsertAt::End, InsertAt::After);
                lib.ai_apply_page_ops(
                    id,
                    scope,
                    None,
                    vec![PageOp::InsertBlocks { at, blocks }],
                    now,
                )
                .map_err(|err| note_error(err, "project"))?;
                Ok(id)
            }
            None => {
                let (id, _) = lib
                    .create_ai_page_in(Some("Index"), blocks, Some(project), scope, &[], now)
                    .map_err(|err| note_error(err, "project"))?;
                more.insert("made".into(), json!(true));
                Ok(id)
            }
        }
    })?;
    keep_after(host, call, id);
    more.insert("added".into(), json!(added));
    if already > 0 {
        more.insert("already".into(), json!(already));
    }
    Ok(host.lib(|lib| reply(lib, scope, id, more)))
}

/// `create_page kind=preference`: each rule as a line of
/// `Preferences/<topic>`, made when missing, or of `Preferences/Index`
/// (Always) with no topic, dated in the user's form and signed with the
/// app, as `- Use PowerShell. (2026-11-27, Claude Code)`. A line already
/// there isn't added again, and Always holds at most ten.
pub(super) async fn preference<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let others = ["title", "folder", "markdown", "file", "if_exists", "tags"];
    let parts = super::kinds::KIND_FIELDS
        .into_iter()
        .filter(|f| *f != "topic");
    for field in others.into_iter().chain(parts) {
        if args.get(field).is_some() {
            return Err(format!(
                "{field}: a preference takes rule (or rules) and topic, and Flumen names and places it; as in {}",
                preference_example(call, "Rust", "Use anyhow for errors in binaries.")
            ));
        }
    }
    let rules = preference_rules(call, args)?;
    if let Some(raw) = str_arg(args, "project") {
        if args.get("topic").is_some() {
            return Err(
                "topic: a project's preference goes in the project's Index; give project or topic, not both"
                    .into(),
            );
        }
        return project_preference(host, call, raw, &rules).await;
    }
    let topic = str_arg(args, "topic")
        .map(|topic| {
            let topic = topic.trim().trim_matches('/');
            let home = format!("{}/", flumen_model::AI_FOLDER);
            let topic = match topic.get(..home.len()) {
                Some(head) if head.eq_ignore_ascii_case(&home) => topic[home.len()..].trim(),
                _ => topic,
            };
            let folder = format!("{PREFERENCES_FOLDER}/");
            let topic = match topic.get(..folder.len()) {
                Some(head) if head.eq_ignore_ascii_case(&folder) => &topic[folder.len()..],
                _ => topic,
            };
            topic.trim().to_owned()
        })
        .filter(|topic| !topic.is_empty() && !topic.eq_ignore_ascii_case("index"));
    if topic.as_deref().is_some_and(|topic| topic.contains('/')) {
        return Err(
            "topic: a topic is a kind of work in a word or two, such as Rust or Git, without a folder"
                .into(),
        );
    }
    let title = topic.clone().unwrap_or_else(|| "Index".to_owned());
    let scope = &call.scope;
    // Preferences live in the home; the top-level Index's text says which
    // home that is.
    let _ = preferred_form(host, call).await;
    let prefs = host.lib(|lib| lib.ai_home_join(lib.ai_home(scope), PREFERENCES_FOLDER));
    let path = format!("{prefs}/{title}");
    let existing = host.lib(|lib| find_log(lib, scope, &path))?;
    if let Some(id) = existing {
        load_visible(host, call, id).await?;
    }
    let held: Vec<String> = match existing {
        Some(id) => host.lib(|lib| lib.document(id).map(text_lines).unwrap_or_default()),
        None => vec![],
    };
    let (lines, already) = preference_lines(host, call, &rules, &held).await;
    if topic.is_none() && held.len() + lines.len() > flumen_model::ALWAYS_MAX {
        return Err(format!(
            "topic: Always ({path}) holds {} of its {} lines; save this to a topic, the kind of work it is about, as in {}",
            held.len(),
            flumen_model::ALWAYS_MAX,
            preference_example(call, "Shell", &rules[0])
        ));
    }
    let mut more = Map::new();
    if lines.is_empty() {
        let path = host.lib(|lib| {
            existing
                .and_then(|id| lib.ai_note_path(id, scope))
                .unwrap_or_else(|| path.clone())
        });
        return Ok(text(
            json!({ "path": path, "added": 0, "already": already }),
        ));
    }
    let (blocks, _) = blocks_of(host, "rule", &lines.join("\n")).await?;
    let now = host.now();
    let added = lines.len();
    let id = host.lib_mut(|lib| -> Result<SpaceId, String> {
        match existing {
            Some(id) => {
                lib.ai_apply_page_ops(
                    id,
                    scope,
                    None,
                    vec![PageOp::InsertBlocks {
                        at: InsertAt::End,
                        blocks,
                    }],
                    now,
                )
                .map_err(|err| note_error(err, "topic"))?;
                Ok(id)
            }
            None => {
                let folder = lib
                    .ai_ensure_folder(&prefs, scope, now)
                    .map_err(|err| format!("topic: {err}"))?;
                let (id, _) = lib
                    .create_ai_page_in(Some(&title), blocks, folder, scope, &[], now)
                    .map_err(|err| note_error(err, "topic"))?;
                more.insert("made".into(), json!(true));
                Ok(id)
            }
        }
    })?;
    keep_after(host, call, id);
    more.insert("added".into(), json!(added));
    if already > 0 {
        more.insert("already".into(), json!(already));
    }
    Ok(host.lib(|lib| reply(lib, scope, id, more)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_line_gets_the_date_in_front_and_the_app_at_the_end() {
        let day = Day::from_civil(2026, 11, 27).unwrap();
        let iso = (DateForm::Iso, ": ".to_owned());
        let line = |words: &str, style: &DateStyle| log_line(words, style, day, "Claude Code");
        assert_eq!(
            line("Saved the sync plan.", &iso),
            "2026-11-27: Saved the sync plan. (Claude Code)"
        );
        assert_eq!(
            line(
                "- Saved it",
                &(DateForm::DayMonth { long: false }, " - ".into())
            ),
            "27 Nov 2026 - Saved it (Claude Code)"
        );
        // What the text already has stays as it is.
        assert_eq!(
            line("26 Nov 2026: Older. (Claude Code)", &iso),
            "26 Nov 2026: Older. (Claude Code)"
        );
        assert_eq!(
            line("Done (2026-11-27, claude code).", &iso),
            "2026-11-27: Done (2026-11-27, claude code)."
        );
        assert_eq!(
            line("Two lines\nand more", &iso),
            "2026-11-27: Two lines (Claude Code)\nand more"
        );
    }

    #[test]
    fn only_a_whole_month_name_and_a_plausible_year_make_a_date() {
        assert_eq!(date_key("Decreased 5 2048-byte pages."), None);
        assert_eq!(date_key("Marching 3 2026 on"), None);
        assert_eq!(date_key("1000 1 2 things"), None);
        assert_eq!(date_key("Nov 26, 2026: x"), Some((2026, 11, 26)));
        assert_eq!(date_key("26 November 2026: x"), Some((2026, 11, 26)));
        assert_eq!(date_key("Sept 5 2026"), Some((2026, 9, 5)));
        assert_eq!(date_key("2026-11-26: x"), Some((2026, 11, 26)));
        assert_eq!(date_key("26.11.2026 x"), Some((2026, 11, 26)));
        let day = Day::from_civil(2026, 11, 27).unwrap();
        let iso = (DateForm::Iso, ": ".to_owned());
        assert_eq!(
            log_line("Decreased 5 2048-byte pages.", &iso, day, "Claude Code"),
            "2026-11-27: Decreased 5 2048-byte pages. (Claude Code)"
        );
    }

    #[test]
    fn a_tools_own_words_are_escaped() {
        assert_eq!(literal("Rename __init__.py"), r"Rename \_\_init\_\_.py");
        assert_eq!(literal("a == b <c> [x]"), r"a \=\= b \<c\> \[x\]");
        assert_eq!(literal("plain words, #42"), "plain words, #42");
    }
}
