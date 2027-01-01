//! `flumen`: every tool Flumen gives AI apps as a command, for AI apps with
//! a terminal.
//!
//! It asks Flumen for `tools/list` over the same user-private named pipe the
//! MCP bridge uses, a socket on a Mac, builds each tool's arguments from its
//! schema, and sends `tools/call`, so every tool is a command and `flumen
//! help` is always current. Like the bridge, it starts Flumen in the tray
//! when Flumen is closed, with no window on a Mac, and refuses without
//! starting it when AI apps are off. Every request carries a `client` object
//! naming the app that ran the command.

mod args;
mod cli;
mod help;

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use flumen_mcp::detect;
use flumen_mcp::pipe::{
    ANSWER_WAIT, FLUMEN_ICON, MAX_FRAME_BYTES, PipeClient, local_ai_enabled, mcp_pipe_name,
    refused, spawn_flumen_in_tray,
};
use serde_json::{Value, json};

use crate::args::Files;
use crate::cli::{Command, Invocation};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Exit codes: done, the tool said error, a usage error, Flumen out of reach.
const EXIT_OK: i32 = 0;
const EXIT_TOOL_ERROR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_UNREACHABLE: i32 = 3;

/// How long to wait for Flumen's pipe after starting it in the tray.
const LAUNCH_WAIT: Duration = Duration::from_secs(15);
/// Windows' "all pipe instances are busy": Flumen is up and serving someone else.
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
        let _ = writeln!(out, "flumen {VERSION}");
        return EXIT_OK;
    }
    let Some(data_dir) = resolve_data_dir(
        inv.data_dir.clone(),
        std::env::var_os("FLUMEN_DATA_DIR"),
        default_data_dir,
    ) else {
        let why = flumen_mcp::data_dir::NO_DEFAULT;
        return usage_error(&mut err, &format!("{why}, so pass --data-dir"));
    };
    let env = |name: &str| std::env::var(name).ok();
    let parents = detect::parent_process_names();
    let app = match inv.app.as_deref() {
        Some(key) if detect::app_name(key).is_some() => key.to_owned(),
        Some(key) => {
            let keys: Vec<&str> = detect::APPS.iter().map(|(k, _)| *k).collect();
            return usage_error(
                &mut err,
                &format!(
                    "--app {key} isn't an app Flumen knows; use one of {}",
                    keys.join(", ")
                ),
            );
        }
        None => detect::detect(&env, &parents).to_owned(),
    };
    let client = detect::command_client(&app, std::env::current_dir().ok().as_deref());
    let flumen_exe = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(find_flumen_app);
    let mut flumen = PipeFlumen::new(data_dir, flumen_exe);
    let mut files = RealFiles::in_folder(std::env::current_dir().ok());
    let mut pictures = Pictures {
        out: inv.out.clone(),
        temp_dir: std::env::temp_dir(),
    };
    let code = execute(
        &inv,
        &mut flumen,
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
    let _ = writeln!(err, "flumen: {msg}\nRun flumen help for how to use it.");
    EXIT_USAGE
}

/// `--data-dir`, else `FLUMEN_DATA_DIR`, else the app's own default folder.
fn resolve_data_dir(
    flag: Option<PathBuf>,
    env_dir: Option<OsString>,
    default: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let dir = flag
        .or_else(|| env_dir.filter(|d| !d.is_empty()).map(PathBuf::from))
        .or_else(default)?;
    Some(std::path::absolute(&dir).unwrap_or(dir))
}

#[cfg(target_os = "macos")]
fn default_data_dir() -> Option<PathBuf> {
    flumen_mcp::data_dir::home_default_dir()
}

#[cfg(not(target_os = "macos"))]
fn default_data_dir() -> Option<PathBuf> {
    default_in(std::env::var_os("APPDATA"))
}

#[cfg(not(target_os = "macos"))]
fn default_in(appdata: Option<OsString>) -> Option<PathBuf> {
    appdata
        .filter(|a| !a.is_empty())
        .map(|a| flumen_mcp::data_dir::default_dir(Path::new(&a)))
}

/// Where the Flumen app can be: `..\flumen.exe` from an installed
/// `bin\flumen.exe`, or `flumen.exe` beside this program in a dev build's
/// `target\release`.
#[cfg(not(target_os = "macos"))]
fn app_candidates(own_exe: &Path) -> Vec<PathBuf> {
    let Some(dir) = own_exe.parent() else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    if dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        && let Some(install) = dir.parent()
    {
        candidates.push(install.join("flumen.exe"));
    }
    candidates.push(dir.join("flumen.exe"));
    candidates
}

