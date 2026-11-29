use crate::document::{Document, Point, Record, Records, Selected, Selection};
use crate::edit::Class;
use crate::id::{BlockId, BoxId};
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
#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    open: Option<Open>,
    /// When the latest step was last a relabel, while nothing came after.
    relabeled: Option<Timestamp>,
    /// While held, every edit joins the step the first of them made: the
    /// undo stack's length when the hold began. Vim's change and the text
    /// typed after it are one step.
    held: Option<usize>,
}

pub(crate) struct Step {
    pub(crate) records: Records,
    /// What to select when this step is applied.
    pub(crate) restore: Selected,
    /// What to select when the step built from this one is applied.
    pub(crate) other: Selected,
}

/// The step the next typing, composition, or character delete may join.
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
        let held = self
            .held
            .is_some_and(|from| latest && self.undo.len() > from);
        let joins = |top: &Step| match class {
            _ if held => true,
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
                self.undo.push(Step {
                    records,
                    restore: at,
                    other: after,
                });
                if self.undo.len() > MAX_STEPS {
                    self.undo.remove(0);
                    self.held = self.held.map(|from| from.saturating_sub(1));
                }
            }
        }
        let top = self.undo.last().expect("a step was just pushed or joined");
        if top.records.iter().all(|record| doc.holds(record)) {
            self.undo.pop();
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
                    restore: Selected::Nothing,
                    other: Selected::Nothing,
                });
            }
        }
    }

    /// Starts a hold: the edits until `release` are one undo step.
    pub(crate) fn hold(&mut self) {
        self.open = None;
        self.held = Some(self.undo.len());
    }

    /// Ends a hold. The next edit starts a step of its own.
    pub(crate) fn release(&mut self) {
        if self.held.take().is_some() {
            self.open = None;
        }
    }

    pub(crate) fn take_undo(&mut self) -> Option<Step> {
        self.held = None;
        self.open = None;
        self.relabeled = None;
        self.undo.pop()
    }

    pub(crate) fn take_redo(&mut self) -> Option<Step> {
        self.held = None;
        self.open = None;
        self.relabeled = None;
        self.redo.pop()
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
