//! `focus`: every Local AI tool as a command, for AI apps with a terminal.
//!
//! It asks Focus for `tools/list` over the same user-private named pipe the
//! MCP bridge uses, builds each tool's arguments from its schema, and sends
//! `tools/call`, so every tool is a command and `focus help` is always
//! current. Like the bridge, it starts Focus in the tray when Focus is
//! closed, and refuses without starting it when Local AI is off. Every
//! request carries a `client` object naming the app that ran the command.

mod args;
mod cli;
mod detect;
mod help;

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use focus_mcp::pipe::{
    MAX_FRAME_BYTES, PipeClient, local_ai_enabled, mcp_pipe_name, spawn_focus_in_tray,
};
use serde_json::{Value, json};

use crate::args::Files;
use crate::cli::{Command, Invocation};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Exit codes: done, the tool said error, a usage error, Focus out of reach.
const EXIT_OK: i32 = 0;
const EXIT_TOOL_ERROR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_UNREACHABLE: i32 = 3;

/// How long to wait for Focus's pipe after starting it in the tray.
const LAUNCH_WAIT: Duration = Duration::from_secs(15);
/// Windows' "all pipe instances are busy": Focus is up and serving someone else.
const ERROR_PIPE_BUSY: i32 = 231;

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(run(args));
}

fn run(args: Vec<OsString>) -> i32 {
    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut out = stdout.lock();
    let mut err = stderr.lock();
    let inv = match cli::parse(args) {
        Ok(inv) => inv,
        Err(msg) => return usage_error(&mut err, &msg),
    };
    if inv.command == Command::Version {
        let _ = writeln!(out, "focus {VERSION}");
        return EXIT_OK;
    }
    let Some(data_dir) = resolve_data_dir(
        inv.data_dir.clone(),
        std::env::var_os("FOCUS_DATA_DIR"),
        std::env::var_os("APPDATA"),
    ) else {
        return usage_error(&mut err, "APPDATA is not set, so pass --data-dir");
    };
    let app = match inv.app.as_deref() {
        Some(key) if detect::app_name(key).is_some() => key.to_owned(),
        Some(key) => {
            let keys: Vec<&str> = detect::APPS.iter().map(|(k, _)| *k).collect();
            return usage_error(
                &mut err,
                &format!(
                    "--app {key} isn't an app Focus knows; use one of {}",
                    keys.join(", ")
                ),
            );
        }
        None => detect::detect(
            &|name| std::env::var(name).ok(),
            &detect::parent_process_names(),
        )
        .to_owned(),
    };
    let client = client_envelope(&app, std::env::current_dir().ok().as_deref());
    let focus_exe = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(find_focus_app);
    let mut focus = PipeFocus::new(data_dir, focus_exe);
    let mut files = RealFiles::in_folder(std::env::current_dir().ok());
    let mut pictures = Pictures {
        out: inv.out.clone(),
        temp_dir: std::env::temp_dir(),
    };
    let code = execute(
        &inv,
        &mut focus,
        &client,
        &mut files,
        &mut pictures,
        &mut out,
        &mut err,
    );
    let _ = out.flush();
    code
}

fn usage_error(err: &mut dyn Write, msg: &str) -> i32 {
    let _ = writeln!(err, "focus: {msg}\nRun focus help for how to use it.");
    EXIT_USAGE
}

/// `--data-dir`, else `FOCUS_DATA_DIR`, else the app's own default folder.
fn resolve_data_dir(
    flag: Option<PathBuf>,
    env_dir: Option<OsString>,
    appdata: Option<OsString>,
) -> Option<PathBuf> {
    let dir = flag
        .or_else(|| env_dir.filter(|d| !d.is_empty()).map(PathBuf::from))
        .or_else(|| {
            appdata
                .filter(|a| !a.is_empty())
                .map(|a| PathBuf::from(a).join(data_folder_name()))
        })?;
    Some(std::path::absolute(&dir).unwrap_or(dir))
}

/// The same folder the app opens by default: `%APPDATA%\Focus` in the
/// installer's build (`scripts/build-installer.ps1` sets
/// `FOCUS_INSTALLER_BUILD=1`), `%APPDATA%\Focus-dev` in every other.
fn data_folder_name() -> &'static str {
    match option_env!("FOCUS_INSTALLER_BUILD") {
        Some("1") => "Focus",
        _ => "Focus-dev",
    }
}

/// Who is calling, sent with every request (see the M31 contract, section 2).
fn client_envelope(app: &str, cwd: Option<&Path>) -> Value {
    json!({
        "app": app,
        "app_name": detect::app_name(app).unwrap_or("AI app"),
        "via": "command",
        "cwd": cwd.map(|p| p.to_string_lossy().into_owned()),
    })
}

