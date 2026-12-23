//! What Flumen can't do on a Mac yet. Each stand-in here does nothing, or
//! says that it can't, so the rest of the app builds and runs without it.
//! None pretends to have worked. One leaves this file when its real code
//! comes.

use std::path::{Path, PathBuf};

use super::Hwnd;
use crate::platform::shared::Saved;
use crate::platform::{
    Applied, Badge, Cursor, Effects, FileKind, Foreground, Monitor, OsSender, PhysRect, SaveAsk,
    ScheduledToast,
};

/// The reason given where the app shows one.
const NOT_YET: &str = "Flumen can’t do this on a Mac yet.";

type Answer<T> = async_channel::Receiver<Result<T, String>>;

/// A dialog that doesn't open, with the reason as its answer.
fn no_dialog<T>() -> Answer<T> {
    let (send, answer) = async_channel::bounded(1);
    let _ = send.try_send(Err(NOT_YET.into()));
    answer
}

// Dialogs and the clipboard.

pub fn pick_files(_owner: Option<Hwnd>, _kinds: &'static [FileKind]) -> Answer<Vec<PathBuf>> {
    no_dialog()
}

pub fn pick_folder(_owner: Option<Hwnd>) -> Answer<Option<PathBuf>> {
    no_dialog()
}

pub fn save_file(_owner: Option<Hwnd>, _ask: SaveAsk) -> Answer<Option<Saved>> {
    no_dialog()
}

/// The caller has already written the reason to stderr.
pub fn show_fatal_error(_title: &str, _message: &str) {}

pub fn copy_png(_png: &[u8], _boxed: bool) -> bool {
    false
}

pub fn holds_box_picture() -> bool {
    false
}

// The main window.

/// False, so the caller quits the app instead, which runs the same last
/// steps.
pub fn request_close(_hwnd: Hwnd) -> bool {
    false
}

pub fn tell_active(_hwnd: Hwnd, _active: bool) -> bool {
    false
}

pub fn is_hidden(_hwnd: Hwnd) -> bool {
    false
}

pub fn pointer_in_client(_hwnd: Hwnd) -> Option<(i32, i32)> {
    None
}

/// GPUI's own cursors show instead.
pub fn adopt_cursors(_hwnd: Hwnd) {}

pub fn want_cursor(_owner: u64, _cursor: Option<Cursor>, _scale: f32) {}

pub fn set_window_icon(_hwnd: Hwnd, _index: u8) {}

pub fn sync_app_icon_shortcuts(_index: u8) {}

pub fn reduced_motion() -> bool {
    false
}

// Shutting down while a field holds text not in its note yet.

#[must_use]
pub struct HeldInput(());

impl HeldInput {
    pub fn new() -> Self {
        HeldInput(())
    }
}

pub fn set_saves_failing(_failing: bool) {}

pub fn session_end_saved() {}

pub fn guard_session_end(_hwnd: Hwnd, _events: OsSender, _last_save: impl Fn() -> bool + 'static) {}

pub fn ask_session_end(_hwnd: Hwnd) -> bool {
    true
}

// Notifications and sound.

pub fn register_toasts() {}

pub fn notify(_badge: Badge, _title: impl Into<String>, _body: impl Into<String>) {}

pub fn notify_tagged(
    _title: impl Into<String>,
    _body: impl Into<String>,
    _tag: String,
    _group: &'static str,
) {
}

pub fn sync_scheduled_toasts(_toasts: Vec<ScheduledToast>) {}

pub fn forget_legacy_app_id() {}

/// The argument Windows starts the app with for a click on a notification.
pub const CLICK_ARG: &str = "--notification-click";

pub fn allow_toast_click(_allowed: bool) {}

pub fn serve_toast_click() -> i32 {
    1
}

pub fn speak(_text: impl Into<String>) {}

pub fn play_wav(_wav: &'static [u8]) -> bool {
    false
}

pub fn idle_ms() -> Option<u64> {
    None
}

// AI apps.

/// The way in for AI apps, which never opens on a Mac.
pub struct PipeServer;

impl PipeServer {
    pub fn start(
        _data_dir: &Path,
        _handler: impl Fn(Vec<u8>) -> Vec<u8> + Send + 'static,
    ) -> Result<PipeServer, String> {
        Err(NOT_YET.into())
    }

    pub fn is_alive(&self) -> bool {
        false
    }

    pub fn stop(self) {}
}

pub mod path_env {
    pub fn allow(_allowed: bool) {}

    pub fn add_command_folder() {}
}

// The companion: its windows, the monitors they rest on, and the pointer.
// `HAS_COMPANION` keeps all of it from running.

pub fn acrylic() -> bool {
    false
}

pub fn apply(_effects: Effects) -> Applied {
    Applied::default()
}

pub fn monitors() -> Vec<Monitor> {
    Vec::new()
}

pub fn monitor_of(_hwnd: Hwnd) -> Option<Monitor> {
    None
}

pub fn monitor_holding(_hwnd: Hwnd) -> Option<Monitor> {
    None
}

pub fn pointer_monitor() -> Option<Monitor> {
    None
}

pub fn window_rect(_hwnd: Hwnd) -> Option<PhysRect> {
    None
}

pub fn dpi_of(_hwnd: Hwnd) -> Option<u32> {
    None
}

pub fn foreground() -> Foreground {
    Foreground::Nobody
}

pub fn pointer_on_shape(_hwnd: Hwnd) -> bool {
    false
}

pub fn pointer_over(_hwnd: Hwnd) -> bool {
    false
}

pub fn primary_button_down() -> bool {
    false
}

pub fn start_drag(_hwnd: Hwnd) {}

pub fn watch_drag_end(_hwnd: Hwnd, _events: &OsSender) {}

pub fn small_icon_px() -> u32 {
    18
}

/// Whether the system's own surfaces are dark, for the tray icon.
pub fn windows_dark() -> bool {
    false
}

// The look of older Windows versions.

pub fn pretend_windows_build(_build: u32) {}

pub fn pretends_older_windows() -> bool {
    false
}

pub fn windows_build() -> u32 {
    0
}

pub fn draws_top_line(_build: u32, _maximized: bool) -> bool {
    false
}

pub fn caption_font(_build: u32, _has_fluent: bool) -> &'static str {
    super::FLUENT_ICONS
}
