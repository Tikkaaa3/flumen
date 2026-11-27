//! The Focus stdio Model Context Protocol (MCP) bridge, which `focus.exe --mcp`
//! runs. There is no separate program: an AI app's config points at
//! `focus.exe` with `--mcp`, and only once the user connects it in Settings.
//!
//! Speaks JSON-RPC 2.0 over stdin/stdout (newline-delimited) and forwards every
//! tool call over Focus's user-private local Windows Named Pipe.
//!
//! If Focus is closed when an MCP client calls a tool (and Local AI / MCP is
//! enabled in Focus Settings), `focus-mcp` launches Focus silently in the system
//! tray (`focus.exe --tray`) without popping up the main window or stealing
//! focus, waits for the local pipe, and completes the request.
//!
//! When Local AI / MCP is disabled in Focus Settings, `focus-mcp` NEVER launches
//! Focus and returns a clear error immediately.

mod platform;

use std::ffi::OsString;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::platform::{PipeClient, mcp_pipe_name, spawn_focus_in_tray};

/// The `focus` command (`crates/focus-cli`) reaches Focus the same way the
/// bridge does: the same pipe, the same tray launcher, and the same check of
/// `mcp.json` before it starts Focus.
pub mod pipe {
    pub use crate::platform::{MAX_FRAME_BYTES, PipeClient, mcp_pipe_name, spawn_focus_in_tray};

    /// Whether Local AI is on in `<data_dir>/mcp.json`. A missing or broken
    /// file is off, so nothing starts Focus for a folder that never turned it on.
    pub fn local_ai_enabled(data_dir: &std::path::Path) -> bool {
        super::read_mcp_prefs(data_dir).enabled
    }
}

const SUPPORTED_PROTOCOL_VERSION: &str = "2025-03-26";
const SERVER_NAME: &str = "focus-mcp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const LAUNCH_WAIT_TIMEOUT: Duration = Duration::from_secs(15);

struct Config {
    data_dir: PathBuf,
    focus_exe: PathBuf,
    /// The tag of the project this connection works in, if its config gave
    /// one with `--project`. Listing and searching narrow to it unless a
    /// call names its own tags, and every note created carries it. Notes
    /// still need the allowlist tag; a project never widens access.
    project: Option<String>,
}

/// What a `--mcp` command line asked for.
enum Parsed {
    Run(Config),
    Version,
}

impl Config {
    /// Reads the arguments after `--mcp`. `data_dir` is Focus's own default
    /// folder, and `focus_exe` the program to start in the tray when Focus
    /// is closed.
    fn from_args(
        args: Vec<OsString>,
        data_dir: Option<PathBuf>,
        focus_exe: PathBuf,
    ) -> Result<Parsed, String> {
        let mut data_dir = data_dir;
        let mut focus_exe = focus_exe;
        let mut project = None;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--data-dir") => {
                    let dir = args.next().ok_or("--data-dir requires a path")?;
                    data_dir = Some(PathBuf::from(dir));
                }
                Some("--focus-exe") => {
                    let exe = args.next().ok_or("--focus-exe requires a path")?;
                    focus_exe = PathBuf::from(exe);
                }
                Some("--project") => {
                    let tag = args.next().ok_or("--project requires a tag")?;
                    let tag = tag.to_string_lossy();
                    let tag = tag.trim().trim_start_matches('#').trim();
                    if tag.is_empty() {
                        return Err("--project requires a tag".into());
                    }
                    project = Some(tag.to_owned());
                }
                Some("--version") | Some("-V") => return Ok(Parsed::Version),
                other => {
                    return Err(format!(
                        "unknown argument: {}",
                        other.unwrap_or("<non-utf8>")
                    ));
                }
            }
        }
        let data_dir = data_dir.ok_or("APPDATA is not set; pass --data-dir")?;
        Ok(Parsed::Run(Config {
            data_dir,
            focus_exe,
            project,
        }))
    }
}

