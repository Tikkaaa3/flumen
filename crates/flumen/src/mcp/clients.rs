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
use std::path::{MAIN_SEPARATOR, Path, PathBuf};

use serde_json::{Map, Value, json};

use super::McpCommand;
use super::json_text;
use super::settings::{McpSettings, WayIn};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac::surfaces;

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

    /// The way in an app gets unless Settings picks the other. On a Mac
    /// these three run commands in a sandbox from the start, which keeps the
    /// command from Flumen. What they start for MCP runs outside it.
    pub fn default_way(self) -> WayIn {
        match self {
            ClientKind::Codex | ClientKind::Cursor | ClientKind::Antigravity
                if cfg!(target_os = "macos") =>
            {
                WayIn::Mcp
            }
            _ => self.ways()[0],
        }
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
            (Surface::Cli, _) => tr("terminal app"),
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
    /// The settings file whose `env` the app gives the commands it runs
    /// (Claude Code's `settings.json`), where an older Flumen put a
    /// connection code: Connect takes it out again, and writes nothing
    /// there.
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
    /// runs another `flumen.exe` or carries no `--app` (as older ones do), a
    /// way in Settings no longer picks, or a file the user removed.
    NeedsUpdate,
    /// A config file can't be parsed safely; Flumen refuses to overwrite it.
    ConfigError(String),
}

