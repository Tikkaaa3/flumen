//! The tools' host in the app: GPUI's `App`, the library entity, the
//! store, and the AI apps bridge.

use std::path::PathBuf;
use std::sync::Arc;

use flumen_model::{Day, SpaceId, Timestamp};
use flumen_store::{ImageStore, Writer};
use gpui::{AsyncApp, Entity, TextSystem, WeakEntity};
use serde_json::Value;

use super::{Host, ModelMemory, SavedFilter, handle_request, read_saved_filters};
use crate::clock::Clock;
use crate::images::Images;
use crate::loads;
use crate::mcp::McpBridge;
use crate::mcp::settings::McpSettings;
use crate::shell::AppLibrary;

/// Whether a change to `lib` tells the app's observers (the tabs, the
/// bridge that keeps shared notes plain, the notes page). Not while a trial
/// is open: what it did may yet be taken back, and an observer acting on it
/// would close a tab or clean a note the call never got to change. Ending
/// the trial, kept or dropped, tells them once.
pub(super) fn notifies(lib: &AppLibrary) -> bool {
    !lib.in_trial()
}

/// The app as the tools see it.
pub struct AppHost<'a> {
    library: Entity<AppLibrary>,
    store: Writer,
    data_dir: PathBuf,
    /// The bridge, which tells the user what AI apps changed.
    bridge: WeakEntity<McpBridge>,
    cx: &'a mut AsyncApp,
    /// A call runs in a trial: loads and slow work finish before they
    /// return, so the UI gets no turn until the trial ends.
    blocking: bool,
}

impl<'a> AppHost<'a> {
    pub fn new(
        library: Entity<AppLibrary>,
        store: Writer,
        data_dir: PathBuf,
        bridge: WeakEntity<McpBridge>,
        cx: &'a mut AsyncApp,
    ) -> AppHost<'a> {
        AppHost {
            library,
            store,
            data_dir,
            bridge,
            cx,
            blocking: false,
        }
    }
}

impl Host for AppHost<'_> {
    fn now(&mut self) -> Timestamp {
        self.cx.update(|cx| Clock::now(cx))
    }

    fn review(
        &mut self,
        call: &super::Call,
        key: &str,
        found: super::setup::Found,
    ) -> super::Reply {
        self.cx
            .update(|cx| super::review::review(cx, call, key, found))
    }

    fn today(&mut self) -> Day {
        self.cx.update(|cx| Clock::today(cx))
    }

    fn lib<R>(&mut self, read: impl FnOnce(&AppLibrary) -> R) -> R {
        let library = self.library.clone();
        self.cx.update(|cx| read(library.read(cx)))
    }

    fn lib_mut<R>(&mut self, change: impl FnOnce(&mut AppLibrary) -> R) -> R {
        let library = self.library.clone();
        self.cx.update(|cx| {
            library.update(cx, |lib, cx| {
                let out = change(lib);
                if notifies(lib) {
                    cx.notify();
                }
                out
            })
        })
    }

    fn store(&self) -> &Writer {
        &self.store
    }

    fn images(&mut self) -> Result<Arc<ImageStore>, String> {
        self.cx
            .update(|cx| cx.try_global::<Images>().map(|images| images.0.clone()))
            .ok_or_else(|| "Flumen's image folder isn't ready; try again".to_owned())
    }

    fn text_system(&mut self) -> Arc<TextSystem> {
        self.cx.update(|cx| cx.text_system().clone())
    }

    fn saved_filters(&mut self) -> Vec<SavedFilter> {
        read_saved_filters(&self.data_dir)
    }

    fn keys_file(&mut self) -> Option<PathBuf> {
        Some(self.data_dir.join(super::keys::FILE))
    }

    fn changes<R>(
        &mut self,
        step: impl FnOnce(&mut crate::mcp::changes::Changes) -> R,
    ) -> Option<R> {
        self.bridge
            .update(self.cx, |bridge, _| step(&mut bridge.changes))
            .ok()
    }

    fn saved(&mut self, saved: &[crate::mcp::changes::Change]) {
        let _ = self
            .bridge
            .update(self.cx, |bridge, cx| bridge.saved(saved, cx));
    }

    fn reminders_on(&mut self) {
        if !self.cx.update(|cx| crate::replay::probing(cx)) {
            crate::platform::register_toasts();
        }
    }

    fn set_blocking(&mut self, on: bool) {
        self.blocking = on;
    }

    async fn load(&mut self, space: SpaceId) -> Result<(), String> {
        if self.blocking {
            let layout = self
                .lib(|lib| lib.space(space).map(|note| note.layout()))
                .ok_or_else(|| "the Space is gone".to_owned())?;
            let loaded = super::block_on(self.store.load_document(space, layout));
            let now = self.now();
            return self.lib_mut(|lib| loads::attach(lib, space, loaded, now));
        }
        let (store, library) = (self.store.clone(), self.library.clone());
        let task = self
            .cx
            .update(|cx| loads::load(&store, &library, space, cx));
        task.await
    }

    async fn offload<R: Send + 'static>(&mut self, work: impl FnOnce() -> R + Send + 'static) -> R {
        if self.blocking {
            return work();
        }
        self.cx
            .background_executor()
            .spawn(async move { work() })
            .await
    }
}

/// Answers one framed request from the pipe and gives the reply to send
/// back.
#[allow(clippy::too_many_arguments)]
pub async fn handle_ipc_request(
    req: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: McpSettings,
    data_dir: PathBuf,
    memory: Arc<ModelMemory>,
    bridge: WeakEntity<McpBridge>,
    cx: &mut AsyncApp,
) -> Value {
    let mut host = AppHost::new(library, store, data_dir, bridge, cx);
    if req.get("method").and_then(Value::as_str) == Some("instructions") {
        return super::instructions(&mut host, &req, &settings).await;
    }
    handle_request(&mut host, req, settings, &memory).await
}
