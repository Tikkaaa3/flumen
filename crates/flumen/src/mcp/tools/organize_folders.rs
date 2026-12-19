//! `organize` with `folders`: an AI app moves a folder whole, renames one,
//! or removes an empty one. Only a folder shared with AI apps, and never
//! the AI folder's own layout (the home, Preferences, Skills, and the
//! folders `## Places` names). Sharing never changes: after the call AI apps
//! see the same notes and folders, under their new paths. Every change is
//! one row in Recent AI changes with Undo, and the reply gives the call
//! that puts it back.

use std::collections::BTreeSet;

use flumen_model::{
    AI_FOLDER, FolderEdit, FolderEditKind, FolderId, PREFERENCES_FOLDER, SKILLS_FOLDER, SpaceId,
    Timestamp,
};
use serde_json::{Value, json};

use super::places::{Places, Quick};
use super::{Call, Host, Reply, call_text, str_arg, text};
use crate::mcp::changes::StagedFolder;
use crate::shell::AppLibrary;

/// What the call asks of its folders.
enum Ask<'a> {
    Move(&'a str),
    Rename(&'a str),
    Remove,
}

pub(super) async fn organize_folders<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    let scope = &call.scope;
    let now = host.now();
    for key in ["add_tags", "remove_tags", "star", "cover"] {
        if args.get(key).is_some() {
            return Err(format!(
                "{key}: it is for notes; a folder is moved (move_to), renamed (rename), or removed (remove: true); nothing was changed"
            ));
        }
    }
    let move_to = str_arg(args, "move_to");
    let rename = str_arg(args, "rename");
    let remove = args.get("remove").and_then(Value::as_bool) == Some(true);
    let ask = match (move_to, rename, remove) {
        (Some(to), None, false) => Ask::Move(to),
        (None, Some(name), false) => Ask::Rename(name),
        (None, None, true) => Ask::Remove,
        (None, None, false) => {
            return Err("nothing to do: with folders give move_to, rename, or remove: true".into());
        }
        _ => {
            return Err(
                "folders: give one of move_to, rename, and remove in a call; nothing was changed"
                    .into(),
            );
        }
    };
    let places = super::places::places(host, call, None).await;
    let ids = host.lib(|lib| folders_arg(lib, call, args, &places))?;
    if let Ask::Rename(_) = ask
        && ids.len() != 1
    {
        return Err(format!(
            "rename: it names one folder, and folders holds {}; rename them one call each",
            ids.len()
        ));
    }
    let edits = host.lib_mut(|lib| -> Result<Vec<(FolderEdit, String)>, String> {
        let seen_notes = visible_notes(lib, call);
        let seen_folders: BTreeSet<FolderId> =
            lib.ai_visible_folders(scope).into_iter().collect();
        let live: BTreeSet<FolderId> = lib.folders().map(|f| f.id()).collect();
        let mut edits: Vec<(FolderEdit, String)> = vec![];
        let done = match &ask {
            Ask::Move(to) => move_all(lib, call, &ids, to, now, &mut edits),
            Ask::Rename(name) => rename_one(lib, call, ids[0], name, now, &mut edits),
            Ask::Remove => remove_all(lib, &ids, now, &mut edits),
        };
        // What AI apps see stays the same; a folder made for move_to is
        // the one thing more.
        let made: BTreeSet<FolderId> = lib
            .folders()
            .map(|f| f.id())
            .filter(|id| !live.contains(id))
            .collect();
        let done = done.and_then(|()| {
            let now_folders: BTreeSet<FolderId> =
                lib.ai_visible_folders(scope).into_iter().collect();
            let lost: Vec<String> = seen_folders
                .difference(&now_folders)
                .map(|id| lib.folder_path(*id))
                .collect();
            if let (Ask::Move(_), Some(lost)) = (&ask, lost.first()) {
                return Err(format!(
                    "move_to: AI apps would no longer see the folder \"{lost}\", since nothing else in it is theirs; move the notes instead, or the user moves the folder in Flumen; nothing was changed"
                ));
            }
            let gained = now_folders
                .difference(&seen_folders)
                .any(|id| !made.contains(id));
            if gained || visible_notes(lib, call) != seen_notes {
                return Err(
                    "folders: this change would change what AI apps can see; nothing was changed"
                        .into(),
                );
            }
            Ok(())
        });
        if let Err(why) = done {
            // Taken back here too, for a host that runs no trial.
            for (edit, _) in edits.iter().rev() {
                let _ = lib.undo_ai_folder_edit(edit, now);
            }
            for id in made {
                let _ = lib.delete_folder(id, now);
            }
            return Err(why);
        }
        Ok(edits)
    })?;
    let out = host.lib(|lib| reply(lib, call, &edits));
    for (edit, before) in &edits {
        let staged = host.lib(|lib| staged(lib, edit, before));
        if let Some(staged) = staged {
            host.changes(|changes| changes.stage_folder(staged));
        }
    }
    Ok(text(out))
}