/// The Focus app to start in the tray: `..\focus.exe` from an installed
/// `bin\focus.exe`, or `focus.exe` beside this program in a dev build's
/// `target\release`. Never this program itself, which is also called
/// `focus.exe` once installed.
fn find_focus_app(own_exe: &Path) -> Option<PathBuf> {
    let dir = own_exe.parent()?;
    let mut candidates = Vec::new();
    if dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        && let Some(install) = dir.parent()
    {
        candidates.push(install.join("focus.exe"));
    }
    candidates.push(dir.join("focus.exe"));
    let own = std::fs::canonicalize(own_exe).ok();
    candidates.into_iter().find(|candidate| {
        candidate.is_file()
            && match (&own, std::fs::canonicalize(candidate).ok()) {
                (Some(own), Some(found)) => *own != found,
                _ => false,
            }
    })
}

/// Why a request didn't reach Focus.
#[derive(Debug)]
enum Reach {
    /// Local AI is off for this data folder; Focus was not started.
    Off,
    /// No Focus data folder is at this path; Focus was not started.
    NoDataFolder(PathBuf),
    /// Focus couldn't be started or reached.
    Unreachable(String),
    /// The request is over the pipe's 16 MB limit.
    TooBig,
}

/// One request to Focus and its reply, `{"ok": ..., "result" | "error"}`.
trait Focus {
    fn send(&mut self, request: &Value) -> Result<Value, Reach>;
}

/// Whether `dir` is a Focus data folder: Focus has run on it, so it holds
/// `focus.db`, or Settings saved its `mcp.json` there.
fn is_data_folder(dir: &Path) -> bool {
    dir.join("focus.db").is_file() || dir.join("mcp.json").is_file()
}

/// Focus over its named pipe, started in the tray when it is closed.
struct PipeFocus {
    data_dir: PathBuf,
    focus_exe: Option<PathBuf>,
    pipe_name: String,
}

impl PipeFocus {
    fn new(data_dir: PathBuf, focus_exe: Option<PathBuf>) -> PipeFocus {
        let pipe_name = mcp_pipe_name(&data_dir);
        PipeFocus {
            data_dir,
            focus_exe,
            pipe_name,
        }
    }

    fn connect(&self) -> Result<PipeClient, Reach> {
        match PipeClient::try_connect(&self.pipe_name, 500) {
            Ok(client) => return Ok(client),
            // Focus is running and busy with another app's call: wait for
            // it rather than start a second Focus.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                return PipeClient::wait_and_connect(&self.pipe_name, LAUNCH_WAIT)
                    .map_err(|e| Reach::Unreachable(format!("Focus stayed busy: {e}")));
            }
            Err(_) => {}
        }
        // Focus isn't listening. Check the folder is Focus's, and mcp.json,
        // before starting it.
        if !is_data_folder(&self.data_dir) {
            return Err(Reach::NoDataFolder(self.data_dir.clone()));
        }
        if !local_ai_enabled(&self.data_dir) {
            return Err(Reach::Off);
        }
        let Some(exe) = &self.focus_exe else {
            return Err(Reach::Unreachable(
                "Focus isn't running, and the Focus app isn't next to this command to start it. Start Focus, then try again".into(),
            ));
        };
        spawn_focus_in_tray(exe, &self.data_dir)
            .map_err(|e| Reach::Unreachable(format!("couldn't start Focus in the tray: {e}")))?;
        PipeClient::wait_and_connect(&self.pipe_name, LAUNCH_WAIT).map_err(|e| {
            Reach::Unreachable(format!(
                "Focus started but didn't answer within 15 seconds: {e}"
            ))
        })
    }
}

impl Focus for PipeFocus {
    fn send(&mut self, request: &Value) -> Result<Value, Reach> {
        let payload = serde_json::to_vec(request)
            .map_err(|e| Reach::Unreachable(format!("couldn't encode the request: {e}")))?;
        if payload.len() > MAX_FRAME_BYTES {
            return Err(Reach::TooBig);
        }
        let mut client = self.connect()?;
        let reply = client
            .round_trip(&payload)
            .map_err(|e| Reach::Unreachable(format!("the pipe to Focus broke: {e}")))?;
        serde_json::from_slice(&reply)
            .map_err(|e| Reach::Unreachable(format!("Focus sent a reply that isn't JSON: {e}")))
    }
}

/// `@file` and `@-` for real: at most 16 MB, UTF-8 text, stdin once. A
/// `.focus-` file in the shell's folder, where the skill has apps write
/// them, is deleted once the call is done, so the app needs no second
/// command (which an app that allows only `focus` would refuse).
#[derive(Default)]
struct RealFiles {
    stdin_read: bool,
    /// The shell's folder; with none, no file is ever deleted.
    cwd: Option<PathBuf>,
    handoff: Vec<PathBuf>,
}

impl RealFiles {
    fn in_folder(cwd: Option<PathBuf>) -> RealFiles {
        RealFiles {
            cwd: cwd.and_then(|dir| std::fs::canonicalize(dir).ok()),
            ..RealFiles::default()
        }
    }

