//! Who is calling: the `client` part of a pipe request, the scope its
//! connection gives it, and the model name it gave `context`.
//!
//! Any local process can open the pipe and say it is any app, so a strict
//! connection keeps an agent in its project rather than guarding against
//! one that lies. Still, nothing here ever widens what a request sees past
//! the scope it works out to.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use flumen_model::{AiScope, Timestamp};
use flumen_store::AI_NAME_MAX;
use serde_json::{Value, json};

use crate::mcp::settings::{APP_KEYS, ConnectionSettings, McpSettings};
use crate::shell::AppLibrary;

/// How long Flumen remembers the model an app gave `context`.
const MODEL_KEPT_MS: i64 = 4 * 60 * 60 * 1000;
/// The most apps and folders a model is remembered for at once.
const MODELS_KEPT: usize = 200;
/// The file in the data folder that keeps the remembered models, so a
/// Flumen that an app's bridge started, and that ended with the app's run,
/// still knows them when it starts again.
const MODELS_FILE: &str = "ai-models.json";
/// The longest working folder a remembered model is kept under.
const CWD_MAX: usize = 1024;

/// The app a request comes from, as the bridge or the command says.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::mcp) struct Client {
    /// The app's key, one of `APP_KEYS`; `unknown` when it gave none or
    /// one Flumen doesn't know.
    pub app: String,
    /// The app's name as note history shows it, as "Claude Code".
    pub app_name: String,
    /// `command` or `mcp`.
    pub via: &'static str,
    /// The folder the app works in.
    pub cwd: Option<String>,
}

impl Client {
    /// The `client` of a request. A request without one comes from an
    /// unknown app over the MCP.
    pub fn from_request(client: Option<&Value>) -> Client {
        let field = |key: &str| {
            client
                .and_then(|c| c.get(key))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        };
        let app = field("app")
            .map(str::to_ascii_lowercase)
            .filter(|key| APP_KEYS.contains(&key.as_str()))
            .unwrap_or_else(|| "unknown".to_owned());
        let app_name = field("app_name")
            .map(one_line)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| default_name(&app).to_owned());
        Client {
            app_name,
            via: match field("via") {
                Some("command") => "command",
                _ => "mcp",
            },
            cwd: field("cwd").map(str::to_owned),
            app,
        }
    }

    /// What this app's connection lets it see: its project from Settings,
    /// or else the folder named after the one it works in, and whether it
    /// is held to that project.
    pub fn scope(&self, lib: &AppLibrary, settings: &McpSettings) -> AiScope {
        let open = AiScope::new(settings.allowlist_tag.clone());
        let connection = self.connection(settings);
        let project = match &connection.project {
            // A project that doesn't show counts as none, which a strict
            // connection then sees nothing through.
            Some(path) => lib.ai_resolve_folder(path, &open).ok().flatten(),
            None => self
                .cwd
                .as_deref()
                .and_then(last_part)
                .and_then(|name| lib.project_for_cwd(name, &open)),
        };
        open.with_project(project, connection.strict)
    }

    pub fn connection(&self, settings: &McpSettings) -> ConnectionSettings {
        settings
            .connections
            .get(&self.app)
            .cloned()
            .unwrap_or_default()
    }

    /// What the remembered model is kept under: the app and where it works.
    fn key(&self) -> (String, String) {
        (
            self.app.clone(),
            self.cwd.clone().unwrap_or_default().to_lowercase(),
        )
    }
}

/// `text` on one line, at most as long as a version's app or model name.
fn one_line(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(AI_NAME_MAX)
        .collect()
}

/// The last folder of a path, as `Flumen` of `C:\Users\me\Workspace\Flumen`.
fn last_part(path: &str) -> Option<&str> {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .map(str::trim)
        .filter(|part| !part.is_empty() && !part.ends_with(':'))
}

/// An app's name when the request gave none.
fn default_name(app: &str) -> &'static str {
    match app {
        "claude" => "Claude Code",
        "claude-desktop" => "Claude",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "cursor" => "Cursor",
        "windsurf" => "Windsurf",
        "gemini-cli" => "Gemini CLI",
        "copilot" => "Copilot",
        "terminal" => "Terminal",
        _ => "AI app",
    }
}

type Models = HashMap<(String, String), (String, Timestamp)>;

/// The model each app said it runs, by app and working folder, kept for
/// four hours from when `context` was last given it. In a data folder it
/// is kept in [`MODELS_FILE`] too, so a restart keeps it.
#[derive(Default)]
pub struct ModelMemory {
    kept: Mutex<Models>,
    file: Option<PathBuf>,
}

