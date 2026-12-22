use std::collections::BTreeSet;

use crate::document::{Document, Point, Record, Records, Selected, Selection};
use crate::edit::Class;
use crate::id::{BlockId, BoxId};
use crate::pdf::MarkState;
use crate::time::Timestamp;

const GROUP_PAUSE_MS: i64 = 1_000;
/// How long after a relabel the next one still joins its step.
const RELABEL_PAUSE_MS: i64 = 10_000;
const MAX_STEPS: usize = 500;

/// Undo restores records instead of inverting operations. A step holds the
/// before-state of every block, stroke, and box its edits changed. Applying it through a Tx
/// captures the states it overwrites, which become the step for the other
/// direction, so one path serves undo and redo and redo brings back the
/// original block ids. In memory only.
#[derive(Default, Clone)]
pub(crate) struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    open: Option<Open>,
    /// When the latest step was last a relabel, while nothing came after.
    relabeled: Option<Timestamp>,
    /// The holds open, outermost first, each the undo stack's length when
    /// it began. While held, edits make steps of their own; a release
    /// merges the steps its hold made into one. So Vim's change and the
    /// text typed after it are one step, a hold inside a hold (each command
    /// a Vim macro plays inside its `@`) is one step inside the outer one,
    /// and `u` inside a macro takes back only the macro's last change.
    held: Vec<usize>,
}

/// The most steps a hold keeps apart before it merges its oldest two, so
/// a long macro can't push the steps before it out of undo.
const HELD_MOST: usize = 100;

#[derive(Clone)]
pub(crate) struct Step {
    pub(crate) records: Records,
    /// The marks on a PDF's own text the edits changed, as they were, in the
    /// order to put them back.
    pub(crate) marks: Vec<MarkState>,
    /// What to select when this step is applied.
    pub(crate) restore: Selected,
    /// What to select when the step built from this one is applied.
    pub(crate) other: Selected,
}

/// The step the next typing, composition, or character delete may join.
#[derive(Clone)]
struct Open {
    class: Class,
    caret: Point,
    at: Timestamp,
    ends_blank: bool,
}

impl History {
    /// Records an edit made at `at` that left `after`. Clears redo. An empty
    /// box's removal joins the latest step, the one with nothing to redo
    /// after it, when that step emptied the box.
    pub(crate) fn record(
        &mut self,
        doc: &Document,
        records: Records,
        at: Selected,
        after: Selected,
        class: Class,
        now: Timestamp,
    ) {
        let latest = self.redo.is_empty();
        self.redo.clear();
        let open = self.open.take();
        let relabeled = self.relabeled.take();
        let caret = after.text().map(|after| after.head);
        let joins = |top: &Step| match class {
            Class::EmptyBoxRemoval(id) => latest && top.emptied(id),
            Class::EndLineRemoval(id) => latest && top.made(id),
            Class::Relabel => {
                latest
                    && relabeled.is_some_and(|then| {
                        (0..RELABEL_PAUSE_MS).contains(&(now.as_millis() - then.as_millis()))
                    })
            }
            _ => open.is_some_and(|open| open.joins(class, &at, now)),
        };
        match self.undo.last_mut() {
            Some(top) if joins(top) => {
                for record in records {
                    if !top.records.iter().any(|seen| seen.id() == record.id()) {
                        top.records.push(record);
                    }
                }
                top.other = after;
            }
            _ => {
                self.push(Step {
                    records,
                    marks: vec![],
                    restore: at,
                    other: after,
                });
            }
        }
        let top = self.undo.last().expect("a step was just pushed or joined");
        if top.changes_nothing(doc) {
            self.undo.pop();
            self.clamp_held();
            return;
        }
        if class == Class::Relabel {
            self.relabeled = Some(now);
        }
        let groups = !matches!(
            class,
            Class::Standalone
                | Class::EmptyBoxRemoval(_)
                | Class::EndLineRemoval(_)
                | Class::Relabel
        );
        self.open = caret.filter(|_| groups).map(|caret| Open {
            class,
            caret,
            at: now,
            ends_blank: matches!(
                class,
                Class::Typing {
                    ends_blank: true,
                    ..
                }
            ),
        });
    }

