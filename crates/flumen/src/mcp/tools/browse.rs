//! `browse`: a folder's Index line, folders, and notes; from the start,
//! also recent notes, tags, and saved filters; or the Trash.

use std::collections::HashMap;

use flumen_model::{AiScope, FolderId, PathError, Space, SpaceId, parse_allowlist_tag};
use serde_json::{Map, Value, json};

use super::{
    Call, Host, Reply, SavedFilter, bool_arg, days_left, filter_matches, full, kind_of,
    named_filter, require_read, require_trash, shown_tags, stamp, str_arg, text, visible_filters,
};
use crate::shell::AppLibrary;

/// How many notes a reply lists, and how many with `detail: "full"`.
const NOTES: usize = 50;
const NOTES_FULL: usize = 200;
/// How many folders a reply lists.
const FOLDERS: usize = 200;
/// How many recent notes and tags the starting call adds.
const RECENT: usize = 5;
const TAGS: usize = 20;
/// The most notes a subfolder with no folders of its own lists by itself.
const INLINE: usize = 10;

pub(super) async fn browse<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_read(&call.settings)?;
    let scope = &call.scope;
    let detail = full(args);
    let most = if detail { NOTES_FULL } else { NOTES };
    if bool_arg(args, "trash") {
        require_trash(&call.settings)?;
        return Ok(text(browse_trash(host, call, most)));
    }
    let filter = named_filter(host, call, args)?;
    let depth = args
        .get("depth")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4) as usize;
    let asked = str_arg(args, "folder");

    // Where it starts: the folder named, or the project, or the top level.
    // A folder that isn't there yet is no error: it is made on the first
    // save, and its nearest visible parent is listed instead.
    let (start, missing) = host.lib(|lib| -> Result<(Option<FolderId>, bool), String> {
        match asked {
            Some(path) => match lib.ai_resolve_folder(path, scope) {
                Ok(found) => Ok((found, false)),
                // Not when a save there would be refused for its depth.
                Err(err @ PathError::NoFolder { .. }) if !makeable(path) => {
                    Err(format!("folder: {err}"))
                }
                Err(PathError::NoFolder { folder, .. }) => {
                    let parent = match folder {
                        Some((parent, _)) => lib
                            .ai_resolve_folder(&parent, scope)
                            .map_err(|err| format!("folder: {err}"))?,
                        None if scope.strict => {
                            return Err(format!("folder: {}", PathError::NoProject));
                        }
                        None => None,
                    };
                    Ok((parent, true))
                }
                Err(err) => Err(format!("folder: {err}")),
            },
            None => match lib.ai_project(scope) {
                Some(project) => Ok((Some(project), false)),
                None if scope.strict => Err(format!("folder: {}", PathError::NoProject)),
                None => Ok((None, false)),
            },
        }
    })?;

    // The folders shown, each with how deep it is under the start.
    let listed: Vec<(FolderId, usize)> = host.lib(|lib| {
        lib.ai_visible_folders(scope)
            .into_iter()
            .filter_map(|id| Some((id, depth_under(lib, id, start)?)))
            .filter(|(_, level)| (1..=depth).contains(level))
            .take(FOLDERS)
            .collect()
    });

    // Each folder's Index line comes from its Index note's text.
    let indexes: Vec<SpaceId> = host.lib(|lib| {
        std::iter::once(start)
            .chain(listed.iter().map(|(id, _)| Some(*id)))
            .filter_map(|folder| lib.ai_folder_index(folder, scope))
            .filter(|index| lib.needs_document(*index))
            .collect()
    });
    for index in indexes {
        // A note that can't load just shows no line.
        let _ = host.load(index).await;
    }

    let saved = host.saved_filters();
    let out = host.lib(|lib| {
        let mut out = Map::new();
        let here = start.map(|id| lib.folder_path(id)).unwrap_or_default();
        match (missing, asked) {
            (true, Some(path)) => {
                out.insert("folder".into(), json!(path.trim().trim_matches('/')));
                out.insert("exists".into(), json!(false));
                out.insert("saved".into(), json!("made on the first save into it"));
                out.insert("parent".into(), json!(here));
            }
            _ => {
                out.insert("folder".into(), json!(here));
            }
        }
        if let Some(filter) = &filter {
            out.insert("filter".into(), json!(filter.name));
        }
        if let Some(line) = index_line(lib, start, scope) {
            out.insert("index".into(), json!(line));
        }

        let notes = lib.ai_visible_notes(scope);
        let folder_of: HashMap<SpaceId, Option<FolderId>> = notes
            .iter()
            .map(|note| (note.id(), lib.space_folder(note.id())))
            .collect();
        if filter.is_none() {
            let shown = lib.ai_visible_folders(scope);
            let folders: Vec<Value> = listed
                .iter()
                .map(|(id, level)| {
                    let held: Vec<&&Space> = notes
                        .iter()
                        .filter(|note| folder_of[&note.id()] == Some(*id))
                        .collect();
                    let inside = shown
                        .iter()
                        .filter(|child| lib.folder(**child).and_then(|f| f.parent()) == Some(*id))
                        .count();
                    let path = lib.folder_path(*id);
                    let mut entry = Map::new();
                    entry.insert("path".into(), json!(path));
                    if let Some(line) = index_line(lib, Some(*id), scope) {
                        entry.insert("index".into(), json!(line));
                    }
                    // A small folder of notes alone is listed by itself,
                    // so an overview takes one call. Its notes aren't
                    // listed below when it is at the deepest level shown.
                    let inline = *level == depth && inside == 0 && held.len() <= INLINE;
                    match inline {
                        true => {
                            let prefix = format!("{path}/");
                            let titles: Vec<String> = held
                                .iter()
                                .filter_map(|note| lib.ai_note_path(note.id(), scope))
                                .map(|p| p.strip_prefix(&prefix).map_or(p.clone(), str::to_owned))
                                .collect();
                            entry.insert("notes".into(), json!(titles));
                        }
                        false => {
                            entry.insert("notes".into(), json!(held.len()));
                        }
                    }
                    if inside > 0 {
                        entry.insert("folders".into(), json!(inside));
                    }
                    Value::Object(entry)
                })
                .collect();
            out.insert("folders".into(), Value::Array(folders));
        }

        // The notes of the folder itself and, with `depth` over 1, of the
        // folders listed above the deepest level. A saved filter lists
        // what it matches at any depth under the start.
        let shown: Vec<&&Space> = notes
            .iter()
            .filter(|note| {
                let folder = folder_of[&note.id()];
                match &filter {
                    Some(filter) => {
                        filter_matches(filter, note)
                            && match (start, folder) {
                                (None, _) => true,
                                (Some(start), Some(folder)) => lib.folder_within(folder, start),
                                (Some(_), None) => false,
                            }
                    }
                    None => {
                        folder == start
                            || folder.is_some_and(|folder| {
                                listed
                                    .iter()
                                    .any(|(id, level)| *id == folder && *level < depth)
                            })
                    }
                }
            })
            .collect();
        let total = shown.len();
        let listed_notes: Vec<Value> = shown
            .into_iter()
            .take(most)
            .map(|note| note_entry(lib, call, note, detail))
            .collect();
        if total > listed_notes.len() {
            out.insert("more".into(), json!(total - listed_notes.len()));
        }
        out.insert("notes".into(), Value::Array(listed_notes));

        if asked.is_none() && filter.is_none() && !missing {
            let recent: Vec<String> = notes
                .iter()
                .take(RECENT)
                .filter_map(|note| lib.ai_note_path(note.id(), scope))
                .collect();
            out.insert("recent".into(), json!(recent));
            out.insert("tags".into(), Value::Array(tag_counts(lib, call, &notes)));
            let filters: Vec<String> = visible_filters(lib, scope, &saved)
                .into_iter()
                .map(|filter: SavedFilter| filter.name)
                .collect();
            if !filters.is_empty() {
                out.insert("filters".into(), json!(filters));
            }
        }
        Value::Object(out)
    });
    Ok(text(out))
}

