//! `context`: what an agent reads before work that depends on the project
//! or the layout. The one-call jobs (`note`, `log`, `decide`, `tick`, and
//! the rest) don't need it first.

use flumen_model::{AiHome, AiScope, FolderId};
use serde_json::{Value, json};

use super::caller::last_part;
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
        Some(raw) => Some(named_project(host, call, raw).await?),
        None => None,
    };
    let named_scope = named.map(|id| call.scope.clone().with_project(Some(id)));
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
    let language = host.language();
    let out = host.lib(|lib| {
        let home = lib.ai_home(scope);
        let context = match reads {
            true => lib.ai_context(scope),
            false => flumen_model::AiContext::default(),
        };
        let project = context.project.as_ref().map(|path| {
            let mut project = json!({ "path": path });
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
            "language": language,
            "ui_language": language,
            "notes_language": call.workspace.as_ref().and_then(|w| w.languages.get("default")).map(|s| super::locale::tag(s)).unwrap_or_else(|| if context.setup_done || super::locale::field(&context.always,"notes_language").is_some(){super::locale::tag(super::locale::language(&context.always))}else{super::locale::tag(language)}),
            "date_format":super::locale::field(&context.always,"date_format").unwrap_or("YYYY-MM-DD"),
            "home": home_text(lib, home),
            "project": project,
            "save_to": save_to(lib, scope),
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
            && let Some(index) = lib.ai_home_index(home, scope)
            && let Some(line) = lib.index_line(index, scope)
        {
            out["index"] = json!(line);
        }
        if !carries_preferences {
            let rules:Vec<_>=context.always.iter().map(|line|{
                line.strip_suffix(", Flumen setup)").and_then(|s|s.rsplit_once(" (")).filter(|(_,stamp)|stamp.len()==10 && stamp.chars().all(|c|c.is_ascii_digit()||c=='-')).map_or(line.as_str(),|(rule,_)|rule)
            }).collect();
            out["always"]=json!(rules);
            if context.always_truncated {
                out["always_more"] = json!(format!(
                    "{} holds more than 10 lines; only these reach every session",
                    lib.ai_home_join(home, "Preferences/Index")
                ));
            }
        }
        // The topics by name for every app, as its instructions may be older
        // than a topic. They do tell it of the one named like this project.
        let here = [
            context.project.as_deref().and_then(last_part),
            call.client.cwd.as_deref().and_then(last_part),
        ];
        let topics: Vec<&String> = context
            .topics
            .iter()
            .filter(|topic| {
                let own = |name: &&str| name.to_lowercase() == topic.to_lowercase();
                !carries_preferences || !here.iter().flatten().any(own)
            })
            .collect();
        if !topics.is_empty() {
            out["preference_topics"] = json!(topics);
        }
        if let Value::Object(fields) = &mut out {
            if let Some(w)=&call.workspace{let mut details=w.details();for key in ["pages","project_pages","templates"]{details.as_object_mut().expect("workspace details are an object").remove(key);}fields.insert("workspace".into(),details);}
            fields.extend(context_places(lib, call, project_folder, &places));
        }
        if let Some(model) = &call.model {
            out["model"] = json!(model);
        }
        out
    });
    Ok(text(out))
}

/// The folder `raw` names as `context`'s `project`.
async fn named_project<H: Host>(host: &mut H, call: &Call, raw: &str) -> Result<FolderId, String> {
    let root = places(host, call, None).await;
    host.lib(|lib| project_folder(lib, call, &root.projects, Some(raw)))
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

/// Where a new note goes when a call names no folder: the project folder,
/// else the home (`AI`, or the top level in the older layout).
pub(super) fn save_to(lib: &AppLibrary, scope: &AiScope) -> String {
    match lib.ai_project(scope) {
        Some(project) => lib.folder_path(project),
        None => lib.ai_home_path(lib.ai_home(scope)),
    }
}

/// The home as `context` names it: `AI`, or `/`, the top level, in the
/// older layout or while the person's own private `AI` takes the name.
pub(super) fn home_text(lib: &AppLibrary, home: AiHome) -> String {
    match home {
        AiHome::Folder(_) => lib.ai_home_path(home),
        AiHome::Top | AiHome::Taken => "/".to_owned(),
    }
}
