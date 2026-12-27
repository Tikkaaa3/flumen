//! Schedules optional task reminders while Flumen is open, has the system
//! show them when Flumen is closed, and respects active Flumen intervals.

use crate::i18n::tr;
use std::time::Duration;

use flumen_model::{Interval, ReminderMode, State, TaskId, Timestamp};
use gpui::{Context, Entity, Task};

use crate::chime;
use crate::clock::Clock;
use crate::platform::{self, REMINDER_TOAST_GROUP, ScheduledToast};
use crate::replay;
use crate::report::FocusReport;
use crate::shell::AppLibrary;

/// Slight cushion after the scheduled millisecond so a wakeup that lands a
/// hair early still sees the reminder as due.
const WAKE_CUSHION_MS: i64 = 20;
/// While Flumen is open, schedule the Windows OS fallback toast slightly after
/// the in-app fire time so the in-app scheduler cancels it cleanly before
/// Windows fires a duplicate.
const OPEN_OS_GRACE_MS: i64 = 2_000;
/// Re-check at least every 6 hours for far-future reminders so system sleep
/// or clock adjustments never drift.
const MAX_SLEEP_MS: i64 = 6 * 3_600_000;

/// Compact 16-char WinRT toast tag derived from a task's unique ID.
pub fn task_toast_tag(id: TaskId) -> String {
    let bytes = id.to_bytes();
    let mut tag = String::with_capacity(16);
    for b in &bytes[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut tag, "{b:02x}");
    }
    tag
}

/// Whether task reminders should currently be held because a Focus timer
/// interval is actively running and the user enabled quiet focus holding.
pub fn holding_in_focus(library: &AppLibrary) -> bool {
    library.prefs().hold_reminders_in_focus()
        && matches!(
            library.timer().state(),
            State::Running {
                interval: Interval::Focus(_),
                ..
            }
        )
}

/// Computes the sleep duration until the next pending reminder, or `None`
/// when no reminders are pending (zero idle wakeups).
fn next_wait(next_at: Option<Timestamp>, now: Timestamp) -> Option<Duration> {
    let next_at = next_at?;
    let delta = next_at.as_millis().saturating_sub(now.as_millis()).max(0);
    let wait_ms = delta.saturating_add(WAKE_CUSHION_MS).min(MAX_SLEEP_MS);
    Some(Duration::from_millis(wait_ms as u64))
}

/// Spoken text for a voice task reminder.
pub fn reminder_speech_text(title: &str) -> String {
    let clean = title.trim();
    if clean.is_empty() {
        tr("Task reminder").into()
    } else {
        trf!("Reminder: {clean}", clean = clean)
    }
}

/// Watches the library for pending task reminders, wakes via a single timer
/// only when a reminder exists, and syncs scheduled Windows toasts.
pub struct ReminderScheduler {
    library: Entity<AppLibrary>,
    next: Option<Task<()>>,
    last_synced: Option<Vec<ScheduledToast>>,
}

impl ReminderScheduler {
    pub fn new(library: Entity<AppLibrary>, cx: &mut Context<Self>) -> Self {
        cx.observe(&library, |scheduler, _, cx| {
            scheduler.reconcile(cx);
        })
        .detach();
        let mut scheduler = ReminderScheduler {
            library,
            next: None,
            last_synced: None,
        };
        scheduler.reconcile(cx);
        scheduler
    }

    /// Called right before Flumen closes so pending future reminders are
    /// scheduled at their exact times in Windows' toast scheduler.
    pub fn before_quit(&mut self, cx: &mut Context<Self>) {
        if replay::probing(cx) {
            return;
        }
        let now = Clock::now(cx);
        let toasts = self.collect_scheduled(now, 0, cx);
        if self.last_synced.as_ref() != Some(&toasts) {
            self.last_synced = Some(toasts.clone());
            platform::sync_scheduled_toasts(toasts);
        }
        #[cfg(target_os = "macos")]
        platform::finish_schedule();
    }

    fn collect_scheduled(
        &self,
        now: Timestamp,
        grace_ms: i64,
        cx: &Context<Self>,
    ) -> Vec<ScheduledToast> {
        let library = self.library.read(cx);
        library
            .upcoming_reminders(now, platform::local_to_timestamp)
            .into_iter()
            .map(|(task, at)| ScheduledToast {
                tag: task_toast_tag(task.id()),
                title: tr("Task reminder").into(),
                body: task.display_title().trim().to_owned(),
                at: Timestamp::from_millis(at.as_millis().saturating_add(grace_ms)),
            })
            .collect()
    }

