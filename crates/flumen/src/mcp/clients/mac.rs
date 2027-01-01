//! How the AI apps are found on a Mac. An app with a window is asked of
//! macOS by its id, which finds it in any folder and under any name. A
//! terminal app is looked for on the `PATH` and in the folders its installer
//! uses, since an app opened from Finder gets a `PATH` of the system's own
//! folders only.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::{ClientKind, EnvDirs, Surface};
use crate::platform;

const CLAUDE: &str = "com.anthropic.claudefordesktop";
/// Codex's own app, and the ChatGPT app that holds it now. The ChatGPT app
/// from before, without Codex, has another id.
const CODEX: &str = "com.openai.codex";
const ANTIGRAVITY: &str = "com.google.antigravity";
const ANTIGRAVITY_IDE: &str = "com.google.antigravity-ide";
const CURSOR: &str = "com.todesktop.230313mzl4w4u92";
/// Windsurf, and Devin for Desktop, which kept its id.
const WINDSURF: &str = "com.exafunction.windsurf";
const OPENCODE: &str = "ai.opencode.desktop";
const T3_CODE: &str = "com.t3tools.t3code";

const APPS: [&str; 8] = [
    CLAUDE,
    CODEX,
    ANTIGRAVITY,
    ANTIGRAVITY_IDE,
    CURSOR,
    WINDSURF,
    OPENCODE,
    T3_CODE,
];

/// Where Homebrew and MacPorts put terminal apps, and installers that ask
/// for a password.
const SHARED_FOLDERS: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"];

/// Where the apps' own installers, and the tools people install them with,
/// put them in the home folder.
const HOME_FOLDERS: [&str; 15] = [
    ".local/bin",
    "bin",
    ".claude/local",
    ".opencode/bin",
    ".npm-global/bin",
    ".bun/bin",
    ".deno/bin",
    ".yarn/bin",
    "Library/pnpm",
    "Library/pnpm/bin",
    ".volta/bin",
    ".asdf/shims",
    ".local/share/mise/shims",
    ".nix-profile/bin",
    ".codeium/windsurf/bin",
];

/// Tools with a folder for each version of Node: the folder that holds them,
/// and where programs are in each.
const PER_VERSION: [(&str, &str); 3] = [
    (".nvm/versions/node", "bin"),
    (".local/share/fnm/node-versions", "installation/bin"),
    (
        "Library/Application Support/fnm/node-versions",
        "installation/bin",
    ),
];

fn usual_folders(home: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = SHARED_FOLDERS.iter().map(PathBuf::from).collect();
    folders.extend(HOME_FOLDERS.iter().map(|folder| home.join(folder)));
    for (versions, programs) in PER_VERSION {
        folders.extend(
            EnvDirs::dirs_starting(Some(home.join(versions)), "")
                .into_iter()
                .map(|version| version.join(programs)),
        );
    }
    folders
}

impl EnvDirs {
    pub fn from_system() -> EnvDirs {
        let home = std::env::home_dir();
        let mut path_dirs = platform::user_path();
        path_dirs.extend(home.iter().flat_map(|home| usual_folders(home)));
        EnvDirs {
            appdata: home.as_ref().map(|h| h.join("Library/Application Support")),
            home,
            local_appdata: None,
            path_dirs,
            apps: APPS
                .into_iter()
                .flat_map(|id| {
                    let found = platform::apps_with_id(id);
                    found.into_iter().map(move |app| (id, app))
                })
                .collect(),
        }
    }

    /// Whether `name` is a program in one of the `PATH`'s folders.
    pub(super) fn on_path(&self, name: &str) -> bool {
        self.path_dirs.iter().any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        })
    }

    fn has_app(&self, id: &str) -> bool {
        self.apps.iter().any(|(found, _)| *found == id)
    }

    pub(super) fn has_t3_app(&self) -> bool {
        self.has_app(T3_CODE)
    }

    /// Whether Devin for Desktop is installed. Only its name tells it from
    /// the Windsurf it was.
    pub(super) fn has_devin_app(&self) -> bool {
        self.apps.iter().any(|(id, app)| {
            *id == WINDSURF
                && app
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("Devin"))
        })
    }

    /// Installs `kinds` as their own installers do, for a test.
    #[cfg(test)]
    pub fn with(mut self, kinds: &[ClientKind]) -> EnvDirs {
        for kind in kinds {
            let program = match kind {
                ClientKind::ClaudeCode => "claude",
                ClientKind::Codex => "codex",
                ClientKind::GeminiCli => "gemini",
                ClientKind::OpenCode => "opencode",
                ClientKind::Pi => "pi",
                ClientKind::ClaudeDesktop => {
                    self.apps.push((CLAUDE, "/Applications/Claude.app".into()));
                    continue;
                }
                ClientKind::Antigravity => {
                    let app = "/Applications/Antigravity.app".into();
                    self.apps.push((ANTIGRAVITY, app));
                    continue;
                }
                ClientKind::Windsurf => {
                    let app = "/Applications/Windsurf.app".into();
                    self.apps.push((WINDSURF, app));
                    continue;
                }
                ClientKind::Cursor | ClientKind::Copilot => unreachable!("no test needs it"),
            };
            put_program(&self.path_dirs[0].join(program), 0o755);
        }
        self
    }
}

