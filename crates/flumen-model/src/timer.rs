//! The live timer: one pure state machine over wall-clock times. The app
//! calls its verbs, through `Library`, with the clock's time and renders it.
//! Time comes from the clock, never from ticks, so a minimized window, a
//! sleeping PC, or a closed app can't make it wrong.

use std::collections::BTreeSet;

use crate::id::{SessionId, SpaceId, TaskId};
use crate::prefs::Prefs;
use crate::session::{Ending, Mode};
use crate::time::Timestamp;

/// A stopped focus interval shorter than this is removed, not recorded.
pub const SHORTEST_SESSION_MS: i64 = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Phase {
    Focus,
    ShortBreak,
    LongBreak,
}

/// What a running or paused timer is timing. A focus interval names its
/// one open session, and a break has none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Interval {
    Focus(SessionId),
    ShortBreak,
    LongBreak,
}

impl Interval {
    pub fn phase(self) -> Phase {
        match self {
            Interval::Focus(_) => Phase::Focus,
            Interval::ShortBreak => Phase::ShortBreak,
            Interval::LongBreak => Phase::LongBreak,
        }
    }

    pub fn session(self) -> Option<SessionId> {
        match self {
            Interval::Focus(session) => Some(session),
            Interval::ShortBreak | Interval::LongBreak => None,
        }
    }
}

/// `length_ms` is `None` exactly for a stopwatch. Elapsed time is
/// `banked_ms + (now - since)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Idle,
    Running {
        interval: Interval,
        since: Timestamp,
        banked_ms: i64,
        length_ms: Option<i64>,
    },
    Paused {
        interval: Interval,
        banked_ms: i64,
        length_ms: Option<i64>,
    },
    /// A Pomodoro interval ran out, and `next` waits for a click.
    Waiting {
        next: Phase,
    },
}

/// The tasks and Spaces "Working on" names. A focus interval starts with
/// them, and changing them during one points its session at them.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Picks {
    tasks: BTreeSet<TaskId>,
    spaces: BTreeSet<SpaceId>,
}

impl Picks {
    pub fn new(tasks: impl IntoIterator<Item = TaskId>, spaces: BTreeSet<SpaceId>) -> Picks {
        Picks {
            tasks: tasks.into_iter().collect(),
            spaces,
        }
    }

    pub fn tasks(&self) -> &BTreeSet<TaskId> {
        &self.tasks
    }

    pub fn spaces(&self) -> &BTreeSet<SpaceId> {
        &self.spaces
    }
}

/// The session the person sees, from Start until they end it. It spans a
/// Pomodoro's focus intervals and the breaks between them, and a countdown
/// that reached zero waits inside it until they end it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Run {
    started_at: Timestamp,
    restricted: bool,
}

impl Run {
    pub fn new(started_at: Timestamp, restricted: bool) -> Run {
        Run {
            started_at,
            restricted,
        }
    }

    pub fn started_at(self) -> Timestamp {
        self.started_at
    }

