//! The tools AI apps use Flumen through: one list for the MCP bridge and the
//! `flumen` command, served over the named pipe.
//!
//! Every tool runs silently through `Library` (no UI automation, no stolen
//! focus, live UI updates, `Ctrl+Z` for content edits, one writer for the
//! database). A request names who is calling; that becomes an `AiScope`,
//! and no reply holds anything the scope can't see.
//!
//! The tools are written against [`Host`], which hides GPUI: the app runs
//! them on its `App`, and the tests on a real library with no window.

mod auto_layout;
mod browse;
mod caller;
mod cards;
mod context;
mod create;
mod dates;
mod diagram;
mod edit_canvas;
mod edit_page;
mod host;
mod jobs;
mod keys;
mod kinds;
mod organize;
mod places;
mod read;
mod schema;
mod search;
mod setup;
mod tasks;
#[cfg(test)]
mod tests;
mod timer;
mod view;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use flumen_model::{
    AiAuthor, AiScope, BlockId, BoxId, ConnectionId, Day, Layout, ShapeId, Space, SpaceId,
    TRASH_RETENTION_DAYS, TagName, Timestamp, parse_allowlist_tag,
};
use flumen_store::{ImageStore, Writer};
use gpui::{TextSystem, WindowTextSystem};
use serde_json::{Value, json};

pub(super) use caller::Client;
pub use caller::ModelMemory;
pub use host::handle_ipc_request;
#[allow(unused_imports)]
pub use schema::tool_definitions;

use super::settings::McpSettings;
use super::validate;
use crate::shell::AppLibrary;

/// A tool's answer: MCP content parts, or one line saying what was wrong
/// and how to fix it.
pub(super) type Reply = Result<Vec<Value>, String>;

/// A filter the user saved in the notes bar: a kind of note and tags a
/// note must all carry.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct SavedFilter {
    pub name: String,
    pub kind: Option<Layout>,
    pub tags: Vec<flumen_model::TagId>,
}

/// What the tools need of the app, so they run the same on GPUI's `App`
/// and in a test with no window.
pub(super) trait Host {
    fn now(&mut self) -> Timestamp;
    fn today(&mut self) -> Day;
    /// Reads the library.
    fn lib<R>(&mut self, read: impl FnOnce(&AppLibrary) -> R) -> R;
    /// Changes the library, and tells the UI it changed.
    fn lib_mut<R>(&mut self, change: impl FnOnce(&mut AppLibrary) -> R) -> R;
    fn store(&self) -> &Writer;
    fn images(&mut self) -> Result<Arc<ImageStore>, String>;
    fn text_system(&mut self) -> Arc<TextSystem>;
    /// The notes bar's saved filters.
    fn saved_filters(&mut self) -> Vec<SavedFilter>;
    /// The file that keeps the keys naming diagrams' items (`keys`).
    fn keys_file(&mut self) -> Option<PathBuf>;
    /// Loads `space`'s document into the library.
    async fn load(&mut self, space: SpaceId) -> Result<(), String>;
    /// Runs slow work off the UI thread.
    async fn offload<R: Send + 'static>(&mut self, work: impl FnOnce() -> R + Send + 'static) -> R;

    /// The user's home folder, where `setup` reads the other AI apps'
    /// files. The tests give a folder of their own.
    fn home(&mut self) -> Option<std::path::PathBuf> {
        super::clients::EnvDirs::from_system()
            .home()
            .map(Path::to_path_buf)
    }

    /// A text system to measure boxes and check a note space with.
    fn text(&mut self) -> WindowTextSystem {
        WindowTextSystem::new(self.text_system())
    }
}

/// One call: who makes it, what they may see, and what is switched on.
pub(super) struct Call {
    pub settings: McpSettings,
    pub client: Client,
    pub scope: AiScope,
    /// The model the app said it runs, given to any tool today, for note
    /// history.
    pub model: Option<String>,
}

