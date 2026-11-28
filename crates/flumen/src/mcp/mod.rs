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

pub(crate) use canvas_json::{parse_canvas_spec, parse_tint};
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

/// How long the first start after M31c waits for the one-time pass's tags
/// to reach the disk before it records the pass.
const TAG_PASS_FLUSH: Duration = Duration::from_secs(5);

/// Gives the library the AI tag from `settings`, and on the first start
/// after M31c tags every note already in a shared folder, once. The pass
/// is recorded in `mcp.json`, so a tag the user takes off later stays off.
fn tag_shared_notes_once(
    library: &Entity<AppLibrary>,
    store: &Writer,
    settings: &mut McpSettings,
    data_dir: &std::path::Path,
    cx: &mut App,
) {
    let now = crate::clock::Clock::now(cx);
    library.update(cx, |library, cx| {
        let flush = || store.flush(TAG_PASS_FLUSH).is_ok();
        if tag_pass(library, settings, data_dir, now, flush) != TagPass::NotRun {
            cx.notify();
        }
    });
}

/// What `tag_pass` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TagPass {
    /// It ran before, or couldn't be recorded, so it didn't run.
    NotRun,
    /// It ran, but its tags didn't reach the disk, so it isn't recorded
    /// and runs again next time.
    Unrecorded,
    /// It ran and is recorded, after its tags reached the disk; how many
    /// notes took the tag.
    Recorded(usize),
}

/// `tag_shared_notes_once` on the library itself. The pass runs only when
/// its record can be saved: a `mcp.json` that didn't load as written is
/// never saved over, and one that can't be written (read-only, say) would
/// let the pass run on every start and tag again the notes the user hid.
/// The record is saved only after `flush` says the tags are on disk, so a
/// crash between the two runs the pass again rather than never.
fn tag_pass<P: flumen_model::Persist>(
    library: &mut flumen_model::Library<P>,
    settings: &mut McpSettings,
    data_dir: &std::path::Path,
    now: flumen_model::Timestamp,
    flush: impl FnOnce() -> bool,
) -> TagPass {
    library.set_ai_tag(&settings.allowlist_tag);
    if settings.shared_notes_tagged
        || !McpSettings::safe_to_save_loaded(data_dir)
        || settings.save(data_dir).is_err()
    {
        return TagPass::NotRun;
    }
    let tagged = library.tag_shared_notes(now);
    if tagged > 0 && !flush() {
        return TagPass::Unrecorded;
    }
    settings.shared_notes_tagged = true;
    if settings.save(data_dir).is_err() {
        // Written a moment ago, so this is rare; it runs again next time.
        settings.shared_notes_tagged = false;
        return TagPass::Unrecorded;
    }
    TagPass::Recorded(tagged)
}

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
        tag_shared_notes_once(&library, &store, &mut settings, &data_dir, cx);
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
        if self.settings.allowlist_tag != next.allowlist_tag {
            // The AI tag moves: every note that carried the old one carries
            // the new one instead, and the old one is gone, so no note
            // keeps a tag that would share it again under the old name.
            let tag = next.allowlist_tag.clone();
            self.library.update(cx, |library, cx| {
                if library.move_ai_tag(&tag) {
                    cx.notify();
                }
            });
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

#[cfg(test)]
mod tag_pass_tests {
    use std::path::{Path, PathBuf};

    use flumen_model::{Change, Layout, Library, Page, Snapshot, SpaceId, Timestamp, UiState};

    use super::{McpSettings, TagPass, tag_pass};

    type Lib = Library<Vec<Vec<Change>>>;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    /// A data folder of its own for each test, removed when it ends.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir =
                std::env::temp_dir().join(format!("flumen-tag-pass-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let file = McpSettings::file_path(&self.0);
            if let Ok(meta) = std::fs::metadata(&file) {
                let mut perms = meta.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                let _ = std::fs::set_permissions(&file, perms);
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A library as one from before M31c looks to a pass for `agents`: a
    /// shared folder whose note doesn't carry `#agents`.
    fn before_m31c() -> (Lib, SpaceId) {
        let mut lib: Lib = Library::open(
            Snapshot {
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            t(0),
        );
        let shared = lib.create_folder("Shared", None, t(1)).unwrap();
        lib.set_folder_shared(shared, true, t(2)).unwrap();
        let note = lib.new_note(Layout::Pages, t(3)).unwrap();
        lib.set_space_folder(note, Some(shared)).unwrap();
        (lib, note)
    }

    fn agents() -> McpSettings {
        McpSettings {
            allowlist_tag: "agents".into(),
            ..McpSettings::default()
        }
    }

    #[test]
    fn the_pass_tags_shared_notes_once_and_records_it_after_the_flush() {
        let dir = Dir::new("once");
        let (mut lib, note) = before_m31c();
        let mut settings = agents();
        let mut flushed = false;
        let pass = tag_pass(&mut lib, &mut settings, dir.path(), t(4), || {
            flushed = true;
            true
        });
        assert_eq!(pass, TagPass::Recorded(1));
        assert!(flushed, "the tags reached the disk before the record");
        assert_eq!(lib.ai_tag().as_str(), "agents");
        assert!(lib.is_ai_note(note, "agents"));
        assert!(McpSettings::load(dir.path()).shared_notes_tagged);
        // Taken off by hand, it stays off: the pass never runs again.
        let tag = lib.ai_tag_id("agents").unwrap();
        lib.untag_space(note, tag).unwrap();
        let mut again = McpSettings::load(dir.path());
        let pass = tag_pass(&mut lib, &mut again, dir.path(), t(5), || true);
        assert_eq!(pass, TagPass::NotRun);
        assert!(!lib.is_ai_note(note, "agents"));
    }

    #[test]
    fn a_pass_whose_tags_dont_reach_the_disk_isnt_recorded() {
        let dir = Dir::new("flush");
        let (mut lib, note) = before_m31c();
        let mut settings = agents();
        let pass = tag_pass(&mut lib, &mut settings, dir.path(), t(4), || false);
        assert_eq!(pass, TagPass::Unrecorded);
        assert!(lib.is_ai_note(note, "agents"), "tagged in memory");
        assert!(!settings.shared_notes_tagged);
        assert!(
            !McpSettings::load(dir.path()).shared_notes_tagged,
            "runs again"
        );
    }

    #[test]
    fn a_pass_that_cant_be_recorded_doesnt_run() {
        // Read-only: the pass would run on every start.
        let dir = Dir::new("readonly");
        let (mut lib, note) = before_m31c();
        let file = McpSettings::file_path(dir.path());
        std::fs::write(&file, b"{\"enabled\": false}").unwrap();
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&file, perms).unwrap();
        let mut settings = agents();
        let pass = tag_pass(&mut lib, &mut settings, dir.path(), t(4), || true);
        assert_eq!(pass, TagPass::NotRun);
        assert!(!lib.is_ai_note(note, "agents"));
        assert_eq!(
            lib.ai_tag().as_str(),
            "agents",
            "the tag is set all the same"
        );

        // Not loaded as written: never saved over.
        let dir = Dir::new("broken");
        let (mut lib, note) = before_m31c();
        let file = McpSettings::file_path(dir.path());
        std::fs::write(&file, b"not json").unwrap();
        let mut broken = McpSettings::load(dir.path());
        broken.allowlist_tag = "agents".into();
        let pass = tag_pass(&mut lib, &mut broken, dir.path(), t(4), || true);
        assert_eq!(pass, TagPass::NotRun);
        assert!(!lib.is_ai_note(note, "agents"));
        assert_eq!(std::fs::read(&file).unwrap(), b"not json");
    }
}
