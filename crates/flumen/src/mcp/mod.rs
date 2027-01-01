//! The opt-in bridge for AI apps, hosted inside Flumen.
//!
//! When disabled (default), `McpBridge` spawns ZERO threads and opens ZERO
//! pipes. When enabled in Settings, it hosts a user-private Windows Named Pipe
//! and dispatches every request silently on GPUI's `App` through `Library` and
//! `Tx`.

mod block;
mod canvas_json;
pub(crate) mod changes;
mod clients;
mod connect;

mod images;
mod json_text;
mod publish;
mod settings;
mod settings_ui;
mod shared;
mod skill;
mod tools;
mod validate;
#[cfg_attr(target_os = "macos", path = "words/macos.rs")]
#[cfg_attr(not(target_os = "macos"), path = "words/windows.rs")]
mod words;

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use flumen_store::Writer;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use serde_json::{Value, json};

pub(crate) use canvas_json::{parse_canvas_spec, parse_tint};
pub use settings::{AskLevel, McpCommand, McpSettings, NotesAccess, mcp_command};
pub use settings_ui::LocalAiSettings;

use crate::platform::PipeServer;
use crate::shell::AppLibrary;

/// An AI app saved to the notes Connect copies: the notes page shows
/// `text` with Undo, which undoes each of `ids` in Recent AI changes.
pub struct AiSaved {
    pub text: String,
    pub ids: Vec<u64>,
}

impl gpui::EventEmitter<AiSaved> for McpBridge {}

/// Flumen took what isn't plain text out of notes that came into the
/// shared ones: the notes page says so once.
pub struct SharedCleaned {
    pub text: String,
}

impl gpui::EventEmitter<SharedCleaned> for McpBridge {}

/// The file in the data folder that records which shared notes were
/// cleaned once: a History restore of the old text isn't cleaned again at
/// the next start.
const CLEANED_FILE: &str = "shared-cleaned.json";

/// The shared notes cleaned once, as recorded in `data_dir`; none when the
/// record is missing or can't be read, so each is cleaned once again.
pub(crate) fn load_cleaned(
    data_dir: &std::path::Path,
) -> std::collections::BTreeSet<flumen_model::SpaceId> {
    read_ids(data_dir, CLEANED_FILE)
}

fn read_ids(
    data_dir: &std::path::Path,
    name: &str,
) -> std::collections::BTreeSet<flumen_model::SpaceId> {
    std::fs::read(data_dir.join(name))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .map(|ids| {
            ids.iter()
                .filter_map(|id| flumen_model::SpaceId::parse_str(id))
                .collect()
        })
        .unwrap_or_default()
}

/// [`clean_shared`], with `cleaned` kept in `data_dir` for good.
pub(crate) fn keep_shared_plain(
    lib: &mut AppLibrary,
    tag: &str,
    cleaned: &mut std::collections::BTreeSet<flumen_model::SpaceId>,
    data_dir: &std::path::Path,
    now: flumen_model::Timestamp,
) -> usize {
    let was = cleaned.clone();
    let took = clean_shared(lib, tag, cleaned, now);
    if *cleaned != was {
        let ids: Vec<String> = cleaned.iter().map(ToString::to_string).collect();
        let bytes = serde_json::to_vec(&ids).unwrap_or_default();
        let _ = flumen_store::write_atomic(&data_dir.join(CLEANED_FILE), &bytes);
    }
    took
}

/// Names the notes Connect copies (with the AI tag `tag`) to the library,
/// so the user's typing into one lands as plain text, and cleans each one
/// that came in since (`cleaned` holds those done) once, with a version
/// first. Gives how many characters it took out. Only a note whose text is
/// in memory is cleaned; the rest wait for their load.
pub(crate) fn clean_shared(
    lib: &mut AppLibrary,
    tag: &str,
    cleaned: &mut std::collections::BTreeSet<flumen_model::SpaceId>,
    now: flumen_model::Timestamp,
) -> usize {
    let ids: std::collections::BTreeSet<flumen_model::SpaceId> =
        connect::shared_ids(lib, tag).into_iter().collect();
    cleaned.retain(|id| ids.contains(id));
    let fresh: Vec<flumen_model::SpaceId> = ids
        .iter()
        .filter(|id| !cleaned.contains(id) && lib.document(**id).is_some())
        .copied()
        .collect();
    lib.set_plain_notes(ids);
    let mut took = 0;
    for id in fresh {
        took += lib.clean_unplain(id, now);
        cleaned.insert(id);
    }
    took
}

/// Global handle to the running `McpBridge` entity so Settings can read and
/// update MCP preferences live.
#[derive(Clone)]
pub struct McpHandle(pub Entity<McpBridge>);

