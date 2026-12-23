//! The plain types both systems' code speaks in: rectangles, what a dialog
//! asks and answers, a time on the wall clock. No system call is made here;
//! those are in the folder of each system.

use std::path::PathBuf;

use flumen_model::{Day, MonitorKey, Timestamp};
use gpui::DisplayId;

use super::Hwnd;

/// Physical pixels in virtual-screen coordinates, as `GetWindowRect`,
/// `SetWindowPos`, and `MONITORINFO` use them. GPUI's logical origins from
/// displays of different scales are not one coordinate space, so every
/// position the companion computes is a `PhysRect`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PhysRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl PhysRect {
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests ask it"))]
    pub fn contains(&self, inner: PhysRect) -> bool {
        inner.x >= self.x
            && inner.y >= self.y
            && inner.x + inner.w <= self.x + self.w
            && inner.y + inner.h <= self.y + self.h
    }
}

/// A connected monitor, read fresh on each call.
#[derive(Clone, PartialEq, Debug)]
pub struct Monitor {
    pub key: MonitorKey,
    pub bounds: PhysRect,
    /// The bounds without the taskbar.
    pub work: PhysRect,
    /// The effective DPI, 96 at 100%.
    pub dpi: u32,
    pub primary: bool,
    pub(super) handle: isize,
}

impl Monitor {
    /// Physical pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    /// What `WindowOptions::display_id` takes to open a window on this
    /// monitor. On Windows GPUI's `DisplayId` is the `HMONITOR`, which lasts
    /// only while the monitor stays connected, so it is never stored.
    pub fn display_id(&self) -> DisplayId {
        DisplayId::new(self.handle as u64)
    }

    #[cfg(test)]
    pub fn fake(key: &str, bounds: PhysRect, work: PhysRect, dpi: u32, primary: bool) -> Monitor {
        Monitor {
            key: MonitorKey::new(key).unwrap(),
            bounds,
            work,
            dpi,
            primary,
            handle: 0,
        }
    }
}

/// Which window has the foreground.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Foreground {
    /// No window has it, such as during a switch.
    Nobody,
    /// A window of another app.
    Other(Hwnd),
    /// A window of this process, shown or not.
    Ours(Hwnd),
}

/// What the companion does to a window. [`super::apply`] is the only way to run
/// one, because each sends messages into GPUI's window procedure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Right after GPUI opens a companion window, before it is used:
    /// - replace GPUI's caption style with `WS_POPUP`, which removes the
    ///   1 px line at the top and the shadow;
    /// - add `WS_EX_NOACTIVATE` for the icon, so a click on it leaves the
    ///   foreground with the user's app;
    /// - set the position and the physical size exactly, which also
    ///   overwrites the size GPUI scales twice when it opens a window on a
    ///   display that is not at 100%.
    ///
    /// Never call GPUI's `Window::resize` on the window afterwards: GPUI
    /// keeps the frame size it measured before the restyle.
    Seat {
        hwnd: Hwnd,
        rect: PhysRect,
        kind: SeatKind,
    },
    /// Position and physical size. Onto a monitor of another scale too: GPUI
    /// then follows the new scale, and the logical size is `rect` over it.
    Move {
        hwnd: Hwnd,
        rect: PhysRect,
    },
    /// Shows the window as it was, without taking the foreground.
    Show(Hwnd),
    Hide(Hwnd),
    /// For the main window: shows it when hidden, restores it when
    /// minimized, and moves it onto the primary monitor's work area when no
    /// monitor holds it any more, all without taking the foreground.
    BringBack(Hwnd),
    /// `SetForegroundWindow`. Never GPUI's `activate_window`, which sends a
    /// synthetic Alt press to the app the user is in.
    Foreground(Hwnd),
    /// Gives the window the shape of `outline`: Windows shows, blurs
    /// behind, and hit-tests only inside it, so a click beside the shape
    /// goes to the window under it.
    Shape {
        hwnd: Hwnd,
        outline: Outline,
    },
}

/// A rectangle with round corners, in physical pixels from the window's
/// top-left corner.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RoundRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub radius: i32,
}

/// Up to three round rectangles that together are a window's shape.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Outline {
    parts: [RoundRect; 3],
    len: u8,
}

impl Outline {
    /// The outline of these parts. Empty parts are left out, and a fourth
    /// part on is dropped.
    pub fn of(parts: &[RoundRect]) -> Outline {
        let mut outline = Outline::default();
        for part in parts.iter().filter(|p| p.w > 0 && p.h > 0).take(3) {
            outline.parts[usize::from(outline.len)] = *part;
            outline.len += 1;
        }
        outline
    }

