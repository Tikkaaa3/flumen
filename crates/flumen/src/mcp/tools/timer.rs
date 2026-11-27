//! `timer`: reads the Focus timer, and controls it when the call gives an
//! action or a mode.

use flumen_model::{Mode, Phase, State, Timestamp};
use serde_json::{Value, json};

use super::{Call, Host, Reply, require_timer, str_arg, text};
use crate::shell::AppLibrary;

pub(super) fn timer<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_timer(&call.settings)?;
    let action = str_arg(args, "action");
    let mode = match str_arg(args, "mode") {
        Some("pomodoro") => Some(Mode::Pomodoro),
        Some("countdown") => Some(Mode::Countdown),
        Some("stopwatch") => Some(Mode::Stopwatch),
        _ => None,
    };
    let now = host.now();
    if action.is_none() && mode.is_none() {
        return Ok(text(host.lib(|lib| snapshot(lib, call, now))));
    }
    let out = host.lib_mut(|lib| {
        if let Some(mode) = mode {
            let _ = lib.set_timer_mode(mode, now);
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
        snapshot(lib, call, now)
    });
    Ok(text(out))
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
    if call.settings.allow_tasks {
        let tasks: Vec<String> = timer
            .picks()
            .tasks()
            .iter()
            .filter_map(|id| lib.task(*id))
            .filter(|task| super::tasks::task_shows(lib, call, task))
            .map(|task| task.display_title().to_owned())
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