/// The programs of `kind` installed here, apart from T3 Code, in the order
/// its description names them.
pub(super) fn surfaces(kind: ClientKind, dirs: &EnvDirs) -> Vec<Surface> {
    let found = match kind {
        ClientKind::ClaudeCode => vec![
            (Surface::Cli, dirs.on_path("claude")),
            (Surface::Desktop, dirs.has_app(CLAUDE)),
            (Surface::Ide, dirs.has_extension("anthropic.claude-code")),
        ],
        ClientKind::ClaudeDesktop => vec![(Surface::Desktop, dirs.has_app(CLAUDE))],
        ClientKind::Codex => vec![
            (Surface::Cli, dirs.on_path("codex")),
            (Surface::Desktop, dirs.has_app(CODEX)),
            (Surface::Ide, dirs.has_extension("openai.chatgpt")),
        ],
        ClientKind::Antigravity => vec![
            (
                Surface::Desktop,
                dirs.has_app(ANTIGRAVITY) || dirs.has_app(ANTIGRAVITY_IDE),
            ),
            (Surface::Cli, dirs.on_path("agy")),
        ],
        ClientKind::GeminiCli => vec![(Surface::Cli, dirs.on_path("gemini"))],
        ClientKind::OpenCode => vec![
            (Surface::Cli, dirs.on_path("opencode")),
            (Surface::Desktop, dirs.has_app(OPENCODE)),
        ],
        ClientKind::Pi => vec![(Surface::Cli, dirs.on_path("pi"))],
        ClientKind::Cursor => vec![(
            Surface::Desktop,
            dirs.has_app(CURSOR) || dirs.on_path("cursor"),
        )],
        ClientKind::Windsurf => vec![(
            Surface::Desktop,
            dirs.has_app(WINDSURF) || dirs.on_path("windsurf") || dirs.on_path("devin"),
        )],
        ClientKind::Copilot => vec![(Surface::Ide, dirs.has_copilot())],
    };
    found
        .into_iter()
        .filter_map(|(surface, yes)| yes.then_some(surface))
        .collect()
}