impl Global for McpHandle {}

struct Incoming {
    payload: Vec<u8>,
    reply: mpsc::SyncSender<Vec<u8>>,
}

/// Manages the opt-in settings for AI apps and the user-private Named Pipe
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
    /// What AI apps saved to the notes Connect copies, for the receipts,
    /// the notices, and Recent AI changes.
    pub(crate) changes: changes::Changes,
    /// Why the last Undo in Recent AI changes didn't put a change back,
    /// and the note whose History would.
    pub(crate) undo_said: Option<(String, Option<flumen_model::SpaceId>)>,
    /// The shared notes cleaned of what isn't plain text once, kept in
    /// the data folder.
    cleaned: std::collections::BTreeSet<flumen_model::SpaceId>,
    _watch: Option<Subscription>,
}

/// How long Flumen waits after a change before it rewrites the apps'
/// copies, so typing in Preferences writes once.
const PUBLISH_DELAY: Duration = Duration::from_secs(3);

/// How long the first start with the one-time pass waits for its tags
/// to reach the disk before it records the pass.
const TAG_PASS_FLUSH: Duration = Duration::from_secs(5);

/// Whether the one-time pass tags the notes already in a shared folder. No
/// Flumen on a Mac ever shared a folder without tagging its notes, and none on
/// Windows since 1.0, so there a note without the tag in a shared folder is
/// one the person hid.
const PASS_TAGS_NOTES: bool = !cfg!(target_os = "macos");

