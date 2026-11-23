//! One-click detection and safe config merging for local AI harnesses
//! (Claude Code and the Claude desktop app, Codex, Antigravity, OpenCode,
//! Pi, Cursor, Windsurf). A harness shows only when one of its programs is
//! installed, and it names just the parts of it that are.
//!
//! Each harness's global MCP configuration is merged atomically without
//! clobbering existing servers, settings, or TOML comments.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::McpCommand;

/// What an AI app's config holds for Focus: the program and its arguments.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Entry {
    command: String,
    args: Vec<String>,
}

/// Supported local AI harnesses that can connect to `focus.exe --mcp`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ClientKind {
    /// Claude Code (CLI, IDE, T3 Code) and the Claude desktop app, whose
    /// Code tab reads Claude Code's config and whose Chat tab reads its own.
    Claude,
    Codex,
    Antigravity,
    OpenCode,
    Pi,
    Cursor,
    Windsurf,
}

impl ClientKind {
    pub const ALL: [ClientKind; 7] = [
        ClientKind::Claude,
        ClientKind::Codex,
        ClientKind::Antigravity,
        ClientKind::OpenCode,
        ClientKind::Pi,
        ClientKind::Cursor,
        ClientKind::Windsurf,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ClientKind::Claude => "Claude",
            ClientKind::Codex => "Codex",
            ClientKind::Antigravity => "Antigravity",
            ClientKind::OpenCode => "OpenCode",
            ClientKind::Pi => "Pi",
            ClientKind::Cursor => "Cursor",
            ClientKind::Windsurf => "Windsurf",
        }
    }

    fn format(self) -> ConfigFormat {
        match self {
            ClientKind::Codex => ConfigFormat::CodexToml,
            ClientKind::OpenCode => ConfigFormat::OpenCodeJson,
            ClientKind::Claude
            | ClientKind::Antigravity
            | ClientKind::Pi
            | ClientKind::Cursor
            | ClientKind::Windsurf => ConfigFormat::McpServersJson,
        }
    }

    /// The key T3 Code's settings give this harness's provider.
    fn t3_provider(self) -> Option<&'static str> {
        match self {
            ClientKind::Claude => Some("claudeAgent"),
            ClientKind::Codex => Some("codex"),
            ClientKind::Antigravity => Some("antigravity"),
            ClientKind::OpenCode => Some("opencode"),
            ClientKind::Pi => Some("pi"),
            ClientKind::Cursor | ClientKind::Windsurf => None,
        }
    }
}

/// A way of running a harness that Focus found on this PC.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Cli,
    Desktop,
    /// An extension in VS Code or a VS Code-based editor.
    Ide,
    /// T3 Code, with this harness's provider turned on.
    T3,
}

impl Surface {
    fn name(self, kind: ClientKind) -> &'static str {
        match (self, kind) {
            (Surface::Cli, _) => "CLI",
            (Surface::Desktop, ClientKind::Antigravity) => "desktop IDE",
            (Surface::Desktop, ClientKind::Cursor | ClientKind::Windsurf) => "editor",
            (Surface::Desktop, _) => "desktop app",
            (Surface::Ide, _) => "IDE extension",
            (Surface::T3, _) => "T3 Code",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ConfigFormat {
    /// `{ "mcpServers": { "focus": { "command": "...", "args": ["--mcp"] } } }`
    McpServersJson,
    /// `{ "mcp": { "focus": { "type": "local", "command": ["...", "--mcp"], "enabled": true } } }`
    OpenCodeJson,
    /// `[mcp_servers.focus]\ncommand = "..."\nargs = ["--mcp"]`
    CodexToml,
}

/// Connection state of one detected harness.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ClientStatus {
    /// Not yet registered in this harness's config.
    NotConnected,
    /// Registered and running this `focus.exe --mcp`.
    Connected,
    /// Registered, but running something else: a moved Focus, or the old
    /// `focus-mcp.exe` an earlier version installed. Also when only some of
    /// its config files have Focus.
    NeedsUpdate,
    /// Existing config file could not be safely parsed; Focus refuses to overwrite it.
    ConfigError(String),
}

/// One detected local AI harness on this machine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DetectedClient {
    pub kind: ClientKind,
    /// What of it Focus found, in the order its description names them.
    pub surfaces: Vec<Surface>,
    /// Every config file Connect writes, each read by one or more of its
    /// surfaces.
    pub config_paths: Vec<PathBuf>,
    pub status: ClientStatus,
    /// Its home folder, which the file list shortens to `~`.
    home: Option<PathBuf>,
}

impl DetectedClient {
    /// What was found, as "CLI, desktop app, and T3 Code".
    pub fn detail(&self) -> String {
        let names: Vec<&str> = self.surfaces.iter().map(|s| s.name(self.kind)).collect();
        let joined = match names.as_slice() {
            [] => String::new(),
            [one] => (*one).to_owned(),
            [a, b] => format!("{a} and {b}"),
            [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
        };
        let mut chars = joined.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => joined,
        }
    }

    /// The files Connect writes, home shortened to `~`.
    pub fn files(&self) -> String {
        let shown: Vec<String> = self
            .config_paths
            .iter()
            .map(
                |path| match self.home.as_ref().and_then(|h| path.strip_prefix(h).ok()) {
                    Some(rest) => format!("~\\{}", rest.display()),
                    None => path.display().to_string(),
                },
            )
            .collect();
        format!("Writes {}", shown.join(", "))
    }

    /// What to do after connecting so the harness loads Focus.
    pub fn restart_hint(&self) -> String {
        match (self.kind, self.surfaces.contains(&Surface::Desktop)) {
            (ClientKind::Claude, true) => "Restart the CLI or open a new thread; quit Claude Desktop from the tray and reopen it to use Focus in Chat.".to_owned(),
            _ => format!("Restart {} (or open a new thread) to use Focus tools.", self.kind.name()),
        }
    }
}

