use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use super::{Change, Library, NeedsDocument, Persist};
use crate::day::Day;
use crate::document::{Block, BlockKind, Document, Point, Selected, Selection};
use crate::edit::{Edit, InsertBy};
use crate::id::{BlockId, SpaceId, TaskId};
use crate::link::{Link, LinkFrom};
use crate::marks::MarkSet;
use crate::space::Title;
use crate::task::{Line, Reminder, Task};
use crate::time::Timestamp;
use crate::ui::TasksView;

/// Every task, and the live owner of each line.
#[derive(Clone)]
pub(super) struct Tasks {
    all: BTreeMap<TaskId, Task>,
    /// The one live task whose `Line` names each block, joined or not.
    lines: HashMap<BlockId, TaskId>,
}

impl Tasks {
    pub(super) fn new(tasks: Vec<Task>) -> Tasks {
        let mut all = Tasks {
            all: BTreeMap::new(),
            lines: HashMap::new(),
        };
        for task in tasks {
            all.insert(task);
        }
        all
    }

    pub(super) fn get(&self, id: TaskId) -> Option<&Task> {
        self.all.get(&id)
    }

    pub(super) fn owner(&self, block: BlockId) -> Option<TaskId> {
        self.lines.get(&block).copied()
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &Task> + '_ {
        self.all.values()
    }

    pub(super) fn insert(&mut self, task: Task) {
        if let Some(line) = task.owned_line() {
            self.lines.insert(line.block(), task.id());
        }
        self.all.insert(task.id(), task);
    }

    /// Changes one task through `change`, which reports whether it changed
    /// anything, and keeps the line index in step.
    pub(super) fn update(
        &mut self,
        id: TaskId,
        batch: &mut Vec<Change>,
        change: impl FnOnce(&mut Task) -> bool,
    ) {
        let Some(task) = self.all.get_mut(&id) else {
            return;
        };
        if let Some(line) = task.owned_line() {
            self.lines.remove(&line.block());
        }
        let changed = change(task);
        if let Some(line) = task.owned_line() {
            self.lines.insert(line.block(), id);
        }
        if changed {
            batch.push(Change::Task(task.clone()));
        }
    }

    /// The mirror: brings the live task that owns `block`, if any, in line
    /// with the block in `document`.
    pub(super) fn mirror(
        &mut self,
        document: &Document,
        block: BlockId,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) {
        if let Some(id) = self.owner(block) {
            self.update(id, batch, |task| follow(task, document, now));
        }
    }

    /// The check a document gets when it attaches: every line of its Space
    /// follows its block.
    pub(super) fn check(&mut self, document: &Document, now: Timestamp, batch: &mut Vec<Change>) {
        let owners: Vec<TaskId> = self
            .all
            .values()
            .filter(|task| {
                task.owned_line()
                    .is_some_and(|l| l.space() == document.space())
            })
            .map(Task::id)
            .collect();
        for id in owners {
            self.update(id, batch, |task| follow(task, document, now));
        }
    }
}

/// The mirror's rule for one task that owns its line. It is joined while
/// its block exists and is a checklist line, and then the block's text and
/// done flag win. Otherwise it keeps its last title and done state.
fn follow(task: &mut Task, document: &Document, now: Timestamp) -> bool {
    let Some(line) = task.owned_line() else {
        return false;
    };
    let checklist = document
        .block(line.block())
        .filter(|_| document.space() == line.space())
        .and_then(|block| match block.kind() {
            BlockKind::Check { done } => Some((block.text(), done)),
            _ => None,
        });
    match checklist {
        Some((text, done)) => {
            let joined = task.set_joined(true, now);
            let titled = task.set_title(text, now);
            let marked = task.set_done(done, now);
            joined | titled | marked
        }
        None => task.set_joined(false, now),
    }
}

/// The whole of `block`, and the caret at its end.
fn whole(block: &Block) -> (Point, Point) {
    let start = Point {
        block: block.id(),
        offset: 0,
    };
    let end = Point {
        block: block.id(),
        offset: block.text().len() as u32,
    };
    (start, end)
}

fn by_creation<'a>(tasks: impl Iterator<Item = &'a Task>) -> Vec<&'a Task> {
    let mut tasks: Vec<&Task> = tasks.collect();
    tasks.sort_by_key(|task| (task.created_at(), task.id()));
    tasks
}

