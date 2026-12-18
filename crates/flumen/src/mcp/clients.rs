//! Detection of the AI apps on this PC (Claude Code, the Claude app, Codex,
//! Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf, and VS Code
//! with Copilot), the files Connect writes for each, and safe merging of
//! their MCP configs. An app shows only when one of its programs is
//! installed, and it names just the parts of it that are.
//!
//! Each MCP config is merged atomically without clobbering existing
//! servers, settings, or TOML comments. The skill folders and the
//! instructions block are written by `publish`.

use crate::i18n::{tr, trc};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::McpCommand;
use super::settings::{McpSettings, WayIn};

/// What an AI app's config holds for Flumen: the program and its arguments.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Entry {
    command: String,
    args: Vec<String>,
}

/// The AI apps Connect knows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum ClientKind {
    /// Claude Code: the CLI, the IDE extension, T3 Code, and the Claude
    /// app's Code tab, which all read Claude Code's files.
    ClaudeCode,
    /// The Claude app's Chat tab, which reads its own MCP config.
    ClaudeDesktop,
    Codex,
    Antigravity,
    GeminiCli,
    OpenCode,
    Pi,
    Cursor,
    Windsurf,
    /// GitHub Copilot's agent in VS Code.
    Copilot,
}

impl ClientKind {
    pub const ALL: [ClientKind; 10] = [
        ClientKind::ClaudeCode,
        ClientKind::ClaudeDesktop,
        ClientKind::Codex,
        ClientKind::Antigravity,
        ClientKind::GeminiCli,
        ClientKind::OpenCode,
        ClientKind::Pi,
        ClientKind::Cursor,
        ClientKind::Windsurf,
        ClientKind::Copilot,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ClientKind::ClaudeCode => "Claude Code",
            ClientKind::ClaudeDesktop => "Claude app",
            ClientKind::Codex => "Codex",
            ClientKind::Antigravity => "Antigravity",
            ClientKind::GeminiCli => "Gemini CLI",
            ClientKind::OpenCode => "OpenCode",
            ClientKind::Pi => "Pi",
            ClientKind::Cursor => "Cursor",
            ClientKind::Windsurf => "Windsurf",
            ClientKind::Copilot => "VS Code Copilot",
        }
    }

    /// The app's key in `mcp.json` and in `--app`.
    pub fn key(self) -> &'static str {
        match self {
            ClientKind::ClaudeCode => "claude",
            ClientKind::ClaudeDesktop => "claude-desktop",
            ClientKind::Codex => "codex",
            ClientKind::Antigravity => "antigravity",
            ClientKind::GeminiCli => "gemini-cli",
            ClientKind::OpenCode => "opencode",
            ClientKind::Pi => "pi",
            ClientKind::Cursor => "cursor",
            ClientKind::Windsurf => "windsurf",
            ClientKind::Copilot => "copilot",
        }
    }

    /// The ways in the app can use: the command needs a terminal, so the
    /// Claude app's Chat tab has only MCP; Pi has no MCP.
    pub fn ways(self) -> &'static [WayIn] {
        match self {
            ClientKind::ClaudeDesktop => &[WayIn::Mcp],
            ClientKind::Pi => &[WayIn::Command],
            _ => &[WayIn::Command, WayIn::Mcp],
        }
    }

    /// The way in an app gets unless Settings picks the other.
    pub fn default_way(self) -> WayIn {
        self.ways()[0]
    }

    fn format(self) -> ConfigFormat {
        match self {
            ClientKind::Codex => ConfigFormat::CodexToml,
            ClientKind::OpenCode => ConfigFormat::OpenCodeJson,
            ClientKind::Copilot => ConfigFormat::VsCodeJson,
            _ => ConfigFormat::McpServersJson,
        }
    }

    /// The key T3 Code's settings give this app's provider.
    fn t3_provider(self) -> Option<&'static str> {
        match self {
            ClientKind::ClaudeCode => Some("claudeAgent"),
            ClientKind::Codex => Some("codex"),
            ClientKind::Antigravity => Some("antigravity"),
            ClientKind::OpenCode => Some("opencode"),
            ClientKind::Pi => Some("pi"),
            _ => None,
        }
    }
}

/// A way of running an app that Flumen found on this PC.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Cli,
    Desktop,
    /// An extension in VS Code or a VS Code-based editor.
    Ide,
    /// T3 Code, with this app's provider turned on.
    T3,
}

impl Surface {
    fn name(self, kind: ClientKind) -> &'static str {
        match (self, kind) {
            (Surface::Cli, _) => "CLI",
            (Surface::Desktop, ClientKind::ClaudeCode) => tr("Claude app’s Code tab"),
            (Surface::Desktop, ClientKind::ClaudeDesktop) => tr("Chat tab"),
            (Surface::Desktop, ClientKind::Antigravity) => tr("desktop IDE"),
            (Surface::Desktop, ClientKind::Cursor | ClientKind::Windsurf) => tr("editor"),
            (Surface::Desktop, _) => tr("desktop app"),
            (Surface::Ide, ClientKind::Copilot) => tr("VS Code extension"),
            (Surface::Ide, _) => tr("IDE extension"),
            (Surface::T3, _) => "T3 Code",
        }
    }
}

/// The key of Flumen's entry among an app's MCP servers.
pub const SERVER_KEY: &str = "flumen";
/// The key an older Focus wrote its entry under, taken out again when it is
/// that Focus's own (see [`is_legacy_entry`]).
pub const LEGACY_SERVER_KEY: &str = "focus";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ConfigFormat {
    /// `{ "mcpServers": { "flumen": { "command": "...", "args": ["--mcp"] } } }`
    McpServersJson,
    /// `{ "mcp": { "flumen": { "type": "local", "command": ["...", "--mcp"], "enabled": true } } }`
    OpenCodeJson,
    /// `[mcp_servers.flumen]\ncommand = "..."\nargs = ["--mcp"]`
    CodexToml,
    /// `{ "servers": { "flumen": { "type": "stdio", "command": "...", "args": ["--mcp"] } } }`
    VsCodeJson,
}

/// Where an app reads its global instructions.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Instructions {
    /// The user's own file (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`): Flumen
    /// keeps a marked block in it and never touches the rest.
    Block(PathBuf),
    /// A file of Flumen's own in a folder of instruction files, which
    /// Flumen writes whole and deletes on disconnect.
    OwnFile(PathBuf),
}

impl Instructions {
    pub fn path(&self) -> &Path {
        match self {
            Instructions::Block(path) | Instructions::OwnFile(path) => path,
        }
    }
}

/// Every file and folder Connect may write for one app.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct AppFiles {
    /// The MCP configs the app reads, for the MCP way in.
    pub mcp_configs: Vec<PathBuf>,
    /// The folder of the app's user skills, where Connect writes the
    /// `flumen` skill and the user's own.
    pub skills_dir: Option<PathBuf>,
    /// The app's global instructions, for the command way in.
    pub instructions: Option<Instructions>,
    /// The settings file whose `env` the app gives the commands it runs,
    /// where the command way's connection code goes (Claude Code's
    /// `settings.json`). `None`: the app has none Flumen knows, so its
    /// command calls can't prove which app they are.
    pub code_env: Option<PathBuf>,
    /// Where another layout of the app keeps its skills and instructions
    /// (Windsurf's beside Devin for Desktop's): Connect writes nothing
    /// there, and takes out what it wrote there before.
    pub other_layout: Option<(Option<PathBuf>, Option<Instructions>)>,
}

/// Connection state of one detected app.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ClientStatus {
    /// Flumen isn't set up in it.
    NotConnected,
    /// Set up, with every file Flumen writes in place.
    Connected,
    /// Set up, but a file is missing or out of date: an MCP config that
    /// runs another `flumen.exe` or carries no `--app` (as before M31), a
    /// way in Settings no longer picks, or a file the user removed.
    NeedsUpdate,
    /// A config file can't be parsed safely; Flumen refuses to overwrite it.
    ConfigError(String),
}

/// One detected AI app on this machine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DetectedClient {
    pub kind: ClientKind,
    /// What of it Flumen found, in the order its description names them.
    pub surfaces: Vec<Surface>,
    pub files: AppFiles,
    pub status: ClientStatus,
    /// The way in it uses when connected, else the one it would get.
    pub way: WayIn,
    /// Its home folder, which the file list shortens to `~`.
    home: Option<PathBuf>,
}