struct EnvDirs {
    home: Option<PathBuf>,
    appdata: Option<PathBuf>,
    local_appdata: Option<PathBuf>,
    path_dirs: Vec<PathBuf>,
}

impl EnvDirs {
    fn from_system() -> EnvDirs {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
        let local_appdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let path_dirs = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        EnvDirs {
            home,
            appdata,
            local_appdata,
            path_dirs,
        }
    }

    /// Whether `name` runs from `PATH`, as an `.exe` or an npm-style
    /// `.cmd` or `.ps1` shim.
    fn on_path(&self, name: &str) -> bool {
        self.path_dirs.iter().any(|dir| {
            ["exe", "cmd", "ps1"]
                .iter()
                .any(|ext| dir.join(format!("{name}.{ext}")).is_file())
        })
    }

    fn home_join(&self, parts: &[&str]) -> Option<PathBuf> {
        Some(
            parts
                .iter()
                .fold(self.home.clone()?, |p, part| p.join(part)),
        )
    }

    fn local_join(&self, parts: &[&str]) -> Option<PathBuf> {
        Some(
            parts
                .iter()
                .fold(self.local_appdata.clone()?, |p, part| p.join(part)),
        )
    }

    /// The folders in `dir` whose names start with `prefix`, sorted.
    fn dirs_starting(dir: Option<PathBuf>, prefix: &str) -> Vec<PathBuf> {
        let Some(dir) = dir else {
            return Vec::new();
        };
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    name.to_ascii_lowercase()
                        .starts_with(&prefix.to_ascii_lowercase())
                })
            })
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        found.sort();
        found
    }

    /// Whether an editor extension whose id starts with `prefix` is
    /// installed in VS Code or an editor built on it.
    fn has_extension(&self, prefix: &str) -> bool {
        [".vscode", ".vscode-insiders", ".cursor", ".windsurf"]
            .iter()
            .any(|editor| {
                !EnvDirs::dirs_starting(self.home_join(&[editor, "extensions"]), prefix).is_empty()
            })
    }

    fn is_file(path: Option<PathBuf>) -> bool {
        path.is_some_and(|p| p.is_file())
    }

    fn is_dir(path: Option<PathBuf>) -> bool {
        path.is_some_and(|p| p.is_dir())
    }

    /// Whether T3 Code is installed and runs `provider`: its settings don't
    /// turn that provider off.
    fn t3_runs(&self, provider: &str) -> bool {
        let installed = EnvDirs::is_dir(self.local_join(&["Programs", "t3code"]))
            || self.on_path("t3code")
            || self.on_path("t3");
        if !installed || !EnvDirs::is_dir(self.home_join(&[".t3", "userdata"])) {
            return false;
        }
        let settings = self
            .home_join(&[".t3", "userdata", "settings.json"])
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let enabled = settings.as_ref().and_then(|s| {
            s.get("providerInstances")?
                .get(provider)?
                .get("enabled")?
                .as_bool()
        });
        enabled != Some(false)
    }
}

/// Where the Claude desktop app is installed, if it is.
fn claude_desktop_installed(dirs: &EnvDirs) -> bool {
    !EnvDirs::dirs_starting(dirs.local_join(&["Packages"]), "Claude_").is_empty()
        || EnvDirs::is_dir(dirs.local_join(&["AnthropicClaude"]))
        || !EnvDirs::dirs_starting(dirs.local_join(&["Claude-Data"]), "claude_").is_empty()
}

/// The config file the Claude desktop app's Chat tab reads: the first that
/// exists of the current Store app's, an older Store app's, and the
/// classic installer's; else where the installed app would keep it.
fn claude_desktop_config(dirs: &EnvDirs) -> Option<PathBuf> {
    const FILE: &str = "claude_desktop_config.json";
    let data_dirs = EnvDirs::dirs_starting(dirs.local_join(&["Claude-Data"]), "claude_");
    let packages = EnvDirs::dirs_starting(dirs.local_join(&["Packages"]), "Claude_");
    let roaming = |package: &PathBuf| package.join("LocalCache").join("Roaming").join("Claude");
    let classic = dirs.appdata.as_ref().map(|d| d.join("Claude"));
    let candidates: Vec<PathBuf> = data_dirs
        .iter()
        .cloned()
        .chain(packages.iter().map(roaming))
        .chain(classic.clone())
        .map(|dir| dir.join(FILE))
        .collect();
    if let Some(found) = candidates.iter().find(|path| path.is_file()) {
        return Some(found.clone());
    }
    let dir = data_dirs
        .first()
        .cloned()
        .or_else(|| packages.first().map(roaming))
        .or(classic)?;
    Some(dir.join(FILE))
}

/// Scans standard global config/install locations and returns every detected
/// AI harness along with its live connection status against `command`.
pub fn detect_clients(command: &McpCommand) -> Vec<DetectedClient> {
    let dirs = EnvDirs::from_system();
    detect_clients_in(&dirs, command)
}

fn detect_clients_in(dirs: &EnvDirs, command: &McpCommand) -> Vec<DetectedClient> {
    let mut found = Vec::new();
    for kind in ClientKind::ALL {
        let Some((mut surfaces, config_paths)) = probe_client(kind, dirs) else {
            continue;
        };
        // A harness shows only when one of its own programs is installed: a
        // config folder left behind, or T3 Code alone, isn't one.
        if surfaces.is_empty() || config_paths.is_empty() {
            continue;
        }
        if kind
            .t3_provider()
            .is_some_and(|provider| dirs.t3_runs(provider))
        {
            surfaces.push(Surface::T3);
        }
        let status = inspect_statuses(kind.format(), &config_paths, command);
        found.push(DetectedClient {
            kind,
            surfaces,
            config_paths,
            status,
            home: dirs.home.clone(),
        });
    }
    found
}