/// Gives the library the AI tag from `settings`, and on the first start
/// that has the pass tags every note already in a shared folder, once, where
/// [`PASS_TAGS_NOTES`] says so. The pass is recorded in `mcp.json`, so a tag
/// the user takes off later stays off.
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
        let pass = tag_pass(library, settings, data_dir, now, PASS_TAGS_NOTES, flush);
        if pass != TagPass::NotRun {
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

/// Where no bridge runs, the library still takes the tag `mcp.json` names, if
/// the data folder came with one: a note moved out of a shared folder loses
/// the tag that shares it, so no AI app sees it back on the other system.
/// Changes no file.
pub fn keep_sharing_tag(library: &Entity<AppLibrary>, data_dir: &std::path::Path, cx: &mut App) {
    let tag = McpSettings::load(data_dir).allowlist_tag;
    library.update(cx, |library, _| library.set_ai_tag(&tag));
}

/// `tag_shared_notes_once` on the library itself. The pass runs only when
/// its record can be saved: a `mcp.json` that didn't load as written is
/// never saved over, and one that can't be written (read-only, say) would
/// let the pass run on every start and tag again the notes the user hid.
/// The record is saved only after `flush` says the tags are on disk, so a
/// crash between the two runs the pass again rather than never.
///
/// Without `tags` it tags no note and only saves the record, so the folder
/// never gets the pass on another system either. A folder can lack the record
/// though its notes had the pass: a backup doesn't hold `mcp.json`.
fn tag_pass<P: flumen_model::Persist>(
    library: &mut flumen_model::Library<P>,
    settings: &mut McpSettings,
    data_dir: &std::path::Path,
    now: flumen_model::Timestamp,
    tags: bool,
    flush: impl FnOnce() -> bool,
) -> TagPass {
    library.set_ai_tag(&settings.allowlist_tag);
    if settings.shared_notes_tagged
        || !McpSettings::safe_to_save_loaded(data_dir)
        || settings.save(data_dir).is_err()
    {
        return TagPass::NotRun;
    }
    let tagged = match tags {
        true => library.tag_shared_notes(now),
        false => 0,
    };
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
        // Connect is taken to be this Flumen's when none is recorded. A
        // mcp.json that didn't load as written is never saved over.
        if start_server
            && McpSettings::safe_to_save_loaded(&data_dir)
            && settings.connected_exe.is_none()
            && !settings.connected.is_empty()
        {
            settings.connected_exe = this_exe();
            let _ = settings.save(&data_dir);
        }
        // The publish below then gives the apps the new path.
        #[cfg(target_os = "macos")]
        if start_server
            && McpSettings::safe_to_save_loaded(&data_dir)
            && let Ok(exe) = std::env::current_exe()
            && connect::took_its_place(&settings, clients::EnvDirs::from_system().home(), &exe)
        {
            settings.connected_exe = this_exe();
            let _ = settings.save(&data_dir);
        }
        tag_shared_notes_once(&library, &store, &mut settings, &data_dir, cx);
        let memory = Arc::new(tools::ModelMemory::in_folder(&data_dir));
        forget_held_file(&data_dir);
        let changes = changes::Changes::load(&data_dir);
        let cleaned = load_cleaned(&data_dir);
        let entity = cx.new(|cx| {
            // A change to the notes may change Preferences or `Skills/`.
            let watch = start_server.then(|| {
                cx.observe(&library, |bridge: &mut McpBridge, _, cx| {
                    bridge.keep_shared_plain(cx);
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
                changes,
                undo_said: None,
                cleaned,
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

    /// Whether AI apps' notes still have the layout from before the AI
    /// folder, at the top level, so Settings and the notes bar offer Move.
    pub(crate) fn home_at_top(&self, cx: &App) -> bool {
        self.home(cx).is_some_and(flumen_model::AiHome::is_top)
    }

    /// Whether the person's own folder named `AI`, which AI apps can't
    /// see, takes the AI folder's name, so Settings says so and offers no
    /// Move.
    pub(crate) fn home_taken(&self, cx: &App) -> bool {
        self.home(cx) == Some(flumen_model::AiHome::Taken)
    }

    /// AI apps' home while they are on.
    fn home(&self, cx: &App) -> Option<flumen_model::AiHome> {
        self.settings.enabled.then(|| {
            self.library.read(cx).ai_home(&flumen_model::AiScope::new(
                self.settings.allowlist_tag.clone(),
            ))
        })
    }

    /// Moves AI apps' notes from the older top-level layout into the AI
    /// folder, once the top-level `Index` is loaded: one step, which
    /// [`McpBridge::undo_home_move`] puts back. `None` when there was
    /// nothing to move.
    pub(crate) fn move_home(
        this: &Entity<McpBridge>,
        cx: &mut App,
    ) -> Task<Option<flumen_model::HomeMove>> {
        let bridge = this.read(cx);
        let tag = bridge.settings.allowlist_tag.clone();
        let (library, store) = (bridge.library.clone(), bridge.store.clone());
        cx.spawn(async move |cx| {
            let index = cx.update(|cx| library.read(cx).ai_home_move_index(&tag));
            if let Some(index) = index
                && cx.update(|cx| library.read(cx).needs_document(index))
            {
                let task = cx.update(|cx| crate::loads::load(&store, &library, index, cx));
                let _ = task.await;
            }
            cx.update(|cx| {
                let now = crate::clock::Clock::now(cx);
                library.update(cx, |lib, cx| {
                    let names = tools::home_move_names(lib, &tag);
                    let moved = lib.move_ai_home(&tag, &names, now).ok()?;
                    cx.notify();
                    (!moved.is_empty()).then_some(moved)
                })
            })
        })
    }

    /// Puts back what [`McpBridge::move_home`] did.
    pub(crate) fn undo_home_move(
        this: &Entity<McpBridge>,
        moved: &flumen_model::HomeMove,
        cx: &mut App,
    ) {
        let bridge = this.read(cx);
        let (tag, library) = (
            bridge.settings.allowlist_tag.clone(),
            bridge.library.clone(),
        );
        let now = crate::clock::Clock::now(cx);
        library.update(cx, |lib, cx| {
            lib.undo_ai_home_move(moved, &tag, now);
            cx.notify();
        });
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
            .map(|err| trf!("Couldn’t save mcp.json: {error}", error = err));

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

    /// An AI call saved `saved` to the notes Connect copies: the notes page
    /// says so, with Undo. The library's change brings the apps' copies up
    /// to date.
    pub(crate) fn saved(&mut self, saved: &[changes::Change], cx: &mut Context<Self>) {
        let text = match saved {
            [] => return,
            [one] => one.notice(),
            [first, rest @ ..] => trn!(
                "{change} and {count} more",
                "{change} and {count} more",
                rest.len(),
                change = first.notice()
            ),
        };
        let ids = saved.iter().map(|change| change.id).collect();
        cx.emit(AiSaved { text, ids });
        cx.notify();
    }

    /// Undo of the changes `ids` (Recent AI changes, or a notice), the
    /// newest first. `done` hears whether each went back, and why not.
    pub fn undo_changes(
        &mut self,
        ids: Vec<u64>,
        done: impl FnOnce(Result<(), changes::NotUndone>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let tag = self.settings.allowlist_tag.clone();
        let (library, store, data_dir) = (
            self.library.clone(),
            self.store.clone(),
            self.data_dir.clone(),
        );
        cx.spawn(async move |bridge, cx| {
            let mut result = Ok(());
            {
                let mut host = tools::AppHost::new(library, store, data_dir, bridge.clone(), cx);
                for id in ids.into_iter().rev() {
                    if let Err(why) = changes::undo(&mut host, &tag, id).await {
                        result = Err(why);
                        break;
                    }
                }
            }
            let _ = bridge.update(cx, |b, cx| {
                b.undo_said = result.as_ref().err().map(|why| {
                    (
                        why.said(),
                        match why {
                            changes::NotUndone::Changed { note, .. } => Some(*note),
                            changes::NotUndone::Failed(_) => None,
                        },
                    )
                });
                cx.notify();
            });
            cx.update(|cx| done(result, cx));
        })
        .detach();
    }

    /// Keeps the notes Connect copies into the apps plain text:
    /// Preferences, Skills, and each project's `Index`. The library strips
    /// what the user types or pastes into one as it lands; a note that
    /// comes in holding emoji or hidden characters is cleaned once, with a
    /// version first, and the notes page says so. An AI app's write of
    /// them is refused.
    fn keep_shared_plain(&mut self, cx: &mut Context<Self>) {
        let tag = self.settings.allowlist_tag.clone();
        let enabled = self.settings.enabled;
        let now = crate::clock::Clock::now(cx);
        let mut cleaned = std::mem::take(&mut self.cleaned);
        let data_dir = self.data_dir.clone();
        let took = self.library.update(cx, |lib, cx| {
            // A call's open trial is judged first; its end tells again.
            if lib.in_trial() {
                return 0;
            }
            if !enabled {
                lib.set_plain_notes(Default::default());
                return 0;
            }
            let took = keep_shared_plain(lib, &tag, &mut cleaned, &data_dir, now);
            if took > 0 {
                cx.notify();
            }
            took
        });
        self.cleaned = cleaned;
        if took > 0 {
            let text = trn!(
                "Removed {count} emoji or hidden character from shared notes; History has the old text",
                "Removed {count} emoji or hidden characters from shared notes; History has the old text",
                took
            );
            cx.emit(SharedCleaned { text });
        }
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
        if let Some(exe) = std::env::current_exe().ok()
            && !publish::exe_matches(&self.settings, &exe)
        {
            // Another Flumen set them up: leave them on it until the user
            // connects or updates one here.
            self.report = publish::Report {
                problems: vec![trf!(
                    "The connected apps run the Flumen at {path}, so this one left them alone. Click Update on an app to move it to this Flumen.",
                    path = self.settings.connected_exe.as_deref().unwrap_or_default()
                )],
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
        let data_dir = self.data_dir.clone();
        let disconnects = publish::disconnects();
        self.publishing = Some(cx.spawn(async move |bridge, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let tag = settings.allowlist_tag.clone();
            connect::load_shared(&library, &store, &tag, cx).await;
            let Ok(snapshot) =
                bridge.update(cx, |b, cx| connect::snapshot(b.library.read(cx), &tag))
            else {
                return;
            };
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
                    let mcp_skills = data_dir.join(publish::MCP_SKILLS_DIR);
                    let report = publish::publish_all(
                        &all,
                        &publish::Publish {
                            settings: &settings,
                            snapshot: &snapshot,
                            command: command.as_deref(),
                            mcp: &mcp_command(),
                            mcp_skills: Some(&mcp_skills),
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
    /// An app on the command also gets the command's folder on the user's
    /// PATH, in the installed Flumen. An error says why it changed nothing.
    pub fn connect_app(
        &mut self,
        kind: clients::ClientKind,
        way: settings::WayIn,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(why) = connect::wont_stay() {
            return Err(why);
        }
        let mut next = self.settings.clone();
        let home = clients::EnvDirs::from_system()
            .home()
            .map(|home| home.to_string_lossy().into_owned());
        if next.connected_home != home {
            // Apps listed for another home folder aren't set up here.
            next.connected.clear();
            next.connected_home = home;
        }
        next.connected.insert(kind.key().to_owned(), way);
        if way == settings::WayIn::Command && self.server_allowed {
            crate::platform::path_env::add_command_folder();
        }
        // Connecting here moves every app to this Flumen.
        next.connected_exe = this_exe();
        self.report = publish::Report::default();
        self.update_settings(next, cx);
        self.republish(true, Duration::ZERO, cx);
        Ok(())
    }

    /// Disconnects the apps in `kinds`: everything Flumen wrote for each is
    /// removed, except what another connected app still reads.
    pub fn disconnect_apps(&mut self, kinds: &[clients::ClientKind], cx: &mut Context<Self>) {
        let all = clients::detect_clients(&mcp_command(), &self.settings);
        let mut next = self.settings.clone();
        for kind in kinds {
            next.connected.remove(kind.key());
        }
        if next.connected.is_empty() {
            next.connected_home = None;
            next.connected_exe = None;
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
            // The Claude app's skills in the data folder go with it.
            if kinds.contains(&clients::ClientKind::ClaudeDesktop) {
                report.absorb(publish::publish_all(
                    &[],
                    &publish::Publish {
                        settings: &next,
                        snapshot: &publish::Snapshot::default(),
                        command: None,
                        mcp: &mcp_command(),
                        mcp_skills: Some(&self.data_dir.join(publish::MCP_SKILLS_DIR)),
                    },
                ));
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
                        let req = serde_json::from_slice::<Value>(&incoming.payload);
                        let settings = match bridge.update(cx, |b, _| b.settings.clone()) {
                            Ok(s) => s,
                            Err(_) => break,
                        };
                        let response = match req {
                            Ok(req) => {
                                tools::handle_ipc_request(
                                    req,
                                    library.clone(),
                                    store.clone(),
                                    settings,
                                    data_dir.clone(),
                                    memory.clone(),
                                    bridge.clone(),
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
/// when AI apps are off or notes can't be read.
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

/// The user's `Skills/` as the MCP bridge serves them for the data folder
/// `data_dir` to the app `app` (its `--app`): only to the Claude app's Chat
/// tab, which has no skills folder of its own, when notes can be read. Any
/// other app gets them in its own skills folder, so they would show twice.
pub fn mcp_user_skills(
    data_dir: &std::path::Path,
    app: Option<&str>,
) -> Vec<(String, Vec<(String, String)>)> {
    if app != Some("claude-desktop") {
        return Vec::new();
    }
    let settings = McpSettings::load(data_dir);
    if !settings.enabled || !settings.notes_access.can_read() {
        return Vec::new();
    }
    publish::read_user_skills(&data_dir.join(publish::MCP_SKILLS_DIR))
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

/// The file in the data folder where an older Flumen kept AI apps'
/// changes to Preferences and Skills for the user's review. Nothing in it
/// needs keeping: the notes hold their text already.
const HELD_FILE: &str = "ai-held.json";

/// Deletes [`HELD_FILE`] when it is there, saying so once in the log.
pub(crate) fn forget_held_file(data_dir: &std::path::Path) {
    let path = data_dir.join(HELD_FILE);
    if path.exists() {
        match std::fs::remove_file(&path) {
            Ok(()) => eprintln!(
                "flumen: removed {HELD_FILE}: AI apps' changes to Preferences and Skills no longer wait for review"
            ),
            Err(err) => eprintln!("flumen: couldn't remove {}: {err}", path.display()),
        }
    }
}

/// This Flumen's program, as `connected_exe` records it.
fn this_exe() -> Option<String> {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.to_string_lossy().into_owned())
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

    /// A library as an older build left it, for a pass for `agents`: a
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
        let pass = tag_pass(&mut lib, &mut settings, dir.path(), t(4), true, || {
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
        let pass = tag_pass(&mut lib, &mut again, dir.path(), t(5), true, || true);
        assert_eq!(pass, TagPass::NotRun);
        assert!(!lib.is_ai_note(note, "agents"));
    }

    #[test]
    fn a_pass_whose_tags_dont_reach_the_disk_isnt_recorded() {
        let dir = Dir::new("flush");
        let (mut lib, note) = before_m31c();
        let mut settings = agents();
        let pass = tag_pass(&mut lib, &mut settings, dir.path(), t(4), true, || false);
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
        // Read-only: the pass would run on every start. On a Mac the folder
        // decides whether a file in it can be replaced.
        let dir = Dir::new("readonly");
        let (mut lib, note) = before_m31c();
        let file = McpSettings::file_path(dir.path());
        std::fs::write(&file, b"{\"enabled\": false}").unwrap();
        let locked = match cfg!(target_os = "macos") {
            true => dir.path(),
            false => file.as_path(),
        };
        let before = std::fs::metadata(locked).unwrap().permissions();
        let mut perms = before.clone();
        perms.set_readonly(true);
        std::fs::set_permissions(locked, perms).unwrap();
        let mut settings = agents();
        let pass = tag_pass(&mut lib, &mut settings, dir.path(), t(4), true, || true);
        if cfg!(target_os = "macos") {
            std::fs::set_permissions(locked, before).unwrap();
        }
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
        let pass = tag_pass(&mut lib, &mut broken, dir.path(), t(4), true, || true);
        assert_eq!(pass, TagPass::NotRun);
        assert!(!lib.is_ai_note(note, "agents"));
        assert_eq!(std::fs::read(&file).unwrap(), b"not json");
    }
}