/// Whether a save into `path` could make it: it is no deeper than a path
/// may be. A private folder of that name reads as one that isn't there,
/// as everywhere a call only reads; a save there says the user has one.
fn makeable(path: &str) -> bool {
    path.split('/')
        .filter(|part| !part.trim().is_empty())
        .count()
        <= flumen_model::AI_PATH_DEPTH_MAX
}

/// How many levels `id` sits under `start`: 1 for a folder directly in it.
/// `None` when it isn't under it.
fn depth_under(lib: &AppLibrary, id: FolderId, start: Option<FolderId>) -> Option<usize> {
    let mut level = 0;
    let mut at = Some(id);
    while let Some(folder) = at {
        if Some(folder) == start {
            return Some(level);
        }
        level += 1;
        if level > flumen_model::AI_PATH_DEPTH_MAX + 64 {
            return None;
        }
        at = lib.folder(folder).and_then(|f| f.parent());
    }
    start.is_none().then_some(level)
}

/// The line a folder's `Index` note gives for a listing, when the scope
/// sees that note.
fn index_line(lib: &AppLibrary, folder: Option<FolderId>, scope: &AiScope) -> Option<String> {
    let index = lib.ai_folder_index(folder, scope)?;
    lib.index_line(index, scope)
}

/// A note in a listing: its path, kind, and when it last changed. Paths
/// name notes, so the id comes only with `detail: "full"`.
pub(super) fn note_entry(lib: &AppLibrary, call: &Call, note: &Space, detail: bool) -> Value {
    let mut entry = Map::new();
    entry.insert(
        "path".into(),
        json!(lib.ai_note_path(note.id(), &call.scope).unwrap_or_default()),
    );
    if detail {
        entry.insert("id".into(), json!(note.id().to_string()));
    }
    entry.insert("kind".into(), json!(kind_of(note.layout())));
    entry.insert("changed".into(), json!(stamp(note.updated_at())));
    let tags = shown_tags(lib, note, call.tag());
    if detail || !tags.is_empty() {
        entry.insert("tags".into(), json!(tags));
    }
    if detail {
        entry.insert("created".into(), json!(stamp(note.created_at())));
        if note.is_favorite() {
            entry.insert("favorite".into(), json!(true));
        }
    }
    Value::Object(entry)
}