/// The programs of `kind` installed here, apart from T3 Code, and the config
/// files they read.
fn probe_client(kind: ClientKind, dirs: &EnvDirs) -> Option<(Vec<Surface>, Vec<PathBuf>)> {
    let mut surfaces = Vec::new();
    let mut found = |surface: Surface, yes: bool| {
        if yes {
            surfaces.push(surface);
        }
    };
    let paths = match kind {
        ClientKind::Claude => {
            found(
                Surface::Cli,
                EnvDirs::is_file(dirs.home_join(&[".local", "bin", "claude.exe"]))
                    || dirs.on_path("claude"),
            );
            let desktop = claude_desktop_installed(dirs);
            found(Surface::Desktop, desktop);
            found(Surface::Ide, dirs.has_extension("anthropic.claude-code"));
            // The CLI, the IDE extension, T3 Code, and the desktop app's Code
            // tab read Claude Code's config; the Chat tab reads its own.
            let mut paths = vec![dirs.home_join(&[".claude.json"])?];
            if desktop {
                paths.extend(claude_desktop_config(dirs));
            }
            paths
        }
        ClientKind::Codex => {
            found(
                Surface::Cli,
                EnvDirs::is_file(dirs.local_join(&[
                    "Programs",
                    "OpenAI",
                    "Codex",
                    "bin",
                    "codex.exe",
                ])) || dirs.on_path("codex"),
            );
            found(
                Surface::Desktop,
                !EnvDirs::dirs_starting(dirs.local_join(&["Packages"]), "OpenAI.Codex_").is_empty(),
            );
            found(Surface::Ide, dirs.has_extension("openai.chatgpt"));
            vec![dirs.home_join(&[".codex", "config.toml"])?]
        }
        ClientKind::Antigravity => {
            found(
                Surface::Desktop,
                EnvDirs::is_file(dirs.local_join(&["Programs", "antigravity", "Antigravity.exe"])),
            );
            found(
                Surface::Cli,
                EnvDirs::is_file(dirs.local_join(&["agy", "bin", "agy.exe"]))
                    || dirs.on_path("agy"),
            );
            let mut paths = vec![dirs.home_join(&[".gemini", "config", "mcp_config.json"])?];
            // T3 Code keeps its Antigravity provider's config apart, under
            // `~/.t3/userdata/providers/antigravity/<hash>/config/`.
            if dirs.t3_runs("antigravity") {
                let t3_agy = dirs.home_join(&[".t3", "userdata", "providers", "antigravity"]);
                paths.extend(
                    EnvDirs::dirs_starting(t3_agy, "")
                        .into_iter()
                        .map(|inst| inst.join("config").join("mcp_config.json")),
                );
            }
            paths
        }
        ClientKind::OpenCode => {
            found(Surface::Cli, dirs.on_path("opencode"));
            vec![dirs.home_join(&[".config", "opencode", "opencode.json"])?]
        }
        ClientKind::Pi => {
            found(Surface::Cli, dirs.on_path("pi"));
            vec![dirs.home_join(&[".pi", "agent", "mcp.json"])?]
        }
        ClientKind::Cursor => {
            found(
                Surface::Desktop,
                EnvDirs::is_file(dirs.local_join(&["Programs", "cursor", "Cursor.exe"]))
                    || dirs.on_path("cursor"),
            );
            vec![dirs.home_join(&[".cursor", "mcp.json"])?]
        }
        ClientKind::Windsurf => {
            found(
                Surface::Desktop,
                EnvDirs::is_file(dirs.local_join(&["Programs", "Windsurf", "Windsurf.exe"]))
                    || dirs.on_path("windsurf"),
            );
            vec![dirs.home_join(&[".codeium", "windsurf", "mcp_config.json"])?]
        }
    };
    Some((surfaces, paths))
}

/// Merges Focus's `focus.exe --mcp` entry into every config path for
/// `client` atomically.
pub fn connect_client(client: &DetectedClient, command: &McpCommand) -> Result<(), String> {
    let entry = entry_of(command);
    for path in &client.config_paths {
        match client.kind.format() {
            ConfigFormat::McpServersJson => merge_json_file(path, &entry)?,
            ConfigFormat::OpenCodeJson => merge_opencode_file(path, &entry)?,
            ConfigFormat::CodexToml => merge_toml_file(path, &entry)?,
        }
    }
    Ok(())
}

fn entry_of(command: &McpCommand) -> Entry {
    Entry {
        command: command.exe.to_string_lossy().into_owned(),
        args: command.args.clone(),
    }
}

/// Removes Focus's `focus` MCP entry from every config path for `client`
/// atomically, leaving all other MCP servers and settings untouched.
pub fn disconnect_client(client: &DetectedClient) -> Result<(), String> {
    for path in &client.config_paths {
        match client.kind.format() {
            ConfigFormat::McpServersJson => remove_json_file(path)?,
            ConfigFormat::OpenCodeJson => remove_opencode_file(path)?,
            ConfigFormat::CodexToml => remove_toml_file(path)?,
        }
    }
    Ok(())
}

fn inspect_statuses(format: ConfigFormat, paths: &[PathBuf], command: &McpCommand) -> ClientStatus {
    let mut any_connected = false;
    let mut all_connected = !paths.is_empty();
    let mut any_needs_update = false;
    for path in paths {
        match inspect_status(format, path, command) {
            ClientStatus::ConfigError(err) => return ClientStatus::ConfigError(err),
            ClientStatus::Connected => {
                any_connected = true;
            }
            ClientStatus::NeedsUpdate => {
                all_connected = false;
                any_needs_update = true;
            }
            ClientStatus::NotConnected => {
                all_connected = false;
            }
        }
    }
    if all_connected {
        ClientStatus::Connected
    } else if any_connected || any_needs_update {
        ClientStatus::NeedsUpdate
    } else {
        ClientStatus::NotConnected
    }
}