/// Gives a tool call the connection's project: a list or a search that names
/// no tags of its own narrows to it, and a note created carries it.
fn scope_to_project(params: &mut Value, project: &str) {
    let Some(name) = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let Some(args) = params
        .as_object_mut()
        .map(|p| p.entry("arguments").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    match name.as_str() {
        "list_ai_notes" | "search_ai_notes" => {
            if !args.contains_key("tags") {
                args.insert("tags".into(), json!([project]));
            }
        }
        "create_note_page" | "create_note_space" => {
            let tags = args.entry("tags").or_insert_with(|| json!([]));
            if let Some(list) = tags.as_array_mut() {
                let has = list
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|t| t.trim_start_matches('#').eq_ignore_ascii_case(project));
                if !has {
                    list.push(json!(project));
                }
            }
        }
        _ => {}
    }
}

/// Subset of `mcp.json` checked before deciding whether to launch Focus.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalMcpPrefs {
    enabled: bool,
    allowlist_tag: String,
    /// `trash_note` is listed: the Trash switch is on with Read & Edit/Create.
    can_trash: bool,
}

impl Default for LocalMcpPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            allowlist_tag: "ai".into(),
            can_trash: false,
        }
    }
}

fn read_mcp_prefs(data_dir: &Path) -> LocalMcpPrefs {
    let Ok(bytes) = std::fs::read(data_dir.join("mcp.json")) else {
        return LocalMcpPrefs::default();
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return LocalMcpPrefs::default();
    };
    let enabled = val.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let allowlist_tag = val
        .get("allowlist_tag")
        .and_then(Value::as_str)
        .map(|s| s.trim().trim_start_matches('#').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ai".into());
    let can_trash = val.get("allow_trash").and_then(Value::as_bool) == Some(true)
        && val.get("notes_access").and_then(Value::as_str) == Some("read_write");
    LocalMcpPrefs {
        enabled,
        allowlist_tag,
        can_trash,
    }
}

struct Bridge {
    config: Config,
    pipe_name: String,
}

fn build_server_instructions(
    allowlist_tag: &str,
    can_trash: bool,
    project: Option<&str>,
) -> String {
    let project_note = match project {
        Some(tag) => format!(
            "\n\nThis connection works in project `#{tag}`: `list_ai_notes` and `search_ai_notes` narrow to it unless you pass your own `tags` (`\"tags\": []` lists every #{allowlist_tag} note), and new notes get the tag automatically."
        ),
        None => String::new(),
    };
    let deletes = if can_trash {
        "permanent delete is disabled; `trash_note` moves notes to the Focus Trash, and `list_ai_notes` with `in_trash: true` and `restore_note` bring them back"
    } else {
        "permanent delete is disabled"
    };
    let base = format!(
        "Focus Local AI bridge (strictly isolated to notes tagged #{allowlist_tag}; {deletes}; each content edit is one Ctrl+Z step, while tag changes and the Trash are not).\n\
\n\
When to use Focus:\n\
- Architecture diagrams, data flows, state machines, visual brainstorming -> `create_note_space` (preferred over ASCII diagrams).\n\
- Project plans, RFCs, specs, living checklists, documentation -> `create_note_page` (or `update_note` to evolve an existing note).\n\
- Study/review decks -> `add_flashcards` (Q&A or `{{{{c1::...}}}}` cloze).\n\
\n\
Cheapest path first:\n\
- To change words in a note: `search_ai_notes` finds the note, then `update_note` with `replace_text` and no `block_id` changes them, with no read at all. To add after a heading, or change or remove one block, name it with `find` (text in that one block) instead of `block_id`; no read needed either.\n\
- To read a page: `read_note` gives its Markdown; pass `include_blocks: true` only when you need `block_id`s for block operations.\n\
- Before creating a note, call `list_ai_notes` or `search_ai_notes` to find one to update instead. Use consistent tags like `[\"<project>\", \"plan\"]` or `[\"<project>\", \"diagram\"]` (`#{allowlist_tag}` is added automatically).\n\
- Every call is checked against its schema; an error names the field and what it expects.\n\
\n\
Canvas layout tips:\n\
- Coordinates: +x right, +y down. Keep node `width` 260-340, horizontal gaps >= 100, vertical row gaps >= 180-240.\n\
- Give each node/shape a symbolic `id` (e.g. `\"api\"`) and connect via `fromNode`/`toNode` or `fromShape`/`toShape`.\n\
- Check the returned node `height`s and the `overlaps`, `hidden`, and `crossings` lists (each item named) after create/update; call `render_canvas_image` once on non-trivial diagrams to visually verify layout.\n\
- Read resource `focus://guide` for the complete schema cheat sheet and example."
    );
    base + &project_note
}

impl Bridge {
    fn new(config: Config) -> Bridge {
        let pipe_name = mcp_pipe_name(&config.data_dir);
        Bridge { config, pipe_name }
    }

    /// Sends one IPC request to Focus using a short-lived connect-per-request
    /// pipe handle so multiple concurrent MCP clients (e.g. Claude Desktop +
    /// Cursor + T3 Code) never starve each other. If Focus is closed and MCP
    /// is enabled in Settings, launches Focus silently in the tray first.
    fn send_ipc(&mut self, request: &Value) -> Result<Value, String> {
        let payload =
            serde_json::to_vec(request).map_err(|e| format!("failed to encode request: {e}"))?;

        // 1. Try connecting to an already-running Focus instance (waiting up to
        //    500 ms if another MCP client is mid-request).
        if let Ok(mut client) = PipeClient::try_connect(&self.pipe_name, 500) {
            let reply = client
                .round_trip(&payload)
                .map_err(|e| format!("IPC error with Focus: {e}"))?;
            return serde_json::from_slice(&reply)
                .map_err(|e| format!("invalid JSON from Focus: {e}"));
        }

        // 2. Focus is not listening. Check `mcp.json` BEFORE launching Focus!
        let prefs = read_mcp_prefs(&self.config.data_dir);
        if !prefs.enabled {
            return Err(
                "Local AI (MCP) is disabled in Focus Settings. Open Focus → Settings → Local AI (MCP) to enable it."
                    .into(),
            );
        }

        // 3. Launch Focus silently in the system tray and wait for its pipe.
        if !self.config.focus_exe.exists() {
            return Err(format!(
                "Could not find Focus executable at {}",
                self.config.focus_exe.display()
            ));
        }
        spawn_focus_in_tray(&self.config.focus_exe, &self.config.data_dir)
            .map_err(|e| format!("Failed to launch Focus silently in tray: {e}"))?;

        let mut client = PipeClient::wait_and_connect(&self.pipe_name, LAUNCH_WAIT_TIMEOUT)
            .map_err(|e| {
                format!("Timed out waiting for Focus Local AI (MCP) pipe after tray launch: {e}")
            })?;
        let reply = client
            .round_trip(&payload)
            .map_err(|e| format!("IPC error with Focus after launch: {e}"))?;
        serde_json::from_slice(&reply).map_err(|e| format!("invalid JSON from Focus: {e}"))
    }

    fn handle_jsonrpc(&mut self, msg: Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();

        // Notifications have no `id` and expect no reply.
        let id = id?;

        let response = match method {
            "initialize" => {
                let prefs = read_mcp_prefs(&self.config.data_dir);
                let client_ver = msg
                    .get("params")
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(Value::as_str)
                    .unwrap_or(SUPPORTED_PROTOCOL_VERSION);
                let negotiated = match client_ver {
                    "2024-11-05" | "2025-03-26" | "2025-06-18" => client_ver,
                    _ => SUPPORTED_PROTOCOL_VERSION,
                };
                jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": { "listChanged": false },
                            "prompts": { "listChanged": false },
                            "resources": { "subscribe": false, "listChanged": false }
                        },
                        "serverInfo": {
                            "name": SERVER_NAME,
                            "version": SERVER_VERSION
                        },
                        "instructions": build_server_instructions(
                            &prefs.allowlist_tag,
                            prefs.can_trash,
                            self.config.project.as_deref()
                        )
                    }),
                )
            }
            "ping" => jsonrpc_result(id, json!({})),
            "tools/list" => {
                let prefs = read_mcp_prefs(&self.config.data_dir);
                if !prefs.enabled {
                    // Never wake Focus when MCP is disabled in Settings.
                    return Some(jsonrpc_result(id, json!({ "tools": [] })));
                }
                match self.send_ipc(&json!({ "method": "tools/list" })) {
                    Ok(resp) if resp.get("ok").and_then(Value::as_bool) == Some(true) => {
                        jsonrpc_result(
                            id,
                            resp.get("result").cloned().unwrap_or(json!({"tools": []})),
                        )
                    }
                    Ok(resp) => {
                        let err = resp
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Focus refused tools/list");
                        jsonrpc_error(id, -32000, err)
                    }
                    Err(err) => jsonrpc_error(id, -32000, &err),
                }
            }
            "prompts/list" => {
                let prefs = read_mcp_prefs(&self.config.data_dir);
                if !prefs.enabled {
                    return Some(jsonrpc_result(id, json!({ "prompts": [] })));
                }
                match self.send_ipc(&json!({ "method": "prompts/list" })) {
                    Ok(resp) if resp.get("ok").and_then(Value::as_bool) == Some(true) => {
                        jsonrpc_result(
                            id,
                            resp.get("result")
                                .cloned()
                                .unwrap_or(json!({"prompts": []})),
                        )
                    }
                    Ok(resp) => {
                        let err = resp
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Focus refused prompts/list");
                        jsonrpc_error(id, -32000, err)
                    }
                    Err(err) => jsonrpc_error(id, -32000, &err),
                }
            }
            "prompts/get" => {
                let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                match self.send_ipc(&json!({ "method": "prompts/get", "params": params })) {
                    Ok(resp) if resp.get("ok").and_then(Value::as_bool) == Some(true) => {
                        jsonrpc_result(id, resp.get("result").cloned().unwrap_or(json!({})))
                    }
                    Ok(resp) => {
                        let err = resp
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Focus prompts/get failed");
                        jsonrpc_error(id, -32602, err)
                    }
                    Err(err) => jsonrpc_error(id, -32000, &err),
                }
            }
            "resources/list" => {
                let prefs = read_mcp_prefs(&self.config.data_dir);
                if !prefs.enabled {
                    return Some(jsonrpc_result(id, json!({ "resources": [] })));
                }
                match self.send_ipc(&json!({ "method": "resources/list" })) {
                    Ok(resp) if resp.get("ok").and_then(Value::as_bool) == Some(true) => {
                        jsonrpc_result(
                            id,
                            resp.get("result")
                                .cloned()
                                .unwrap_or(json!({"resources": []})),
                        )
                    }
                    Ok(resp) => {
                        let err = resp
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Focus refused resources/list");
                        jsonrpc_error(id, -32000, err)
                    }
                    Err(err) => jsonrpc_error(id, -32000, &err),
                }
            }
            "resources/read" => {
                let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                match self.send_ipc(&json!({ "method": "resources/read", "params": params })) {
                    Ok(resp) if resp.get("ok").and_then(Value::as_bool) == Some(true) => {
                        jsonrpc_result(id, resp.get("result").cloned().unwrap_or(json!({})))
                    }
                    Ok(resp) => {
                        let err = resp
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Focus resources/read failed");
                        jsonrpc_error(id, -32002, err)
                    }
                    Err(err) => jsonrpc_error(id, -32000, &err),
                }
            }
            // Focus offers no resource templates, so a client that asks gets
            // an empty list rather than an error.
            "resources/templates/list" => jsonrpc_result(id, json!({ "resourceTemplates": [] })),
            "tools/call" => {
                let mut params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                if let Some(project) = &self.config.project {
                    scope_to_project(&mut params, project);
                }
                match self.send_ipc(&json!({ "method": "tools/call", "params": params })) {
                    Ok(resp) if resp.get("ok").and_then(Value::as_bool) == Some(true) => {
                        jsonrpc_result(id, resp.get("result").cloned().unwrap_or(json!({})))
                    }
                    Ok(resp) => {
                        let err = resp
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Focus tool call failed");
                        jsonrpc_result(
                            id,
                            json!({
                                "content": [{ "type": "text", "text": err }],
                                "isError": true
                            }),
                        )
                    }
                    Err(err) => jsonrpc_result(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": err }],
                            "isError": true
                        }),
                    ),
                }
            }
            other => jsonrpc_error(id, -32601, &format!("Method not found: {other}")),
        };
        Some(response)
    }
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