impl Call {
    /// Who a version this call's change makes is by.
    pub fn author(&self) -> AiAuthor {
        AiAuthor {
            app: self.client.app_name.clone(),
            model: self.model.clone(),
        }
    }

    pub fn tag(&self) -> &str {
        &self.settings.allowlist_tag
    }
}

/// Answers one request from the pipe: `{"method", "params", "client"}`.
pub(super) async fn handle_request<H: Host>(
    host: &mut H,
    req: Value,
    settings: McpSettings,
    memory: &ModelMemory,
) -> Value {
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !settings.enabled {
        return ipc_error("Local AI is off in Flumen Settings.");
    }
    match method {
        "ping" => ipc_ok(json!({ "ok": true })),
        // `detail: "full"` is for the flumen command's help: every field of
        // every argument, with its words, which the MCP list leaves out.
        "tools/list" => {
            let full = req
                .get("params")
                .and_then(|p| p.get("detail"))
                .and_then(Value::as_str)
                == Some("full");
            let tools = match full {
                true => schema::full_tool_definitions(&settings),
                false => schema::tool_definitions(&settings),
            };
            ipc_ok(json!({ "tools": tools }))
        }
        // The skill replaces the prompts and the guide; the lists stay, and
        // stay empty, for clients that still ask.
        "prompts/list" => ipc_ok(json!({ "prompts": [] })),
        "resources/list" => ipc_ok(json!({ "resources": [] })),
        "prompts/get" => ipc_error("Flumen has no prompts; its skill says how to use it."),
        "resources/read" => ipc_error("Flumen has no such resource."),
        "tools/call" => {
            let params = req.get("params");
            let name = params
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let args = match params.and_then(|p| p.get("arguments")) {
                None | Some(Value::Null) => json!({}),
                Some(args) => args.clone(),
            };
            let client = Client::from_request(req.get("client"));
            let result = call_tool(host, &name, args, client, settings, memory).await;
            match result {
                Ok(content) => ipc_ok(json!({ "content": content, "isError": false })),
                Err(message) => ipc_ok(json!({
                    "content": [{ "type": "text", "text": message }],
                    "isError": true
                })),
            }
        }
        other => ipc_error(&format!("unknown IPC method: {other}")),
    }
}

fn ipc_ok(result: Value) -> Value {
    json!({ "ok": true, "result": result })
}

fn ipc_error(message: &str) -> Value {
    json!({ "ok": false, "error": message })
}

async fn call_tool<H: Host>(
    host: &mut H,
    name: &str,
    args: Value,
    client: Client,
    settings: McpSettings,
    memory: &ModelMemory,
) -> Reply {
    // Every call is checked against the tool's own schema first. A tool
    // that is switched off says how to switch it on.
    let Some(schema) = schema::input_schema(&settings, name) else {
        return Err(schema::not_a_tool(&settings, name));
    };
    validate::check_args(name, &schema, &args)?;
    let now = host.now();
    let today = host.today();
    // Any call may say which model the app runs; it is kept for the day.
    if let Some(model) = str_arg(&args, "model") {
        memory.remember(&client, model, now, today);
    }
    let scope = host.lib(|lib| client.scope(lib, &settings));
    let model = memory.model(&client, today);
    let call = Call {
        settings,
        client,
        scope,
        model,
    };
    match name {
        "browse" => browse::browse(host, &call, &args).await,
        "search" => search::search(host, &call, &args).await,
        "read" => read::read(host, &call, &args).await,
        "view" => view::view(host, &call, &args).await,
        "context" => context::context(host, &call, &args).await,
        "create_page" => create::create_page(host, &call, &args).await,
        "create_canvas" => create::create_canvas(host, &call, &args).await,
        "edit_page" => edit_page::edit_page(host, &call, &args).await,
        "edit_canvas" => edit_canvas::edit_canvas(host, &call, &args).await,
        "organize" => organize::organize(host, &call, &args).await,
        "trash" => organize::trash(host, &call, &args),
        "restore" => organize::restore(host, &call, &args),
        "tasks" => tasks::tasks(host, &call, &args),
        "create_task" => tasks::create_task(host, &call, &args),
        "update_task" => tasks::update_task(host, &call, &args).await,
        "timer" => timer::timer(host, &call, &args),
        "note" => jobs::note(host, &call, &args).await,
        "log" => jobs::log(host, &call, &args).await,
        "decide" => jobs::decide(host, &call, &args).await,
        "tick" => jobs::tick(host, &call, &args).await,
        "setup" => setup::setup(host, &call, &args).await,
        other => Err(schema::not_a_tool(&call.settings, other)),
    }
}