/// Where the Flumen app can be: `Contents/MacOS/Flumen` in the app that holds
/// this command as `Contents/Helpers/flumen`, or `flumen` beside this program
/// in a dev build's `target/release`. macOS names the link this program was
/// started by, so the link is followed first.
#[cfg(target_os = "macos")]
fn app_candidates(own_exe: &Path) -> Vec<PathBuf> {
    let own_exe = std::fs::canonicalize(own_exe).unwrap_or_else(|_| own_exe.to_owned());
    let Some(dir) = own_exe.parent() else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    if dir.ends_with("Contents/Helpers") {
        candidates.push(dir.with_file_name("MacOS").join("Flumen"));
    }
    candidates.push(dir.join("flumen"));
    candidates
}

/// The Flumen app to start in the tray. Never this program itself, which has
/// the app's own name once installed.
fn find_flumen_app(own_exe: &Path) -> Option<PathBuf> {
    let own = std::fs::canonicalize(own_exe).ok();
    app_candidates(own_exe).into_iter().find(|candidate| {
        candidate.is_file()
            && match (&own, std::fs::canonicalize(candidate).ok()) {
                (Some(own), Some(found)) => *own != found,
                _ => false,
            }
    })
}

/// Words of [`Reach::Unreachable`] that don't fit a Mac, which has no tray and
/// no named pipes.
const NOT_STARTED: &str = match cfg!(target_os = "macos") {
    true => "couldn't start Flumen",
    false => "couldn't start Flumen in the tray",
};
const CONNECTION: &str = match cfg!(target_os = "macos") {
    true => "connection",
    false => "pipe",
};

/// Why a request didn't reach Flumen.
#[derive(Debug)]
enum Reach {
    /// AI apps are off for this data folder; Flumen was not started.
    Off,
    /// No Flumen data folder is at this path; Flumen was not started.
    NoDataFolder(PathBuf),
    /// Flumen couldn't be started or reached.
    Unreachable(String),
    /// The request is over the pipe's 16 MB limit.
    TooBig,
}

/// One request to Flumen and its reply, `{"ok": ..., "result" | "error"}`.
trait Flumen {
    fn send(&mut self, request: &Value) -> Result<Value, Reach>;
}

/// Whether `dir` is a Flumen data folder: Flumen has run on it, so it holds
/// `flumen.db` (or an older Focus's `focus.db`), or Settings saved its
/// `mcp.json` there.
fn is_data_folder(dir: &Path) -> bool {
    dir.join("flumen.db").is_file()
        || dir.join("focus.db").is_file()
        || dir.join("mcp.json").is_file()
}

/// Flumen over its named pipe, started in the tray when it is closed.
struct PipeFlumen {
    data_dir: PathBuf,
    flumen_exe: Option<PathBuf>,
    pipe_name: String,
}

impl PipeFlumen {
    fn new(data_dir: PathBuf, flumen_exe: Option<PathBuf>) -> PipeFlumen {
        let pipe_name = mcp_pipe_name(&data_dir);
        PipeFlumen {
            data_dir,
            flumen_exe,
            pipe_name,
        }
    }

    fn connect(&self) -> Result<PipeClient, Reach> {
        match PipeClient::try_connect(&self.pipe_name, 500) {
            Ok(client) => return Ok(client),
            // Flumen is running and busy with another app's call: wait for
            // it rather than start a second Flumen.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                return PipeClient::wait_and_connect(&self.pipe_name, LAUNCH_WAIT)
                    .map_err(|e| Reach::Unreachable(format!("Flumen stayed busy: {e}")));
            }
            Err(e) if refused(&e) => return Err(Reach::Unreachable(e.to_string())),
            Err(_) => {}
        }
        // Flumen isn't listening. Check the folder is Flumen's, and mcp.json,
        // before starting it.
        if !is_data_folder(&self.data_dir) {
            return Err(Reach::NoDataFolder(self.data_dir.clone()));
        }
        if !local_ai_enabled(&self.data_dir) {
            return Err(Reach::Off);
        }
        let Some(exe) = &self.flumen_exe else {
            return Err(Reach::Unreachable(
                "Flumen isn't running, and the Flumen app isn't next to this command to start it. Start Flumen, then try again".into(),
            ));
        };
        spawn_flumen_in_tray(exe, &self.data_dir)
            .map_err(|e| Reach::Unreachable(format!("{NOT_STARTED}: {e}")))?;
        PipeClient::wait_and_connect(&self.pipe_name, LAUNCH_WAIT).map_err(|e| {
            Reach::Unreachable(format!(
                "Flumen started but didn't answer within 15 seconds: {e}"
            ))
        })
    }
}

