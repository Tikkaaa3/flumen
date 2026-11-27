//! `context`: what an agent reads at the start of a task, and where it
//! says which model it is.

use flumen_model::{AI_FOLDER, AiScope};
use serde_json::{Value, json};

use super::places::{context_places, places};
use super::{Call, Host, ModelMemory, Reply, str_arg, text};
use crate::shell::AppLibrary;

pub(super) async fn context<H: Host>(
    host: &mut H,
    call: &Call,
    args: &Value,
    memory: &ModelMemory,
) -> Reply {
    let scope = &call.scope;
    let now = host.now();
    if let Some(model) = str_arg(args, "model") {
        memory.remember(&call.client, model, now);
    }
    let model = memory.model(&call.client, now);
    let reads = call.settings.notes_access.can_read();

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
            json!({
                "path": path,
                "strict": context.strict,
                "index": context.project_index,
            })
        });
        let mut out = json!({
            "setup": match context.setup_done {
                true => "done",
                false => "not run",
            },
            "app": call.client.app_name,
            "via": call.client.via,
            "project": project,
            "always": context.always,
            "topics": context.topics,
            "root_index": context.root_index,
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
        if let Value::Object(fields) = &mut out {
            fields.extend(context_places(lib, call, project_folder, &places));
        }
        if context.always_truncated {
            out["always_more"] = json!("Preferences/Index holds more than 10 lines; only these reach every session");
        }
        if context.strict && context.project.is_none() {
            out["note"] = json!(
                "this connection is strict and has no project folder, so it sees no notes; the user picks one in Flumen Settings"
            );
        }
        if let Some(model) = model {
            out["model"] = json!(model);
        }
        out
    });
    Ok(text(out))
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