impl ModelMemory {
    /// The memory kept in `data_dir`, as its file left it. A file that is
    /// missing or doesn't parse is an empty memory.
    pub fn in_folder(data_dir: &Path) -> ModelMemory {
        let file = data_dir.join(MODELS_FILE);
        let kept = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|saved| models_from(&saved))
            .unwrap_or_default();
        ModelMemory {
            kept: Mutex::new(kept),
            file: Some(file),
        }
    }

    /// Remembers `model` for `client` from `now`; a blank one is forgotten.
    pub(in crate::mcp) fn remember(&self, client: &Client, model: &str, now: Timestamp) {
        let model = one_line(model);
        let Ok(mut kept) = self.kept.lock() else {
            return;
        };
        kept.retain(|_, (_, at)| fresh(*at, now));
        if model.is_empty() {
            kept.remove(&client.key());
        } else if kept.len() < MODELS_KEPT || kept.contains_key(&client.key()) {
            kept.insert(client.key(), (model, now));
        }
        if let Some(file) = &self.file {
            // Losing the file loses only the model names for a while.
            let _ = flumen_store::write_atomic(file, models_json(&kept).to_string().as_bytes());
        }
    }

    /// The model `client` gave within the last four hours: the one it gave
    /// in its folder, else the newest it gave in any folder, since an
    /// agent's commands may run from a folder below or beside the one it
    /// started in. An unknown app is many apps, so it gets only its own
    /// folder's.
    pub(in crate::mcp) fn model(&self, client: &Client, now: Timestamp) -> Option<String> {
        let kept = self.kept.lock().ok()?;
        let here = kept
            .get(&client.key())
            .filter(|(_, at)| fresh(*at, now))
            .map(|(model, _)| model.clone());
        if here.is_some() || client.app == "unknown" {
            return here;
        }
        kept.iter()
            .filter(|((app, _), (_, at))| *app == client.app && fresh(*at, now))
            .max_by_key(|(_, (_, at))| at.as_millis())
            .map(|(_, (model, _))| model.clone())
    }
}

fn models_json(kept: &Models) -> Value {
    let models: Vec<Value> = kept
        .iter()
        .map(|((app, cwd), (model, at))| {
            json!({ "app": app, "cwd": cwd, "model": model, "at": at.as_millis() })
        })
        .collect();
    json!({ "models": models })
}

/// The models a saved file holds, each name cut as `remember` cuts it, at
/// most [`MODELS_KEPT`]. An entry that isn't whole is left out.
fn models_from(saved: &Value) -> Models {
    let mut kept = Models::new();
    let entries = saved.get("models").and_then(Value::as_array);
    for entry in entries.into_iter().flatten() {
        if kept.len() >= MODELS_KEPT {
            break;
        }
        let text = |name: &str| entry.get(name).and_then(Value::as_str);
        let (Some(app), Some(cwd), Some(model), Some(at)) = (
            text("app"),
            text("cwd"),
            text("model"),
            entry.get("at").and_then(Value::as_i64),
        ) else {
            continue;
        };
        let (app, model) = (one_line(app), one_line(model));
        if app.is_empty() || model.is_empty() || cwd.chars().count() > CWD_MAX {
            continue;
        }
        kept.insert(
            (app, cwd.to_lowercase()),
            (model, Timestamp::from_millis(at)),
        );
    }
    kept
}

