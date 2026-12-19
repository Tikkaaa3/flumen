//! `timer`: reads the Focus timer, and controls it when the call gives an
//! action, a mode, a length in minutes, or the task it runs for, so
//! "focus on renewing my passport for 25 minutes" is one call.

use std::collections::BTreeSet;

use flumen_model::{Mode, Phase, Prefs, State, Timestamp};
use serde_json::{Value, json};

use super::tasks::task_named;
use super::{Call, Host, Reply, call_text, require_tasks, require_timer, str_arg, text};
use crate::shell::AppLibrary;

pub(super) fn timer<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_timer(&call.settings)?;
    let action = str_arg(args, "action");
    let asked_mode = match str_arg(args, "mode") {
        Some("pomodoro") => Some(Mode::Pomodoro),
        Some("countdown") => Some(Mode::Countdown),
        Some("stopwatch") => Some(Mode::Stopwatch),
        _ => None,
    };
    let minutes = args.get("minutes").and_then(Value::as_i64);
    let now = host.now();
    // Checked now, changed only once every other check has passed: a call
    // that fails changes nothing.
    let changed = match args.get("settings") {
        Some(asked) => Some(changed_settings(&host.lib(|lib| *lib.prefs()), asked)?),
        None => None,
    };
    if action.is_none() && asked_mode.is_none() && minutes.is_none() && args.get("task").is_none() {
        if let Some(changed) = changed {
            host.lib_mut(|lib| lib.set_prefs(changed));
        }
        return Ok(text(host.lib(|lib| {
            let mut out = snapshot(lib, call, now);
            out["settings"] = settings(lib.prefs());
            out
        })));
    }
    // A length is a countdown's: a Pomodoro's focus length is the user's
    // setting, and a stopwatch has none.
    let mode = match (minutes, asked_mode) {
        (Some(_), None | Some(Mode::Countdown)) => Some(Mode::Countdown),
        (Some(_), Some(_)) => {
            return Err(format!(
                "minutes: a length runs as a countdown; leave mode out, as in {}",
                call_text(
                    call,
                    "timer",
                    json!({ "action": "start", "minutes": minutes })
                )
            ));
        }
        (None, mode) => mode,
    };
    let task = match str_arg(args, "task") {
        Some(raw) => {
            require_tasks(&call.settings).map_err(|why| format!("task: {why}"))?;
            let id = host.lib(|lib| task_named(lib, call, raw)).map_err(|why| {
                format!(
                    "{why}; or make it first with {}",
                    call_text(call, "create_task", json!({ "title": raw.trim() }))
                )
            })?;
            // A done task isn't one to focus on: say so, and how to go on.
            if host.lib(|lib| lib.task(id).is_some_and(|task| task.is_done())) {
                return Err(format!(
                    "task: {:?} is done; reopen it with {}, or make a new one with {}",
                    raw.trim(),
                    call_text(
                        call,
                        "update_task",
                        json!({ "task": id.to_string(), "done": false })
                    ),
                    call_text(call, "create_task", json!({ "title": raw.trim() }))
                ));
            }
            Some(id)
        }
        None => None,
    };
    let idle = host.lib(|lib| lib.timer().state() == State::Idle && lib.timer().run().is_none());
    if minutes.is_some() && !idle {
        return Err(format!(
            "minutes: the timer is running; stop it first with {}, then start again with minutes",
            call_text(call, "timer", json!({ "action": "stop" }))
        ));
    }
    let out = host.lib_mut(|lib| {
        if let Some(changed) = changed {
            lib.set_prefs(changed);
        }
        if let Some(mode) = mode {
            let _ = lib.set_timer_mode(mode, now);
        }
        // The task the timer runs for: it alone before a session starts;
        // during one, it joins it.
        if let Some(task) = task {
            if idle {
                let _ = lib.set_picks(BTreeSet::new(), BTreeSet::new(), now);
            }
            let _ = lib.pick_task(task, now);
        }
        if let Some(minutes) = minutes {
            let by = minutes.saturating_mul(60_000) - lib.countdown_ms();
            lib.change_countdown(by);
        }
        match action {
            Some("start") => {
                let _ = lib.start_timer(now);
            }
            Some("pause") => {
                let _ = lib.pause_timer(now);
            }
            Some("resume") => {
                let _ = lib.resume_timer(now);
            }
            Some("stop") => {
                let _ = lib.stop_timer(now);
            }
            Some("reset") => {
                let _ = lib.reset_timer(now);
            }
            Some("start_next") => {
                let _ = lib.start_next(now);
            }
            _ => {}
        }
        let mut out = snapshot(lib, call, now);
        if args.get("settings").is_some() {
            out["settings"] = settings(lib.prefs());
        }
        out
    });
    Ok(text(out))
}

/// The timer's settings as Settings, Focus timer shows them: the lengths
/// in minutes, how many focus intervals come before a long break, and
/// whether an interval's end plays a sound or shows a notification.
fn settings(prefs: &Prefs) -> Value {
    json!({
        "focus": prefs.focus_min(),
        "short_break": prefs.short_break_min(),
        "long_break": prefs.long_break_min(),
        "long_break_every": prefs.long_every(),
        "countdown": prefs.countdown_min(),
        "sound": prefs.sound(),
        "notification": prefs.notify(),
    })
}

