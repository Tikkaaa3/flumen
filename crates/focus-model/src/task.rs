use crate::day::Day;
use crate::estimate::Estimate;
use crate::id::{BlockId, SpaceId, TaskId};
use crate::repeat::Repeat;
use crate::space::Title;
use crate::time::Timestamp;

/// What an empty task title shows as. It is never stored.
pub const UNTITLED_TASK: &str = "Untitled task";

/// The checklist block a task was promoted from. While `joined`, the block
/// is the record: its text is the task's title and its done flag the
/// task's done state.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Line {
    space: SpaceId,
    block: BlockId,
    joined: bool,
}

impl Line {
    pub fn new(space: SpaceId, block: BlockId, joined: bool) -> Line {
        Line {
            space,
            block,
            joined,
        }
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn block(&self) -> BlockId {
        self.block
    }

    pub fn joined(&self) -> bool {
        self.joined
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Task {
    id: TaskId,
    title: String,
    done_at: Option<Timestamp>,
    due: Option<Day>,
    line: Option<Line>,
    created_at: Timestamp,
    updated_at: Timestamp,
    deleted_at: Option<Timestamp>,
    estimate: Option<Estimate>,
    /// Only on an open task with a due date and no line.
    repeat: Option<Repeat>,
}

/// Why a task can't take a repeat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoRepeat {
    /// A repeat counts from a due date.
    NoDate,
    /// The line would uncheck itself every time. A task that has left its
    /// line counts too, because it rejoins if the line comes back.
    OnLine,
    /// A repeating task stays open, so a done one must be reopened first.
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskError {
    /// `updated_at` or `deleted_at` comes before `created_at`.
    TimeBeforeCreation,
    /// A task with no line needs a title that isn't blank.
    BlankTitle,
    /// A title is one line, since a checklist block's text is.
    LineBreakInTitle,
    /// A deleted task never stays joined to its line.
    DeletedButJoined,
}

impl Task {
    /// Rebuilds a stored task, checking every invariant.
    #[expect(clippy::too_many_arguments, reason = "one argument per stored column")]
    pub fn from_stored(
        id: TaskId,
        title: String,
        done_at: Option<Timestamp>,
        due: Option<Day>,
        line: Option<Line>,
        created_at: Timestamp,
        updated_at: Timestamp,
        deleted_at: Option<Timestamp>,
    ) -> Result<Task, TaskError> {
        if updated_at < created_at || deleted_at.is_some_and(|at| at < created_at) {
            return Err(TaskError::TimeBeforeCreation);
        }
        if title.contains('\n') {
            return Err(TaskError::LineBreakInTitle);
        }
        if line.is_none() && title.trim().is_empty() {
            return Err(TaskError::BlankTitle);
        }
        if deleted_at.is_some() && line.is_some_and(|l| l.joined) {
            return Err(TaskError::DeletedButJoined);
        }
        Ok(Task {
            id,
            title,
            done_at,
            due,
            line,
            created_at,
            updated_at,
            deleted_at,
            estimate: None,
            repeat: None,
        })
    }

    /// The stored estimate.
    pub fn with_estimate(mut self, estimate: Option<Estimate>) -> Task {
        self.estimate = estimate;
        self
    }

    /// The stored repeat. One this task can't have ends here, and the task
    /// loads without it.
    pub fn with_repeat(mut self, repeat: Option<Repeat>) -> Task {
        self.repeat = repeat.filter(|_| self.repeat_refused().is_none());
        self
    }

    pub fn id(&self) -> TaskId {
        self.id
    }

    /// May be empty only for a task promoted from an empty line. Show
    /// `display_title` instead.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The title, or "Untitled task" when it is blank.
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            UNTITLED_TASK
        } else {
            &self.title
        }
    }

    pub fn done_at(&self) -> Option<Timestamp> {
        self.done_at
    }

    pub fn is_done(&self) -> bool {
        self.done_at.is_some()
    }

    pub fn due(&self) -> Option<Day> {
        self.due
    }

    pub fn line(&self) -> Option<Line> {
        self.line
    }

    /// The line while the task is joined to it.
    pub fn joined_line(&self) -> Option<Line> {
        self.line.filter(|line| line.joined)
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn deleted_at(&self) -> Option<Timestamp> {
        self.deleted_at
    }

    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none()
    }

    pub fn estimate(&self) -> Option<Estimate> {
        self.estimate
    }

    pub fn repeat(&self) -> Option<Repeat> {
        self.repeat
    }

    /// Why this task can't repeat, or `None` when it can.
    pub fn repeat_refused(&self) -> Option<NoRepeat> {
        if self.line.is_some() {
            Some(NoRepeat::OnLine)
        } else if self.due.is_none() {
            Some(NoRepeat::NoDate)
        } else if self.is_done() {
            Some(NoRepeat::Done)
        } else {
            None
        }
    }

    /// The line this live task owns, joined or not.
    pub(crate) fn owned_line(&self) -> Option<Line> {
        self.line.filter(|_| self.is_live())
    }

    pub(crate) fn typed(title: Title, due: Option<Day>, now: Timestamp) -> Task {
        Task {
            id: TaskId::generate(),
            title: title.as_str().to_owned(),
            done_at: None,
            due,
            line: None,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            estimate: None,
            repeat: None,
        }
    }

    pub(crate) fn promoted(line: Line, text: &str, done: bool, now: Timestamp) -> Task {
        Task {
            id: TaskId::generate(),
            title: text.to_owned(),
            done_at: done.then_some(now),
            due: None,
            line: Some(line),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            estimate: None,
            repeat: None,
        }
    }

    pub(crate) fn set_title(&mut self, title: &str, now: Timestamp) -> bool {
        if self.title == title {
            return false;
        }
        title.clone_into(&mut self.title);
        self.touch(now);
        true
    }

    /// The done-time rule: set when the task goes from open to done, kept
    /// while it stays done, and cleared when it opens again. A repeating
    /// task is never done: its checks are completions.
    pub(crate) fn set_done(&mut self, done: bool, now: Timestamp) -> bool {
        if self.is_done() == done || self.repeat.is_some() {
            return false;
        }
        self.done_at = done.then_some(now);
        self.touch(now);
        true
    }

    /// Clearing the due date ends a repeat, which has nothing to count from.
    pub(crate) fn set_due(&mut self, due: Option<Day>, now: Timestamp) -> bool {
        if self.due == due {
            return false;
        }
        self.due = due;
        if due.is_none() {
            self.repeat = None;
        }
        self.touch(now);
        true
    }

    pub(crate) fn set_estimate(&mut self, estimate: Option<Estimate>, now: Timestamp) -> bool {
        if self.estimate == estimate {
            return false;
        }
        self.estimate = estimate;
        self.touch(now);
        true
    }

    pub(crate) fn set_repeat(&mut self, repeat: Option<Repeat>, now: Timestamp) -> bool {
        if self.repeat == repeat {
            return false;
        }
        self.repeat = repeat;
        self.touch(now);
        true
    }

    pub(crate) fn set_joined(&mut self, joined: bool, now: Timestamp) -> bool {
        match &mut self.line {
            Some(line) if line.joined != joined => {
                line.joined = joined;
                self.touch(now);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn delete(&mut self, now: Timestamp) {
        self.deleted_at = Some(now.max(self.created_at));
        if let Some(line) = &mut self.line {
            line.joined = false;
        }
        self.touch(now);
    }

    pub(crate) fn undelete(&mut self, now: Timestamp) {
        self.deleted_at = None;
        self.touch(now);
    }

    /// Lets go of the line another task owns now. A task with no line needs
    /// a title, so a blank one becomes "Untitled task".
    pub(crate) fn drop_line(&mut self, now: Timestamp) {
        self.line = None;
        if self.title.trim().is_empty() {
            UNTITLED_TASK.clone_into(&mut self.title);
        }
        self.touch(now);
    }

    // As `Space::touch`, a clock moved back can't make a save fail.
    fn touch(&mut self, now: Timestamp) {
        self.updated_at = now.max(self.updated_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn line(joined: bool) -> Option<Line> {
        Some(Line::new(
            SpaceId::from_bytes(&[1; 16]).unwrap(),
            BlockId::from_bytes(&[2; 16]).unwrap(),
            joined,
        ))
    }

    fn stored(title: &str, line: Option<Line>, updated: i64, deleted: Option<i64>) -> TaskError {
        Task::from_stored(
            TaskId::from_bytes(&[3; 16]).unwrap(),
            title.into(),
            None,
            None,
            line,
            t(10),
            t(updated),
            deleted.map(t),
        )
        .map(|task| panic!("{task:?} loaded"))
        .unwrap_err()
    }

    #[test]
    fn from_stored_checks_every_invariant() {
        assert_eq!(stored("a", None, 9, None), TaskError::TimeBeforeCreation);
        assert_eq!(
            stored("a", None, 10, Some(9)),
            TaskError::TimeBeforeCreation
        );
        assert_eq!(stored(" \t", None, 10, None), TaskError::BlankTitle);
        assert_eq!(
            stored("a\nb", line(false), 10, None),
            TaskError::LineBreakInTitle
        );
        assert_eq!(
            stored("a", line(true), 10, Some(11)),
            TaskError::DeletedButJoined
        );
        let empty_on_its_line = Task::from_stored(
            TaskId::from_bytes(&[3; 16]).unwrap(),
            String::new(),
            Some(t(12)),
            Some(Day::from_days(5)),
            line(false),
            t(10),
            t(12),
            Some(t(12)),
        )
        .unwrap();
        assert_eq!(
            (
                empty_on_its_line.display_title(),
                empty_on_its_line.is_done(),
                empty_on_its_line.is_live(),
                empty_on_its_line.joined_line()
            ),
            (UNTITLED_TASK, true, false, None),
            "an empty title on a line loads and shows as Untitled task"
        );
    }

    #[test]
    fn done_time_is_set_once_and_cleared_on_reopening() {
        let mut task = Task::typed(Title::parse("Write").unwrap(), None, t(100));
        assert!(task.set_done(true, t(200)), "open to done");
        assert!(!task.set_done(true, t(300)), "done again changes nothing");
        assert_eq!(task.done_at(), Some(t(200)), "the first time is kept");
        assert!(task.set_done(false, t(400)), "done to open");
        assert_eq!(
            (task.done_at(), task.updated_at()),
            (None, t(400)),
            "cleared and touched"
        );
    }

    #[test]
    fn dropping_a_line_gives_a_blank_title_a_name() {
        let mut task = Task::promoted(line(true).unwrap(), "", false, t(100));
        task.delete(t(50));
        assert_eq!(
            (task.deleted_at(), task.line().map(|l| l.joined())),
            (Some(t(100)), Some(false)),
            "deleted no earlier than created, and unjoined"
        );
        task.undelete(t(200));
        task.drop_line(t(200));
        assert_eq!(
            (task.title(), task.line(), task.is_live()),
            (UNTITLED_TASK, None, true),
            "a task with no line keeps a title"
        );
    }
}