    /// Records a change to the marks on a PDF's own text, as they were
    /// before it: always a step of its own. Clears redo.
    pub(crate) fn record_marks(&mut self, marks: Vec<MarkState>) {
        self.redo.clear();
        self.open = None;
        self.relabeled = None;
        self.push(Step {
            records: vec![],
            marks,
            restore: Selected::Nothing,
            other: Selected::Nothing,
        });
    }

    /// Adds a new step, merging or dropping the oldest past the most kept.
    fn push(&mut self, step: Step) {
        self.undo.push(step);
        if let Some(&from) = self.held.first()
            && self.undo.len().saturating_sub(from) > HELD_MOST
        {
            self.merge(from, from + 2);
        }
        // An open outer hold becomes one step when it ends, so it counts as
        // one here: a long Insert or macro doesn't push older steps out.
        let counted = self
            .held
            .first()
            .map_or(self.undo.len(), |&from| self.undo.len().min(from + 1));
        if counted > MAX_STEPS {
            self.undo.remove(0);
            for from in &mut self.held {
                *from = from.saturating_sub(1);
            }
        }
    }

    /// A Save took the other apps' annotations in `gone` out of the PDF, so
    /// no step can bring them back or delete them again. A step left with
    /// nothing goes.
    pub(crate) fn forget_foreign(&mut self, gone: &BTreeSet<String>) {
        if gone.is_empty() {
            return;
        }
        let mut kept = 0;
        let held = &mut self.held;
        self.undo.retain_mut(|step| {
            let stays = step.forget_foreign(gone);
            match stays {
                true => kept += 1,
                false => held
                    .iter_mut()
                    .filter(|from| **from > kept)
                    .for_each(|from| *from -= 1),
            }
            stays
        });
        self.redo.retain_mut(|step| step.forget_foreign(gone));
    }

    /// Adds what a follow-up change touched to the latest step, as part of
    /// the edit that step made, so one undo takes back both. The typing that
    /// step may join stays open. With no step to join, it is one of its own.
    pub(crate) fn join_latest(&mut self, records: Records) {
        if records.is_empty() {
            return;
        }
        self.relabeled = None;
        match self.undo.last_mut() {
            Some(top) if self.redo.is_empty() => {
                for record in records {
                    if !top.records.iter().any(|seen| seen.id() == record.id()) {
                        top.records.push(record);
                    }
                }
            }
            _ => {
                self.redo.clear();
                self.undo.push(Step {
                    records,
                    marks: vec![],
                    restore: Selected::Nothing,
                    other: Selected::Nothing,
                });
            }
        }
    }

    /// Starts a hold: the edits until `release` are one undo step.
    pub(crate) fn hold(&mut self) {
        self.open = None;
        self.held.push(self.undo.len());
    }

    /// Ends the innermost hold: the steps it made become one, and the next
    /// edit starts a step of its own. A step that changed nothing in the
    /// end, as a macro that put back what it took, goes.
    pub(crate) fn release(&mut self, doc: &Document) {
        let Some(from) = self.held.pop() else {
            return;
        };
        self.open = None;
        self.merge(from, self.undo.len());
        if self.undo.len() > from && self.undo[from].changes_nothing(doc) {
            self.undo.remove(from);
        }
    }

    /// Whether a hold is open.
    pub(crate) fn is_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// Ends every hold, merging what they made into one step.
    fn end_holds(&mut self) {
        if let Some(&from) = self.held.first() {
            self.merge(from, self.undo.len());
        }
        self.held.clear();
    }

    pub(crate) fn take_undo(&mut self) -> Option<Step> {
        self.end_holds();
        self.open = None;
        self.relabeled = None;
        self.undo.pop()
    }

    pub(crate) fn take_redo(&mut self) -> Option<Step> {
        self.end_holds();
        self.open = None;
        self.relabeled = None;
        self.redo.pop()
    }

    /// The last step a hold made, which stays open: `u` inside a Vim
    /// macro. `None` when the holds made no step yet.
    pub(crate) fn take_held_undo(&mut self) -> Option<Step> {
        let from = *self.held.first()?;
        if self.undo.len() <= from {
            return None;
        }
        self.open = None;
        self.relabeled = None;
        let step = self.undo.pop();
        self.clamp_held();
        step
    }