/// The tags the visible notes carry besides the allowlist tag, the most
/// used first, with how many notes carry each.
fn tag_counts(lib: &AppLibrary, call: &Call, notes: &[&Space]) -> Vec<Value> {
    let allow = parse_allowlist_tag(call.tag()).map(|t| t.key());
    let mut counts: HashMap<String, usize> = HashMap::new();
    for note in notes {
        for tag in note.tags().iter().filter_map(|id| lib.tag(*id)) {
            if Some(tag.key()) != allow {
                *counts.entry(tag.name().as_str().to_owned()).or_default() += 1;
            }
        }
    }
    let mut tags: Vec<(String, usize)> = counts.into_iter().collect();
    tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    tags.into_iter()
        .take(TAGS)
        .map(|(tag, notes)| json!({ "tag": tag, "notes": notes }))
        .collect()
}

/// The visible notes in the Trash, the last trashed first.
fn browse_trash<H: Host>(host: &mut H, call: &Call, most: usize) -> Value {
    let now = host.now();
    host.lib(|lib| {
        let trashed = lib.ai_trashed_notes(&call.scope);
        let total = trashed.len();
        let notes: Vec<Value> = trashed
            .into_iter()
            .take(most)
            .map(|(note, at)| trashed_entry(lib, call, note, at, now, most == NOTES_FULL))
            .collect();
        let mut out = json!({ "trash": true, "notes": notes });
        if total > most {
            out["more"] = json!(total - most);
        }
        out
    })
}

/// A note in the Trash as every reply names it.
pub(super) fn trashed_entry(
    lib: &AppLibrary,
    call: &Call,
    note: &Space,
    at: flumen_model::Timestamp,
    now: flumen_model::Timestamp,
    detail: bool,
) -> Value {
    let mut entry = json!({
        "path": lib.ai_note_path(note.id(), &call.scope).unwrap_or_default(),
        "kind": kind_of(note.layout()),
        "trashed": stamp(at),
        "days_left": days_left(at, now),
    });
    if detail {
        entry["id"] = json!(note.id().to_string());
    }
    let tags = shown_tags(lib, note, call.tag());
    if !tags.is_empty() {
        entry["tags"] = json!(tags);
    }
    entry
}
