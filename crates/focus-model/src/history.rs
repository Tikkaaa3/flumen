use crate::document::{Document, Point, Selection};
use crate::edit::{Class, Records};
use crate::time::Timestamp;

const GROUP_PAUSE_MS: i64 = 1_000;
const MAX_STEPS: usize = 500;

/// Undo restores records instead of inverting operations. A step holds the
/// before-state of every block its edits changed. Applying it through a Tx
/// captures the states it overwrites, which become the step for the other
/// direction, so one path serves undo and redo and redo brings back the
/// original block ids. In memory only.
#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    open: Option<Open>,
}

pub(crate) struct Step {
    pub(crate) records: Records,
    /// The selection to return when this step is applied.
    pub(crate) restore: Selection,
    /// The selection to return when the step built from this one is applied.
    pub(crate) other: Selection,
}

/// The step the next typing, composition, or character delete may join.
struct Open {
    class: Class,
    caret: Point,
    at: Timestamp,
    ends_blank: bool,
}

impl History {
    /// Records an edit made at `at` that left `after`. Clears redo.
    pub(crate) fn record(
        &mut self,
        doc: &Document,
        records: Records,
        at: Selection,
        after: Selection,
        class: Class,
        now: Timestamp,
    ) {
        self.redo.clear();
        let open = self.open.take();
        match self.undo.last_mut() {
            Some(top) if open.is_some_and(|open| open.joins(class, at, now)) => {
                for (id, state) in records {
                    if !top.records.iter().any(|(seen, _)| *seen == id) {
                        top.records.push((id, state));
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
                }
            }
        }
        let top = self.undo.last().expect("a step was just pushed or joined");
        if top
            .records
            .iter()
            .all(|(id, state)| doc.block(*id) == state.as_ref())
        {
            self.undo.pop();
            return;
        }
        self.open = (class != Class::Standalone).then_some(Open {
            class,
            caret: after.head,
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

    pub(crate) fn take_undo(&mut self) -> Option<Step> {
        self.open = None;
        self.undo.pop()
    }

    pub(crate) fn take_redo(&mut self) -> Option<Step> {
        self.open = None;
        self.redo.pop()
    }

    pub(crate) fn push_undo(&mut self, step: Step) {
        self.undo.push(step);
    }

    pub(crate) fn push_redo(&mut self, step: Step) {
        self.redo.push(step);
    }
}

impl Open {
    /// A composition update always joins its composition. Otherwise: same
    /// class, from the caret the last edit left, within the pause, and not a
    /// space typed right after a word.
    fn joins(&self, class: Class, at: Selection, now: Timestamp) -> bool {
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
            && at == Selection::caret(self.caret)
            && (0..GROUP_PAUSE_MS).contains(&elapsed)
            && !blank_after_word
    }
}