impl DetectedClient {
    /// What was found, as "CLI, desktop app, and T3 Code".
    pub fn detail(&self) -> String {
        if self.surfaces.is_empty() {
            // Still connected, so Disconnect can take Flumen's files out.
            return tr("Not found on this PC any more").to_owned();
        }
        let names: Vec<&str> = self.surfaces.iter().map(|s| s.name(self.kind)).collect();
        let joined = match names.as_slice() {
            [] => String::new(),
            [one] => (*one).to_owned(),
            [a, b] => trf!("{first} and {second}", first = a, second = b),
            [rest @ .., last] => trf!(
                "{list}, and {last}",
                list = rest.join(trc("list separator", ", ")),
                last = last
            ),
        };
        // The names are written as they read inside a sentence; English
        // starts the line with a capital. Other languages keep the
        // translator's case, as a case change is wrong for some (Turkish).
        if crate::i18n::current() != crate::i18n::Lang::En {
            return joined;
        }
        let mut chars = joined.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => joined,
        }
    }

    /// `path` with the home folder shortened to `~`.
    pub fn short(&self, path: &Path) -> String {
        match self.home.as_ref().and_then(|h| path.strip_prefix(h).ok()) {
            Some(rest) => format!("~\\{}", rest.display()),
            None => path.display().to_string(),
        }
    }

    /// The places Connect writes for `way`, home shortened to `~`.
    pub fn files_for(&self, way: WayIn) -> String {
        let mut shown: Vec<String> = Vec::new();
        if let Some(dir) = &self.files.skills_dir {
            shown.push(format!(
                "{}\\{}",
                self.short(dir),
                super::publish::FLUMEN_SKILL
            ));
        }
        match way {
            WayIn::Command => {
                shown.extend(
                    self.files
                        .instructions
                        .as_ref()
                        .map(|i| self.short(i.path())),
                );
                shown.extend(self.files.code_env.as_ref().map(|p| self.short(p)));
            }
            WayIn::Mcp => shown.extend(self.files.mcp_configs.iter().map(|p| self.short(p))),
        }
        trf!(
            "Writes {files}",
            files = shown.join(trc("list separator", ", "))
        )
    }

    /// What to do after connecting so the app loads Flumen.
    pub fn restart_hint(&self) -> String {
        match self.kind {
            ClientKind::ClaudeDesktop => {
                tr("Quit the Claude app from the tray and reopen it to use Flumen in Chat.")
                    .to_owned()
            }
            kind => trf!(
                "Restart {app} (or open a new thread) to use Flumen.",
                app = kind.name()
            ),
        }
    }
}

#[derive(Clone, Debug)]
pub struct EnvDirs {
    home: Option<PathBuf>,
    appdata: Option<PathBuf>,
    local_appdata: Option<PathBuf>,
    path_dirs: Vec<PathBuf>,
}