    /// The last undone step, put back inside the holds that stay open:
    /// `Ctrl+R` inside a Vim macro.
    pub(crate) fn take_held_redo(&mut self) -> Option<Step> {
        self.held.first()?;
        self.open = None;
        self.relabeled = None;
        self.redo.pop()
    }

    /// Merges the steps `at..to` into one at `at`: the first's records of
    /// each block, every one's marks, the last's first, and the first's
    /// selection to restore and the last's after.
    /// A hold that began inside the merged ones begins after it.
    fn merge(&mut self, at: usize, to: usize) {
        let to = to.min(self.undo.len());
        if to <= at + 1 {
            return;
        }
        let mut steps = self.undo.drain(at..to);
        let Some(mut first) = steps.next() else {
            return;
        };
        for mut step in steps {
            step.marks.append(&mut first.marks);
            first.marks = step.marks;
            for record in step.records {
                if !first.records.iter().any(|seen| seen.id() == record.id()) {
                    first.records.push(record);
                }
            }
            first.other = step.other;
        }
        self.undo.insert(at, first);
        let gone = to - at - 1;
        for from in &mut self.held {
            if *from > at {
                *from = (*from - gone.min(*from)).max(at + 1);
            }
        }
    }

    /// After a step left the undo stack: no hold begins past its end.
    fn clamp_held(&mut self) {
        let len = self.undo.len();
        for from in &mut self.held {
            *from = (*from).min(len);
        }
    }

    pub(crate) fn push_undo(&mut self, step: Step) {
        self.undo.push(step);
    }

    pub(crate) fn push_redo(&mut self, step: Step) {
        self.redo.push(step);
    }

    /// Whether a step waits to be redone.
    pub(crate) fn has_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

impl Step {
    /// Whether the document still is as the step found it.
    fn changes_nothing(&self, doc: &Document) -> bool {
        self.marks.is_empty() && self.records.iter().all(|record| doc.holds(record))
    }

    /// Takes the annotations in `gone` out of the step. False when that
    /// leaves it empty.
    fn forget_foreign(&mut self, gone: &BTreeSet<String>) -> bool {
        let before = self.marks.len();
        self.marks
            .retain(|mark| !matches!(mark, MarkState::Foreign { key, .. } if gone.contains(key)));
        self.marks.len() == before || !self.marks.is_empty() || !self.records.is_empty()
    }

    /// True when the step changed text of the box that was there before it.
    /// Called while the box is empty, so the step left it empty.
    /// Whether this step made block `id`.
    fn made(&self, id: BlockId) -> bool {
        self.records
            .iter()
            .any(|record| matches!(record, Record::Block(made, None) if *made == id))
    }

    fn emptied(&self, id: BoxId) -> bool {
        self.records.iter().any(|record| {
            matches!(record, Record::Block(_, Some(block))
                if block.textbox() == Some(id) && !block.text().is_empty())
        })
    }
}

impl Open {
    /// A composition update always joins its composition. Otherwise: same
    /// class, from the caret the last edit left, within the pause, and not a
    /// space typed right after a word.
    fn joins(&self, class: Class, at: &Selected, now: Timestamp) -> bool {
        if class == Class::CompositionUpdate {
            return matches!(self.class, Class::Composition | Class::CompositionUpdate);
        }
        let same_class = matches!(
            (self.class, class),
            (Class::Typing { .. }, Class::Typing { .. })
                | (
                    Class::Composition | Class::CompositionUpdate,
                    Class::Composition
                )
                | (Class::DeleteChar, Class::DeleteChar)
        );
        let blank_after_word = matches!(
            class,
            Class::Typing {
                starts_blank: true,
                ..
            }
        ) && !self.ends_blank;
        let elapsed = now.as_millis() - self.at.as_millis();
        same_class
            && *at == Selected::Text(Selection::caret(self.caret))
            && (0..GROUP_PAUSE_MS).contains(&elapsed)
            && !blank_after_word
    }
}
