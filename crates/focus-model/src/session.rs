use std::collections::BTreeSet;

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
    /// Each task it worked on with its share of `worked_ms`, by task id. The
    /// shares add up to `worked_ms`, and stay as they were stored when the
    /// task is edited later.
    shares: Vec<(TaskId, i64)>,
    started_at: Timestamp,
    /// `None` while it runs or is paused.
    ended: Option<(Timestamp, Ending)>,
    /// Focused time, pauses left out. While the session is open, the time
    /// banked by its last pause.
    worked_ms: i64,
}

/// `worked_ms` split evenly between `tasks`. What can't be split goes a
/// millisecond each to the first tasks, so the shares add up exactly.
fn even_shares(tasks: impl ExactSizeIterator<Item = TaskId>, worked_ms: i64) -> Vec<(TaskId, i64)> {
    let count = tasks.len() as i64;
    tasks
        .enumerate()
        .map(|(k, task)| {
            let extra = i64::from((k as i64) < worked_ms % count);
            (task, worked_ms / count + extra)
        })
        .collect()
}

impl FocusSession {
    /// Rebuilds a stored session, with `task` holding all of its time.
    /// `None` when it ends before it started or its focused time is
    /// negative.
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
            shares: task.map(|task| (task, worked_ms)).into_iter().collect(),
            started_at,
            ended,
            worked_ms,
        })
    }

    /// The same session with the shares as they were stored.
    pub fn with_shares(mut self, shares: impl IntoIterator<Item = (TaskId, i64)>) -> FocusSession {
        self.shares = shares.into_iter().collect();
        self.shares.sort_by_key(|(task, _)| *task);
        self.shares.dedup_by_key(|(task, _)| *task);
        self
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The tasks it worked on, by id.
    pub fn tasks(&self) -> impl ExactSizeIterator<Item = TaskId> + '_ {
        self.shares.iter().map(|(task, _)| *task)
    }

    /// Each task with its share of the focused time, by task id.
    pub fn shares(&self) -> &[(TaskId, i64)] {
        &self.shares
    }

    /// The focused time that counts for `task`.
    pub fn worked_on(&self, task: TaskId) -> i64 {
        self.shares
            .iter()
            .find(|(each, _)| *each == task)
            .map_or(0, |(_, ms)| *ms)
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
        tasks: &BTreeSet<TaskId>,
        at: Timestamp,
    ) -> FocusSession {
        FocusSession {
            id,
            mode,
            shares: even_shares(tasks.iter().copied(), 0),
            started_at: at,
            ended: None,
            worked_ms: 0,
        }
    }

    pub(crate) fn bank(&mut self, worked_ms: i64) {
        self.worked_ms = worked_ms;
        self.share_out();
    }

    pub(crate) fn close(&mut self, at: Timestamp, worked_ms: i64, ending: Ending) {
        self.ended = Some((at.max(self.started_at), ending));
        self.worked_ms = worked_ms;
        self.share_out();
    }

    /// Points the session at `tasks`, which share all of its time so far.
    pub(crate) fn retarget(&mut self, tasks: &BTreeSet<TaskId>) -> bool {
        let changed = !self.tasks().eq(tasks.iter().copied());
        if changed {
            self.shares = even_shares(tasks.iter().copied(), self.worked_ms);
        }
        changed
    }

    fn share_out(&mut self) {
        let tasks: Vec<TaskId> = self.tasks().collect();
        self.shares = even_shares(tasks.into_iter(), self.worked_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(n: u8) -> TaskId {
        TaskId::from_bytes(&[n; 16]).unwrap()
    }

    fn id() -> SessionId {
        SessionId::from_bytes(&[9; 16]).unwrap()
    }

    fn t(ms: i64) -> Timestamp {
        Timestamp::from_millis(ms)
    }

    fn tasks(ids: &[u8]) -> BTreeSet<TaskId> {
        ids.iter().map(|n| task(*n)).collect()
    }

    #[test]
    fn a_session_on_two_tasks_splits_its_time_evenly() {
        let mut session = FocusSession::open(id(), Mode::Countdown, &tasks(&[1, 2]), t(0));

        session.close(t(1_800_000), 1_800_000, Ending::Completed);

        assert_eq!(session.worked_on(task(1)), 900_000);
        assert_eq!(session.worked_on(task(2)), 900_000);
    }

    #[test]
    fn the_shares_always_add_up_to_the_time_worked() {
        for worked in [0, 1, 2, 3, 100, 1_000, 1_000_001, 1_799_999] {
            for count in 1..=7u8 {
                let ids: Vec<u8> = (1..=count).collect();
                let mut session = FocusSession::open(id(), Mode::Stopwatch, &tasks(&ids), t(0));
                session.close(t(worked), worked, Ending::Stopped);
                let total: i64 = session.shares().iter().map(|(_, ms)| *ms).sum();
                let least = session.shares().iter().map(|(_, ms)| *ms).min().unwrap();
                let most = session.shares().iter().map(|(_, ms)| *ms).max().unwrap();
                assert_eq!(total, worked, "{worked} ms over {count} tasks");
                assert!(most - least <= 1, "{worked} ms over {count} tasks");
            }
        }
    }

    #[test]
    fn one_task_counts_the_whole_session() {
        let mut session = FocusSession::open(id(), Mode::Pomodoro, &tasks(&[1]), t(0));

        session.bank(61_001);
        assert_eq!(session.worked_on(task(1)), 61_001, "what a pause banked");

        session.close(t(90_000), 90_001, Ending::Stopped);
        assert_eq!(session.worked_on(task(1)), 90_001);
        assert_eq!(session.worked_on(task(2)), 0, "a task it never named");
    }

    #[test]
    fn a_stored_session_keeps_its_shares_as_they_were() {
        let stored = FocusSession::from_stored(id(), Mode::Pomodoro, None, t(0), None, 300)
            .unwrap()
            .with_shares([(task(2), 100), (task(1), 200), (task(2), 999)]);

        assert_eq!(stored.shares(), &[(task(1), 200), (task(2), 100)]);
        assert_eq!(stored.tasks().collect::<Vec<_>>(), vec![task(1), task(2)]);
    }

    #[test]
    fn changing_the_tasks_shares_the_time_so_far_between_the_new_ones() {
        let mut session = FocusSession::open(id(), Mode::Stopwatch, &tasks(&[1]), t(0));
        session.bank(600_000);

        assert!(session.retarget(&tasks(&[1, 2, 3])));
        assert_eq!(
            session.shares(),
            &[(task(1), 200_000), (task(2), 200_000), (task(3), 200_000)]
        );
        assert!(!session.retarget(&tasks(&[1, 2, 3])), "the same tasks");

        assert!(session.retarget(&BTreeSet::new()));
        assert_eq!(session.shares(), &[], "no task keeps the time");
        assert_eq!(session.worked_ms(), 600_000, "the session still has it");
    }
}
