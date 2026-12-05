//! Which AI app started the `flumen` command, for note history: the
//! markers each app sets in its shell commands' environment first, then the
//! names of the command's parent processes, else a plain terminal. And
//! every app either names ([`found`]): a command one app runs inside another
//! (Claude Code's shell running `codex exec`) carries both apps' markers,
//! and Flumen holds it to the strictest of their connections.
//!
//! The markers, as each app's docs or source showed on 2026-11-26:
//! - `AI_AGENT`: the shared convention (std-env, Vercel's detect-agent);
//!   Claude Code sets it to `claude-code_<version>_agent`.
//! - Claude Code: `CLAUDECODE=1` (also `CLAUDE_CODE`).
//! - Antigravity: `ANTIGRAVITY_AGENT` in its agent's terminals.
//! - Gemini CLI: `GEMINI_CLI=1` in the commands it runs.
//! - Codex: `CODEX_SANDBOX`, `CODEX_SANDBOX_NETWORK_DISABLED`, `CODEX_THREAD_ID`,
//!   or `CODEX_CI` (not `CODEX_HOME`, which people set in their own shells).
//! - OpenCode: `OPENCODE=1` or `OPENCODE_CLIENT`.
//! - Cursor: `CURSOR_AGENT` or `CURSOR_TRACE_ID`. GitHub Copilot: `COPILOT_AGENT`,
//!   `COPILOT_CLI`, or `COPILOT_MODEL`. Pi: its `.pi\agent` folder on `PATH`.
//! - Windsurf sets nothing known, so only its process name finds it.

/// Every app key Flumen knows, with the name note history shows.
pub const APPS: &[(&str, &str)] = &[
    ("claude", "Claude Code"),
    ("claude-desktop", "Claude"),
    ("codex", "Codex"),
    ("antigravity", "Antigravity"),
    ("opencode", "OpenCode"),
    ("pi", "Pi"),
    ("cursor", "Cursor"),
    ("windsurf", "Windsurf"),
    ("gemini-cli", "Gemini CLI"),
    ("copilot", "GitHub Copilot"),
    ("terminal", "Terminal"),
    ("unknown", "AI app"),
];

/// The display name for an app key, or `None` for a key Flumen doesn't know.
pub fn app_name(key: &str) -> Option<&'static str> {
    APPS.iter().find(|(k, _)| *k == key).map(|(_, name)| *name)
}

/// The app key for this run: `env` reads one environment variable and
/// `parents` holds the parent processes' file names, nearest first.
pub fn detect(env: &dyn Fn(&str) -> Option<String>, parents: &[String]) -> &'static str {
    env_apps(env)
        .first()
        .copied()
        .or_else(|| parents.iter().find_map(|name| from_process(name)))
        .unwrap_or("terminal")
}

/// Every app this run's environment markers name, then every app among its
/// parent processes, each once, in that order. An app run from another
/// app's shell inherits that app's markers and has it among its parents,
/// so both are here.
pub fn found(env: &dyn Fn(&str) -> Option<String>, parents: &[String]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    let from_parents = parents.iter().filter_map(|name| from_process(name));
    for app in env_apps(env).into_iter().chain(from_parents) {
        if !out.contains(&app) {
            out.push(app);
        }
    }
    out
}

/// The `client` the command sends with every request: the app it runs as
/// (`app`), every app it found (`found`), the folder it works in, and the
/// connection code its app's config gave it, which alone proves the app.
pub fn command_client(
    app: &str,
    found: &[&str],
    cwd: Option<&std::path::Path>,
    code: Option<&str>,
) -> serde_json::Value {
    let mut client = serde_json::json!({
        "app": app,
        "app_name": app_name(app).unwrap_or("AI app"),
        "via": "command",
        "cwd": cwd.map(|p| p.to_string_lossy().into_owned()),
        "apps": found,
    });
    if let Some(code) = code.map(str::trim).filter(|code| !code.is_empty()) {
        client["connection"] = serde_json::json!(code);
    }
    client
}