    /// A `.focus-` file directly in the shell's folder.
    fn is_handoff(&self, source: &str, path: &Path) -> bool {
        let in_cwd = || {
            let parent = std::fs::canonicalize(path)
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            parent.is_some() && parent == self.cwd
        };
        self.cwd.is_some() && crate::args::is_handoff_file(source) && in_cwd()
    }
}

impl Files for RealFiles {
    fn finished(&mut self) {
        for path in self.handoff.drain(..) {
            // Only a plain file, as it was when it was read.
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    fn read_text(&mut self, source: &str) -> Result<String, String> {
        let limit = MAX_FRAME_BYTES as u64;
        let mut bytes = Vec::new();
        if source == "-" {
            if self.stdin_read {
                return Err("@- reads stdin, which can be read only once".into());
            }
            self.stdin_read = true;
            io::stdin()
                .lock()
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("couldn't read stdin: {e}"))?;
        } else {
            let path = Path::new(source);
            if path.is_dir() {
                return Err(format!("{source} is a folder, not a file"));
            }
            // Only a plain file: a device such as CON or a pipe would wait
            // for input that never comes. Checked again on the open file.
            let not_a_file = || format!("{source} isn't a plain file");
            match std::fs::metadata(path) {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => return Err(not_a_file()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Err(format!("couldn't read {source}: {e}"));
                }
                Err(_) => return Err(not_a_file()),
            }
            let file =
                std::fs::File::open(path).map_err(|e| format!("couldn't read {source}: {e}"))?;
            if !file.metadata().is_ok_and(|m| m.is_file()) {
                return Err(not_a_file());
            }
            file.take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("couldn't read {source}: {e}"))?;
            if self.is_handoff(source, path) {
                self.handoff.push(path.to_path_buf());
            }
        }
        if bytes.len() as u64 > limit {
            return Err(format!(
                "{source} is over 16 MB, more than Focus takes in one call"
            ));
        }
        let text = String::from_utf8(bytes).map_err(|_| format!("{source} isn't UTF-8 text"))?;
        Ok(text
            .strip_prefix('\u{feff}')
            .map(str::to_owned)
            .unwrap_or(text))
    }
}

/// Where the pictures in a reply go: `--out` (and `<name>-2.png` and so on
/// for more than one), else new files in the temp folder.
struct Pictures {
    out: Option<PathBuf>,
    temp_dir: PathBuf,
}

