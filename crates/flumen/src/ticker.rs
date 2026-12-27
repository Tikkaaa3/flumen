//! The timer's one clock tick for the whole app. While the timer runs it
//! calls `Library::tick` just after each second of the shown time turns,
//! whatever page shows, and it keeps the window title on the timer: the
//! time left, or so far for a stopwatch, `Paused`, `Break time`, or `Back
//! to focus`, then `Flumen`, the app's name. A verb that finds an interval ended rings the
//! chime, unless the sound is off.

use crate::i18n::tr;
use std::time::Duration;

use flumen_model::{Chime, Mode, Phase, Prefs, State, TaskId, Timer, Timestamp};
use gpui::{App, Context, Entity, Task, Window};

use crate::chime;
use crate::clock::Clock;
use crate::platform;
use crate::replay;
use crate::report::{FocusReport, ReadAt, TimerSnapshot};
use crate::shell::AppLibrary;

/// How far past a second's turn a tick lands, so a timer that fires a
/// little early still finds the second turned.
const LATE_MS: i64 = 10;

/// What the timer shows: its state, its phase, and its time in whole
/// seconds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Face {
    pub state: FaceState,
    /// The running or paused phase, or the one `Waiting` waits for.
    pub phase: Option<Phase>,
    pub seconds: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FaceState {
    Idle,
    Running,
    Paused,
    Waiting,
    /// A countdown reached zero and waits for the session to be ended.
    Finished,
}

impl Face {
    /// What the library's timer shows now.
    pub fn of_library(library: &AppLibrary, now: Timestamp) -> Face {
        Face::of(
            library.timer(),
            library.prefs(),
            library.countdown_ms(),
            now,
        )
    }

    /// The time left in a timed interval, counting a started second as
    /// whole, or the time so far on a stopwatch. `Idle` shows the length
    /// Start would run, a countdown's being `countdown_ms`, and `Waiting`
    /// the length of the phase it waits for.
    fn of(timer: &Timer, prefs: &Prefs, countdown_ms: i64, now: Timestamp) -> Face {
        let (state, phase) = match timer.state() {
            State::Idle if timer.is_finished() => (FaceState::Finished, None),
            State::Idle => (FaceState::Idle, None),
            State::Running { interval, .. } => (FaceState::Running, Some(interval.phase())),
            State::Paused { interval, .. } => (FaceState::Paused, Some(interval.phase())),
            State::Waiting { next } => (FaceState::Waiting, Some(next)),
        };
        let ms = match (timer.left_ms(now), timer.elapsed_ms(now)) {
            (Some(left), _) => (left + 999).div_euclid(1000) * 1000,
            (None, Some(elapsed)) => elapsed,
            (None, None) if state == FaceState::Finished => 0,
            (None, None) => match (phase, timer.mode()) {
                (Some(phase), _) => phase_minutes(prefs, phase) * 60_000,
                (None, Mode::Pomodoro) => i64::from(prefs.focus_min()) * 60_000,
                (None, Mode::Countdown) => countdown_ms,
                (None, Mode::Stopwatch) => 0,
            },
        };
        Face {
            state,
            phase,
            seconds: ms.div_euclid(1000),
        }
    }

    /// `24:13`, or `1:02:03` from an hour on.
    pub fn time(&self) -> String {
        let (h, m, s) = (
            self.seconds / 3600,
            self.seconds / 60 % 60,
            self.seconds % 60,
        );
        if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m:02}:{s:02}")
        }
    }

    pub fn title(&self) -> String {
        match (self.state, self.phase) {
            (FaceState::Idle, _) => "Flumen".into(),
            (FaceState::Running, _) => trf!("{time} \u{b7} Flumen", time = self.time()),
            (FaceState::Paused, _) => trf!("Paused {time} \u{b7} Flumen", time = self.time()),
            (FaceState::Waiting, Some(Phase::Focus)) => tr("Back to focus \u{b7} Flumen").into(),
            (FaceState::Waiting, _) => tr("Break time \u{b7} Flumen").into(),
            (FaceState::Finished, _) => tr("Time’s up \u{b7} Flumen").into(),
        }
    }
}