fn inspect_status(format: ConfigFormat, path: &Path, command: &McpCommand) -> ClientStatus {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return ClientStatus::NotConnected;
        }
        Err(err) => return ClientStatus::ConfigError(format!("Couldn't read config: {err}")),
    };
    let expected = entry_of(command);
    let parsed = match format {
        ConfigFormat::McpServersJson => read_json_focus_command(&raw),
        ConfigFormat::OpenCodeJson => read_opencode_focus_command(&raw),
        ConfigFormat::CodexToml => Ok(read_toml_focus_command(&raw)),
    };
    match parsed {
        Ok(None) => ClientStatus::NotConnected,
        Ok(Some(found))
            if same_command_path(&found.command, &expected.command)
                && found.args == expected.args =>
        {
            ClientStatus::Connected
        }
        Ok(Some(_)) => ClientStatus::NeedsUpdate,
        Err(err) => ClientStatus::ConfigError(err),
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn same_command_path(a: &str, b: &str) -> bool {
    normalize_path_str(a) == normalize_path_str(b)
}

fn normalize_path_str(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let without_verbatim = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let unified = without_verbatim.replace('/', "\\");
    if cfg!(windows) {
        unified.to_ascii_lowercase()
    } else {
        unified
    }
}

// ---------------------------------------------------------------------------
// JSON config (`mcpServers.focus`)
// ---------------------------------------------------------------------------

fn read_json_focus_command(raw: &str) -> Result<Option<Entry>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let val: Value =
        serde_json::from_str(clean).map_err(|e| format!("Invalid JSON in config ({e})"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "Config root must be a JSON object".to_owned())?;
    let Some(servers_val) = obj.get("mcpServers") else {
        return Ok(None);
    };
    let servers = servers_val
        .as_object()
        .ok_or_else(|| "\"mcpServers\" must be a JSON object".to_owned())?;
    let Some(focus) = servers.get("focus") else {
        return Ok(None);
    };
    let command = focus
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let args = string_list(focus.get("args"));
    Ok(Some(Entry { command, args }))
}

fn merge_json_str(raw: &str, entry: &Entry) -> Result<String, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    let mut root = if clean.is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str::<Value>(clean).map_err(|e| format!("Invalid JSON in config ({e})"))?
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| "Config root must be a JSON object".to_owned())?;
    let servers = obj
        .entry("mcpServers".to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "\"mcpServers\" must be a JSON object".to_owned())?;

    if let Some(existing) = servers.get_mut("focus").and_then(Value::as_object_mut) {
        existing.insert("command".to_owned(), json!(entry.command));
        existing.insert("args".to_owned(), json!(entry.args));
    } else {
        servers.insert(
            "focus".to_owned(),
            json!({ "command": entry.command, "args": entry.args }),
        );
    }

    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Failed to serialize JSON config: {e}"))?;
    out.push('\n');
    Ok(out)
}

fn remove_json_str(raw: &str) -> Result<Option<String>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let mut root: Value =
        serde_json::from_str(clean).map_err(|e| format!("Invalid JSON in config ({e})"))?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| "Config root must be a JSON object".to_owned())?;
    let Some(servers_val) = obj.get_mut("mcpServers") else {
        return Ok(None);
    };
    let servers = servers_val
        .as_object_mut()
        .ok_or_else(|| "\"mcpServers\" must be a JSON object".to_owned())?;
    if servers.remove("focus").is_none() {
        return Ok(None);
    }
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Failed to serialize JSON config: {e}"))?;
    out.push('\n');
    Ok(Some(out))
}

fn merge_json_file(path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("Couldn't read {}: {err}", file_label(path))),
    };
    let updated = merge_json_str(&raw, entry)?;
    write_config_atomic(path, updated.as_bytes())
}

fn remove_json_file(path: &Path) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("Couldn't read {}: {err}", file_label(path))),
    };
    let Some(updated) = remove_json_str(&raw)? else {
        return Ok(());
    };
    write_config_atomic(path, updated.as_bytes())
}

// ---------------------------------------------------------------------------
// OpenCode JSON (`mcp.focus = { type: "local", command: ["..."], enabled: true }`)
// ---------------------------------------------------------------------------

fn read_opencode_focus_command(raw: &str) -> Result<Option<Entry>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let val: Value =
        serde_json::from_str(clean).map_err(|e| format!("Invalid JSON in config ({e})"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "Config root must be a JSON object".to_owned())?;
    let Some(mcp_val) = obj.get("mcp") else {
        return Ok(None);
    };
    let mcp = mcp_val
        .as_object()
        .ok_or_else(|| "\"mcp\" must be a JSON object".to_owned())?;
    let Some(focus) = mcp.get("focus") else {
        return Ok(None);
    };
    if focus.get("enabled").and_then(Value::as_bool) == Some(false) {
        // Surface as outdated/needs-update so clicking Update re-enables it.
        return Ok(Some(Entry {
            command: String::new(),
            args: Vec::new(),
        }));
    }
    let mut parts = string_list(focus.get("command")).into_iter();
    let command = parts.next().unwrap_or_default();
    Ok(Some(Entry {
        command,
        args: parts.collect(),
    }))
}