impl EnvDirs {
    /// The user's home folder.
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    pub fn from_system() -> EnvDirs {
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

    /// Folders under `root` in place of the real ones: `home`, `appdata`,
    /// `local`, and `bin` on `PATH`.
    #[cfg(test)]
    pub fn for_test(root: &Path) -> EnvDirs {
        EnvDirs {
            home: Some(root.join("home")),
            appdata: Some(root.join("appdata")),
            local_appdata: Some(root.join("local")),
            path_dirs: vec![root.join("bin")],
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

    fn appdata_join(&self, parts: &[&str]) -> Option<PathBuf> {
        Some(
            parts
                .iter()
                .fold(self.appdata.clone()?, |p, part| p.join(part)),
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
    /// installed in one of `editors` (folders in home, as `.vscode`).
    fn has_extension_in(&self, editors: &[&str], prefix: &str) -> bool {
        editors.iter().any(|editor| {
            !EnvDirs::dirs_starting(self.home_join(&[editor, "extensions"]), prefix).is_empty()
        })
    }

    /// Whether an editor extension whose id starts with `prefix` is
    /// installed in VS Code or an editor built on it.
    fn has_extension(&self, prefix: &str) -> bool {
        self.has_extension_in(
            &[".vscode", ".vscode-insiders", ".cursor", ".windsurf"],
            prefix,
        )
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

/// Scans standard install and config locations and returns every detected
/// AI app with its connection status.
pub fn detect_clients(command: &McpCommand, settings: &McpSettings) -> Vec<DetectedClient> {
    detect_clients_in(&EnvDirs::from_system(), command, settings)
}

pub fn detect_clients_in(
    dirs: &EnvDirs,
    command: &McpCommand,
    settings: &McpSettings,
) -> Vec<DetectedClient> {
    let mut found = Vec::new();
    for kind in ClientKind::ALL {
        let Some((mut surfaces, files)) = probe_client(kind, dirs) else {
            continue;
        };
        // An app shows only when one of its own programs is installed: a
        // config folder left behind, or T3 Code alone, isn't one. One that
        // is connected still shows, so Settings can disconnect it.
        if surfaces.is_empty() && !settings.connected.contains_key(kind.key()) {
            continue;
        }
        if kind
            .t3_provider()
            .is_some_and(|provider| dirs.t3_runs(provider))
        {
            surfaces.push(Surface::T3);
        }
        let connected = settings.connected.get(kind.key()).copied();
        let way = connected.unwrap_or_else(|| wanted_way(kind, settings));
        let status = status_of(kind, &files, connected, command, settings);
        found.push(DetectedClient {
            kind,
            surfaces,
            files,
            status,
            way,
            home: dirs.home.clone(),
        });
    }
    found
}

/// The way in Settings picks for `kind`, or its default.
pub fn wanted_way(kind: ClientKind, settings: &McpSettings) -> WayIn {
    settings
        .connections
        .get(kind.key())
        .and_then(|c| c.way)
        .filter(|way| kind.ways().contains(way))
        .unwrap_or_else(|| kind.default_way())
}

fn status_of(
    kind: ClientKind,
    files: &AppFiles,
    connected: Option<WayIn>,
    command: &McpCommand,
    settings: &McpSettings,
) -> ClientStatus {
    let code = settings.codes.get(kind.key()).map(String::as_str);
    let mcp = inspect_statuses(
        kind.format(),
        &files.mcp_configs,
        &entry_of(command, kind, code),
    );
    if let ClientStatus::ConfigError(err) = mcp {
        return ClientStatus::ConfigError(err);
    }
    let has_mcp_entry = matches!(mcp, ClientStatus::Connected | ClientStatus::NeedsUpdate);
    // What an installed Focus wrote before the rename: an update takes it
    // out and sets the app up as Flumen.
    let legacy = super::publish::has_legacy(kind, files);
    let Some(way) = connected else {
        // Flumen is in its MCP config, but Connect hasn't set the app up
        // since M31: an update gives it its way in.
        return match has_mcp_entry || legacy {
            true => ClientStatus::NeedsUpdate,
            false => ClientStatus::NotConnected,
        };
    };
    if legacy {
        return ClientStatus::NeedsUpdate;
    }
    // Another Flumen program set the apps up, so this one writes nothing
    // into them until Update moves them over: a command app's files look
    // right still, but they don't change.
    if let Ok(exe) = std::env::current_exe()
        && !super::publish::exe_matches(settings, &exe)
    {
        return ClientStatus::NeedsUpdate;
    }
    if way != wanted_way(kind, settings) {
        return ClientStatus::NeedsUpdate;
    }
    if way == WayIn::Mcp && settings.adopted.contains(kind.key()) {
        // Taken as connected from before M31, with none of Flumen's files
        // written: its own MCP entry is all it has.
        return match holds_own_entry(kind, files, command) {
            true => ClientStatus::Connected,
            false => ClientStatus::NeedsUpdate,
        };
    }
    let skill_ok = || {
        !settings.notes_access.can_read()
            || files.skills_dir.as_ref().is_none_or(|dir| {
                dir.join(super::publish::FLUMEN_SKILL)
                    .join(super::publish::MARKER)
                    .is_file()
            })
    };
    let ok = match way {
        WayIn::Mcp => mcp == ClientStatus::Connected && skill_ok(),
        WayIn::Command => {
            !has_mcp_entry
                && skill_ok()
                && files
                    .instructions
                    .as_ref()
                    .is_none_or(|i| super::block::file_has_block(i.path()))
                && match (&files.code_env, code) {
                    (Some(path), Some(code)) => env_holds_code(path, code),
                    _ => true,
                }
        }
    };
    match ok {
        true => ClientStatus::Connected,
        false => ClientStatus::NeedsUpdate,
    }
}

/// The programs of `kind` installed here, apart from T3 Code, and the files
/// Connect writes for it.
fn probe_client(kind: ClientKind, dirs: &EnvDirs) -> Option<(Vec<Surface>, AppFiles)> {
    let mut surfaces = Vec::new();
    let mut found = |surface: Surface, yes: bool| {
        if yes {
            surfaces.push(surface);
        }
    };
    let home = |parts: &[&str]| dirs.home_join(parts);
    let files = match kind {
        ClientKind::ClaudeCode => {
            found(
                Surface::Cli,
                EnvDirs::is_file(home(&[".local", "bin", "claude.exe"])) || dirs.on_path("claude"),
            );
            found(Surface::Desktop, claude_desktop_installed(dirs));
            found(Surface::Ide, dirs.has_extension("anthropic.claude-code"));
            // The CLI, the IDE extension, T3 Code, and the desktop app's
            // Code tab read Claude Code's files.
            AppFiles {
                mcp_configs: vec![home(&[".claude.json"])?],
                skills_dir: home(&[".claude", "skills"]),
                instructions: home(&[".claude", "CLAUDE.md"]).map(Instructions::Block),
                // Its `env` reaches every command Claude Code runs.
                code_env: home(&[".claude", "settings.json"]),
                other_layout: None,
            }
        }
        ClientKind::ClaudeDesktop => {
            found(Surface::Desktop, claude_desktop_installed(dirs));
            // The Chat tab has no skills folder of its own: it gets the
            // skill over MCP.
            AppFiles {
                mcp_configs: claude_desktop_config(dirs).into_iter().collect(),
                skills_dir: None,
                instructions: None,
                code_env: None,
                other_layout: None,
            }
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
            AppFiles {
                mcp_configs: vec![home(&[".codex", "config.toml"])?],
                skills_dir: home(&[".agents", "skills"]),
                instructions: home(&[".codex", "AGENTS.md"]).map(Instructions::Block),
                code_env: None,
                other_layout: None,
            }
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
            let mut mcp = vec![home(&[".gemini", "config", "mcp_config.json"])?];
            // T3 Code keeps its Antigravity provider's config apart, under
            // `~/.t3/userdata/providers/antigravity/<hash>/config/`.
            if dirs.t3_runs("antigravity") {
                let t3_agy = home(&[".t3", "userdata", "providers", "antigravity"]);
                mcp.extend(
                    EnvDirs::dirs_starting(t3_agy, "")
                        .into_iter()
                        .map(|inst| inst.join("config").join("mcp_config.json")),
                );
            }
            AppFiles {
                mcp_configs: mcp,
                skills_dir: home(&[".gemini", "config", "skills"]),
                instructions: home(&[".gemini", "GEMINI.md"]).map(Instructions::Block),
                code_env: None,
                other_layout: None,
            }
        }
        ClientKind::GeminiCli => {
            found(Surface::Cli, dirs.on_path("gemini"));
            AppFiles {
                mcp_configs: vec![home(&[".gemini", "settings.json"])?],
                skills_dir: home(&[".gemini", "skills"]),
                instructions: home(&[".gemini", "GEMINI.md"]).map(Instructions::Block),
                code_env: None,
                other_layout: None,
            }
        }
        ClientKind::OpenCode => {
            found(Surface::Cli, dirs.on_path("opencode"));
            AppFiles {
                mcp_configs: vec![home(&[".config", "opencode", "opencode.json"])?],
                skills_dir: home(&[".config", "opencode", "skills"]),
                instructions: home(&[".config", "opencode", "AGENTS.md"]).map(Instructions::Block),
                code_env: None,
                other_layout: None,
            }
        }
        ClientKind::Pi => {
            found(Surface::Cli, dirs.on_path("pi"));
            // Pi has no MCP of its own; this is the file an MCP extension
            // read, which Connect wrote before M31 and now only removes.
            AppFiles {
                mcp_configs: vec![home(&[".pi", "agent", "mcp.json"])?],
                skills_dir: home(&[".pi", "agent", "skills"]),
                instructions: home(&[".pi", "agent", "AGENTS.md"]).map(Instructions::Block),
                code_env: None,
                other_layout: None,
            }
        }
        ClientKind::Cursor => {
            found(
                Surface::Desktop,
                EnvDirs::is_file(dirs.local_join(&["Programs", "cursor", "Cursor.exe"]))
                    || dirs.on_path("cursor"),
            );
            // Cursor's user rules live in its settings, not in a file.
            AppFiles {
                mcp_configs: vec![home(&[".cursor", "mcp.json"])?],
                skills_dir: home(&[".cursor", "skills"]),
                instructions: None,
                code_env: None,
                other_layout: None,
            }
        }
        ClientKind::Windsurf => {
            // Windsurf became Devin for Desktop, which keeps its own files
            // under `~/.config/devin` and `~/.devin`, and still reads the
            // MCP config under `~/.codeium/windsurf` (docs.devin.ai,
            // 2026-11-29). Its layout wins once it is there.
            let devin = EnvDirs::is_file(dirs.local_join(&["Programs", "Devin", "Devin.exe"]))
                || EnvDirs::is_dir(home(&[".config", "devin"]))
                || EnvDirs::is_dir(home(&[".devin"]));
            found(
                Surface::Desktop,
                EnvDirs::is_file(dirs.local_join(&["Programs", "Windsurf", "Windsurf.exe"]))
                    || EnvDirs::is_file(dirs.local_join(&["Programs", "Devin", "Devin.exe"]))
                    || dirs.on_path("windsurf")
                    || dirs.on_path("devin"),
            );
            let devin_layout = (
                home(&[".config", "devin", "skills"]),
                home(&[".devin", "global_rules.md"]),
            );
            let windsurf_layout = (
                home(&[".codeium", "windsurf", "skills"]),
                home(&[".codeium", "windsurf", "memories", "global_rules.md"]),
            );
            // What Connect wrote under the layout not in use goes, so a
            // switch to Devin leaves no Windsurf copies behind.
            let ((skills_dir, rules), (old_skills, old_rules)) = match devin {
                true => (devin_layout, windsurf_layout),
                false => (windsurf_layout, devin_layout),
            };
            AppFiles {
                mcp_configs: vec![home(&[".codeium", "windsurf", "mcp_config.json"])?],
                skills_dir,
                instructions: rules.map(Instructions::Block),
                code_env: None,
                other_layout: Some((old_skills, old_rules.map(Instructions::Block))),
            }
        }
        ClientKind::Copilot => {
            found(
                Surface::Ide,
                dirs.has_extension_in(&[".vscode", ".vscode-insiders"], "github.copilot"),
            );
            AppFiles {
                mcp_configs: vec![dirs.appdata_join(&["Code", "User", "mcp.json"])?],
                skills_dir: home(&[".copilot", "skills"]),
                instructions: home(&[".copilot", "instructions", "flumen.instructions.md"])
                    .map(Instructions::OwnFile),
                code_env: None,
                other_layout: None,
            }
        }
    };
    Some((surfaces, files))
}

/// Merges Flumen's `flumen.exe --mcp --app <key> --connection <code>` entry
/// into every MCP config of `client` atomically.
pub fn write_mcp_entries(
    client: &DetectedClient,
    command: &McpCommand,
    code: Option<&str>,
) -> Result<(), String> {
    let entry = entry_of(command, client.kind, code);
    for path in &client.files.mcp_configs {
        match client.kind.format() {
            ConfigFormat::McpServersJson => merge_json_file(path, &entry)?,
            ConfigFormat::OpenCodeJson => merge_opencode_file(path, &entry)?,
            ConfigFormat::CodexToml => merge_toml_file(path, &entry)?,
            ConfigFormat::VsCodeJson => merge_vscode_file(path, &entry)?,
        }
    }
    Ok(())
}

/// The entry an app's MCP config gets: this `flumen.exe --mcp`, naming the
/// app, and with its connection code, which proves the app to Flumen.
fn entry_of(command: &McpCommand, kind: ClientKind, code: Option<&str>) -> Entry {
    let mut args = command.args.clone();
    args.push("--app".to_owned());
    args.push(kind.key().to_owned());
    if let Some(code) = code {
        args.push("--connection".to_owned());
        args.push(code.to_owned());
    }
    Entry {
        command: command.exe.to_string_lossy().into_owned(),
        args,
    }
}

/// Removes Flumen's `flumen` MCP entry from every config of `client`
/// atomically, leaving all other MCP servers and settings untouched.
pub fn remove_mcp_entries(client: &DetectedClient) -> Result<(), String> {
    for path in &client.files.mcp_configs {
        remove_entry_at(client.kind.format(), path, SERVER_KEY)?;
    }
    Ok(())
}

fn remove_entry_at(format: ConfigFormat, path: &Path, key: &str) -> Result<(), String> {
    match format {
        ConfigFormat::McpServersJson => remove_json_file(path, key),
        ConfigFormat::OpenCodeJson => remove_opencode_file(path, key),
        ConfigFormat::CodexToml => remove_toml_file(path, key),
        ConfigFormat::VsCodeJson => remove_vscode_file(path, key),
    }
}

/// Whether `found`, under the old `focus` key, is what an older Focus wrote:
/// it runs a `focus.exe` (`focus.exe --mcp`) or the `focus-mcp.exe` bridge
/// from before that. Another server the user named `focus` is theirs.
fn is_legacy_entry(found: &Entry) -> bool {
    let command = normalize_path_str(&found.command);
    let name = command.rsplit('\\').next().unwrap_or(&command);
    name.eq_ignore_ascii_case("focus.exe") || name.eq_ignore_ascii_case("focus-mcp.exe")
}

/// The configs of `client` that hold an older Focus's own `focus` entry. A
/// config that can't be read holds none, as far as this goes.
fn legacy_entry_configs(client_format: ConfigFormat, files: &AppFiles) -> Vec<PathBuf> {
    files
        .mcp_configs
        .iter()
        .filter(|path| {
            matches!(read_entry_at(client_format, path, LEGACY_SERVER_KEY), Ok(Some(found)) if is_legacy_entry(&found))
        })
        .cloned()
        .collect()
}

/// Whether an older Focus left its own MCP entry in one of the configs of
/// `kind` among `files`.
pub fn has_legacy_entry_in(kind: ClientKind, files: &AppFiles) -> bool {
    !legacy_entry_configs(kind.format(), files).is_empty()
}

/// Takes an older Focus's own `focus` MCP entry out of every config of
/// `client` that holds one, leaving every other server as it was.
pub fn remove_legacy_mcp_entries(client: &DetectedClient) -> Result<(), String> {
    for path in legacy_entry_configs(client.kind.format(), &client.files) {
        remove_entry_at(client.kind.format(), &path, LEGACY_SERVER_KEY)?;
    }
    Ok(())
}

fn inspect_statuses(format: ConfigFormat, paths: &[PathBuf], expected: &Entry) -> ClientStatus {
    let mut any_connected = false;
    let mut all_connected = !paths.is_empty();
    let mut any_needs_update = false;
    for path in paths {
        match inspect_status(format, path, expected) {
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

/// Flumen's entry in the MCP config at `path`, if it has one.
fn read_entry(format: ConfigFormat, path: &Path) -> Result<Option<Entry>, String> {
    read_entry_at(format, path, SERVER_KEY)
}

/// The entry under `key` in the MCP config at `path`, if it has one.
fn read_entry_at(format: ConfigFormat, path: &Path, key: &str) -> Result<Option<Entry>, String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(trf!("Couldn’t read config: {error}", error = err)),
    };
    match format {
        ConfigFormat::McpServersJson => read_json_command(key, &raw),
        ConfigFormat::OpenCodeJson => read_opencode_command(key, &raw),
        ConfigFormat::CodexToml => Ok(read_toml_command(key, &raw)),
        ConfigFormat::VsCodeJson => read_vscode_command(key, &raw),
    }
}

/// Whether `found` is this Flumen's own bridge: this `flumen.exe --mcp`,
/// with nothing after it but `--app <key>`, `--connection <code>`, or the
/// `--project <tag>` that Connect wrote before M31.
fn is_own_entry(found: &Entry, command: &McpCommand) -> bool {
    if !same_command_path(&found.command, &command.exe.to_string_lossy()) {
        return false;
    }
    let Some(rest) = found.args.strip_prefix(command.args.as_slice()) else {
        return false;
    };
    rest.chunks(2)
        .all(|pair| matches!(pair, [flag, _] if flag == "--app" || flag == "--project" || flag == "--connection"))
}

/// Whether `kind`'s MCP configs hold this Flumen's own entry: at least one
/// does, and none holds another `flumen` entry or can't be read.
fn holds_own_entry(kind: ClientKind, files: &AppFiles, command: &McpCommand) -> bool {
    let mut any = false;
    for path in &files.mcp_configs {
        match read_entry(kind.format(), path) {
            Ok(None) => {}
            Ok(Some(found)) if is_own_entry(&found, command) => any = true,
            _ => return false,
        }
    }
    any
}

/// Takes the apps set up by MCP before M31 as connected by MCP, in
/// `settings` only: no app file is written or removed. An app is taken
/// when its MCP configs hold this Flumen's own entry and `connected` doesn't
/// name it, and only under the home folder Connect set apps up in (or when
/// it set none up yet). Its way in becomes MCP, and `adopted` keeps Connect
/// off its files until the user switches, updates, or disconnects it.
/// Returns whether `settings` changed.
pub fn adopt_old_connections(
    dirs: &EnvDirs,
    command: &McpCommand,
    settings: &mut McpSettings,
) -> bool {
    let Some(home) = dirs.home() else {
        return false;
    };
    let unset = settings.connected.is_empty() && settings.connected_home.is_none();
    if !unset && !super::publish::home_matches(settings, Some(home)) {
        return false;
    }
    let mut changed = false;
    for kind in ClientKind::ALL {
        if !kind.ways().contains(&WayIn::Mcp) || settings.connected.contains_key(kind.key()) {
            continue;
        }
        let Some((surfaces, files)) = probe_client(kind, dirs) else {
            continue;
        };
        if surfaces.is_empty() {
            continue;
        }
        // What a Focus before the rename wrote runs a `focus.exe` or a
        // `focus-mcp.exe` the upgrade took away, so the app has lost Flumen:
        // it is connected by MCP and not adopted, so the first publish
        // takes the old entry out and writes Flumen's, with no Update.
        let legacy = has_legacy_entry_in(kind, &files);
        if !legacy && !holds_own_entry(kind, &files, command) {
            continue;
        }
        settings.connected.insert(kind.key().to_owned(), WayIn::Mcp);
        if !legacy {
            settings.adopted.insert(kind.key().to_owned());
        }
        if kind.default_way() != WayIn::Mcp {
            settings
                .connections
                .entry(kind.key().to_owned())
                .or_default()
                .way = Some(WayIn::Mcp);
        }
        changed = true;
    }
    if changed && settings.connected_home.is_none() {
        settings.connected_home = Some(home.to_string_lossy().into_owned());
    }
    changed
}

fn inspect_status(format: ConfigFormat, path: &Path, expected: &Entry) -> ClientStatus {
    match read_entry(format, path) {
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
// VS Code JSON (`servers.flumen = { type: "stdio", command, args }`)
// ---------------------------------------------------------------------------

fn read_vscode_command(key: &str, raw: &str) -> Result<Option<Entry>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let val: Value = serde_json::from_str(clean)
        .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?;
    let obj = val
        .as_object()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let Some(servers_val) = obj.get("servers") else {
        return Ok(None);
    };
    let servers = servers_val
        .as_object()
        .ok_or_else(|| tr("\"servers\" must be a JSON object").to_owned())?;
    let Some(server) = servers.get(key) else {
        return Ok(None);
    };
    let command = server
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Ok(Some(Entry {
        command,
        args: string_list(server.get("args")),
    }))
}

fn merge_vscode_str(raw: &str, entry: &Entry) -> Result<String, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    let mut root = if clean.is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str::<Value>(clean)
            .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let servers = obj
        .entry("servers".to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| tr("\"servers\" must be a JSON object").to_owned())?;
    match servers.get_mut(SERVER_KEY).and_then(Value::as_object_mut) {
        Some(existing) => {
            existing.insert("type".to_owned(), json!("stdio"));
            existing.insert("command".to_owned(), json!(entry.command));
            existing.insert("args".to_owned(), json!(entry.args));
        }
        None => {
            servers.insert(
                SERVER_KEY.to_owned(),
                json!({ "type": "stdio", "command": entry.command, "args": entry.args }),
            );
        }
    }
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize JSON config: {error}", error = e))?;
    out.push('\n');
    Ok(out)
}

fn remove_vscode_str(key: &str, raw: &str) -> Result<Option<String>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let mut root: Value = serde_json::from_str(clean)
        .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let Some(servers_val) = obj.get_mut("servers") else {
        return Ok(None);
    };
    let servers = servers_val
        .as_object_mut()
        .ok_or_else(|| tr("\"servers\" must be a JSON object").to_owned())?;
    if servers.remove(key).is_none() {
        return Ok(None);
    }
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize JSON config: {error}", error = e))?;
    out.push('\n');
    Ok(Some(out))
}

fn merge_vscode_file(path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = read_config(path)?.unwrap_or_default();
    if holds_entry(read_vscode_command(SERVER_KEY, &raw), entry) {
        return Ok(());
    }
    let updated = merge_vscode_str(&raw, entry)?;
    write_config_atomic(path, updated.as_bytes())
}

fn remove_vscode_file(path: &Path, key: &str) -> Result<(), String> {
    let Some(raw) = read_config(path)? else {
        return Ok(());
    };
    let Some(updated) = remove_vscode_str(key, &raw)? else {
        return Ok(());
    };
    write_config_atomic(path, updated.as_bytes())
}

/// Whether a config already holds exactly Flumen's entry, so writing it
/// again would change nothing. An app may write its own config at any
/// moment; Flumen writes it only when it must.
fn holds_entry(found: Result<Option<Entry>, String>, entry: &Entry) -> bool {
    matches!(found, Ok(Some(found)) if same_command_path(&found.command, &entry.command) && found.args == entry.args)
}

/// A config's text, or `None` when there is no file.
fn read_config(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(trf!(
            "Couldn’t read {file}: {error}",
            file = file_label(path),
            error = err
        )),
    }
}

// ---------------------------------------------------------------------------
// JSON config (`mcpServers.flumen`)
// ---------------------------------------------------------------------------

fn read_json_command(key: &str, raw: &str) -> Result<Option<Entry>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let val: Value = serde_json::from_str(clean)
        .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?;
    let obj = val
        .as_object()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let Some(servers_val) = obj.get("mcpServers") else {
        return Ok(None);
    };
    let servers = servers_val
        .as_object()
        .ok_or_else(|| tr("\"mcpServers\" must be a JSON object").to_owned())?;
    let Some(server) = servers.get(key) else {
        return Ok(None);
    };
    let command = server
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let args = string_list(server.get("args"));
    Ok(Some(Entry { command, args }))
}

fn merge_json_str(raw: &str, entry: &Entry) -> Result<String, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    let mut root = if clean.is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str::<Value>(clean)
            .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let servers = obj
        .entry("mcpServers".to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| tr("\"mcpServers\" must be a JSON object").to_owned())?;

    if let Some(existing) = servers.get_mut(SERVER_KEY).and_then(Value::as_object_mut) {
        existing.insert("command".to_owned(), json!(entry.command));
        existing.insert("args".to_owned(), json!(entry.args));
    } else {
        servers.insert(
            SERVER_KEY.to_owned(),
            json!({ "command": entry.command, "args": entry.args }),
        );
    }

    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize JSON config: {error}", error = e))?;
    out.push('\n');
    Ok(out)
}

fn remove_json_str(key: &str, raw: &str) -> Result<Option<String>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let mut root: Value = serde_json::from_str(clean)
        .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let Some(servers_val) = obj.get_mut("mcpServers") else {
        return Ok(None);
    };
    let servers = servers_val
        .as_object_mut()
        .ok_or_else(|| tr("\"mcpServers\" must be a JSON object").to_owned())?;
    if servers.remove(key).is_none() {
        return Ok(None);
    }
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize JSON config: {error}", error = e))?;
    out.push('\n');
    Ok(Some(out))
}

fn merge_json_file(path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(trf!(
                "Couldn’t read {file}: {error}",
                file = file_label(path),
                error = err
            ));
        }
    };
    if holds_entry(read_json_command(SERVER_KEY, &raw), entry) {
        return Ok(());
    }
    let updated = merge_json_str(&raw, entry)?;
    write_config_atomic(path, updated.as_bytes())
}

fn remove_json_file(path: &Path, key: &str) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(trf!(
                "Couldn’t read {file}: {error}",
                file = file_label(path),
                error = err
            ));
        }
    };
    let Some(updated) = remove_json_str(key, &raw)? else {
        return Ok(());
    };
    write_config_atomic(path, updated.as_bytes())
}

