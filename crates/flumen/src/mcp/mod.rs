//! Opt-in Local AI (MCP) bridge hosted inside Flumen.
//!
//! When disabled (default), `McpBridge` spawns ZERO threads and opens ZERO
//! pipes. When enabled in Settings, it hosts a user-private Windows Named Pipe
//! and dispatches every request silently on GPUI's `App` through `Library` and
//! `Tx`.

mod block;
mod canvas_json;
mod clients;
mod connect;
mod images;
mod publish;
mod settings;
mod settings_ui;
// The skill's template checks are for its tests.
#[allow(dead_code)]
mod skill;
mod tools;
mod validate;

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use flumen_store::Writer;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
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
    /// The model each AI app said it runs, for note history.
    memory: Arc<tools::ModelMemory>,
    /// What the last publish into the connected apps reported.
    report: publish::Report,
    /// What the apps hold now: the snapshot and settings last published.
    published: Option<(publish::Snapshot, McpSettings)>,
    /// The publish waiting or running; a newer one replaces it.
    publishing: Option<Task<()>>,
    /// The notes changed while a publish ran, so another one follows it.
    again: bool,
    _watch: Option<Subscription>,
}

/// How long Flumen waits after a change before it rewrites the apps'
/// copies, so typing in Preferences writes once.
const PUBLISH_DELAY: Duration = Duration::from_secs(3);