fn merge_opencode_str(raw: &str, entry: &Entry) -> Result<String, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    let mut root = if clean.is_empty() {
        json!({ "$schema": "https://opencode.ai/config.json" })
    } else {
        serde_json::from_str::<Value>(clean).map_err(|e| format!("Invalid JSON in config ({e})"))?
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| "Config root must be a JSON object".to_owned())?;
    let mcp = obj
        .entry("mcp".to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "\"mcp\" must be a JSON object".to_owned())?;

    let mut parts = vec![entry.command.clone()];
    parts.extend(entry.args.iter().cloned());
    if let Some(existing) = mcp.get_mut("focus").and_then(Value::as_object_mut) {
        existing.insert("type".to_owned(), json!("local"));
        existing.insert("command".to_owned(), json!(parts));
        existing.insert("enabled".to_owned(), json!(true));
    } else {
        mcp.insert(
            "focus".to_owned(),
            json!({
                "type": "local",
                "command": parts,
                "enabled": true
            }),
        );
    }

    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Failed to serialize JSON config: {e}"))?;
    out.push('\n');
    Ok(out)
}

fn remove_opencode_str(raw: &str) -> Result<Option<String>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let mut root: Value =
        serde_json::from_str(clean).map_err(|e| format!("Invalid JSON in config ({e})"))?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| "Config root must be a JSON object".to_owned())?;
    let Some(mcp_val) = obj.get_mut("mcp") else {
        return Ok(None);
    };
    let mcp = mcp_val
        .as_object_mut()
        .ok_or_else(|| "\"mcp\" must be a JSON object".to_owned())?;
    if mcp.remove("focus").is_none() {
        return Ok(None);
    }
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Failed to serialize JSON config: {e}"))?;
    out.push('\n');
    Ok(Some(out))
}

fn merge_opencode_file(path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("Couldn't read {}: {err}", file_label(path))),
    };
    let updated = merge_opencode_str(&raw, entry)?;
    write_config_atomic(path, updated.as_bytes())
}

fn remove_opencode_file(path: &Path) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("Couldn't read {}: {err}", file_label(path))),
    };
    let Some(updated) = remove_opencode_str(&raw)? else {
        return Ok(());
    };
    write_config_atomic(path, updated.as_bytes())
}

// ---------------------------------------------------------------------------
// TOML config (Codex `~/.codex/config.toml` -> `[mcp_servers.focus]`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TomlSection {
    Other,
    FocusMain,
    FocusSub,
}

fn classify_toml_header(line: &str) -> Option<TomlSection> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') || trimmed.starts_with("[[") {
        return None;
    }
    let close = trimmed.find(']')?;
    let rest = trimmed[close + 1..].trim();
    if !rest.is_empty() && !rest.starts_with('#') {
        return None;
    }
    let header = &trimmed[1..close];
    let parts: Vec<String> = split_toml_dotted_key(header);
    if parts.len() == 2 && parts[0] == "mcp_servers" && parts[1] == "focus" {
        Some(TomlSection::FocusMain)
    } else if parts.len() > 2 && parts[0] == "mcp_servers" && parts[1] == "focus" {
        Some(TomlSection::FocusSub)
    } else {
        Some(TomlSection::Other)
    }
}