/// The apps whose markers the environment holds, the shared convention
/// first.
fn env_apps(env: &dyn Fn(&str) -> Option<String>) -> Vec<&'static str> {
    let set = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
    let is_one = |name: &str| env(name).is_some_and(|v| v.trim() == "1");
    let mut out = Vec::new();
    if let Some(app) = env("AI_AGENT").and_then(|v| from_ai_agent(&v)) {
        out.push(app);
    }
    let codex = [
        "CODEX_SANDBOX",
        "CODEX_SANDBOX_NETWORK_DISABLED",
        "CODEX_THREAD_ID",
        "CODEX_CI",
    ];
    let pi_on_path = env("PATH").is_some_and(|path| {
        let path = path.to_lowercase();
        path.contains(r".pi\agent") || path.contains(".pi/agent")
    });
    let markers = [
        ("claude", set("CLAUDECODE") || set("CLAUDE_CODE")),
        ("antigravity", set("ANTIGRAVITY_AGENT")),
        ("gemini-cli", set("GEMINI_CLI")),
        ("codex", codex.iter().any(|name| set(name))),
        ("opencode", is_one("OPENCODE") || set("OPENCODE_CLIENT")),
        ("cursor", set("CURSOR_AGENT") || set("CURSOR_TRACE_ID")),
        (
            "copilot",
            set("COPILOT_AGENT") || set("COPILOT_CLI") || set("COPILOT_MODEL"),
        ),
        ("pi", pi_on_path),
    ];
    for (app, on) in markers {
        if on && !out.contains(&app) {
            out.push(app);
        }
    }
    out
}

/// `AI_AGENT` names the agent in its own words, such as
/// `claude-code_2-1-332_agent` or `github_copilot_vscode_agent`.
fn from_ai_agent(value: &str) -> Option<&'static str> {
    let v = value.trim().to_lowercase();
    let found = [
        ("claude", "claude"),
        ("antigravity", "antigravity"),
        ("gemini", "gemini-cli"),
        ("codex", "codex"),
        ("opencode", "opencode"),
        ("cursor", "cursor"),
        ("windsurf", "windsurf"),
        ("copilot", "copilot"),
    ]
    .into_iter()
    .find(|(word, _)| v.contains(word))
    .map(|(_, app)| app);
    found.or_else(|| (v == "pi" || v.starts_with("pi-") || v.starts_with("pi_")).then_some("pi"))
}

/// A parent process's file name, such as `Codex.exe`.
fn from_process(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    Some(match stem {
        "claude" => "claude",
        "codex" => "codex",
        "antigravity" | "agy" => "antigravity",
        "opencode" => "opencode",
        "gemini" => "gemini-cli",
        "cursor" | "cursor-agent" => "cursor",
        "windsurf" => "windsurf",
        "code" | "code - insiders" => "copilot",
        "pi" => "pi",
        _ => return None,
    })
}

/// The file names of this process's parents, nearest first, read from a
/// snapshot of the running processes.
pub fn parent_process_names() -> Vec<String> {
    use std::collections::HashMap;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let mut table: HashMap<u32, (u32, String)> = HashMap::new();
    // SAFETY: the snapshot handle is closed below; each entry is a plain
    // struct the calls fill in, with its size set as they require.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            table.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    parent_chain(std::process::id(), &table)
}