/// `prefs` with the lengths `asked` gives. The sound and the notification
/// at an interval's end are the user's own: an app reads them, and only
/// the user changes them.
fn changed_settings(prefs: &Prefs, asked: &Value) -> Result<Prefs, String> {
    let value = |key: &str, now: u16| -> Result<u16, String> {
        match asked.get(key) {
            None | Some(Value::Null) => Ok(now),
            Some(given) => given
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .ok_or_else(|| format!("settings.{key}: give a whole number")),
        }
    };
    for own in ["sound", "notification"] {
        if asked.get(own).is_some() {
            return Err(format!(
                "settings.{own}: the sound and the notification are the user's to change, in Flumen, Settings, Focus timer; nothing was changed"
            ));
        }
    }
    let minutes = Prefs::INTERVAL_MINUTES;
    let in_range =
        |key: &str, n: u16, range: (u16, u16), unit: &str| match (range.0..=range.1).contains(&n) {
            true => Ok(n),
            false => Err(format!(
                "settings.{key}: {n} is outside {} to {} {unit}; nothing was changed",
                range.0, range.1
            )),
        };
    let span = (*minutes.start(), *minutes.end());
    let focus = in_range("focus", value("focus", prefs.focus_min())?, span, "minutes")?;
    let short = in_range(
        "short_break",
        value("short_break", prefs.short_break_min())?,
        span,
        "minutes",
    )?;
    let long = in_range(
        "long_break",
        value("long_break", prefs.long_break_min())?,
        span,
        "minutes",
    )?;
    let every = in_range(
        "long_break_every",
        value("long_break_every", u16::from(prefs.long_every()))?,
        (
            u16::from(*Prefs::LONG_EVERY.start()),
            u16::from(*Prefs::LONG_EVERY.end()),
        ),
        "intervals",
    )?;
    let countdown = in_range(
        "countdown",
        value("countdown", prefs.countdown_min())?,
        (
            *Prefs::COUNTDOWN_MINUTES.start(),
            *Prefs::COUNTDOWN_MINUTES.end(),
        ),
        "minutes",
    )?;
    prefs
        .with_lengths(focus, short, long, every as u8, countdown)
        .ok_or_else(|| "settings: they don't fit; nothing was changed".to_owned())
}

/// The timer as it stands: its state, mode, and phase, the time gone and
/// left, and what the user picked to focus on, as far as this connection
/// may see it.
fn snapshot(lib: &AppLibrary, call: &Call, now: Timestamp) -> Value {
    let timer = lib.timer();
    let phase_key = |phase: Phase| match phase {
        Phase::Focus => "focus",
        Phase::ShortBreak => "short_break",
        Phase::LongBreak => "long_break",
    };
    let (state, phase, elapsed_ms, remaining_ms) = match timer.state() {
        State::Idle => ("idle", "focus", 0i64, None),
        State::Running {
            interval,
            length_ms,
            ..
        } => {
            let elapsed = timer.elapsed_ms(now).unwrap_or(0);
            let left = length_ms.map(|len| (len - elapsed).max(0));
            ("running", phase_key(interval.phase()), elapsed, left)
        }
        State::Paused {
            interval,
            banked_ms,
            length_ms,
        } => {
            let left = length_ms.map(|len| (len - banked_ms).max(0));
            ("paused", phase_key(interval.phase()), banked_ms, left)
        }
        State::Waiting { next } => ("waiting", phase_key(next), 0, Some(0)),
    };
    let mode = match timer.mode() {
        Mode::Pomodoro => "pomodoro",
        Mode::Countdown => "countdown",
        Mode::Stopwatch => "stopwatch",
    };
    let mut out = json!({
        "state": state,
        "mode": mode,
        "phase": phase,
        "elapsed_seconds": elapsed_ms / 1000,
        "remaining_seconds": remaining_ms.map(|ms| ms / 1000),
    });
    // What a countdown started now would run for.
    if state == "idle" && timer.mode() == Mode::Countdown {
        out["minutes"] = json!(lib.countdown_ms() / 60_000);
    }
    if call.settings.allow_tasks {
        let tasks: Vec<String> = timer
            .picks()
            .tasks()
            .iter()
            .filter_map(|id| lib.task(*id))
            .filter(|task| super::tasks::task_shows(lib, call, task))
            .map(|task| super::tasks::task_title(lib, call, task))
            .collect();
        if !tasks.is_empty() {
            out["tasks"] = json!(tasks);
        }
    }
    if call.settings.notes_access.can_read() {
        let notes: Vec<String> = timer
            .picks()
            .spaces()
            .iter()
            .filter(|id| lib.ai_visible(**id, &call.scope))
            .filter_map(|id| lib.ai_note_path(*id, &call.scope))
            .collect();
        if !notes.is_empty() {
            out["notes"] = json!(notes);
        }
    }
    out
}