/// One compact JSON text part: indentation would cost a quarter or more of
/// every reply's tokens.
pub(super) fn text(value: Value) -> Vec<Value> {
    vec![json!({ "type": "text", "text": value.to_string() })]
}

/// A call to `tool` with `args`, written as this app makes it, for a
/// refusal to show the call to make instead: `flumen tool key="value"` over
/// the command, `tool {"key": "value"}` over the MCP.
pub(super) fn call_text(call: &Call, tool: &str, args: Value) -> String {
    match call.client.via {
        "command" => {
            let mut out = format!("flumen {tool}");
            for (key, value) in args.as_object().into_iter().flatten() {
                let shown = match value {
                    Value::String(text) => format!("\"{}\"", text.replace('"', "\\\"")),
                    Value::Array(_) | Value::Object(_) => format!("'{value}'"),
                    other => other.to_string(),
                };
                out.push_str(&format!(" {key}={shown}"));
            }
            out
        }
        _ => format!("{tool} {args}"),
    }
}

/// Whether the call asks for the long fields.
pub(super) fn full(args: &Value) -> bool {
    args.get("detail").and_then(Value::as_str) == Some("full")
}

pub(super) fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

pub(super) fn bool_arg(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A kind of note as the tools name it.
pub(super) fn kind_of(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => "page",
        Layout::Canvas => "canvas",
        Layout::Pdf => "pdf",
    }
}

pub(super) fn kind_from(raw: &str) -> Option<Layout> {
    match raw {
        "page" => Some(Layout::Pages),
        "canvas" => Some(Layout::Canvas),
        "pdf" => Some(Layout::Pdf),
        _ => None,
    }
}

/// A day as `2026-11-26`.
pub(super) fn day_text(day: Day) -> String {
    let (y, m, d) = day.civil();
    format!("{y:04}-{m:02}-{d:02}")
}

pub(super) fn parse_day(field: &str, raw: &str) -> Result<Day, String> {
    let bad = || format!("{field}: {raw:?} isn't a date; write it like 2026-11-27");
    let parts: Vec<&str> = raw.trim().split('-').collect();
    let [y, m, d] = parts.as_slice() else {
        return Err(bad());
    };
    let (y, m, d) = (
        y.parse::<i32>().map_err(|_| bad())?,
        m.parse::<u32>().map_err(|_| bad())?,
        d.parse::<u32>().map_err(|_| bad())?,
    );
    Day::from_civil(y, m, d).ok_or_else(bad)
}

/// A time as `2026-11-26T14:05Z`, in UTC to the minute.
pub(super) fn stamp(at: Timestamp) -> String {
    let ms = at.as_millis();
    let days = ms.div_euclid(86_400_000);
    let minutes = ms.rem_euclid(86_400_000) / 60_000;
    let day = i32::try_from(days).map_or_else(|_| Day::from_days(0), Day::from_days);
    format!("{}T{:02}:{:02}Z", day_text(day), minutes / 60, minutes % 60)
}

/// How many whole days a note trashed `at` has left, counted up: a note
/// with an hour left says 1, and only a note Flumen is about to delete says
/// 0.
pub(super) fn days_left(at: Timestamp, now: Timestamp) -> i64 {
    const DAY: i64 = 86_400_000;
    let left = TRASH_RETENTION_DAYS * DAY - now.as_millis().saturating_sub(at.as_millis());
    ((left + DAY - 1).div_euclid(DAY)).clamp(0, TRASH_RETENTION_DAYS)
}