// ---------------------------------------------------------------------------
// OpenCode JSON (`mcp.flumen = { type: "local", command: ["..."], enabled: true }`)
// ---------------------------------------------------------------------------

fn read_opencode_command(key: &str, raw: &str) -> Result<Option<Entry>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let val: Value = serde_json::from_str(clean)
        .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?;
    let obj = val
        .as_object()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let Some(mcp_val) = obj.get("mcp") else {
        return Ok(None);
    };
    let mcp = mcp_val
        .as_object()
        .ok_or_else(|| tr("\"mcp\" must be a JSON object").to_owned())?;
    let Some(server) = mcp.get(key) else {
        return Ok(None);
    };
    if server.get("enabled").and_then(Value::as_bool) == Some(false) {
        // Surface as outdated/needs-update so clicking Update re-enables it.
        return Ok(Some(Entry {
            command: String::new(),
            args: Vec::new(),
        }));
    }
    let mut parts = string_list(server.get("command")).into_iter();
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
        serde_json::from_str::<Value>(clean)
            .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let mcp = obj
        .entry("mcp".to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| tr("\"mcp\" must be a JSON object").to_owned())?;

    let mut parts = vec![entry.command.clone()];
    parts.extend(entry.args.iter().cloned());
    if let Some(existing) = mcp.get_mut(SERVER_KEY).and_then(Value::as_object_mut) {
        existing.insert("type".to_owned(), json!("local"));
        existing.insert("command".to_owned(), json!(parts));
        existing.insert("enabled".to_owned(), json!(true));
    } else {
        mcp.insert(
            SERVER_KEY.to_owned(),
            json!({
                "type": "local",
                "command": parts,
                "enabled": true
            }),
        );
    }

    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize JSON config: {error}", error = e))?;
    out.push('\n');
    Ok(out)
}

