//! The movement reminder: after a stretch at the desk, a toast asks you to
//! get up. It is off until Settings picks how often. Time away from the
//! keyboard and mouse, or a Focus break, starts the stretch again, and a
//! running Focus interval holds the toast while task reminders are held in
//! Flumen. While it is off, nothing wakes.

use crate::i18n::tr;
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

use flumen_model::{Interval, State};
use gpui::{Context, Entity, Task};

use crate::chime;
use crate::platform;
#[cfg(target_os = "macos")]
use crate::platform::Instant;
use crate::reminders::holding_in_focus;
use crate::replay;
use crate::report::FocusReport;
use crate::shell::AppLibrary;

/// How long without a key or a mouse move counts as having got up.
pub const AWAY_MS: u64 = 5 * 60_000;
/// How often the stretch is checked while the reminder is on.
const CHECK: Duration = Duration::from_secs(60);
/// A gap between checks longer than this means the computer slept, which
/// starts the stretch again.
const SLEPT: Duration = Duration::from_secs(5 * 60);

/// What one check does with the stretch so far.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// Keep counting.
    Wait,
    /// Start counting again: you were away, or on a break.
    Restart,
    /// Remind you, then start counting again.
    Remind,
}

/// The check, apart from the clock: `sitting_ms` at the desk so far,
/// `idle_ms` since the last key or mouse move, the reminder's minutes
/// (0 is off), and whether a Focus interval holds it or a break runs.
pub fn step(sitting_ms: u64, idle_ms: u64, every_min: u16, holding: bool, on_break: bool) -> Step {
    if every_min == 0 || on_break || idle_ms >= AWAY_MS {
        return Step::Restart;
    }
    if !holding && sitting_ms >= u64::from(every_min) * 60_000 {
        Step::Remind
    } else {
        Step::Wait
    }
}

/// What the toast says after `minutes` at the desk.
pub fn message(minutes: u16) -> String {
    trn!(
        "You have been at your desk for {count} minute. Stand up, stretch, and look away from the screen for a minute.",
        "You have been at your desk for {count} minutes. Stand up, stretch, and look away from the screen for a minute.",
        minutes
    )
}

/// Counts the time at the desk while the reminder is on, with one check a
/// minute, and none while it is off.
pub struct MoveReminder {
    library: Entity<AppLibrary>,
    /// The minutes the loop runs for; 0 while it doesn't run.
    every: u16,
    since: Instant,
    checked: Instant,
    ticks: Option<Task<()>>,
}

impl MoveReminder {
    pub fn new(library: Entity<AppLibrary>, cx: &mut Context<Self>) -> Self {
        cx.observe(&library, |reminder, _, cx| reminder.reconcile(cx))
            .detach();
        let now = Instant::now();
        let mut reminder = MoveReminder {
            library,
            every: 0,
            since: now,
            checked: now,
            ticks: None,
        };
        reminder.reconcile(cx);
        reminder
    }

    /// Starts the loop when the reminder turns on, stops it when it turns
    /// off, and starts the stretch again when its length changes.
    fn reconcile(&mut self, cx: &mut Context<Self>) {
        let every = self.library.read(cx).prefs().move_every_min();
        if every == self.every {
            return;
        }
        self.every = every;
        let now = Instant::now();
        self.since = now;
        self.checked = now;
        if every == 0 {
            self.ticks = None;
            return;
        }
        self.ticks = Some(cx.spawn(async move |reminder, cx| {
            loop {
                cx.background_executor().timer(CHECK).await;
                let Ok(()) = reminder.update(cx, |reminder, cx| reminder.check(cx)) else {
                    return;
                };
            }
        }));
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let slept = now.duration_since(self.checked) > SLEPT;
        self.checked = now;
        let library = self.library.read(cx);
        let on_break = matches!(
            library.timer().state(),
            State::Running {
                interval: Interval::ShortBreak | Interval::LongBreak,
                ..
            }
        );
        let holding = holding_in_focus(library);
        let idle = if slept {
            AWAY_MS
        } else {
            platform::idle_ms().unwrap_or(0)
        };
        let sitting = u64::try_from(now.duration_since(self.since).as_millis()).unwrap_or(u64::MAX);
        match step(sitting, idle, self.every, holding, on_break) {
            Step::Wait => {}
            Step::Restart => self.since = now,
            Step::Remind => {
                self.since = now;
                FocusReport::toast(cx, "move", "Time to move", "move");
                let sound = self.library.read(cx).prefs().move_sound();
                if sound {
                    FocusReport::sound(cx, "move");
                }
                if !replay::probing(cx) {
                    platform::notify(
                        platform::Badge::None,
                        tr("Time to move"),
                        message(self.every),
                    );
                    if sound {
                        platform::play_wav(chime::wav());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60_000;

    #[test]
    fn a_stretch_at_the_desk_reminds_once_it_is_long_enough() {
        assert_eq!(step(29 * MIN, 0, 30, false, false), Step::Wait);
        assert_eq!(step(30 * MIN, 0, 30, false, false), Step::Remind);
        assert_eq!(step(45 * MIN, 10_000, 45, false, false), Step::Remind);
    }

    #[test]
    fn time_away_or_a_break_starts_the_stretch_again() {
        assert_eq!(step(40 * MIN, AWAY_MS, 30, false, false), Step::Restart);
        assert_eq!(step(40 * MIN, AWAY_MS - 1, 30, false, false), Step::Remind);
        assert_eq!(step(40 * MIN, 0, 30, false, true), Step::Restart);
    }

    #[test]
    fn focus_holds_the_reminder_and_off_never_reminds() {
        assert_eq!(step(90 * MIN, 0, 30, true, false), Step::Wait);
        assert_eq!(step(90 * MIN, 0, 0, false, false), Step::Restart);
    }

    #[test]
    fn the_toast_names_the_minutes() {
        assert!(message(45).contains("45 minutes"));
    }
}
