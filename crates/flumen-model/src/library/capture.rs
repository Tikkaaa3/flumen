use std::ops::Range;

use super::{Change, Library, Loaded, Persist, changes, touch};
use crate::document::{Block, Copied, Document, Point, Records, Selected, Selection, Tx};
use crate::edit::Class;
use crate::history::History;
use crate::id::{BlockId, SpaceId, TaskId};
use crate::space::{Layout, Title};
use crate::task::Task;
use crate::time::Timestamp;

/// What `Library::capture` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Captured {
    Saved,
    /// The text held nothing to save, and nothing changed.
    Blank,
    /// The Inbox's document isn't in memory, and nothing changed.
    NoInbox,
}

/// Which box a capture was typed in, so `Library::capture` knows whether
/// the text it saves was the capture draft.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureFrom {
    /// Home's capture box, whose unsent text is the draft. A capture
    /// clears it.
    Draft,
    /// A box with no draft of its own. A capture leaves the draft alone,
    /// so text half typed on Home survives.
    Aside,
}

/// What `Library::capture_to_task` did with a capture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToTask {
    /// A new task holds the capture's untracked lines.
    Made(TaskId),
    /// Every line was tracked, so no task was made. This is the first
    /// line's.
    Kept(TaskId),
}

impl ToTask {
    pub fn task(self) -> TaskId {
        match self {
            ToTask::Made(task) | ToTask::Kept(task) => task,
        }
    }
}

/// Why `Library::move_capture` moved nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MoveError {
    /// The target's document isn't in memory. The caller loads it, attaches
    /// it, and calls the verb again.
    NeedsDocument(SpaceId),
    /// The block is in no capture, or the target can't take one.
    Refused,
}

impl<P: Persist> Library<P> {
    /// What the capture box held when it was last edited and not yet sent.
    pub fn capture_draft(&self) -> &str {
        &self.capture_draft
    }

    /// Keeps the capture box's unsent text, so it is still there after a
    /// restart or a crash.
    pub fn set_capture_draft(&mut self, text: &str) {
        if self.capture_draft != text {
            self.capture_draft = text.to_owned();
            self.commit(vec![Change::CaptureDraft(text.to_owned())]);
        }
    }

    /// Appends `text` to the Inbox as one capture: a paragraph per line
    /// that isn't blank, all made at `now`, typed as given with no Markdown
    /// shortcut. From the draft, it clears the draft in the same batch. It
    /// is one step in the Inbox's undo history and asks the store to commit
    /// at once.
    pub fn capture(&mut self, text: &str, from: CaptureFrom, now: Timestamp) -> Captured {
        let lines = capture_lines(text);
        if lines.is_empty() {
            return Captured::Blank;
        }
        let Library {
            spaces,
            documents,
            tasks,
            capture_draft,
            sink,
            ..
        } = self;
        let Some(Loaded { document, history }) = documents.get_mut(&SpaceId::INBOX) else {
            return Captured::NoInbox;
        };
        let at = end_caret(document);
        let mut tx = Tx::new(document, now);
        tx.append_blocks(
            lines
                .into_iter()
                .map(|line| Copied::paragraph(line, now))
                .collect(),
        );
        let records = tx.finish();
        let mut batch = changes(document, &records, tasks, now);
        touch(spaces, SpaceId::INBOX, now, &mut batch);
        if from == CaptureFrom::Draft && !capture_draft.is_empty() {
            capture_draft.clear();
            batch.push(Change::CaptureDraft(String::new()));
        }
        sink.persist(batch);
        history.record(
            document,
            records,
            at,
            end_caret(document),
            Class::Standalone,
            now,
        );
        sink.commit_now();
        Captured::Saved
    }

    /// Removes the capture holding `block` from the Inbox, as one step in
    /// its undo history. False, and nothing changed, when the block isn't
    /// in the Inbox or is empty.
    pub fn delete_capture(&mut self, block: BlockId, now: Timestamp) -> bool {
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let Some(inbox) = documents.get_mut(&SpaceId::INBOX) else {
            return false;
        };
        let Some(run) = capture_of(&inbox.document, block) else {
            return false;
        };
        let taken = take_capture(&mut inbox.document, run, now);
        let mut batch = changes(&inbox.document, &taken.records, tasks, now);
        touch(spaces, SpaceId::INBOX, now, &mut batch);
        sink.persist(batch);
        taken.record(inbox, now);
        true
    }

    /// Makes a task from the capture holding `block` and removes the
    /// capture, in one batch. The task's title is the capture's lines
    /// joined with single spaces, and it has no due date and no link. A
    /// line that is tracked, with its task joined to it, keeps its own
    /// task, which leaves the line, and gives the new task no text. A line
    /// whose task has left it counts as text. When every line is tracked no
    /// task is made, and the answer is the first line's task, kept. `None`,
    /// and nothing changed, when the block isn't in the Inbox or is empty.
    pub fn capture_to_task(&mut self, block: BlockId, now: Timestamp) -> Option<ToTask> {
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let inbox = documents.get_mut(&SpaceId::INBOX)?;
        let run = capture_of(&inbox.document, block)?;
        let lines: Vec<&Block> = run
            .clone()
            .filter_map(|ix| inbox.document.get(ix))
            .collect();
        // A task that has left its line still owns it, and no longer
        // follows its text.
        let tracking = |line: &Block| {
            tasks.owner(line.id()).filter(|id| {
                tasks
                    .get(*id)
                    .is_some_and(|task| task.joined_line().is_some())
            })
        };
        let untracked: Vec<&str> = lines
            .iter()
            .filter(|line| tracking(line).is_none())
            .map(|line| line.text().trim())
            .collect();
        let made = Title::parse(&untracked.join(" ")).map(|title| Task::typed(title, None, now));
        let did = match &made {
            Some(task) => ToTask::Made(task.id()),
            None => ToTask::Kept(tracking(lines.first()?)?),
        };

        let taken = take_capture(&mut inbox.document, run, now);
        let mut batch = changes(&inbox.document, &taken.records, tasks, now);
        if let Some(task) = made {
            tasks.insert(task.clone());
            batch.push(Change::Task(task));
        }
        touch(spaces, SpaceId::INBOX, now, &mut batch);
        sink.persist(batch);
        taken.record(inbox, now);
        Some(did)
    }