fn phase_minutes(prefs: &Prefs, phase: Phase) -> i64 {
    i64::from(match phase {
        Phase::Focus => prefs.focus_min(),
        Phase::ShortBreak => prefs.short_break_min(),
        Phase::LongBreak => prefs.long_break_min(),
    })
}

/// How long until the shown time's next second turns, while the timer
/// runs. At once when the interval has reached its length.
fn next_tick(timer: &Timer, now: Timestamp) -> Option<Duration> {
    let State::Running { .. } = timer.state() else {
        return None;
    };
    if timer.left_ms(now).is_some_and(|left| left <= 0) {
        return Some(Duration::ZERO);
    }
    let elapsed = timer.elapsed_ms(now)?;
    let wait = 1000 - elapsed.rem_euclid(1000) + LATE_MS;
    Some(Duration::from_millis(wait as u64))
}

/// The tasks' names as one line, or `None` when no task is named.
pub fn task_titles(
    library: &AppLibrary,
    tasks: impl IntoIterator<Item = TaskId>,
) -> Option<String> {
    let titles: Vec<String> = tasks
        .into_iter()
        .filter_map(|id| library.task(id))
        .map(|task| task.display_title().trim().to_owned())
        .collect();
    (!titles.is_empty()).then(|| titles.join(", "))
}

pub fn mode_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Pomodoro => "pomodoro",
        Mode::Stopwatch => "stopwatch",
        Mode::Countdown => "countdown",
    }
}

fn phase_key(phase: Phase) -> &'static str {
    match phase {
        Phase::Focus => "focus",
        Phase::ShortBreak => "short",
        Phase::LongBreak => "long",
    }
}

pub fn state_key(state: FaceState) -> &'static str {
    match state {
        FaceState::Idle => "idle",
        FaceState::Running => "running",
        FaceState::Paused => "paused",
        FaceState::Waiting => "waiting",
        FaceState::Finished => "finished",
    }
}

/// Runs a timer verb at the clock's time, and rings the chime when it
/// found an interval ended.
pub fn timer_verb(
    library: &Entity<AppLibrary>,
    verb: &'static str,
    cx: &mut App,
    act: impl FnOnce(&mut AppLibrary, Timestamp) -> Chime,
) {
    let now = Clock::now(cx);
    let (chime, began) = library.update(cx, |library, cx| {
        let before = library.timer().run().is_none();
        let chime = act(library, now);
        cx.notify();
        (chime, before && library.timer().run().is_some())
    });
    chime_for(library, chime, verb, cx);
    // Once for a session, whichever button started it: its later intervals
    // and a resumed one are the same run.
    if began {
        crate::playlist::session_started(library, cx);
    }
}

/// Plays the chime when the sound is on, and shows a toast when the
/// notification is on. A replay only notes each in `--report-focus`, so
/// checks stay silent.
fn chime_for(library: &Entity<AppLibrary>, chime: Chime, verb: &'static str, cx: &mut App) {
    if chime == Chime::Quiet {
        return;
    }
    let library = library.read(cx);
    let prefs = *library.prefs();
    let (title, body) = toast_text(library.timer().state());
    if prefs.sound() {
        FocusReport::sound(cx, verb);
        if !replay::probing(cx) {
            platform::play_wav(chime::wav());
        }
    }
    if prefs.notify() {
        FocusReport::toast(cx, verb, title, body);
        if !replay::probing(cx) {
            platform::notify(platform::Badge::Done, title, body);
        }
    }
}

