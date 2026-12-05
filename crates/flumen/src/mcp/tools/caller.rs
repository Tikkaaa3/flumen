//! Who is calling: the `client` part of a pipe request, the scope its
//! connection gives it, and the model name it gave any tool.
//!
//! Any local process can open the pipe and say it is any app. What it says
//! only names it in note history. Which connection's scope it gets comes
//! from its connection code: a secret Connect writes only into that app's
//! own config (an MCP entry's `--connection`, or the `FLUMEN_CONNECTION`
//! Claude Code's settings give its commands). A request without a code it
//! can't prove, so while any connection is strict it gets the most
//! restrictive scope, strict with no project, which sees nothing; with none
//! strict, every connection sees the same shared notes, so naming one
//! widens nothing.
//!
//! This holds against a flag, a claimed name, or an ordinary tool call. It
//! is no wall against a hostile program running as the same Windows user,
//! which can read the codes from the apps' configs, or `flumen.db` itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use flumen_model::{AiScope, Day, Timestamp};
use flumen_store::AI_NAME_MAX;
use serde_json::{Value, json};

use crate::mcp::settings::{APP_KEYS, ConnectionSettings, McpSettings, WayIn};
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
    /// one Flumen doesn't know. With a connection code, the code's app.
    pub app: String,
    /// The request carried this app's connection code.
    pub proven: bool,
    /// The other apps the request named or the command found in its
    /// environment and parent processes: an app run inside another
    /// (Claude Code's shell running `codex exec`, which inherits Claude
    /// Code's code). Each one's connection counts too, the strictest
    /// winning.
    pub others: Vec<String>,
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
    /// The `client` of a request, with the app its connection code proves
    /// in `settings`. A request without a `client` comes from an unknown
    /// app over the MCP.
    pub fn from_request(client: Option<&Value>, settings: &McpSettings) -> Client {
        let mut found = Client::claimed(client);
        let code = client
            .and_then(|c| c.get("connection"))
            .and_then(Value::as_str);
        if let Some(app) = code.and_then(|code| settings.app_for_code(code)) {
            if found.app != app {
                // The code decides; the name it gave was another app's,
                // whose connection may be the stricter one.
                let named = std::mem::replace(&mut found.app, app.to_owned());
                if named != "unknown" && !found.others.contains(&named) {
                    found.others.push(named);
                }
                found.app_name = default_name(app).to_owned();
            }
            found.others.retain(|other| other != app);
            // The Claude app runs as `Claude.exe`, which a bridge it starts
            // finds among its parents as Claude Code's name: only its own
            // code takes that one out.
            if app == "claude-desktop" {
                found.others.retain(|other| other != "claude");
            }
            found.proven = true;
        }
        found
    }

    /// The `client` of a request as it names itself, proving nothing.
    fn claimed(client: Option<&Value>) -> Client {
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
        let mut others: Vec<String> = Vec::new();
        let found = client
            .and_then(|c| c.get("apps"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_ascii_lowercase);
        for other in found.take(APP_KEYS.len()) {
            if APP_KEYS.contains(&other.as_str()) && other != app && !others.contains(&other) {
                others.push(other);
            }
        }
        Client {
            app_name,
            via: match field("via") {
                Some("command") => "command",
                _ => "mcp",
            },
            cwd: field("cwd").map(str::to_owned),
            app,
            proven: false,
            others,
            carried: Carried {
                preferences: carries.contains(&"preferences"),
                project_index: carries.contains(&"project_index"),
            },
        }
    }

    /// What this app's connection lets it see: its project from Settings,
    /// or else the folder named after the one it works in, and whether it
    /// is held to that project. A strict connection never takes its project
    /// from where it works: a caller that proves nothing would pick any
    /// project by naming its folder, and a proven one could move between
    /// projects by changing folders. A strict app set to the repo folder's
    /// name asks for its first call's project instead (`ask_project`), and
    /// sees nothing until the user allows it in Settings.
    pub fn scope(&self, lib: &AppLibrary, settings: &McpSettings) -> AiScope {
        let open = AiScope::new(settings.allowlist_tag.clone());
        let connection = self.connection(settings);
        let project = match &connection.project {
            // A project that doesn't show counts as none, which a strict
            // connection then sees nothing through.
            Some(path) => lib.ai_resolve_folder(path, &open).ok().flatten(),
            None if connection.strict => None,
            None => self.cwd_project(lib, &open),
        };
        open.with_project(project, connection.strict)
    }

    /// The shared folder named like the one the app works in.
    fn cwd_project(&self, lib: &AppLibrary, open: &AiScope) -> Option<flumen_model::FolderId> {
        self.cwd
            .as_deref()
            .and_then(last_part)
            .and_then(|name| lib.project_for_cwd(name, open))
    }

    /// The connection this request gets: its app's, when its code proves
    /// the app or no connection is strict; else the most restrictive one,
    /// strict with no project, since naming a strict app's neighbour must
    /// not lead out of the strict app's project. A proven request that
    /// names or finds other apps gets the strictest of their connections.
    pub fn connection(&self, settings: &McpSettings) -> ConnectionSettings {
        if !self.proven && settings.any_strict() {
            return ConnectionSettings {
                strict: true,
                ..ConnectionSettings::default()
            };
        }
        let own = settings
            .connections
            .get(&self.app)
            .cloned()
            .unwrap_or_default();
        self.others
            .iter()
            .filter_map(|other| settings.connections.get(other))
            .fold(own, stricter)
    }

    /// The project a strict connection set to take its project from the
    /// folder it works in asks for at this call: the one this call works
    /// in, as `Projects/Flumen`, when the call proves the app, uses that
    /// app's own connection, the folder names a shared project, and the
    /// app hasn't asked yet. Only the user's Allow in Settings gives it.
    pub fn project_to_ask(&self, lib: &AppLibrary, settings: &McpSettings) -> Option<String> {
        let own = settings.connections.get(&self.app)?;
        if !self.proven
            || !self.others.is_empty()
            || !own.strict
            || own.project.is_some()
            || own.asks.is_some()
            || self.connection(settings) != *own
        {
            return None;
        }
        let open = AiScope::new(settings.allowlist_tag.clone());
        self.cwd_project(lib, &open).map(|id| lib.folder_path(id))
    }

    /// Who makes the call, for a confirm token: the app, whether its code
    /// proved it, the apps it runs inside, and the way in. A token one
    /// connection was given works for that one only.
    pub fn caller_key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.app,
            self.proven,
            self.others.join(","),
            self.via
        )
    }

    /// The app as its connection code proves it, as "Claude Code", for
    /// Flumen's notice and Recent AI changes: a name a request gives
    /// proves nothing.
    pub fn proven_name(&self) -> String {
        match self.proven {
            true => default_name(&self.app).to_owned(),
            false => crate::mcp::shared::UNPROVEN.to_owned(),
        }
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

/// The stricter of two connections: a strict one over one that isn't, and
/// of two strict ones with different projects, strict with none, which is
/// all both allow.
fn stricter(own: ConnectionSettings, other: &ConnectionSettings) -> ConnectionSettings {
    let same_project = match (&own.project, &other.project) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    match (own.strict, other.strict) {
        (_, false) => own,
        (false, true) => other.clone(),
        (true, true) if same_project => own,
        (true, true) => ConnectionSettings {
            strict: true,
            ..ConnectionSettings::default()
        },
    }
}

/// Keeps, in `settings`, the project a strict connection set to the repo
/// folder's name asks for at this request's call (`Client::project_to_ask`),
/// for the user to allow in Settings. Returns whether it did, so the caller
/// saves the settings.
pub(in crate::mcp) fn ask_project(
    settings: &mut McpSettings,
    lib: &AppLibrary,
    client: Option<&Value>,
) -> bool {
    let caller = Client::from_request(client, settings);
    let Some(path) = caller.project_to_ask(lib, settings) else {
        return false;
    };
    match settings.connections.get_mut(&caller.app) {
        Some(connection) => {
            connection.asks = Some(path);
            true
        }
        None => false,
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
        let none = Client::from_request(None, &McpSettings::default());
        assert_eq!(
            (none.app.as_str(), none.app_name.as_str(), none.via),
            ("unknown", "AI app", "mcp")
        );
        assert_eq!(none.cwd, None);
        let claude = Client::from_request(
            Some(&json!({
                "app": "Claude", "via": "command", "cwd": "C:\\Users\\me\\Workspace\\Flumen\\"
            })),
            &McpSettings::default(),
        );
        assert_eq!(
            (claude.app.as_str(), claude.app_name.as_str(), claude.via),
            ("claude", "Claude Code", "command")
        );
        assert_eq!(last_part(claude.cwd.as_deref().unwrap()), Some("Flumen"));
        assert_eq!(last_part("C:\\"), None);
        assert_eq!(last_part("/home/me/atlas"), Some("atlas"));
        // A key Flumen doesn't know takes the unknown app's connection, and
        // a long or broken name is held to one short line.
        let odd = Client::from_request(
            Some(&json!({
                "app": "my-own", "app_name": format!("Evil\n{}", "x".repeat(200))
            })),
            &McpSettings::default(),
        );
        assert_eq!(odd.app, "unknown");
        assert!(!odd.app_name.contains('\n'));
        assert_eq!(odd.app_name.chars().count(), AI_NAME_MAX);
    }

    #[test]
    fn only_a_connection_code_gives_a_connection_its_scope() {
        let mut settings = McpSettings::default();
        settings.connected.insert("claude".into(), WayIn::Command);
        settings.connected.insert("codex".into(), WayIn::Mcp);
        let mut n = 0;
        settings.ensure_codes(&mut || {
            n += 1;
            format!("{n:064}")
        });
        let claude_code = settings.codes["claude"].clone();
        settings.connections.insert(
            "claude".into(),
            ConnectionSettings {
                project: Some("Projects/Orbit".into()),
                strict: true,
                ..ConnectionSettings::default()
            },
        );
        let request = |client: Value| Client::from_request(Some(&client), &settings);
        // The code proves Claude Code, whatever app the request names.
        let proven = request(json!({ "app": "terminal", "connection": claude_code }));
        assert_eq!((proven.app.as_str(), proven.proven), ("claude", true));
        assert_eq!(proven.app_name, "Claude Code");
        assert!(proven.connection(&settings).strict);
        assert_eq!(
            proven.connection(&settings).project.as_deref(),
            Some("Projects/Orbit")
        );
        // Leaving the strict app by naming another one, or with a wrong
        // code, gets strict with no project: nothing.
        for client in [
            json!({ "app": "terminal" }),
            json!({ "app": "codex" }),
            json!({ "app": "codex", "connection": "f".repeat(64) }),
            json!({ "app": "claude" }),
        ] {
            let left = request(client.clone());
            assert!(!left.proven, "{client}");
            assert_eq!(
                left.connection(&settings),
                ConnectionSettings {
                    strict: true,
                    ..ConnectionSettings::default()
                },
                "{client}"
            );
        }
        // With no connection strict, a name gets its app's settings, which
        // see what every connection sees.
        settings.connections.get_mut("claude").unwrap().strict = false;
        let named = Client::from_request(Some(&json!({ "app": "claude" })), &settings);
        assert!(!named.proven);
        assert_eq!(
            named.connection(&settings).project.as_deref(),
            Some("Projects/Orbit")
        );
    }

    #[test]
    fn a_code_naming_another_app_takes_the_stricter_connection() {
        let strict = |project: Option<&str>| ConnectionSettings {
            project: project.map(str::to_owned),
            strict: true,
            ..ConnectionSettings::default()
        };
        let open = ConnectionSettings::default();
        assert_eq!(
            stricter(open.clone(), &strict(Some("A"))),
            strict(Some("A"))
        );
        assert_eq!(stricter(strict(Some("A")), &open), strict(Some("A")));
        assert_eq!(
            stricter(strict(Some("A")), &strict(Some("a"))),
            strict(Some("A"))
        );
        assert_eq!(
            stricter(strict(Some("A")), &strict(Some("B"))),
            strict(None)
        );
        assert_eq!(stricter(strict(None), &strict(None)), strict(None));
        assert_eq!(stricter(open.clone(), &open), open);
        // The other app comes from the name the request gave.
        let mut settings = McpSettings::default();
        settings.connected.insert("claude".into(), WayIn::Command);
        settings.ensure_codes(&mut || "c".repeat(64));
        let code = settings.codes["claude"].clone();
        let passed = Client::from_request(
            Some(&json!({ "app": "codex", "connection": code })),
            &settings,
        );
        assert_eq!(
            (passed.app.as_str(), passed.others.as_slice()),
            ("claude", &["codex".to_owned()][..])
        );
        let own = Client::from_request(
            Some(&json!({ "app": "claude", "connection": code })),
            &settings,
        );
        assert!(own.others.is_empty());
        // The apps the command found count too, each once, and an app
        // Flumen doesn't know, or the proven one, adds nothing.
        let found = Client::from_request(
            Some(
                &json!({ "app": "claude", "connection": code, "apps": ["claude", "Codex", "codex", "my-own", "pi"] }),
            ),
            &settings,
        );
        assert_eq!(found.others, ["codex", "pi"]);

        // A bridge the Claude app starts finds `Claude.exe` among its
        // parents: only the Claude app's own code takes that one out.
        settings
            .connected
            .insert("claude-desktop".into(), WayIn::Mcp);
        settings.ensure_codes(&mut || "d".repeat(64));
        let desktop = settings.codes["claude-desktop"].clone();
        let bridge = |connection: &str| {
            Client::from_request(
                Some(
                    &json!({ "app": "claude-desktop", "via": "mcp", "connection": connection, "apps": ["claude", "codex"] }),
                ),
                &settings,
            )
        };
        assert_eq!(bridge(&desktop).others, ["codex"]);
        let claimed = bridge("not a code");
        assert!(!claimed.proven);
        assert_eq!(claimed.others, ["claude", "codex"]);
        let other_code = Client::from_request(
            Some(
                &json!({ "app": "claude-desktop", "via": "mcp", "connection": code, "apps": ["claude", "codex"] }),
            ),
            &settings,
        );
        assert_eq!(other_code.app, "claude");
        assert_eq!(other_code.others, ["codex", "claude-desktop"]);
    }

    #[test]
    fn a_model_is_remembered_per_app_and_folder_until_local_midnight() {
        let memory = ModelMemory::default();
        let at = Timestamp::from_millis;
        let (today, tomorrow) = (Day::from_days(20_000), Day::from_days(20_001));
        let here = Client::from_request(
            Some(&json!({ "app": "claude", "cwd": "C:\\a" })),
            &McpSettings::default(),
        );
        let there = Client::from_request(
            Some(&json!({ "app": "claude", "cwd": "C:\\b" })),
            &McpSettings::default(),
        );
        let other = Client::from_request(
            Some(&json!({ "app": "codex", "cwd": "C:\\a" })),
            &McpSettings::default(),
        );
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
        let client = |app: &str, cwd: &str| {
            Client::from_request(
                Some(&json!({ "app": app, "cwd": cwd })),
                &McpSettings::default(),
            )
        };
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
        let client = |app: &str, via: &str| {
            Client::from_request(
                Some(&json!({ "app": app, "via": via })),
                &McpSettings::default(),
            )
        };
        // Over the MCP, only what the bridge says the instructions held:
        // Flumen may have been closed when they were written.
        assert!(!client("claude", "mcp").carries_preferences(&settings));
        assert!(!client("claude", "mcp").carries_project_index());
        let carrying = |carries: Value| {
            Client::from_request(
                Some(&json!({ "app": "claude", "via": "mcp", "carries": carries })),
                &McpSettings::default(),
            )
        };
        let both = carrying(json!(["preferences", "project_index"]));
        assert!(both.carries_preferences(&settings) && both.carries_project_index());
        let cut = carrying(json!(["preferences"]));
        assert!(cut.carries_preferences(&settings) && !cut.carries_project_index());
        // A command app can't say it carries the project's Index.
        let command = Client::from_request(
            Some(&json!({ "app": "claude", "via": "command", "carries": ["project_index"] })),
            &McpSettings::default(),
        );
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
        let here = Client::from_request(
            Some(&json!({ "app": "antigravity", "cwd": "C:\\Orbit" })),
            &McpSettings::default(),
        );
        let there = Client::from_request(
            Some(&json!({ "app": "claude", "cwd": "C:\\b" })),
            &McpSettings::default(),
        );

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