    /// Moves the capture holding `block` out of the Inbox: to the end of a
    /// Pages Space, or into a new text box beside everything on a Canvas
    /// Space, where nothing that was there moves. The blocks keep their
    /// kinds, text, marks, and times and get new ids. It is one batch. The
    /// removal is a step in the Inbox's undo history. The arrival is no
    /// step, and it empties the target's history. Nothing changes on an
    /// error.
    pub fn move_capture(
        &mut self,
        block: BlockId,
        to: SpaceId,
        now: Timestamp,
    ) -> Result<(), MoveError> {
        let run = self
            .documents
            .get(&SpaceId::INBOX)
            .and_then(|inbox| capture_of(&inbox.document, block))
            .ok_or(MoveError::Refused)?;
        if to == SpaceId::INBOX || !self.is_active(to) {
            return Err(MoveError::Refused);
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let [Some(inbox), target] = documents.get_disjoint_mut([&SpaceId::INBOX, &to]) else {
            return Err(MoveError::Refused);
        };
        let target = target.ok_or(MoveError::NeedsDocument(to))?;
        let origin = match target.document.layout() {
            Layout::Pages => None,
            Layout::Pdf => return Err(MoveError::Refused),

            Layout::Canvas => Some(
                Some(target.document.beside_everything())
                    .filter(|origin| origin.iter().all(|v| v.is_finite()))
                    .ok_or(MoveError::Refused)?,
            ),
        };
        let copies: Vec<Copied> = run
            .clone()
            .filter_map(|ix| inbox.document.get(ix))
            .map(Block::copied)
            .collect();

        let taken = take_capture(&mut inbox.document, run, now);
        let mut tx = Tx::new(&mut target.document, now);
        match origin {
            None => {
                tx.append_blocks(copies);
            }
            Some(origin) => tx.add_box_of(origin, copies),
        }
        let arrived = tx.finish();

        let mut batch = changes(&inbox.document, &taken.records, tasks, now);
        batch.extend(changes(&target.document, &arrived, tasks, now));
        touch(spaces, SpaceId::INBOX, now, &mut batch);
        touch(spaces, to, now, &mut batch);
        super::notes::retitle(spaces, &target.document, &mut batch);
        sink.persist(batch);
        taken.record(inbox, now);
        // As a step, the arrival could be undone and then dropped from redo
        // by the next edit, with the Inbox no longer holding the capture.
        // As no step under the old ones, an older undo could restore a block
        // with the order key the capture took.
        target.history = History::default();
        self.follow_titles(vec![to], now);
        Ok(())
    }
}

/// The lines a capture keeps: split at line breaks, control characters
/// turned into spaces as `Title::parse` does, trimmed at the end, and
/// dropped when nothing is left.
fn capture_lines(text: &str) -> Vec<String> {
    text.split(['\n', '\r'])
        .map(|line| {
            let flat: String = line
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            flat.trim_end().to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

/// The capture holding `block`, by the one rule `Document::capture_at` is.
fn capture_of(inbox: &Document, block: BlockId) -> Option<Range<usize>> {
    inbox.capture_at(inbox.index_of(block)?)
}

fn end_caret(document: &Document) -> Selected {
    document.end().map_or(Selected::Nothing, caret)
}

fn caret(at: Point) -> Selected {
    Selected::Text(Selection::caret(at))
}

/// A capture's removal from the Inbox, ready to be recorded as a step once
/// its batch is persisted.
struct Taken {
    records: Records,
    /// The caret before the removal, at the start of the capture.
    at: Selected,
    /// The caret after it, where the capture was.
    after: Selected,
}

impl Taken {
    fn record(self, inbox: &mut Loaded, now: Timestamp) {
        inbox.history.record(
            &inbox.document,
            self.records,
            self.at,
            self.after,
            Class::Standalone,
            now,
        );
    }
}

/// Removes the blocks of `run` from the Inbox's document, the one way all
/// three removing verbs do.
fn take_capture(inbox: &mut Document, run: Range<usize>, now: Timestamp) -> Taken {
    let start = |document: &Document, ix: usize| {
        document.get(ix).map(|block| Point {
            block: block.id(),
            offset: 0,
        })
    };
    let at = start(inbox, run.start).map_or(Selected::Nothing, caret);
    let mut tx = Tx::new(inbox, now);
    tx.remove_blocks(run.clone());
    let records = tx.finish();
    let after = start(inbox, run.start)
        .or(inbox.end())
        .map_or(Selected::Nothing, caret);
    Taken { records, at, after }
}
