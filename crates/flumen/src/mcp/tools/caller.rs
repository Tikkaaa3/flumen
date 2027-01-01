//! Who is calling: the `client` part of a pipe request, the scope it gets,
//! and the model name it gave any tool.
//!
//! Any local process can open the pipe and say it is any app. What it says
//! only names it in note history and says where it works; every app sees
//! the same shared notes, so naming one widens nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use flumen_model::{AiScope, Day, Timestamp};
use flumen_store::AI_NAME_MAX;
use serde_json::{Value, json};

use crate::mcp::settings::{APP_KEYS, McpSettings, WayIn};
use crate::shell::AppLibrary;

/// The apps whose instructions file Connect writes Flumen's block into,
/// with the Always preferences and the topics, when they use the command.
const BLOCK_APPS: [&str; 8] = [
    "claude",
    "codex",
    "antigravity",
    "gemini-cli",
    "opencode",
    "pi",
    "windsurf",
    "copilot",
];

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
    /// What the instructions this connection got at its start held, as
    /// the MCP bridge says in `carries`: the Always lines and topics, and
    /// the project's `Index` whole. Flumen may have been closed then, so
    /// they held neither.
    pub carried: Carried,
}

/// What an MCP connection's instructions held when they were written.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(in crate::mcp) struct Carried {
    pub preferences: bool,
    pub project_index: bool,
}