fn split_toml_dotted_key(header: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in header.chars() {
        if let Some(q) = quote {
            if escaped {
                cur.push(ch);
                escaped = false;
            } else if q == '"' && ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else {
            match ch {
                '"' | '\'' => quote = Some(ch),
                '.' => {
                    parts.push(cur.trim().to_owned());
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
    }
    if !cur.trim().is_empty() || !parts.is_empty() {
        parts.push(cur.trim().to_owned());
    }
    parts
}

/// The value of `key = ...` on `line`, unparsed, when the line assigns it.
fn toml_assignment<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let trimmed = line.trim();
    if trimmed.starts_with('#') {
        return None;
    }
    let eq = trimmed.find('=')?;
    (trimmed[..eq].trim() == key).then(|| trimmed[eq + 1..].trim())
}

fn parse_toml_command_assignment(line: &str) -> Option<String> {
    parse_toml_string_literal(toml_assignment(line, "command")?)
}

/// `args = ["--mcp", ...]` on one line, as Focus writes it.
fn parse_toml_args_assignment(line: &str) -> Option<Vec<String>> {
    let rhs = toml_assignment(line, "args")?;
    let inner = rhs.strip_prefix('[')?;
    let close = inner.rfind(']')?;
    let mut out = Vec::new();
    let mut rest = inner[..close].trim();
    while !rest.is_empty() {
        let item = parse_toml_string_literal(rest)?;
        // Skip past the closing quote of this item, then a comma.
        let quote = rest.chars().next()?;
        let mut end = 1;
        let mut escaped = false;
        for (ix, ch) in rest.char_indices().skip(1) {
            if escaped {
                escaped = false;
            } else if quote == '"' && ch == '\\' {
                escaped = true;
            } else if ch == quote {
                end = ix + ch.len_utf8();
                break;
            }
        }
        out.push(item);
        rest = rest[end..].trim_start().trim_start_matches(',').trim();
    }
    Some(out)
}

fn toml_args_line(args: &[String]) -> String {
    let items: Vec<String> = args
        .iter()
        .map(|arg| format!("\"{}\"", escape_toml_basic_string(arg)))
        .collect();
    format!("args = [{}]", items.join(", "))
}

fn parse_toml_string_literal(raw: &str) -> Option<String> {
    let mut chars = raw.chars();
    let quote = chars.next()?;
    match quote {
        '\'' => {
            let mut out = String::new();
            for ch in chars {
                if ch == '\'' {
                    return Some(out);
                }
                out.push(ch);
            }
            None
        }
        '"' => {
            let mut out = String::new();
            let mut escaped = false;
            for ch in chars {
                if escaped {
                    match ch {
                        '\\' => out.push('\\'),
                        '"' => out.push('"'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    return Some(out);
                } else {
                    out.push(ch);
                }
            }
            None
        }
        _ => None,
    }
}

fn escape_toml_basic_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn read_toml_focus_command(raw: &str) -> Option<Entry> {
    let clean = raw.trim_start_matches('\u{feff}');
    let mut section = TomlSection::Other;
    let mut command = None;
    let mut args = Vec::new();
    for line in clean.lines() {
        if let Some(next) = classify_toml_header(line) {
            section = next;
            continue;
        }
        if section != TomlSection::FocusMain {
            continue;
        }
        if command.is_none()
            && let Some(cmd) = parse_toml_command_assignment(line)
        {
            command = Some(cmd);
        } else if let Some(found) = parse_toml_args_assignment(line) {
            args = found;
        }
    }
    command.map(|command| Entry { command, args })
}

fn merge_toml_str(raw: &str, entry: &Entry) -> String {
    let clean = raw.trim_start_matches('\u{feff}');
    let nl = if clean.contains("\r\n") { "\r\n" } else { "\n" };
    let cmd_line = format!("command = \"{}\"", escape_toml_basic_string(&entry.command));
    let args_line = toml_args_line(&entry.args);

    let lines: Vec<&str> = clean.lines().collect();
    let mut section = TomlSection::Other;
    let mut focus_header_idx: Option<usize> = None;
    let mut focus_cmd_idx: Option<usize> = None;
    let mut focus_args_idx: Option<usize> = None;

    for (idx, line) in lines.iter().enumerate() {
        if let Some(next) = classify_toml_header(line) {
            section = next;
            if next == TomlSection::FocusMain && focus_header_idx.is_none() {
                focus_header_idx = Some(idx);
            }
            continue;
        }
        if section != TomlSection::FocusMain {
            continue;
        }
        if focus_cmd_idx.is_none() && parse_toml_command_assignment(line).is_some() {
            focus_cmd_idx = Some(idx);
        } else if focus_args_idx.is_none() && toml_assignment(line, "args").is_some() {
            focus_args_idx = Some(idx);
        }
    }

    let mut out_lines: Vec<String> = lines.into_iter().map(str::to_owned).collect();
    if let Some(cmd_idx) = focus_cmd_idx {
        out_lines[cmd_idx] = cmd_line;
        match focus_args_idx {
            Some(args_idx) => out_lines[args_idx] = args_line,
            None => out_lines.insert(cmd_idx + 1, args_line),
        }
    } else if let Some(hdr_idx) = focus_header_idx {
        if let Some(args_idx) = focus_args_idx {
            out_lines.remove(args_idx);
        }
        out_lines.insert(hdr_idx + 1, args_line);
        out_lines.insert(hdr_idx + 1, cmd_line);
    } else {
        // Append a fresh `[mcp_servers.focus]` table cleanly at EOF.
        while out_lines.last().is_some_and(|l| l.trim().is_empty()) {
            out_lines.pop();
        }
        if !out_lines.is_empty() {
            out_lines.push(String::new());
        }
        out_lines.push("[mcp_servers.focus]".to_owned());
        out_lines.push(cmd_line);
        out_lines.push(args_line);
    }

    let mut out = out_lines.join(nl);
    out.push_str(nl);
    out
}

fn remove_toml_str(raw: &str) -> Option<String> {
    let clean = raw.trim_start_matches('\u{feff}');
    let nl = if clean.contains("\r\n") { "\r\n" } else { "\n" };
    let mut section = TomlSection::Other;
    let mut kept: Vec<&str> = Vec::new();
    let mut removed_any = false;

    for line in clean.lines() {
        if let Some(next) = classify_toml_header(line) {
            section = next;
            if matches!(section, TomlSection::FocusMain | TomlSection::FocusSub) {
                removed_any = true;
                // Trim one preceding blank separator line if we just left one.
                if kept.last().is_some_and(|l| l.trim().is_empty()) {
                    kept.pop();
                }
                continue;
            }
        }
        if matches!(section, TomlSection::FocusMain | TomlSection::FocusSub) {
            removed_any = true;
            continue;
        }
        kept.push(line);
    }

    if !removed_any {
        return None;
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    if kept.is_empty() {
        return Some(String::new());
    }
    let mut out = kept.join(nl);
    out.push_str(nl);
    Some(out)
}

fn merge_toml_file(path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("Couldn't read {}: {err}", file_label(path))),
    };
    let updated = merge_toml_str(&raw, entry);
    write_config_atomic(path, updated.as_bytes())
}

fn remove_toml_file(path: &Path) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("Couldn't read {}: {err}", file_label(path))),
    };
    let Some(updated) = remove_toml_str(&raw) else {
        return Ok(());
    };
    write_config_atomic(path, updated.as_bytes())
}

fn write_config_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
    }
    focus_store::write_atomic(path, bytes)
        .map_err(|e| format!("Couldn't save {}: {e}", file_label(path)))
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .map(str::to_owned)
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus_cmd(exe: &str) -> McpCommand {
        McpCommand {
            exe: PathBuf::from(exe),
            args: vec!["--mcp".to_owned()],
        }
    }

    fn entry(exe: &str) -> Entry {
        entry_of(&focus_cmd(exe))
    }

    #[test]
    fn json_merge_preserves_existing_keys_and_servers() {
        let existing = r#"{
  "theme": "dark",
  "mcpServers": {
    "other": { "command": "npx", "args": ["-y", "something"] }
  }
}"#;
        let exe = r"C:\Users\alice\AppData\Local\Programs\Focus\focus.exe";
        let merged = merge_json_str(existing, &entry(exe)).unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["theme"], "dark");
        assert_eq!(val["mcpServers"]["other"]["command"], "npx");
        assert_eq!(val["mcpServers"]["focus"]["command"], exe);
        assert_eq!(val["mcpServers"]["focus"]["args"], json!(["--mcp"]));
        assert_eq!(read_json_focus_command(&merged).unwrap(), Some(entry(exe)));

        // Disconnecting removes only `focus` and keeps everything else intact.
        let removed = remove_json_str(&merged).unwrap().unwrap();
        let val2: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(val2["theme"], "dark");
        assert_eq!(val2["mcpServers"]["other"]["command"], "npx");
        assert!(val2["mcpServers"].get("focus").is_none());
    }

    #[test]
    fn json_merge_refuses_corrupt_json_without_overwriting() {
        let broken = "{ not valid json";
        assert!(merge_json_str(broken, &entry("focus.exe")).is_err());
        assert!(read_json_focus_command(broken).is_err());
    }

    #[test]
    fn toml_merge_updates_and_removes_while_preserving_comments_and_other_servers() {
        let existing = "# User Codex config\nmodel = \"gpt-5\"\n\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n";
        let exe = r"C:\Users\alice\AppData\Local\Programs\Focus\focus.exe";
        let merged = merge_toml_str(existing, &entry(exe));
        assert!(merged.contains("# User Codex config"));
        assert!(merged.contains("[mcp_servers.github]"));
        assert!(merged.contains("args = [\"--mcp\"]"));
        assert_eq!(read_toml_focus_command(&merged), Some(entry(exe)));

        // Updating an existing `[mcp_servers.focus]` replaces `command` and
        // `args` and preserves extra keys.
        let with_extra = format!("{merged}startup_timeout_sec = 20\n");
        let new_exe = r"D:\Focus\focus.exe";
        let updated = merge_toml_str(&with_extra, &entry(new_exe));
        assert_eq!(read_toml_focus_command(&updated), Some(entry(new_exe)));
        assert_eq!(updated.matches("args = ").count(), 1);
        assert!(updated.contains("startup_timeout_sec = 20"));

        // Removing strips `[mcp_servers.focus]` cleanly and leaves `[mcp_servers.github]`.
        let removed = remove_toml_str(&updated).unwrap();
        assert_eq!(read_toml_focus_command(&removed), None);
        assert!(removed.contains("# User Codex config"));
        assert!(removed.contains("[mcp_servers.github]"));
        assert!(!removed.contains("startup_timeout_sec = 20"));
    }

    #[test]
    fn an_old_focus_mcp_entry_needs_an_update() {
        let old = "[mcp_servers.focus]\ncommand = \"C:\\\\Focus\\\\focus-mcp.exe\"\n";
        let found = read_toml_focus_command(old).unwrap();
        assert!(found.args.is_empty(), "the old bridge took no arguments");
        let updated = merge_toml_str(old, &entry(r"C:\Focus\focus.exe"));
        assert_eq!(
            read_toml_focus_command(&updated),
            Some(entry(r"C:\Focus\focus.exe"))
        );
    }

    #[test]
    fn path_comparison_handles_slashes_and_case() {
        let a = r"C:\Users\Tikka\AppData\Local\Programs\Focus\focus.exe";
        let b = "c:/users/tikka/appdata/local/programs/focus/focus.exe";
        assert!(same_command_path(a, b));
    }

    #[test]
    fn opencode_merge_uses_local_command_array_and_preserves_other_mcp_entries() {
        let existing = r#"{
  "$schema": "https://opencode.ai/config.json",
  "model": "anthropic/claude-sonnet-4-5",
  "mcp": {
    "github": { "type": "remote", "url": "https://example.com/mcp" }
  }
}"#;
        let exe = r"C:\Users\alice\AppData\Local\Programs\Focus\focus.exe";
        let merged = merge_opencode_str(existing, &entry(exe)).unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["model"], "anthropic/claude-sonnet-4-5");
        assert_eq!(val["mcp"]["github"]["type"], "remote");
        assert_eq!(val["mcp"]["focus"]["type"], "local");
        assert_eq!(val["mcp"]["focus"]["command"], json!([exe, "--mcp"]));
        assert_eq!(val["mcp"]["focus"]["enabled"], json!(true));
        assert_eq!(
            read_opencode_focus_command(&merged).unwrap(),
            Some(entry(exe))
        );

        let removed = remove_opencode_str(&merged).unwrap().unwrap();
        let val2: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(val2["mcp"]["github"]["type"], "remote");
        assert!(val2["mcp"].get("focus").is_none());
    }

    fn temp_root(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("focus-mcp-{name}-{nanos}"))
    }

    fn touch(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn dirs_in(root: &Path) -> EnvDirs {
        EnvDirs {
            home: Some(root.join("home")),
            appdata: Some(root.join("appdata")),
            local_appdata: Some(root.join("local")),
            path_dirs: vec![root.join("bin")],
        }
    }

    #[test]
    fn claude_desktop_config_is_found_where_each_install_keeps_it() {
        let root = temp_root("claude-desktop");
        let dirs = dirs_in(&root);
        assert!(!claude_desktop_installed(&dirs));
        // The classic installer keeps it in `%APPDATA%\Claude`.
        std::fs::create_dir_all(root.join("local").join("AnthropicClaude")).unwrap();
        assert!(claude_desktop_installed(&dirs));
        let classic = root
            .join("appdata")
            .join("Claude")
            .join("claude_desktop_config.json");
        assert_eq!(claude_desktop_config(&dirs), Some(classic.clone()));
        // An older Store app keeps it inside its package.
        let package = root.join("local").join("Packages").join("Claude_abc");
        std::fs::create_dir_all(&package).unwrap();
        let in_package = package
            .join("LocalCache")
            .join("Roaming")
            .join("Claude")
            .join("claude_desktop_config.json");
        assert_eq!(claude_desktop_config(&dirs), Some(in_package));
        // A file that exists wins over a folder that only might hold one.
        touch(&classic, "{}");
        assert_eq!(claude_desktop_config(&dirs), Some(classic));
        // The current Store app keeps it in `Claude-Data`.
        let data = root.join("local").join("Claude-Data").join("claude_abc");
        let current = data.join("claude_desktop_config.json");
        touch(&current, "{}");
        assert_eq!(claude_desktop_config(&dirs), Some(current));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detect_and_connect_end_to_end_in_temp_dirs() {
        let root = temp_root("clients");
        let home = root.join("home");
        let local = root.join("local");
        let bin = root.join("bin");
        // Claude: the CLI and the Store desktop app, with an entry an
        // earlier version wrote for the separate `focus-mcp.exe`.
        touch(&home.join(".local").join("bin").join("claude.exe"), "");
        touch(
            &home.join(".claude.json"),
            r#"{"mcpServers":{"focus":{"command":"C:\\Focus\\focus-mcp.exe"}}}"#,
        );
        std::fs::create_dir_all(local.join("Packages").join("Claude_abc")).unwrap();
        let desktop_config = local
            .join("Claude-Data")
            .join("claude_abc")
            .join("claude_desktop_config.json");
        touch(&desktop_config, r#"{"preferences":{"sidebarMode":"chat"}}"#);
        // Codex: the CLI and the desktop app.
        let codex = ["Programs", "OpenAI", "Codex", "bin", "codex.exe"];
        touch(
            &codex.iter().fold(local.clone(), |p, part| p.join(part)),
            "",
        );
        std::fs::create_dir_all(local.join("Packages").join("OpenAI.Codex_xyz")).unwrap();
        // Antigravity: the desktop IDE, with T3 Code's own copy of its config.
        touch(
            &local
                .join("Programs")
                .join("antigravity")
                .join("Antigravity.exe"),
            "",
        );
        let t3_agy = home
            .join(".t3")
            .join("userdata")
            .join("providers")
            .join("antigravity")
            .join("abc123")
            .join("config");
        touch(&t3_agy.join("mcp_config.json"), "");
        // OpenCode and Pi: npm CLIs only.
        touch(&bin.join("opencode.cmd"), "");
        touch(&bin.join("pi.ps1"), "");
        // Cursor: only a folder left behind.
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        // T3 Code, with its Pi provider off.
        std::fs::create_dir_all(local.join("Programs").join("t3code")).unwrap();
        touch(
            &home.join(".t3").join("userdata").join("settings.json"),
            r#"{"providerInstances":{"pi":{"enabled":false},"opencode":{"enabled":true}}}"#,
        );

        let command = focus_cmd(&root.join("focus.exe").to_string_lossy());
        let dirs = dirs_in(&root);
        let found = detect_clients_in(&dirs, &command);
        let rows: Vec<(ClientKind, String)> = found.iter().map(|c| (c.kind, c.detail())).collect();
        let row = |kind, detail: &str| (kind, detail.to_owned());
        assert_eq!(
            rows,
            vec![
                row(ClientKind::Claude, "CLI, desktop app, and T3 Code"),
                row(ClientKind::Codex, "CLI, desktop app, and T3 Code"),
                row(ClientKind::Antigravity, "Desktop IDE and T3 Code"),
                row(ClientKind::OpenCode, "CLI and T3 Code"),
                row(ClientKind::Pi, "CLI"),
            ]
        );
        assert_eq!(
            found[0].config_paths,
            vec![home.join(".claude.json"), desktop_config.clone()]
        );
        assert!(found[0].files().contains(r"~\.claude.json"));
        assert!(found[0].restart_hint().contains("Claude Desktop"));
        assert_eq!(
            found[2].config_paths.len(),
            2,
            "T3 Code's Antigravity config too"
        );
        assert_eq!(
            found[0].status,
            ClientStatus::NeedsUpdate,
            "the old focus-mcp.exe entry asks for an update"
        );
        assert!(
            found[1..]
                .iter()
                .all(|c| c.status == ClientStatus::NotConnected)
        );

        for client in &found {
            connect_client(client, &command).unwrap();
        }
        let after_connect = detect_clients_in(&dirs, &command);
        assert!(
            after_connect
                .iter()
                .all(|c| c.status == ClientStatus::Connected)
        );
        let read = |path: &Path| -> Value {
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        let desktop = read(&desktop_config);
        assert_eq!(desktop["preferences"]["sidebarMode"], "chat");
        assert_eq!(desktop["mcpServers"]["focus"]["args"], json!(["--mcp"]));
        let agy_t3_raw = std::fs::read_to_string(t3_agy.join("mcp_config.json")).unwrap();
        assert!(agy_t3_raw.contains("focus.exe") && agy_t3_raw.contains("--mcp"));

        // If the desktop app's Chat config loses Focus while Claude Code's
        // keeps it, Claude asks for an update, which repairs it.
        touch(&desktop_config, r#"{"preferences":{"sidebarMode":"chat"}}"#);
        let partial = detect_clients_in(&dirs, &command);
        assert_eq!(partial[0].status, ClientStatus::NeedsUpdate);
        connect_client(&partial[0], &command).unwrap();
        let repaired = detect_clients_in(&dirs, &command);
        assert!(repaired.iter().all(|c| c.status == ClientStatus::Connected));

        for client in &repaired {
            disconnect_client(client).unwrap();
        }
        let after_disconnect = detect_clients_in(&dirs, &command);
        assert!(
            after_disconnect
                .iter()
                .all(|c| c.status == ClientStatus::NotConnected)
        );
        let desktop = read(&desktop_config);
        assert!(desktop["mcpServers"].get("focus").is_none());
        assert_eq!(desktop["preferences"]["sidebarMode"], "chat");

        // Without T3 Code installed, no row names it and its Antigravity
        // config is left alone.
        std::fs::remove_dir_all(local.join("Programs").join("t3code")).unwrap();
        let without_t3 = detect_clients_in(&dirs, &command);
        assert!(
            without_t3
                .iter()
                .all(|c| !c.surfaces.contains(&Surface::T3))
        );
        assert_eq!(without_t3[2].config_paths.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