/// Runs the bridge on stdin and stdout until the client closes stdin, and
/// gives the exit code. `args` are those after `--mcp`, `data_dir` is
/// Focus's default data folder, and `focus_exe` the program to start in the
/// tray when Focus is closed.
pub fn run(args: Vec<OsString>, data_dir: Option<PathBuf>, focus_exe: PathBuf) -> i32 {
    let config = match Config::from_args(args, data_dir, focus_exe) {
        Ok(Parsed::Run(config)) => config,
        Ok(Parsed::Version) => {
            println!("{SERVER_NAME} {SERVER_VERSION}");
            return 0;
        }
        Err(err) => {
            eprintln!("focus --mcp: {err}");
            return 2;
        }
    };
    let mut bridge = Bridge::new(config);
    platform::quit_when_asked();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(msg) => bridge.handle_jsonrpc(msg),
            Err(err) => Some(jsonrpc_error(
                Value::Null,
                -32700,
                &format!("Parse error: {err}"),
            )),
        };
        if let Some(resp) = response
            && (serde_json::to_writer(&mut out, &resp).is_err()
                || out.write_all(b"\n").is_err()
                || out.flush().is_err())
        {
            break;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "focus-mcp-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn initialize_and_ping_succeed_without_launching_focus() {
        let dir = scratch_dir("init");
        let mut bridge = Bridge::new(Config {
            data_dir: dir.clone(),
            focus_exe: dir.join("nonexistent-focus.exe"),
            project: None,
        });

        let init = bridge
            .handle_jsonrpc(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-03-26" }
            }))
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "focus-mcp");
        assert!(init["result"]["capabilities"]["prompts"].is_object());
        assert!(init["result"]["capabilities"]["resources"].is_object());
        let instructions = init["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains("create_note_space"));
        assert!(instructions.contains("focus://guide"));
        // The cheap path comes before the rest: search, then replace_text
        // without a read.
        let cheap = instructions.find("Cheapest path first").unwrap();
        assert!(cheap < instructions.find("Canvas layout tips").unwrap());
        assert!(
            instructions[cheap..].find("search_ai_notes").unwrap()
                < instructions[cheap..].find("read_note").unwrap()
        );

        let ping = bridge
            .handle_jsonrpc(json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }))
            .unwrap();
        assert_eq!(ping["result"], json!({}));

        // Notification returns None.
        assert!(
            bridge
                .handle_jsonrpc(json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/initialized"
                }))
                .is_none()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_mcp_never_launches_focus_and_returns_empty_tools_and_clear_error() {
        let dir = scratch_dir("disabled");
        let mut bridge = Bridge::new(Config {
            data_dir: dir.clone(),
            focus_exe: dir.join("nonexistent-focus.exe"),
            project: None,
        });

        // No mcp.json => disabled by default.
        let list = bridge
            .handle_jsonrpc(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }))
            .unwrap();
        assert_eq!(list["result"]["tools"], json!([]));

        let prompts = bridge
            .handle_jsonrpc(json!({ "jsonrpc": "2.0", "id": 31, "method": "prompts/list" }))
            .unwrap();
        assert_eq!(prompts["result"]["prompts"], json!([]));

        let resources = bridge
            .handle_jsonrpc(json!({ "jsonrpc": "2.0", "id": 32, "method": "resources/list" }))
            .unwrap();
        assert_eq!(resources["result"]["resources"], json!([]));

        let call = bridge
            .handle_jsonrpc(json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "list_ai_notes", "arguments": {} }
            }))
            .unwrap();
        assert_eq!(call["result"]["isError"], json!(true));
        let msg = call["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            msg.contains("disabled in Focus Settings"),
            "unexpected message: {msg}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_narrows_lists_and_searches_and_tags_new_notes() {
        let mut list = json!({ "name": "list_ai_notes", "arguments": { "limit": 5 } });
        scope_to_project(&mut list, "focus-app");
        assert_eq!(list["arguments"]["tags"], json!(["focus-app"]));

        let mut own =
            json!({ "name": "search_ai_notes", "arguments": { "query": "x", "tags": [] } });
        scope_to_project(&mut own, "focus-app");
        assert_eq!(own["arguments"]["tags"], json!([]), "a call's own tags win");

        let mut create =
            json!({ "name": "create_note_space", "arguments": { "tags": ["diagram"] } });
        scope_to_project(&mut create, "focus-app");
        assert_eq!(create["arguments"]["tags"], json!(["diagram", "focus-app"]));
        scope_to_project(&mut create, "focus-app");
        assert_eq!(
            create["arguments"]["tags"],
            json!(["diagram", "focus-app"]),
            "once"
        );

        let mut read = json!({ "name": "read_note", "arguments": { "note_id": "x" } });
        scope_to_project(&mut read, "focus-app");
        assert!(
            read["arguments"].get("tags").is_none(),
            "other tools are left alone"
        );
    }

    #[test]
    fn arguments_after_mcp_read_a_project_and_refuse_strays() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        let dir = PathBuf::from("data");
        let Ok(Parsed::Run(config)) = Config::from_args(
            args(&["--project", "#focus-app"]),
            Some(dir.clone()),
            PathBuf::from("focus.exe"),
        ) else {
            panic!("a project parses");
        };
        assert_eq!(config.project.as_deref(), Some("focus-app"));
        assert_eq!(config.data_dir, dir);
        assert!(Config::from_args(args(&["--stray"]), Some(dir), PathBuf::new()).is_err());
    }

    #[test]
    fn instructions_mention_the_trash_only_when_it_is_on() {
        let on = build_server_instructions("ai", true, None);
        assert!(on.contains("`trash_note`") && on.contains("`restore_note`"));
        assert!(!on.contains("all edits support Ctrl+Z"));
        assert!(!build_server_instructions("ai", false, None).contains("trash_note"));
        let dir = scratch_dir("trash-prefs");
        let prefs = |json: &str| {
            std::fs::write(dir.join("mcp.json"), json).unwrap();
            read_mcp_prefs(&dir).can_trash
        };
        assert!(prefs(
            r#"{"enabled":true,"notes_access":"read_write","allow_trash":true}"#
        ));
        assert!(!prefs(
            r#"{"enabled":true,"notes_access":"read_only","allow_trash":true}"#
        ));
        assert!(!prefs(r#"{"enabled":true,"notes_access":"read_write"}"#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resource_templates_are_an_empty_list_not_an_error() {
        let dir = scratch_dir("templates");
        let mut bridge = Bridge::new(Config {
            data_dir: dir.clone(),
            focus_exe: dir.join("nonexistent-focus.exe"),
            project: None,
        });
        let reply = bridge
            .handle_jsonrpc(
                json!({ "jsonrpc": "2.0", "id": 9, "method": "resources/templates/list" }),
            )
            .unwrap();
        assert_eq!(reply["result"]["resourceTemplates"], json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