/// The ids of the notes the app sees now.
fn visible_notes(lib: &AppLibrary, call: &Call) -> BTreeSet<SpaceId> {
    lib.ai_visible_notes(&call.scope)
        .iter()
        .map(|note| note.id())
        .collect()
}

/// The call's `folders`, each a folder AI apps may change whole: one that
/// shows, shared with them, and not part of the AI folder's layout. Repeats
/// are left out.
fn folders_arg(
    lib: &AppLibrary,
    call: &Call,
    args: &Value,
    places: &Places,
) -> Result<Vec<FolderId>, String> {
    let scope = &call.scope;
    let raws: Vec<&str> = args
        .get("folders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if raws.is_empty() {
        return Err("folders: give the path of at least one folder".into());
    }
    let layout = layout_folders(lib, call, places);
    let mut ids: Vec<FolderId> = vec![];
    for (ix, raw) in raws.into_iter().enumerate() {
        let field = format!("folders[{ix}]");
        let id = match lib.ai_resolve_folder(raw, scope) {
            Ok(Some(id)) => id,
            Ok(None) => {
                return Err(format!(
                    "{field}: that is the top level, not a folder; give a folder's path"
                ));
            }
            Err(err) => return Err(super::organize::unchanged(format!("{field}: {err}"))),
        };
        let path = lib.folder_path(id);
        if !lib.folder_shared(id) {
            return Err(format!(
                "{field}: \"{path}\" isn't shared with AI apps as a whole, so an AI app can't move, rename, or remove it; move its notes with notes instead, or the user shares the folder in Flumen (right-click it, Share with AI); nothing was changed"
            ));
        }
        if layout.iter().any(|part| lib.folder_within(*part, id)) {
            return Err(format!(
                "{field}: \"{path}\" is part of the layout AI apps keep their notes in, so only the user moves, renames, or removes it, in Flumen; one project's, topic's, or skill's folder inside it may be moved or renamed; nothing was changed"
            ));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The folders of the AI folder's own layout: the home itself, its
/// Preferences and Skills, and the folders its `Index` names under Places
/// for projects, topics, and quick notes.
fn layout_folders(lib: &AppLibrary, call: &Call, places: &Places) -> Vec<FolderId> {
    let scope = &call.scope;
    let home = lib.ai_home(scope);
    let mut out: Vec<FolderId> = home.folder().into_iter().collect();
    for name in [PREFERENCES_FOLDER, SKILLS_FOLDER] {
        out.extend(lib.ai_home_child(home, name, scope));
    }
    let mut paths = vec![places.projects.as_str(), places.topics.as_str()];
    if let Quick::Folder(quick) = &places.quick {
        paths.push(quick);
    }
    for path in paths {
        if let Ok(Some(id)) = lib.ai_resolve_folder(path, scope) {
            out.push(id);
        }
    }
    out
}

/// The path of `folder`, or `""` for the top level.
fn path_of(lib: &AppLibrary, folder: Option<FolderId>) -> String {
    folder.map(|id| lib.folder_path(id)).unwrap_or_default()
}

/// Why `name` can't go in `parent`: a folder there has it (named when AI
/// apps see it), or it would be the AI folder's name at the top level.
fn name_taken(
    lib: &AppLibrary,
    call: &Call,
    parent: Option<FolderId>,
    name: &str,
    own: FolderId,
    field: &str,
) -> Option<String> {
    let place = match parent {
        Some(_) => format!("\"{}\"", path_of(lib, parent)),
        None => "the top level".to_owned(),
    };
    let clash = lib
        .child_folders(parent)
        .into_iter()
        .find(|folder| folder.id() != own && folder.name().to_lowercase() == name.to_lowercase());
    if let Some(clash) = clash {
        return Some(match lib.ai_folder_shows(clash.id(), &call.scope) {
            true => format!(
                "{field}: {place} has a folder named \"{}\" already, and folders don't merge; rename one first, or move the notes; nothing was changed",
                clash.name()
            ),
            false => format!(
                "{field}: a folder named \"{name}\" can't go in {place}; give it another name first; nothing was changed"
            ),
        });
    }
    if parent.is_none() && name.eq_ignore_ascii_case(AI_FOLDER) {
        let was = lib
            .folder(own)
            .map(|f| f.name().to_owned())
            .unwrap_or_default();
        if !(was.eq_ignore_ascii_case(AI_FOLDER)
            && lib.folder(own).and_then(|f| f.parent()).is_none())
        {
            return Some(format!(
                "{field}: a folder named \"{name}\" at the top level is the AI folder, which only the user makes; give it another name; nothing was changed"
            ));
        }
    }
    None
}

fn move_all(
    lib: &mut AppLibrary,
    call: &Call,
    ids: &[FolderId],
    to: &str,
    now: Timestamp,
    edits: &mut Vec<(FolderEdit, String)>,
) -> Result<(), String> {
    let into = lib
        .ai_ensure_folder(to, &call.scope, now)
        .map_err(|err| super::organize::unchanged(format!("move_to: {err}")))?;
    for id in ids {
        let path = lib.folder_path(*id);
        if into.is_some_and(|into| lib.folder_within(into, *id)) {
            return Err(format!(
                "move_to: \"{}\" is \"{path}\" or a folder inside it, and a folder can't go into itself; nothing was changed",
                path_of(lib, into)
            ));
        }
        let name = lib
            .folder(*id)
            .map(|f| f.name().to_owned())
            .unwrap_or_default();
        if lib.folder(*id).and_then(|f| f.parent()) != into
            && let Some(why) = name_taken(lib, call, into, &name, *id, "move_to")
        {
            return Err(why);
        }
        let edit = lib
            .ai_move_folder(*id, into, now)
            .map_err(|_| format!("move_to: \"{path}\" can't go there; nothing was changed"))?;
        edits.push((edit, path));
    }
    Ok(())
}

fn rename_one(
    lib: &mut AppLibrary,
    call: &Call,
    id: FolderId,
    name: &str,
    now: Timestamp,
    edits: &mut Vec<(FolderEdit, String)>,
) -> Result<(), String> {
    let name = name.trim();
    if name.contains(['/', '\\']) {
        return Err(
            "rename: a folder's name can't hold a slash; to put it in another folder, give move_to; nothing was changed"
                .into(),
        );
    }
    if flumen_model::folder_name(name).is_none() {
        return Err("rename: it is empty; give the folder's new name".into());
    }
    // Names the store or a path can't carry: a control character (the
    // store reads a NUL as the name's end), and only dots, which a path
    // reads as "here" or "up".
    if name.chars().any(|c| c.is_control() && !c.is_whitespace())
        || name.chars().all(|c| c == '.' || c.is_whitespace())
    {
        return Err(
            "rename: a folder's name needs letters or digits, and can't hold a control character; nothing was changed"
                .into(),
        );
    }
    let path = lib.folder_path(id);
    let parent = lib.folder(id).and_then(|f| f.parent());
    if let Some(why) = name_taken(lib, call, parent, name, id, "rename") {
        return Err(why);
    }
    let edit = lib
        .ai_rename_folder(id, name, now)
        .map_err(|_| format!("rename: \"{path}\" can't take that name; nothing was changed"))?;
    edits.push((edit, path));
    Ok(())
}

fn remove_all(
    lib: &mut AppLibrary,
    ids: &[FolderId],
    now: Timestamp,
    edits: &mut Vec<(FolderEdit, String)>,
) -> Result<(), String> {
    for (ix, id) in ids.iter().enumerate() {
        let path = lib.folder_path(*id);
        if !lib.folder_is_empty(*id) {
            return Err(format!(
                "folders[{ix}]: \"{path}\" isn't empty, and remove takes only a folder that holds nothing at all, in the Trash too; move or trash what it holds first; nothing was changed"
            ));
        }
        let edit = lib.ai_remove_folder(*id, now).map_err(|_| {
            format!("folders[{ix}]: \"{path}\" can't be removed; nothing was changed")
        })?;
        edits.push((edit, path));
    }
    Ok(())
}

/// How many notes the app sees in `folder`, at any depth.
fn notes_in(lib: &AppLibrary, call: &Call, folder: FolderId) -> usize {
    lib.ai_visible_notes(&call.scope)
        .iter()
        .filter(|note| {
            lib.space_folder(note.id())
                .is_some_and(|at| lib.folder_within(at, folder))
        })
        .count()
}

/// Each folder's new path and how many notes went with it, and the call
/// that puts it back.
fn reply(lib: &AppLibrary, call: &Call, edits: &[(FolderEdit, String)]) -> Value {
    let mut folders: Vec<Value> = vec![];
    let mut undo: Vec<String> = vec![];
    // Moved folders go back one call per folder they came from.
    let mut back: Vec<(Option<FolderId>, Vec<String>)> = vec![];
    for (edit, before) in edits {
        let id = edit.folder;
        match edit.kind {
            FolderEditKind::Removed => folders.push(json!({ "removed": before })),
            FolderEditKind::Moved | FolderEditKind::Renamed => {
                let path = lib.folder_path(id);
                folders.push(json!({
                    "path": path,
                    "from": before,
                    "notes": notes_in(lib, call, id),
                }));
                if edit.kind == FolderEditKind::Renamed {
                    undo.push(call_text(
                        call,
                        "organize",
                        json!({ "folders": [path], "rename": edit.before.name }),
                    ));
                } else if edit.before.parent != edit.after.parent {
                    match back.iter_mut().find(|(at, _)| *at == edit.before.parent) {
                        Some((_, paths)) => paths.push(path),
                        None => back.push((edit.before.parent, vec![path])),
                    }
                }
            }
        }
    }
    for (parent, paths) in back {
        undo.push(call_text(
            call,
            "organize",
            json!({ "folders": paths, "move_to": path_of(lib, parent) }),
        ));
    }
    let mut out = json!({ "folders": folders });
    match undo.len() {
        0 if edits.iter().any(|(e, _)| e.kind == FolderEditKind::Removed) => {
            out["undo"] = json!(
                "an empty folder comes back with the next note saved in it (folder=\"its path\"); the user can also undo this in Flumen, Settings, AI apps, Recent AI changes"
            );
        }
        0 => {}
        1 => out["undo"] = json!(undo[0]),
        _ => out["undo"] = json!(undo),
    }
    out
}

/// The row Recent AI changes keeps for `edit`, `before` the folder's path
/// before it.
fn staged(lib: &AppLibrary, edit: &FolderEdit, before: &str) -> Option<StagedFolder> {
    let (path, what) = match edit.kind {
        FolderEditKind::Moved if edit.before.parent == edit.after.parent => return None,
        FolderEditKind::Moved => (
            lib.folder_path(edit.folder),
            format!("moved the folder from {before}"),
        ),
        FolderEditKind::Renamed if edit.before.name == edit.after.name => return None,
        FolderEditKind::Renamed => (
            lib.folder_path(edit.folder),
            format!("renamed the folder from {before}"),
        ),
        FolderEditKind::Removed => (before.to_owned(), "removed the folder".to_owned()),
    };
    Some(StagedFolder {
        edit: edit.clone(),
        path,
        what,
    })
}