/// A note's tags as a reply gives them: every tag but the allowlist tag,
/// which says only that the note is shared.
pub(super) fn shown_tags(lib: &AppLibrary, space: &Space, allowlist_tag: &str) -> Vec<String> {
    let allow = parse_allowlist_tag(allowlist_tag).map(|t| t.key());
    space
        .tags()
        .iter()
        .filter_map(|id| lib.tag(*id))
        .filter(|tag| Some(tag.key()) != allow)
        .map(|tag| tag.name().as_str().to_owned())
        .collect()
}

/// A note as every reply names it: its path and its id. A note the scope
/// can't see, as a note card may show, is named by neither: it reads as
/// `note card` and nothing more.
pub(super) fn note_ref(lib: &AppLibrary, scope: &AiScope, id: SpaceId) -> Value {
    let seen = lib.ai_visible(id, scope) || lib.ai_visible_trashed(id, scope).is_some();
    match (seen, lib.ai_note_path(id, scope)) {
        (true, Some(path)) => json!({
            "path": path,
            "id": id.to_string(),
        }),
        _ => json!({ "note": "note card" }),
    }
}

/// A tag list from a call, each name checked.
pub(super) fn tag_names(args: &Value, key: &str) -> Result<Vec<TagName>, String> {
    let mut out: Vec<TagName> = vec![];
    for raw in args
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let name = parse_allowlist_tag(raw)
            .ok_or_else(|| format!("{key}: {raw:?} isn't a tag name; use a word like \"plan\""))?;
        if !out.iter().any(|seen| seen.key() == name.key()) {
            out.push(name);
        }
    }
    Ok(out)
}

/// Each tag a call wrote otherwise than the note carries it, as
/// `{from, to}`: without its leading `#`, and in the spelling of the tag it
/// matched, since tags match ignoring case and keep their first spelling.
pub(super) fn tags_normalized(lib: &AppLibrary, args: &Value, keys: &[&str]) -> Vec<Value> {
    keys.iter()
        .filter_map(|key| args.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|raw| {
            let name = parse_allowlist_tag(raw)?;
            let stored = lib.tags().find(|tag| tag.key() == name.key()).map_or_else(
                || name.as_str().to_owned(),
                |tag| tag.name().as_str().to_owned(),
            );
            (stored != raw).then(|| json!({ "from": raw, "to": stored }))
        })
        .collect()
}

/// The note `raw` names among those the call sees, or one line saying why
/// not. A note in the Trash, and an id that is a block's or a box's in a
/// note already read, say so; nothing the scope can't see is ever named.
pub(super) fn resolve_note(
    lib: &AppLibrary,
    call: &Call,
    field: &str,
    raw: &str,
    now: Timestamp,
) -> Result<SpaceId, String> {
    let err = match lib.ai_resolve_note(raw, &call.scope) {
        Ok(id) => return Ok(id),
        Err(err) => err,
    };
    if let Ok(trashed) = lib.ai_resolve_trashed(raw, &call.scope)
        && let Some(at) = lib.ai_visible_trashed(trashed, &call.scope)
    {
        let path = lib.ai_note_path(trashed, &call.scope).unwrap_or_default();
        let back = match call.settings.can_trash() {
            true => "restore brings it back",
            false => "the user can restore it in Flumen",
        };
        return Err(format!(
            "{field}: \"{path}\" is in the Trash, with {} days left; {back}",
            days_left(at, now)
        ));
    }
    if let Some((what, owner)) = owner_of(lib, raw.trim(), &call.scope) {
        let path = lib.ai_note_path(owner, &call.scope).unwrap_or_default();
        return Err(format!(
            "{field}: {} is the id of a {what} in the note \"{path}\"; give that note's path or id ({owner})",
            raw.trim()
        ));
    }
    if let Some(why) = resource_hint(raw.trim(), &call.client) {
        return Err(format!("{field}: {why}"));
    }
    if matches!(err, flumen_model::PathError::NoNote { .. }) {
        let nearest = nearest_notes(lib, &call.scope, raw);
        if !nearest.is_empty() {
            let named: Vec<String> = nearest.iter().map(|path| format!("{path:?}")).collect();
            return Err(format!("{field}: {err}; the nearest: {}", named.join(", ")));
        }
    }
    Err(format!("{field}: {err}"))
}

