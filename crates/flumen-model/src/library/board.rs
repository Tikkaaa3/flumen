//! The board's verbs and queries: columns you add, rename, move, and
//! delete, and cards you add and move between them.

use super::{Change, Library, Persist};
use crate::board::{Card, Column, DeletedColumn, Label, STARTING_COLUMNS, STEPS_MAX, Step};
use crate::day::Day;
use crate::id::{ColumnId, LabelId, TaskId};
use crate::order::OrderKey;
use crate::repeat::Completion;
use crate::space::Title;
use crate::tag::TagColor;
use crate::task::Task;
use crate::time::Timestamp;

/// The key that puts an item at `index` among `keys`, which are in order.
fn key_at(keys: &[&OrderKey], index: usize) -> OrderKey {
    let index = index.min(keys.len());
    let lo = index.checked_sub(1).map(|k| keys[k]);
    let hi = keys.get(index).copied();
    match (lo, hi) {
        // Keys a file wrote out of order can't take a key between them.
        (Some(lo), Some(hi)) if lo >= hi => OrderKey::between(Some(lo), None),
        _ => OrderKey::between(lo, hi),
    }
}

impl<P: Persist> Library<P> {
    /// The board's live columns, left to right.
    pub fn board_columns(&self) -> Vec<&Column> {
        let mut columns: Vec<&Column> = self.columns.values().filter(|c| c.is_live()).collect();
        columns.sort_by(|a, b| (a.ord(), a.id()).cmp(&(b.ord(), b.id())));
        columns
    }

    pub fn column(&self, id: ColumnId) -> Option<&Column> {
        self.columns.get(&id)
    }

    /// The live column that counts as done, if the board has one.
    pub fn done_column(&self) -> Option<&Column> {
        self.board_columns().into_iter().find(|c| c.is_done())
    }

    /// The live cards of a column, top to bottom.
    pub fn column_cards(&self, column: ColumnId) -> Vec<&Task> {
        let mut cards: Vec<&Task> = self
            .tasks
            .all()
            .filter(|task| task.is_live() && task.card().is_some_and(|c| c.column() == column))
            .collect();
        cards.sort_by(|a, b| {
            let key = |task: &&Task| (task.card().map(Card::ord).cloned(), task.id());
            key(a).cmp(&key(b))
        });
        cards
    }

    /// Shows the board or the list on the Tasks page. The first time the
    /// board shows, it gets its starting columns.
    pub fn set_tasks_board(&mut self, on: bool, now: Timestamp) {
        self.set_tasks_board_with(on, STARTING_COLUMNS.map(|(name, _)| name), now);
    }

    /// `set_tasks_board` with what the starting columns are called, in the
    /// person's language.
    pub fn set_tasks_board_with(&mut self, on: bool, names: [&str; 3], now: Timestamp) {
        let mut batch = vec![];
        if on && self.board_columns().is_empty() {
            let mut last: Option<OrderKey> = None;
            for ((title, done), name) in STARTING_COLUMNS.into_iter().zip(names) {
                let ord = OrderKey::between(last.as_ref(), None);
                let column = Column::new(
                    &Title::parse(name).unwrap_or_else(|| Title::parse(title).expect("a name")),
                    ord.clone(),
                    done,
                    now,
                );
                last = Some(ord);
                batch.push(Change::Column(column.clone()));
                self.columns.insert(column.id(), column);
            }
        }
        self.set_ui(self.ui.with_tasks_board(on), &mut batch);
        self.commit(batch);
    }

    /// Adds a card typed into a column, at its bottom. A card added to the
    /// done column is checked. `None`, and nothing saved, for blank text or
    /// a column that isn't on the board.
    pub fn add_card(&mut self, column: ColumnId, text: &str, now: Timestamp) -> Option<TaskId> {
        let done = self.columns.get(&column).filter(|c| c.is_live())?.is_done();
        let title = Title::parse(text)?;
        let ord = self.card_key(column, usize::MAX, None);
        let mut task = Task::typed(title, None, now);
        task.set_card(Some(Card::new(column, ord)), now);
        if done {
            task.set_done(true, now);
        }
        let id = task.id();
        self.tasks.insert(task.clone());
        self.commit(vec![Change::Task(task)]);
        Some(id)
    }

