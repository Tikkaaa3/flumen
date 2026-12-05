//! Estimates, repeats, and the completions a repeating task leaves behind.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use super::{Change, Library, Persist};
use crate::day::Day;
use crate::estimate::Estimate;
use crate::id::TaskId;
use crate::repeat::{Completion, Repeat};
use crate::task::Task;
use crate::time::Timestamp;

/// Every completion, oldest first within each task.
#[derive(Default, Clone)]
pub(super) struct Completions {
    by_task: BTreeMap<TaskId, Vec<Completion>>,
}

impl Completions {
    pub(super) fn new(completions: Vec<Completion>) -> Completions {
        let mut all = Completions::default();
        for completion in completions {
            all.push(completion);
        }
        for list in all.by_task.values_mut() {
            list.sort_by_key(|c| (c.done_at(), c.id()));
        }
        all
    }

    fn push(&mut self, completion: Completion) {
        self.by_task
            .entry(completion.task())
            .or_default()
            .push(completion);
    }

    fn latest(&self, task: TaskId) -> Option<Completion> {
        self.by_task.get(&task)?.last().copied()
    }

    fn pop(&mut self, task: TaskId) {
        if let Some(list) = self.by_task.get_mut(&task) {
            list.pop();
        }
    }
}

impl<P: Persist> Library<P> {
    /// Sets or clears a live task's estimate.
    pub fn set_estimate(&mut self, id: TaskId, estimate: Option<Estimate>, now: Timestamp) {
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            task.is_live() && task.set_estimate(estimate, now)
        });
        self.commit(batch);
    }

    /// Makes a live task repeat, or changes how it does. A task that can't
    /// repeat, as `Task::repeat_refused` says, stays as it is.
    pub fn set_repeat(&mut self, id: TaskId, repeat: Repeat, now: Timestamp) {
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            task.is_live() && task.repeat_refused().is_none() && task.set_repeat(Some(repeat), now)
        });
        self.commit(batch);
    }

    /// Stops a task repeating. It keeps its current due date.
    pub fn end_repeat(&mut self, id: TaskId, now: Timestamp) {
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            task.is_live() && task.set_repeat(None, now)
        });
        self.commit(batch);
    }

    /// Records a check of a repeating task on `today` and moves its due
    /// date to the next time, in one batch. The task stays open. Returns
    /// the completion, or `None` for a task that doesn't repeat.
    pub fn complete_repeat(
        &mut self,
        id: TaskId,
        today: Day,
        now: Timestamp,
    ) -> Option<Completion> {
        let task = self.tasks.get(id).filter(|task| task.is_live())?;
        let (repeat, due) = (task.repeat()?, task.due()?);
        // A clock set back can't make this check older than the last one,
        // which undo and the next start take as the latest.
        let at = self.completions.latest(id).map_or(now, |last| {
            now.max(Timestamp::from_millis(
                last.done_at().as_millis().saturating_add(1),
            ))
        });
        let completion = Completion::record(id, at, today, due);
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            match repeat.next_due(due, today) {
                // `set_due` automatically advances and re-arms due-anchored reminders.
                Some(next) => task.set_due(Some(next), now),
                // Past the end of the calendar there is no next time.
                None => task.set_repeat(None, now),
            }
        });
        self.completions.push(completion);
        batch.push(Change::Completion(completion));
        self.commit(batch);
        Some(completion)
    }

    /// Takes back a task's latest check: its due date returns and the
    /// completion goes, in one batch. An older completion stays, because
    /// the dates after it have moved on.
    pub fn undo_completion(&mut self, completion: Completion, now: Timestamp) {
        if !self.can_undo(completion) {
            return;
        }
        let task = completion.task();
        let mut batch = vec![];
        self.tasks.update(task, &mut batch, |task| {
            task.set_due(Some(completion.due()), now)
        });
        self.completions.pop(task);
        batch.push(Change::CompletionRemoved {
            id: completion.id(),
        });
        self.commit(batch);
    }

    /// Moves a repeating task to its next time and records no completion.
    pub fn skip_repeat(&mut self, id: TaskId, today: Day, now: Timestamp) {
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            let next = task
                .repeat()
                .zip(task.due())
                .filter(|_| task.is_live())
                .and_then(|(repeat, due)| repeat.skip(due, today));
            next.is_some_and(|next| task.set_due(Some(next), now))
        });
        self.commit(batch);
    }

    /// Whether undo can take `completion` back: it is the latest of a live
    /// task that is still open.
    pub fn can_undo(&self, completion: Completion) -> bool {
        self.completions.latest(completion.task()) == Some(completion)
            && self
                .tasks
                .get(completion.task())
                .is_some_and(|task| task.is_live() && !task.is_done())
    }

    /// The completions of live tasks, the latest first, for the Done group.
    pub fn completions_done(&self) -> Vec<Completion> {
        let mut all: Vec<Completion> = self
            .completions
            .by_task
            .iter()
            .filter(|(task, _)| {
                self.tasks
                    .get(**task)
                    .is_some_and(|task| task.is_live() && task.card().is_none())
            })
            .flat_map(|(_, list)| list.iter().copied())
            .collect();
        all.sort_by_key(|c| Reverse((c.done_at(), c.id())));
        all
    }

    /// The focused time of this occurrence of a task, in milliseconds: its
    /// share of the sessions linked to it that started since its last
    /// completion, or of all of them when it has none. An open session
    /// counts what it has banked. Earlier sessions stay in the history.
    pub fn time_worked_ms(&self, task: TaskId) -> i64 {
        let since = self.completions.latest(task).map(Completion::done_at);
        self.sessions
            .values()
            .filter(|session| since.is_none_or(|at| session.started_at() >= at))
            .map(|session| session.worked_on(task))
            .fold(0, i64::saturating_add)
    }

    /// Each open repeating task's next times as they stand on `today`, as
    /// `(task, day)`, by day and oldest task first in a day. Upcoming shows
    /// these faded, and nothing about them is stored.
    pub fn faded_times(&self, today: Day, count: usize) -> Vec<(&Task, Day)> {
        let mut times: Vec<(&Task, Day)> = self
            .tasks
            .all()
            .filter(|task| task.is_live() && !task.is_done() && task.card().is_none())
            .filter_map(|task| Some((task, task.repeat()?, task.due()?)))
            .flat_map(|(task, repeat, due)| {
                repeat
                    .next_times(due, today, count)
                    .into_iter()
                    .map(move |day| (task, day))
            })
            .collect();
        times.sort_by_key(|(task, day)| (*day, task.created_at(), task.id()));
        times
    }
}

#[cfg(test)]
#[path = "repeats_tests.rs"]
mod tests;