/// What a read of a note that doesn't exist yet answers, when `raw` names
/// none the call sees and nothing else explains why (the Trash, a block's
/// id, a resource, a private folder): `exists: false`, the nearest
/// visible paths, and that it is made on the first save. A note the call
/// can't see answers just as one that isn't there. An id names a note
/// that was made, so one that isn't found stays an error.
pub(super) fn missing_note(lib: &AppLibrary, call: &Call, raw: &str) -> Option<Value> {
    let Err(flumen_model::PathError::NoNote { path, .. }) = lib.ai_resolve_note(raw, &call.scope)
    else {
        return None;
    };
    // A path too deep to save at stays an error.
    let parts = raw
        .split('/')
        .filter(|part| !part.trim().is_empty())
        .take(flumen_model::AI_PATH_DEPTH_MAX + 2)
        .count();
    if SpaceId::parse_str(raw.trim()).is_some() || parts > flumen_model::AI_PATH_DEPTH_MAX + 1 {
        return None;
    }
    // A strict connection saves only in its project, so a path outside it
    // is never made.
    if call.scope.strict {
        let project = lib.ai_project(&call.scope).map(|id| lib.folder_path(id))?;
        let inside = path
            .to_lowercase()
            .starts_with(&format!("{}/", project.to_lowercase()));
        if !inside {
            return None;
        }
    }
    let trashed = lib
        .ai_resolve_trashed(raw, &call.scope)
        .ok()
        .and_then(|id| lib.ai_visible_trashed(id, &call.scope));
    if trashed.is_some()
        || owner_of(lib, raw.trim(), &call.scope).is_some()
        || resource_hint(raw.trim(), &call.client).is_some()
    {
        return None;
    }
    let mut out = serde_json::Map::new();
    out.insert("note".into(), json!(path));
    out.insert("exists".into(), json!(false));
    out.insert("saved".into(), json!("made on the first save"));
    let nearest = nearest_notes(lib, &call.scope, raw);
    if !nearest.is_empty() {
        out.insert("nearest".into(), json!(nearest));
    }
    Some(Value::Object(out))
}

/// How many notes a not-found error suggests.
const NEAREST: usize = 3;
/// The longest title compared letter by letter.
const COMPARED_CHARS: usize = 80;