fn fresh(at: Timestamp, now: Timestamp) -> bool {
    (0..MODEL_KEPT_MS).contains(&now.as_millis().saturating_sub(at.as_millis()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_request_without_a_client_is_an_unknown_app_over_the_mcp() {
        let none = Client::from_request(None);
        assert_eq!(
            (none.app.as_str(), none.app_name.as_str(), none.via),
            ("unknown", "AI app", "mcp")
        );
        assert_eq!(none.cwd, None);
        let claude = Client::from_request(Some(&json!({
            "app": "Claude", "via": "command", "cwd": "C:\\Users\\me\\Workspace\\Flumen\\"
        })));
        assert_eq!(
            (claude.app.as_str(), claude.app_name.as_str(), claude.via),
            ("claude", "Claude Code", "command")
        );
        assert_eq!(last_part(claude.cwd.as_deref().unwrap()), Some("Flumen"));
        assert_eq!(last_part("C:\\"), None);
        assert_eq!(last_part("/home/me/atlas"), Some("atlas"));
        // A key Flumen doesn't know takes the unknown app's connection, and
        // a long or broken name is held to one short line.
        let odd = Client::from_request(Some(&json!({
            "app": "my-own", "app_name": format!("Evil\n{}", "x".repeat(200))
        })));
        assert_eq!(odd.app, "unknown");
        assert!(!odd.app_name.contains('\n'));
        assert_eq!(odd.app_name.chars().count(), AI_NAME_MAX);
    }

    #[test]
    fn a_model_is_remembered_per_app_and_folder_for_four_hours() {
        let memory = ModelMemory::default();
        let at = Timestamp::from_millis;
        let here = Client::from_request(Some(&json!({ "app": "claude", "cwd": "C:\\a" })));
        let there = Client::from_request(Some(&json!({ "app": "claude", "cwd": "C:\\b" })));
        let other = Client::from_request(Some(&json!({ "app": "codex", "cwd": "C:\\a" })));
        assert_eq!(memory.model(&here, at(0)), None);
        memory.remember(&here, "  Claude Opus 5.5\n", at(1_000));
        assert_eq!(
            memory.model(&here, at(2_000)).as_deref(),
            Some("Claude Opus 5.5")
        );
        assert_eq!(
            memory.model(&there, at(2_000)).as_deref(),
            Some("Claude Opus 5.5"),
            "the app's model, from another folder"
        );
        assert_eq!(memory.model(&other, at(2_000)), None);
        let late = 1_000 + MODEL_KEPT_MS;
        assert!(memory.model(&here, at(late - 1)).is_some());
        assert_eq!(memory.model(&here, at(late)), None);
        memory.remember(&here, "", at(3_000));
        assert_eq!(memory.model(&here, at(3_001)), None);
    }

    #[test]
    fn an_app_in_another_folder_gets_its_newest_model() {
        let memory = ModelMemory::default();
        let at = Timestamp::from_millis;
        let client =
            |app: &str, cwd: &str| Client::from_request(Some(&json!({ "app": app, "cwd": cwd })));
        let orbit = client("claude", r"C:\Work\Orbit");
        let sub = client("claude", r"C:\Work\Orbit\sub");
        let atlas = client("claude", r"C:\Work\Atlas");
        memory.remember(&orbit, "Probe Model 1", at(1_000));
        // The command ran from a folder below: the app's model still counts.
        assert_eq!(
            memory.model(&sub, at(2_000)).as_deref(),
            Some("Probe Model 1")
        );
        // The newest of the app's folders wins, and a folder's own model
        // wins over a newer one elsewhere.
        memory.remember(&atlas, "Probe Model 2", at(3_000));
        assert_eq!(
            memory.model(&sub, at(4_000)).as_deref(),
            Some("Probe Model 2")
        );
        assert_eq!(
            memory.model(&orbit, at(4_000)).as_deref(),
            Some("Probe Model 1")
        );
        // Only within the four hours, and only the same app's.
        assert_eq!(memory.model(&sub, at(3_000 + MODEL_KEPT_MS)), None);
        assert_eq!(
            memory.model(&client("codex", r"C:\Work\Orbit\sub"), at(4_000)),
            None
        );
        // An unknown app is many apps: only its own folder's model.
        let unknown = client("my-own", r"C:\x");
        memory.remember(&unknown, "Some Model", at(5_000));
        assert_eq!(memory.model(&client("my-own", r"C:\y"), at(6_000)), None);
        assert_eq!(
            memory.model(&unknown, at(6_000)).as_deref(),
            Some("Some Model")
        );
    }

    #[test]
    fn a_remembered_model_outlasts_a_restart_and_a_broken_file_is_empty() {
        let dir = std::env::temp_dir().join(format!(
            "flumen-models-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let at = Timestamp::from_millis;
        let here = Client::from_request(Some(&json!({ "app": "antigravity", "cwd": "C:\\Orbit" })));
        let there = Client::from_request(Some(&json!({ "app": "claude", "cwd": "C:\\b" })));

        // No file yet: empty, never an error.
        assert_eq!(ModelMemory::in_folder(&dir).model(&here, at(0)), None);
        let first = ModelMemory::in_folder(&dir);
        first.remember(&here, &format!("Gemini {}", "x".repeat(200)), at(1_000));
        first.remember(&there, "Claude Opus 5.5", at(1_000));
        drop(first);

        // Flumen starts again: the models are still there, cut to 80.
        let again = ModelMemory::in_folder(&dir);
        let model = again.model(&here, at(2_000)).unwrap();
        assert!(model.starts_with("Gemini x"));
        assert_eq!(model.chars().count(), AI_NAME_MAX);
        assert_eq!(
            again.model(&there, at(2_000)).as_deref(),
            Some("Claude Opus 5.5")
        );
        // Still four hours from when it was given, not from the restart.
        assert_eq!(again.model(&here, at(1_000 + MODEL_KEPT_MS)), None);
        // Forgetting is kept too.
        again.remember(&there, "", at(3_000));
        assert_eq!(ModelMemory::in_folder(&dir).model(&there, at(3_001)), None);

        // A broken file is an empty memory, and the next model mends it.
        std::fs::write(dir.join(MODELS_FILE), b"{ not json").unwrap();
        let broken = ModelMemory::in_folder(&dir);
        assert_eq!(broken.model(&here, at(3_000)), None);
        broken.remember(&here, "Gemini 3", at(4_000));
        assert_eq!(
            ModelMemory::in_folder(&dir)
                .model(&here, at(4_001))
                .as_deref(),
            Some("Gemini 3")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