    /// Moves a card to `index` in `column`, counted without the card itself.
    /// Into the done column a card is checked, and out of it unchecked. A
    /// repeating card moved into the done column records a check, takes its
    /// next date, and goes back to the top of the first open column; that
    /// check comes back so the caller can offer to take it back.
    pub fn move_card(
        &mut self,
        id: TaskId,
        column: ColumnId,
        index: usize,
        today: Day,
        now: Timestamp,
    ) -> Option<Completion> {
        let task = self
            .tasks
            .get(id)
            .filter(|t| t.is_live() && t.card().is_some())?;
        let into = self.columns.get(&column).filter(|c| c.is_live())?;
        if into.is_done() && !task.is_done() && task.repeat().is_some() && task.due().is_some() {
            let completion = self.complete_repeat(id, today, now)?;
            if let Some(open) = self.first_open_column() {
                let ord = self.card_key(open, 0, Some(id));
                let mut batch = vec![];
                self.tasks.update(id, &mut batch, |task| {
                    task.set_card(Some(Card::new(open, ord)), now)
                });
                self.commit(batch);
            }
            return Some(completion);
        }
        let done = into.is_done();
        let ord = self.card_key(column, index, Some(id));
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, |task| {
            let placed = task.set_card(Some(Card::new(column, ord)), now);
            let marked = match (done, task.is_done()) {
                (true, false) => task.set_done(true, now),
                (false, true) => task.set_done(false, now),
                _ => false,
            };
            placed | marked
        });
        self.commit(batch);
        None
    }

    /// Adds a column at the right end of the board. `None` for a blank name.
    pub fn add_column(&mut self, text: &str, now: Timestamp) -> Option<ColumnId> {
        let title = Title::parse(text)?;
        let columns = self.board_columns();
        let keys: Vec<&OrderKey> = columns.iter().map(|c| c.ord()).collect();
        let ord = key_at(&keys, keys.len());
        let column = Column::new(&title, ord, false, now);
        let id = column.id();
        self.columns.insert(id, column.clone());
        self.commit(vec![Change::Column(column)]);
        Some(id)
    }

    /// Renames a live column. A blank name is refused.
    pub fn rename_column(&mut self, id: ColumnId, text: &str, now: Timestamp) {
        let Some(title) = Title::parse(text) else {
            return;
        };
        let mut batch = vec![];
        if let Some(column) = self.columns.get_mut(&id).filter(|c| c.is_live())
            && column.set_title(&title, now)
        {
            batch.push(Change::Column(column.clone()));
        }
        self.commit(batch);
    }

    /// Moves a live column to `index` among the others, counted without it.
    pub fn move_column(&mut self, id: ColumnId, index: usize, now: Timestamp) {
        if !self.columns.get(&id).is_some_and(Column::is_live) {
            return;
        }
        let others: Vec<&Column> = self
            .board_columns()
            .into_iter()
            .filter(|c| c.id() != id)
            .collect();
        let keys: Vec<&OrderKey> = others.iter().map(|c| c.ord()).collect();
        let ord = key_at(&keys, index);
        let mut batch = vec![];
        if let Some(column) = self.columns.get_mut(&id)
            && column.set_ord(ord, now)
        {
            batch.push(Change::Column(column.clone()));
        }
        self.commit(batch);
    }

    /// Makes a live column the one that counts as done, or stops it
    /// counting. One column counts at most, so making one done stops the
    /// last. The cards follow: those in the new done column are checked,
    /// and those in a column that stops counting are unchecked. A repeating
    /// card keeps its state, since checking it means its next date.
    pub fn set_done_column(&mut self, id: ColumnId, done: bool, now: Timestamp) {
        if !self.columns.get(&id).is_some_and(Column::is_live) {
            return;
        }
        let mut batch = vec![];
        let ids: Vec<ColumnId> = self.columns.keys().copied().collect();
        let mut changed: Vec<(ColumnId, bool)> = vec![];
        for each in ids {
            let want = done && each == id;
            let column = self.columns.get_mut(&each).expect("listed");
            if column.is_live() && column.set_done(want, now) {
                batch.push(Change::Column(column.clone()));
                changed.push((each, want));
            }
        }
        for (column, want) in changed {
            let cards: Vec<TaskId> = self.column_cards(column).iter().map(|t| t.id()).collect();
            for card in cards {
                self.tasks.update(card, &mut batch, |task| {
                    task.repeat().is_none() && task.is_done() != want && task.set_done(want, now)
                });
            }
        }
        self.commit(batch);
    }

    /// Takes a column off the board. Its cards go to the bottom of `to`,
    /// checked or not as that column says, or to the Trash when `to` is
    /// `None`. The board keeps at least one column, so the last one stays.
    /// Returns what the status line needs to put it all back.
    pub fn delete_column(
        &mut self,
        id: ColumnId,
        to: Option<ColumnId>,
        now: Timestamp,
    ) -> Option<DeletedColumn> {
        let live = self.board_columns();
        if live.len() <= 1 || !live.iter().any(|c| c.id() == id) {
            return None;
        }
        let to = to.filter(|to| *to != id && live.iter().any(|c| c.id() == *to));
        let into_done = to
            .and_then(|to| self.columns.get(&to))
            .is_some_and(Column::is_done);
        let cards: Vec<(TaskId, Card, Option<Timestamp>)> = self
            .column_cards(id)
            .iter()
            .filter_map(|task| Some((task.id(), task.card()?.clone(), task.done_at())))
            .collect();
        let mut batch = vec![];
        let column = self.columns.get_mut(&id).expect("live");
        let title = column.title().to_owned();
        column.delete(now);
        batch.push(Change::Column(column.clone()));
        for (card, _, _) in &cards {
            match to {
                Some(to) => {
                    let ord = self.card_key(to, usize::MAX, Some(*card));
                    self.tasks.update(*card, &mut batch, |task| {
                        let placed = task.set_card(Some(Card::new(to, ord)), now);
                        let marked = task.repeat().is_none()
                            && task.is_done() != into_done
                            && task.set_done(into_done, now);
                        placed | marked
                    });
                }
                None => self.tasks.update(*card, &mut batch, |task| {
                    task.delete(now);
                    true
                }),
            }
        }
        self.commit(batch);
        Some(DeletedColumn {
            column: id,
            title,
            cards,
            trashed: to.is_none(),
        })
    }

    /// Puts a deleted column back with each of its cards where it was.
    pub fn undo_delete_column(&mut self, deleted: &DeletedColumn, now: Timestamp) {
        let mut batch = vec![];
        let Some(column) = self
            .columns
            .get_mut(&deleted.column)
            .filter(|c| !c.is_live())
        else {
            return;
        };
        column.undelete(now);
        // A column that counted as done while it was away counts again only
        // when no other one took over.
        let other_done = self
            .columns
            .values()
            .any(|c| c.is_live() && c.is_done() && c.id() != deleted.column);
        let column = self.columns.get_mut(&deleted.column).expect("found above");
        if other_done {
            column.set_done(false, now);
        }
        batch.push(Change::Column(column.clone()));
        for (id, card, done_at) in &deleted.cards {
            self.tasks.update(*id, &mut batch, |task| {
                if !task.is_live() {
                    task.undelete(now);
                }
                task.set_card(Some(card.clone()), now);
                if task.is_done() != done_at.is_some() {
                    task.set_done(done_at.is_some(), now);
                }
                true
            });
        }
        self.commit(batch);
    }

    /// The board's live labels, in the order they were made.
    pub fn board_labels(&self) -> Vec<&Label> {
        let mut labels: Vec<&Label> = self.labels.values().filter(|l| l.is_live()).collect();
        labels.sort_by(|a, b| (a.ord(), a.id()).cmp(&(b.ord(), b.id())));
        labels
    }

    pub fn label(&self, id: LabelId) -> Option<&Label> {
        self.labels.get(&id)
    }

    /// A card's live labels, in the order they were put on.
    pub fn card_labels(&self, id: TaskId) -> Vec<&Label> {
        let Some(task) = self.tasks.get(id) else {
            return vec![];
        };
        task.labels()
            .iter()
            .filter_map(|l| self.labels.get(l).filter(|l| l.is_live()))
            .collect()
    }

    /// Makes a label at the end of the board's labels. Without a colour it
    /// takes the palette's next one. `None` for a blank name.
    pub fn add_label(
        &mut self,
        text: &str,
        color: Option<TagColor>,
        now: Timestamp,
    ) -> Option<LabelId> {
        let title = Title::parse(text)?;
        let labels = self.board_labels();
        let color = color.unwrap_or(TagColor::ALL[labels.len() % TagColor::ALL.len()]);
        let keys: Vec<&OrderKey> = labels.iter().map(|l| l.ord()).collect();
        let ord = key_at(&keys, keys.len());
        let label = Label::new(&title, color, ord, now);
        let id = label.id();
        self.labels.insert(id, label.clone());
        self.commit(vec![Change::Label(label)]);
        Some(id)
    }

    /// Renames a live label. A blank name is refused.
    pub fn rename_label(&mut self, id: LabelId, text: &str, now: Timestamp) {
        let Some(title) = Title::parse(text) else {
            return;
        };
        let mut batch = vec![];
        if let Some(label) = self.labels.get_mut(&id).filter(|l| l.is_live())
            && label.set_title(&title, now)
        {
            batch.push(Change::Label(label.clone()));
        }
        self.commit(batch);
    }

    pub fn set_label_color(&mut self, id: LabelId, color: TagColor, now: Timestamp) {
        let mut batch = vec![];
        if let Some(label) = self.labels.get_mut(&id).filter(|l| l.is_live())
            && label.set_color(color, now)
        {
            batch.push(Change::Label(label.clone()));
        }
        self.commit(batch);
    }

    /// Deletes a label and takes it off every card.
    pub fn delete_label(&mut self, id: LabelId, now: Timestamp) {
        let mut batch = vec![];
        let Some(label) = self.labels.get_mut(&id).filter(|l| l.is_live()) else {
            return;
        };
        label.delete(now);
        batch.push(Change::Label(label.clone()));
        let cards: Vec<TaskId> = self
            .tasks
            .all()
            .filter(|task| task.labels().contains(&id))
            .map(Task::id)
            .collect();
        for card in cards {
            self.tasks.update(card, &mut batch, |task| {
                let kept = task.labels().iter().copied().filter(|l| *l != id).collect();
                task.set_labels(kept, now)
            });
        }
        self.commit(batch);
    }

    /// Puts a live label on a card, or takes it off when it is on.
    pub fn toggle_card_label(&mut self, id: TaskId, label: LabelId, now: Timestamp) {
        if !self.labels.get(&label).is_some_and(Label::is_live) {
            return;
        }
        self.edit_card(id, |task| {
            let mut labels = task.labels().to_vec();
            match labels.iter().position(|l| *l == label) {
                Some(at) => {
                    labels.remove(at);
                }
                None => labels.push(label),
            }
            task.set_labels(labels, now)
        });
    }

    /// Sets what a card says it is about. Blank text clears it.
    pub fn set_card_description(&mut self, id: TaskId, text: &str, now: Timestamp) {
        self.edit_card(id, |task| task.set_description(text, now));
    }

    /// The colour down a card's left edge, or none.
    pub fn set_card_cover(&mut self, id: TaskId, cover: Option<TagColor>, now: Timestamp) {
        self.edit_card(id, |task| task.set_cover(cover, now));
    }

    /// Adds a step to the end of a card's checklist. False, and nothing
    /// saved, for blank text or a full checklist.
    pub fn add_card_step(&mut self, id: TaskId, text: &str, now: Timestamp) -> bool {
        let Some(step) = Step::new(text, false) else {
            return false;
        };
        let mut added = false;
        self.edit_card(id, |task| {
            if task.steps().len() >= STEPS_MAX {
                return false;
            }
            let mut steps = task.steps().to_vec();
            steps.push(step);
            added = task.set_steps(steps, now);
            added
        });
        added
    }

    /// Checks or unchecks the step at `index` of a card's checklist.
    pub fn set_card_step_done(&mut self, id: TaskId, index: usize, done: bool, now: Timestamp) {
        self.edit_card(id, |task| {
            let mut steps = task.steps().to_vec();
            let Some(step) = steps.get_mut(index) else {
                return false;
            };
            step.set_done(done);
            task.set_steps(steps, now)
        });
    }

    /// Rewords the step at `index`. Blank text removes it.
    pub fn rename_card_step(&mut self, id: TaskId, index: usize, text: &str, now: Timestamp) {
        self.edit_card(id, |task| {
            let mut steps = task.steps().to_vec();
            let Some(done) = steps.get(index).map(Step::is_done) else {
                return false;
            };
            match Step::new(text, done) {
                Some(step) => steps[index] = step,
                None => {
                    steps.remove(index);
                }
            }
            task.set_steps(steps, now)
        });
    }

    /// Takes the step at `index` off a card's checklist.
    pub fn remove_card_step(&mut self, id: TaskId, index: usize, now: Timestamp) {
        self.edit_card(id, |task| {
            let mut steps = task.steps().to_vec();
            if index >= steps.len() {
                return false;
            }
            steps.remove(index);
            task.set_steps(steps, now)
        });
    }

    /// Moves the step at `from` to `to` in a card's checklist.
    pub fn move_card_step(&mut self, id: TaskId, from: usize, to: usize, now: Timestamp) {
        self.edit_card(id, |task| {
            let mut steps = task.steps().to_vec();
            if from >= steps.len() || to >= steps.len() {
                return false;
            }
            let step = steps.remove(from);
            steps.insert(to, step);
            task.set_steps(steps, now)
        });
    }

    /// Deletes every card of the done column, which the caller can bring
    /// back with `restore_cards`. Returns the cards it deleted.
    pub fn clear_done_cards(&mut self, now: Timestamp) -> Vec<TaskId> {
        let Some(done) = self.done_column().map(Column::id) else {
            return vec![];
        };
        let cards: Vec<TaskId> = self.column_cards(done).iter().map(|t| t.id()).collect();
        let mut batch = vec![];
        for card in &cards {
            self.tasks.update(*card, &mut batch, |task| {
                task.delete(now);
                true
            });
        }
        self.commit(batch);
        cards
    }

    /// Brings deleted cards back, each to its column when it is still on
    /// the board.
    pub fn restore_cards(&mut self, ids: &[TaskId], now: Timestamp) {
        let mut batch = vec![];
        for id in ids {
            if !self
                .tasks
                .get(*id)
                .is_some_and(|t| !t.is_live() && t.card().is_some())
            {
                continue;
            }
            self.tasks.update(*id, &mut batch, |task| {
                task.undelete(now);
                true
            });
            self.place_restored_card(*id, now, &mut batch);
        }
        self.commit(batch);
    }

    /// Changes a live card, saving it when `change` says it changed.
    fn edit_card(&mut self, id: TaskId, change: impl FnOnce(&mut Task) -> bool) {
        if !self
            .tasks
            .get(id)
            .is_some_and(|t| t.is_live() && t.card().is_some())
        {
            return;
        }
        let mut batch = vec![];
        self.tasks.update(id, &mut batch, change);
        self.commit(batch);
    }

    /// The left-most live column that doesn't count as done, or the
    /// left-most column when every one does.
    pub(super) fn first_open_column(&self) -> Option<ColumnId> {
        let columns = self.board_columns();
        columns
            .iter()
            .find(|c| !c.is_done())
            .or(columns.first())
            .map(|c| c.id())
    }

    /// The key that puts a card at `index` in `column`, counted without
    /// `moving`.
    pub(super) fn card_key(
        &self,
        column: ColumnId,
        index: usize,
        moving: Option<TaskId>,
    ) -> OrderKey {
        let cards: Vec<&Task> = self
            .column_cards(column)
            .into_iter()
            .filter(|task| Some(task.id()) != moving)
            .collect();
        let keys: Vec<&OrderKey> = cards
            .iter()
            .filter_map(|t| t.card().map(Card::ord))
            .collect();
        key_at(&keys, index)
    }

    /// Where a card checked or unchecked anywhere goes: checked into the top
    /// of the done column, and unchecked out of it into the top of the
    /// first open column. A board with no done column leaves it in place.
    pub(super) fn place_checked_card(
        &mut self,
        id: TaskId,
        done: bool,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) {
        let Some(card) = self.tasks.get(id).and_then(Task::card).cloned() else {
            return;
        };
        let Some(done_column) = self.done_column().map(Column::id) else {
            return;
        };
        let to = match (done, card.column() == done_column) {
            (true, false) => Some(done_column),
            (false, true) => self.first_open_column().filter(|open| *open != done_column),
            _ => None,
        };
        if let Some(to) = to {
            let ord = self.card_key(to, 0, Some(id));
            self.tasks.update(id, batch, |task| {
                task.set_card(Some(Card::new(to, ord)), now)
            });
        }
    }

    /// Where a card brought back from the Trash goes when its column is
    /// gone: the bottom of the first column, or the list when the board has
    /// none.
    pub(super) fn place_restored_card(
        &mut self,
        id: TaskId,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) {
        let Some(card) = self.tasks.get(id).and_then(Task::card).cloned() else {
            return;
        };
        if self
            .columns
            .get(&card.column())
            .is_some_and(Column::is_live)
        {
            return;
        }
        let card = self
            .board_columns()
            .first()
            .map(|c| c.id())
            .map(|to| Card::new(to, self.card_key(to, usize::MAX, Some(id))));
        self.tasks
            .update(id, batch, |task| task.set_card(card, now));
    }
}