impl<P: Persist> Library<P> {
    /// Adds a task typed on the Tasks page, cleaned like a Space title.
    /// `None`, and nothing saved, for blank text.
    pub fn add_task(&mut self, text: &str, due: Option<Day>, now: Timestamp) -> Option<TaskId> {
        let task = Task::typed(Title::parse(text)?, due, now);
        let id = task.id();
        self.tasks.insert(task.clone());
        self.commit(vec![Change::Task(task)]);
        Some(id)
    }

    /// Renames a live task. Blank text is refused. A joined task's title is
    /// its line's text, so renaming it replaces the line's text through
    /// `Library::edit`, which needs the line's document.
    pub fn rename_task(
        &mut self,
        id: TaskId,
        text: &str,
        now: Timestamp,
    ) -> Result<(), NeedsDocument> {
        let Some(title) = Title::parse(text) else {
            return Ok(());
        };
        let Some(task) = self.tasks.get(id).filter(|t| t.is_live()) else {
            return Ok(());
        };
        match task.joined_line() {
            Some(line) => self.edit_line(line, now, |document, block| {
                let (start, end) = whole(block);
                Some((
                    Selected::Text(Selection {
                        anchor: start,
                        head: end,
                    }),
                    Edit::Insert {
                        range: document.range(start, end)?,
                        text: title.as_str().to_owned(),
                        marks: MarkSet::EMPTY,
                        by: InsertBy::Paste,
                    },
                ))
            }),
            None => {
                let mut batch = vec![];
                self.tasks
                    .update(id, &mut batch, |task| task.set_title(title.as_str(), now));
                self.commit(batch);
                Ok(())
            }
        }
    }

    /// Checks or unchecks a live task. A joined task's done state is its
    /// line's, so this toggles the line through `Library::edit`, which
    /// records a step in that Space's undo history and needs its document.
    pub fn set_task_done(
        &mut self,
        id: TaskId,
        done: bool,
        now: Timestamp,
    ) -> Result<(), NeedsDocument> {
        let Some(task) = self.tasks.get(id).filter(|t| t.is_live()) else {
            return Ok(());
        };
        match task.joined_line() {
            Some(line) => self.edit_line(line, now, |_, block| {
                let (_, end) = whole(block);
                (block.kind() != BlockKind::Check { done }).then(|| {
                    (
                        Selected::Text(Selection::caret(end)),
                        Edit::ToggleDone { block: block.id() },
                    )
                })
            }),
            None => {
                let mut batch = vec![];
                self.tasks
                    .update(id, &mut batch, |task| task.set_done(done, now));
                if !batch.is_empty() {
                    self.place_checked_card(id, done, now, &mut batch);
                }
                self.commit(batch);
                Ok(())
            }
        }
    }