/// `text` with a capital first letter, as a line starts in `lang`. Turkish
/// has its own capitals for i and ı; a script without capitals is
/// unchanged.
pub fn line_start(text: &str, lang: crate::i18n::Lang) -> String {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let rest = chars.as_str();
    match (lang, first) {
        (crate::i18n::Lang::Tr, 'i') => format!("İ{rest}"),
        (crate::i18n::Lang::Tr, 'ı') => format!("I{rest}"),
        _ => first.to_uppercase().chain(rest.chars()).collect(),
    }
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
    /// What was found, as "Terminal app, desktop app, and T3 Code".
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
        // The names are written as they read inside a sentence. English
        // always starts the list with a capital, as it follows a full stop
        // wherever a sentence takes it in. Other languages keep the
        // translator's case here, since several put it after a colon; the
        // row's line gives it its capital when the list starts the line
        // (`line_start`).
        if crate::i18n::current() != crate::i18n::Lang::En {
            return joined;
        }
        line_start(&joined, crate::i18n::Lang::En)
    }

    /// `path` with the home folder shortened to `~`.
    pub fn short(&self, path: &Path) -> String {
        match self.home.as_ref().and_then(|h| path.strip_prefix(h).ok()) {
            Some(rest) => format!("~{MAIN_SEPARATOR}{}", rest.display()),
            None => path.display().to_string(),
        }
    }

    /// The places Connect writes for `way`, home shortened to `~`.
    pub fn files_for(&self, way: WayIn) -> String {
        let mut shown: Vec<String> = Vec::new();
        if let Some(dir) = &self.files.skills_dir {
            shown.push(format!(
                "{}{MAIN_SEPARATOR}{}",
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
    /// `~/Library/Application Support` on a Mac.
    appdata: Option<PathBuf>,
    /// A Mac has none.
    local_appdata: Option<PathBuf>,
    path_dirs: Vec<PathBuf>,
    /// The AI apps macOS knows of: each one's id, and where it is.
    #[cfg(target_os = "macos")]
    apps: Vec<(&'static str, PathBuf)>,
}

impl EnvDirs {
    /// The user's home folder.
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    #[cfg(not(target_os = "macos"))]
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
            #[cfg(target_os = "macos")]
            apps: Vec::new(),
        }
    }

    /// Installs `kinds` as their own installers do, for a test.
    #[cfg(test)]
    #[cfg(not(target_os = "macos"))]
    pub fn with(self, kinds: &[ClientKind]) -> EnvDirs {
        for kind in kinds {
            let program = match kind {
                ClientKind::ClaudeCode => self.home_join(&[".local", "bin", "claude.exe"]),
                ClientKind::ClaudeDesktop => self.local_join(&["AnthropicClaude", "claude.exe"]),
                ClientKind::Codex => Some(self.path_dirs[0].join("codex.cmd")),
                ClientKind::GeminiCli => Some(self.path_dirs[0].join("gemini.cmd")),
                ClientKind::Antigravity => {
                    self.local_join(&["Programs", "antigravity", "Antigravity.exe"])
                }
                ClientKind::Windsurf => self.local_join(&["Programs", "Windsurf", "Windsurf.exe"]),
                _ => unreachable!("no test needs it"),
            }
            .unwrap();
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(program, "").unwrap();
        }
        self
    }

    /// Whether `name` runs from `PATH`, as an `.exe` or an npm-style
    /// `.cmd` or `.ps1` shim.
    #[cfg(not(target_os = "macos"))]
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

    #[cfg(not(target_os = "macos"))]
    fn is_file(path: Option<PathBuf>) -> bool {
        path.is_some_and(|p| p.is_file())
    }

    fn is_dir(path: Option<PathBuf>) -> bool {
        path.is_some_and(|p| p.is_dir())
    }

    /// Whether GitHub Copilot is in VS Code.
    fn has_copilot(&self) -> bool {
        self.has_extension_in(&[".vscode", ".vscode-insiders"], "github.copilot")
    }

    /// Whether Devin for Desktop is installed, as Windsurf is called now.
    #[cfg(not(target_os = "macos"))]
    fn has_devin_app(&self) -> bool {
        EnvDirs::is_file(self.local_join(&["Programs", "Devin", "Devin.exe"]))
    }

    #[cfg(not(target_os = "macos"))]
    fn has_t3_app(&self) -> bool {
        EnvDirs::is_dir(self.local_join(&["Programs", "t3code"]))
    }

    /// Whether T3 Code is installed and runs `provider`: its settings don't
    /// turn that provider off.
    fn t3_runs(&self, provider: &str) -> bool {
        let installed = self.has_t3_app() || self.on_path("t3code") || self.on_path("t3");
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

/// Whether the Claude desktop app is installed.
#[cfg(not(target_os = "macos"))]
fn claude_desktop_installed(dirs: &EnvDirs) -> bool {
    !EnvDirs::dirs_starting(dirs.local_join(&["Packages"]), "Claude_").is_empty()
        || EnvDirs::is_dir(dirs.local_join(&["AnthropicClaude"]))
        || !EnvDirs::dirs_starting(dirs.local_join(&["Claude-Data"]), "claude_").is_empty()
}

/// The config file the Claude desktop app's Chat tab reads: the first that
/// exists of the current Store app's, an older Store app's, and the
/// classic installer's; else where the installed app would keep it. A Mac
/// has only the last one's place.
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
        let Some(files) = files_of(kind, dirs) else {
            continue;
        };
        let mut surfaces = surfaces(kind, dirs);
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
    let mcp = inspect_statuses(kind.format(), &files.mcp_configs, &entry_of(command, kind));
    if let ClientStatus::ConfigError(err) = mcp {
        return ClientStatus::ConfigError(err);
    }
    let has_mcp_entry = matches!(mcp, ClientStatus::Connected | ClientStatus::NeedsUpdate);
    // What an installed Focus wrote before the rename: an update takes it
    // out and sets the app up as Flumen.
    let legacy = super::publish::has_legacy(kind, files);
    let Some(way) = connected else {
        // Flumen is in its MCP config, but Connect hasn't set the app up
        // the current way: an update gives it its way in.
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
        }
    };
    match ok {
        true => ClientStatus::Connected,
        false => ClientStatus::NeedsUpdate,
    }
}

/// The programs of `kind` installed here, apart from T3 Code, in the order
/// its description names them.
#[cfg(not(target_os = "macos"))]
fn surfaces(kind: ClientKind, dirs: &EnvDirs) -> Vec<Surface> {
    let program = |parts: &[&str]| EnvDirs::is_file(dirs.local_join(parts));
    let found = match kind {
        ClientKind::ClaudeCode => vec![
            (
                Surface::Cli,
                EnvDirs::is_file(dirs.home_join(&[".local", "bin", "claude.exe"]))
                    || dirs.on_path("claude"),
            ),
            (Surface::Desktop, claude_desktop_installed(dirs)),
            (Surface::Ide, dirs.has_extension("anthropic.claude-code")),
        ],
        ClientKind::ClaudeDesktop => vec![(Surface::Desktop, claude_desktop_installed(dirs))],
        ClientKind::Codex => vec![
            (
                Surface::Cli,
                program(&["Programs", "OpenAI", "Codex", "bin", "codex.exe"])
                    || dirs.on_path("codex"),
            ),
            (
                Surface::Desktop,
                !EnvDirs::dirs_starting(dirs.local_join(&["Packages"]), "OpenAI.Codex_").is_empty(),
            ),
            (Surface::Ide, dirs.has_extension("openai.chatgpt")),
        ],
        ClientKind::Antigravity => vec![
            (
                Surface::Desktop,
                program(&["Programs", "antigravity", "Antigravity.exe"]),
            ),
            (
                Surface::Cli,
                program(&["agy", "bin", "agy.exe"]) || dirs.on_path("agy"),
            ),
        ],
        ClientKind::GeminiCli => vec![(Surface::Cli, dirs.on_path("gemini"))],
        ClientKind::OpenCode => vec![(Surface::Cli, dirs.on_path("opencode"))],
        ClientKind::Pi => vec![(Surface::Cli, dirs.on_path("pi"))],
        ClientKind::Cursor => vec![(
            Surface::Desktop,
            program(&["Programs", "cursor", "Cursor.exe"]) || dirs.on_path("cursor"),
        )],
        ClientKind::Windsurf => vec![(
            Surface::Desktop,
            program(&["Programs", "Windsurf", "Windsurf.exe"])
                || dirs.has_devin_app()
                || dirs.on_path("windsurf")
                || dirs.on_path("devin"),
        )],
        ClientKind::Copilot => vec![(Surface::Ide, dirs.has_copilot())],
    };
    found
        .into_iter()
        .filter_map(|(surface, yes)| yes.then_some(surface))
        .collect()
}

/// The files Connect writes for `kind`, whether or not it is installed.
fn files_of(kind: ClientKind, dirs: &EnvDirs) -> Option<AppFiles> {
    let home = |parts: &[&str]| dirs.home_join(parts);
    Some(match kind {
        ClientKind::ClaudeCode => {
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
        ClientKind::Codex => AppFiles {
            mcp_configs: vec![home(&[".codex", "config.toml"])?],
            skills_dir: home(&[".agents", "skills"]),
            instructions: home(&[".codex", "AGENTS.md"]).map(Instructions::Block),
            code_env: None,
            other_layout: None,
        },
        ClientKind::Antigravity => {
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
        ClientKind::GeminiCli => AppFiles {
            mcp_configs: vec![home(&[".gemini", "settings.json"])?],
            skills_dir: home(&[".gemini", "skills"]),
            instructions: home(&[".gemini", "GEMINI.md"]).map(Instructions::Block),
            code_env: None,
            other_layout: None,
        },
        ClientKind::OpenCode => AppFiles {
            mcp_configs: vec![home(&[".config", "opencode", "opencode.json"])?],
            skills_dir: home(&[".config", "opencode", "skills"]),
            instructions: home(&[".config", "opencode", "AGENTS.md"]).map(Instructions::Block),
            code_env: None,
            other_layout: None,
        },
        ClientKind::Pi => {
            // Pi has no MCP of its own; this is the file an MCP extension
            // read, which Connect once wrote and now only removes.
            AppFiles {
                mcp_configs: vec![home(&[".pi", "agent", "mcp.json"])?],
                skills_dir: home(&[".pi", "agent", "skills"]),
                instructions: home(&[".pi", "agent", "AGENTS.md"]).map(Instructions::Block),
                code_env: None,
                other_layout: None,
            }
        }
        ClientKind::Cursor => {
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
            let devin = dirs.has_devin_app()
                || EnvDirs::is_dir(home(&[".config", "devin"]))
                || EnvDirs::is_dir(home(&[".devin"]));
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
        ClientKind::Copilot => AppFiles {
            mcp_configs: vec![dirs.appdata_join(&["Code", "User", "mcp.json"])?],
            skills_dir: home(&[".copilot", "skills"]),
            instructions: home(&[".copilot", "instructions", "flumen.instructions.md"])
                .map(Instructions::OwnFile),
            code_env: None,
            other_layout: None,
        },
    })
}

/// Merges Flumen's `flumen.exe --mcp --app <key>` entry into every MCP
/// config of `client` atomically.
pub fn write_mcp_entries(client: &DetectedClient, command: &McpCommand) -> Result<(), String> {
    let entry = entry_of(command, client.kind);
    for path in &client.files.mcp_configs {
        merge_file(client.kind.format(), path, &entry)?;
    }
    Ok(())
}

/// The entry an app's MCP config gets: this `flumen.exe --mcp`, naming the
/// app.
fn entry_of(command: &McpCommand, kind: ClientKind) -> Entry {
    let mut args = command.args.clone();
    args.push("--app".to_owned());
    args.push(kind.key().to_owned());
    Entry {
        command: command.exe.to_string_lossy().into_owned(),
        args,
    }
}

/// Removes Flumen's `flumen` MCP entry from every config of `client`
/// atomically, leaving all other MCP servers and settings untouched.
pub fn remove_mcp_entries(client: &DetectedClient) -> Result<(), String> {
    for path in &client.files.mcp_configs {
        remove_file(client.kind.format(), path, SERVER_KEY)?;
    }
    Ok(())
}

/// Whether `found`, under the old `focus` key, is what an older Focus wrote:
/// it runs a `focus.exe` (`focus.exe --mcp`) or the `focus-mcp.exe` bridge
/// from before that. Another server the user named `focus` is theirs.
fn is_legacy_entry(found: &Entry) -> bool {
    let command = normalize_path_str(&found.command);
    let name = command.rsplit(['\\', '/']).next().unwrap_or(&command);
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
        remove_file(client.kind.format(), &path, LEGACY_SERVER_KEY)?;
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
    read_entry_in(format, key, &raw)
}

/// The entry under `key` in a config's text, if it has one.
fn read_entry_in(format: ConfigFormat, key: &str, raw: &str) -> Result<Option<Entry>, String> {
    match format {
        ConfigFormat::CodexToml => read_toml_command(key, raw),
        _ => read_json_entry(format, key, raw),
    }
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
    // On a Mac a backslash is a letter like any other, and one path is
    // written one way.
    if cfg!(target_os = "macos") {
        return raw.trim().to_owned();
    }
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
// JSON configs, edited in their text (`json_text`)
// ---------------------------------------------------------------------------

impl ConfigFormat {
    /// The member that holds an app's MCP servers, and what to say when it
    /// isn't an object. The TOML format has its own.
    fn servers(self) -> (&'static str, &'static str) {
        match self {
            ConfigFormat::OpenCodeJson => ("mcp", tr("\"mcp\" must be a JSON object")),
            ConfigFormat::VsCodeJson => ("servers", tr("\"servers\" must be a JSON object")),
            ConfigFormat::McpServersJson | ConfigFormat::CodexToml => {
                ("mcpServers", tr("\"mcpServers\" must be a JSON object"))
            }
        }
    }

    /// The members of Flumen's entry.
    fn members(self, entry: &Entry) -> Vec<(&'static str, Value)> {
        match self {
            ConfigFormat::OpenCodeJson => {
                let command: Vec<&String> =
                    std::iter::once(&entry.command).chain(&entry.args).collect();
                vec![
                    ("type", json!("local")),
                    ("command", json!(command)),
                    ("enabled", json!(true)),
                ]
            }
            ConfigFormat::VsCodeJson => vec![
                ("type", json!("stdio")),
                ("command", json!(entry.command)),
                ("args", json!(entry.args)),
            ],
            ConfigFormat::McpServersJson | ConfigFormat::CodexToml => vec![
                ("command", json!(entry.command)),
                ("args", json!(entry.args)),
            ],
        }
    }
}

/// The MCP servers a JSON config holds, `None` when it names none.
fn json_servers(format: ConfigFormat, raw: &str) -> Result<Option<Map<String, Value>>, String> {
    let Some(root) =
        json_text::parse(raw).map_err(|e| trf!("Invalid JSON in config ({error})", error = e))?
    else {
        return Ok(None);
    };
    let Value::Object(mut root) = root else {
        return Err(tr("Config root must be a JSON object").to_owned());
    };
    let (name, not_object) = format.servers();
    match root.remove(name) {
        None => Ok(None),
        Some(Value::Object(servers)) => Ok(Some(servers)),
        Some(_) => Err(not_object.to_owned()),
    }
}

fn read_json_entry(format: ConfigFormat, key: &str, raw: &str) -> Result<Option<Entry>, String> {
    let servers = json_servers(format, raw)?;
    let Some(server) = servers.as_ref().and_then(|servers| servers.get(key)) else {
        return Ok(None);
    };
    if format == ConfigFormat::OpenCodeJson {
        if server.get("enabled").and_then(Value::as_bool) == Some(false) {
            // Surface as outdated/needs-update so clicking Update re-enables it.
            return Ok(Some(Entry {
                command: String::new(),
                args: Vec::new(),
            }));
        }
        let mut parts = string_list(server.get("command")).into_iter();
        return Ok(Some(Entry {
            command: parts.next().unwrap_or_default(),
            args: parts.collect(),
        }));
    }
    Ok(Some(Entry {
        command: server
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        args: string_list(server.get("args")),
    }))
}

fn merge_json_str(format: ConfigFormat, raw: &str, entry: &Entry) -> Result<String, String> {
    let failed = |e: String| trf!("Failed to serialize JSON config: {error}", error = e);
    let (name, _) = format.servers();
    let members = format.members(entry);
    let whole = || {
        Value::Object(
            members
                .iter()
                .map(|(k, v)| ((*k).into(), v.clone()))
                .collect(),
        )
    };
    let servers = json_servers(format, raw)?;
    if raw.trim_start_matches('\u{feff}').trim().is_empty() {
        let mut root = Map::new();
        if format == ConfigFormat::OpenCodeJson {
            root.insert("$schema".into(), json!("https://opencode.ai/config.json"));
        }
        root.insert(name.into(), json!({ (SERVER_KEY): whole() }));
        let mut out = serde_json::to_string_pretty(&root).map_err(|e| failed(e.to_string()))?;
        out.push('\n');
        return Ok(out);
    }
    let Some(servers) = servers else {
        return json_text::set(raw, &[], name, &json!({ (SERVER_KEY): whole() })).map_err(failed);
    };
    let Some(existing) = servers.get(SERVER_KEY).and_then(Value::as_object) else {
        return json_text::set(raw, &[name], SERVER_KEY, &whole()).map_err(failed);
    };
    // What the user added to Flumen's entry stays.
    let mut out = raw.to_owned();
    for (member, value) in &members {
        if existing.get(*member) != Some(value) {
            out = json_text::set(&out, &[name, SERVER_KEY], member, value).map_err(failed)?;
        }
    }
    Ok(out)
}

fn remove_json_str(format: ConfigFormat, key: &str, raw: &str) -> Result<Option<String>, String> {
    if json_servers(format, raw)?.is_none_or(|servers| !servers.contains_key(key)) {
        return Ok(None);
    }
    json_text::remove(raw, &[format.servers().0], key)
        .map_err(|e| trf!("Failed to serialize JSON config: {error}", error = e))
}

// ---------------------------------------------------------------------------
// The config files
// ---------------------------------------------------------------------------

fn merge_file(format: ConfigFormat, path: &Path, entry: &Entry) -> Result<(), String> {
    let raw = read_config(path)?.unwrap_or_default();
    if holds_entry(read_entry_in(format, SERVER_KEY, &raw), entry) {
        return Ok(());
    }
    let updated = match format {
        ConfigFormat::CodexToml => merge_toml_str(&raw, entry)?,
        _ => merge_json_str(format, &raw, entry)?,
    };
    write_config_atomic(path, updated.as_bytes())
}

fn remove_file(format: ConfigFormat, path: &Path, key: &str) -> Result<(), String> {
    let Some(raw) = read_config(path)? else {
        return Ok(());
    };
    let updated = match format {
        ConfigFormat::CodexToml => remove_toml_str(key, &raw)?,
        _ => remove_json_str(format, key, &raw)?,
    };
    match updated {
        Some(updated) => write_config_atomic(path, updated.as_bytes()),
        None => Ok(()),
    }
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
// TOML config (Codex `~/.codex/config.toml` -> `[mcp_servers.flumen]`)
//
// The file is read with a TOML parser and edited line by line, so comments
// and layout stay. Every edit is read back before it is written: were
// anything but Flumen's table to differ, the file is left alone.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TomlSection {
    Other,
    Main,
    Sub,
}

/// The dotted path of a `[table]` or `[[array.of.tables]]` header line, and
/// whether it is an array; `None` when the line is not a header. Quoted
/// parts may hold `]`, `.` or `#`, as in `[projects.'C:\work\[id]']`.
fn toml_header_path(line: &str) -> Option<(Vec<String>, bool)> {
    let trimmed = line.trim();
    let (array, inner) = match trimmed.strip_prefix("[[") {
        Some(inner) => (true, inner),
        None => (false, trimmed.strip_prefix('[')?),
    };
    let (parts, rest) = parse_toml_key(inner)?;
    let rest = rest.strip_prefix(if array { "]]" } else { "]" })?.trim();
    (rest.is_empty() || rest.starts_with('#')).then_some((parts, array))
}

/// The dotted key at the start of `s`, made of bare, `"basic"` (with
/// escapes) and `'literal'` parts, and what follows it with spaces
/// skipped; `None` when `s` doesn't start with a key.
fn parse_toml_key(s: &str) -> Option<(Vec<String>, &str)> {
    let mut parts = Vec::new();
    let mut rest = s.trim_start();
    loop {
        let (part, after) = match rest.chars().next()? {
            '"' | '\'' => parse_toml_string(rest)?,
            _ => {
                let end = rest
                    .find(|c: char| c.is_whitespace() || "[]=.#\"'".contains(c))
                    .unwrap_or(rest.len());
                if end == 0 {
                    return None;
                }
                (rest[..end].to_owned(), &rest[end..])
            }
        };
        parts.push(part);
        rest = after.trim_start();
        match rest.strip_prefix('.') {
            Some(next) => rest = next.trim_start(),
            None => return Some((parts, rest)),
        }
    }
}

/// For each line, whether it starts inside a value that began on a line
/// above: a `"""` or `'''` string, or an array or inline table still open.
/// A line there that looks like a header or a key is part of that value.
fn toml_lines_inside(lines: &[&str]) -> Vec<bool> {
    let mut open: Option<&str> = None;
    let mut depth = 0usize;
    lines
        .iter()
        .map(|line| {
            let inside = open.is_some() || depth > 0;
            if !inside && toml_header_path(line).is_some() {
                return false;
            }
            let mut rest = *line;
            loop {
                if let Some(delim) = open {
                    let Some(end) = toml_multiline_end(rest, delim) else {
                        break;
                    };
                    open = None;
                    rest = &rest[end..];
                    continue;
                }
                let Some(ix) = rest.find(['#', '"', '\'', '[', ']', '{', '}']) else {
                    break;
                };
                let tail = &rest[ix..];
                match tail.as_bytes()[0] {
                    b'#' => break,
                    b'[' | b'{' => {
                        depth += 1;
                        rest = &tail[1..];
                    }
                    b']' | b'}' => {
                        depth = depth.saturating_sub(1);
                        rest = &tail[1..];
                    }
                    _ => {
                        let long = ["\"\"\"", "'''"].into_iter().find(|d| tail.starts_with(d));
                        if let Some(delim) = long {
                            open = Some(delim);
                            rest = &tail[3..];
                        } else if let Some((_, after)) = parse_toml_string(tail) {
                            rest = after;
                        } else {
                            break;
                        }
                    }
                }
            }
            inside
        })
        .collect()
}

/// Where a `"""` or `'''` string that is open at the start of `rest` ends:
/// the byte just past its closing quotes, which may take up to two more
/// quotes that belong to the text.
fn toml_multiline_end(rest: &str, delim: &str) -> Option<usize> {
    let quote = delim.chars().next()?;
    let mut chars = rest.char_indices();
    while let Some((ix, ch)) = chars.next() {
        if quote == '"' && ch == '\\' {
            chars.next();
        } else if rest[ix..].starts_with(delim) {
            let extra = rest[ix + 3..]
                .chars()
                .take(2)
                .take_while(|c| *c == quote)
                .count();
            return Some(ix + 3 + extra);
        }
    }
    None
}

fn classify_toml_header(key: &str, line: &str) -> Option<TomlSection> {
    let (parts, array) = toml_header_path(line)?;
    let under_key = parts.len() >= 2 && parts[0] == "mcp_servers" && parts[1] == key;
    if under_key && parts.len() == 2 && !array {
        Some(TomlSection::Main)
    } else if under_key {
        // `[mcp_servers.flumen.env]`, or an array of tables inside Flumen's.
        Some(TomlSection::Sub)
    } else {
        // Every other header, `[[...]]` arrays included, ends Flumen's table.
        Some(TomlSection::Other)
    }
}

/// Whether `key` is defined in `raw` without its own `[mcp_servers.<key>]`
/// header: inline (`flumen = { ... }` under `[mcp_servers]`) or with dotted
/// keys (`mcp_servers.flumen.command = ...`), or `mcp_servers` itself is
/// inline. Flumen can't edit those safely, and adding a table beside them
/// would define the key twice.
fn toml_entry_is_inline(key: &str, raw: &str) -> bool {
    let mut table: Vec<String> = Vec::new();
    let lines: Vec<&str> = raw.trim_start_matches('\u{feff}').lines().collect();
    let inside = toml_lines_inside(&lines);
    for (line, inside) in lines.into_iter().zip(inside) {
        if inside {
            continue;
        }
        if let Some((parts, _)) = toml_header_path(line) {
            table = parts;
            continue;
        }
        let Some((keys, value)) = toml_key_value(line) else {
            continue;
        };
        let mut path = table.clone();
        path.extend(keys);
        if path.first().is_none_or(|first| first != "mcp_servers") {
            continue;
        }
        let ours = table.len() < 2 && path.len() >= 2 && path[1] == key;
        // `mcp_servers = { ... }` closes the whole table to new entries.
        let closed = path.len() == 1 && value.starts_with('{');
        if ours || closed {
            return true;
        }
    }
    false
}

/// The key and the unparsed value of a `key = value` line.
fn toml_key_value(line: &str) -> Option<(Vec<String>, &str)> {
    let (keys, rest) = parse_toml_key(line)?;
    Some((keys, rest.strip_prefix('=')?.trim()))
}

/// Whether `line` assigns `key`.
fn toml_assigns(line: &str, key: &str) -> bool {
    toml_key_value(line).is_some_and(|(keys, _)| keys.len() == 1 && keys[0] == key)
}

fn toml_args_line(args: &[String]) -> String {
    let items: Vec<String> = args
        .iter()
        .map(|arg| format!("\"{}\"", escape_toml_basic_string(arg)))
        .collect();
    format!("args = [{}]", items.join(", "))
}

/// The `"basic"` or `'literal'` string at the start of `raw`, and what
/// follows its closing quote. An escape TOML doesn't know is kept as
/// written.
fn parse_toml_string(raw: &str) -> Option<(String, &str)> {
    let quote = raw.chars().next()?;
    let body = raw.get(1..)?;
    match quote {
        '\'' => {
            let end = body.find('\'')?;
            Some((body[..end].to_owned(), &body[end + 1..]))
        }
        '"' => {
            let mut out = String::new();
            let mut chars = body.char_indices();
            while let Some((ix, ch)) = chars.next() {
                match ch {
                    '"' => return Some((out, &body[ix + 1..])),
                    '\\' => {
                        let (_, esc) = chars.next()?;
                        match esc {
                            '\\' => out.push('\\'),
                            '"' => out.push('"'),
                            'n' => out.push('\n'),
                            'r' => out.push('\r'),
                            't' => out.push('\t'),
                            'b' => out.push('\u{8}'),
                            'f' => out.push('\u{c}'),
                            'u' | 'U' => {
                                let len = if esc == 'u' { 4 } else { 8 };
                                let hex: String =
                                    chars.by_ref().take(len).map(|(_, c)| c).collect();
                                let code = u32::from_str_radix(&hex, 16).ok();
                                out.push(code.and_then(char::from_u32)?);
                            }
                            other => {
                                out.push('\\');
                                out.push(other);
                            }
                        }
                    }
                    other => out.push(other),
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

/// What config.toml holds; an error, with its line, when it is no TOML.
fn parse_toml(raw: &str) -> Result<toml::Table, String> {
    let clean = raw.trim_start_matches('\u{feff}');
    clean.parse::<toml::Table>().map_err(|e| {
        let at = e.span().map_or(0, |span| span.start.min(clean.len()));
        let line = clean.as_bytes()[..at]
            .iter()
            .filter(|b| **b == b'\n')
            .count()
            + 1;
        trf!(
            "Couldn’t read {file}: {error}",
            file = "config.toml",
            error = format!("{} (line {line})", e.message())
        )
    })
}

fn read_toml_command(key: &str, raw: &str) -> Result<Option<Entry>, String> {
    let table = parse_toml(raw)?;
    let Some(server) = table
        .get("mcp_servers")
        .and_then(|servers| servers.get(key))
    else {
        return Ok(None);
    };
    let args = server.get("args").and_then(toml::Value::as_array);
    Ok(Some(Entry {
        command: server
            .get("command")
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_owned(),
        args: args
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect(),
    }))
}

fn inline_toml_entry() -> String {
    tr("config.toml holds its MCP servers, or Flumen’s entry, inline or with dotted keys, so Flumen left the file alone. Give each server a table of its own, as [mcp_servers.flumen], and try again.").to_owned()
}

/// Refuses an edit of `raw` into `new` unless everything but the server
/// `key` reads as it did.
fn check_toml_edit(key: &str, raw: &str, new: &str) -> Result<(), String> {
    // As text: a `nan` doesn't equal itself.
    let others = |text: &str| -> Result<String, String> {
        let mut table = parse_toml(text)?;
        if let Some(toml::Value::Table(servers)) = table.get_mut("mcp_servers") {
            servers.remove(key);
            // An empty table says as much as none.
            if servers.is_empty() {
                table.remove("mcp_servers");
            }
        }
        Ok(format!("{table:?}"))
    };
    match others(raw)? == others(new)? {
        true => Ok(()),
        false => Err(trf!(
            "Couldn’t save {file}: {error}",
            file = "config.toml",
            error = "the change would have altered other settings"
        )),
    }
}

fn merge_toml_str(raw: &str, entry: &Entry) -> Result<String, String> {
    parse_toml(raw)?;
    if toml_entry_is_inline(SERVER_KEY, raw) {
        return Err(inline_toml_entry());
    }
    let (bom, clean) = raw.split_at(raw.len() - raw.trim_start_matches('\u{feff}').len());
    let nl = if clean.contains("\r\n") { "\r\n" } else { "\n" };
    let cmd_line = format!(
        "command = \"{}\"{nl}",
        escape_toml_basic_string(&entry.command)
    );
    let args_line = format!("{}{nl}", toml_args_line(&entry.args));

    let lines: Vec<&str> = clean.split_inclusive('\n').collect();
    let mut section = TomlSection::Other;
    let mut own_header_idx: Option<usize> = None;
    let mut own_cmd_idx: Option<usize> = None;
    let mut own_args_idx: Option<usize> = None;
    let inside = toml_lines_inside(&lines);

    for (idx, line) in lines.iter().enumerate() {
        if inside[idx] {
            continue;
        }
        if let Some(next) = classify_toml_header(SERVER_KEY, line) {
            section = next;
            if next == TomlSection::Main {
                own_header_idx = Some(idx);
            }
            continue;
        }
        if section != TomlSection::Main {
            continue;
        }
        if toml_assigns(line, "command") {
            own_cmd_idx = Some(idx);
        } else if toml_assigns(line, "args") {
            own_args_idx = Some(idx);
        }
    }

    // Flumen rewrites `command` and `args` one line each. A value that goes
    // on over more lines would be left half there, so it is refused.
    let goes_on =
        |idx: Option<usize>| idx.is_some_and(|idx| inside.get(idx + 1).copied() == Some(true));
    if goes_on(own_args_idx) || goes_on(own_cmd_idx) {
        return Err(tr("Flumen’s entry in config.toml spans several lines, so Flumen left the file alone. Put its command and args on one line each, or remove [mcp_servers.flumen].").to_owned());
    }
    let mut out: Vec<String> = lines.into_iter().map(str::to_owned).collect();
    if let Some(last) = out.last_mut()
        && !last.ends_with('\n')
    {
        last.push_str(nl);
    }
    if let Some(cmd_idx) = own_cmd_idx {
        out[cmd_idx] = cmd_line;
        match own_args_idx {
            Some(args_idx) => out[args_idx] = args_line,
            None => out.insert(cmd_idx + 1, args_line),
        }
    } else if let Some(hdr_idx) = own_header_idx {
        if let Some(args_idx) = own_args_idx {
            out.remove(args_idx);
        }
        out.insert(hdr_idx + 1, args_line);
        out.insert(hdr_idx + 1, cmd_line);
    } else {
        // A new table at the end, after a blank line that goes with it.
        if !out.is_empty() {
            out.push(nl.to_owned());
        }
        out.push(format!("[mcp_servers.{SERVER_KEY}]{nl}"));
        out.push(cmd_line);
        out.push(args_line);
    }
    let out = format!("{bom}{}", out.concat());
    check_toml_edit(SERVER_KEY, raw, &out)?;
    Ok(out)
}

/// `raw` without the server `key`, or `None` when it has none.
fn remove_toml_str(key: &str, raw: &str) -> Result<Option<String>, String> {
    if read_toml_command(key, raw)?.is_none() {
        return Ok(None);
    }
    if toml_entry_is_inline(key, raw) {
        return Err(inline_toml_entry());
    }
    let (bom, clean) = raw.split_at(raw.len() - raw.trim_start_matches('\u{feff}').len());
    let nl = if clean.contains("\r\n") { "\r\n" } else { "\n" };
    let mut ours = false;
    let mut kept: Vec<&str> = Vec::new();
    // The lines of Flumen's table since its last key: comments and blanks
    // there may be the user's, above the table that follows.
    let mut tail: Vec<&str> = Vec::new();
    let lines: Vec<&str> = clean.split_inclusive('\n').collect();
    let inside = toml_lines_inside(&lines);

    for (line, inside) in lines.into_iter().zip(inside) {
        let header = match inside {
            true => None,
            false => classify_toml_header(key, line),
        };
        if let Some(next) = header {
            let leaving = ours;
            ours = next != TomlSection::Other;
            if ours {
                tail.clear();
                continue;
            }
            if leaving {
                keep_comments(&mut kept, &mut tail, nl);
            }
        }
        if !ours {
            kept.push(line);
            continue;
        }
        let trimmed = line.trim();
        if !inside && (trimmed.is_empty() || trimmed.starts_with('#')) {
            tail.push(line);
        } else {
            tail.clear();
        }
    }
    if ours {
        if tail.iter().any(|line| !line.trim().is_empty()) {
            keep_comments(&mut kept, &mut tail, nl);
        } else if kept.last().is_some_and(|line| line.trim().is_empty()) {
            // The blank line Connect put above its table at the end.
            kept.pop();
        }
    }
    let out = format!("{bom}{}", kept.concat());
    check_toml_edit(key, raw, &out)?;
    Ok(Some(out))
}

/// The comment lines at the end of Flumen's removed table, kept: Flumen
/// writes no comments, so they are the user's, written above the table
/// that follows (or at the end of the file). A blank line keeps them
/// apart from what is kept above.
fn keep_comments<'a>(kept: &mut Vec<&'a str>, tail: &mut Vec<&'a str>, nl: &'a str) {
    if let Some(first) = tail.iter().position(|l| l.trim().starts_with('#')) {
        if kept.last().is_some_and(|l| !l.trim().is_empty()) {
            kept.push(nl);
        }
        kept.extend(tail.drain(first..));
    }
    tail.clear();
}

// ---------------------------------------------------------------------------
// The connection code an older Flumen wrote (`settings.json` ->
// `env.FLUMEN_CONNECTION`), which Connect takes out again
// ---------------------------------------------------------------------------

/// The variable an older Flumen gave an app's commands their
/// connection code in.
const CODE_ENV: &str = "FLUMEN_CONNECTION";

/// The variable beside Flumen's that says what Flumen added to make room
/// for it: `file` (the settings file, which wasn't there), `empty` (all
/// of a file that was there but empty), or `env` (its `env`), so taking
/// the code out again leaves the file exactly as the user had it. A file
/// whose `env` the user had holds none.
const MADE_ENV: &str = "FLUMEN_CONNECTION_MADE";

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
    if env.remove(CODE_ENV).is_none() && made.is_none() {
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
/// to another computer for it. (`flumen_store::write_atomic_through_link`
/// does this in the store.)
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
    let keep = crate::platform::take_over_details;
    flumen_store::write_atomic_through_link(&target, bytes, keep).map_err(|e| {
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

    #[cfg(not(target_os = "macos"))]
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

    fn toml_entry(key: &str, raw: &str) -> Option<Entry> {
        read_toml_command(key, raw).unwrap()
    }

    fn removed_toml(key: &str, raw: &str) -> Option<String> {
        remove_toml_str(key, raw).unwrap()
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
        let merged = merge_json_str(ConfigFormat::McpServersJson, existing, &entry(exe)).unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["theme"], "dark");
        assert_eq!(val["mcpServers"]["other"]["command"], "npx");
        assert_eq!(val["mcpServers"]["flumen"]["command"], exe);
        assert_eq!(val["mcpServers"]["flumen"]["args"], json!(["--mcp"]));
        assert_eq!(
            read_json_entry(ConfigFormat::McpServersJson, SERVER_KEY, &merged).unwrap(),
            Some(entry(exe))
        );

        // Disconnecting removes only `flumen` and keeps everything else intact.
        let removed = remove_json_str(ConfigFormat::McpServersJson, SERVER_KEY, &merged)
            .unwrap()
            .unwrap();
        let val2: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(val2["theme"], "dark");
        assert_eq!(val2["mcpServers"]["other"]["command"], "npx");
        assert!(val2["mcpServers"].get("flumen").is_none());
    }

    #[test]
    fn a_row_line_starts_with_a_capital_in_each_language() {
        use crate::i18n::Lang;
        assert_eq!(line_start("terminal app", Lang::En), "Terminal app");
        assert_eq!(line_start("éditeur", Lang::Fr), "Éditeur");
        assert_eq!(line_start("ide uzantısı", Lang::Tr), "İde uzantısı");
        assert_eq!(line_start("ışık", Lang::Tr), "Işık");
        assert_eq!(line_start("ターミナル", Lang::Ja), "ターミナル");
        assert_eq!(line_start("Terminal-App", Lang::De), "Terminal-App");
        assert_eq!(line_start("", Lang::En), "");
    }

    #[test]
    fn json_merge_refuses_corrupt_json_without_overwriting() {
        let broken = "{ not valid json";
        assert!(
            merge_json_str(ConfigFormat::McpServersJson, broken, &entry("flumen.exe")).is_err()
        );
        assert!(read_json_entry(ConfigFormat::McpServersJson, SERVER_KEY, broken).is_err());
    }

    #[test]
    fn toml_merge_updates_and_removes_while_preserving_comments_and_other_servers() {
        let existing = "# User Codex config\nmodel = \"gpt-5\"\n\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n";
        let exe = r"C:\Users\alice\AppData\Local\Programs\Flumen\flumen.exe";
        let merged = merge_toml_str(existing, &entry(exe)).unwrap();
        assert!(merged.contains("# User Codex config"));
        assert!(merged.contains("[mcp_servers.github]"));
        assert!(merged.contains("args = [\"--mcp\"]"));
        assert_eq!(toml_entry(SERVER_KEY, &merged), Some(entry(exe)));

        // Updating an existing `[mcp_servers.flumen]` replaces `command` and
        // `args` and preserves extra keys.
        let with_extra = format!("{merged}startup_timeout_sec = 20\n");
        let new_exe = r"D:\Flumen\flumen.exe";
        let updated = merge_toml_str(&with_extra, &entry(new_exe)).unwrap();
        assert_eq!(toml_entry(SERVER_KEY, &updated), Some(entry(new_exe)));
        assert_eq!(updated.matches("args = ").count(), 1);
        assert!(updated.contains("startup_timeout_sec = 20"));

        // Removing strips `[mcp_servers.flumen]` cleanly and leaves `[mcp_servers.github]`.
        let removed = removed_toml(SERVER_KEY, &updated).unwrap();
        assert_eq!(toml_entry(SERVER_KEY, &removed), None);
        assert!(removed.contains("# User Codex config"));
        assert!(removed.contains("[mcp_servers.github]"));
        assert!(!removed.contains("startup_timeout_sec = 20"));
    }

    #[test]
    fn a_comment_above_the_table_after_flumens_stays() {
        let raw = "model = \"gpt-5\"\n\n[mcp_servers.flumen]\ncommand = \"C:\\\\F\\\\flumen.exe\"\nargs = [\"--mcp\"]\n\n# My GitHub server, keep it\n# second line\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n# the end\n";
        let removed = removed_toml(SERVER_KEY, raw).unwrap();
        assert_eq!(
            removed,
            "model = \"gpt-5\"\n\n# My GitHub server, keep it\n# second line\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n# the end\n"
        );
        // At the end of the file, a comment after Flumen's keys stays too.
        let last = "[mcp_servers.flumen]\ncommand = \"x\"\n# mine\n";
        assert_eq!(removed_toml(SERVER_KEY, last).unwrap(), "# mine\n");
        // A key between a comment and the next table takes the comment.
        let inner = "[mcp_servers.flumen]\n# about command\ncommand = \"x\"\n[a]\nb = 1\n";
        assert_eq!(removed_toml(SERVER_KEY, inner).unwrap(), "[a]\nb = 1\n");
    }

    #[test]
    fn arrays_of_tables_around_flumens_table_are_never_touched() {
        let flumen = "[mcp_servers.flumen]\nargs = [\"--mcp\"]\n";
        let before = "[[skills.config]]\nname = \"a\"\ncommand = \"keep-a\"\n";
        let between = "[[hooks.Stop]]\ncommand = \"notify\"\nargs = [\"done\"]\n";
        let after = "[[skills.config]]\nname = \"b\"\ncommand = \"keep-b\"\n\n[profiles.work]\nmodel = \"o3\"\n";
        let raw = format!("{before}\n{flumen}\n{between}\n{after}");

        // Update when Flumen's table lost its `command`: the user's hook keeps
        // its own `command` and `args`.
        let exe = r"C:\F\flumen.exe";
        let updated = merge_toml_str(&raw, &entry(exe)).unwrap();
        assert_eq!(toml_entry(SERVER_KEY, &updated), Some(entry(exe)));
        for part in [before, between, after] {
            assert!(updated.contains(part), "lost {part:?} in {updated}");
        }
        assert_eq!(updated.matches("[mcp_servers.flumen]").count(), 1);

        // Remove: only Flumen's table goes.
        let removed = removed_toml(SERVER_KEY, &updated).unwrap();
        assert!(!removed.contains("mcp_servers.flumen"));
        assert!(!removed.contains("flumen.exe"));
        for part in [before, between, after] {
            assert!(removed.contains(part), "lost {part:?} in {removed}");
        }

        // An array of tables appended right after Flumen's table at the end.
        let tail = format!(
            "{flumen}command = \"{}\"\n\n[[skills.config]]\nname = \"c\"\n",
            "x"
        );
        let removed = removed_toml(SERVER_KEY, &tail).unwrap();
        assert_eq!(removed, "[[skills.config]]\nname = \"c\"\n");
        // One inside Flumen's own table goes with it.
        let inner = "[mcp_servers.flumen]\ncommand = \"x\"\n[[mcp_servers.flumen.hooks]]\nrun = 1\n[a]\nb = 1\n";
        assert_eq!(removed_toml(SERVER_KEY, inner).unwrap(), "[a]\nb = 1\n");
    }

    #[test]
    fn toml_headers_with_quoted_keys_are_read_whole() {
        type Header<'a> = Option<(Vec<&'a str>, bool)>;
        let cases: [(&str, Header); 9] = [
            (
                r"[projects.'C:\work\[id]']",
                Some((vec!["projects", r"C:\work\[id]"], false)),
            ),
            (
                "[ mcp_servers . \"my]srv\" ]  # mine",
                Some((vec!["mcp_servers", "my]srv"], false)),
            ),
            (
                "[[a.'b]]c'.\"d.e\"]]",
                Some((vec!["a", "b]]c", "d.e"], true)),
            ),
            (r#"["\u0041\"]\\"]"#, Some((vec![r#"A"]\"#], false))),
            ("[a] # [b]", Some((vec!["a"], false))),
            ("[a]b", None),
            ("[\"a]", None),
            ("[]", None),
            ("x = [1]", None),
        ];
        for (line, want) in cases {
            let want =
                want.map(|(parts, array)| (parts.into_iter().map(str::to_owned).collect(), array));
            assert_eq!(toml_header_path(line), want, "{line}");
        }
    }

    #[test]
    fn a_table_with_a_bracket_in_its_quoted_name_is_kept() {
        let exe = r"C:\F\flumen.exe";
        let project = "[projects.'C:\\work\\app\\[id]']\ntrust_level = \"trusted\"\n";
        let server = "[mcp_servers.\"my]srv\"]\ncommand = \"mine\"\nargs = [\"a\"]\n";
        let profile = "[profiles.work]\nmodel = \"o3\"\n";
        // Flumen's table without its `command`, so Update has to add one.
        let flumen = "[mcp_servers.flumen]\nargs = [\"--mcp\"]\n";
        let layouts = [
            format!("{project}\n{flumen}\n{profile}"),
            format!("{profile}\n{flumen}\n{project}\n{server}"),
            format!("{flumen}\n{server}\n{project}"),
            format!("{project}\n{server}\n{flumen}"),
        ];
        for raw in layouts {
            let updated = merge_toml_str(&raw, &entry(exe)).unwrap();
            assert_eq!(toml_entry(SERVER_KEY, &updated), Some(entry(exe)));
            assert_eq!(updated.matches("[mcp_servers.flumen]").count(), 1);
            for part in [project, server, profile] {
                if raw.contains(part) {
                    assert!(updated.contains(part), "lost {part:?} in {updated}");
                }
            }

            let removed = removed_toml(SERVER_KEY, &updated).unwrap();
            assert!(!removed.contains("mcp_servers.flumen"), "{removed}");
            assert!(!removed.contains("flumen.exe"), "{removed}");
            for part in [project, server, profile] {
                if raw.contains(part) {
                    assert!(removed.contains(part), "lost {part:?} in {removed}");
                }
            }
        }
    }

    #[test]
    fn a_header_inside_a_multiline_string_is_text() {
        let exe = r"C:\F\flumen.exe";
        let notes = "[profiles.work]\nnotes = \"\"\"\n[mcp_servers.flumen]\ncommand = \"fake\"\n\"\"\"\nmodel = \"o3\"\nmore = '''\n[x]\n'''\n";
        assert_eq!(toml_entry(SERVER_KEY, notes), None);
        assert_eq!(removed_toml(SERVER_KEY, notes), None);
        let merged = merge_toml_str(notes, &entry(exe)).unwrap();
        assert!(merged.starts_with(notes), "{merged}");
        assert_eq!(toml_entry(SERVER_KEY, &merged), Some(entry(exe)));
        assert_eq!(removed_toml(SERVER_KEY, &merged).unwrap(), notes);
        // Inside Flumen's own table, the string goes with the table.
        let own = "[mcp_servers.flumen]\ncommand = \"x\"\ndoc = \"\"\"\n[a]\n# not a comment\n\"\"\"\n[b]\nc = 1\n";
        assert_eq!(removed_toml(SERVER_KEY, own).unwrap(), "[b]\nc = 1\n");
    }

    #[test]
    fn an_inline_or_dotted_flumen_entry_is_refused() {
        let exe = r"C:\F\flumen.exe";
        for raw in [
            "[mcp_servers]\nflumen = { command = \"x\", args = [] }\n",
            "[mcp_servers]\nflumen.command = \"x\"\n",
            "mcp_servers.flumen.command = \"x\"\n",
            "mcp_servers.\"flumen\" = { command = \"x\" }\n",
            "mcp_servers = { github = { command = \"gh\" } }\n",
        ] {
            let err = merge_toml_str(raw, &entry(exe)).unwrap_err();
            assert!(err.contains("inline"), "{raw}: {err}");
        }
        // Other servers written inline are fine, and so is Flumen's own table.
        for raw in [
            "[mcp_servers]\ngithub = { command = \"gh\" }\n",
            "[mcp_servers.flumen]\ncommand = \"x\"\n[mcp_servers.flumen.env]\nA = \"1\"\n",
            "[mcp_servers.github]\nflumen = 1\n",
        ] {
            let merged = merge_toml_str(raw, &entry(exe)).unwrap();
            assert_eq!(toml_entry(SERVER_KEY, &merged), Some(entry(exe)));
        }
    }

    #[test]
    fn a_codex_config_is_byte_for_byte_the_same_after_connect_and_disconnect() {
        let exe = r"C:\F\flumen.exe";
        for raw in [
            "",
            "model = \"o3\"\n",
            // An array over several lines, one of which reads like a header.
            "notify = [\n  \"x\",\n  # [mcp_servers.flumen]\n]\nm = [\n[\"mcp_servers\"],\n[1, 2],\n]\n[a]\nb = 1\n",
            // Windows line ends, with a string that has Unix ones.
            "# mine\r\nx = \"\"\"\na\nb\"\"\"\r\n\r\n[a]\r\nb = 1 # c\r\n",
            "\u{feff}model = \"o3\"\n",
            "[a]\nb = 1\n\n\n",
            "[mcp_servers.github]\ncommand = \"gh\"\n\n# the end\n",
            "[mcp_servers]\ngithub = { command = \"gh\", args = [\"[x]\"] }\n",
            "x = nan\ny = 2026-12-22T10:00:00Z\nz = { a = [1, { b = \"]\" }] }\n",
            "q = \"a # b [c\"\nr = 'C:\\[d'\n\"s]\" = 1\n[[t]]\nu = 1\n[[t]]\nu = 2\n",
        ] {
            let with = merge_toml_str(raw, &entry(exe)).unwrap();
            assert!(with.starts_with(raw), "{with:?}");
            assert_eq!(toml_entry(SERVER_KEY, &with), Some(entry(exe)));
            assert_eq!(
                merge_toml_str(&with, &entry(exe)).unwrap(),
                with,
                "again changes nothing"
            );
            // Another path, as after a move: only Flumen's line differs.
            let moved = merge_toml_str(&with, &entry(r"D:\flumen.exe")).unwrap();
            assert_eq!(removed_toml(SERVER_KEY, &moved).as_deref(), Some(raw));
            assert_eq!(removed_toml(SERVER_KEY, &with).as_deref(), Some(raw));
            assert_eq!(removed_toml(SERVER_KEY, raw), None);
        }
    }

    #[test]
    fn a_value_over_several_lines_in_flumens_table_goes_whole() {
        // The array holds what looks like the next table's header.
        let raw = "[mcp_servers.flumen]\ncommand = \"x\"\nenv_vars = [\n  [\"a\"],\n[\"b\"],\n]\n\n# next\n[a]\nb = 1\n";
        assert_eq!(
            removed_toml(SERVER_KEY, raw).unwrap(),
            "# next\n[a]\nb = 1\n"
        );
        let updated = merge_toml_str(raw, &entry(r"C:\F\flumen.exe")).unwrap();
        assert!(updated.contains("env_vars = [\n  [\"a\"],\n[\"b\"],\n]\n"));
        assert_eq!(updated.matches("command = ").count(), 1);
    }

    #[test]
    fn an_inline_flumen_entry_is_not_said_to_be_gone() {
        let raw = "[mcp_servers]\nflumen = { command = \"x\" }\n";
        assert!(
            remove_toml_str(SERVER_KEY, raw)
                .unwrap_err()
                .contains("inline")
        );
        assert_eq!(
            removed_toml(SERVER_KEY, "[mcp_servers]\nx = { command = \"x\" }\n"),
            None
        );
    }

    /// Every app's config in its own format, with what the user keeps there:
    /// another server, settings, and comments where the format has them.
    fn configs() -> [(ConfigFormat, &'static str); 5] {
        [
            (
                ConfigFormat::McpServersJson,
                "{\n  \"numStartups\": 12,\n  \"mcpServers\": {\n    \"other\": {\n      \"command\": \"npx\"\n    }\n  },\n  \"cost\": 0.10\n}\n",
            ),
            (
                ConfigFormat::McpServersJson,
                "{\r\n\t// Gemini CLI reads comments\r\n\t\"mcpServers\": {},\r\n\t\"theme\": \"x\",\r\n}\r\n",
            ),
            (
                ConfigFormat::VsCodeJson,
                "{\n\t// my servers\n\t\"servers\": {\n\t\t\"github\": { \"type\": \"http\", \"url\": \"https://x\" }, // mine\n\t\t/* \"old\": {}, */\n\t},\n\t\"inputs\": []\n}\n",
            ),
            (
                ConfigFormat::OpenCodeJson,
                "{\n  \"$schema\": \"https://opencode.ai/config.json\",\n  // the big one\n  \"model\": \"anthropic/x\",\n  \"mcp\": {\n    \"github\": { \"type\": \"remote\", \"url\": \"https://x//y\" }\n  }\n}\n",
            ),
            (
                ConfigFormat::CodexToml,
                "# mine\r\nmodel = \"o3\"\r\n\r\n[mcp_servers.github]\r\ncommand = \"gh\"\r\n\r\n[[hooks.Stop]]\r\ncommand = \"notify\"\r\n",
            ),
        ]
    }

    #[test]
    fn every_config_keeps_the_users_own_bytes_through_connect_update_and_disconnect() {
        let root = temp_root("keep");
        for (ix, (format, raw)) in configs().into_iter().enumerate() {
            let path = root.join(format!("config-{ix}"));
            touch(&path, raw);
            let read = || std::fs::read_to_string(&path).unwrap();
            merge_file(format, &path, &entry(r"C:\F\flumen.exe")).unwrap();
            let with = read();
            assert_eq!(
                read_entry(format, &path).unwrap(),
                Some(entry(r"C:\F\flumen.exe")),
                "{with}"
            );
            // Every line the user had is still there.
            for line in raw.lines() {
                let line = line.trim().trim_end_matches("{},");
                assert!(with.contains(line), "lost {line:?} in {with}");
            }
            merge_file(format, &path, &entry(r"C:\F\flumen.exe")).unwrap();
            assert_eq!(read(), with, "a second connect writes nothing");
            merge_file(format, &path, &entry(r"D:\F\flumen.exe")).unwrap();
            assert_eq!(
                read(),
                with.replace("C:\\\\F", "D:\\\\F"),
                "an update changes only the path"
            );
            remove_file(format, &path, SERVER_KEY).unwrap();
            assert_eq!(read(), raw, "a disconnect gives the file back");
            remove_file(format, &path, SERVER_KEY).unwrap();
            assert_eq!(read(), raw);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_the_user_added_to_flumens_entry_stays_when_it_is_updated() {
        for (format, raw) in [
            (
                ConfigFormat::McpServersJson,
                r#"{"mcpServers":{"flumen":{"command":"old","env":{"A":"1"},"timeout":5}}}"#,
            ),
            (
                ConfigFormat::VsCodeJson,
                r#"{"servers":{"flumen":{"command":"old","env":{"A":"1"},"timeout":5}}}"#,
            ),
            (
                ConfigFormat::OpenCodeJson,
                r#"{"mcp":{"flumen":{"command":["old"],"enabled":false,"env":{"A":"1"},"timeout":5}}}"#,
            ),
        ] {
            let out = merge_json_str(format, raw, &entry("new")).unwrap();
            assert_eq!(
                read_json_entry(format, SERVER_KEY, &out).unwrap(),
                Some(entry("new"))
            );
            assert!(
                out.contains(r#""env":{"A":"1"}"#) && out.contains(r#""timeout":5"#),
                "{out}"
            );
        }
    }

    #[test]
    fn a_config_flumen_cant_read_is_left_as_it_is_and_said() {
        let root = temp_root("malformed");
        let new = entry(r"C:\F\flumen.exe");
        let json: [&[u8]; 5] = [
            b"{ \"mcpServers\": {",
            b"{\"mcpServers\":{\"flumen\":{}},\"servers\":{\"flumen\":{}},\"mcp\":{\"flumen\":{}}} trailing",
            b"[1]",
            b"{\"mcpServers\":[],\"servers\":[],\"mcp\":[]}",
            b"{\"a\":\"\xff\"}",
        ];
        let toml: [&[u8]; 6] = [
            b"[mcp_servers.flumen\ncommand = \"x\"\n",
            b"[mcp_servers.flumen]\ncommand = \"x\"\nargs = [\"a\"\n[a]\nb = 1\n",
            b"model = \n[mcp_servers.flumen]\ncommand = \"x\"\n",
            b"[mcp_servers.flumen]\ncommand = \"x\"\n[mcp_servers.flumen]\ncommand = \"y\"\n",
            b"x = \"open\n[mcp_servers.flumen]\ncommand = \"x\"\n",
            b"a = \"\xff\"\n",
        ];
        let formats = [
            ConfigFormat::McpServersJson,
            ConfigFormat::VsCodeJson,
            ConfigFormat::OpenCodeJson,
        ];
        let cases = formats
            .into_iter()
            .flat_map(|format| json.map(|bytes| (format, bytes)))
            .chain(toml.map(|bytes| (ConfigFormat::CodexToml, bytes)));
        for (format, bytes) in cases {
            let path = root.join("config");
            touch(&path, "");
            std::fs::write(&path, bytes).unwrap();
            let shown = String::from_utf8_lossy(bytes);
            assert!(merge_file(format, &path, &new).is_err(), "{shown}");
            assert!(
                remove_file(format, &path, SERVER_KEY).is_err(),
                "{format:?} {shown}"
            );
            assert!(
                matches!(
                    inspect_status(format, &path, &new),
                    ClientStatus::ConfigError(_)
                ),
                "{shown}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{shown}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn a_config_that_cant_be_saved_stays_whole_and_a_linked_one_stays_a_link() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_root("save");
        for (ix, (format, raw)) in configs().into_iter().enumerate() {
            let path = root.join(format!("held-{ix}")).join("config");
            touch(&path, raw);
            // Another program holds the file so that it can be read but not
            // replaced.
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap();
            assert!(merge_file(format, &path, &entry("f.exe")).is_err());
            drop(held);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
            let beside = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
            assert_eq!(beside, 1, "no temporary file stays");

            let link = root.join(format!("link-{ix}"));
            if std::os::windows::fs::symlink_file(&path, &link).is_err() {
                // Windows makes links only with Developer Mode or as admin.
                eprintln!("skipped: this account can't make symbolic links");
                continue;
            }
            let is_link = || {
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            };
            merge_file(format, &link, &entry("f.exe")).unwrap();
            assert!(is_link());
            assert!(read_entry(format, &path).unwrap().is_some());
            remove_file(format, &link, SERVER_KEY).unwrap();
            assert!(is_link());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_older_connection_code_comes_out_of_the_settings_env() {
        let dir = temp_root("code-env");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let code = "a".repeat(64);
        // A file an older Flumen made for the code alone goes.
        std::fs::write(
            &path,
            json!({ "env": { CODE_ENV: code, MADE_ENV: "file" } }).to_string(),
        )
        .unwrap();
        remove_code_env(&path).unwrap();
        assert!(!path.exists());
        // A file that was there but empty is empty again, not gone.
        std::fs::write(
            &path,
            json!({ "env": { CODE_ENV: code, MADE_ENV: "empty" } }).to_string(),
        )
        .unwrap();
        remove_code_env(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        // An `env` it added goes with the code; the rest stays.
        std::fs::write(
            &path,
            json!({ "model": "opus", "env": { CODE_ENV: code, MADE_ENV: "env" } }).to_string(),
        )
        .unwrap();
        remove_code_env(&path).unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back, json!({ "model": "opus" }));
        // The user's own settings and variables stay, in their order.
        let mine = "{\n  \"permissions\": {\"allow\": [\"Bash(flumen:*)\"]},\n  \"env\": {\"MY_VAR\": \"1\", \"FLUMEN_CONNECTION\": \"x\"},\n  \"model\": \"opus\"\n}\n";
        std::fs::write(&path, mine).unwrap();
        remove_code_env(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.find("permissions").unwrap() < written.find("model").unwrap());
        assert!(written.contains("MY_VAR") && !written.contains(CODE_ENV));
        // A file without a code, or with broken JSON, is left as it is.
        std::fs::write(&path, "{ \"model\": 1 }").unwrap();
        remove_code_env(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ \"model\": 1 }");
        std::fs::write(&path, "{ nope").unwrap();
        assert!(remove_code_env(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ nope");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_bridge_entry_needs_an_update() {
        let old = "[mcp_servers.flumen]\ncommand = \"C:\\\\Flumen\\\\flumen-mcp.exe\"\n";
        let found = toml_entry(SERVER_KEY, old).unwrap();
        assert!(found.args.is_empty(), "the old bridge took no arguments");
        let updated = merge_toml_str(old, &entry(r"C:\Flumen\flumen.exe")).unwrap();
        assert_eq!(
            toml_entry(SERVER_KEY, &updated),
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
        assert!(toml_entry(LEGACY_SERVER_KEY, toml).is_some_and(|e| is_legacy_entry(&e)));
        let without = removed_toml(LEGACY_SERVER_KEY, toml).unwrap();
        assert!(!without.contains("mcp_servers.focus") && without.contains("[mcp_servers.flumen]"));
        let json =
            r#"{"mcpServers":{"focus":{"command":"focus.exe"},"flumen":{"command":"flumen.exe"}}}"#;
        let val: Value = serde_json::from_str(
            &remove_json_str(ConfigFormat::McpServersJson, LEGACY_SERVER_KEY, json)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            val["mcpServers"].get("focus").is_none() && val["mcpServers"].get("flumen").is_some()
        );
        let open = r#"{"mcp":{"focus":{"type":"local","command":["focus.exe","--mcp"]}}}"#;
        assert!(
            read_json_entry(ConfigFormat::OpenCodeJson, LEGACY_SERVER_KEY, open)
                .unwrap()
                .is_some_and(|e| is_legacy_entry(&e))
        );
        let vscode = r#"{"servers":{"focus":{"type":"stdio","command":"focus.exe"}}}"#;
        assert!(
            remove_json_str(ConfigFormat::VsCodeJson, LEGACY_SERVER_KEY, vscode)
                .unwrap()
                .is_some()
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn path_comparison_handles_slashes_and_case() {
        let a = r"C:\Users\Someone\AppData\Local\Programs\Flumen\flumen.exe";
        let b = "c:/users/someone/appdata/local/programs/flumen/flumen.exe";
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
        let merged = merge_json_str(ConfigFormat::OpenCodeJson, existing, &entry(exe)).unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["model"], "anthropic/claude-sonnet-4-5");
        assert_eq!(val["mcp"]["github"]["type"], "remote");
        assert_eq!(val["mcp"]["flumen"]["type"], "local");
        assert_eq!(val["mcp"]["flumen"]["command"], json!([exe, "--mcp"]));
        assert_eq!(val["mcp"]["flumen"]["enabled"], json!(true));
        assert_eq!(
            read_json_entry(ConfigFormat::OpenCodeJson, SERVER_KEY, &merged).unwrap(),
            Some(entry(exe))
        );

        let removed = remove_json_str(ConfigFormat::OpenCodeJson, SERVER_KEY, &merged)
            .unwrap()
            .unwrap();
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

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn claude_desktop_config_is_found_where_each_install_keeps_it() {
        let root = temp_root("claude-desktop");
        let dirs = EnvDirs::for_test(&root);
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
        assert!(merge_file(ConfigFormat::CodexToml, &path, &entry(r"D:\F\flumen.exe")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), multi, "left alone");
        // A config that already holds Flumen's entry, in the app's own
        // layout, isn't written again.
        let json = root.join("mcp.json");
        let compact =
            r#"{"mcpServers":{"flumen":{"command":"C:\\F\\flumen.exe","args":["--mcp"]}},"x":1}"#;
        touch(&json, compact);
        merge_file(
            ConfigFormat::McpServersJson,
            &json,
            &entry(r"C:\F\flumen.exe"),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&json).unwrap(), compact);
        merge_file(
            ConfigFormat::McpServersJson,
            &json,
            &entry(r"D:\F\flumen.exe"),
        )
        .unwrap();
        assert_ne!(std::fs::read_to_string(&json).unwrap(), compact);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn vscode_merge_uses_servers_with_stdio_and_keeps_the_rest() {
        let existing =
            r#"{"inputs":[{"id":"x"}],"servers":{"github":{"type":"http","url":"https://x"}}}"#;
        let merged = merge_json_str(
            ConfigFormat::VsCodeJson,
            existing,
            &entry(r"C:\F\flumen.exe"),
        )
        .unwrap();
        let val: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(val["inputs"][0]["id"], "x");
        assert_eq!(val["servers"]["github"]["type"], "http");
        assert_eq!(val["servers"]["flumen"]["type"], "stdio");
        assert_eq!(
            read_json_entry(ConfigFormat::VsCodeJson, SERVER_KEY, &merged).unwrap(),
            Some(entry(r"C:\F\flumen.exe"))
        );
        let removed = remove_json_str(ConfigFormat::VsCodeJson, SERVER_KEY, &merged)
            .unwrap()
            .unwrap();
        let val: Value = serde_json::from_str(&removed).unwrap();
        assert!(val["servers"].get("flumen").is_none());
        assert_eq!(val["servers"]["github"]["type"], "http");
        assert!(merge_json_str(ConfigFormat::VsCodeJson, "[1]", &entry("f")).is_err());
    }

    #[cfg(not(target_os = "macos"))]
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
        let dirs = EnvDirs::for_test(&root);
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
            "Terminal app and Claude app’s Code tab"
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

        // An older MCP entry, without `--app`, asks for an update.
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