    fn reconcile(&mut self, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        let holding = holding_in_focus(self.library.read(cx));

        if !holding {
            let due: Vec<(TaskId, Timestamp, String)> = {
                let library = self.library.read(cx);
                library
                    .due_reminders(now, platform::local_to_timestamp)
                    .into_iter()
                    .map(|(task, at)| (task.id(), at, task.display_title().trim().to_owned()))
                    .collect()
            };

            if !due.is_empty() {
                let mode = self.library.read(cx).prefs().reminder_mode();
                let mut fired = Vec::with_capacity(due.len());
                self.library.update(cx, |library, cx| {
                    for (id, target, title) in due {
                        if library.mark_reminded(id, target, now, now) {
                            fired.push((id, title));
                        }
                    }
                    if !fired.is_empty() {
                        cx.notify();
                    }
                });
                if !fired.is_empty() {
                    self.deliver(mode, &fired, cx);
                }
            }
        }

        // Keep Windows' scheduled toasts in sync for closed-app delivery,
        // suppressing them while actively holding during a Focus interval.
        if !replay::probing(cx) {
            let planned = if holding {
                Vec::new()
            } else {
                self.collect_scheduled(now, OPEN_OS_GRACE_MS, cx)
            };
            if self.last_synced.as_ref() != Some(&planned) {
                self.last_synced = Some(planned.clone());
                platform::sync_scheduled_toasts(planned);
            }
        }

        self.arm(holding, now, cx);
    }

    fn deliver(&self, mode: ReminderMode, fired: &[(TaskId, String)], cx: &mut Context<Self>) {
        let probing = replay::probing(cx);
        if mode == ReminderMode::Chime {
            FocusReport::sound(cx, "reminder");
            if !probing {
                platform::play_wav(chime::wav());
            }
        }
        for (id, title) in fired {
            FocusReport::toast(cx, "reminder", "Task reminder", "task");
            if !probing {
                platform::notify_tagged(
                    tr("Task reminder"),
                    title.clone(),
                    task_toast_tag(*id),
                    REMINDER_TOAST_GROUP,
                );
                if mode == ReminderMode::Voice {
                    platform::speak(reminder_speech_text(title), title);
                }
            }
        }
    }

    fn arm(&mut self, holding: bool, now: Timestamp, cx: &mut Context<Self>) {
        if holding {
            self.next = None;
            return;
        }
        let next_at = self
            .library
            .read(cx)
            .next_reminder_at(platform::local_to_timestamp);
        let Some(wait) = next_wait(next_at, now) else {
            self.next = None;
            return;
        };
        #[cfg(windows)]
        let timer = cx.background_executor().timer(wait);
        // GPUI's timer stands still while a Mac sleeps.
        #[cfg(target_os = "macos")]
        let timer = platform::wall_timer(wait);
        self.next = Some(cx.spawn(async move |scheduler, cx| {
            timer.await;
            let _ = scheduler.update(cx, |scheduler, cx| scheduler.reconcile(cx));
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_tag_is_sixteen_hex_characters() {
        let id = TaskId::from_bytes(&[
            0x01, 0x90, 0xab, 0xcd, 0xef, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11,
            0x22, 0x33,
        ])
        .unwrap();
        assert_eq!(task_toast_tag(id), "0190abcdef123456");
        assert_eq!(task_toast_tag(id).len(), 16);
    }

    #[test]
    fn next_wait_returns_none_when_idle_and_caps_long_sleeps() {
        let now = Timestamp::from_millis(10_000);
        assert_eq!(next_wait(None, now), None);
        assert_eq!(
            next_wait(Some(Timestamp::from_millis(15_000)), now),
            Some(Duration::from_millis(5_000 + WAKE_CUSHION_MS as u64))
        );
        assert_eq!(
            next_wait(Some(Timestamp::from_millis(5_000)), now),
            Some(Duration::from_millis(WAKE_CUSHION_MS as u64))
        );
        assert_eq!(
            next_wait(Some(Timestamp::from_millis(10_000 + 86_400_000 * 10)), now),
            Some(Duration::from_millis(MAX_SLEEP_MS as u64))
        );
    }

    #[test]
    fn speech_text_is_calm_and_handles_blank_titles() {
        assert_eq!(
            reminder_speech_text("Call the dentist"),
            "Reminder: Call the dentist"
        );
        assert_eq!(reminder_speech_text("   "), "Task reminder");
    }
}
