//! The tools run end to end, as a pipe request gives them, against a real
//! library on a real database in a temp folder, with no window: the same
//! `handle_request` the app calls, on a host without GPUI.

mod diagrams;
mod examples;
mod interface;
mod jobs;
mod layout;
mod notes;
mod privacy;
mod rest;
mod setup;
mod shared_notes;
mod written;

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Wake};
use std::thread;
use std::time::{Duration, Instant};

use flumen_model::{Day, FolderId, Library, SpaceId, Timestamp, parse_markdown};
use flumen_store::{ImageStore, VersionInfo, Writer};
use gpui::TextSystem;
use serde_json::{Value, json};

use super::{Host, ModelMemory, SavedFilter, handle_request};
use crate::loads;
use crate::mcp::NotesAccess;
use crate::mcp::settings::{ConnectionSettings, McpSettings};
use crate::shell::AppLibrary;

/// 2026-11-26 12:00 UTC, the day the tests run on.
const NOON: i64 = 1_795_694_400_000;

struct Unpark(thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs a future to its end on this thread, while the storage thread
/// answers.
fn block_on<T>(future: impl Future<Output = T>) -> T {
    let waker = Arc::new(Unpark(thread::current())).into();
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    let give_up = Instant::now() + Duration::from_secs(60);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        assert!(
            Instant::now() < give_up,
            "the storage thread never answered"
        );
        thread::park_timeout(Duration::from_millis(5));
    }
}

fn text_system() -> Arc<TextSystem> {
    static TEXT_SYSTEM: OnceLock<Arc<TextSystem>> = OnceLock::new();
    TEXT_SYSTEM
        .get_or_init(|| {
            let platform = gpui_platform::current_platform(false);
            Arc::new(TextSystem::new(platform.text_system()))
        })
        .clone()
}

/// A temp folder of its own, removed when the test ends, or a folder that
/// is kept.
struct TempDir(PathBuf, bool);

impl TempDir {
    fn new() -> TempDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "flumen-tools-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir, false)
    }

    /// `dir`, made if missing and left there afterwards.
    fn kept(dir: PathBuf) -> TempDir {
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir, true)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// The tools' host with no window: a library on a real database.
struct TestHost {
    lib: Option<AppLibrary>,
    store: Option<Writer>,
    images: Arc<ImageStore>,
    filters: Vec<SavedFilter>,
    /// What AI apps saved to the shared notes, as the bridge keeps it.
    changes: Option<crate::mcp::changes::Changes>,
    /// Each change the bridge was told of, for its notice.
    told: Vec<crate::mcp::changes::Change>,
    now: Timestamp,
    dir: TempDir,
    /// What the app's observers do, run after each change the library
    /// tells them of, as the app runs them.
    pub(super) observer: Observer,
}

/// The app's observers of the library, as the tools' tests see them: the
/// bridge keeps the shared notes plain (`clean_shared`), and the tabs let
/// a note gone to the Trash go.
#[derive(Default)]
struct Observer {
    /// The shared notes cleaned once, as the bridge keeps them.
    cleaned: std::collections::BTreeSet<SpaceId>,
    /// How many characters the bridge took out, all told.
    took: usize,
    /// The user's tabs.
    tabs: crate::tabs::Tabs,
    /// How many times the observers ran.
    runs: usize,
}

impl TestHost {
    /// Runs the observers when a change to the library tells them, as GPUI
    /// does after `cx.notify()`.
    fn observe(&mut self) {
        let lib = self.lib.as_mut().unwrap();
        if !super::host::notifies(lib) {
            return;
        }
        let observer = &mut self.observer;
        observer.runs += 1;
        observer.took +=
            crate::mcp::keep_shared_plain(lib, "ai", &mut observer.cleaned, &self.dir.0, self.now);
        observer
            .tabs
            .retain(|id| lib.space(id).is_some_and(|space| space.is_active()));
    }

    fn in_dir(dir: TempDir) -> TestHost {
        let (store, snapshot) = flumen_store::start(dir.0.join("flumen.db")).wait().unwrap();
        let now = Timestamp::from_millis(NOON);
        TestHost {
            lib: Some(Library::open(snapshot, store.clone(), now)),
            store: Some(store),
            images: Arc::new(ImageStore::new(dir.0.join("images"))),
            filters: vec![],
            changes: Some(crate::mcp::changes::Changes::load(&dir.0)),
            told: vec![],
            now,
            dir,
            observer: Observer::default(),
        }
    }

    fn library(&mut self) -> &mut AppLibrary {
        self.lib.as_mut().unwrap()
    }

