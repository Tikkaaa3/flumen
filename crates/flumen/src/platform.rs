//! What Flumen asks of the system it runs on. Every call to Windows is in
//! `windows/`. The plain types, the drawn icons and the tray are written for
//! any system.

mod art;
mod shared;
mod tray;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use self::windows::*;
pub use art::Badge;
pub use art::{Glyph, mix_oklab, spectrum, tile_rgba};
pub use shared::{
    Applied, Cursor, Effect, Effects, FileKind, Foreground, LocalTime, Monitor, Outline,
    PathAnswer, PhysRect, REMINDER_TOAST_GROUP, RoundRect, SaveAsk, SaveKind, ScheduledToast,
    SeatKind, dialog_answer,
};
pub use tray::{Hotkeys, OsEvent, OsEvents, OsSender, Refusal, Tray, TrayItem};