    /// Whether it started with notes picked, so only those notes open until
    /// it ends.
    pub fn restricted(self) -> bool {
        self.restricted
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Timer {
    state: State,
    /// The mode Start runs. It changes only in `Idle`.
    mode: Mode,
    /// No mode is picked, so `mode` is the stopwatch and the session counts
    /// up.
    no_mode: bool,
    picks: Picks,
    /// From Start until the person ends the session.
    run: Option<Run>,
    /// What the next countdown runs for, handed over just before a verb
    /// starts one. It is never stored.
    next_countdown_ms: Option<i64>,
    /// Pomodoro focus intervals finished since the last long break.
    done_in_cycle: u8,
    /// The latest time the timer has seen. The timer's time is
    /// `max(now, high_water)`, so a clock moved back stops it instead of
    /// running it backward.
    high_water: Timestamp,
}

/// What a verb did to the records outside the timer, for `Library` to
/// apply and persist with the timer in one batch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Effect {
    /// A focus interval began, so a session opens with the picks.
    Opened {
        session: SessionId,
        mode: Mode,
        at: Timestamp,
    },
    /// A pause banked the open session's focused time so far.
    Banked { session: SessionId, worked_ms: i64 },
    Closed {
        session: SessionId,
        at: Timestamp,
        worked_ms: i64,
        ending: Ending,
    },
    /// The open session goes with its links, leaving no history entry.
    Removed { session: SessionId },
    /// The picks changed during a focus interval.
    Retargeted { session: SessionId },
    /// An interval ran out.
    Chime,
}

impl Default for Timer {
    fn default() -> Timer {
        Timer {
            state: State::Idle,
            mode: Mode::Pomodoro,
            no_mode: false,
            picks: Picks::default(),
            run: None,
            next_countdown_ms: None,
            done_in_cycle: 0,
            high_water: Timestamp::from_millis(0),
        }
    }
}

impl Timer {
    /// Rebuilds a stored timer. `None` when the state can't happen: a break
    /// or `Waiting` outside a Pomodoro, a length that doesn't fit the mode,
    /// or banked time that is negative or reaches the length. A `since`
    /// after `high_water` raises `high_water` to it, so elapsed time can't
    /// go negative. A timer that is running, paused, or waiting is inside a
    /// session, which `with_run` can name.
    pub fn from_stored(
        state: State,
        mode: Mode,
        picks: Picks,
        done_in_cycle: u8,
        high_water: Timestamp,
    ) -> Option<Timer> {
        let fits = |interval: Interval, banked_ms: i64, length_ms: Option<i64>| {
            let length_fits = match (mode, interval, length_ms) {
                (Mode::Stopwatch, Interval::Focus(_), None) => true,
                (Mode::Countdown, Interval::Focus(_), Some(length))
                | (Mode::Pomodoro, _, Some(length)) => banked_ms < length,
                _ => false,
            };
            banked_ms >= 0 && length_fits
        };
        let ok = match state {
            State::Idle => true,
            State::Waiting { .. } => mode == Mode::Pomodoro,
            State::Running {
                interval,
                banked_ms,
                length_ms,
                ..
            }
            | State::Paused {
                interval,
                banked_ms,
                length_ms,
            } => fits(interval, banked_ms, length_ms),
        };
        let high_water = match state {
            State::Running { since, .. } => high_water.max(since),
            _ => high_water,
        };
        let run = (state != State::Idle).then_some(Run::new(high_water, false));
        ok.then_some(Timer {
            state,
            mode,
            no_mode: false,
            picks,
            run,
            next_countdown_ms: None,
            done_in_cycle,
            high_water,
        })
    }

    /// The same timer with its session as stored. A timer that is running,
    /// paused, or waiting keeps the session it has when none is stored.
    pub fn with_run(mut self, run: Option<Run>) -> Timer {
        if run.is_some() || self.state == State::Idle {
            self.run = run;
        }
        self
    }