#[cfg(test)]
fn put_program(path: &Path, mode: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("flumen-mac-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        root
    }

    fn detect(dirs: &EnvDirs, settings: &McpSettings) -> Vec<DetectedClient> {
        let command = McpCommand {
            exe: "/Applications/Flumen.app/Contents/MacOS/Flumen".into(),
            args: vec!["--mcp".into()],
        };
        detect_clients_in(dirs, &command, settings)
    }

    /// As on a Mac, where `appdata` is in the home folder.
    fn dirs(root: &Path) -> EnvDirs {
        let mut dirs = EnvDirs::for_test(root);
        dirs.appdata = Some(root.join("home/Library/Application Support"));
        dirs.local_appdata = None;
        dirs
    }

    #[test]
    fn every_app_on_a_mac_is_found_with_its_own_files() {
        let root = root("detect");
        let home = root.join("home");
        let mut dirs = dirs(&root).with(&[
            ClientKind::ClaudeCode,
            ClientKind::ClaudeDesktop,
            ClientKind::Codex,
            ClientKind::GeminiCli,
            ClientKind::Pi,
        ]);
        for (id, app) in [
            (CODEX, "ChatGPT.app"),
            (ANTIGRAVITY_IDE, "Antigravity IDE.app"),
            (CURSOR, "Another name.app"),
            (OPENCODE, "OpenCode.app"),
            (T3_CODE, "T3 Code (Nightly).app"),
        ] {
            dirs.apps.push((id, Path::new("/Applications").join(app)));
        }
        std::fs::create_dir_all(home.join(".vscode/extensions/github.copilot-chat-1.0")).unwrap();
        std::fs::create_dir_all(home.join(".t3/userdata")).unwrap();
        // A folder Windsurf left behind is no Windsurf.
        std::fs::create_dir_all(home.join(".codeium/windsurf")).unwrap();

        let found = detect(&dirs, &McpSettings::default());
        let seen: Vec<(ClientKind, String, WayIn, String)> = found
            .iter()
            .map(|app| (app.kind, app.detail(), app.way, app.files_for(app.way)))
            .collect();
        let want = [
            (
                ClientKind::ClaudeCode,
                "Terminal app, Claude app’s Code tab, and T3 Code",
                WayIn::Command,
                "Writes ~/.claude/skills/flumen, ~/.claude/CLAUDE.md",
            ),
            (
                ClientKind::ClaudeDesktop,
                "Chat tab",
                WayIn::Mcp,
                "Writes ~/Library/Application Support/Claude/claude_desktop_config.json",
            ),
            (
                ClientKind::Codex,
                "Terminal app, desktop app, and T3 Code",
                WayIn::Mcp,
                "Writes ~/.agents/skills/flumen, ~/.codex/config.toml",
            ),
            (
                ClientKind::Antigravity,
                "Desktop IDE and T3 Code",
                WayIn::Mcp,
                "Writes ~/.gemini/config/skills/flumen, ~/.gemini/config/mcp_config.json",
            ),
            (
                ClientKind::GeminiCli,
                "Terminal app",
                WayIn::Command,
                "Writes ~/.gemini/skills/flumen, ~/.gemini/GEMINI.md",
            ),
            (
                ClientKind::OpenCode,
                "Desktop app and T3 Code",
                WayIn::Command,
                "Writes ~/.config/opencode/skills/flumen, ~/.config/opencode/AGENTS.md",
            ),
            (
                ClientKind::Pi,
                "Terminal app and T3 Code",
                WayIn::Command,
                "Writes ~/.pi/agent/skills/flumen, ~/.pi/agent/AGENTS.md",
            ),
            (
                ClientKind::Cursor,
                "Editor",
                WayIn::Mcp,
                "Writes ~/.cursor/skills/flumen, ~/.cursor/mcp.json",
            ),
            (
                ClientKind::Copilot,
                "VS Code extension",
                WayIn::Command,
                "Writes ~/.copilot/skills/flumen, ~/.copilot/instructions/flumen.instructions.md",
            ),
        ]
        .map(|(kind, what, way, files)| (kind, what.to_owned(), way, files.to_owned()));
        assert_eq!(seen, want);
        assert_eq!(
            files_of(ClientKind::Copilot, &dirs).unwrap().mcp_configs,
            [home.join("Library/Application Support/Code/User/mcp.json")]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_devin_app_gets_devins_files_and_a_windsurf_one_windsurfs() {
        let root = root("devin");
        let skills = |app: &str| {
            let mut dirs = dirs(&root);
            dirs.apps.push((WINDSURF, app.into()));
            let found = detect(&dirs, &McpSettings::default());
            assert_eq!(found.len(), 1);
            found[0].short(found[0].files.skills_dir.as_deref().unwrap())
        };
        assert_eq!(
            skills("/Applications/Windsurf.app"),
            "~/.codeium/windsurf/skills"
        );
        assert_eq!(skills("/Applications/Devin.app"), "~/.config/devin/skills");
        assert_eq!(
            skills("/Applications/Devin - Next.app"),
            "~/.config/devin/skills"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_terminal_app_is_found_where_its_installer_puts_it() {
        let root = root("folders");
        let home = root.join("home");
        let found = |program: &str| {
            let mut dirs = dirs(&root);
            dirs.path_dirs = usual_folders(&home);
            // What this Mac itself has.
            dirs.path_dirs.retain(|folder| folder.starts_with(&home));
            dirs.on_path(program)
        };
        for (program, folder) in [
            ("claude", ".local/bin"),
            ("opencode", ".opencode/bin"),
            ("codex", ".nvm/versions/node/v24.1.0/bin"),
            (
                "gemini",
                "Library/Application Support/fnm/node-versions/v22.3.0/installation/bin",
            ),
        ] {
            assert!(!found(program), "{program}");
            put_program(&home.join(folder).join(program), 0o755);
            assert!(found(program), "{program}");
        }
        // A file that can't run, and a folder, aren't programs.
        put_program(&home.join("bin/pi"), 0o644);
        std::fs::create_dir_all(home.join("bin/agy")).unwrap();
        assert!(!found("pi") && !found("agy"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An AI app's config can hold keys, so it is often for its owner alone.
    #[test]
    fn a_private_config_stays_private_and_a_linked_one_stays_a_link() {
        let root = root("private");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let entry = Entry {
            command: "/Applications/Flumen.app/Contents/MacOS/Flumen".into(),
            args: vec!["--mcp".into()],
        };
        let real = root.join("dotfiles/claude.json");
        let raw = "{\n  \"key\": \"secret\",\n  \"mcpServers\": {\n    \"mine\": {}\n  }\n}\n";
        put_program(&real, 0o600);
        std::fs::write(&real, raw).unwrap();
        let link = root.join("home/.claude.json");
        std::os::unix::fs::symlink("../dotfiles/claude.json", &link).unwrap();
        let format = ConfigFormat::McpServersJson;

        merge_file(format, &link, &entry).unwrap();
        assert_eq!(read_entry(format, &real).unwrap(), Some(entry.clone()));
        assert_eq!(mode(&real), 0o600);
        remove_file(format, &link, SERVER_KEY).unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), raw);
        assert_eq!(mode(&real), 0o600);
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            Path::new("../dotfiles/claude.json")
        );

        // One the person made read-only is left alone, and said.
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(merge_file(format, &link, &entry).is_err());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), raw);
        let left = std::fs::read_dir(real.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1, "no temporary file stays");

        // The instructions are saved by the same rule.
        let rules = root.join("home/.claude/CLAUDE.md");
        put_program(&rules, 0o600);
        super::super::super::block::upsert_file(&rules, "Use Flumen.").unwrap();
        assert_eq!(mode(&rules), 0o600);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_backslash_is_part_of_a_name_on_a_mac() {
        let app = "/Applications/Flumen.app/Contents/MacOS/Flumen";
        assert!(same_command_path(app, app));
        assert!(!same_command_path("/a/b", "/a\\b"));
        assert!(!same_command_path("/a/b", "/A/b"));
    }
}