    pub fn parts(&self) -> &[RoundRect] {
        &self.parts[..usize::from(self.len)]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SeatKind {
    Icon,
    Popup,
}

/// Effects to run in order once the GPUI `App` is no longer borrowed.
#[derive(Default, PartialEq, Debug)]
#[must_use = "run them with platform::apply once the App is no longer borrowed"]
pub struct Effects(pub(super) Vec<Effect>);

impl Effects {
    pub fn push(&mut self, effect: Effect) {
        self.0.push(effect);
    }
}

/// What the effects achieved, for the report.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Applied {
    /// Whether the last `Foreground` effect got the foreground.
    pub foreground: Option<bool>,
}

/// A cursor Flumen shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cursor {
    Arrow,
    Text,
    /// Over a button, a link, or something to pick.
    Link,
    /// The hand tool, or `Space` held, before the drag.
    Open,
    /// While a drag pans.
    Grab,
    Cross,
    ResizeEw,
    ResizeNs,
    ResizeNwse,
    ResizeNesw,
    /// While a drag moves what is picked, and over a pick to move.
    Move,
    /// A pen ready to draw.
    Pen,
    Highlighter,
}

/// One entry of the dialog's kinds list: its name and its patterns, such
/// as `("PDFs", "*.pdf")`.
pub type FileKind = (&'static str, &'static str);

/// One entry of the "Save as type" list: its name, its pattern, its
/// extension without the dot, and whether the **Background** dropdown
/// shows for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SaveKind {
    pub name: &'static str,
    pub pattern: &'static str,
    pub extension: &'static str,
    pub backdrop: bool,
}

/// What the save dialog asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SaveAsk {
    pub title: &'static str,
    pub folder: PathBuf,
    /// The name it starts with, without an extension.
    pub name: String,
    pub kinds: Vec<SaveKind>,
    /// The **Background** dropdown's items, already in the language in
    /// use, the first picked at the start.
    pub backdrops: Vec<&'static str>,
}

/// What the save dialog answered: the path, which kind was picked, and the
/// **Background** item picked, as indexes from 0.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Saved {
    pub path: PathBuf,
    pub kind: usize,
    pub backdrop: usize,
}

/// What a save or open dialog answered: the picked path, or why the dialog
/// didn't open. A replay step answers a picker with either.
pub type PathAnswer = Result<PathBuf, String>;

/// Reads a GPUI path prompt's answer, `None` when the person cancelled.
pub fn dialog_answer<T, E: std::fmt::Display, C>(
    answer: Result<Result<Option<T>, E>, C>,
) -> Option<Result<T, String>> {
    match answer {
        Ok(Ok(picked)) => picked.map(Ok),
        Ok(Err(error)) => Some(Err(error.to_string())),
        Err(_) => None,
    }
}

/// A date and a time of day on the wall clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LocalTime {
    pub day: Day,
    pub hour: u16,
    pub minute: u16,
}

/// Notification group used for task reminder toasts so scheduled and
/// immediate toasts replace cleanly instead of duplicating.
pub const REMINDER_TOAST_GROUP: &str = "flumen-reminders";

/// A future Windows toast scheduled under `APP_ID` so text reminders still
/// fire even if Flumen is closed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ScheduledToast {
    /// Short identifier (max 16 chars for WinRT toast tags).
    pub tag: String,
    pub title: String,
    pub body: String,
    pub at: Timestamp,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{local_day, local_time, local_to_timestamp};

    /// Noon UTC is the same date in every zone from UTC-11 to UTC+11, which
    /// covers the zones this PC is set to.
    #[test]
    fn noon_utc_is_that_date_locally() {
        let noon = |y, m, d| {
            let day = Day::from_civil(y, m, d).unwrap();
            Timestamp::from_millis(i64::from(day.days()) * 86_400_000 + 12 * 3_600_000)
        };
        let days: Vec<(i32, u32, u32)> = [noon(2026, 11, 9), noon(2026, 6, 15), noon(2024, 2, 29)]
            .into_iter()
            .map(|at| local_day(at).civil())
            .collect();
        assert_eq!(days, vec![(2026, 11, 9), (2026, 6, 15), (2024, 2, 29)]);
    }

    #[test]
    fn local_to_timestamp_round_trips_through_local_time() {
        for (y, m, d, hour, minute) in [
            (2026, 1, 15, 9, 30),
            (2026, 6, 15, 18, 45),
            (2026, 11, 9, 0, 5),
            (2026, 12, 31, 23, 59),
        ] {
            let day = Day::from_civil(y, m, d).unwrap();
            let ts = local_to_timestamp(day, hour, minute);
            assert_eq!(
                local_time(ts),
                LocalTime { day, hour, minute },
                "{y}-{m}-{d} {hour:02}:{minute:02}"
            );
        }
    }
}
