//! The tools' host in the app: GPUI's `App`, the library entity, and the
//! store.

use std::path::PathBuf;
use std::sync::Arc;

use flumen_model::{Day, SpaceId, Timestamp};
use flumen_store::{ImageStore, Writer};
use gpui::{AsyncApp, Entity, TextSystem};
use serde_json::Value;

use super::{Host, ModelMemory, SavedFilter, handle_request, read_saved_filters};
use crate::clock::Clock;
use crate::images::Images;
use crate::loads;
use crate::mcp::settings::McpSettings;
use crate::shell::AppLibrary;

struct AppHost<'a> {
    library: Entity<AppLibrary>,
    store: Writer,
    data_dir: PathBuf,
    cx: &'a mut AsyncApp,
}

impl Host for AppHost<'_> {
    fn now(&mut self) -> Timestamp {
        self.cx.update(|cx| Clock::now(cx))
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
                cx.notify();
                change(lib)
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

    async fn load(&mut self, space: SpaceId) -> Result<(), String> {
        let (store, library) = (self.store.clone(), self.library.clone());
        let task = self
            .cx
            .update(|cx| loads::load(&store, &library, space, cx));
        task.await
    }

    async fn offload<R: Send + 'static>(&mut self, work: impl FnOnce() -> R + Send + 'static) -> R {
        self.cx
            .background_executor()
            .spawn(async move { work() })
            .await
    }
}

/// Answers one framed request from the pipe and gives the reply to send
/// back.
pub async fn handle_ipc_request(
    req: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: McpSettings,
    data_dir: PathBuf,
    memory: Arc<ModelMemory>,
    cx: &mut AsyncApp,
) -> Value {
    let mut host = AppHost {
        library,
        store,
        data_dir,
        cx,
    };
    handle_request(&mut host, req, settings, &memory).await
}