impl Pictures {
    fn save(&self, index: usize, mime: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        let ext = match mime {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "bin",
        };
        if let Some(out) = &self.out {
            let path = if index == 0 {
                out.clone()
            } else {
                let stem = out.file_stem().unwrap_or_default().to_string_lossy();
                let out_ext = out
                    .extension()
                    .map_or_else(|| ext.to_owned(), |e| e.to_string_lossy().into_owned());
                out.with_file_name(format!("{stem}-{}.{out_ext}", index + 1))
            };
            std::fs::write(&path, bytes)
                .map_err(|e| format!("couldn't save the picture to {}: {e}", path.display()))?;
            return Ok(path);
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = self.temp_dir.join(format!(
            "focus-picture-{stamp}-{}-{}.{ext}",
            std::process::id(),
            index + 1
        ));
        // A new file only, so nothing already there is overwritten.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| file.write_all(bytes))
            .map_err(|e| format!("couldn't save the picture to {}: {e}", path.display()))?;
        Ok(path)
    }
}

/// Runs one invocation against `focus` and gives the exit code.
fn execute(
    inv: &Invocation,
    focus: &mut dyn Focus,
    client: &Value,
    files: &mut dyn Files,
    pictures: &mut Pictures,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let tools = match list_tools(focus, client) {
        Ok(tools) => tools,
        Err((code, msg)) => {
            if inv.command == Command::Help(None) {
                let _ = writeln!(out, "{}\n\n{}", help::USAGE, help::OPTIONS);
            }
            let _ = writeln!(err, "focus: {msg}");
            return code;
        }
    };
    match &inv.command {
        Command::Version => {
            let _ = writeln!(out, "focus {VERSION}");
            EXIT_OK
        }
        Command::Help(None) => {
            let _ = write!(out, "{}", help::overview(&tools));
            EXIT_OK
        }
        Command::Help(Some(name)) => match find_tool(&tools, name) {
            Some(tool) => {
                let _ = write!(out, "{}", help::tool_help(tool));
                EXIT_OK
            }
            None => usage_error(err, &unknown_tool(&tools, name)),
        },
        Command::Tool { name, args } => {
            let Some(tool) = find_tool(&tools, name) else {
                return usage_error(err, &unknown_tool(&tools, name));
            };
            let arguments = match args::build(tool, args, files) {
                Ok(arguments) => arguments,
                Err(msg) => return usage_error(err, &msg),
            };
            let request = json!({
                "method": "tools/call",
                "params": { "name": tool["name"], "arguments": arguments },
                "client": client,
            });
            match focus.send(&request) {
                Ok(reply) if reply.get("ok").and_then(Value::as_bool) == Some(true) => {
                    let result = reply.get("result").cloned().unwrap_or_else(|| json!({}));
                    let code = print_result(inv, &result, pictures, out, err);
                    // Kept after a refusal, so the fixed call can use it again.
                    if code == EXIT_OK {
                        files.finished();
                    }
                    code
                }
                Ok(reply) => {
                    let msg = reply
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("Focus refused the call");
                    let _ = writeln!(err, "{msg}");
                    EXIT_TOOL_ERROR
                }
                Err(reach) => reach_error(err, reach),
            }
        }
    }
}

fn reach_error(err: &mut dyn Write, reach: Reach) -> i32 {
    let (code, msg) = reach_message(reach);
    let _ = writeln!(err, "focus: {msg}");
    code
}

fn reach_message(reach: Reach) -> (i32, String) {
    match reach {
        Reach::Off => (
            EXIT_UNREACHABLE,
            "Local AI is off in Focus, so this command can't reach your notes. Turn it on in Focus: Settings, Local AI.".into(),
        ),
        Reach::NoDataFolder(dir) => (
            EXIT_UNREACHABLE,
            format!(
                "there is no Focus data folder at {}; check --data-dir or FOCUS_DATA_DIR",
                dir.display()
            ),
        ),
        Reach::Unreachable(msg) => (EXIT_UNREACHABLE, format!("can't reach Focus: {msg}")),
        Reach::TooBig => (
            EXIT_USAGE,
            "the call is over 16 MB, more than Focus takes at once; send less at a time".into(),
        ),
    }
}

/// The tools, with `detail: "full"` so each argument comes with its
/// fields and their descriptions (the MCP list leaves those out to stay
/// small). A Focus that doesn't know `detail` sends its usual list.
fn list_tools(focus: &mut dyn Focus, client: &Value) -> Result<Vec<Value>, (i32, String)> {
    let request = json!({
        "method": "tools/list",
        "params": { "detail": "full" },
        "client": client,
    });
    let reply = focus.send(&request).map_err(reach_message)?;
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        let msg = reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Focus refused to list its tools");
        return Err((EXIT_UNREACHABLE, msg.to_owned()));
    }
    Ok(reply
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// A tool by the name typed: exactly, else with `-` and `_` the same.
fn find_tool<'a>(tools: &'a [Value], typed: &str) -> Option<&'a Value> {
    let name = |t: &Value| {
        t.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    tools
        .iter()
        .find(|t| name(t) == typed)
        .or_else(|| tools.iter().find(|t| args::same_name(typed, &name(t))))
}

fn unknown_tool(tools: &[Value], typed: &str) -> String {
    let norm = |s: &str| s.replace('-', "_").to_lowercase();
    let typed_n = norm(typed);
    let near: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .filter(|n| {
            let n = norm(n);
            !typed_n.is_empty() && (n.contains(&typed_n) || typed_n.contains(&n))
        })
        .collect();
    let mut msg = format!("there's no tool named \"{typed}\"");
    if !near.is_empty() {
        msg.push_str(&format!(" (did you mean {}?)", near.join(" or ")));
    }
    msg.push_str(
        ". A tool that is off in Focus isn't there; turn it on in Focus: Settings, Local AI",
    );
    msg
}

/// The reply: its text as is, its pictures saved to files, or with
/// `--json` the whole result. A picture always goes to a file (`--out`,
/// else a new temp file); with `--json` its item shows the file's `path`
/// in place of the picture's data. A reply that says error exits 1 with
/// its text on stderr.
fn print_result(
    inv: &Invocation,
    result: &Value,
    pictures: &mut Pictures,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    let items = result
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut saved = 0;
    let mut failed = false;
    let mut shown = Vec::with_capacity(items.len());
    for item in &items {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => {
                if !inv.json {
                    let text = item.get("text").and_then(Value::as_str).unwrap_or("");
                    let target: &mut dyn Write = if is_error { &mut *err } else { &mut *out };
                    let _ = write!(target, "{text}");
                    if !text.ends_with('\n') {
                        let _ = writeln!(target);
                    }
                }
                shown.push(item.clone());
            }
            Some("image") => {
                let mime = item.get("mimeType").and_then(Value::as_str).unwrap_or("");
                let data = item.get("data").and_then(Value::as_str).unwrap_or("");
                let saved_to = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|e| format!("the picture in the reply isn't valid base64: {e}"))
                    .and_then(|bytes| pictures.save(saved, mime, &bytes));
                match saved_to {
                    Ok(path) => {
                        saved += 1;
                        if !inv.json {
                            let _ = writeln!(out, "Picture saved to {}", path.display());
                        }
                        shown.push(json!({
                            "type": "image",
                            "mimeType": mime,
                            "path": path.display().to_string(),
                        }));
                    }
                    Err(msg) => {
                        failed = true;
                        let _ = writeln!(err, "focus: {msg}");
                        shown.push(json!({ "type": "image", "mimeType": mime, "error": msg }));
                    }
                }
            }
            _ => {
                if !inv.json {
                    let _ = writeln!(out, "{item}");
                }
                shown.push(item.clone());
            }
        }
    }
    if inv.json {
        let mut whole = result.clone();
        if let Some(content) = whole.get_mut("content") {
            *content = Value::Array(shown);
        }
        let text = serde_json::to_string_pretty(&whole).unwrap_or_default();
        let _ = writeln!(out, "{text}");
    }
    if inv.out.is_some() && saved == 0 && !failed {
        let _ = writeln!(
            err,
            "focus: --out is unused, since the reply has no picture"
        );
    }
    if is_error || failed {
        EXIT_TOOL_ERROR
    } else {
        EXIT_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::tests::{FakeFiles, todays_tools};

    /// Focus as a test sees it: today's tool list, and one canned reply to
    /// every call. It keeps every request it gets.
    struct FakeFocus {
        reach: Option<fn() -> Reach>,
        call_reply: Value,
        requests: Vec<Value>,
    }

    impl FakeFocus {
        fn replying(call_reply: Value) -> FakeFocus {
            FakeFocus {
                reach: None,
                call_reply,
                requests: Vec::new(),
            }
        }

        fn calls(&self) -> Vec<&Value> {
            self.requests
                .iter()
                .filter(|r| r["method"] == "tools/call")
                .collect()
        }
    }

    impl Focus for FakeFocus {
        fn send(&mut self, request: &Value) -> Result<Value, Reach> {
            self.requests.push(request.clone());
            if let Some(reach) = self.reach {
                return Err(reach());
            }
            Ok(match request["method"].as_str() {
                Some("tools/list") => json!({ "ok": true, "result": { "tools": todays_tools() } }),
                _ => self.call_reply.clone(),
            })
        }
    }

    struct Ran {
        code: i32,
        out: String,
        err: String,
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "focus-cli-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run_with(focus: &mut FakeFocus, words: &[&str], temp_dir: &Path) -> Ran {
        let inv = cli::parse(words.iter().map(OsString::from).collect()).unwrap();
        let client = client_envelope("codex", Some(Path::new(r"C:\Work\Focus")));
        let mut files = FakeFiles::default();
        files.0.insert("plan.md".into(), "# Plan".into());
        let mut pictures = Pictures {
            out: inv.out.clone(),
            temp_dir: temp_dir.to_path_buf(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute(
            &inv,
            focus,
            &client,
            &mut files,
            &mut pictures,
            &mut out,
            &mut err,
        );
        Ran {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    fn text_reply(text: &str, is_error: bool) -> Value {
        json!({ "ok": true, "result": {
            "content": [{ "type": "text", "text": text }],
            "isError": is_error
        }})
    }

    #[test]
    fn a_call_sends_the_schema_built_arguments_and_the_client() {
        let tmp = scratch("call");
        let mut focus = FakeFocus::replying(text_reply("{\"hits\":[]}", false));
        let ran = run_with(
            &mut focus,
            &["search-ai-notes", "pdf export", "limit=3"],
            &tmp,
        );
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert_eq!(ran.out, "{\"hits\":[]}\n");
        let calls = focus.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["params"]["name"], "search_ai_notes");
        assert_eq!(
            calls[0]["params"]["arguments"],
            json!({ "query": "pdf export", "limit": 3 })
        );
        for request in &focus.requests {
            assert_eq!(request["client"]["app"], "codex");
            assert_eq!(request["client"]["app_name"], "Codex");
            assert_eq!(request["client"]["via"], "command");
            assert_eq!(request["client"]["cwd"], r"C:\Work\Focus");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exit_codes() {
        let tmp = scratch("codes");
        let mut focus = FakeFocus::replying(text_reply("note_id: no such note", true));
        let ran = run_with(&mut focus, &["read_note", "x"], &tmp);
        assert_eq!(ran.code, EXIT_TOOL_ERROR);
        assert!(ran.err.contains("no such note") && ran.out.is_empty());

        let mut focus = FakeFocus::replying(json!({ "ok": false, "error": "Unknown tool" }));
        assert_eq!(
            run_with(&mut focus, &["read_note", "x"], &tmp).code,
            EXIT_TOOL_ERROR
        );

        let mut focus = FakeFocus::replying(text_reply("ok", false));
        let ran = run_with(&mut focus, &["read_note", "x", "bogus=1"], &tmp);
        assert_eq!(ran.code, EXIT_USAGE);
        assert!(focus.calls().is_empty(), "a usage error sends nothing");
        let ran = run_with(&mut focus, &["no_such_tool"], &tmp);
        assert_eq!(ran.code, EXIT_USAGE);
        assert!(ran.err.contains("Settings, Local AI"), "{}", ran.err);
        let ran = run_with(&mut focus, &["read"], &tmp);
        assert!(ran.err.contains("did you mean"), "{}", ran.err);

        let mut off = FakeFocus::replying(json!({}));
        off.reach = Some(|| Reach::Off);
        let ran = run_with(&mut off, &["list_ai_tags"], &tmp);
        assert_eq!(ran.code, EXIT_UNREACHABLE);
        assert!(ran.err.contains("Local AI is off"), "{}", ran.err);
        let ran = run_with(&mut off, &["help"], &tmp);
        assert_eq!(ran.code, EXIT_UNREACHABLE);
        assert!(ran.out.contains("Usage:"), "help still shows how to use it");

        let mut gone = FakeFocus::replying(json!({}));
        gone.reach = Some(|| Reach::Unreachable("timed out".into()));
        assert_eq!(
            run_with(&mut gone, &["help", "read_note"], &tmp).code,
            EXIT_UNREACHABLE
        );

        let mut big = FakeFocus::replying(json!({}));
        big.reach = Some(|| Reach::TooBig);
        assert_eq!(run_with(&mut big, &["list_ai_tags"], &tmp).code, EXIT_USAGE);

        // Focus answering tools/list with an error is out of reach too.
        struct Refusing;
        impl Focus for Refusing {
            fn send(&mut self, _: &Value) -> Result<Value, Reach> {
                Ok(json!({ "ok": false, "error": "Local AI (MCP) is disabled in Focus Settings." }))
            }
        }
        let inv = cli::parse(vec![OsString::from("help")]).unwrap();
        let mut pictures = Pictures {
            out: None,
            temp_dir: tmp.clone(),
        };
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let code = execute(
            &inv,
            &mut Refusing,
            &json!({}),
            &mut FakeFiles::default(),
            &mut pictures,
            &mut o,
            &mut e,
        );
        assert_eq!(code, EXIT_UNREACHABLE);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn help_comes_from_the_tool_list() {
        let tmp = scratch("help");
        let mut focus = FakeFocus::replying(json!({}));
        let ran = run_with(&mut focus, &["help"], &tmp);
        assert_eq!(ran.code, EXIT_OK);
        assert!(ran.out.contains("search_ai_notes"));
        let ran = run_with(&mut focus, &["help", "search-ai-notes"], &tmp);
        assert_eq!(ran.code, EXIT_OK);
        assert!(
            ran.out.contains("Usage: focus search_ai_notes <query>"),
            "{}",
            ran.out
        );
        assert_eq!(
            run_with(&mut focus, &["help", "nope"], &tmp).code,
            EXIT_USAGE
        );
        assert!(focus.calls().is_empty(), "help calls no tool");
        for request in &focus.requests {
            assert_eq!(request["method"], "tools/list");
            assert_eq!(
                request["params"]["detail"], "full",
                "every field with its words"
            );
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pictures_go_to_out_or_a_new_temp_file() {
        let tmp = scratch("pictures");
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG fake");
        let reply = json!({ "ok": true, "result": { "content": [
            { "type": "text", "text": "{\"scale\":1}" },
            { "type": "image", "data": png, "mimeType": "image/png" },
            { "type": "image", "data": png, "mimeType": "image/png" }
        ]}});
        let out = tmp.join("shot.png");
        let mut focus = FakeFocus::replying(reply.clone());
        let out_arg = format!("--out={}", out.display());
        let ran = run_with(&mut focus, &["render_canvas_image", "n1", &out_arg], &tmp);
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert_eq!(std::fs::read(&out).unwrap(), b"\x89PNG fake");
        assert!(tmp.join("shot-2.png").exists());
        assert!(ran.out.contains("Picture saved to"), "{}", ran.out);

        let ran = run_with(&mut focus, &["render_canvas_image", "n1"], &tmp);
        assert_eq!(ran.code, EXIT_OK);
        let temp_files: Vec<_> = std::fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("focus-picture-")
            })
            .collect();
        assert_eq!(temp_files.len(), 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn json_names_the_picture_file_and_never_prints_the_picture() {
        let tmp = scratch("json-pictures");
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG fake");
        let reply = json!({ "ok": true, "result": { "content": [
            { "type": "text", "text": "{\"crossings\":[]}" },
            { "type": "image", "data": png, "mimeType": "image/png" }
        ]}});
        let temp_pictures = |dir: &Path| {
            std::fs::read_dir(dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("focus-picture-")
                })
                .map(|e| e.path())
                .collect::<Vec<_>>()
        };

        // --json alone: a new temp file, and its path in the JSON.
        let mut focus = FakeFocus::replying(reply.clone());
        let ran = run_with(&mut focus, &["render_canvas_image", "n1", "--json"], &tmp);
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert!(!ran.out.contains(&png), "no picture data: {}", ran.out);
        let whole: Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(whole["content"][0]["text"], "{\"crossings\":[]}");
        assert_eq!(whole["content"][1]["type"], "image");
        assert!(whole["content"][1].get("data").is_none());
        let saved = temp_pictures(&tmp);
        assert_eq!(saved.len(), 1);
        assert_eq!(whole["content"][1]["path"], saved[0].display().to_string());
        assert_eq!(std::fs::read(&saved[0]).unwrap(), b"\x89PNG fake");

        // --json with --out: that file, and its path in the JSON.
        let out = tmp.join("shot.png");
        let out_arg = format!("--out={}", out.display());
        let ran = run_with(
            &mut focus,
            &["render_canvas_image", "n1", "--json", &out_arg],
            &tmp,
        );
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert!(!ran.out.contains(&png), "no picture data: {}", ran.out);
        let whole: Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(whole["content"][1]["path"], out.display().to_string());
        assert_eq!(std::fs::read(&out).unwrap(), b"\x89PNG fake");
        assert_eq!(temp_pictures(&tmp).len(), 1, "no second temp file");

        let bad = json!({ "ok": true, "result": { "content": [
            { "type": "image", "data": "%%%", "mimeType": "image/png" }
        ]}});
        let mut focus = FakeFocus::replying(bad);
        assert_eq!(
            run_with(&mut focus, &["render_canvas_image", "n1"], &tmp).code,
            EXIT_TOOL_ERROR
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn at_file_text_reaches_the_call() {
        let tmp = scratch("atfile");
        let mut focus = FakeFocus::replying(text_reply("{}", false));
        let ran = run_with(
            &mut focus,
            &["create_note_page", "title=Plan", "markdown=@plan.md"],
            &tmp,
        );
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert_eq!(
            focus.calls()[0]["params"]["arguments"]["markdown"],
            "# Plan"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_focus_file_goes_once_the_call_is_done_and_stays_after_a_refusal() {
        let tmp = scratch("handoff");
        let handoff = tmp.join(".focus-k7q2xa.md");
        let own = tmp.join("plan.md");
        let run = |focus: &mut FakeFocus, words: &[String]| {
            let inv = cli::parse(words.iter().map(OsString::from).collect()).unwrap();
            let client = client_envelope("codex", None);
            let mut pictures = Pictures {
                out: None,
                temp_dir: tmp.clone(),
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let mut files = RealFiles::in_folder(Some(tmp.clone()));
            execute(
                &inv,
                focus,
                &client,
                &mut files,
                &mut pictures,
                &mut out,
                &mut err,
            )
        };
        let words = vec![
            "create_note_page".to_owned(),
            "title=Plan".to_owned(),
            format!("markdown=@{}", handoff.display()),
            format!("tags=@{}", tmp.join("tags.json").display()),
        ];
        std::fs::write(&handoff, "# Plan").unwrap();
        std::fs::write(tmp.join("tags.json"), "[\"a\"]").unwrap();
        std::fs::write(&own, "# Mine").unwrap();

        let mut refused = FakeFocus::replying(text_reply("title: taken", true));
        assert_eq!(run(&mut refused, &words), EXIT_TOOL_ERROR);
        assert!(handoff.is_file(), "kept for the fixed call");

        let mut focus = FakeFocus::replying(text_reply("{}", false));
        assert_eq!(run(&mut focus, &words), EXIT_OK);
        assert_eq!(
            focus.calls()[0]["params"]["arguments"]["markdown"],
            "# Plan"
        );
        assert!(
            !handoff.exists(),
            "a .focus- file goes once the call is done"
        );
        assert!(tmp.join("tags.json").is_file(), "any other file stays");

        let mine = vec![
            "create_note_page".to_owned(),
            format!("markdown=@{}", own.display()),
        ];
        assert_eq!(run(&mut focus, &mine), EXIT_OK);
        assert!(own.is_file(), "the user's own file stays");

        let elsewhere = tmp.join("sub").join(".focus-k7q2xb.md");
        std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
        std::fs::write(&elsewhere, "# Other").unwrap();
        let other = vec![
            "create_note_page".to_owned(),
            format!("markdown=@{}", elsewhere.display()),
        ];
        assert_eq!(run(&mut focus, &other), EXIT_OK);
        assert!(elsewhere.is_file(), "only one in the shell's folder goes");

        for name in [
            ".focus-",
            ".focus-.md",
            ".focus-a-b.md",
            ".focus-ab.txt",
            "focus-ab.md",
        ] {
            assert!(!crate::args::is_handoff_file(name), "{name}");
        }
        assert!(crate::args::is_handoff_file(r"C:\w\.focus-a1.json"));
        assert!(crate::args::is_handoff_file(".focus-K7q2xa.MD"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn real_files_are_capped_and_must_be_text() {
        let tmp = scratch("files");
        let mut files = RealFiles::default();
        let text = tmp.join("a.md");
        std::fs::write(&text, "\u{feff}# Hi").unwrap();
        assert_eq!(files.read_text(text.to_str().unwrap()).unwrap(), "# Hi");
        let binary = tmp.join("b.bin");
        std::fs::write(&binary, [0xff, 0xfe, 0x00, 0x80]).unwrap();
        assert!(files.read_text(binary.to_str().unwrap()).is_err());
        assert!(files.read_text(tmp.to_str().unwrap()).is_err(), "a folder");
        assert!(files.read_text(tmp.join("none").to_str().unwrap()).is_err());
        // Devices would wait for input forever; they are refused at once.
        for device in ["NUL", "CON", r"\\.\NUL"] {
            let msg = files.read_text(device).unwrap_err();
            assert!(msg.contains("isn't a plain file"), "{device}: {msg}");
        }
        let big = tmp.join("big.txt");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(MAX_FRAME_BYTES as u64 + 1).unwrap();
        drop(file);
        let msg = files.read_text(big.to_str().unwrap()).unwrap_err();
        assert!(msg.contains("16 MB"), "{msg}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_data_folder_comes_from_the_flag_then_the_variable_then_appdata() {
        let flag = Some(PathBuf::from(r"C:\a"));
        let env = Some(OsString::from(r"C:\b"));
        let appdata = Some(OsString::from(r"C:\Users\me\AppData\Roaming"));
        assert_eq!(
            resolve_data_dir(flag, env.clone(), appdata.clone()).unwrap(),
            PathBuf::from(r"C:\a")
        );
        assert_eq!(
            resolve_data_dir(None, env, appdata.clone()).unwrap(),
            PathBuf::from(r"C:\b")
        );
        assert_eq!(
            resolve_data_dir(None, Some(OsString::new()), appdata).unwrap(),
            PathBuf::from(r"C:\Users\me\AppData\Roaming\Focus-dev")
        );
        assert!(resolve_data_dir(None, None, None).is_none());
        assert!(
            resolve_data_dir(Some(PathBuf::from("rel")), None, None)
                .unwrap()
                .is_absolute()
        );
    }

    #[test]
    fn the_app_is_found_beside_or_above_bin_and_never_is_this_command() {
        let tmp = scratch("findapp");
        let bin = tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let command = bin.join("focus.exe");
        std::fs::write(&command, b"command").unwrap();
        assert_eq!(
            find_focus_app(&command),
            None,
            "bin\\focus.exe is the command itself"
        );
        let app = tmp.join("focus.exe");
        std::fs::write(&app, b"app").unwrap();
        assert_eq!(find_focus_app(&command), Some(app.clone()));
        let dev = tmp.join("release");
        std::fs::create_dir_all(&dev).unwrap();
        let dev_command = dev.join("focus-cli.exe");
        std::fs::write(&dev_command, b"command").unwrap();
        assert_eq!(find_focus_app(&dev_command), None);
        std::fs::write(dev.join("focus.exe"), b"app").unwrap();
        assert_eq!(find_focus_app(&dev_command), Some(dev.join("focus.exe")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_folder_that_isnt_focuss_says_so_and_never_starts_focus() {
        let tmp = scratch("nodata");
        let marker = tmp.join("started");
        let missing = tmp.join("no such folder");
        for dir in [missing.clone(), tmp.clone()] {
            let mut focus = PipeFocus::new(dir.clone(), Some(marker.clone()));
            let err = focus.send(&json!({ "method": "tools/list" })).unwrap_err();
            assert!(
                matches!(&err, Reach::NoDataFolder(at) if *at == dir),
                "{err:?}"
            );
            let (code, msg) = reach_message(err);
            assert_eq!(code, EXIT_UNREACHABLE);
            assert_eq!(
                msg,
                format!(
                    "there is no Focus data folder at {}; check --data-dir or FOCUS_DATA_DIR",
                    dir.display()
                )
            );
            assert!(!msg.contains("Local AI"), "{msg}");
        }
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_off_folder_never_starts_focus() {
        let tmp = scratch("off");
        std::fs::write(tmp.join("focus.db"), b"").unwrap();
        let marker = tmp.join("started");
        // A "Focus" that would leave a mark if it were started.
        let mut focus = PipeFocus::new(tmp.clone(), Some(marker.clone()));
        let err = focus.send(&json!({ "method": "tools/list" })).unwrap_err();
        assert!(matches!(err, Reach::Off), "{err:?}");
        std::fs::write(tmp.join("mcp.json"), r#"{"enabled": false}"#).unwrap();
        assert!(matches!(focus.send(&json!({})).unwrap_err(), Reach::Off));
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