fn remove_opencode_str(key: &str, raw: &str) -> Result<Option<String>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let mut root: Value = serde_json::from_str(clean)
        .map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| tr("Config root must be a JSON object").to_owned())?;
    let Some(mcp_val) = obj.get_mut("mcp") else {
        return Ok(None);
    };
    let mcp = mcp_val
        .as_object_mut()
        .ok_or_else(|| tr("\"mcp\" must be a JSON object").to_owned())?;
    if mcp.remove(key).is_none() {
        return Ok(None);
    }
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize JSON config: {error}", error = e))?;
    out.push('\n');
    Ok(Some(out))
}

fn merge_opencode_file(path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(trf!(
                "Couldn’t read {file}: {error}",
                file = file_label(path),
                error = err
            ));
        }
    };
    if holds_entry(read_opencode_command(SERVER_KEY, &raw), entry) {
        return Ok(());
    }
    let updated = merge_opencode_str(&raw, entry)?;
    write_config_atomic(path, updated.as_bytes())
}

fn remove_opencode_file(path: &Path, key: &str) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(trf!(
                "Couldn’t read {file}: {error}",
                file = file_label(path),
                error = err
            ));
        }
    };
    let Some(updated) = remove_opencode_str(key, &raw)? else {
        return Ok(());
    };
    write_config_atomic(path, updated.as_bytes())
}

// ---------------------------------------------------------------------------
// TOML config (Codex `~/.codex/config.toml` -> `[mcp_servers.flumen]`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TomlSection {
    Other,
    Main,
    Sub,
}

fn classify_toml_header(key: &str, line: &str) -> Option<TomlSection> {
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
    if parts.len() == 2 && parts[0] == "mcp_servers" && parts[1] == key {
        Some(TomlSection::Main)
    } else if parts.len() > 2 && parts[0] == "mcp_servers" && parts[1] == key {
        Some(TomlSection::Sub)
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

/// `args = ["--mcp", ...]` on one line, as Flumen writes it.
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

fn read_toml_command(key: &str, raw: &str) -> Option<Entry> {
    let clean = raw.trim_start_matches('\u{feff}');
    let mut section = TomlSection::Other;
    let mut command = None;
    let mut args = Vec::new();
    for line in clean.lines() {
        if let Some(next) = classify_toml_header(key, line) {
            section = next;
            continue;
        }
        if section != TomlSection::Main {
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

fn merge_toml_str(raw: &str, entry: &Entry) -> Result<String, String> {
    let clean = raw.trim_start_matches('\u{feff}');
    let nl = if clean.contains("\r\n") { "\r\n" } else { "\n" };
    let cmd_line = format!("command = \"{}\"", escape_toml_basic_string(&entry.command));
    let args_line = toml_args_line(&entry.args);

    let lines: Vec<&str> = clean.lines().collect();
    let mut section = TomlSection::Other;
    let mut own_header_idx: Option<usize> = None;
    let mut own_cmd_idx: Option<usize> = None;
    let mut own_args_idx: Option<usize> = None;

    for (idx, line) in lines.iter().enumerate() {
        if let Some(next) = classify_toml_header(SERVER_KEY, line) {
            section = next;
            if next == TomlSection::Main && own_header_idx.is_none() {
                own_header_idx = Some(idx);
            }
            continue;
        }
        if section != TomlSection::Main {
            continue;
        }
        if own_cmd_idx.is_none() && parse_toml_command_assignment(line).is_some() {
            own_cmd_idx = Some(idx);
        } else if own_args_idx.is_none() && toml_assignment(line, "args").is_some() {
            own_args_idx = Some(idx);
        }
    }

    // Flumen rewrites `command` and `args` one line each. A value that goes
    // on over more lines would be left half there, so it is refused.
    let one_line =
        |idx: Option<usize>, parse: &dyn Fn(&str) -> bool| idx.is_none_or(|idx| parse(lines[idx]));
    if !one_line(own_args_idx, &|line| {
        parse_toml_args_assignment(line).is_some()
    }) || !one_line(own_cmd_idx, &|line| {
        parse_toml_command_assignment(line).is_some()
    }) {
        return Err(tr("Flumen’s entry in config.toml spans several lines, so Flumen left the file alone. Put its command and args on one line each, or remove [mcp_servers.flumen].").to_owned());
    }
    let mut out_lines: Vec<String> = lines.into_iter().map(str::to_owned).collect();
    if let Some(cmd_idx) = own_cmd_idx {
        out_lines[cmd_idx] = cmd_line;
        match own_args_idx {
            Some(args_idx) => out_lines[args_idx] = args_line,
            None => out_lines.insert(cmd_idx + 1, args_line),
        }
    } else if let Some(hdr_idx) = own_header_idx {
        if let Some(args_idx) = own_args_idx {
            out_lines.remove(args_idx);
        }
        out_lines.insert(hdr_idx + 1, args_line);
        out_lines.insert(hdr_idx + 1, cmd_line);
    } else {
        // Append a fresh `[mcp_servers.flumen]` table cleanly at EOF.
        while out_lines.last().is_some_and(|l| l.trim().is_empty()) {
            out_lines.pop();
        }
        if !out_lines.is_empty() {
            out_lines.push(String::new());
        }
        out_lines.push(format!("[mcp_servers.{SERVER_KEY}]"));
        out_lines.push(cmd_line);
        out_lines.push(args_line);
    }

    let mut out = out_lines.join(nl);
    out.push_str(nl);
    Ok(out)
}

fn remove_toml_str(key: &str, raw: &str) -> Option<String> {
    let clean = raw.trim_start_matches('\u{feff}');
    let nl = if clean.contains("\r\n") { "\r\n" } else { "\n" };
    let mut section = TomlSection::Other;
    let mut kept: Vec<&str> = Vec::new();
    // The lines of Flumen's table since its last key: comments and blanks
    // there may be the user's, above the table that follows.
    let mut tail: Vec<&str> = Vec::new();
    let mut removed_any = false;

    for line in clean.lines() {
        if let Some(next) = classify_toml_header(key, line) {
            let leaving = matches!(section, TomlSection::Main | TomlSection::Sub);
            section = next;
            if matches!(section, TomlSection::Main | TomlSection::Sub) {
                removed_any = true;
                tail.clear();
                // Trim one preceding blank separator line if we just left one.
                if kept.last().is_some_and(|l| l.trim().is_empty()) {
                    kept.pop();
                }
                continue;
            }
            if leaving {
                keep_comments(&mut kept, &mut tail);
            }
        }
        if matches!(section, TomlSection::Main | TomlSection::Sub) {
            removed_any = true;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                tail.push(line);
            } else {
                tail.clear();
            }
            continue;
        }
        kept.push(line);
    }
    keep_comments(&mut kept, &mut tail);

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

/// The comment lines at the end of Flumen's removed table, kept: Flumen
/// writes no comments, so they are the user's, written above the table
/// that follows (or at the end of the file). A blank line keeps them
/// apart from what is kept above.
fn keep_comments<'a>(kept: &mut Vec<&'a str>, tail: &mut Vec<&'a str>) {
    let Some(first) = tail.iter().position(|l| l.trim().starts_with('#')) else {
        tail.clear();
        return;
    };
    if kept.last().is_some_and(|l| !l.trim().is_empty()) {
        kept.push("");
    }
    kept.extend(tail.drain(first..));
    tail.clear();
}

fn merge_toml_file(path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(trf!(
                "Couldn’t read {file}: {error}",
                file = file_label(path),
                error = err
            ));
        }
    };
    if holds_entry(Ok(read_toml_command(SERVER_KEY, &raw)), entry) {
        return Ok(());
    }
    let updated = merge_toml_str(&raw, entry)?;
    write_config_atomic(path, updated.as_bytes())
}

fn remove_toml_file(path: &Path, key: &str) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(trf!(
                "Couldn’t read {file}: {error}",
                file = file_label(path),
                error = err
            ));
        }
    };
    let Some(updated) = remove_toml_str(key, &raw) else {
        return Ok(());
    };
    write_config_atomic(path, updated.as_bytes())
}