/// The visible notes whose titles come nearest to the one `raw` names,
/// at most [`NEAREST`]: those sharing a word with it first, then those
/// whose titles differ from it in at most half their letters.
fn nearest_notes(lib: &AppLibrary, scope: &AiScope, raw: &str) -> Vec<String> {
    let raw = raw.trim().trim_matches('/');
    let wanted: String = raw
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .chars()
        .take(COMPARED_CHARS)
        .collect();
    if wanted.trim().is_empty() {
        return vec![];
    }
    let words: Vec<&str> = wanted
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() > 2)
        .collect();
    let mut scored: Vec<(usize, usize, String)> = lib
        .ai_visible_notes(scope)
        .into_iter()
        .filter_map(|note| {
            let title: String = flumen_model::link_title(note)
                .to_lowercase()
                .chars()
                .take(COMPARED_CHARS)
                .collect();
            let shared = words.iter().filter(|word| title.contains(**word)).count();
            let distance = edit_distance(&wanted, &title);
            let longest = wanted.chars().count().max(title.chars().count());
            (shared > 0 || distance * 2 <= longest).then(|| {
                let path = lib.ai_note_path(note.id(), scope).unwrap_or_default();
                (shared, distance, path)
            })
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    scored
        .into_iter()
        .take(NEAREST)
        .map(|(_, _, path)| path)
        .collect()
}

/// How many letters to change, add, or take away to make `a` into `b`.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (last + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            last = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// What to say when `raw` is one of Flumen's MCP resources, such as
/// `skill://flumen/SKILL.md`, rather than a note.
fn resource_hint(raw: &str, client: &Client) -> Option<String> {
    let scheme = raw.split_once("://")?.0;
    if !matches!(
        scheme.to_ascii_lowercase().as_str(),
        "skill" | "flumen" | "focus"
    ) {
        return None;
    }
    Some(match client.via {
        "command" => format!(
            "{raw:?} is an MCP resource, not a note, and the flumen command doesn't read resources; the flumen skill your app loaded holds the same text, and flumen help lists the tools"
        ),
        _ => format!(
            "{raw:?} is an MCP resource, not a note; read it with your app's MCP resource reader (resources/read), not with this tool"
        ),
    })
}

/// The visible note, already in memory, that holds the box, shape, line,
/// or block `raw` is the id of, with which it is.
fn owner_of(lib: &AppLibrary, raw: &str, scope: &AiScope) -> Option<(&'static str, SpaceId)> {
    let (node, shape, edge, block) = (
        BoxId::parse_str(raw)?,
        ShapeId::parse_str(raw)?,
        ConnectionId::parse_str(raw)?,
        BlockId::parse_str(raw)?,
    );
    lib.ai_visible_notes(scope).into_iter().find_map(|space| {
        let doc = lib.document(space.id())?;
        let what = if doc.textbox(node).is_some() {
            "box"
        } else if doc.shape(shape).is_some() {
            "shape"
        } else if doc.connection(edge).is_some() {
            "line"
        } else if doc.block(block).is_some() {
            "block"
        } else {
            return None;
        };
        Some((what, space.id()))
    })
}

/// Resolves the call's `note` and makes sure its document is in memory.
pub(super) async fn open_note<H: Host>(
    host: &mut H,
    call: &Call,
    field: &str,
    raw: &str,
) -> Result<SpaceId, String> {
    let now = host.now();
    let id = host.lib(|lib| resolve_note(lib, call, field, raw, now))?;
    load_visible(host, call, id).await?;
    Ok(id)
}

/// Loads a visible note's document when it isn't in memory, and checks the
/// note is still visible afterwards, since the user may have stopped
/// sharing it while it loaded.
pub(super) async fn load_visible<H: Host>(
    host: &mut H,
    call: &Call,
    id: SpaceId,
) -> Result<(), String> {
    let needs = host.lib(|lib| match lib.ai_visible(id, &call.scope) {
        true => Ok(lib.needs_document(id)),
        false => Err(gone()),
    })?;
    if needs {
        host.load(id).await?;
        if !host.lib(|lib| lib.ai_visible(id, &call.scope)) {
            return Err(gone());
        }
    }
    Ok(())
}

/// What a note that stopped being visible mid-call gets: what a missing
/// note gets.
pub(super) fn gone() -> String {
    "note: no visible note has this path or id; browse to find it".into()
}

/// Keeps the note as it is before an AI app's change, so the version after
/// it never holds the user's own edit.
pub(super) fn keep_before<H: Host>(host: &H, space: SpaceId) {
    host.store().keep_version(space);
}

/// Keeps the note as the call left it, as a version by the calling app.
pub(super) fn keep_after<H: Host>(host: &H, call: &Call, space: SpaceId) {
    host.store().keep_version_by(space, Some(call.author()));
}

pub(super) fn require_read(settings: &McpSettings) -> Result<(), String> {
    match settings.notes_access.can_read() {
        true => Ok(()),
        false => Err(
            "notes are off for AI apps; the user turns them on in Flumen Settings, Local AI".into(),
        ),
    }
}

pub(super) fn require_write(settings: &McpSettings) -> Result<(), String> {
    match settings.notes_access.can_write() {
        true => Ok(()),
        false => Err(
            "AI apps may only read notes here; the user allows editing in Flumen Settings, Local AI"
                .into(),
        ),
    }
}

pub(super) fn require_trash(settings: &McpSettings) -> Result<(), String> {
    require_write(settings)?;
    match settings.can_trash() {
        true => Ok(()),
        false => Err(
            "the Trash is off for AI apps; the user turns it on in Flumen Settings, Local AI, or restores notes in Flumen"
                .into(),
        ),
    }
}

pub(super) fn require_tasks(settings: &McpSettings) -> Result<(), String> {
    match settings.allow_tasks {
        true => Ok(()),
        false => Err(
            "tasks are off for AI apps; the user turns them on in Flumen Settings, Local AI".into(),
        ),
    }
}

pub(super) fn require_timer(settings: &McpSettings) -> Result<(), String> {
    match settings.allow_timer {
        true => Ok(()),
        false => Err(
            "the timer is off for AI apps; the user turns it on in Flumen Settings, Local AI"
                .into(),
        ),
    }
}

/// The saved filters in the tabs file under `data_dir`, as the notes bar
/// keeps them: each a name, a kind of note, and tag ids.
pub(super) fn read_saved_filters(data_dir: &Path) -> Vec<SavedFilter> {
    let Ok(bytes) = std::fs::read(data_dir.join("tabs.json")) else {
        return vec![];
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return vec![];
    };
    saved_filters_from(&value)
}

fn saved_filters_from(tabs: &Value) -> Vec<SavedFilter> {
    let list = tabs.get("saved_filters").and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.trim().to_owned();
            let kind = match item.get("kind").and_then(Value::as_str) {
                Some("pages") => Some(Layout::Pages),
                Some("spaces") => Some(Layout::Canvas),
                Some("pdfs") => Some(Layout::Pdf),
                _ => None,
            };
            let tags = item
                .get("tags")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(flumen_model::TagId::parse_str)
                .collect();
            (!name.is_empty()).then_some(SavedFilter { name, kind, tags })
        })
        .collect()
}