/// What a toast says, by the state the end left the timer in.
fn toast_text(state: State) -> (&'static str, &'static str) {
    match state {
        State::Waiting {
            next: Phase::ShortBreak,
        } => (tr("Focus interval done"), tr("Time for a short break.")),
        State::Waiting {
            next: Phase::LongBreak,
        } => (tr("Focus interval done"), tr("Time for a long break.")),
        State::Waiting { next: Phase::Focus } => (tr("Break over"), tr("Time to focus again.")),
        State::Idle => (tr("Countdown done"), tr("The countdown has ended.")),
        State::Running { .. } | State::Paused { .. } => {
            (tr("Interval done"), tr("The next one has started."))
        }
    }
}

/// How much of the timer's progress ring is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ring {
    /// Idle, or waiting between Pomodoro intervals.
    Off,
    /// A stopwatch, which has no length to measure against.
    Whole,
    /// The share of a timed interval gone so far, from 0 to 1.
    Part(f32),
}

pub fn ring(timer: &Timer, now: Timestamp) -> Ring {
    let length = match timer.state() {
        State::Idle | State::Waiting { .. } => return Ring::Off,
        State::Running { length_ms, .. } | State::Paused { length_ms, .. } => length_ms,
    };
    let (Some(length), Some(elapsed)) = (length, timer.elapsed_ms(now)) else {
        return Ring::Whole;
    };
    Ring::Part((elapsed as f64 / length as f64).clamp(0., 1.) as f32)
}

/// Notifies its observers on each second that ends nothing, and leaves the
/// library alone then, so only what shows the time redraws.
pub struct Ticker {
    library: Entity<AppLibrary>,
    title: String,
    next: Option<Task<()>>,
}

impl Ticker {
    pub fn new(library: Entity<AppLibrary>, window: &mut Window, cx: &mut Context<Self>) -> Ticker {
        cx.observe_in(&library, window, |ticker, _, window, cx| {
            ticker.refresh(window, cx)
        })
        .detach();
        // The window's title speaks the interface language: a new choice
        // retitles it at once.
        cx.observe_global_in::<crate::i18n::LanguageChanged>(window, |ticker, window, cx| {
            ticker.refresh(window, cx)
        })
        .detach();
        let mut ticker = Ticker {
            library,
            title: String::new(),
            next: None,
        };
        ticker.refresh(window, cx);
        ticker
    }