    /// Gives a live task a due day, or clears it.
    pub fn set_due(&mut self, id: TaskId, due: Option<Day>, now: Timestamp) {
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            task.is_live() && task.set_due(due, now)
        });
        self.commit(batch);
    }

    /// Sets or clears a live task's optional reminder. Setting a new reminder
    /// clears any previous fired marker so the new reminder will fire.
    pub fn set_reminder(&mut self, id: TaskId, reminder: Option<Reminder>, now: Timestamp) {
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            task.is_live() && task.set_reminder(reminder, now)
        });
        self.commit(batch);
    }

    /// Records that a live task's reminder for `target` has fired at `at`, so
    /// a sleep wake or restart never double-fires it. Returns true if it newly
    /// fired.
    pub fn mark_reminded(
        &mut self,
        id: TaskId,
        target: Timestamp,
        at: Timestamp,
        now: Timestamp,
    ) -> bool {
        let mut batch = vec![];
        let mut fired = false;
        self.tasks.update(id, &mut batch, |task| {
            if task.is_live() && task.mark_reminded(target, at, now) {
                fired = true;
                true
            } else {
                false
            }
        });
        self.commit(batch);
        fired
    }

    /// Moves a live task out of every view. A joined task stops tracking
    /// its line, which stays in its Space as a plain checklist line.
    pub fn delete_task(&mut self, id: TaskId, now: Timestamp) {
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            if !task.is_live() {
                return false;
            }
            task.delete(now);
            true
        });
        self.commit(batch);
    }

    /// Brings a deleted task back. A task whose line no other live task
    /// owns rejoins it by the mirror's rule, which needs the line's
    /// document. When another task owns the line by now, this one drops its
    /// line and keeps its title and links.
    pub fn restore_task(&mut self, id: TaskId, now: Timestamp) -> Result<(), NeedsDocument> {
        let Some(task) = self.tasks.get(id).filter(|t| !t.is_live()) else {
            return Ok(());
        };
        let line = task.line();
        let mut batch = vec![];
        match line {
            Some(line) if self.tasks.owner(line.block()).is_some() => {
                self.tasks.update(id, &mut batch, |task| {
                    task.undelete(now);
                    task.drop_line(now);
                    true
                });
            }
            Some(line) if self.spaces.contains_key(&line.space()) => {
                let Some(loaded) = self.documents.get(&line.space()) else {
                    return Err(NeedsDocument(line.space()));
                };
                self.tasks.update(id, &mut batch, |task| {
                    task.undelete(now);
                    follow(task, &loaded.document, now);
                    true
                });
            }
            _ => {
                self.tasks.update(id, &mut batch, |task| {
                    task.undelete(now);
                    true
                });
                self.place_restored_card(id, now, &mut batch);
            }
        }
        self.commit(batch);
        Ok(())
    }
    /// Makes a checklist line of an active Space's document a tracked task,
    /// with its text and done state and a link to the Space. The block
    /// doesn't change, so this is no step in the Space's undo history.
    /// Returns the line's task, which is the existing one when the line is
    /// already tracked. `None` for anything but a checklist line.
    pub fn promote_line(
        &mut self,
        space: SpaceId,
        block: BlockId,
        now: Timestamp,
    ) -> Option<TaskId> {
        if !self.is_editable(space) {
            return None;
        }
        let block = self.documents.get(&space)?.document.block(block)?;
        let BlockKind::Check { done } = block.kind() else {
            return None;
        };
        if let Some(owner) = self.tasks.owner(block.id()) {
            return Some(owner);
        }
        let task = Task::promoted(Line::new(space, block.id(), true), block.text(), done, now);
        let id = task.id();
        let link = Link::new(LinkFrom::Task(id), space);
        self.tasks.insert(task.clone());
        self.links.insert(link);
        self.commit(vec![Change::Task(task), Change::Link(link)]);
        Some(id)
    }

    /// Points a live task at a Space. Linking a pair again does nothing.
    pub fn link_task(&mut self, task: TaskId, space: SpaceId) {
        let from = LinkFrom::Task(task);
        if self.tasks.get(task).is_some_and(Task::is_live)
            && self.spaces.contains_key(&space)
            && self.links.find(from, space).is_none()
        {
            let link = Link::new(from, space);
            self.links.insert(link);
            self.commit(vec![Change::Link(link)]);
        }
    }

    /// Removes the link. It isn't undoable, and relinking is one pick away.
    pub fn unlink_task(&mut self, task: TaskId, space: SpaceId) {
        if let Some(id) = self.links.find(LinkFrom::Task(task), space) {
            self.links.remove(id);
            self.commit(vec![Change::LinkRemoved { id }]);
        }
    }

    /// Remembers which list the Tasks page shows.
    pub fn set_tasks_view(&mut self, view: TasksView) {
        let mut batch = vec![];
        self.set_ui(self.ui.with_tasks_view(view), &mut batch);
        self.commit(batch);
    }

    pub fn task(&self, id: TaskId) -> Option<&Task> {
        self.tasks.get(id)
    }

    /// The live task tracking `block`, joined or not, for the line mark.
    pub fn line_task(&self, block: BlockId) -> Option<TaskId> {
        self.tasks.owner(block)
    }

    /// Every live open task, the board's cards too, for reminders.
    fn open_tasks(&self) -> impl Iterator<Item = &Task> + '_ {
        self.tasks
            .all()
            .filter(|task| task.is_live() && !task.is_done())
    }

    /// The live open tasks of the list, which never shows the board's cards.
    fn open_list_tasks(&self) -> impl Iterator<Item = &Task> + '_ {
        self.open_tasks().filter(|task| task.card().is_none())
    }

    /// Open tasks due `today` or earlier, oldest first.
    pub fn tasks_today(&self, today: Day) -> Vec<&Task> {
        by_creation(
            self.open_list_tasks()
                .filter(|task| task.due().is_some_and(|due| due <= today)),
        )
    }

    /// Open tasks due after `today`, by day, and oldest first in a day.
    pub fn tasks_upcoming(&self, today: Day) -> Vec<&Task> {
        let mut tasks = by_creation(
            self.open_list_tasks()
                .filter(|task| task.due().is_some_and(|due| due > today)),
        );
        tasks.sort_by_key(|task| task.due());
        tasks
    }

    /// Every open task, oldest first, so a typed task lands at the end.
    pub fn tasks_open(&self) -> Vec<&Task> {
        by_creation(self.open_list_tasks())
    }

    /// Live done tasks, the most recently done first.
    pub fn tasks_done(&self) -> Vec<&Task> {
        let mut tasks: Vec<&Task> = self
            .tasks
            .all()
            .filter(|task| task.is_live() && task.is_done() && task.card().is_none())
            .collect();
        tasks.sort_by_key(|task| Reverse((task.done_at(), task.created_at(), task.id())));
        tasks
    }

    /// Live, open tasks whose pending reminder is due at or before `now`,
    /// ordered by reminder time then creation.
    pub fn due_reminders(
        &self,
        now: Timestamp,
        local_to_ts: impl Fn(Day, u16, u16) -> Timestamp,
    ) -> Vec<(&Task, Timestamp)> {
        let mut due: Vec<(&Task, Timestamp)> = self
            .open_tasks()
            .filter_map(|task| {
                let at = task.pending_reminder(&local_to_ts)?;
                (at <= now).then_some((task, at))
            })
            .collect();
        due.sort_by_key(|(task, at)| (*at, task.created_at(), task.id()));
        due
    }

    /// The earliest pending reminder across all live, open tasks.
    pub fn next_reminder_at(
        &self,
        local_to_ts: impl Fn(Day, u16, u16) -> Timestamp,
    ) -> Option<Timestamp> {
        self.open_tasks()
            .filter_map(|task| task.pending_reminder(&local_to_ts))
            .min()
    }

    /// Live, open tasks with pending reminders strictly after `now`, ordered
    /// by reminder time, for syncing scheduled OS toasts.
    pub fn upcoming_reminders(
        &self,
        now: Timestamp,
        local_to_ts: impl Fn(Day, u16, u16) -> Timestamp,
    ) -> Vec<(&Task, Timestamp)> {
        let mut upcoming: Vec<(&Task, Timestamp)> = self
            .open_tasks()
            .filter_map(|task| {
                let at = task.pending_reminder(&local_to_ts)?;
                (at > now).then_some((task, at))
            })
            .collect();
        upcoming.sort_by_key(|(task, at)| (*at, task.id()));
        upcoming
    }

    /// Open tasks whose title contains `query`, ignoring case, oldest
    /// first, the board's cards too. An empty query matches every open task.
    pub fn pick_tasks(&self, query: &str) -> Vec<&Task> {
        let query = query.trim().to_lowercase();
        by_creation(
            self.open_tasks()
                .filter(|task| task.display_title().to_lowercase().contains(&query)),
        )
    }

    /// The Spaces a task points at, oldest link first.
    pub fn task_spaces(&self, task: TaskId) -> Vec<SpaceId> {
        self.links
            .of(LinkFrom::Task(task))
            .into_iter()
            .map(Link::space)
            .collect()
    }

    /// The live tasks that point at a Space, oldest first.
    pub fn tasks_linking(&self, space: SpaceId) -> Vec<&Task> {
        by_creation(self.links.to(space).filter_map(|link| match link.from() {
            LinkFrom::Task(id) => self.tasks.get(id).filter(|task| task.is_live()),
            LinkFrom::Session(_) => None,
        }))
    }

    /// Edits a joined task's line, as checking it in the Space would. A
    /// trashed Space can't be edited, so nothing changes there. In a note
    /// Connect copies into AI apps, the text it brings is plain, as the
    /// user's typing there is.
    fn edit_line(
        &mut self,
        line: Line,
        now: Timestamp,
        make: impl FnOnce(&Document, &Block) -> Option<(Selected, Edit)>,
    ) -> Result<(), NeedsDocument> {
        if !self.is_active(line.space()) {
            return Ok(());
        }
        let Some(loaded) = self.documents.get(&line.space()) else {
            return Err(NeedsDocument(line.space()));
        };
        let document = &loaded.document;
        if let Some((at, edit)) = document
            .block(line.block())
            .and_then(|block| make(document, block))
        {
            let edit = match self.plain_notes.contains(&line.space()) {
                true => edit.into_plain(),
                false => edit,
            };
            self.edit_shown_or_not(line.space(), at, edit, now);
        }
        Ok(())
    }
}