    /// The same timer with no mode picked, which counts up like the
    /// stopwatch.
    pub fn with_no_mode(mut self, no_mode: bool) -> Timer {
        self.no_mode = no_mode && self.mode == Mode::Stopwatch;
        self
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The mode the person picked, if they picked one.
    pub fn picked_mode(&self) -> Option<Mode> {
        (!self.no_mode).then_some(self.mode)
    }

    /// The session the person sees, from Start until they end it.
    pub fn run(&self) -> Option<Run> {
        self.run
    }

    /// A countdown reached zero and waits for the person to end the session.
    pub fn is_finished(&self) -> bool {
        self.state == State::Idle && self.run.is_some()
    }

    pub fn picks(&self) -> &Picks {
        &self.picks
    }

    pub fn done_in_cycle(&self) -> u8 {
        self.done_in_cycle
    }

    pub fn high_water(&self) -> Timestamp {
        self.high_water
    }

    /// The open session, while a focus interval runs or is paused.
    pub fn session(&self) -> Option<SessionId> {
        match self.state {
            State::Running { interval, .. } | State::Paused { interval, .. } => interval.session(),
            State::Idle | State::Waiting { .. } => None,
        }
    }

    /// The time so far in the running or paused interval, pauses left out
    /// and never past its length. `None` in `Idle` and `Waiting`.
    pub fn elapsed_ms(&self, now: Timestamp) -> Option<i64> {
        let t = now.max(self.high_water);
        match self.state {
            State::Running {
                since,
                banked_ms,
                length_ms,
                ..
            } => {
                let elapsed = banked_ms + (t.as_millis() - since.as_millis()).max(0);
                Some(length_ms.map_or(elapsed, |length| elapsed.min(length)))
            }
            State::Paused { banked_ms, .. } => Some(banked_ms),
            State::Idle | State::Waiting { .. } => None,
        }
    }

    /// The time left in the running or paused interval. `None` for a
    /// stopwatch, in `Idle`, and in `Waiting`.
    pub fn left_ms(&self, now: Timestamp) -> Option<i64> {
        let length = match self.state {
            State::Running { length_ms, .. } | State::Paused { length_ms, .. } => length_ms?,
            State::Idle | State::Waiting { .. } => return None,
        };
        Some(length - self.elapsed_ms(now)?)
    }

    /// The same timer apart from `high_water`, which moves on every verb.
    /// A change in anything else is a transition and is saved.
    pub(crate) fn same_state_as(&self, other: &Timer) -> bool {
        (
            self.state,
            self.mode,
            self.no_mode,
            &self.picks,
            self.run,
            self.done_in_cycle,
        ) == (
            other.state,
            other.mode,
            other.no_mode,
            &other.picks,
            other.run,
            other.done_in_cycle,
        )
    }

    /// Hands over what the next countdown runs for.
    pub(crate) fn plan_countdown(&mut self, length_ms: i64) {
        self.next_countdown_ms = Some(length_ms);
    }

    /// Ends an interval whose length was reached, at the time it was
    /// reached rather than now. A focus interval's session completes with
    /// its whole length, a Pomodoro then waits for the next phase, and a
    /// countdown goes to `Idle`, still inside its session until the person
    /// ends it.
    pub(crate) fn catch_up(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let t = self.advance(now);
        let mut effects = vec![];
        let State::Running {
            interval,
            since,
            banked_ms,
            length_ms: Some(length),
        } = self.state
        else {
            return effects;
        };
        if banked_ms + (t.as_millis() - since.as_millis()) < length {
            return effects;
        }
        let ended_at = Timestamp::from_millis(since.as_millis() + (length - banked_ms));
        self.state = match interval {
            Interval::Focus(session) => {
                effects.push(Effect::Closed {
                    session,
                    at: ended_at,
                    worked_ms: length,
                    ending: Ending::Completed,
                });
                match self.mode {
                    Mode::Pomodoro => {
                        self.done_in_cycle = self.done_in_cycle.saturating_add(1);
                        let next = if self.done_in_cycle >= prefs.long_every() {
                            self.done_in_cycle = 0;
                            Phase::LongBreak
                        } else {
                            Phase::ShortBreak
                        };
                        State::Waiting { next }
                    }
                    Mode::Countdown | Mode::Stopwatch => State::Idle,
                }
            }
            Interval::ShortBreak | Interval::LongBreak => State::Waiting { next: Phase::Focus },
        };
        effects.push(Effect::Chime);
        effects
    }

    /// Repaints only, so it only catches up.
    pub(crate) fn tick(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        self.catch_up(now, prefs)
    }

    /// From `Idle`, opens a session and runs a focus interval in the mode.
    /// A countdown that reached zero waits to be ended instead.
    pub(crate) fn start(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let mut effects = self.catch_up(now, prefs);
        if self.state == State::Idle && self.run.is_none() {
            self.begin_focus(prefs, &mut effects);
        }
        effects
    }

    pub(crate) fn pause(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let mut effects = self.catch_up(now, prefs);
        if let State::Running {
            interval,
            length_ms,
            ..
        } = self.state
            && let Some(banked_ms) = self.elapsed_ms(self.high_water)
        {
            self.state = State::Paused {
                interval,
                banked_ms,
                length_ms,
            };
            if let Interval::Focus(session) = interval {
                effects.push(Effect::Banked {
                    session,
                    worked_ms: banked_ms,
                });
            }
        }
        effects
    }

    pub(crate) fn resume(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let effects = self.catch_up(now, prefs);
        if let State::Paused {
            interval,
            banked_ms,
            length_ms,
        } = self.state
        {
            self.state = State::Running {
                interval,
                since: self.high_water,
                banked_ms,
                length_ms,
            };
        }
        effects
    }

    /// In a focus interval, closes its session as stopped with the focused
    /// time so far, or removes it when that is under a second. In a break
    /// or `Waiting` it changes only the timer. Always ends the person's
    /// session, goes to `Idle`, and starts the Pomodoro count again.
    pub(crate) fn stop(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let mut effects = self.catch_up(now, prefs);
        if let Some(session) = self.session()
            && let Some(worked_ms) = self.elapsed_ms(self.high_water)
        {
            effects.push(if worked_ms < SHORTEST_SESSION_MS {
                Effect::Removed { session }
            } else {
                Effect::Closed {
                    session,
                    at: self.high_water,
                    worked_ms,
                    ending: Ending::Stopped,
                }
            });
        }
        self.state = State::Idle;
        self.run = None;
        self.done_in_cycle = 0;
        effects
    }

    /// Removes the open session with no history entry, ends the person's
    /// session, and goes to `Idle`. The Pomodoro count is kept.
    pub(crate) fn reset(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let mut effects = self.catch_up(now, prefs);
        if let Some(session) = self.session() {
            effects.push(Effect::Removed { session });
        }
        self.state = State::Idle;
        self.run = None;
        effects
    }

    /// From `Waiting`, runs the phase that waited.
    pub(crate) fn start_next(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let mut effects = self.catch_up(now, prefs);
        if let State::Waiting { next } = self.state {
            let interval = match next {
                Phase::Focus => {
                    self.begin_focus(prefs, &mut effects);
                    return effects;
                }
                Phase::ShortBreak => Interval::ShortBreak,
                Phase::LongBreak => Interval::LongBreak,
            };
            self.state = State::Running {
                interval,
                since: self.high_water,
                banked_ms: 0,
                length_ms: Some(prefs.phase_ms(next)),
            };
        }
        effects
    }

    pub(crate) fn set_mode(&mut self, mode: Mode, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let effects = self.catch_up(now, prefs);
        if self.state == State::Idle && self.run.is_none() {
            self.mode = mode;
            self.no_mode = false;
        }
        effects
    }

    /// Picks no mode, so the next session counts up like the stopwatch.
    pub(crate) fn clear_mode(&mut self, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let effects = self.catch_up(now, prefs);
        if self.state == State::Idle && self.run.is_none() {
            self.mode = Mode::Stopwatch;
            self.no_mode = true;
        }
        effects
    }

    pub(crate) fn set_picks(&mut self, picks: Picks, now: Timestamp, prefs: &Prefs) -> Vec<Effect> {
        let mut effects = self.catch_up(now, prefs);
        self.repick(picks, &mut effects);
        effects
    }

    /// Removes `space` from the timer's picked spaces, used when an empty
    /// scratch note that auto-joined a session is discarded or a trashed note
    /// is deleted for good.
    pub(crate) fn unpick_space(&mut self, space: SpaceId) -> bool {
        if !self.picks.spaces.contains(&space) {
            return false;
        }
        let mut spaces = self.picks.spaces.clone();
        spaces.remove(&space);
        self.picks = Picks::new(self.picks.tasks.clone(), spaces);
        true
    }

    /// Lifts a running session's note restriction when its last picked note
    /// is removed so the user is never locked out of every note.
    pub(crate) fn unrestrict(&mut self) {
        if let Some(run) = &mut self.run {
            run.restricted = false;
        }
    }

    /// Picks tasks and their Spaces. During a focus interval, running or
    /// paused, that only points the open session at them. Otherwise it
    /// opens a session and runs focus at once, ending a break early.
    pub(crate) fn start_from_task(
        &mut self,
        picks: Picks,
        now: Timestamp,
        prefs: &Prefs,
    ) -> Vec<Effect> {
        let mut effects = self.catch_up(now, prefs);
        if self.session().is_some() {
            self.repick(picks, &mut effects);
        } else {
            self.picks = picks;
            self.begin_focus(prefs, &mut effects);
        }
        effects
    }

    /// Drops the interval of a timer whose session is missing or closed,
    /// which only a hand-edited file can hold. A repair at load.
    pub(crate) fn abandon(&mut self) {
        self.state = State::Idle;
        self.run = None;
    }

    /// Takes `gone` out of the picks, as the end of a session does with the
    /// scratch notes written during it.
    pub(crate) fn drop_picked_spaces(&mut self, gone: &BTreeSet<SpaceId>) {
        self.picks.spaces.retain(|space| !gone.contains(space));
    }

    fn repick(&mut self, picks: Picks, effects: &mut Vec<Effect>) {
        if picks == self.picks {
            return;
        }
        self.picks = picks;
        if let Some(session) = self.session() {
            effects.push(Effect::Retargeted { session });
        }
    }

    fn begin_focus(&mut self, prefs: &Prefs, effects: &mut Vec<Effect>) {
        let session = SessionId::generate();
        let countdown_ms = self.next_countdown_ms.take();
        let length_ms = match self.mode {
            Mode::Pomodoro => Some(prefs.phase_ms(Phase::Focus)),
            Mode::Countdown => Some(countdown_ms.unwrap_or_else(|| prefs.countdown_ms())),
            Mode::Stopwatch => None,
        };
        let restricted = !self.picks.spaces.is_empty();
        self.run
            .get_or_insert(Run::new(self.high_water, restricted));
        self.state = State::Running {
            interval: Interval::Focus(session),
            since: self.high_water,
            banked_ms: 0,
            length_ms,
        };
        effects.push(Effect::Opened {
            session,
            mode: self.mode,
            at: self.high_water,
        });
    }

    fn advance(&mut self, now: Timestamp) -> Timestamp {
        self.high_water = now.max(self.high_water);
        self.high_water
    }
}

#[cfg(test)]
mod tests;