impl Client {
    /// The `client` of a request as it names itself. A request without a
    /// `client` comes from an unknown app over the MCP. A `connection` code
    /// or `apps` list an older bridge or command sends is read past.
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
        let carries: Vec<&str> = client
            .and_then(|c| c.get("carries"))
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        Client {
            app_name,
            via: match field("via") {
                Some("command") => "command",
                _ => "mcp",
            },
            cwd: field("cwd").map(str::to_owned),
            app,
            carried: Carried {
                preferences: carries.contains(&"preferences"),
                project_index: carries.contains(&"project_index"),
            },
        }
    }

    /// What this app sees: every shared note, with its project the shared
    /// folder named like the one it works in, where new notes go and browse
    /// and search start.
    pub fn scope(&self, lib: &AppLibrary, settings: &McpSettings) -> AiScope {
        let open = AiScope::new(settings.allowlist_tag.clone());
        let project = self.cwd_project(lib, &open);
        open.with_project(project)
    }

    /// The shared folder named like the one the app works in.
    fn cwd_project(&self, lib: &AppLibrary, open: &AiScope) -> Option<flumen_model::FolderId> {
        if let Some(w) = super::workspace::read(lib, open) {
            if w.detection == "manual" {
                return None;
            }
            let cwd = self.cwd.as_deref()?;
            let name = last_part(cwd)?;
            let path = match w.repositories.get(cwd).or_else(|| w.repositories.get(name)) {
                Some(path) => path.clone(),
                None if w.detection == "mapped" => return None,
                None => format!("{}/{name}", w.paths["projects"]),
            };
            return lib
                .ai_resolve_folder(&lib.ai_home_join(lib.ai_home(open), &path), open)
                .ok()
                .flatten();
        }
        self.cwd
            .as_deref()
            .and_then(last_part)
            .and_then(|name| lib.project_for_cwd(name, open))
    }

    /// Who makes the call, for a confirm token: the app and the way in. A
    /// token one connection was given works for that one only.
    pub fn caller_key(&self) -> String {
        format!("{}|{}", self.app, self.via)
    }

    /// The app by the key it gave, as "Claude Code", for Flumen's notice
    /// and Recent AI changes: the free name a request gives could say
    /// anything, while the key names only an app Flumen knows.
    pub fn known_name(&self) -> String {
        default_name(&self.app).to_owned()
    }

    /// Whether the instructions the app already holds carry the user's
    /// Always lines and topics: the MCP server's do when the bridge says
    /// they did (Flumen was running when they were written), and so does
    /// the block Connect writes into a command app's instructions file. An
    /// app that only runs the command, with no block, doesn't.
    pub fn carries_preferences(&self, settings: &McpSettings) -> bool {
        match self.via {
            "mcp" => self.carried.preferences,
            _ => {
                settings.connected.get(&self.app) == Some(&WayIn::Command)
                    && BLOCK_APPS.contains(&self.app.as_str())
            }
        }
    }

    /// Whether the app's instructions carry the project's `Index` too:
    /// only the MCP server's can, when the bridge says they held it whole.
    pub fn carries_project_index(&self) -> bool {
        self.via == "mcp" && self.carried.project_index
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
pub(super) fn last_part(path: &str) -> Option<&str> {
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

/// A remembered model: its name, when it was given, and the local day it
/// was given on, which it lasts until the end of.
#[derive(Clone, Debug)]
struct Kept {
    model: String,
    at: Timestamp,
    day: Day,
}

type Models = HashMap<(String, String), Kept>;

/// The model each app said it runs, by app and working folder, kept until
/// local midnight of the day a tool was last given it. In a data folder
/// it is kept in [`MODELS_FILE`] too, so a restart keeps it.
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

    /// Remembers `model` for `client`, given at `now` on the local day
    /// `today`; a blank one is forgotten.
    pub(in crate::mcp) fn remember(
        &self,
        client: &Client,
        model: &str,
        now: Timestamp,
        today: Day,
    ) {
        let model = one_line(model);
        let Ok(mut kept) = self.kept.lock() else {
            return;
        };
        kept.retain(|_, each| each.day == today);
        if model.is_empty() {
            kept.remove(&client.key());
        } else if let Some(each) = kept
            .get_mut(&client.key())
            .filter(|each| each.model == model)
        {
            // The same model again: it is the newest now, so a call from
            // another folder of the app gets it over one given between.
            each.at = now;
        } else if kept.len() < MODELS_KEPT || kept.contains_key(&client.key()) {
            kept.insert(
                client.key(),
                Kept {
                    model,
                    at: now,
                    day: today,
                },
            );
        }
        if let Some(file) = &self.file {
            // Losing the file loses only the model names for a while.
            let _ = flumen_store::write_atomic(file, models_json(&kept).to_string().as_bytes());
        }
    }

    /// The model `client` gave on the local day `today`: the one it gave
    /// in its folder, else the newest it gave in any folder, since an
    /// agent's commands may run from a folder below or beside the one it
    /// started in. An unknown app is many apps, so it gets only its own
    /// folder's.
    pub(in crate::mcp) fn model(&self, client: &Client, today: Day) -> Option<String> {
        let kept = self.kept.lock().ok()?;
        let here = kept
            .get(&client.key())
            .filter(|each| each.day == today)
            .map(|each| each.model.clone());
        if here.is_some() || client.app == "unknown" {
            return here;
        }
        kept.iter()
            .filter(|((app, _), each)| *app == client.app && each.day == today)
            .max_by_key(|(_, each)| each.at.as_millis())
            .map(|(_, each)| each.model.clone())
    }
}

fn models_json(kept: &Models) -> Value {
    let models: Vec<Value> = kept
        .iter()
        .map(|((app, cwd), each)| {
            json!({
                "app": app, "cwd": cwd, "model": each.model,
                "at": each.at.as_millis(), "day": each.day.days(),
            })
        })
        .collect();
    json!({ "models": models })
}

/// The models a saved file holds, each name cut as `remember` cuts it, at
/// most [`MODELS_KEPT`]. An entry that isn't whole is left out; one from
/// before models lasted the day counts for the UTC day it was given.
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
        let day = entry
            .get("day")
            .and_then(Value::as_i64)
            .and_then(|days| i32::try_from(days).ok())
            .unwrap_or_else(|| i32::try_from(at.div_euclid(86_400_000)).unwrap_or(0));
        kept.insert(
            (app, cwd.to_lowercase()),
            Kept {
                model,
                at: Timestamp::from_millis(at),
                day: Day::from_days(day),
            },
        );
    }
    kept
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
    fn a_retired_code_or_app_list_changes_nothing() {
        let plain = Client::from_request(Some(&json!({ "app": "codex", "cwd": "C:\\a" })));
        let older = Client::from_request(Some(
            &json!({ "app": "codex", "cwd": "C:\\a", "connection": "c".repeat(64), "apps": ["claude"] }),
        ));
        assert_eq!(plain, older);
        assert_eq!(plain.caller_key(), "codex|mcp");
        assert_eq!(plain.known_name(), "Codex");
        let named =
            Client::from_request(Some(&json!({ "app": "my-own", "app_name": "Claude Code" })));
        assert_eq!(named.known_name(), "AI app", "a free name proves nothing");
    }

    #[test]
    fn a_model_is_remembered_per_app_and_folder_until_local_midnight() {
        let memory = ModelMemory::default();
        let at = Timestamp::from_millis;
        let (today, tomorrow) = (Day::from_days(20_000), Day::from_days(20_001));
        let here = Client::from_request(Some(&json!({ "app": "claude", "cwd": "C:\\a" })));
        let there = Client::from_request(Some(&json!({ "app": "claude", "cwd": "C:\\b" })));
        let other = Client::from_request(Some(&json!({ "app": "codex", "cwd": "C:\\a" })));
        assert_eq!(memory.model(&here, today), None);
        memory.remember(&here, "  Claude Opus 5.5\n", at(1_000), today);
        assert_eq!(
            memory.model(&here, today).as_deref(),
            Some("Claude Opus 5.5")
        );
        assert_eq!(
            memory.model(&there, today).as_deref(),
            Some("Claude Opus 5.5"),
            "the app's model, from another folder"
        );
        assert_eq!(memory.model(&other, today), None);
        // The whole day, however long ago in it, and not the next.
        assert_eq!(memory.model(&here, tomorrow), None);
        memory.remember(&here, "", at(3_000), today);
        assert_eq!(memory.model(&here, today), None);
    }

    #[test]
    fn an_app_in_another_folder_gets_its_newest_model() {
        let memory = ModelMemory::default();
        let at = Timestamp::from_millis;
        let today = Day::from_days(20_000);
        let client =
            |app: &str, cwd: &str| Client::from_request(Some(&json!({ "app": app, "cwd": cwd })));
        let orbit = client("claude", r"C:\Work\Orbit");
        let sub = client("claude", r"C:\Work\Orbit\sub");
        let atlas = client("claude", r"C:\Work\Atlas");
        memory.remember(&orbit, "Probe Model 1", at(1_000), today);
        // The command ran from a folder below: the app's model still counts.
        assert_eq!(memory.model(&sub, today).as_deref(), Some("Probe Model 1"));
        // The newest of the app's folders wins, and a folder's own model
        // wins over a newer one elsewhere.
        memory.remember(&atlas, "Probe Model 2", at(3_000), today);
        assert_eq!(memory.model(&sub, today).as_deref(), Some("Probe Model 2"));
        assert_eq!(
            memory.model(&orbit, today).as_deref(),
            Some("Probe Model 1")
        );
        // Only that day, and only the same app's.
        assert_eq!(memory.model(&sub, today.plus(1)), None);
        assert_eq!(
            memory.model(&client("codex", r"C:\Work\Orbit\sub"), today),
            None
        );
        // A model given again is the newest again: Opus in Orbit, Haiku
        // in Atlas, Opus in Orbit, then a call from below Orbit is Opus.
        let memory = ModelMemory::default();
        memory.remember(&orbit, "Claude Opus 5.5", at(10_000), today);
        memory.remember(&atlas, "Claude Haiku 5.5", at(11_000), today);
        memory.remember(&orbit, "Claude Opus 5.5", at(12_000), today);
        assert_eq!(
            memory.model(&sub, today).as_deref(),
            Some("Claude Opus 5.5")
        );
        // An unknown app is many apps: only its own folder's model.
        let unknown = client("my-own", r"C:\x");
        memory.remember(&unknown, "Some Model", at(5_000), today);
        assert_eq!(memory.model(&client("my-own", r"C:\y"), today), None);
        assert_eq!(memory.model(&unknown, today).as_deref(), Some("Some Model"));
    }

    #[test]
    fn only_an_app_whose_instructions_hold_the_preferences_skips_them() {
        let mut settings = McpSettings::default();
        let client =
            |app: &str, via: &str| Client::from_request(Some(&json!({ "app": app, "via": via })));
        // Over the MCP, only what the bridge says the instructions held:
        // Flumen may have been closed when they were written.
        assert!(!client("claude", "mcp").carries_preferences(&settings));
        assert!(!client("claude", "mcp").carries_project_index());
        let carrying = |carries: Value| {
            Client::from_request(Some(
                &json!({ "app": "claude", "via": "mcp", "carries": carries }),
            ))
        };
        let both = carrying(json!(["preferences", "project_index"]));
        assert!(both.carries_preferences(&settings) && both.carries_project_index());
        let cut = carrying(json!(["preferences"]));
        assert!(cut.carries_preferences(&settings) && !cut.carries_project_index());
        // A command app can't say it carries the project's Index.
        let command = Client::from_request(Some(
            &json!({ "app": "claude", "via": "command", "carries": ["project_index"] }),
        ));
        assert!(!command.carries_project_index());
        // A command app carries them only once Connect wrote its block.
        assert!(!client("claude", "command").carries_preferences(&settings));
        settings.connected.insert("claude".into(), WayIn::Command);
        settings.connected.insert("cursor".into(), WayIn::Command);
        assert!(client("claude", "command").carries_preferences(&settings));
        assert!(!client("claude", "command").carries_project_index());
        // Cursor's command gets no instructions file from Flumen.
        assert!(!client("cursor", "command").carries_preferences(&settings));
        settings.connected.insert("codex".into(), WayIn::Mcp);
        assert!(!client("codex", "command").carries_preferences(&settings));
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
        let today = Day::from_days(20_000);
        let here = Client::from_request(Some(&json!({ "app": "antigravity", "cwd": "C:\\Orbit" })));
        let there = Client::from_request(Some(&json!({ "app": "claude", "cwd": "C:\\b" })));

        // No file yet: empty, never an error.
        assert_eq!(ModelMemory::in_folder(&dir).model(&here, today), None);
        let first = ModelMemory::in_folder(&dir);
        first.remember(
            &here,
            &format!("Gemini {}", "x".repeat(200)),
            at(1_000),
            today,
        );
        first.remember(&there, "Claude Opus 5.5", at(1_000), today);
        drop(first);

        // Flumen starts again: the models are still there, cut to 80.
        let again = ModelMemory::in_folder(&dir);
        let model = again.model(&here, today).unwrap();
        assert!(model.starts_with("Gemini x"));
        assert_eq!(model.chars().count(), AI_NAME_MAX);
        assert_eq!(
            again.model(&there, today).as_deref(),
            Some("Claude Opus 5.5")
        );
        // Still the day it was given, not the day of the restart.
        assert_eq!(again.model(&here, today.plus(1)), None);
        // Forgetting is kept too.
        again.remember(&there, "", at(3_000), today);
        assert_eq!(ModelMemory::in_folder(&dir).model(&there, today), None);

        // A broken file is an empty memory, and the next model mends it.
        std::fs::write(dir.join(MODELS_FILE), b"{ not json").unwrap();
        let broken = ModelMemory::in_folder(&dir);
        assert_eq!(broken.model(&here, today), None);
        broken.remember(&here, "Gemini 3", at(4_000), today);
        assert_eq!(
            ModelMemory::in_folder(&dir).model(&here, today).as_deref(),
            Some("Gemini 3")
        );
        // A file from before models lasted the day counts by its UTC day.
        std::fs::write(
            dir.join(MODELS_FILE),
            json!({ "models": [{ "app": "claude", "cwd": "c:\\b", "model": "Old", "at": 20_000i64 * 86_400_000 + 5 }] }).to_string(),
        )
        .unwrap();
        assert_eq!(
            ModelMemory::in_folder(&dir).model(&there, today).as_deref(),
            Some("Old")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