    /// Shows the timer in the title and the report, and sets the next
    /// tick while it runs.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        let library = self.library.read(cx);
        let timer = library.timer();
        let face = Face::of_library(library, now);
        let title = face.title();
        let snapshot = TimerSnapshot {
            state: state_key(face.state),
            mode: mode_key(timer.mode()),
            phase: face.phase.map(phase_key),
            shown: face.time(),
            title: title.clone(),
            task: task_titles(library, timer.picks().tasks().iter().copied()),
            spaces: timer
                .picks()
                .spaces()
                .iter()
                .filter_map(|id| library.space(*id))
                .map(|space| crate::spaces::display_title(space).to_string())
                .collect(),
            cycle: timer.done_in_cycle(),
            ends: match face.state {
                FaceState::Running => timer
                    .left_ms(now)
                    .map(|left| Timestamp::from_millis(now.as_millis() + left)),
                _ => None,
            },
            read: ReadAt(now),
        };
        let wait = next_tick(timer, now);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        FocusReport::observe_timer(cx, snapshot);
        self.next = wait.map(|wait| {
            cx.spawn_in(window, async move |ticker, cx| {
                cx.background_executor().timer(wait).await;
                let _ = ticker.update_in(cx, |ticker, window, cx| ticker.tick(window, cx));
            })
        });
    }

    /// Catches the timer up. An interval that ended changes the library,
    /// whose observers show it everywhere. Otherwise only the title and
    /// the ticker's observers change.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        let (chime, changed) = self.library.update(cx, |library, cx| {
            let before = library.timer().state();
            let chime = library.tick(now);
            let changed = library.timer().state() != before;
            if changed {
                cx.notify();
            }
            (chime, changed)
        });
        chime_for(&self.library, chime, "tick", cx);
        if !changed {
            self.refresh(window, cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{Interval, Picks, SessionId};

    fn timer(state: State, mode: Mode) -> Timer {
        Timer::from_stored(state, mode, Picks::default(), 0, Timestamp::from_millis(0)).unwrap()
    }

    fn at(ms: i64) -> Timestamp {
        Timestamp::from_millis(ms)
    }

    #[test]
    fn the_title_and_time_follow_each_state() {
        let prefs = Prefs::DEFAULT;
        let focus = Interval::Focus(SessionId::from_bytes(&[1; 16]).unwrap());
        let running = |interval, length| State::Running {
            interval,
            since: at(1_000),
            banked_ms: 0,
            length_ms: length,
        };
        let faces: Vec<(String, String)> = [
            (timer(State::Idle, Mode::Pomodoro), 0),
            (timer(State::Idle, Mode::Countdown), 0),
            (timer(State::Idle, Mode::Stopwatch), 0),
            (
                timer(running(focus, Some(1_500_000)), Mode::Pomodoro),
                1_000,
            ),
            (
                timer(running(focus, Some(1_500_000)), Mode::Pomodoro),
                1_001,
            ),
            (
                timer(running(focus, Some(1_500_000)), Mode::Pomodoro),
                48_000,
            ),
            (timer(running(focus, None), Mode::Stopwatch), 3_724_999),
            (
                timer(
                    State::Paused {
                        interval: focus,
                        banked_ms: 107_400,
                        length_ms: Some(1_500_000),
                    },
                    Mode::Pomodoro,
                ),
                9_999_999,
            ),
            (
                timer(running(Interval::ShortBreak, Some(300_000)), Mode::Pomodoro),
                300_000,
            ),
            (
                timer(
                    State::Waiting {
                        next: Phase::LongBreak,
                    },
                    Mode::Pomodoro,
                ),
                0,
            ),
            (
                timer(State::Waiting { next: Phase::Focus }, Mode::Pomodoro),
                0,
            ),
        ]
        .into_iter()
        .map(|(timer, now)| {
            let face = Face::of(&timer, &prefs, 600_000, at(now));
            (face.time(), face.title())
        })
        .collect();
        let pair = |time: &str, title: &str| (time.to_owned(), title.to_owned());
        assert_eq!(
            faces,
            vec![
                pair("25:00", "Flumen"),
                pair("10:00", "Flumen"),
                pair("00:00", "Flumen"),
                pair("25:00", "25:00 \u{b7} Flumen"),
                pair("25:00", "25:00 \u{b7} Flumen"),
                pair("24:13", "24:13 \u{b7} Flumen"),
                pair("1:02:03", "1:02:03 \u{b7} Flumen"),
                pair("23:13", "Paused 23:13 \u{b7} Flumen"),
                pair("00:01", "00:01 \u{b7} Flumen"),
                pair("15:00", "Break time \u{b7} Flumen"),
                pair("25:00", "Back to focus \u{b7} Flumen"),
            ]
        );
    }

    #[test]
    fn a_countdown_at_zero_says_so_until_the_session_is_ended() {
        let session = SessionId::from_bytes(&[1; 16]).unwrap();
        let running = Timer::from_stored(
            State::Running {
                interval: Interval::Focus(session),
                since: at(0),
                banked_ms: 0,
                length_ms: Some(600_000),
            },
            Mode::Countdown,
            Picks::default(),
            0,
            at(0),
        )
        .unwrap();
        let finished = Timer::from_stored(
            State::Idle,
            Mode::Countdown,
            Picks::default(),
            0,
            at(600_000),
        )
        .unwrap()
        .with_run(running.run());

        let face = Face::of(&finished, &Prefs::DEFAULT, 1_800_000, at(700_000));

        assert_eq!(face.state, FaceState::Finished);
        assert_eq!(
            (face.time(), face.title()),
            ("00:00".to_owned(), "Time’s up \u{b7} Flumen".to_owned())
        );
    }

    #[test]
    fn an_idle_countdown_shows_the_time_it_would_start_from() {
        let idle = timer(State::Idle, Mode::Countdown);
        let face = Face::of(&idle, &Prefs::DEFAULT, 1_800_000, at(0));
        assert_eq!((face.state, face.time()), (FaceState::Idle, "30:00".into()));
    }

    #[test]
    fn the_ring_shows_how_far_the_interval_has_gone() {
        let focus = Interval::Focus(SessionId::from_bytes(&[1; 16]).unwrap());
        let running = |length_ms, mode| {
            timer(
                State::Running {
                    interval: focus,
                    since: at(1_000),
                    banked_ms: 0,
                    length_ms,
                },
                mode,
            )
        };
        let paused = |banked_ms, length_ms, mode| {
            timer(
                State::Paused {
                    interval: focus,
                    banked_ms,
                    length_ms,
                },
                mode,
            )
        };
        let rings: Vec<Ring> = [
            (timer(State::Idle, Mode::Pomodoro), 0),
            (timer(State::Idle, Mode::Countdown), 0),
            (timer(State::Idle, Mode::Stopwatch), 0),
            (
                timer(
                    State::Waiting {
                        next: Phase::ShortBreak,
                    },
                    Mode::Pomodoro,
                ),
                0,
            ),
            (
                timer(State::Waiting { next: Phase::Focus }, Mode::Pomodoro),
                0,
            ),
            (running(Some(400_000), Mode::Pomodoro), 1_000),
            (running(Some(400_000), Mode::Pomodoro), 101_000),
            (running(Some(400_000), Mode::Countdown), 301_000),
            (running(Some(400_000), Mode::Countdown), 401_000),
            (running(Some(400_000), Mode::Countdown), 9_000_000),
            (paused(100_000, Some(400_000), Mode::Pomodoro), 9_000_000),
            (paused(200_000, Some(400_000), Mode::Countdown), 0),
            (running(None, Mode::Stopwatch), 1_000),
            (running(None, Mode::Stopwatch), 9_000_000),
            (paused(60_000, None, Mode::Stopwatch), 0),
        ]
        .into_iter()
        .map(|(timer, now)| ring(&timer, at(now)))
        .collect();
        assert_eq!(
            rings,
            vec![
                Ring::Off,
                Ring::Off,
                Ring::Off,
                Ring::Off,
                Ring::Off,
                Ring::Part(0.),
                Ring::Part(0.25),
                Ring::Part(0.75),
                Ring::Part(1.),
                Ring::Part(1.),
                Ring::Part(0.25),
                Ring::Part(0.5),
                Ring::Whole,
                Ring::Whole,
                Ring::Whole,
            ]
        );
    }

    #[test]
    fn a_tick_lands_just_after_the_shown_second_turns() {
        let focus = Interval::Focus(SessionId::from_bytes(&[1; 16]).unwrap());
        let running = |banked_ms, length_ms| {
            timer(
                State::Running {
                    interval: focus,
                    since: at(1_000),
                    banked_ms,
                    length_ms,
                },
                if length_ms.is_some() {
                    Mode::Countdown
                } else {
                    Mode::Stopwatch
                },
            )
        };
        let waits: Vec<Option<u128>> = [
            (running(0, Some(600_000)), 1_000),
            (running(0, Some(600_000)), 1_250),
            (running(1_700, Some(600_000)), 1_000),
            (running(0, None), 5_999),
            (running(0, Some(600_000)), 601_000),
            (timer(State::Idle, Mode::Countdown), 1_000),
        ]
        .into_iter()
        .map(|(timer, now)| next_tick(&timer, at(now)).map(|wait| wait.as_millis()))
        .collect();
        assert_eq!(
            waits,
            vec![Some(1_010), Some(760), Some(310), Some(11), Some(0), None]
        );
    }
}
