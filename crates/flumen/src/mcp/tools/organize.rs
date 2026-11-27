//! `organize`, `trash`, and `restore`: moving, renaming, and tagging
//! several notes at once, and the Trash. Each checks every note before it
//! changes any, so one bad note leaves everything as it was.

use flumen_model::{SpaceId, TRASH_RETENTION_DAYS, TagName, Timestamp, parse_allowlist_tag};
use serde_json::{Value, json};

use super::browse::trashed_entry;
use super::create::title_arg;
use super::{
    Call, Host, Reply, keep_after, keep_before, require_trash, require_write, resolve_note,
    shown_tags, str_arg, tag_names, tags_normalized, text,
};
use crate::shell::AppLibrary;

/// The call's `notes`, each resolved among `active` or trashed notes, with
/// repeats left out. One that can't be found fails the call.
fn notes_arg(
    lib: &AppLibrary,
    call: &Call,
    args: &Value,
    now: Timestamp,
    trashed: bool,
) -> Result<Vec<SpaceId>, String> {
    let mut ids: Vec<SpaceId> = vec![];
    let raws = args.get("notes").and_then(Value::as_array);
    for (ix, raw) in raws
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .enumerate()
    {
        let field = format!("notes[{ix}]");
        let id = match trashed {
            false => resolve_note(lib, call, &field, raw, now),
            true => lib.ai_resolve_trashed(raw, &call.scope).map_err(|err| {
                // An active note says so; anything else reads as missing.
                match lib.ai_resolve_note(raw, &call.scope) {
                    Ok(active) => format!(
                        "{field}: \"{}\" isn't in the Trash; it is an active note already",
                        lib.ai_note_path(active, &call.scope).unwrap_or_default()
                    ),
                    Err(_) => format!("{field}: {err} (browse with trash: true lists the Trash)"),
                }
            }),
        }
        .map_err(unchanged)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// `why`, saying too that the call changed nothing.
fn unchanged(why: String) -> String {
    match why.ends_with('.') {
        true => format!("{why} Nothing was changed."),
        false => format!("{why}; nothing was changed"),
    }
}

pub(super) async fn organize<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let scope = &call.scope;
    let now = host.now();
    let rename = title_arg(args, "rename")?;
    let add = tag_names(args, "add_tags")?;
    let remove = tag_names(args, "remove_tags")?;
    let move_to = str_arg(args, "move_to");
    if rename.is_none() && move_to.is_none() && add.is_empty() && remove.is_empty() {
        return Err("nothing to do: give move_to, rename, add_tags, or remove_tags".into());
    }
    if let Some(both) = add
        .iter()
        .find(|name| remove.iter().any(|other| other.key() == name.key()))
    {
        return Err(format!(
            "remove_tags: {:?} is in add_tags too; give it in one",
            both.as_str()
        ));
    }
    let allow = parse_allowlist_tag(call.tag()).map(|tag| tag.key());

    // Everything is checked before anything changes.
    let ids = host.lib(|lib| -> Result<Vec<SpaceId>, String> {
        let ids = notes_arg(lib, call, args, now, false)?;
        if rename.is_some() && ids.len() != 1 {
            return Err(format!(
                "rename: it names one note, and notes holds {}; rename them one call each",
                ids.len()
            ));
        }
        for id in &ids {
            let note = lib.space(*id).ok_or_else(super::gone)?;
            let path = lib.ai_note_path(*id, scope).unwrap_or_default();
            for name in &remove {
                let carried = note
                    .tags()
                    .iter()
                    .filter_map(|tag| lib.tag(*tag))
                    .any(|tag| tag.key() == name.key());
                if !carried {
                    return Err(format!(
                        "remove_tags: \"{path}\" doesn't carry {:?}; its tags are {}; nothing was changed",
                        name.as_str(),
                        shown_tags(lib, note, call.tag()).join(", ")
                    ));
                }
                // Outside a shared folder the tag is what shares the note,
                // and a move in this call could only take it there.
                if Some(name.key()) == allow && (!lib.ai_tag_removable(*id) || move_to.is_some()) {
                    return Err(format!(
                        "remove_tags: #{} is what shares \"{path}\" with AI apps, since its folder isn't shared, so it stays; the user can take it off in Flumen; nothing was changed",
                        call.tag()
                    ));
                }
            }
        }
        Ok(ids)
    })?;

    for id in &ids {
        keep_before(host, *id);
    }
    let taken_off = host.lib(|lib| tags_normalized(lib, args, &["remove_tags"]));
    let out = host.lib_mut(|lib| -> Result<Value, String> {
        // The folder is made once, before any note moves into it.
        let folder = match move_to {
            Some(path) => Some(
                lib.ai_ensure_folder(path, scope, now)
                    .map_err(|err| unchanged(format!("move_to: {err}")))?,
            ),
            None => None,
        };
        for id in &ids {
            if let Some(folder) = folder {
                lib.ai_move_note(*id, folder, scope, now).map_err(|_| {
                    "move_to: a note can't go there; nothing more was changed".to_owned()
                })?;
            }
            if let Some(title) = rename {
                lib.rename_space(*id, title, now);
            }
            retag(lib, call, *id, &add, &remove, now)?;
        }
        let notes: Vec<Value> = ids
            .iter()
            .map(|id| {
                // Paths name notes, so the reply holds no id.
                let mut entry = json!({ "path": lib.ai_note_path(*id, scope).unwrap_or_default() });
                if (!add.is_empty() || !remove.is_empty())
                    && let Some(note) = lib.space(*id)
                {
                    entry["tags"] = json!(shown_tags(lib, note, call.tag()));
                }
                entry
            })
            .collect();
        let mut out = json!({ "notes": notes });
        let mut renamed = tags_normalized(lib, args, &["add_tags"]);
        renamed.extend(taken_off);
        if !renamed.is_empty() {
            out["tags_normalized"] = Value::Array(renamed);
        }
        Ok(out)
    })?;
    for id in &ids {
        keep_after(host, call, *id);
    }
    Ok(text(out))
}

/// Puts tags on a note and takes tags off it, which marks it changed.
fn retag(
    lib: &mut AppLibrary,
    call: &Call,
    id: SpaceId,
    add: &[TagName],
    remove: &[TagName],
    now: Timestamp,
) -> Result<(), String> {
    if add.is_empty() && remove.is_empty() {
        return Ok(());
    }
    lib.ai_touch_note(id, &call.scope, now);
    for name in add {
        lib.tag_space(id, name, now)
            .map_err(|_| format!("add_tags: the note can't take {:?}", name.as_str()))?;
    }
    for name in remove {
        let tag = lib
            .tags()
            .find(|tag| tag.key() == name.key())
            .map(|tag| tag.id());
        if let Some(tag) = tag {
            lib.untag_space(id, tag)
                .map_err(|_| format!("remove_tags: {:?} can't come off the note", name.as_str()))?;
        }
    }
    Ok(())
}

/// Moves visible notes to the Trash, all or none. Nothing is deleted for
/// good: the user, or `restore`, brings them back.
pub(super) fn trash<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_trash(&call.settings)?;
    let now = host.now();
    let ids = host.lib(|lib| notes_arg(lib, call, args, now, false))?;
    for id in &ids {
        keep_before(host, *id);
    }
    let trashed = host.lib_mut(|lib| {
        for id in &ids {
            lib.trash_space(*id, now);
        }
        ids.iter()
            .filter_map(|id| Some(trashed_entry(lib, call, lib.space(*id)?, now, now, false)))
            .collect::<Vec<Value>>()
    });
    for id in &ids {
        keep_after(host, call, *id);
    }
    Ok(text(json!({
        "trashed": trashed,
        "about": format!("In the Trash for {TRASH_RETENTION_DAYS} days; restore brings them back."),
    })))
}

/// Brings visible notes back from the Trash, all or none, as they were.
pub(super) fn restore<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_trash(&call.settings)?;
    let now = host.now();
    let ids = host.lib(|lib| notes_arg(lib, call, args, now, true))?;
    for id in &ids {
        keep_before(host, *id);
    }
    let restored = host.lib_mut(|lib| {
        for id in &ids {
            lib.restore_space(*id, now);
        }
        ids.iter()
            .map(|id| super::note_ref(lib, &call.scope, *id))
            .collect::<Vec<Value>>()
    });
    for id in &ids {
        keep_after(host, call, *id);
    }
    Ok(text(json!({ "restored": restored })))
}