    /// Closes the database and opens it again, so no note's text is in
    /// memory, as after Flumen starts; the list of AI changes loads again
    /// from its file, and the observers start over.
    fn reopen(&mut self) {
        self.lib = None;
        self.store = None;
        self.changes = None;
        self.changes = Some(crate::mcp::changes::Changes::load(&self.dir.0));
        self.observer = Observer {
            cleaned: crate::mcp::load_cleaned(&self.dir.0),
            ..Observer::default()
        };
        let (store, snapshot) = flumen_store::start(self.dir.0.join("flumen.db"))
            .wait()
            .unwrap();
        self.lib = Some(Library::open(snapshot, store.clone(), self.now));
        self.store = Some(store);
    }
}

impl Host for TestHost {
    fn now(&mut self) -> Timestamp {
        self.now
    }

    fn today(&mut self) -> Day {
        Day::from_days((self.now.as_millis() / 86_400_000) as i32)
    }

    fn lib<R>(&mut self, read: impl FnOnce(&AppLibrary) -> R) -> R {
        read(self.lib.as_ref().unwrap())
    }

    fn lib_mut<R>(&mut self, change: impl FnOnce(&mut AppLibrary) -> R) -> R {
        let out = change(self.lib.as_mut().unwrap());
        self.observe();
        out
    }

    fn store(&self) -> &Writer {
        self.store.as_ref().unwrap()
    }

    fn images(&mut self) -> Result<Arc<ImageStore>, String> {
        Ok(self.images.clone())
    }

    fn text_system(&mut self) -> Arc<TextSystem> {
        text_system()
    }

    fn saved_filters(&mut self) -> Vec<SavedFilter> {
        self.filters.clone()
    }

    /// A home folder of the test's own: no test reads the real one.
    fn home(&mut self) -> Option<PathBuf> {
        Some(self.dir.0.join("home"))
    }

    fn keys_file(&mut self) -> Option<PathBuf> {
        Some(self.dir.0.join(super::keys::FILE))
    }

    fn changes<R>(
        &mut self,
        step: impl FnOnce(&mut crate::mcp::changes::Changes) -> R,
    ) -> Option<R> {
        self.changes.as_mut().map(step)
    }

    fn saved(&mut self, saved: &[crate::mcp::changes::Change]) {
        self.told.extend(saved.iter().cloned());
    }

    async fn load(&mut self, space: SpaceId) -> Result<(), String> {
        let layout = self
            .library()
            .space(space)
            .map(|note| note.layout())
            .ok_or_else(|| "the Space is gone".to_owned())?;
        let loaded = self.store().load_document(space, layout).await;
        let now = self.now;
        let out = loads::attach(self.library(), space, loaded, now);
        self.observe();
        out
    }

    async fn offload<R: Send + 'static>(&mut self, work: impl FnOnce() -> R + Send + 'static) -> R {
        work()
    }
}

/// The notes every test starts from. `Hidden`, `Secret`, `Vault`,
/// `xylophone`, and `privatetag` mark what no AI app may see.
///
/// - `Projects` (not shared, so it shows by name only) / `Flumen` (shared) /
///   `Plans`, with `Sync plan` in `Plans` and `Roadmap` in `Flumen`.
/// - `Projects/Secret stuff` (private) holding `Hidden idea`, and the
///   private `Hidden draft` directly in `Projects`.
/// - `Diary` (not shared) holding the tagged `Tagged day` and the private
///   `Hidden day`, so it shows by name too.
/// - `Vault` (private) / `Inner` (private) holding `Hidden plan`.
/// - At the top level the tagged `Loose note` and the private `Hidden
///   loose`.
struct World {
    flumen: FolderId,
    vault: FolderId,
    sync_plan: SpaceId,
    roadmap: SpaceId,
    tagged_day: SpaceId,
    loose: SpaceId,
    hidden_idea: SpaceId,
    hidden_draft: SpaceId,
    hidden_day: SpaceId,
    hidden_plan: SpaceId,
    hidden_loose: SpaceId,
}

const SYNC_PLAN: &str = "## Goal\n\nKeep notes the same on two PCs.\n\n## Steps\n\n- [x] Pick a sync format\n- [ ] Upload changes\n- [ ] Show conflicts\n\n## Open questions\n\nHow are conflicts shown?";

/// A test's tools, library, and settings, with everything the tools said.
struct Bench {
    host: TestHost,
    settings: McpSettings,
    memory: ModelMemory,
    /// The `client` of each request.
    client: Value,
    world: World,
    /// Every reply's text so far.
    said: String,
}

fn all_on() -> McpSettings {
    McpSettings {
        enabled: true,
        notes_access: NotesAccess::ReadWrite,
        allow_tasks: true,
        allow_timer: true,
        allow_trash: true,
        allowlist_tag: "ai".into(),
        // Each change lands and is told; `shared_notes` checks asking.
        ask_level: crate::mcp::AskLevel::Tell,
        ..McpSettings::default()
    }
}