// ---------------------------------------------------------------------------
// The command way's connection code (`settings.json` -> `env.FLUMEN_CONNECTION`)
// ---------------------------------------------------------------------------

/// Whether the settings file at `path` gives the app's commands `code`.
/// A link to a network path is never opened.
pub fn env_holds_code(path: &Path, code: &str) -> bool {
    let Ok(Some(raw)) = read_through_link(path) else {
        return false;
    };
    serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}'))
        .ok()
        .and_then(|root| {
            root.get("env")?
                .get(super::settings::CODE_ENV)?
                .as_str()
                .map(|found| found == code)
        })
        .unwrap_or(false)
}

/// The variable beside Flumen's that says what Flumen added to make room
/// for it: `file` (the settings file, which wasn't there), `empty` (all
/// of a file that was there but empty), or `env` (its `env`), so taking
/// the code out again leaves the file exactly as the user had it. A file
/// whose `env` the user had holds none.
const MADE_ENV: &str = "FLUMEN_CONNECTION_MADE";

/// `raw` (the file's text; `existed`: the file was there) with Flumen's
/// variable in its `env`.
fn merge_env_str(raw: &str, code: &str, existed: bool) -> Result<String, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    let mut made = None;
    let mut root = if clean.is_empty() {
        made = Some(match existed {
            true => "empty",
            false => "file",
        });
        Value::Object(Map::new())
    } else {
        serde_json::from_str::<Value>(clean)
            .map_err(|e| trf!("Invalid JSON in settings ({error})", error = e))?
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| tr("Settings root must be a JSON object").to_owned())?;
    if made.is_none() && !obj.contains_key("env") {
        made = Some("env");
    }
    let env = obj
        .entry("env".to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| tr("\"env\" must be a JSON object").to_owned())?;
    // A new code for an app already set up keeps what the first one said.
    if !env.contains_key(super::settings::CODE_ENV)
        && let Some(made) = made
    {
        env.insert(MADE_ENV.to_owned(), json!(made));
    }
    env.insert(super::settings::CODE_ENV.to_owned(), json!(code));
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize settings: {error}", error = e))?;
    out.push('\n');
    Ok(out)
}

/// `raw` without Flumen's variable, and without the `env`, or the whole
/// file, when Flumen added it and nothing else is in it now (a file that
/// was there but empty is empty again); `None` when it holds none of
/// Flumen's. The `bool` says the file goes.
fn remove_env_str(raw: &str) -> Result<Option<(String, bool)>, String> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return Ok(None);
    }
    let mut root: Value = serde_json::from_str(clean)
        .map_err(|e| trf!("Invalid JSON in settings ({error})", error = e))?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(None);
    };
    let Some(env) = obj.get_mut("env").and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    let made = env
        .remove(MADE_ENV)
        .and_then(|made| made.as_str().map(str::to_owned));
    if env.remove(super::settings::CODE_ENV).is_none() && made.is_none() {
        return Ok(None);
    }
    if made.is_some() && env.is_empty() {
        obj.remove("env");
    }
    let all_made = matches!(made.as_deref(), Some("file" | "empty")) && obj.is_empty();
    if all_made && made.as_deref() == Some("empty") {
        return Ok(Some((String::new(), false)));
    }
    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| trf!("Failed to serialize settings: {error}", error = e))?;
    out.push('\n');
    Ok(Some((out, all_made)))
}

/// Gives the app's commands `code` in the settings file at `path`, leaving
/// everything else in it as it was.
pub fn write_code_env(path: &Path, code: &str) -> Result<(), String> {
    let raw = read_through_link(path)?;
    let existed = raw.is_some();
    let raw = raw.unwrap_or_default();
    if env_holds_code(path, code) {
        return Ok(());
    }
    let updated =
        merge_env_str(&raw, code, existed).map_err(|e| format!("{}: {e}", file_label(path)))?;
    write_config_atomic(path, updated.as_bytes())
}

/// Takes Flumen's variable out of the settings file at `path`, and what
/// Flumen added with it: the file is as it was before Flumen wrote it,
/// gone if Flumen made it.
pub fn remove_code_env(path: &Path) -> Result<(), String> {
    let Some(raw) = read_through_link(path)? else {
        return Ok(());
    };
    let Some((updated, goes)) =
        remove_env_str(&raw).map_err(|e| format!("{}: {e}", file_label(path)))?
    else {
        return Ok(());
    };
    if goes {
        let target = through_link(path)?;
        return std::fs::remove_file(&target).map_err(|e| {
            trf!(
                "Couldn’t remove {file}: {error}",
                file = file_label(path),
                error = e
            )
        });
    }
    write_config_atomic(path, updated.as_bytes())
}

/// Where a write of `path` lands: the file a symbolic link there names,
/// followed a few links deep, so a config a dotfiles folder links in stays
/// a link. A link to a network path is refused, so Windows never signs in
/// to another computer for it. (PR #118's
/// `flumen_store::write_atomic_through_link` does this in the store.)
fn through_link(path: &Path) -> Result<PathBuf, String> {
    let mut at = path.to_path_buf();
    for _ in 0..8 {
        let is_link = std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink());
        if !is_link {
            break;
        }
        let target = std::fs::read_link(&at).map_err(|e| {
            trf!(
                "Couldn’t follow the link {file}: {error}",
                file = file_label(path),
                error = e
            )
        })?;
        at = match target.is_absolute() {
            true => target,
            false => at.parent().map_or(target.clone(), |dir| dir.join(&target)),
        };
        let text = at.to_string_lossy();
        if text.starts_with(r"\\") && !text.starts_with(r"\\?\") || text.starts_with(r"\\?\UNC") {
            return Err(trf!(
                "{file} is a link to a network path, so Flumen left it alone",
                file = file_label(path)
            ));
        }
    }
    Ok(at)
}

/// `read_config` of the file a link at `path` names, refused before
/// anything opens it when that is a network path.
fn read_through_link(path: &Path) -> Result<Option<String>, String> {
    read_config(&through_link(path)?)
}