impl McpBridge {
    pub fn init(
        library: Entity<AppLibrary>,
        store: Writer,
        data_dir: PathBuf,
        start_server: bool,
        cx: &mut App,
    ) -> Entity<McpBridge> {
        let mut settings = McpSettings::load(&data_dir);
        // Apps set up by MCP before M31 show as connected by MCP. Only
        // mcp.json changes: their own files stay until the user acts. A
        // mcp.json that didn't load as written is never saved over.
        if start_server
            && McpSettings::safe_to_save_loaded(&data_dir)
            && clients::adopt_old_connections(
                &clients::EnvDirs::from_system(),
                &mcp_command(),
                &mut settings,
            )
        {
            let _ = settings.save(&data_dir);
        }
        let memory = Arc::new(tools::ModelMemory::in_folder(&data_dir));
        let entity = cx.new(|cx| {
            // A change to the notes may change Preferences or `Skills/`.
            let watch = start_server.then(|| {
                cx.observe(&library, |bridge: &mut McpBridge, _, cx| {
                    // A publish under way loads notes, which changes the
                    // library too: let it finish, then look again.
                    match bridge.publishing.is_some() {
                        true => bridge.again = true,
                        false => bridge.republish(false, PUBLISH_DELAY, cx),
                    }
                })
            });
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
                memory,
                report: publish::Report::default(),
                published: None,
                publishing: None,
                again: false,
                _watch: watch,
            };
            if bridge.server_allowed && bridge.settings.enabled {
                bridge.start_server(cx);
            }
            // A new Flumen may have a new skill or a new path: bring the
            // apps' copies up to date once it has loaded.
            bridge.republish(true, PUBLISH_DELAY, cx);
            bridge
        });
        cx.set_global(McpHandle(entity.clone()));
        entity
    }

    pub fn settings(&self) -> &McpSettings {
        &self.settings
    }

    pub fn library(&self) -> &Entity<AppLibrary> {
        &self.library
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
        let republish = self.settings.enabled != next.enabled
            || self.settings.notes_access != next.notes_access
            || self.settings.allow_tasks != next.allow_tasks
            || self.settings.allow_timer != next.allow_timer
            || self.settings.allow_trash != next.allow_trash
            || self.settings.allowlist_tag != next.allowlist_tag
            || self.settings.connections != next.connections
            || self.settings.connected != next.connected;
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
        if republish {
            self.republish(false, Duration::ZERO, cx);
        }
        cx.notify();
    }

    /// What the last publish into the connected apps reported.
    pub fn report(&self) -> &publish::Report {
        &self.report
    }

    /// Rewrites what every connected app holds, after `delay`, when what
    /// Flumen shares or the settings changed since the last time (or always,
    /// with `force`). The files are written off the UI thread.
    pub fn republish(&mut self, force: bool, delay: Duration, cx: &mut Context<Self>) {
        if !self.server_allowed || !self.settings.enabled || self.settings.connected.is_empty() {
            return;
        }
        let dirs = clients::EnvDirs::from_system();
        if !publish::home_matches(&self.settings, dirs.home()) {
            // Set up under another home folder, or listed by hand: write
            // nothing until the user connects them here.
            self.report = publish::Report {
                problems: vec![
                    "The connected apps were set up for another user folder, so Flumen left them alone. Disconnect and connect them again here.".to_owned(),
                ],
                notes: vec![],
            };
            return;
        }
        if force {
            self.published = None;
        }
        let library = self.library.clone();
        let store = self.store.clone();
        let settings = self.settings.clone();
        let disconnects = publish::disconnects();
        self.publishing = Some(cx.spawn(async move |bridge, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let snapshot =
                connect::gather_snapshot(library, store, settings.allowlist_tag.clone(), cx).await;
            let key = (snapshot, settings);
            let same = bridge
                .update(cx, |b, _| b.published.as_ref() == Some(&key))
                .unwrap_or(true);
            if same {
                let _ = bridge.update(cx, |b, cx| {
                    b.publishing = None;
                    b.follow_up(cx);
                    cx.notify();
                });
                return;
            }
            let (snapshot, settings) = key;
            let (report, snapshot, settings) = cx
                .background_spawn(async move {
                    let _writing = publish::writing();
                    // A disconnect since this started wins: write nothing.
                    if publish::disconnects() != disconnects {
                        return (publish::Report::default(), snapshot, settings);
                    }
                    let all = clients::detect_clients(&mcp_command(), &settings);
                    let command = connect::flumen_command();
                    let report = publish::publish_all(
                        &all,
                        &publish::Publish {
                            settings: &settings,
                            snapshot: &snapshot,
                            command: command.as_deref(),
                            mcp: &mcp_command(),
                        },
                    );
                    (report, snapshot, settings)
                })
                .await;
            let _ = bridge.update(cx, |b, cx| {
                // Settings that changed while this ran publish again.
                if b.settings == settings {
                    b.published = Some((snapshot, settings));
                }
                b.report = report;
                b.publishing = None;
                b.follow_up(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Starts the publish a change during the last one asked for.
    fn follow_up(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.again) {
            self.republish(false, PUBLISH_DELAY, cx);
        }
    }

    /// Connects `kind` with `way`: Flumen remembers it and writes its files.
    pub fn connect_app(
        &mut self,
        kind: clients::ClientKind,
        way: settings::WayIn,
        cx: &mut Context<Self>,
    ) {
        let mut next = self.settings.clone();
        let home = clients::EnvDirs::from_system()
            .home()
            .map(|home| home.to_string_lossy().into_owned());
        if next.connected_home != home {
            // Apps listed for another home folder aren't set up here.
            next.connected.clear();
            next.adopted.clear();
            next.connected_home = home;
        }
        next.connected.insert(kind.key().to_owned(), way);
        // Set up by Flumen now, so its files are Flumen's to keep current.
        next.adopted.remove(kind.key());
        self.report = publish::Report::default();
        self.update_settings(next, cx);
        self.republish(true, Duration::ZERO, cx);
    }

    /// Disconnects the apps in `kinds`: everything Flumen wrote for each is
    /// removed, except what another connected app still reads.
    pub fn disconnect_apps(&mut self, kinds: &[clients::ClientKind], cx: &mut Context<Self>) {
        let all = clients::detect_clients(&mcp_command(), &self.settings);
        let mut next = self.settings.clone();
        for kind in kinds {
            next.connected.remove(kind.key());
            next.adopted.remove(kind.key());
        }
        if next.connected.is_empty() {
            next.connected_home = None;
        }
        let mut report = publish::Report::default();
        {
            // A publish under way finishes first; one that hasn't written
            // yet then writes nothing.
            let _writing = publish::writing();
            publish::note_disconnect();
            for kind in kinds {
                if let Some(client) = all.iter().find(|c| c.kind == *kind) {
                    report.absorb(publish::disconnect_app(client, &all, &next));
                }
            }
        }
        // A publish that started before must not write them back.
        self.publishing = None;
        self.published = None;
        self.report = report;
        self.update_settings(next, cx);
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
                    "error": "Flumen is shutting down."
                }))
                .unwrap_or_default();
            }
            reply_rx.recv().unwrap_or_else(|_| {
                serde_json::to_vec(&json!({
                    "ok": false,
                    "error": "Flumen closed before responding."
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
                let data_dir = self.data_dir.clone();
                let memory = self.memory.clone();
                let task = cx.spawn(async move |bridge, cx| {
                    while let Ok(incoming) = rx.recv().await {
                        let settings = match bridge.update(cx, |b, _| b.settings.clone()) {
                            Ok(s) => s,
                            Err(_) => break,
                        };
                        let response = match serde_json::from_slice::<Value>(&incoming.payload) {
                            Ok(req)
                                if req.get("method").and_then(Value::as_str)
                                    == Some("instructions") =>
                            {
                                connect::instructions_reply(
                                    &req,
                                    library.clone(),
                                    store.clone(),
                                    &settings,
                                    cx,
                                )
                                .await
                            }
                            Ok(req) => {
                                tools::handle_ipc_request(
                                    req,
                                    library.clone(),
                                    store.clone(),
                                    settings,
                                    data_dir.clone(),
                                    memory.clone(),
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

/// The `flumen` skill as the MCP bridge serves it for the data folder
/// `data_dir`: rendered for MCP and that folder's settings, and nothing
/// when Local AI is off or notes can't be read.
pub fn mcp_skill_files(data_dir: &std::path::Path) -> Vec<(String, String)> {
    let settings = McpSettings::load(data_dir);
    if !settings.enabled || !settings.notes_access.can_read() {
        return Vec::new();
    }
    let flavor = skill::SkillFlavor::for_settings(skill::SkillVia::Mcp, &settings, "flumen");
    skill::rendered_skill_files(&flavor)
        .into_iter()
        .map(|(path, text)| (path.to_owned(), text))
        .collect()
}

/// The one-call jobs the MCP server's instructions list for the data
/// folder `data_dir`, in MCP form, with only the tools that are on there:
/// the same list Connect writes into an app's instructions.
pub fn mcp_jobs(data_dir: &std::path::Path) -> String {
    let settings = McpSettings::load(data_dir);
    if !settings.enabled {
        return String::new();
    }
    let flavor = skill::SkillFlavor::for_settings(skill::SkillVia::Mcp, &settings, "flumen");
    skill::one_call_jobs(&flavor, settings.notes_access.can_read())
}

/// Global lookup helper.
pub fn get(cx: &App) -> Option<Entity<McpBridge>> {
    cx.try_global::<McpHandle>().map(|h| h.0.clone())
}