impl Bench {
    fn new() -> Bench {
        Bench::in_dir(TempDir::new())
    }

    /// A bench whose calls prove their app with its code (`true`), as
    /// Connect sets an app up, or prove nothing (`false`).
    fn caller(proven: bool) -> Bench {
        let mut bench = Bench::new();
        if !proven {
            bench.client["connection"] = Value::Null;
        }
        bench
    }

    fn in_dir(dir: TempDir) -> Bench {
        let mut host = TestHost::in_dir(dir);
        let now = host.now;
        let lib = host.library();
        let folder = |lib: &mut AppLibrary, name: &str, parent, shared: bool| {
            let id = lib.create_folder(name, parent, now).unwrap();
            if shared {
                lib.set_folder_shared(id, true, now).unwrap();
            }
            id
        };
        let projects = folder(lib, "Projects", None, false);
        let flumen = folder(lib, "Flumen", Some(projects), true);
        let plans = folder(lib, "Plans", Some(flumen), false);
        let secret_stuff = folder(lib, "Secret stuff", Some(projects), false);
        let diary = folder(lib, "Diary", None, false);
        let vault = folder(lib, "Vault", None, false);
        let inner = folder(lib, "Inner", Some(vault), false);
        let private = "The xylophone plan nobody may read.";
        let mut bench = Bench {
            host,
            settings: all_on(),
            memory: ModelMemory::default(),
            client: json!({ "app": "claude", "via": "command", "cwd": "C:\\Users\\me\\Workspace\\Elsewhere" }),
            world: World {
                flumen,
                vault,
                sync_plan: SpaceId::INBOX,
                roadmap: SpaceId::INBOX,
                tagged_day: SpaceId::INBOX,
                loose: SpaceId::INBOX,
                hidden_idea: SpaceId::INBOX,
                hidden_draft: SpaceId::INBOX,
                hidden_day: SpaceId::INBOX,
                hidden_plan: SpaceId::INBOX,
                hidden_loose: SpaceId::INBOX,
            },
            said: String::new(),
        };
        bench.world.sync_plan = bench.page("Sync plan", SYNC_PLAN, Some(plans), false, &[]);
        bench.world.roadmap = bench.page(
            "Roadmap",
            "- [ ] M1 Notes\n- [ ] M2 Sync",
            Some(flumen),
            false,
            &["plan"],
        );
        bench.world.tagged_day =
            bench.page("Tagged day", "Walked the dog.", Some(diary), true, &[]);
        bench.world.loose = bench.page("Loose note", "A loose thought.", None, true, &[]);
        bench.world.hidden_idea = bench.page(
            "Hidden idea",
            private,
            Some(secret_stuff),
            false,
            &["privatetag"],
        );
        bench.world.hidden_draft = bench.page("Hidden draft", private, Some(projects), false, &[]);
        bench.world.hidden_day = bench.page("Hidden day", private, Some(diary), false, &[]);
        bench.world.hidden_plan = bench.page("Hidden plan", private, Some(inner), false, &[]);
        bench.world.hidden_loose =
            bench.page("Hidden loose", private, None, false, &["privatetag"]);
        bench
    }

    /// A page as the user would have made it: titled, in `folder`, with the
    /// allowlist tag when `tagged` or when `folder` is shared, which tags it.
    fn page(
        &mut self,
        title: &str,
        markdown: &str,
        folder: Option<FolderId>,
        tagged: bool,
        tags: &[&str],
    ) -> SpaceId {
        let now = self.host.now;
        let lib = self.host.library();
        let (id, _) = lib
            .create_ai_page(Some(title), parse_markdown(markdown), "ai", &[], now)
            .unwrap();
        for tag in tags {
            let name = flumen_model::parse_allowlist_tag(tag).unwrap();
            lib.tag_space(id, &name, now).unwrap();
        }
        if !tagged {
            let tag = lib.ai_tag_id("ai").unwrap();
            lib.untag_space(id, tag).unwrap();
        }
        lib.set_space_folder(id, folder).unwrap();
        id
    }

    /// One request as the pipe gives it, answered whole.
    fn request(&mut self, method: &str, params: Value) -> Value {
        // A named app carries its connection code, as Connect sets it up;
        // a test of a caller that proves nothing gives `connection: null`.
        let mut client = self.client.clone();
        if let Some(app) = client.get("app").and_then(Value::as_str).map(str::to_owned)
            && app != "unknown"
            && client.get("connection").is_none()
            && client.is_object()
        {
            let code = self
                .settings
                .codes
                .entry(app.clone())
                .or_insert_with(|| {
                    format!(
                        "{:0>64}",
                        app.bytes().map(|b| format!("{b:02x}")).collect::<String>()
                    )
                })
                .clone();
            client["connection"] = json!(code);
        }
        // As the bridge does before every request: a strict app set to the
        // repo folder's name asks for its first call's project.
        let lib = self.host.lib.as_ref().unwrap();
        super::ask_project(&mut self.settings, lib, Some(&client));
        let req = json!({ "method": method, "params": params, "client": client });
        let reply = block_on(handle_request(
            &mut self.host,
            req,
            self.settings.clone(),
            &self.memory,
        ));
        self.said.push_str(&reply.to_string());
        self.said.push('\n');
        reply
    }