impl Flumen for PipeFlumen {
    fn send(&mut self, request: &Value) -> Result<Value, Reach> {
        let payload = serde_json::to_vec(request)
            .map_err(|e| Reach::Unreachable(format!("couldn't encode the request: {e}")))?;
        if payload.len() > MAX_FRAME_BYTES {
            return Err(Reach::TooBig);
        }
        let client = self.connect()?;
        let reply = client
            .round_trip_within(payload, ANSWER_WAIT)
            .map_err(|e| match e.kind() {
                io::ErrorKind::TimedOut => Reach::Unreachable(format!(
                    "{e}; it may be stuck. Quit Flumen from {FLUMEN_ICON}, then try again"
                )),
                _ => Reach::Unreachable(format!("the {CONNECTION} to Flumen broke: {e}")),
            })?;
        serde_json::from_slice(&reply)
            .map_err(|e| Reach::Unreachable(format!("Flumen sent a reply that isn't JSON: {e}")))
    }
}

/// `@file` and `@-` for real: at most 16 MB, UTF-8 text, stdin once. A
/// `.flumen-` file in the shell's folder, where the skill has apps write
/// them, is deleted once the call is done, so the app needs no second
/// command (which an app that allows only `flumen` would refuse).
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

    /// A `.flumen-` file directly in the shell's folder.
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
                "{source} is over 16 MB, more than Flumen takes in one call"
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
            if index == 0 {
                // The file asked for, by name.
                std::fs::write(out, bytes)
                    .map_err(|e| format!("couldn't save the picture to {}: {e}", out.display()))?;
                return Ok(out.clone());
            }
            // The others beside it, each in a new file: `<name>-2.png`, or
            // `<name>-2-1.png` when that is there already.
            let stem = out.file_stem().unwrap_or_default().to_string_lossy();
            let out_ext = out
                .extension()
                .map_or_else(|| ext.to_owned(), |e| e.to_string_lossy().into_owned());
            for again in 0..100 {
                let name = match again {
                    0 => format!("{stem}-{}.{out_ext}", index + 1),
                    n => format!("{stem}-{}-{n}.{out_ext}", index + 1),
                };
                let path = out.with_file_name(name);
                match OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(mut file) => {
                        file.write_all(bytes).map_err(|e| {
                            format!("couldn't save the picture to {}: {e}", path.display())
                        })?;
                        return Ok(path);
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        return Err(format!(
                            "couldn't save the picture to {}: {e}",
                            path.display()
                        ));
                    }
                }
            }
            return Err(format!(
                "couldn't find a free name for a picture beside {}",
                out.display()
            ));
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = self.temp_dir.join(format!(
            "flumen-picture-{stamp}-{}-{}.{ext}",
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

/// Runs one invocation against `flumen` and gives the exit code.
fn execute(
    inv: &Invocation,
    flumen: &mut dyn Flumen,
    client: &Value,
    files: &mut dyn Files,
    pictures: &mut Pictures,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let tools = match list_tools(flumen, client) {
        Ok(tools) => tools,
        Err((code, msg)) => {
            if inv.command == Command::Help(None) {
                let _ = writeln!(out, "{}\n\n{}", help::USAGE, help::options());
            }
            let _ = writeln!(err, "flumen: {msg}");
            return code;
        }
    };
    match &inv.command {
        Command::Version => {
            let _ = writeln!(out, "flumen {VERSION}");
            EXIT_OK
        }
        Command::Help(None) => {
            let _ = write!(out, "{}", help::overview(&tools));
            EXIT_OK
        }
        Command::Help(Some(name)) => match find_tool(&tools, name)
            .or_else(|| viewed(&tools, name, &[]).and_then(|_| find_tool(&tools, "read")))
        {
            Some(tool) => {
                let _ = write!(out, "{}", help::tool_help(tool));
                EXIT_OK
            }
            None => usage_error(err, &unknown_tool(&tools, name)),
        },
        Command::Tool { name, args } => {
            // `flumen view` is `read` with `render` now: a picture of a
            // note space, or with image, of one image.
            let (name, args) = match viewed(&tools, name, args) {
                Some(read) => read,
                None => (name.clone(), args.clone()),
            };
            let Some(tool) = find_tool(&tools, &name) else {
                return usage_error(err, &unknown_tool(&tools, &name));
            };
            let arguments = match args::build(tool, &args, files) {
                Ok(arguments) => arguments,
                Err(msg) => return usage_error(err, &msg),
            };
            let request = json!({
                "method": "tools/call",
                "params": { "name": tool["name"], "arguments": arguments },
                "client": client,
            });
            match flumen.send(&request) {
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
                        .unwrap_or("Flumen refused the call");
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
    let _ = writeln!(err, "flumen: {msg}");
    code
}

fn reach_message(reach: Reach) -> (i32, String) {
    match reach {
        Reach::Off => (
            EXIT_UNREACHABLE,
            "AI apps are off in Flumen, so this command can't reach your notes. Turn them on in Flumen: Settings, AI apps.".into(),
        ),
        Reach::NoDataFolder(dir) => (
            EXIT_UNREACHABLE,
            format!(
                "there is no Flumen data folder at {}; check --data-dir or FLUMEN_DATA_DIR",
                dir.display()
            ),
        ),
        Reach::Unreachable(msg) => (EXIT_UNREACHABLE, format!("can't reach Flumen: {msg}")),
        Reach::TooBig => (
            EXIT_USAGE,
            "the call is over 16 MB, more than Flumen takes at once; send less at a time".into(),
        ),
    }
}

/// The tools, with `detail: "full"` so each argument comes with its
/// fields and their descriptions (the MCP list leaves those out to stay
/// small). A Flumen that doesn't know `detail` sends its usual list.
fn list_tools(flumen: &mut dyn Flumen, client: &Value) -> Result<Vec<Value>, (i32, String)> {
    let request = json!({
        "method": "tools/list",
        "params": { "detail": "full" },
        "client": client,
    });
    let reply = flumen.send(&request).map_err(reach_message)?;
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        let msg = reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Flumen refused to list its tools");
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
/// `flumen view <note> ...` as the `read` call it became, when Flumen has no
/// `view` of its own: `render=true` added unless the call names an image.
fn viewed(tools: &[Value], typed: &str, words: &[String]) -> Option<(String, Vec<String>)> {
    if !args::same_name(typed, "view") || find_tool(tools, typed).is_some() {
        return None;
    }
    find_tool(tools, "read")?;
    let mut words = words.to_vec();
    let names_image = words.iter().any(|word| {
        word.split_once('=')
            .is_some_and(|(key, _)| args::same_name(key, "image"))
    });
    if !names_image {
        words.push("render=true".into());
    }
    Some(("read".into(), words))
}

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
        ". A tool that is off in Flumen isn't there; turn it on in Flumen: Settings, AI apps",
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
                        let _ = writeln!(err, "flumen: {msg}");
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
            "flumen: --out is unused, since the reply has no picture"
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

    /// Flumen as a test sees it: today's tool list, and one canned reply to
    /// every call. It keeps every request it gets.
    struct FakeFlumen {
        reach: Option<fn() -> Reach>,
        call_reply: Value,
        requests: Vec<Value>,
        tools: Vec<Value>,
    }

    impl FakeFlumen {
        fn replying(call_reply: Value) -> FakeFlumen {
            FakeFlumen {
                reach: None,
                call_reply,
                requests: Vec::new(),
                tools: todays_tools(),
            }
        }

        /// A Flumen with the tools it has now, from `tests/tools-full.json`.
        fn current(call_reply: Value) -> FakeFlumen {
            let list: Value =
                serde_json::from_str(include_str!("../tests/tools-full.json")).unwrap();
            FakeFlumen {
                tools: list["tools"].as_array().unwrap().clone(),
                ..FakeFlumen::replying(call_reply)
            }
        }

        fn calls(&self) -> Vec<&Value> {
            self.requests
                .iter()
                .filter(|r| r["method"] == "tools/call")
                .collect()
        }
    }

    impl Flumen for FakeFlumen {
        fn send(&mut self, request: &Value) -> Result<Value, Reach> {
            self.requests.push(request.clone());
            if let Some(reach) = self.reach {
                return Err(reach());
            }
            Ok(match request["method"].as_str() {
                Some("tools/list") => json!({ "ok": true, "result": { "tools": self.tools } }),
                _ => self.call_reply.clone(),
            })
        }
    }

    struct Ran {
        code: i32,
        out: String,
        err: String,
    }

    #[test]
    fn a_second_picture_never_overwrites_a_file_that_is_there() {
        let dir = scratch("pictures");
        let out = dir.join("shot.png");
        let pictures = Pictures {
            out: Some(out.clone()),
            temp_dir: dir.clone(),
        };
        std::fs::write(dir.join("shot-2.png"), b"mine").unwrap();
        assert_eq!(pictures.save(0, "image/png", b"one").unwrap(), out);
        let second = pictures.save(1, "image/png", b"two").unwrap();
        assert_eq!(second, dir.join("shot-2-1.png"));
        assert_eq!(std::fs::read(dir.join("shot-2.png")).unwrap(), b"mine");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        let third = pictures.save(2, "image/png", b"three").unwrap();
        assert_eq!(third, dir.join("shot-3.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flumen-cli-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run_with(flumen: &mut FakeFlumen, words: &[&str], temp_dir: &Path) -> Ran {
        let inv = cli::parse(words.iter().map(OsString::from).collect()).unwrap();
        let client = detect::command_client("codex", Some(Path::new(r"C:\Work\Flumen")));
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
            flumen,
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
        let mut flumen = FakeFlumen::replying(text_reply("{\"hits\":[]}", false));
        let ran = run_with(
            &mut flumen,
            &["search-ai-notes", "pdf export", "limit=3"],
            &tmp,
        );
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert_eq!(ran.out, "{\"hits\":[]}\n");
        let calls = flumen.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["params"]["name"], "search_ai_notes");
        assert_eq!(
            calls[0]["params"]["arguments"],
            json!({ "query": "pdf export", "limit": 3 })
        );
        for request in &flumen.requests {
            assert_eq!(request["client"]["app"], "codex");
            assert_eq!(request["client"]["app_name"], "Codex");
            assert_eq!(request["client"]["via"], "command");
            assert_eq!(request["client"]["cwd"], r"C:\Work\Flumen");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exit_codes() {
        let tmp = scratch("codes");
        let mut flumen = FakeFlumen::replying(text_reply("note_id: no such note", true));
        let ran = run_with(&mut flumen, &["read_note", "x"], &tmp);
        assert_eq!(ran.code, EXIT_TOOL_ERROR);
        assert!(ran.err.contains("no such note") && ran.out.is_empty());

        let mut flumen = FakeFlumen::replying(json!({ "ok": false, "error": "Unknown tool" }));
        assert_eq!(
            run_with(&mut flumen, &["read_note", "x"], &tmp).code,
            EXIT_TOOL_ERROR
        );

        let mut flumen = FakeFlumen::replying(text_reply("ok", false));
        let ran = run_with(&mut flumen, &["read_note", "x", "bogus=1"], &tmp);
        assert_eq!(ran.code, EXIT_USAGE);
        assert!(flumen.calls().is_empty(), "a usage error sends nothing");
        let ran = run_with(&mut flumen, &["no_such_tool"], &tmp);
        assert_eq!(ran.code, EXIT_USAGE);
        assert!(ran.err.contains("Settings, AI apps"), "{}", ran.err);
        let ran = run_with(&mut flumen, &["read"], &tmp);
        assert!(ran.err.contains("did you mean"), "{}", ran.err);

        let mut off = FakeFlumen::replying(json!({}));
        off.reach = Some(|| Reach::Off);
        let ran = run_with(&mut off, &["list_ai_tags"], &tmp);
        assert_eq!(ran.code, EXIT_UNREACHABLE);
        assert!(ran.err.contains("AI apps are off"), "{}", ran.err);
        let ran = run_with(&mut off, &["help"], &tmp);
        assert_eq!(ran.code, EXIT_UNREACHABLE);
        assert!(ran.out.contains("Usage:"), "help still shows how to use it");

        let mut gone = FakeFlumen::replying(json!({}));
        gone.reach = Some(|| Reach::Unreachable("timed out".into()));
        assert_eq!(
            run_with(&mut gone, &["help", "read_note"], &tmp).code,
            EXIT_UNREACHABLE
        );

        let mut big = FakeFlumen::replying(json!({}));
        big.reach = Some(|| Reach::TooBig);
        assert_eq!(run_with(&mut big, &["list_ai_tags"], &tmp).code, EXIT_USAGE);

        // Flumen answering tools/list with an error is out of reach too.
        struct Refusing;
        impl Flumen for Refusing {
            fn send(&mut self, _: &Value) -> Result<Value, Reach> {
                Ok(
                    json!({ "ok": false, "error": "AI apps are off in Flumen. Turn them on in Flumen: Settings, AI apps." }),
                )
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
    fn view_is_read_with_render_now() {
        let tmp = scratch("view");
        let mut flumen = FakeFlumen::current(
            json!({ "ok": true, "result": { "content": [{ "type": "text", "text": "{}" }], "isError": false } }),
        );
        let ran = run_with(
            &mut flumen,
            &["view", "Projects/Flumen/Diagrams/Flow"],
            &tmp,
        );
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        let image = run_with(
            &mut flumen,
            &["view", "Projects/Flumen/Shots", "image=abc"],
            &tmp,
        );
        assert_eq!(image.code, EXIT_OK, "{}", image.err);
        let calls = flumen.calls();
        assert_eq!(calls[0]["params"]["name"], "read");
        assert_eq!(
            calls[0]["params"]["arguments"],
            json!({ "note": "Projects/Flumen/Diagrams/Flow", "render": true })
        );
        assert_eq!(
            calls[1]["params"]["arguments"],
            json!({ "note": "Projects/Flumen/Shots", "image": "abc" })
        );
        let help = run_with(&mut flumen, &["help", "view"], &tmp);
        assert!(help.out.starts_with("read: "), "{}", help.out);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn help_comes_from_the_tool_list() {
        let tmp = scratch("help");
        let mut flumen = FakeFlumen::replying(json!({}));
        let ran = run_with(&mut flumen, &["help"], &tmp);
        assert_eq!(ran.code, EXIT_OK);
        assert!(ran.out.contains("search_ai_notes"));
        let ran = run_with(&mut flumen, &["help", "search-ai-notes"], &tmp);
        assert_eq!(ran.code, EXIT_OK);
        assert!(
            ran.out.contains("Usage: flumen search_ai_notes <query>"),
            "{}",
            ran.out
        );
        assert_eq!(
            run_with(&mut flumen, &["help", "nope"], &tmp).code,
            EXIT_USAGE
        );
        assert!(flumen.calls().is_empty(), "help calls no tool");
        for request in &flumen.requests {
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
        let mut flumen = FakeFlumen::replying(reply.clone());
        let out_arg = format!("--out={}", out.display());
        let ran = run_with(&mut flumen, &["render_canvas_image", "n1", &out_arg], &tmp);
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert_eq!(std::fs::read(&out).unwrap(), b"\x89PNG fake");
        assert!(tmp.join("shot-2.png").exists());
        assert!(ran.out.contains("Picture saved to"), "{}", ran.out);

        let ran = run_with(&mut flumen, &["render_canvas_image", "n1"], &tmp);
        assert_eq!(ran.code, EXIT_OK);
        let temp_files: Vec<_> = std::fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("flumen-picture-")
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
                        .starts_with("flumen-picture-")
                })
                .map(|e| e.path())
                .collect::<Vec<_>>()
        };

        // --json alone: a new temp file, and its path in the JSON.
        let mut flumen = FakeFlumen::replying(reply.clone());
        let ran = run_with(&mut flumen, &["render_canvas_image", "n1", "--json"], &tmp);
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
            &mut flumen,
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
        let mut flumen = FakeFlumen::replying(bad);
        assert_eq!(
            run_with(&mut flumen, &["render_canvas_image", "n1"], &tmp).code,
            EXIT_TOOL_ERROR
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn at_file_text_reaches_the_call() {
        let tmp = scratch("atfile");
        let mut flumen = FakeFlumen::replying(text_reply("{}", false));
        let ran = run_with(
            &mut flumen,
            &["create_note_page", "title=Plan", "markdown=@plan.md"],
            &tmp,
        );
        assert_eq!(ran.code, EXIT_OK, "{}", ran.err);
        assert_eq!(
            flumen.calls()[0]["params"]["arguments"]["markdown"],
            "# Plan"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_flumen_file_goes_once_the_call_is_done_and_stays_after_a_refusal() {
        let tmp = scratch("handoff");
        let handoff = tmp.join(".flumen-k7q2xa.md");
        let own = tmp.join("plan.md");
        let run = |flumen: &mut FakeFlumen, words: &[String]| {
            let inv = cli::parse(words.iter().map(OsString::from).collect()).unwrap();
            let client = detect::command_client("codex", None);
            let mut pictures = Pictures {
                out: None,
                temp_dir: tmp.clone(),
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let mut files = RealFiles::in_folder(Some(tmp.clone()));
            execute(
                &inv,
                flumen,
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

        let mut refused = FakeFlumen::replying(text_reply("title: taken", true));
        assert_eq!(run(&mut refused, &words), EXIT_TOOL_ERROR);
        assert!(handoff.is_file(), "kept for the fixed call");

        let mut flumen = FakeFlumen::replying(text_reply("{}", false));
        assert_eq!(run(&mut flumen, &words), EXIT_OK);
        assert_eq!(
            flumen.calls()[0]["params"]["arguments"]["markdown"],
            "# Plan"
        );
        assert!(
            !handoff.exists(),
            "a .flumen- file goes once the call is done"
        );
        assert!(tmp.join("tags.json").is_file(), "any other file stays");

        let mine = vec![
            "create_note_page".to_owned(),
            format!("markdown=@{}", own.display()),
        ];
        assert_eq!(run(&mut flumen, &mine), EXIT_OK);
        assert!(own.is_file(), "the user's own file stays");

        let elsewhere = tmp.join("sub").join(".flumen-k7q2xb.md");
        std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
        std::fs::write(&elsewhere, "# Other").unwrap();
        let other = vec![
            "create_note_page".to_owned(),
            format!("markdown=@{}", elsewhere.display()),
        ];
        assert_eq!(run(&mut flumen, &other), EXIT_OK);
        assert!(elsewhere.is_file(), "only one in the shell's folder goes");

        for name in [
            ".flumen-",
            ".flumen-.md",
            ".flumen-a-b.md",
            ".flumen-ab.txt",
            "flumen-ab.md",
        ] {
            assert!(!crate::args::is_handoff_file(name), "{name}");
        }
        let whole = match cfg!(windows) {
            true => r"C:\w\.flumen-a1.json",
            false => "/w/.flumen-a1.json",
        };
        assert!(crate::args::is_handoff_file(whole));
        assert!(crate::args::is_handoff_file(".flumen-K7q2xa.MD"));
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
        #[cfg(windows)]
        let devices = ["NUL", "CON", r"\\.\NUL"];
        #[cfg(not(windows))]
        let fifo = tmp.join("fifo");
        #[cfg(not(windows))]
        let devices = {
            let made = std::process::Command::new("mkfifo").arg(&fifo).status();
            assert!(made.unwrap().success());
            ["/dev/null", "/dev/tty", fifo.to_str().unwrap()]
        };
        for device in devices {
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
    fn the_data_folder_comes_from_the_flag_then_the_variable_then_the_default() {
        let [a, b, c] = match cfg!(windows) {
            true => [r"C:\a", r"C:\b", r"C:\c"],
            false => ["/a", "/b", "/c"],
        };
        let flag = Some(PathBuf::from(a));
        let env = Some(OsString::from(b));
        let default = || Some(PathBuf::from(c));
        assert_eq!(
            resolve_data_dir(flag, env.clone(), default).unwrap(),
            PathBuf::from(a)
        );
        assert_eq!(
            resolve_data_dir(None, env, default).unwrap(),
            PathBuf::from(b)
        );
        assert_eq!(
            resolve_data_dir(None, Some(OsString::new()), default).unwrap(),
            PathBuf::from(c)
        );
        assert!(resolve_data_dir(None, None, || None).is_none());
        assert!(
            resolve_data_dir(Some(PathBuf::from("rel")), None, default)
                .unwrap()
                .is_absolute()
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_default_data_folder_is_in_appdata() {
        let appdata = OsString::from(r"C:\Users\me\AppData\Roaming");
        assert_eq!(
            default_in(Some(appdata)),
            Some(PathBuf::from(r"C:\Users\me\AppData\Roaming\Flumen-dev"))
        );
        assert_eq!(default_in(Some(OsString::new())), None);
        assert_eq!(default_in(None), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_app_is_found_around_the_command_or_beside_it_and_never_is_the_command() {
        let tmp = std::fs::canonicalize(scratch("findapp")).unwrap();
        let contents = tmp.join("My Flumen.app/Contents");
        for folder in ["Helpers", "MacOS"] {
            std::fs::create_dir_all(contents.join(folder)).unwrap();
        }
        let command = contents.join("Helpers/flumen");
        std::fs::write(&command, b"command").unwrap();
        // A link a person made, such as one in a folder on their PATH.
        let link = tmp.join("flumen");
        std::os::unix::fs::symlink(&command, &link).unwrap();
        for own in [&command, &link] {
            assert_eq!(find_flumen_app(own), None, "only the command is there");
        }
        let app = contents.join("MacOS/Flumen");
        std::fs::write(&app, b"app").unwrap();
        for own in [&command, &link] {
            assert_eq!(find_flumen_app(own).as_ref(), Some(&app));
        }

        let dev = tmp.join("release");
        std::fs::create_dir_all(&dev).unwrap();
        let dev_command = dev.join("flumen-cli");
        std::fs::write(&dev_command, b"command").unwrap();
        assert_eq!(find_flumen_app(&dev_command), None);
        std::fs::write(dev.join("flumen"), b"app").unwrap();
        assert_eq!(find_flumen_app(&dev_command), Some(dev.join("flumen")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A closed Flumen is started with no window on the same folder, and the
    /// call goes to it. One that is there and refuses this command isn't
    /// started again, and nothing waits for it.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_closed_flumen_is_started_and_one_that_refuses_is_not() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        use std::time::Instant;

        use flumen_mcp::pipe::{Link, current_user};

        let tmp = std::fs::canonicalize(scratch("start")).unwrap();
        let data = tmp.join("notes");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("flumen.db"), b"").unwrap();
        std::fs::write(data.join("mcp.json"), r#"{"enabled": true}"#).unwrap();
        // The app is a script that only writes what it was started with.
        let app = tmp.join("flumen");
        let started = tmp.join("started");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}.new'\nmv '{0}.new' '{0}'\n",
            started.display()
        );
        std::fs::write(&app, script).unwrap();
        std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();

        let socket = PathBuf::from(mcp_pipe_name(&data));
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let (at, waits_for) = (socket.clone(), started.clone());
        let answers = std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(10);
            while !waits_for.exists() {
                assert!(Instant::now() < until, "nothing was started");
                std::thread::sleep(Duration::from_millis(10));
            }
            let server = UnixListener::bind(&at).unwrap();
            let end = server.accept().unwrap().0;
            let mut link = Link::new(end, current_user(), None).unwrap();
            let asked = link.receive(until).unwrap();
            link.send(br#"{"ok": true}"#, until).unwrap();
            (server, asked)
        });
        let mut flumen = PipeFlumen::new(data.clone(), Some(app));
        let request = json!({ "method": "tools/list" });
        assert_eq!(flumen.send(&request).unwrap(), json!({ "ok": true }));
        let (server, asked) = answers.join().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&asked).unwrap(), request);
        assert_eq!(
            std::fs::read_to_string(&started).unwrap(),
            format!("--tray\n--data-dir\n{}\n", data.display())
        );

        std::fs::remove_file(&started).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
        let before = Instant::now();
        let refused = flumen.send(&request);
        let took = before.elapsed();
        drop(server);
        let _ = std::fs::remove_file(&socket);
        let Err(Reach::Unreachable(why)) = refused else {
            panic!("{refused:?}");
        };
        // What it says once it has started Flumen begins with that.
        assert!(!why.contains("Flumen started"), "{why}");
        assert!(took < Duration::from_secs(5), "it waited {took:?}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_app_is_found_beside_or_above_bin_and_never_is_this_command() {
        let tmp = scratch("findapp");
        let bin = tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let command = bin.join("flumen.exe");
        std::fs::write(&command, b"command").unwrap();
        assert_eq!(
            find_flumen_app(&command),
            None,
            "bin\\flumen.exe is the command itself"
        );
        let app = tmp.join("flumen.exe");
        std::fs::write(&app, b"app").unwrap();
        assert_eq!(find_flumen_app(&command), Some(app.clone()));
        let dev = tmp.join("release");
        std::fs::create_dir_all(&dev).unwrap();
        let dev_command = dev.join("flumen-cli.exe");
        std::fs::write(&dev_command, b"command").unwrap();
        assert_eq!(find_flumen_app(&dev_command), None);
        std::fs::write(dev.join("flumen.exe"), b"app").unwrap();
        assert_eq!(find_flumen_app(&dev_command), Some(dev.join("flumen.exe")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_folder_that_isnt_flumens_says_so_and_never_starts_flumen() {
        let tmp = scratch("nodata");
        let marker = tmp.join("started");
        let missing = tmp.join("no such folder");
        for dir in [missing.clone(), tmp.clone()] {
            let mut flumen = PipeFlumen::new(dir.clone(), Some(marker.clone()));
            let err = flumen.send(&json!({ "method": "tools/list" })).unwrap_err();
            assert!(
                matches!(&err, Reach::NoDataFolder(at) if *at == dir),
                "{err:?}"
            );
            let (code, msg) = reach_message(err);
            assert_eq!(code, EXIT_UNREACHABLE);
            assert_eq!(
                msg,
                format!(
                    "there is no Flumen data folder at {}; check --data-dir or FLUMEN_DATA_DIR",
                    dir.display()
                )
            );
            assert!(!msg.contains("AI apps are off"), "{msg}");
        }
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_off_folder_never_starts_flumen() {
        let tmp = scratch("off");
        std::fs::write(tmp.join("flumen.db"), b"").unwrap();
        let marker = tmp.join("started");
        // A "Flumen" that would leave a mark if it were started.
        let mut flumen = PipeFlumen::new(tmp.clone(), Some(marker.clone()));
        let err = flumen.send(&json!({ "method": "tools/list" })).unwrap_err();
        assert!(matches!(err, Reach::Off), "{err:?}");
        std::fs::write(tmp.join("mcp.json"), r#"{"enabled": false}"#).unwrap();
        assert!(matches!(flumen.send(&json!({})).unwrap_err(), Reach::Off));
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
