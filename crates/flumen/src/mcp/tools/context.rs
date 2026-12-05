//! `context`: what an agent reads before work that depends on the project
//! or the layout. The one-call jobs (`note`, `log`, `decide`, `tick`, and
//! the rest) don't need it first.

use flumen_model::{AI_FOLDER, AiScope, FolderId};
use serde_json::{Value, json};

use super::places::{context_places, places, project_folder};
use super::{Call, Host, Reply, str_arg, text};
use crate::shell::AppLibrary;

/// How much of the project's `Index` `context` carries when the app's
/// instructions don't hold it already.
const PROJECT_INDEX_CHARS: usize = 600;

pub(super) async fn context<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    // A project the call names answers as the connection's own would,
    // found the way `log` and `decide` find theirs.
    let own = host.lib(|lib| lib.ai_project(&call.scope));
    let named = match str_arg(args, "project").filter(|raw| !raw.trim().is_empty()) {
        Some(raw) => Some(named_project(host, call, raw, own).await?),
        None => None,
    };
    let named_scope = named.map(|id| call.scope.clone().with_project(Some(id), call.scope.strict));
    let scope = named_scope.as_ref().unwrap_or(&call.scope);
    let reads = call.settings.notes_access.can_read();
    // What the app's own instructions already hold isn't sent again.
    let carries_preferences = call.client.carries_preferences(&call.settings);
    let carries_index =
        call.client.carries_project_index() && named.is_none_or(|id| Some(id) == own);

    // The preferences and Index notes are read from their own text. With
    // notes off, none of them are.
    if reads {
        let needed: Vec<_> = host.lib(|lib| {
            lib.ai_context_notes(scope)
                .into_iter()
                .filter(|note| lib.needs_document(*note))
                .collect()
        });
        for note in needed {
            let _ = host.load(note).await;
        }
    }
    // Where things go, from the `## Places` sections and the defaults.
    let project_folder = host.lib(|lib| lib.ai_project(scope));
    let places = places(host, call, project_folder).await;
    let out = host.lib(|lib| {
        let context = match reads {
            true => lib.ai_context(scope),
            false => flumen_model::AiContext {
                strict: scope.strict,
                ..Default::default()
            },
        };
        let project = context.project.as_ref().map(|path| {
            let mut project = json!({ "path": path, "strict": context.strict });
            if !carries_index && let Some(index) = &context.project_index {
                project["index"] = json!(cut_index(index, path));
            }
            project
        });
        let mut out = json!({
            "setup": match context.setup_done {
                true => "done",
                false => "not run",
            },
            "app": call.client.app_name,
            "project": project,
            "save_to": save_to(lib, scope, context.setup_done),
            "access": {
                "notes": match (reads, call.settings.notes_access.can_write()) {
                    (_, true) => "edit",
                    (true, false) => "read",
                    (false, false) => "off",
                },
                "tasks": call.settings.allow_tasks,
                "timer": call.settings.allow_timer,
                "trash": call.settings.can_trash(),
            },
        });
        // The top-level Index's first line says what it is; the layout it
        // holds is what `places` gives, and the tools keep the rest.
        if reads
            && !scope.strict
            && let Some(index) = lib.ai_folder_index(None, scope)
            && let Some(line) = lib.index_line(index, scope)
        {
            out["index"] = json!(line);
        }
        if !carries_preferences {
            out["always"] = json!(context.always);
            if !context.topics.is_empty() {
                out["topics"] = json!(context.topics);
            }
            if context.always_truncated {
                out["always_more"] =
                    json!("Preferences/Index holds more than 10 lines; only these reach every session");
            }
        }
        if let Value::Object(fields) = &mut out {
            fields.extend(context_places(lib, call, project_folder, &places));
        }
        if context.strict && context.project.is_none() {
            out["note"] = json!(
                "this connection is strict and has no project folder yet, so it sees no notes; ask the user to allow the project it asks for, or pick one, in Flumen Settings, Local AI, under this app"
            );
        }
        if let Some(model) = &call.model {
            out["model"] = json!(model);
        }
        out
    });
    Ok(text(out))
}

/// The folder `raw` names as `context`'s `project`. A strict connection
/// may name only its own.
async fn named_project<H: Host>(
    host: &mut H,
    call: &Call,
    raw: &str,
    own: Option<FolderId>,
) -> Result<FolderId, String> {
    let root = places(host, call, None).await;
    let id = host.lib(|lib| project_folder(lib, call, &root.projects, Some(raw)))?;
    if call.scope.strict && Some(id) != own {
        let own = host.lib(|lib| own.map(|p| lib.folder_path(p)).unwrap_or_default());
        return Err(format!(
            "project: this connection is strict and works only in \"{own}\"; leave project out"
        ));
    }
    Ok(id)
}

/// The project's `Index`, cut to [`PROJECT_INDEX_CHARS`] with where to
/// read the rest.
fn cut_index(index: &str, project: &str) -> String {
    if index.chars().count() <= PROJECT_INDEX_CHARS {
        return index.to_owned();
    }
    let cut: String = index.chars().take(PROJECT_INDEX_CHARS).collect();
    format!("{}… (read {project}/Index for the rest)", cut.trim_end())
}

/// Where a new note goes when a call names no folder: the project folder;
/// else `AI`, until setup has run; else the top level.
pub(super) fn save_to(lib: &AppLibrary, scope: &AiScope, setup_done: bool) -> String {
    match lib.ai_project(scope) {
        Some(project) => lib.folder_path(project),
        None if setup_done => String::new(),
        None => AI_FOLDER.to_owned(),
    }
}