/// Walks up from `pid`, at most 32 steps, stopping at a loop (a parent id
/// that Windows has since given to another process can make one).
fn parent_chain(pid: u32, table: &std::collections::HashMap<u32, (u32, String)>) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = std::collections::HashSet::from([pid]);
    let mut current = pid;
    for _ in 0..32 {
        let Some((parent, _)) = table.get(&current) else {
            break;
        };
        let parent = *parent;
        if parent == 0 || !seen.insert(parent) {
            break;
        }
        let Some((_, name)) = table.get(&parent) else {
            break;
        };
        names.push(name.clone());
        current = parent;
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn markers_name_each_app() {
        let cases: &[(&[(&str, &str)], &str)] = &[
            (&[("CLAUDECODE", "1")], "claude"),
            (&[("AI_AGENT", "claude-code_2-1-332_agent")], "claude"),
            (&[("ANTIGRAVITY_AGENT", "1")], "antigravity"),
            (&[("GEMINI_CLI", "1")], "gemini-cli"),
            (&[("CODEX_SANDBOX", "seatbelt")], "codex"),
            (&[("CODEX_THREAD_ID", "abc")], "codex"),
            (&[("CODEX_SANDBOX_NETWORK_DISABLED", "1")], "codex"),
            (&[("OPENCODE", "1")], "opencode"),
            (&[("OPENCODE_CLIENT", "cli")], "opencode"),
            (&[("CURSOR_AGENT", "1")], "cursor"),
            (&[("COPILOT_CLI", "1")], "copilot"),
            (&[("AI_AGENT", "github_copilot_vscode_agent")], "copilot"),
            (&[("PATH", r"C:\Windows;C:\Users\me\.pi\agent\bin")], "pi"),
        ];
        for (env, app) in cases {
            assert_eq!(detect(&env_of(env), &[]), *app, "{env:?}");
        }
    }

    #[test]
    fn settings_people_set_themselves_are_not_markers() {
        let env = env_of(&[
            ("CODEX_HOME", r"C:\Users\me\.codex"),
            ("OPENCODE", "0"),
            ("CLAUDECODE", ""),
            ("AI_AGENT", "something-else"),
            ("PATH", r"C:\Windows"),
        ]);
        assert_eq!(detect(&env, &[]), "terminal");
    }

    #[test]
    fn the_shared_convention_comes_first() {
        let env = env_of(&[("AI_AGENT", "codex"), ("CLAUDECODE", "1")]);
        assert_eq!(detect(&env, &[]), "codex");
        assert_eq!(from_ai_agent("pi"), Some("pi"));
        assert_eq!(from_ai_agent("pipeline"), None);
    }

    #[test]
    fn an_app_run_inside_another_finds_both() {
        // Claude Code's shell runs `codex exec`, whose shell runs the
        // command: Claude Code's markers and code come down to it.
        let env = env_of(&[
            ("AI_AGENT", "claude-code_2-1-332_agent"),
            ("CLAUDECODE", "1"),
            ("CODEX_THREAD_ID", "abc"),
        ]);
        let parents = names(&["pwsh.exe", "codex.exe", "pwsh.exe", "claude.exe"]);
        assert_eq!(detect(&env, &parents), "claude");
        assert_eq!(found(&env, &parents), ["claude", "codex"]);
        // Only a parent names the other one.
        let env = env_of(&[("CLAUDECODE", "1")]);
        assert_eq!(found(&env, &parents), ["claude", "codex"]);
        assert_eq!(found(&env_of(&[]), &[]), Vec::<&str>::new());
        let client = command_client(
            "claude",
            &["claude", "codex"],
            Some(std::path::Path::new(r"C:\Work\x")),
            Some(" code "),
        );
        assert_eq!(client["apps"], serde_json::json!(["claude", "codex"]));
        assert_eq!(client["connection"], "code");
        assert_eq!(client["app_name"], "Claude Code");
        assert_eq!(client["via"], "command");
        assert!(
            command_client("terminal", &[], None, Some("  "))
                .get("connection")
                .is_none()
        );
    }

    #[test]
    fn parent_processes_when_no_marker() {
        let none = env_of(&[]);
        assert_eq!(
            detect(
                &none,
                &names(&["pwsh.exe", "bash.exe", "Codex.exe", "explorer.exe"])
            ),
            "codex"
        );
        assert_eq!(
            detect(&none, &names(&["cmd.exe", "Windsurf.exe"])),
            "windsurf"
        );
        assert_eq!(detect(&none, &names(&["Antigravity.exe"])), "antigravity");
        assert_eq!(detect(&none, &names(&["node.exe", "Code.exe"])), "copilot");
        assert_eq!(detect(&none, &names(&["claude.exe"])), "claude");
        assert_eq!(
            detect(&none, &names(&["opencode.exe", "Code.exe"])),
            "opencode",
            "nearest wins"
        );
        assert_eq!(
            detect(&none, &names(&["pwsh.exe", "WindowsTerminal.exe"])),
            "terminal"
        );
        let marker = env_of(&[("GEMINI_CLI", "1")]);
        assert_eq!(
            detect(&marker, &names(&["Code.exe"])),
            "gemini-cli",
            "markers first"
        );
    }

    #[test]
    fn the_parent_walk_stops_at_loops_and_gaps() {
        let mut table = HashMap::new();
        table.insert(10, (20, "flumen-cli.exe".to_string()));
        table.insert(20, (30, "pwsh.exe".to_string()));
        table.insert(30, (20, "Codex.exe".to_string()));
        assert_eq!(parent_chain(10, &table), names(&["pwsh.exe", "Codex.exe"]));
        table.insert(30, (99, "Codex.exe".to_string()));
        assert_eq!(parent_chain(10, &table), names(&["pwsh.exe", "Codex.exe"]));
        assert!(parent_chain(5, &table).is_empty());
        // A real walk runs and stops.
        assert!(parent_process_names().len() <= 32);
    }

    #[test]
    fn every_key_has_a_name() {
        for key in [
            "claude",
            "codex",
            "antigravity",
            "gemini-cli",
            "terminal",
            "unknown",
        ] {
            assert!(app_name(key).is_some(), "{key}");
        }
        assert_eq!(app_name("claude"), Some("Claude Code"));
        assert_eq!(app_name("nope"), None);
    }
}
