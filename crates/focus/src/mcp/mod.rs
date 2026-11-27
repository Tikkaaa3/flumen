//! Opt-in Local AI (MCP) bridge hosted inside Focus.
//!
//! When disabled (default), `McpBridge` spawns ZERO threads and opens ZERO
//! pipes. When enabled in Settings, it hosts a user-private Windows Named Pipe
//! and dispatches every request silently on GPUI's `App` through `Library` and
//! `Tx`.

mod canvas_json;
mod clients;
mod images;
mod settings;
mod settings_ui;
// Connect (M31) writes the rendered skill into each app; until then only
// the tests call it.
#[allow(dead_code)]
mod skill;
mod tools;
mod validate;

use std::path::PathBuf;
use std::sync::mpsc;

use focus_store::Writer;
use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde_json::{Value, json};

pub(crate) use canvas_json::parse_canvas_spec;
pub use settings::{McpCommand, McpSettings, NotesAccess, mcp_command};
pub use settings_ui::LocalAiSettings;

use crate::platform::PipeServer;
use crate::shell::AppLibrary;

/// Global handle to the running `McpBridge` entity so Settings can read and
/// update MCP preferences live.
#[derive(Clone)]
pub struct McpHandle(pub Entity<McpBridge>);

impl Global for McpHandle {}

struct Incoming {
    payload: Vec<u8>,
    reply: mpsc::SyncSender<Vec<u8>>,
}

/// Manages the opt-in Local AI (MCP) settings and user-private Named Pipe
/// listener lifecycle.
pub struct McpBridge {
    library: Entity<AppLibrary>,
    store: Writer,
    data_dir: PathBuf,
    /// False during `--replay` / `--exit-after-first-frame` so scripted runs
    /// never bind a system Named Pipe.
    server_allowed: bool,
    settings: McpSettings,
    server: Option<PipeServer>,
    pump: Option<Task<()>>,
    save_error: Option<String>,
    pipe_error: Option<String>,
}

impl McpBridge {
    pub fn init(
        library: Entity<AppLibrary>,
        store: Writer,
        data_dir: PathBuf,
        start_server: bool,
        cx: &mut App,
    ) -> Entity<McpBridge> {
        let settings = McpSettings::load(&data_dir);
        let entity = cx.new(|cx| {
            let mut bridge = McpBridge {
                library,
                store,
                data_dir,
                server_allowed: start_server,
                settings,
                server: None,
                pump: None,
                save_error: None,
                pipe_error: None,
            };
            if bridge.server_allowed && bridge.settings.enabled {
                bridge.start_server(cx);
            }
            bridge
        });
        cx.set_global(McpHandle(entity.clone()));
        entity
    }

    pub fn settings(&self) -> &McpSettings {
        &self.settings
    }

    pub fn is_listening(&self) -> bool {
        self.server.as_ref().is_some_and(PipeServer::is_alive)
    }

    pub fn last_error(&self) -> Option<String> {
        match (&self.save_error, &self.pipe_error) {
            (Some(s), Some(p)) => Some(format!("{s} ({p})")),
            (Some(s), None) => Some(s.clone()),
            (None, Some(p)) => Some(p.clone()),
            (None, None) => None,
        }
    }

    /// Updates settings, persists `mcp.json`, and starts or stops the Named
    /// Pipe server immediately so toggling off leaves zero background threads.
    pub fn update_settings(&mut self, next: McpSettings, cx: &mut Context<Self>) {
        if self.settings == next {
            return;
        }
        self.settings = next;
        self.save_error = self
            .settings
            .save(&self.data_dir)
            .err()
            .map(|err| format!("Couldn't save mcp.json: {err}"));

        if self.settings.enabled {
            if self.server_allowed && !self.is_listening() {
                self.stop_server();
                self.start_server(cx);
            }
        } else {
            self.stop_server();
            self.pipe_error = None;
        }
        cx.notify();
    }

    /// Clean shutdown on app quit.
    pub fn before_quit(&mut self) {
        self.stop_server();
    }

    fn start_server(&mut self, cx: &mut Context<Self>) {
        if !self.server_allowed || self.is_listening() {
            return;
        }
        let (tx, rx) = async_channel::unbounded::<Incoming>();
        let started = PipeServer::start(&self.data_dir, move |payload| {
            let (reply_tx, reply_rx) = mpsc::sync_channel::<Vec<u8>>(1);
            if tx
                .send_blocking(Incoming {
                    payload,
                    reply: reply_tx,
                })
                .is_err()
            {
                return serde_json::to_vec(&json!({
                    "ok": false,
                    "error": "Focus is shutting down."
                }))
                .unwrap_or_default();
            }
            reply_rx.recv().unwrap_or_else(|_| {
                serde_json::to_vec(&json!({
                    "ok": false,
                    "error": "Focus closed before responding."
                }))
                .unwrap_or_default()
            })
        });

        match started {
            Ok(server) => {
                self.server = Some(server);
                self.pipe_error = None;
                let library = self.library.clone();
                let store = self.store.clone();
                let task = cx.spawn(async move |bridge, cx| {
                    while let Ok(incoming) = rx.recv().await {
                        let settings = match bridge.update(cx, |b, _| b.settings.clone()) {
                            Ok(s) => s,
                            Err(_) => break,
                        };
                        let response = match serde_json::from_slice::<Value>(&incoming.payload) {
                            Ok(req) => {
                                tools::handle_ipc_request(
                                    req,
                                    library.clone(),
                                    store.clone(),
                                    settings,
                                    cx,
                                )
                                .await
                            }
                            Err(err) => json!({
                                "ok": false,
                                "error": format!("Invalid JSON request: {err}")
                            }),
                        };
                        let bytes = serde_json::to_vec(&response).unwrap_or_default();
                        let _ = incoming.reply.send(bytes);
                    }
                });
                self.pump = Some(task);
            }
            Err(err) => {
                self.pipe_error = Some(err);
            }
        }
    }

    fn stop_server(&mut self) {
        // CRITICAL: drop the GPUI async pump FIRST so `rx` and any in-flight
        // `Incoming.reply` sender drop immediately, unblocking `reply_rx.recv()`
        // on the pipe thread before `server.stop()` calls `JoinHandle::join()`.
        self.pump = None;
        if let Some(server) = self.server.take() {
            server.stop();
        }
    }
}

impl Drop for McpBridge {
    fn drop(&mut self) {
        self.stop_server();
    }
}

/// Global lookup helper.
pub fn get(cx: &App) -> Option<Entity<McpBridge>> {
    cx.try_global::<McpHandle>().map(|h| h.0.clone())
}
