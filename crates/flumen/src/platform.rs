//! What Flumen asks of the system it runs on. Every call to Windows is in
//! `windows/`, and every call to macOS in `macos/`. The plain types both
//! use, the drawn icons and the tray are written for any system; a Mac
//! doesn't use every part of them yet.

#[cfg_attr(target_os = "macos", allow(dead_code))]
mod art;
#[cfg(target_os = "macos")]
mod macos;
mod session_end;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod shared;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod tray;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use self::macos::*;
#[cfg(windows)]
pub use self::windows::*;
pub use art::Badge;
pub use art::{Glyph, mix_oklab, spectrum, tile_rgba};
pub use session_end::HeldInput;
pub use shared::{
    Applied, Cursor, Effect, Effects, FileKind, Foreground, LocalTime, Monitor, Outline,
    PathAnswer, PhysRect, REMINDER_TOAST_GROUP, RoundRect, SaveAsk, SaveKind, ScheduledToast,
    SeatKind, dialog_answer,
};
pub use tray::{Hotkeys, OsEvent, OsEvents, OsSender, Refusal, Tray, TrayItem};

/// Whether the system keeps Flumen's notifications from showing, where the
/// app can tell. It doesn't ask Windows.
#[cfg(windows)]
pub fn notices_off() -> bool {
    false
}

/// Opens the system's settings for Flumen's notifications.
#[cfg(windows)]
pub fn open_notice_settings() {}

/// The system's text system, for tests, each of which runs on a thread of
/// its own. GPUI makes a Mac's whole platform on the main thread only.
#[cfg(test)]
pub fn text_system() -> std::sync::Arc<dyn gpui::PlatformTextSystem> {
    #[cfg(target_os = "macos")]
    return std::sync::Arc::new(gpui_apple::AppleTextSystem::new());
    #[cfg(windows)]
    gpui_platform::current_platform(false).text_system()
}