/// The saved filters a call may use: those at least one visible note
/// matches, so a filter over private notes alone never shows its name.
pub(super) fn visible_filters(
    lib: &AppLibrary,
    scope: &AiScope,
    saved: &[SavedFilter],
) -> Vec<SavedFilter> {
    let notes = lib.ai_visible_notes(scope);
    saved
        .iter()
        .filter(|filter| notes.iter().any(|note| filter_matches(filter, note)))
        .cloned()
        .collect()
}

pub(super) fn filter_matches(filter: &SavedFilter, note: &Space) -> bool {
    filter.kind.is_none_or(|kind| note.layout() == kind)
        && filter.tags.iter().all(|tag| note.tags().contains(tag))
}

/// The saved filter a call names, among those it may use.
pub(super) fn named_filter<H: Host>(
    host: &mut H,
    call: &Call,
    args: &Value,
) -> Result<Option<SavedFilter>, String> {
    let Some(name) = str_arg(args, "filter") else {
        return Ok(None);
    };
    let saved = host.saved_filters();
    let usable = host.lib(|lib| visible_filters(lib, &call.scope, &saved));
    let wanted = name.trim().to_lowercase();
    match usable
        .iter()
        .find(|filter| filter.name.to_lowercase() == wanted)
    {
        Some(filter) => Ok(Some(filter.clone())),
        None => {
            let names: Vec<&str> = usable.iter().map(|f| f.name.as_str()).collect();
            Err(match names.is_empty() {
                true => format!(
                    "filter: no saved filter \"{name}\"; there are none to use, so narrow with tags or kind"
                ),
                false => format!(
                    "filter: no saved filter \"{name}\"; the saved filters are {}",
                    names.join(", ")
                ),
            })
        }
    }
}