    /// Calls a tool and gives its content parts and whether it failed.
    fn call_parts(&mut self, tool: &str, args: Value) -> (Vec<Value>, bool) {
        let reply = self.request("tools/call", json!({ "name": tool, "arguments": args }));
        assert_eq!(reply["ok"], json!(true), "{tool}: {reply}");
        let result = &reply["result"];
        (
            result["content"].as_array().cloned().unwrap_or_default(),
            result["isError"] == json!(true),
        )
    }

    /// Calls a tool that should work, and gives its JSON reply.
    fn ok(&mut self, tool: &str, args: Value) -> Value {
        let (parts, failed) = self.call_parts(tool, args);
        let text = parts
            .iter()
            .find(|part| part["type"] == "text")
            .and_then(|part| part["text"].as_str())
            .unwrap_or_default()
            .to_owned();
        assert!(!failed, "{tool} failed: {text}");
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{tool} gave no JSON: {text}"))
    }

    /// Calls a tool that should fail, and gives its one line.
    fn err(&mut self, tool: &str, args: Value) -> String {
        let (parts, failed) = self.call_parts(tool, args);
        let text = parts[0]["text"].as_str().unwrap_or_default().to_owned();
        assert!(failed, "{tool} should have failed: {text}");
        assert!(!text.contains('\n'), "an error is one line: {text}");
        text
    }

    fn versions(&mut self, note: SpaceId) -> Vec<VersionInfo> {
        block_on(self.host.store().versions(note)).unwrap()
    }

    /// The lines of one kept version of a page.
    fn version_lines(&mut self, note: SpaceId, version: &VersionInfo) -> Vec<String> {
        let doc = block_on(self.host.store().read_version(
            note,
            version.id,
            flumen_model::Layout::Pages,
        ))
        .unwrap();
        doc.iter()
            .map(|(block, _)| block.text().to_owned())
            .collect()
    }

    /// A connection for the `claude` app with `project` and `strict`.
    fn connect(&mut self, project: Option<&str>, strict: bool) {
        self.settings.connections.insert(
            "claude".into(),
            ConnectionSettings {
                way: None,
                project: project.map(str::to_owned),
                strict,
                asks: None,
            },
        );
    }

    /// Fails when anything the tools said names something private.
    fn assert_nothing_private(&self) {
        let lower = self.said.to_lowercase();
        for marker in [
            "hidden idea",
            "hidden draft",
            "hidden day",
            "hidden plan",
            "hidden loose",
            "hidden list",
            "hidden things",
            "secret",
            "vault",
            "inner",
            "xylophone",
            "privatetag",
        ] {
            if let Some(at) = lower.find(marker) {
                let from = lower[..at].rfind('\n').map_or(0, |n| n + 1);
                let to = lower[at..].find('\n').map_or(lower.len(), |n| at + n);
                panic!("{marker:?} came out in: {}", &self.said[from..to]);
            }
        }
        for id in [
            self.world.hidden_idea,
            self.world.hidden_draft,
            self.world.hidden_day,
            self.world.hidden_plan,
            self.world.hidden_loose,
        ] {
            // A private note's id only ever comes back in the error that
            // repeats what the call itself sent.
            let id = id.to_string();
            for line in self.said.lines().filter(|line| line.contains(&id)) {
                assert!(line.contains("\"isError\":true"), "a private id in: {line}");
            }
        }
    }
}

/// Makes the notes every test starts from in the folder `FLUMEN_M31_FIXTURE_DIR`
/// names, with Local AI on and everything allowed, for checking a real
/// build over the pipe: `cargo test -p flumen seed_a_data_folder -- --ignored`.
#[test]
#[ignore = "writes the data folder FLUMEN_M31_FIXTURE_DIR names"]
fn seed_a_data_folder() {
    let Some(dir) = std::env::var_os("FLUMEN_M31_FIXTURE_DIR") else {
        panic!("set FLUMEN_M31_FIXTURE_DIR to an empty folder");
    };
    let dir = PathBuf::from(dir);
    assert!(
        !dir.join("flumen.db").exists(),
        "{} holds a database already",
        dir.display()
    );
    let bench = Bench::in_dir(TempDir::kept(dir.clone()));
    all_on().save(&dir).unwrap();
    drop(bench);
    assert!(dir.join("flumen.db").exists() && dir.join("mcp.json").exists());
}
