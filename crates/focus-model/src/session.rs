use crate::id::{SessionId, TaskId};
use crate::time::Timestamp;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Mode {
    Pomodoro,
    Stopwatch,
    Countdown,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Pomodoro, Mode::Stopwatch, Mode::Countdown];
}

/// How a session ended.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ending {
    /// The interval ran out.
    Completed,
    Stopped,
}

/// One stretch of focused work: a Pomodoro focus interval, or a stopwatch
/// or countdown run from Start to its end. Written when it starts and
/// closed when it ends.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FocusSession {
    id: SessionId,
    mode: Mode,
    task: Option<TaskId>,
    started_at: Timestamp,
    /// `None` while it runs or is paused.
    ended: Option<(Timestamp, Ending)>,
    /// Focused time, pauses left out. While the session is open, the time
    /// banked by its last pause.
    worked_ms: i64,
}

impl FocusSession {
    /// Rebuilds a stored session. `None` when it ends before it started or
    /// its focused time is negative.
    pub fn from_stored(
        id: SessionId,
        mode: Mode,
        task: Option<TaskId>,
        started_at: Timestamp,
        ended: Option<(Timestamp, Ending)>,
        worked_ms: i64,
    ) -> Option<FocusSession> {
        let in_order = ended.is_none_or(|(at, _)| at >= started_at);
        (in_order && worked_ms >= 0).then_some(FocusSession {
            id,
            mode,
            task,
            started_at,
            ended,
            worked_ms,
        })
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn task(&self) -> Option<TaskId> {
        self.task
    }

    pub fn started_at(&self) -> Timestamp {
        self.started_at
    }

    pub fn ended_at(&self) -> Option<Timestamp> {
        self.ended.map(|(at, _)| at)
    }

    pub fn ending(&self) -> Option<Ending> {
        self.ended.map(|(_, ending)| ending)
    }

    pub fn is_open(&self) -> bool {
        self.ended.is_none()
    }

    pub fn worked_ms(&self) -> i64 {
        self.worked_ms
    }

    pub(crate) fn open(
        id: SessionId,
        mode: Mode,
        task: Option<TaskId>,
        at: Timestamp,
    ) -> FocusSession {
        FocusSession {
            id,
            mode,
            task,
            started_at: at,
            ended: None,
            worked_ms: 0,
        }
    }

    pub(crate) fn bank(&mut self, worked_ms: i64) {
        self.worked_ms = worked_ms;
    }

    pub(crate) fn close(&mut self, at: Timestamp, worked_ms: i64, ending: Ending) {
        self.ended = Some((at.max(self.started_at), ending));
        self.worked_ms = worked_ms;
    }

    pub(crate) fn retarget(&mut self, task: Option<TaskId>) -> bool {
        let changed = self.task != task;
        self.task = task;
        changed
    }
}