fn write_config_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let target = through_link(path)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            trf!(
                "Couldn’t create {folder}: {error}",
                folder = parent.display(),
                error = e
            )
        })?;
    }
    flumen_store::write_atomic_through_link(&target, bytes).map_err(|e| {
        trf!(
            "Couldn’t save {file}: {error}",
            file = file_label(path),
            error = e
        )
    })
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

    fn flumen_cmd(exe: &str) -> McpCommand {
        McpCommand {
            exe: PathBuf::from(exe),
            args: vec!["--mcp".to_owned()],
        }
    }

    fn entry(exe: &str) -> Entry {
        Entry {
            command: exe.to_owned(),
            args: vec!["--mcp".to_owned()],
        }
    }

    #[test]
    fn json_merge_preserves_existing_keys_and_servers() {
        let existing = r#"{
  "theme": "dark",
  "mcpServers": {
    "other": { "command": "npx", "args": ["-y", "something"] }
  }
}"#;
        let exe = r"C:\Users\alice\AppData\Local\Programs\Flumen\flumen.exe";
        let merged = merge_json_str(existing, &entry(exe)).unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["theme"], "dark");
        assert_eq!(val["mcpServers"]["other"]["command"], "npx");
        assert_eq!(val["mcpServers"]["flumen"]["command"], exe);
        assert_eq!(val["mcpServers"]["flumen"]["args"], json!(["--mcp"]));
        assert_eq!(
            read_json_command(SERVER_KEY, &merged).unwrap(),
            Some(entry(exe))
        );

        // Disconnecting removes only `flumen` and keeps everything else intact.
        let removed = remove_json_str(SERVER_KEY, &merged).unwrap().unwrap();
        let val2: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(val2["theme"], "dark");
        assert_eq!(val2["mcpServers"]["other"]["command"], "npx");
        assert!(val2["mcpServers"].get("flumen").is_none());
    }

    #[test]
    fn json_merge_refuses_corrupt_json_without_overwriting() {
        let broken = "{ not valid json";
        assert!(merge_json_str(broken, &entry("flumen.exe")).is_err());
        assert!(read_json_command(SERVER_KEY, broken).is_err());
    }

    #[test]
    fn toml_merge_updates_and_removes_while_preserving_comments_and_other_servers() {
        let existing = "# User Codex config\nmodel = \"gpt-5\"\n\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n";
        let exe = r"C:\Users\alice\AppData\Local\Programs\Flumen\flumen.exe";
        let merged = merge_toml_str(existing, &entry(exe)).unwrap();
        assert!(merged.contains("# User Codex config"));
        assert!(merged.contains("[mcp_servers.github]"));
        assert!(merged.contains("args = [\"--mcp\"]"));
        assert_eq!(read_toml_command(SERVER_KEY, &merged), Some(entry(exe)));

        // Updating an existing `[mcp_servers.flumen]` replaces `command` and
        // `args` and preserves extra keys.
        let with_extra = format!("{merged}startup_timeout_sec = 20\n");
        let new_exe = r"D:\Flumen\flumen.exe";
        let updated = merge_toml_str(&with_extra, &entry(new_exe)).unwrap();
        assert_eq!(
            read_toml_command(SERVER_KEY, &updated),
            Some(entry(new_exe))
        );
        assert_eq!(updated.matches("args = ").count(), 1);
        assert!(updated.contains("startup_timeout_sec = 20"));

        // Removing strips `[mcp_servers.flumen]` cleanly and leaves `[mcp_servers.github]`.
        let removed = remove_toml_str(SERVER_KEY, &updated).unwrap();
        assert_eq!(read_toml_command(SERVER_KEY, &removed), None);
        assert!(removed.contains("# User Codex config"));
        assert!(removed.contains("[mcp_servers.github]"));
        assert!(!removed.contains("startup_timeout_sec = 20"));
    }

    #[test]
    fn a_comment_above_the_table_after_flumens_stays() {
        let raw = "model = \"gpt-5\"\n\n[mcp_servers.flumen]\ncommand = \"C:\\\\F\\\\flumen.exe\"\nargs = [\"--mcp\"]\n\n# My GitHub server, keep it\n# second line\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n# the end\n";
        let removed = remove_toml_str(SERVER_KEY, raw).unwrap();
        assert_eq!(
            removed,
            "model = \"gpt-5\"\n\n# My GitHub server, keep it\n# second line\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n# the end\n"
        );
        // At the end of the file, a comment after Flumen's keys stays too.
        let last = "[mcp_servers.flumen]\ncommand = \"x\"\n# mine\n";
        assert_eq!(remove_toml_str(SERVER_KEY, last).unwrap(), "# mine\n");
        // A key between a comment and the next table takes the comment.
        let inner = "[mcp_servers.flumen]\n# about command\ncommand = \"x\"\n[a]\nb = 1\n";
        assert_eq!(remove_toml_str(SERVER_KEY, inner).unwrap(), "[a]\nb = 1\n");
    }

    #[test]
    fn the_connection_code_goes_into_the_settings_env_and_out_again() {
        let dir = temp_root("code-env");
        let path = dir.join("settings.json");
        let code = "a".repeat(64);
        // A new file holds only Flumen's variable, and goes on removal.
        write_code_env(&path, &code).unwrap();
        assert!(env_holds_code(&path, &code));
        assert!(!env_holds_code(&path, &"b".repeat(64)));
        remove_code_env(&path).unwrap();
        assert!(!path.exists());
        // A file that was there but empty is empty again, not gone.
        std::fs::write(&path, "").unwrap();
        write_code_env(&path, &code).unwrap();
        assert!(env_holds_code(&path, &code));
        remove_code_env(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        // A file that held nothing, or an empty `env`, is left as it was.
        for before in ["{}", "{\"env\": {}}", "{\"model\": \"opus\"}"] {
            std::fs::write(&path, before).unwrap();
            write_code_env(&path, &code).unwrap();
            assert!(env_holds_code(&path, &code));
            // A second code (Update) keeps what the first said.
            write_code_env(&path, &"c".repeat(64)).unwrap();
            remove_code_env(&path).unwrap();
            let back: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(
                back,
                serde_json::from_str::<Value>(before).unwrap(),
                "{before}"
            );
        }
        // The user's own settings and variables stay, in their order.
        let mine = "{\n  \"permissions\": {\"allow\": [\"Bash(flumen:*)\"]},\n  \"env\": {\"MY_VAR\": \"1\"},\n  \"model\": \"opus\"\n}\n";
        std::fs::write(&path, mine).unwrap();
        write_code_env(&path, &code).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.find("permissions").unwrap() < written.find("model").unwrap());
        assert!(written.contains("MY_VAR") && env_holds_code(&path, &code));
        remove_code_env(&path).unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(mine).unwrap());
        // Broken JSON is refused and left as it is.
        std::fs::write(&path, "{ nope").unwrap();
        assert!(write_code_env(&path, &code).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ nope");
        // A settings file that is a link (a dotfiles folder) stays one, and
        // the file it names takes the code.
        let real = dir.join("dotfiles-settings.json");
        std::fs::write(&real, "{}").unwrap();
        let link = dir.join("linked.json");
        if std::os::windows::fs::symlink_file(&real, &link).is_ok() {
            write_code_env(&link, &code).unwrap();
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert!(env_holds_code(&real, &code));
            remove_code_env(&link).unwrap();
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(std::fs::read_to_string(&real).unwrap().trim(), "{}");
            // A link to a network path is refused before anything reads it,
            // so Windows never signs in to another computer.
            let far = dir.join("far.json");
            std::os::windows::fs::symlink_file(r"\\flumen-test-host.invalid\share\s.json", &far)
                .unwrap();
            let refused = write_code_env(&far, &code).unwrap_err();
            assert!(refused.contains("network path"), "{refused}");
            assert!(remove_code_env(&far).unwrap_err().contains("network path"));
            assert!(!env_holds_code(&far, &code));
        } else {
            // Windows makes links only with Developer Mode or as admin.
            eprintln!("skipped the link case: this account can't make symbolic links");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_bridge_entry_needs_an_update() {
        let old = "[mcp_servers.flumen]\ncommand = \"C:\\\\Flumen\\\\flumen-mcp.exe\"\n";
        let found = read_toml_command(SERVER_KEY, old).unwrap();
        assert!(found.args.is_empty(), "the old bridge took no arguments");
        let updated = merge_toml_str(old, &entry(r"C:\Flumen\flumen.exe")).unwrap();
        assert_eq!(
            read_toml_command(SERVER_KEY, &updated),
            Some(entry(r"C:\Flumen\flumen.exe"))
        );
    }

    #[test]
    fn only_the_focus_entry_an_older_focus_wrote_is_legacy() {
        for (command, ours) in [
            (r"C:\Users\me\AppData\Local\Programs\Focus\focus.exe", true),
            (r"C:/Focus/FOCUS.EXE", true),
            (r"C:\Focus\focus-mcp.exe", true),
            (r"C:\Tools\focus-timer.exe", false),
            ("npx", false),
        ] {
            let found = Entry {
                command: command.to_owned(),
                args: vec!["--mcp".to_owned()],
            };
            assert_eq!(is_legacy_entry(&found), ours, "{command}");
        }
        // Each format reads and removes the old key apart from Flumen's.
        let toml = "[mcp_servers.focus]\ncommand = \"C:\\\\Focus\\\\focus.exe\"\nargs = [\"--mcp\"]\n\n[mcp_servers.flumen]\ncommand = \"C:\\\\Flumen\\\\flumen.exe\"\n";
        assert!(read_toml_command(LEGACY_SERVER_KEY, toml).is_some_and(|e| is_legacy_entry(&e)));
        let without = remove_toml_str(LEGACY_SERVER_KEY, toml).unwrap();
        assert!(!without.contains("mcp_servers.focus") && without.contains("[mcp_servers.flumen]"));
        let json =
            r#"{"mcpServers":{"focus":{"command":"focus.exe"},"flumen":{"command":"flumen.exe"}}}"#;
        let val: Value =
            serde_json::from_str(&remove_json_str(LEGACY_SERVER_KEY, json).unwrap().unwrap())
                .unwrap();
        assert!(
            val["mcpServers"].get("focus").is_none() && val["mcpServers"].get("flumen").is_some()
        );
        let open = r#"{"mcp":{"focus":{"type":"local","command":["focus.exe","--mcp"]}}}"#;
        assert!(
            read_opencode_command(LEGACY_SERVER_KEY, open)
                .unwrap()
                .is_some_and(|e| is_legacy_entry(&e))
        );
        let vscode = r#"{"servers":{"focus":{"type":"stdio","command":"focus.exe"}}}"#;
        assert!(
            remove_vscode_str(LEGACY_SERVER_KEY, vscode)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn path_comparison_handles_slashes_and_case() {
        let a = r"C:\Users\Tikka\AppData\Local\Programs\Flumen\flumen.exe";
        let b = "c:/users/tikka/appdata/local/programs/flumen/flumen.exe";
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
        let exe = r"C:\Users\alice\AppData\Local\Programs\Flumen\flumen.exe";
        let merged = merge_opencode_str(existing, &entry(exe)).unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["model"], "anthropic/claude-sonnet-4-5");
        assert_eq!(val["mcp"]["github"]["type"], "remote");
        assert_eq!(val["mcp"]["flumen"]["type"], "local");
        assert_eq!(val["mcp"]["flumen"]["command"], json!([exe, "--mcp"]));
        assert_eq!(val["mcp"]["flumen"]["enabled"], json!(true));
        assert_eq!(
            read_opencode_command(SERVER_KEY, &merged).unwrap(),
            Some(entry(exe))
        );

        let removed = remove_opencode_str(SERVER_KEY, &merged).unwrap().unwrap();
        let val2: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(val2["mcp"]["github"]["type"], "remote");
        assert!(val2["mcp"].get("flumen").is_none());
    }

    fn temp_root(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("flumen-mcp-{name}-{nanos}"))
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
    fn a_flumen_entry_over_several_lines_is_refused_and_a_right_one_is_not_rewritten() {
        let multi = "[mcp_servers.flumen]\ncommand = \"C:\\\\F\\\\flumen.exe\"\nargs = [\n  \"--mcp\",\n]\n";
        assert!(merge_toml_str(multi, &entry(r"C:\F\flumen.exe")).is_err());
        let root = temp_root("unchanged");
        let path = root.join("config.toml");
        touch(&path, multi);
        assert!(merge_toml_file(&path, &entry(r"D:\F\flumen.exe")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), multi, "left alone");
        // A config that already holds Flumen's entry, in the app's own
        // layout, isn't written again.
        let json = root.join("mcp.json");
        let compact =
            r#"{"mcpServers":{"flumen":{"command":"C:\\F\\flumen.exe","args":["--mcp"]}},"x":1}"#;
        touch(&json, compact);
        merge_json_file(&json, &entry(r"C:\F\flumen.exe")).unwrap();
        assert_eq!(std::fs::read_to_string(&json).unwrap(), compact);
        merge_json_file(&json, &entry(r"D:\F\flumen.exe")).unwrap();
        assert_ne!(std::fs::read_to_string(&json).unwrap(), compact);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn vscode_merge_uses_servers_with_stdio_and_keeps_the_rest() {
        let existing =
            r#"{"inputs":[{"id":"x"}],"servers":{"github":{"type":"http","url":"https://x"}}}"#;
        let merged = merge_vscode_str(existing, &entry(r"C:\F\flumen.exe")).unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["inputs"][0]["id"], "x");
        assert_eq!(val["servers"]["github"]["type"], "http");
        assert_eq!(val["servers"]["flumen"]["type"], "stdio");
        assert_eq!(
            read_vscode_command(SERVER_KEY, &merged).unwrap(),
            Some(entry(r"C:\F\flumen.exe"))
        );
        let removed = remove_vscode_str(SERVER_KEY, &merged).unwrap().unwrap();
        let val: Value = serde_json::from_str(&removed).unwrap();
        assert!(val["servers"].get("flumen").is_none());
        assert_eq!(val["servers"]["github"]["type"], "http");
        assert!(merge_vscode_str("[1]", &entry("f")).is_err());
    }

    #[test]
    fn every_app_is_found_with_its_own_files() {
        let root = temp_root("detect");
        let home = root.join("home");
        let local = root.join("local");
        let bin = root.join("bin");
        touch(&home.join(".local").join("bin").join("claude.exe"), "");
        std::fs::create_dir_all(local.join("Packages").join("Claude_abc")).unwrap();
        touch(&bin.join("codex.cmd"), "");
        touch(
            &local
                .join("Programs")
                .join("antigravity")
                .join("Antigravity.exe"),
            "",
        );
        touch(&bin.join("gemini.cmd"), "");
        touch(&bin.join("opencode.cmd"), "");
        touch(&bin.join("pi.ps1"), "");
        std::fs::create_dir_all(
            home.join(".vscode")
                .join("extensions")
                .join("github.copilot-chat-1.0"),
        )
        .unwrap();
        // Cursor: only a folder left behind, so it doesn't show.
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        let command = flumen_cmd(&root.join("flumen.exe").to_string_lossy());
        let dirs = dirs_in(&root);
        let found = detect_clients_in(&dirs, &command, &McpSettings::default());
        let kinds: Vec<ClientKind> = found.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec![
                ClientKind::ClaudeCode,
                ClientKind::ClaudeDesktop,
                ClientKind::Codex,
                ClientKind::Antigravity,
                ClientKind::GeminiCli,
                ClientKind::OpenCode,
                ClientKind::Pi,
                ClientKind::Copilot,
            ]
        );
        let by = |kind| found.iter().find(|c| c.kind == kind).unwrap();
        assert_eq!(
            by(ClientKind::ClaudeCode).detail(),
            "CLI and Claude app’s Code tab"
        );
        assert_eq!(
            by(ClientKind::ClaudeCode).files.skills_dir,
            Some(home.join(".claude").join("skills"))
        );
        assert_eq!(by(ClientKind::ClaudeDesktop).way, WayIn::Mcp);
        assert_eq!(by(ClientKind::ClaudeDesktop).files.skills_dir, None);
        assert_eq!(by(ClientKind::Codex).way, WayIn::Command);
        assert_eq!(
            by(ClientKind::Codex).files.skills_dir,
            Some(home.join(".agents").join("skills"))
        );
        assert_eq!(
            by(ClientKind::GeminiCli).files.instructions,
            by(ClientKind::Antigravity).files.instructions,
            "both read ~/.gemini/GEMINI.md"
        );
        assert_eq!(
            by(ClientKind::Copilot).files.mcp_configs,
            vec![
                root.join("appdata")
                    .join("Code")
                    .join("User")
                    .join("mcp.json")
            ]
        );
        assert!(matches!(
            by(ClientKind::Copilot).files.instructions,
            Some(Instructions::OwnFile(_))
        ));
        assert!(
            by(ClientKind::ClaudeCode)
                .files_for(WayIn::Command)
                .contains(r"~\.claude\CLAUDE.md")
        );
        assert!(found.iter().all(|c| c.status == ClientStatus::NotConnected));

        // An MCP entry from before M31, without `--app`, asks for an update.
        touch(
            &home.join(".claude.json"),
            r#"{"mcpServers":{"flumen":{"command":"C:\\Flumen\\flumen.exe","args":["--mcp","--project","x"]}}}"#,
        );
        let found = detect_clients_in(&dirs, &command, &McpSettings::default());
        assert_eq!(found[0].status, ClientStatus::NeedsUpdate);
        touch(&home.join(".claude.json"), "{ broken");
        let found = detect_clients_in(&dirs, &command, &McpSettings::default());
        assert!(matches!(found[0].status, ClientStatus::ConfigError(_)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
