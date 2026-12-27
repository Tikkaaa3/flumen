use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use flumen_model::{
    AiAuthor, CalendarId, ColumnId, CompletionId, FolderId, LabelId, Space, VersionCard,
};
use flumen_model::{
    BlockId, BoxId, Change, ConnectionId, Document, Layout, LinkId, MonitorKey, SessionId, ShapeId,
    SpaceId, StrokeId, TagId, TaskId, Timestamp,
};
use rusqlite::{Connection, TransactionBehavior};

use crate::backup::{BackupError, DbCopy, copy_database, used_images_set};
use crate::open::checkpoint;
use crate::rows::{apply, load_document};
use crate::search::{
    Hit, More, Query, SearchError, TextHit, is_corrupt, rebuild, search, search_text,
};
use crate::versions::{self, VersionId, VersionInfo};
use crate::{AUTOSAVE_WINDOW, Batches, LoadError, StoreEvent};

const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// How long after its last commit the writer counts as idle and
/// checkpoints the WAL.
const IDLE: Duration = Duration::from_secs(1);
/// How long a note goes without a change before the writer keeps a version
/// of it.
const VERSION_IDLE: Duration = Duration::from_secs(3 * 60);

pub(crate) enum Msg {
    /// One verb's records. They enter `pending` together, so no commit holds
    /// part of a batch.
    Changes(Vec<Change>),
    /// Commit everything sent before this message, then reply.
    Flush(SyncSender<Result<(), String>>),
    /// Fail the next this many commits, as a full or failing drive would:
    /// a replay step's way to show what the app does while saves fail.
    FailCommits(u32),
    /// Make each commit take this much longer, as a slow drive would: a
    /// replay step's way to show what the app does when a save doesn't
    /// finish in time. Zero ends it.
    SlowCommits(Duration),
    /// Commit everything sent before this message without waiting for the
    /// window's deadline. Nobody waits for the result.
    CommitNow,
    /// Read one Space's blocks. Served in channel order, so it sees every
    /// batch sent before it.
    Load {
        space: SpaceId,
        layout: Layout,
        reply: async_channel::Sender<Result<Document, LoadError>>,
    },
    /// Commit what is pending, then search the file, so the search sees
    /// every batch sent before it.
    Search {
        query: Query,
        limit: usize,
        more: More,
        reply: async_channel::Sender<Result<Vec<Hit>, SearchError>>,
    },
    /// `Search` for the notes bar: the text of notes past `skip`, without
    /// titles or tasks.
    SearchText {
        query: Query,
        limit: usize,
        skip: HashSet<SpaceId>,
        reply: async_channel::Sender<Result<Vec<TextHit>, SearchError>>,
    },
    /// Commit what is pending, then copy the database to `dest` and read the
    /// manifest counts.
    Backup {
        dest: PathBuf,
        reply: SyncSender<Result<DbCopy, BackupError>>,
    },
    /// Commit what is pending, then read the set of image hashes named by
    /// stored blocks.
    UsedImages(SyncSender<Result<BTreeSet<String>, String>>),
    /// Commit what is pending, then keep a version of the note when it
    /// changed since its newest one, naming the AI app whose change it
    /// holds, if one made it.
    KeepVersion(SpaceId, Option<AiAuthor>),
    /// The notes with a version an AI app's change kept.
    ChangedByAi(async_channel::Sender<Result<Vec<SpaceId>, String>>),
    /// `KeepVersion` for every note changed since its newest version, as
    /// Flumen quits.
    KeepVersions,
    /// The note's versions, newest first.
    Versions {
        space: SpaceId,
        reply: async_channel::Sender<Result<Vec<VersionInfo>, String>>,
    },
    /// Commit what is pending, then pin a version of each note into the
    /// folder `dir`: the file names, by note, of those that hold anything.
    PinVersions {
        dir: PathBuf,
        spaces: Vec<SpaceId>,
        reply: async_channel::Sender<Result<Vec<(SpaceId, String)>, String>>,
    },
    /// A pinned version's file, read back as a document built for `layout`.
    ReadPinned {
        path: PathBuf,
        space: SpaceId,
        layout: Layout,
        reply: async_channel::Sender<Result<(Document, Option<VersionCard>), String>>,
    },
    /// One version of a note, read back as a document built for `layout`.
    ReadVersion {
        space: SpaceId,
        version: VersionId,
        layout: Layout,
        reply: async_channel::Sender<Result<(Document, Option<VersionCard>), String>>,
    },
    #[cfg(test)]
    Test(Hook),
}

#[cfg(test)]
pub(crate) enum Hook {
    FailCommits(u32),
    ObserveCommits(std::sync::mpsc::Sender<Committed>),
    /// Replaces `AUTOSAVE_WINDOW`, so a test can tell a commit the window
    /// made from one that didn't wait for it.
    Window(Duration),
    /// Replaces `IDLE`.
    Idle(Duration),
    /// Replaces `VERSION_IDLE`.
    VersionIdle(Duration),
    /// Moves the clock versions are kept by this far ahead.
    ClockAhead(Duration),
    /// Stops reading messages until the sender drops, so a test can queue
    /// several before any is served.
    Hold(Receiver<()>),
}

/// What a test commit observer sees of one commit.
#[cfg(test)]
pub(crate) struct Committed {
    pub(crate) at: Instant,
    /// From `BEGIN IMMEDIATE` to the end of `COMMIT`.
    pub(crate) took: Duration,
    pub(crate) blocks: Vec<BlockId>,
}

/// Pending changes coalesce by record. The last write wins. A commit writes
/// in key order within each tier (see `tier`), so a box is stored before
/// the blocks that name it, which the database's same-Space trigger needs.
/// A tag's rows may apply before or after the Spaces that carry it: tag
/// names have no unique index, the foreign keys are deferred, and no
/// pending Space carries a tag the same commit removes.
#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Key {
    Ui,
    Space(SpaceId),
    TextBox(BoxId),
    Block(BlockId),
    Stroke(StrokeId),
    Connection(ConnectionId),
    Shape(ShapeId),
    View(SpaceId),
    Task(TaskId),
    Column(ColumnId),
    Label(LabelId),
    Folder(FolderId),
    Session(SessionId),
    Link(LinkId),
    Timer,
    Prefs,
    Playlist,
    CaptureDraft,
    Companion,
    IconPlace(MonitorKey),
    Tag(TagId),
    Completion(CompletionId),
    Calendar(CalendarId),
    CalendarEntry(CalendarId, String),
    TaskEvent(TaskId),
    Google,
    Pdf(SpaceId),
    PdfText(SpaceId),
    PdfMarks(SpaceId),
    CardSchedule(BlockId, u16),
    CardSuspended(BlockId),
}

fn key(change: &Change) -> Key {
    match change {
        Change::Ui(_) => Key::Ui,
        Change::Space(space) => Key::Space(space.id()),
        Change::Block(block) => Key::Block(block.id()),
        Change::BlockRemoved { id, .. } => Key::Block(*id),
        Change::Stroke(stroke) => Key::Stroke(stroke.id()),
        Change::StrokeRemoved { id, .. } => Key::Stroke(*id),
        Change::TextBox(textbox) => Key::TextBox(textbox.id()),
        Change::TextBoxRemoved { id, .. } => Key::TextBox(*id),
        Change::Connection(connection) => Key::Connection(connection.id()),
        Change::ConnectionRemoved { id, .. } => Key::Connection(*id),
        Change::Shape(shape) => Key::Shape(shape.id()),
        Change::ShapeRemoved { id, .. } => Key::Shape(*id),
        Change::View { space, .. } => Key::View(*space),
        Change::Task(task) => Key::Task(task.id()),
        Change::Column(column) => Key::Column(column.id()),
        Change::Label(label) => Key::Label(label.id()),
        Change::Folder(folder) => Key::Folder(folder.id()),
        Change::Session(session) => Key::Session(session.id()),
        Change::SessionRemoved { id } => Key::Session(*id),
        Change::Link(link) => Key::Link(link.id()),
        Change::LinkRemoved { id } => Key::Link(*id),
        Change::Timer(_) => Key::Timer,
        Change::Prefs(_) => Key::Prefs,
        Change::Playlist(_) => Key::Playlist,
        Change::CaptureDraft(_) => Key::CaptureDraft,
        Change::Companion(_) => Key::Companion,
        Change::IconPlace(place) => Key::IconPlace(place.monitor().clone()),
        Change::Tag(tag) => Key::Tag(tag.id()),
        Change::TagRemoved { id } => Key::Tag(*id),
        Change::SpaceRemoved { id } => Key::Space(*id),
        Change::Completion(completion) => Key::Completion(completion.id()),
        Change::CompletionRemoved { id } => Key::Completion(*id),
        Change::Calendar(calendar) => Key::Calendar(calendar.id),
        Change::CalendarRemoved { id } => Key::Calendar(*id),
        Change::CalendarEntry(entry) => Key::CalendarEntry(entry.calendar, entry.key.clone()),
        Change::CalendarEntryRemoved { calendar, key } => {
            Key::CalendarEntry(*calendar, key.clone())
        }
        Change::TaskEvent(link) => Key::TaskEvent(link.task),
        Change::TaskEventRemoved { task } => Key::TaskEvent(*task),
        Change::Google(_) => Key::Google,
        Change::Pdf(pdf) => Key::Pdf(pdf.space()),
        Change::PdfText { space, .. } => Key::PdfText(*space),
        Change::PdfMarks(marks) => Key::PdfMarks(marks.space()),
        Change::CardSchedule(schedule) => Key::CardSchedule(schedule.block, schedule.cloze),
        Change::CardScheduleRemoved { block, cloze, .. } => Key::CardSchedule(*block, *cloze),
        Change::CardSuspended { block, .. } => Key::CardSuspended(*block),
    }
}

/// The block a card row that needs its block's row belongs to.
fn card_row_of(change: &Change) -> Option<BlockId> {
    match change {
        Change::CardSchedule(schedule) => Some(schedule.block),
        Change::CardSuspended {
            block, on: true, ..
        } => Some(*block),
        _ => None,
    }
}

/// The block a pending card row's key belongs to.
fn card_row_key(key: &Key) -> Option<BlockId> {
    match key {
        Key::CardSchedule(block, _) | Key::CardSuspended(block) => Some(*block),
        _ => None,
    }
}

/// Unique indexes check each statement at once, unlike the deferred
/// foreign keys. So a commit applies every row that releases a link pair,
/// a line, or the open session before any row that claims one, and a
/// removed link and its replacement, a deleted task and the new owner of
/// its line, or a stopped session and the next one meet no index in the
/// wrong order, whichever way their ids sort.
fn tier(change: &Change) -> u8 {
    match change {
        Change::LinkRemoved { .. } | Change::SessionRemoved { .. } => 0,
        Change::Task(task) if task.deleted_at().is_some() || task.line().is_none() => 1,
        Change::Session(session) if !session.is_open() => 1,
        Change::Timer(_) | Change::Session(_) => 2,
        _ => 3,
    }
}

/// The note whose document `change` changes. A canvas's view is not
/// content, so moving around a note keeps no version.
fn document_of(change: &Change) -> Option<SpaceId> {
    match change {
        Change::Block(block) => Some(block.space()),
        Change::Stroke(stroke) => Some(stroke.space()),
        Change::TextBox(textbox) => Some(textbox.space()),
        Change::Connection(connection) => Some(connection.space()),
        Change::Shape(shape) => Some(shape.space()),
        Change::BlockRemoved { space, .. }
        | Change::StrokeRemoved { space, .. }
        | Change::TextBoxRemoved { space, .. }
        | Change::ConnectionRemoved { space, .. }
        | Change::ShapeRemoved { space, .. } => Some(*space),
        _ => None,
    }
}

fn names_space(change: &Change, space: SpaceId) -> bool {
    match change {
        Change::Block(block) => block.space() == space,
        Change::BlockRemoved { space: of, .. } => *of == space,
        Change::Stroke(stroke) => stroke.space() == space,
        Change::StrokeRemoved { space: of, .. } => *of == space,
        Change::TextBox(textbox) => textbox.space() == space,
        Change::TextBoxRemoved { space: of, .. } => *of == space,
        Change::Connection(connection) => connection.space() == space,
        Change::ConnectionRemoved { space: of, .. } => *of == space,
        Change::Shape(shape) => shape.space() == space,
        Change::ShapeRemoved { space: of, .. } => *of == space,
        Change::View { space: of, .. } => *of == space,
        Change::Pdf(pdf) => pdf.space() == space,
        Change::PdfText { space: of, .. } => *of == space,
        Change::PdfMarks(marks) => marks.space() == space,
        Change::CardSchedule(schedule) => schedule.space == space,
        Change::CardScheduleRemoved { space: of, .. } => *of == space,
        Change::CardSuspended { space: of, .. } => *of == space,
        Change::Space(_)
        | Change::Ui(_)
        | Change::Task(_)
        | Change::Column(_)
        | Change::Label(_)
        | Change::Folder(_)
        | Change::Session(_)
        | Change::SessionRemoved { .. }
        | Change::Link(_)
        | Change::LinkRemoved { .. }
        | Change::Timer(_)
        | Change::Prefs(_)
        | Change::Playlist(_)
        | Change::CaptureDraft(_)
        | Change::Companion(_)
        | Change::IconPlace(_)
        | Change::Tag(_)
        | Change::TagRemoved { .. }
        | Change::SpaceRemoved { .. }
        | Change::Completion(_)
        | Change::CompletionRemoved { .. }
        | Change::Calendar(_)
        | Change::CalendarRemoved { .. }
        | Change::CalendarEntry(_)
        | Change::CalendarEntryRemoved { .. }
        | Change::TaskEvent(_)
        | Change::TaskEventRemoved { .. }
        | Change::Google(_) => false,
    }
}

enum Health {
    Saving,
    Failing { next_backoff: Duration },
}

struct Storage {
    conn: Connection,
    pending: BTreeMap<Key, Change>,
    /// How many batches `pending` holds.
    pending_batches: u64,
    batches: Arc<Batches>,
    /// Set by the first change into an empty batch and never moved later by
    /// further changes, so steady typing can't postpone a save. `None` while
    /// nothing is pending.
    deadline: Option<Instant>,
    window: Duration,
    /// When to checkpoint if no commit comes first. `None` while the WAL
    /// holds nothing new.
    checkpoint_at: Option<Instant>,
    idle: Duration,
    health: Health,
    events: async_channel::Sender<StoreEvent>,
    /// Notes removed for good this session. Ids are never reused, so a row
    /// naming one is dropped. Only empty scratch notes are removed, so it
    /// stays small.
    removed_spaces: HashSet<SpaceId>,
    /// Notes changed since their newest version, with when each last
    /// changed. A note idle for `version_idle` gets a version.
    changed: HashMap<SpaceId, Instant>,
    /// Notes checked once this session, so their next first change keeps no
    /// version of what came before it.
    settled: HashSet<SpaceId>,
    /// Each note's name, folder, and tags as last seen this session, so a
    /// change to its row that changes them counts as a change a version
    /// keeps, as a document edit does.
    cards: HashMap<SpaceId, versions::CardKey>,
    version_idle: Duration,
    /// The in-memory tables that read a version back.
    scratch: Option<Connection>,
    /// Whether this session thinned every note's history yet.
    thinned: bool,
    /// Commits still to fail, from `Msg::FailCommits`.
    fail_commits: u32,
    /// How much longer each commit takes, from `Msg::SlowCommits`.
    slow_commits: Duration,
    #[cfg(test)]
    commit_log: Option<std::sync::mpsc::Sender<Committed>>,
    #[cfg(test)]
    clock_ahead: Duration,
}

/// The write loop. It owns the connection until every `Writer` is dropped,
/// then commits what is pending and returns.
pub(crate) fn run(
    conn: Connection,
    inbox: Receiver<Msg>,
    events: async_channel::Sender<StoreEvent>,
    batches: Arc<Batches>,
) {
    let mut storage = Storage {
        conn,
        pending: BTreeMap::new(),
        pending_batches: 0,
        batches,
        deadline: None,
        window: AUTOSAVE_WINDOW,
        checkpoint_at: None,
        idle: IDLE,
        health: Health::Saving,
        events,
        removed_spaces: HashSet::new(),
        changed: HashMap::new(),
        settled: HashSet::new(),
        cards: HashMap::new(),
        version_idle: VERSION_IDLE,
        scratch: None,
        thinned: false,
        fail_commits: 0,
        slow_commits: Duration::ZERO,
        #[cfg(test)]
        commit_log: None,
        #[cfg(test)]
        clock_ahead: Duration::ZERO,
    };
    loop {
        // While clean and checkpointed, block with no timer, so an idle
        // app has no wakeups. Past the deadline, commit before reading
        // more, so a busy inbox can't starve the save. A checkpoint waits
        // for a moment with nothing to read.
        // A note idle long enough gets its version, once nothing is
        // pending that its commit would have to wait for.
        let version_at = storage.next_version_at();
        if storage.deadline.is_none() && version_at.is_some_and(|at| at <= Instant::now()) {
            storage.keep_idle_versions();
            continue;
        }
        let msg = match (storage.deadline, storage.checkpoint_at) {
            (None, None) if !storage.thinned => {
                storage.thin_histories();
                continue;
            }
            (None, None) => match version_at {
                None => match inbox.recv() {
                    Ok(msg) => Some(msg),
                    Err(_) => break,
                },
                Some(at) => {
                    match inbox.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(msg) => Some(msg),
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            },
            (Some(deadline), _) => match deadline.checked_duration_since(Instant::now()) {
                None => None,
                Some(wait) => match inbox.recv_timeout(wait) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            },
            (None, Some(idle_at)) => {
                let wake = version_at.map_or(idle_at, |at| at.min(idle_at));
                match inbox.recv_timeout(wake.saturating_duration_since(Instant::now())) {
                    Ok(msg) => Some(msg),
                    // A version came due first.
                    Err(RecvTimeoutError::Timeout) if Instant::now() < idle_at => continue,
                    Err(RecvTimeoutError::Timeout) => {
                        storage.checkpoint();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        };
        let mut replies = vec![];
        if let Some(msg) = msg {
            storage.receive(msg, &mut replies);
            if replies.is_empty() {
                continue;
            }
        }
        while let Ok(msg) = inbox.try_recv() {
            storage.receive(msg, &mut replies);
        }
        let result = storage.commit();
        for reply in replies {
            let _ = reply.send(result.clone());
        }
    }
    // Every note changed since its newest version gets one, then closing
    // the connection checkpoints the WAL and removes its file.
    storage.keep_all_versions();
    let _ = storage.commit();
}

impl Storage {
    fn receive(&mut self, msg: Msg, replies: &mut Vec<SyncSender<Result<(), String>>>) {
        match msg {
            Msg::Changes(changes) => {
                self.note_changes(&changes);
                if self.pending.is_empty() {
                    self.deadline = Some(Instant::now() + self.window);
                }
                self.pending_batches += 1;
                for change in changes {
                    // A removed note's rows go with it. A row still pending
                    // for it, or one sent after, would be written after the
                    // delete and fail the deferred foreign key at commit,
                    // and the batch would then fail on every retry.
                    if let Change::SpaceRemoved { id } = change {
                        self.pending.retain(|_, pending| !names_space(pending, id));
                        self.removed_spaces.insert(id);
                        self.changed.remove(&id);
                    } else if self
                        .removed_spaces
                        .iter()
                        .any(|&id| names_space(&change, id))
                    {
                        continue;
                    } else if let Change::BlockRemoved { id, .. } = change {
                        // Its card rows go with it: a write still pending
                        // would fail the deferred foreign key at commit.
                        self.pending.retain(|key, _| card_row_key(key) != Some(id));
                    } else if let Some(block) = card_row_of(&change)
                        && matches!(
                            self.pending.get(&Key::Block(block)),
                            Some(Change::BlockRemoved { .. })
                        )
                    {
                        continue;
                    }
                    self.pending.insert(key(&change), change);
                }
            }
            Msg::Flush(reply) => replies.push(reply),
            Msg::FailCommits(count) => self.fail_commits = count,
            Msg::SlowCommits(by) => self.slow_commits = by,
            // While a commit is failing, the retry keeps its backoff.
            Msg::CommitNow => {
                if matches!(self.health, Health::Saving) {
                    let _ = self.commit();
                }
            }
            Msg::Load {
                space,
                layout,
                reply,
            } => {
                // The load reads the file, so rows of this space still
                // pending would be missing from what it returns. A PDF note
                // has them before its first load: opening it reads its file
                // and records the page count and the pages' text
                // (`pdf_seen`, `index_pdf_text`) as its view asks for the
                // document. Committing them first keeps the promise that a
                // load sees every batch sent before it. While commits are
                // failing, only a retry that is due runs: the load keeps the
                // backoff, as `CommitNow` and `Search` do.
                let due = self.deadline.is_some_and(|at| at <= Instant::now());
                let names_it = matches!(self.health, Health::Saving)
                    && self
                        .pending
                        .values()
                        .any(|change| names_space(change, space));
                if due || names_it {
                    let _ = self.commit();
                }
                let document = load_document(&self.conn, space, layout)
                    .map_err(|reason| LoadError::Corrupt { reason });
                let _ = reply.try_send(document);
            }
            // Nobody waits for it, since the typing that sent it moved on.
            Msg::Search { reply, .. } if reply.is_closed() => {}
            Msg::Search {
                query,
                limit,
                more,
                reply,
            } => {
                // While a commit is failing, the retry keeps its backoff and
                // the search sees the file as last committed.
                if matches!(self.health, Health::Saving) {
                    let _ = self.commit();
                }
                let mut hits = search(&self.conn, &query, limit, more);
                if hits.as_ref().is_err_and(is_corrupt) && rebuild(&self.conn).is_ok() {
                    hits = search(&self.conn, &query, limit, more);
                }
                let _ = reply.try_send(hits.unwrap_or_else(|error| {
                    Err(SearchError::Failed {
                        reason: error.to_string(),
                    })
                }));
            }
            Msg::SearchText { reply, .. } if reply.is_closed() => {}
            Msg::SearchText {
                query,
                limit,
                skip,
                reply,
            } => {
                if matches!(self.health, Health::Saving) {
                    let _ = self.commit();
                }
                let mut hits = search_text(&self.conn, &query, limit, &skip);
                if hits.as_ref().is_err_and(is_corrupt) && rebuild(&self.conn).is_ok() {
                    hits = search_text(&self.conn, &query, limit, &skip);
                }
                let _ = reply.try_send(hits.unwrap_or_else(|error| {
                    Err(SearchError::Failed {
                        reason: error.to_string(),
                    })
                }));
            }
            Msg::Backup { dest, reply } => {
                let result = match self.commit() {
                    Ok(()) => copy_database(&self.conn, &dest),
                    Err(reason) => Err(BackupError::Failed { reason }),
                };
                let _ = reply.send(result);
            }
            Msg::UsedImages(reply) => {
                let result = if matches!(self.health, Health::Saving) {
                    match self.commit() {
                        Ok(()) => used_images_set(&self.conn).map_err(|e| e.to_string()),
                        // A stale view must never decide which image files to
                        // delete, so a failed commit skips cleanup.
                        Err(reason) => Err(reason),
                    }
                } else {
                    Err("saves are failing, so image cleanup is skipped".into())
                };
                let _ = reply.send(result);
            }
            Msg::KeepVersion(space, author) => {
                if self.changed.contains_key(&space) || !self.settled.contains(&space) {
                    self.keep_version(space, author.as_ref());
                }
            }
            Msg::ChangedByAi(reply) => {
                let listed = versions::changed_by_ai(&self.conn).map_err(|e| e.to_string());
                let _ = reply.try_send(listed);
            }
            Msg::KeepVersions => self.keep_all_versions(),
            Msg::Versions { space, reply } => {
                let listed = versions::list(&self.conn, space).map_err(|e| e.to_string());
                let _ = reply.try_send(listed);
            }
            Msg::PinVersions { dir, spaces, reply } => {
                let _ = reply.try_send(self.pin_versions(&dir, &spaces));
            }
            Msg::ReadPinned {
                path,
                space,
                layout,
                reply,
            } => {
                let read = std::fs::read(&path)
                    .map_err(|e| format!("the pinned version couldn't be read ({e})"))
                    .and_then(|bytes| {
                        versions::read_pin(&self.conn, &mut self.scratch, space, &bytes, layout)
                    });
                let _ = reply.try_send(read);
            }
            Msg::ReadVersion {
                space,
                version,
                layout,
                reply,
            } => {
                let read = versions::read(&self.conn, &mut self.scratch, space, version, layout);
                let _ = reply.try_send(read);
            }
            #[cfg(test)]
            Msg::Test(Hook::VersionIdle(idle)) => self.version_idle = idle,
            #[cfg(test)]
            Msg::Test(Hook::ClockAhead(ahead)) => self.clock_ahead = ahead,
            #[cfg(test)]
            Msg::Test(Hook::FailCommits(count)) => self.fail_commits = count,
            #[cfg(test)]
            Msg::Test(Hook::ObserveCommits(log)) => self.commit_log = Some(log),
            #[cfg(test)]
            Msg::Test(Hook::Window(window)) => self.window = window,
            #[cfg(test)]
            Msg::Test(Hook::Idle(idle)) => self.idle = idle,
            #[cfg(test)]
            Msg::Test(Hook::Hold(release)) => {
                let _ = release.recv();
            }
        }
    }

    /// Marks the notes a batch changes. A note's first change this session
    /// keeps a version of what the file holds first, when that is more than
    /// its newest version, so a note last changed before a kill, or before
    /// Flumen kept history, can still go back to how it was.
    fn note_changes(&mut self, changes: &[Change]) {
        let now = Instant::now();
        let mut spaces: BTreeSet<SpaceId> = changes.iter().filter_map(document_of).collect();
        for change in changes {
            if let Change::Space(space) = change
                && self.card_changed(space)
            {
                spaces.insert(space.id());
            }
        }
        spaces.retain(|space| !self.removed_spaces.contains(space));
        for space in spaces {
            if !self.changed.contains_key(&space) && self.settled.insert(space) {
                // Nothing of this note is pending, or it would be marked
                // changed, so the file holds all of it.
                let _ = self.keep_dump(space, None);
            }
            self.changed.insert(space, now);
        }
    }

    /// Whether `space`'s row changes the name, folder, or tags last seen for
    /// it: this session, else as a change still pending holds them, else as
    /// the file does. A note never seen before is a new one, whose document
    /// rows count instead.
    fn card_changed(&mut self, space: &Space) -> bool {
        let id = space.id();
        let card = versions::card_key(space);
        let before = match self.cards.get(&id) {
            Some(before) => Some(before.clone()),
            None => match self.pending.get(&Key::Space(id)) {
                Some(Change::Space(pending)) => Some(versions::card_key(pending)),
                _ => versions::stored_card_key(&self.conn, id).ok().flatten(),
            },
        };
        let changed = before.is_some_and(|before| before != card);
        self.cards.insert(id, card);
        changed
    }

    /// When the note that went longest without a change is due a version.
    fn next_version_at(&self) -> Option<Instant> {
        self.changed
            .values()
            .min()
            .map(|at| *at + self.version_idle)
    }

    fn keep_idle_versions(&mut self) {
        let now = Instant::now();
        let due: Vec<SpaceId> = self
            .changed
            .iter()
            .filter(|(_, at)| **at + self.version_idle <= now)
            .map(|(space, _)| *space)
            .collect();
        for space in due {
            self.keep_version(space, None);
        }
    }

    /// Commits what is pending, then pins a version of each of `spaces`
    /// into `dir`, a file each, written only when no file holds it yet.
    /// While saves fail nothing is pinned, since the file may not hold what
    /// the notes show.
    fn pin_versions(
        &mut self,
        dir: &Path,
        spaces: &[SpaceId],
    ) -> Result<Vec<(SpaceId, String)>, String> {
        if !matches!(self.health, Health::Saving) {
            return Err("saves are failing".into());
        }
        self.commit()?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut out = Vec::with_capacity(spaces.len());
        for &space in spaces {
            let Some((name, bytes)) =
                versions::pin(&self.conn, space).map_err(|e| e.to_string())?
            else {
                continue;
            };
            let path = dir.join(&name);
            if !path.is_file() {
                crate::export::write_atomic(&path, &bytes)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            }
            out.push((space, name));
        }
        Ok(out)
    }

    fn keep_all_versions(&mut self) {
        let spaces: Vec<SpaceId> = self.changed.keys().copied().collect();
        for space in spaces {
            self.keep_version(space, None);
        }
    }

    /// Commits what is pending, then keeps a version of `space` when it
    /// changed since its newest one. While saves fail it waits, so a version
    /// never misses a change the note shows. `author` names the AI app
    /// whose change it holds, if one made it.
    fn keep_version(&mut self, space: SpaceId, author: Option<&AiAuthor>) {
        if self.removed_spaces.contains(&space) {
            self.changed.remove(&space);
            return;
        }
        if !matches!(self.health, Health::Saving) || self.commit().is_err() {
            // Tried again once the note has been idle once more.
            if let Some(at) = self.changed.get_mut(&space) {
                *at = Instant::now();
            }
            return;
        }
        self.changed.remove(&space);
        if self.keep_dump(space, author) {
            self.settled.insert(space);
        } else {
            // Tried again once the note has been idle once more, and by the
            // next ask, so a restore or an AI app's change still finds it.
            self.changed.insert(space, Instant::now());
        }
    }

    /// Keeps what the file holds of `space` as a version, unless it is the
    /// newest one already. A failure loses only this version, and leaves the
    /// note unsettled, so the next ask for a version tries again.
    fn keep_dump(&mut self, space: SpaceId, author: Option<&AiAuthor>) -> bool {
        let now = self.now();
        let kept = versions::dump(&self.conn, space)
            .and_then(|dump| versions::keep(&mut self.conn, space, dump, now, author));
        match kept {
            Ok(true) => {
                self.checkpoint_at
                    .get_or_insert_with(|| Instant::now() + self.idle);
                true
            }
            Ok(false) => true,
            Err(error) => {
                eprintln!("flumen-store: a version of note {space} was not kept: {error}");
                self.settled.remove(&space);
                false
            }
        }
    }

    /// The time versions are kept at.
    fn now(&self) -> Timestamp {
        #[cfg(test)]
        {
            Timestamp::from_millis(
                Timestamp::now().as_millis() + self.clock_ahead.as_millis() as i64,
            )
        }
        #[cfg(not(test))]
        Timestamp::now()
    }

    /// Thins every note's history once a session, the first time the
    /// writer has nothing to do.
    fn thin_histories(&mut self) {
        self.thinned = true;
        match versions::thin_all(&mut self.conn, Timestamp::now()) {
            Ok(0) => {}
            Ok(_) => {
                self.checkpoint_at
                    .get_or_insert_with(|| Instant::now() + self.idle);
            }
            Err(error) => eprintln!("flumen-store: note history was not thinned: {error}"),
        }
    }

    /// Commits the whole batch in one transaction. On failure the batch is
    /// kept and retried with backoff. The search triggers write the indexes
    /// in the same transaction, so a damaged index would fail every commit.
    /// A commit that fails as corrupt rebuilds them and is tried once more.
    fn commit(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        #[cfg(test)]
        let began = Instant::now();
        let mut written = self.write();
        if written.as_ref().is_err_and(is_corrupt) && rebuild(&self.conn).is_ok() {
            written = self.write();
        }
        if written.as_ref().is_err_and(is_refused) {
            written = self.write_refusing();
        }
        match written {
            Ok(()) => {
                self.batches.committed(self.pending_batches);
                self.pending_batches = 0;
                #[cfg(test)]
                if let Some(log) = &self.commit_log {
                    let _ = log.send(Committed {
                        at: Instant::now(),
                        took: began.elapsed(),
                        blocks: self
                            .pending
                            .keys()
                            .filter_map(|key| match key {
                                Key::Block(id) => Some(*id),
                                Key::Ui
                                | Key::Space(_)
                                | Key::TextBox(_)
                                | Key::Stroke(_)
                                | Key::Connection(_)
                                | Key::Shape(_)
                                | Key::View(_)
                                | Key::Task(_)
                                | Key::Column(_)
                                | Key::Label(_)
                                | Key::Folder(_)
                                | Key::Session(_)
                                | Key::Link(_)
                                | Key::Timer
                                | Key::Prefs
                                | Key::Playlist
                                | Key::CaptureDraft
                                | Key::Companion
                                | Key::IconPlace(_)
                                | Key::Tag(_)
                                | Key::Completion(_)
                                | Key::Calendar(_)
                                | Key::CalendarEntry(..)
                                | Key::TaskEvent(_)
                                | Key::Google
                                | Key::Pdf(_)
                                | Key::PdfText(_)
                                | Key::PdfMarks(_)
                                | Key::CardSchedule(..)
                                | Key::CardSuspended(_) => None,
                            })
                            .collect(),
                    });
                }
                self.pending.clear();
                self.deadline = None;
                self.checkpoint_at = Some(Instant::now() + self.idle);
                if let Health::Failing { .. } = self.health {
                    self.health = Health::Saving;
                    let _ = self.events.try_send(StoreEvent::SaveRecovered);
                }
                Ok(())
            }
            Err(error) => {
                let reason = error.to_string();
                let backoff = match self.health {
                    Health::Saving => {
                        let _ = self.events.try_send(StoreEvent::SaveFailing {
                            reason: reason.clone(),
                        });
                        FIRST_BACKOFF
                    }
                    Health::Failing { next_backoff } => next_backoff,
                };
                self.health = Health::Failing {
                    next_backoff: (backoff * 2).min(MAX_BACKOFF),
                };
                self.deadline = Some(Instant::now() + backoff);
                Err(reason)
            }
        }
    }

    /// The file is checkpointed as it opens, and by the writer when it has
    /// been idle, where no save waits behind it. SQLite's own checkpoint,
    /// after the commit that takes the WAL past `WAL_AUTOCHECKPOINT_PAGES`,
    /// bounds the WAL when the writer never idles. A checkpoint that fails
    /// is tried again after the next commit.
    fn checkpoint(&mut self) {
        self.checkpoint_at = None;
        let _ = checkpoint(&self.conn);
    }

    fn write(&mut self) -> rusqlite::Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ordered: Vec<&Change> = self.pending.values().collect();
        ordered.sort_by_key(|change| tier(change));
        for change in ordered {
            apply(&tx, change)?;
        }
        if !self.slow_commits.is_zero() {
            std::thread::sleep(self.slow_commits);
        }
        if self.fail_commits > 0 {
            self.fail_commits -= 1;
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
                Some("injected test fault".into()),
            ));
        }
        tx.commit()
    }

    /// `write` again after the database refused a change, each change in
    /// its own savepoint: one it refuses is left out and logged, and the
    /// rest commit. A refused change never commits however often it is
    /// retried, so retrying the whole batch would hold every later change
    /// back with it. A deferred foreign key that fails at the commit still
    /// fails the whole batch, as before.
    fn write_refusing(&mut self) -> rusqlite::Result<()> {
        let mut tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ordered: Vec<(&Key, &Change)> = self.pending.iter().collect();
        ordered.sort_by_key(|(_, change)| tier(change));
        let mut refused = vec![];
        for (key, change) in ordered {
            let point = tx.savepoint()?;
            match apply(&point, change) {
                Ok(()) => point.commit()?,
                // Dropping the savepoint rolls the change back.
                Err(error) if is_refused(&error) => refused.push(format!("{key:?}: {error}")),
                Err(error) => return Err(error),
            }
        }
        tx.commit()?;
        for refused in refused {
            eprintln!("flumen-store: the database refused a change, which was left out: {refused}");
        }
        Ok(())
    }
}

/// Whether the database refused a change for breaking one of its rules,
/// such as a unique id or a trigger, which no retry can fix.
fn is_refused(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation)
}

#[cfg(test)]
#[path = "order_tests.rs"]
mod order_tests;

#[cfg(test)]
#[path = "../tests/support/sample.rs"]
mod sample;

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake};
    use std::thread;

    use flumen_model::{
        Block, BlockKind, BoxId, CaptureFrom, HeadingLevel, InkAnchor, InkColor, InkWidth, Layout,
        Library, Mark, MarkSpan, Marks, OrderKey, Persist, Stroke, TextBox, Timestamp,
    };

    use super::*;
    use crate::Writer;

    struct Unpark(thread::Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn next_event(writer: &Writer, timeout: Duration) -> Option<StoreEvent> {
        let waker = Arc::new(Unpark(thread::current())).into();
        let mut cx = Context::from_waker(&waker);
        let mut event = pin!(writer.next_event());
        let give_up = Instant::now() + timeout;
        loop {
            if let Poll::Ready(event) = event.as_mut().poll(&mut cx) {
                return event;
            }
            let wait = give_up.checked_duration_since(Instant::now())?;
            thread::park_timeout(wait);
        }
    }

    #[test]
    fn renames_in_one_window_commit_once_with_the_last_title() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let commits = writer.observe_commits();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());

        let id = library.create_space(Layout::Pages, Timestamp::now());
        for i in 0..500 {
            library.rename_space(id, &format!("Title {i}"), Timestamp::now());
        }
        writer.flush(Duration::from_secs(2)).unwrap();

        assert_eq!(
            commits.try_iter().count(),
            1,
            "the create and 500 renames commit once"
        );
        drop((library, writer));
        let (_, snapshot) = crate::start(path).wait().unwrap();
        let titles: Vec<_> = snapshot
            .spaces
            .iter()
            .filter(|s| !s.is_inbox())
            .map(|s| s.title().map(|t| t.as_str().to_owned()))
            .collect();
        assert_eq!(
            titles,
            vec![Some("Title 499".to_owned())],
            "the last title is stored"
        );
    }

    #[test]
    fn a_removed_note_takes_its_pending_rows_and_later_ones_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        writer.set_window(Duration::from_secs(3600));
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let gone = library.create_space(Layout::Pages, Timestamp::now());
        let kept = library.create_space(Layout::Pages, Timestamp::now());
        writer.flush(Duration::from_secs(2)).unwrap();

        // A row for the note waits in the batch when it is removed, and
        // another arrives after. Written after the delete, either would fail
        // the deferred foreign key and every retry of the batch.
        let mut sink = writer.clone();
        let row = |last| Change::Block(block(gone, last, BlockKind::Paragraph, "x", &[]));
        sink.persist(vec![row(1)]);
        sink.persist(vec![Change::SpaceRemoved { id: gone }]);
        sink.persist(vec![row(2)]);
        writer.flush(Duration::from_secs(2)).unwrap();
        library.rename_space(kept, "Still saving", Timestamp::now());
        writer.flush(Duration::from_secs(2)).unwrap();

        drop((library, sink, writer));
        let (_, snapshot) = crate::start(path).wait().unwrap();
        assert!(snapshot.spaces.iter().all(|s| s.id() != gone));
        let kept = snapshot.spaces.iter().find(|s| s.id() == kept).unwrap();
        assert_eq!(kept.title().map(|t| t.as_str()), Some("Still saving"));
    }

    #[test]
    fn steady_changes_never_postpone_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let (writer, snapshot) = crate::start(dir.path().join("flumen.db")).wait().unwrap();
        // Long beside scheduling noise. A deadline that each change moved
        // would hold the first change for all six windows of edits.
        let window = Duration::from_millis(500);
        writer.set_window(window);
        let observed = writer.observe_commits();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());

        let id = library.create_space(Layout::Pages, Timestamp::now());
        let mut sent = vec![Instant::now()];
        let began = Instant::now();
        let mut n = 0;
        while began.elapsed() < window * 6 {
            thread::sleep(Duration::from_millis(20));
            n += 1;
            library.rename_space(id, &format!("Draft {n}"), Timestamp::now());
            sent.push(Instant::now());
        }
        let last = *sent.last().unwrap();
        let mut commits: Vec<Instant> = vec![];
        while commits.last().is_none_or(|at| *at < last) {
            match observed.recv_timeout(Duration::from_secs(10)) {
                Ok(commit) => commits.push(commit.at),
                Err(_) => break,
            }
        }

        assert!(
            commits.len() >= 4,
            "six windows of edits commit repeatedly, got {} commits",
            commits.len()
        );
        for (i, at) in sent.iter().enumerate() {
            let next = commits.iter().find(|c| *c >= at).copied();
            let waited = next.map(|c| c - *at);
            assert!(
                waited.is_some_and(|w| w <= window * 2),
                "change {i} committed within two windows, waited {waited:?}"
            );
        }
    }

    #[test]
    fn the_committed_count_reaches_a_batch_once_its_commit_has_ended() {
        let dir = tempfile::tempdir().unwrap();
        let (writer, snapshot) = crate::start(dir.path().join("flumen.db")).wait().unwrap();
        writer.set_window(Duration::from_secs(3600));
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Pages, Timestamp::now());
        let mut sink = writer.clone();
        let mut put = |last: u8| {
            sink.persist(vec![Change::Block(block(
                space,
                last,
                BlockKind::Paragraph,
                "text",
                &[],
            ))])
        };
        let counts = || (writer.batches_sent(), writer.batches_committed());

        put(1);
        put(2);
        assert_eq!(counts(), (3, 0), "the three batches wait for the window");
        writer.flush(Duration::from_secs(5)).unwrap();
        assert_eq!(counts(), (3, 3), "one commit holds all three");

        writer.fail_next_commits(1);
        put(3);
        assert!(writer.flush(Duration::from_secs(5)).is_err());
        assert_eq!(counts(), (4, 3), "a failed commit counts nothing");
        writer.flush(Duration::from_secs(5)).unwrap();
        assert_eq!(counts(), (4, 4), "the retry counts the kept batch");
        drop((library, writer));
    }

    fn block(space: SpaceId, last: u8, kind: BlockKind, text: &str, spans: &[MarkSpan]) -> Block {
        let mut id = [0u8; 16];
        id[15] = last;
        Block::from_stored(
            BlockId::from_bytes(&id).unwrap(),
            space,
            None,
            OrderKey::from_bytes(vec![last]).unwrap(),
            kind,
            text.into(),
            Marks::from_spans(text, spans).unwrap(),
            None,
        )
        .unwrap()
    }

    type BlockRow = (u8, Vec<u8>, String, i64, String, String);

    fn block_rows(path: &std::path::Path) -> Vec<BlockRow> {
        let conn = Connection::open(path).unwrap();
        let mut stmt = conn
            .prepare("SELECT id, ord, kind, done, text, marks FROM block ORDER BY ord")
            .unwrap();
        stmt.query_map([], |row| {
            let id: Vec<u8> = row.get(0)?;
            Ok((
                id[15],
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    #[test]
    fn block_rows_upsert_and_a_remove_coalesces_with_a_restore() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Pages, Timestamp::now());
        let mut sink = writer.clone();
        let heading = BlockKind::Heading(HeadingLevel::Two);
        let marks = [
            MarkSpan {
                start: 0,
                end: 5,
                mark: Mark::Bold,
            },
            MarkSpan {
                start: 3,
                end: 9,
                mark: Mark::Italic,
            },
        ];

        sink.persist(vec![
            Change::Block(block(space, 1, BlockKind::Paragraph, "draft", &[])),
            Change::Block(block(
                space,
                2,
                BlockKind::Check { done: true },
                "Done",
                &[],
            )),
            Change::Block(block(
                space,
                3,
                BlockKind::Code(flumen_model::CodeLang::Plain),
                "a
b",
                &[],
            )),
        ]);
        writer.flush(Duration::from_secs(2)).unwrap();
        sink.persist(vec![Change::BlockRemoved {
            space,
            id: block(space, 1, BlockKind::Paragraph, "", &[]).id(),
        }]);
        sink.persist(vec![Change::Block(block(
            space,
            1,
            heading,
            "Hello wörld",
            &marks,
        ))]);
        sink.persist(vec![Change::Block(block(
            space,
            4,
            BlockKind::Numbered,
            "gone",
            &[],
        ))]);
        sink.persist(vec![Change::BlockRemoved {
            space,
            id: block(space, 4, BlockKind::Numbered, "", &[]).id(),
        }]);
        writer.flush(Duration::from_secs(2)).unwrap();
        drop((library, sink, writer));

        assert_eq!(
            block_rows(&path),
            vec![
                (
                    1,
                    vec![1],
                    "h2".into(),
                    0,
                    "Hello wörld".into(),
                    "b0-5 i3-9".into()
                ),
                (2, vec![2], "check".into(), 1, "Done".into(), "".into()),
                (
                    3,
                    vec![3],
                    "code".into(),
                    0,
                    "a
b"
                    .into(),
                    "".into()
                ),
            ],
            "the restore wins over the remove, and the later remove wins over the insert"
        );
    }

    fn stroke(space: SpaceId, last: u8, anchor: InkAnchor, seq: u64) -> Stroke {
        let mut id = [0u8; 16];
        id[0] = 0x5e;
        id[15] = last;
        Stroke::from_stored(
            StrokeId::from_bytes(&id).unwrap(),
            space,
            anchor,
            InkWidth::Medium,
            InkColor::Blue,
            seq,
            vec![[0.5, -1.25], [3.0, 4.0]],
        )
        .unwrap()
    }

    #[test]
    fn strokes_follow_a_block_removed_in_the_same_batch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Pages, Timestamp::now());
        let mut sink = writer.clone();
        let (first, second) = (
            block(space, 1, BlockKind::Paragraph, "ab", &[]),
            block(space, 2, BlockKind::Paragraph, "cd", &[]),
        );
        let circle = InkAnchor::Text {
            block: second.id(),
            at: 1,
        };
        let arrow = InkAnchor::Margin {
            block: first.id(),
            at: 0,
        };
        sink.persist(vec![
            Change::Block(first.clone()),
            Change::Block(second.clone()),
            Change::Stroke(stroke(space, 1, circle, 0)),
            Change::Stroke(stroke(space, 2, arrow, 1)),
        ]);
        writer.flush(Duration::from_secs(2)).unwrap();

        let merged = InkAnchor::Text {
            block: first.id(),
            at: 3,
        };
        sink.persist(vec![
            Change::BlockRemoved {
                space,
                id: second.id(),
            },
            Change::Block(block(space, 1, BlockKind::Paragraph, "abcd", &[])),
            Change::Stroke(stroke(space, 1, merged, 0)),
        ]);
        sink.persist(vec![Change::StrokeRemoved {
            space,
            id: stroke(space, 2, arrow, 1).id(),
        }]);
        sink.persist(vec![Change::Stroke(stroke(space, 2, arrow, 1))]);
        assert_eq!(
            writer.flush(Duration::from_secs(2)),
            Ok(()),
            "the block goes and its stroke moves in one commit"
        );

        sink.persist(vec![Change::BlockRemoved {
            space,
            id: first.id(),
        }]);
        assert_eq!(
            writer.flush(Duration::from_secs(2)),
            Err(crate::FlushError::Failed {
                reason: "FOREIGN KEY constraint failed".into()
            }),
            "removing a block that still holds strokes doesn't commit"
        );
        drop((library, sink, writer));

        let document =
            load_document(&Connection::open(&path).unwrap(), space, Layout::Pages).unwrap();
        let texts: Vec<&str> = document.iter().map(|(b, _)| b.text()).collect();
        assert_eq!(texts, ["abcd"], "the merged block is stored");
        assert_eq!(
            document.strokes().cloned().collect::<Vec<_>>(),
            vec![stroke(space, 1, merged, 0), stroke(space, 2, arrow, 1)],
            "the moved stroke and the restored one come back field by field"
        );
    }

    fn textbox(space: SpaceId, last: u8, origin: [f32; 2], width: f32, seq: u64) -> TextBox {
        let mut id = [0u8; 16];
        id[0] = 0xb0;
        id[15] = last;
        TextBox::from_stored(BoxId::from_bytes(&id).unwrap(), space, origin, width, seq).unwrap()
    }

    fn boxed(space: SpaceId, last: u8, textbox: &TextBox, text: &str) -> Block {
        let mut id = [0u8; 16];
        id[15] = last;
        Block::from_stored(
            BlockId::from_bytes(&id).unwrap(),
            space,
            Some(textbox.id()),
            OrderKey::from_bytes(vec![last]).unwrap(),
            BlockKind::Paragraph,
            text.into(),
            Marks::from_spans(text, &[]).unwrap(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_change_the_database_refuses_is_left_out_and_the_rest_still_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let a = library.create_space(Layout::Canvas, Timestamp::now());
        let b = library.create_space(Layout::Canvas, Timestamp::now());
        let mut sink = writer.clone();
        let theirs = textbox(a, 1, [0.0, 0.0], 320.0, 0);
        sink.persist(vec![Change::TextBox(theirs.clone())]);
        writer.flush(Duration::from_secs(2)).unwrap();

        // A block of b's in a's box: the database's trigger refuses it, and
        // no retry can change that.
        let mine = textbox(b, 2, [0.0, 0.0], 320.0, 0);
        sink.persist(vec![
            Change::Block(boxed(b, 1, &theirs, "refused")),
            Change::TextBox(mine.clone()),
            Change::Block(boxed(b, 2, &mine, "kept")),
        ]);
        assert_eq!(writer.flush(Duration::from_secs(2)), Ok(()));
        let later = textbox(b, 3, [9.0, 9.0], 100.0, 1);
        sink.persist(vec![
            Change::TextBox(later.clone()),
            Change::Block(boxed(b, 3, &later, "later")),
        ]);
        assert_eq!(
            writer.flush(Duration::from_secs(2)),
            Ok(()),
            "a later change isn't held back behind the refused one"
        );
        drop((library, sink, writer));

        let conn = Connection::open(&path).unwrap();
        let texts: Vec<String> = conn
            .prepare("SELECT text FROM block WHERE space = ?1 ORDER BY ord")
            .unwrap()
            .query_map([b.to_bytes()], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(texts, ["kept", "later"]);
    }

    #[test]
    fn boxes_commit_before_the_blocks_that_name_them_and_load_as_a_canvas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Canvas, Timestamp::now());
        let mut sink = writer.clone();
        let (first, second) = (
            textbox(space, 1, [-12.5, 40.0], 320.0, 0),
            textbox(space, 2, [600.0, 0.25], 80.0, 1),
        );
        let gone = textbox(space, 3, [0.0, 0.0], 320.0, 2);

        sink.persist(vec![
            Change::Block(boxed(space, 1, &first, "one")),
            Change::Block(boxed(space, 2, &first, "two")),
            Change::Block(boxed(space, 3, &second, "three")),
            Change::Block(boxed(space, 4, &gone, "gone")),
            Change::TextBox(first.clone()),
            Change::TextBox(second.clone()),
            Change::TextBox(gone.clone()),
        ]);
        assert_eq!(
            writer.flush(Duration::from_secs(2)),
            Ok(()),
            "blocks sent before their boxes still commit"
        );
        let moved = textbox(space, 1, [5.0, -7.75], 400.0, 0);
        sink.persist(vec![
            Change::TextBox(moved.clone()),
            Change::BlockRemoved {
                space,
                id: boxed(space, 4, &gone, "").id(),
            },
            Change::TextBoxRemoved {
                space,
                id: gone.id(),
            },
        ]);
        writer.flush(Duration::from_secs(2)).unwrap();
        drop((library, sink, writer));

        let conn = Connection::open(&path).unwrap();
        let document = load_document(&conn, space, Layout::Canvas).unwrap();
        assert_eq!(
            document.boxes().cloned().collect::<Vec<_>>(),
            vec![moved.clone(), second.clone()],
            "the moved box and the untouched one come back field by field"
        );
        let blocks: Vec<(Option<BoxId>, &str)> = document
            .iter()
            .map(|(b, _)| (b.textbox(), b.text()))
            .collect();
        assert_eq!(
            blocks,
            vec![
                (Some(moved.id()), "one"),
                (Some(moved.id()), "two"),
                (Some(second.id()), "three"),
            ],
            "each block keeps its box"
        );
        assert_eq!(
            load_document(&conn, space, Layout::Pages).map(|_| ()),
            Err(format!(
                "document {space}: BlockInBoxOnPages({})",
                boxed(space, 1, &first, "").id()
            )),
            "the same rows aren't a Pages document"
        );
    }

    #[test]
    fn a_load_sees_its_spaces_rows_still_waiting_for_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Canvas, Timestamp::now());
        writer.flush(Duration::from_secs(2)).unwrap();
        let mut sink = writer.clone();
        let only = textbox(space, 1, [0.0, 0.0], 320.0, 0);
        // Sent, and not yet committed: the autosave window is still open.
        sink.persist(vec![
            Change::Block(boxed(space, 1, &only, "pending")),
            Change::TextBox(only.clone()),
        ]);
        let document = writer
            .load_document_within(space, Layout::Canvas, Duration::from_secs(2))
            .expect("the load answers")
            .unwrap();
        let texts: Vec<&str> = document.iter().map(|(b, _)| b.text()).collect();
        assert_eq!(texts, ["pending"], "the load holds the rows sent before it");
        drop((library, sink, writer));
    }

    #[test]
    fn a_stroke_moves_between_text_and_canvas_anchors_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Canvas, Timestamp::now());
        let mut sink = writer.clone();
        let note = textbox(space, 1, [0.0, 0.0], 320.0, 0);
        let block = boxed(space, 1, &note, "circled");
        let on_text = InkAnchor::Text {
            block: block.id(),
            at: 2,
        };
        let on_canvas = InkAnchor::Canvas {
            origin: [-1250.75, 3.5],
        };
        sink.persist(vec![
            Change::TextBox(note),
            Change::Block(block.clone()),
            Change::Stroke(stroke(space, 1, on_text, 0)),
            Change::Stroke(stroke(space, 2, on_canvas, 1)),
        ]);
        writer.flush(Duration::from_secs(2)).unwrap();
        drop((library, sink, writer));
        let load = || {
            load_document(&Connection::open(&path).unwrap(), space, Layout::Canvas)
                .unwrap()
                .strokes()
                .map(Stroke::anchor)
                .collect::<Vec<_>>()
        };
        assert_eq!(load(), vec![on_text, on_canvas], "both kinds are stored");

        let (writer, _) = crate::start(path.clone()).wait().unwrap();
        let mut sink = writer.clone();
        sink.persist(vec![
            Change::Stroke(stroke(space, 1, on_canvas, 0)),
            Change::Stroke(stroke(space, 2, on_text, 1)),
        ]);
        assert_eq!(
            writer.flush(Duration::from_secs(2)),
            Ok(()),
            "an update swaps the block for an origin and back"
        );
        drop((sink, writer));
        assert_eq!(
            load(),
            vec![on_canvas, on_text],
            "each takes the other's anchor"
        );
    }

    #[test]
    fn a_failing_commit_reports_once_retries_and_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        writer.fail_next_commits(2);
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());

        let id = library.create_space(Layout::Canvas, Timestamp::now());
        library.rename_space(id, "Kept", Timestamp::now());

        assert_eq!(
            next_event(&writer, Duration::from_secs(2)),
            Some(StoreEvent::SaveFailing {
                reason: "injected test fault".into()
            }),
            "the first failure is reported"
        );
        assert_eq!(
            next_event(&writer, Duration::from_secs(6)),
            Some(StoreEvent::SaveRecovered),
            "the second failure is silent and the third try recovers"
        );
        drop((library, writer));
        let (_, snapshot) = crate::start(path).wait().unwrap();
        let stored: Vec<_> = snapshot
            .spaces
            .iter()
            .filter(|s| !s.is_inbox())
            .map(|s| (s.id(), s.layout(), s.title().map(|t| t.as_str().to_owned())))
            .collect();
        assert_eq!(
            stored,
            vec![(id, Layout::Canvas, Some("Kept".to_owned()))],
            "the kept batch reached the disk"
        );
    }

    #[test]
    fn commit_now_commits_what_is_pending_without_waiting_for_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        // With an hour's window, no commit below can be the window's.
        writer.set_window(Duration::from_secs(3600));
        let commits = writer.observe_commits();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Pages, Timestamp::now());
        let mut sink = writer.clone();
        let quiet = Duration::from_millis(300);

        sink.persist(vec![Change::Block(block(
            space,
            1,
            BlockKind::Paragraph,
            "first",
            &[],
        ))]);
        assert_eq!(
            commits.recv_timeout(quiet).map(|c| c.blocks.len()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "a change alone waits for the window"
        );

        sink.commit_now();
        let first = block(space, 1, BlockKind::Paragraph, "", &[]).id();
        assert_eq!(
            commits
                .recv_timeout(Duration::from_secs(5))
                .map(|c| c.blocks),
            Ok(vec![first]),
            "commit now writes the pending change, an hour before the deadline"
        );

        sink.commit_now();
        assert_eq!(
            commits.recv_timeout(quiet).map(|c| c.blocks.len()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "with nothing pending it commits nothing, by the one check every commit makes"
        );

        writer.fail_next_commits(1);
        sink.persist(vec![Change::Block(block(
            space,
            2,
            BlockKind::Paragraph,
            "second",
            &[],
        ))]);
        sink.commit_now();
        assert_eq!(
            next_event(&writer, Duration::from_secs(5)),
            Some(StoreEvent::SaveFailing {
                reason: "injected test fault".into()
            }),
            "a failed commit now is reported like any other"
        );
        sink.commit_now();
        assert_eq!(
            commits.recv_timeout(quiet).map(|c| c.blocks.len()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "while it is failing, another commit now doesn't cut the backoff short"
        );
        let second = block(space, 2, BlockKind::Paragraph, "", &[]).id();
        assert_eq!(
            commits
                .recv_timeout(Duration::from_secs(5))
                .map(|c| c.blocks),
            Ok(vec![second]),
            "the retry after the backoff writes it"
        );
        drop((library, sink, writer));

        assert_eq!(
            block_rows(&path)
                .into_iter()
                .map(|row| row.4)
                .collect::<Vec<_>>(),
            vec!["first".to_owned(), "second".to_owned()],
            "both blocks are in the file"
        );
    }

    #[test]
    fn a_capture_is_in_the_file_long_before_the_window_would_have_saved_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        writer.flush(Duration::from_secs(2)).unwrap();
        let commits = writer.observe_commits();

        let mut waited = vec![];
        let mut took = vec![];
        for n in 0..200 {
            let sent = Instant::now();
            library.capture(
                &format!("capture {n}"),
                CaptureFrom::Draft,
                Timestamp::from_millis(1_000 * (n + 1)),
            );
            let commit = commits
                .recv_timeout(Duration::from_secs(2))
                .expect("each capture commits by itself");
            assert_eq!(commit.blocks.len(), 1, "capture {n} is the commit");
            waited.push(commit.at.duration_since(sent));
            took.push(commit.took);
        }
        drop((library, writer));

        waited.sort();
        took.sort();
        eprintln!(
            "capture to committed n=200 p50={:?} p99={:?} max={:?}, of which the commit p50={:?} p99={:?} max={:?}",
            waited[99], waited[197], waited[199], took[99], took[197], took[199]
        );
        assert!(
            waited[99] < AUTOSAVE_WINDOW / 10,
            "the median capture is committed in a tenth of the window, took {:?}",
            waited[99]
        );
        assert_eq!(
            block_rows(&path).len(),
            200,
            "every capture is a row in the file"
        );
    }

    /// The round trip of each capture, from the call to the end of its
    /// commit: 20,000 in one unbroken run, 20,000 in bursts of 500 with a
    /// pause after each, which write more between two pauses than SQLite
    /// lets the WAL hold, and 2,000 in bursts of 50, which don't. Run it
    /// alone:
    /// `cargo test -p flumen-store --release probe_ -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn probe_the_tail_of_a_capture_commit() {
        let pause = Duration::from_millis(1_300);
        for (name, count, burst, pause) in [
            ("unbroken", 20_000, 20_000, Duration::ZERO),
            ("bursts of 500", 20_000, 500, pause),
            ("bursts of 50", 2_000, 50, pause),
        ] {
            for round in 0..3 {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("flumen.db");
                let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
                let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
                writer.flush(Duration::from_secs(2)).unwrap();
                let mut trips = vec![];
                let mut after_pause = vec![];
                let mut wal = 0;
                for n in 0..count as i64 {
                    let sent = Instant::now();
                    library.capture(
                        &format!("capture {n}"),
                        CaptureFrom::Draft,
                        Timestamp::from_millis(1_000 + n),
                    );
                    writer.flush(Duration::from_secs(10)).unwrap();
                    trips.push(sent.elapsed());
                    if n > 0 && n % burst == 0 && !pause.is_zero() {
                        after_pause.push(sent.elapsed());
                    }
                    if (n + 1) % burst == 0 {
                        wal = wal.max(wal_len(&path));
                        thread::sleep(pause);
                    }
                }
                drop((library, writer));
                assert_eq!(block_rows(&path).len(), count, "every capture is stored");
                trips.sort();
                after_pause.sort();
                let at = |per_mille: usize| trips[(count * per_mille / 1000).min(count - 1)];
                let over = trips
                    .iter()
                    .filter(|trip| **trip > Duration::from_millis(5))
                    .count();
                eprintln!(
                    "{name} round {round}: n={count} p50={:?} p99={:?} p99.9={:?} max={:?} over-5ms={over} largest-wal={wal} first-after-pause n={} p50={:?} max={:?}",
                    at(500),
                    at(990),
                    at(999),
                    at(1000),
                    after_pause.len(),
                    after_pause.get(after_pause.len() / 2),
                    after_pause.last(),
                );
            }
        }
    }

    fn wal_len(path: &std::path::Path) -> u64 {
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        std::fs::metadata(wal).map_or(0, |file| file.len())
    }

    #[test]
    fn the_wal_is_checkpointed_when_the_writer_is_idle_and_by_its_size_when_it_never_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        writer.set_idle(Duration::from_millis(30));
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Pages, Timestamp::now());
        let mut sink = writer.clone();
        let page = "x".repeat(4_000);
        let mut write = |n: u32| {
            sink.persist(vec![Change::Block(block(
                space,
                (n % 200) as u8 + 1,
                BlockKind::Paragraph,
                &page,
                &[],
            ))]);
            writer.flush(Duration::from_secs(5)).unwrap();
        };

        // The file's length is the most the WAL ever held, so a length
        // that stays short proves the WAL did.
        let mut after_each_round = vec![];
        for round in 0..12 {
            for n in 0..40 {
                write(round * 40 + n);
            }
            thread::sleep(Duration::from_millis(150));
            after_each_round.push(wal_len(&path));
        }
        let first = after_each_round[0];
        assert!(
            first > 40 * 4_000,
            "a round writes more than its 40 texts into the WAL, wrote {first}"
        );
        // A busy PC can delay one gap's checkpoint past the gap, which joins
        // two rounds.
        assert!(
            after_each_round.iter().all(|len| *len < 3 * first),
            "twelve rounds with an idle gap after each leave the WAL the length of one or \
             two, not of twelve: {after_each_round:?}"
        );

        // A pause in this thread can't checkpoint the WAL early.
        writer.set_idle(Duration::from_secs(3_600));
        let bound = u64::from(crate::open::WAL_AUTOCHECKPOINT_PAGES) * 4_096;
        for n in 0..6_000 {
            write(n);
        }
        let longest = wal_len(&path);
        assert!(
            (bound..bound * 3 / 2).contains(&longest),
            "of 6,000 commits of 4,000 bytes with no idle gap, 24 MB or more, the WAL never \
             held much over the {bound} bytes that SQLite checkpoints at: {longest}"
        );
        drop((library, sink, writer));

        let mut wal = path.clone().into_os_string();
        wal.push("-wal");
        assert!(
            !std::path::Path::new(&wal).exists(),
            "closing the file checkpoints the rest and removes the WAL"
        );
        assert_eq!(
            block_rows(&path).len(),
            200,
            "and every block is in the file"
        );
    }

    /// How many Spaces the database file at `path` holds by itself, with
    /// whatever WAL lies beside it left out.
    fn spaces_without_the_wal(path: &std::path::Path) -> i64 {
        let alone = tempfile::tempdir().unwrap();
        let copy = alone.path().join("flumen.db");
        std::fs::copy(path, &copy).unwrap();
        let conn = rusqlite::Connection::open(&copy).unwrap();
        conn.query_row("SELECT count(*) FROM space", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_wal_left_by_a_kill_is_copied_in_at_the_next_launch() {
        let first = tempfile::tempdir().unwrap();
        let path = first.path().join("flumen.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        writer.set_idle(Duration::from_secs(3_600));
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        library.create_space(Layout::Pages, Timestamp::now());
        writer.flush(Duration::from_secs(5)).unwrap();

        // What a kill would leave: the file and its WAL as they are now.
        let killed = tempfile::tempdir().unwrap();
        let left = killed.path().join("flumen.db");
        std::fs::copy(&path, &left).unwrap();
        std::fs::copy(
            first.path().join("flumen.db-wal"),
            killed.path().join("flumen.db-wal"),
        )
        .unwrap();
        assert_eq!(
            spaces_without_the_wal(&left),
            1,
            "the new Space is only in the WAL, and the file holds the Inbox alone"
        );

        let (again, snapshot) = crate::start(left.clone()).wait().unwrap();
        again.set_idle(Duration::from_secs(3_600));
        assert_eq!(snapshot.spaces.len(), 2, "the launch reads the WAL");
        again.flush(Duration::from_secs(5)).unwrap();
        assert_eq!(
            spaces_without_the_wal(&left),
            2,
            "with no commit and no idle second, the launch has copied the WAL into the file"
        );
        drop((library, writer, again));
    }

    fn removal(space: SpaceId, batch: u16, item: u8) -> Change {
        let mut id = [0u8; 16];
        id[..2].copy_from_slice(&batch.to_be_bytes());
        id[2] = item;
        Change::BlockRemoved {
            space,
            id: BlockId::from_bytes(&id).unwrap(),
        }
    }

    #[test]
    fn a_batch_never_splits_across_commits() {
        let dir = tempfile::tempdir().unwrap();
        let (writer, snapshot) = crate::start(dir.path().join("flumen.db")).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Pages, Timestamp::now());
        writer.flush(Duration::from_secs(2)).unwrap();
        let commits = writer.observe_commits();
        let mut sink = writer.clone();

        for batch in 0..400u16 {
            sink.persist((0..5).map(|item| removal(space, batch, item)).collect());
            if batch % 10 == 0 {
                thread::sleep(Duration::from_millis(30));
            }
        }
        writer.flush(Duration::from_secs(2)).unwrap();

        let commits: Vec<Committed> = commits.try_iter().collect();
        assert!(
            commits.len() >= 5,
            "the deadline passed between batches, {} commits",
            commits.len()
        );
        let landed: HashMap<BlockId, usize> = commits
            .iter()
            .enumerate()
            .flat_map(|(n, commit)| commit.blocks.iter().map(move |id| (*id, n)))
            .collect();
        for batch in 0..400u16 {
            let commits: HashSet<Option<usize>> = (0..5)
                .map(|item| match removal(space, batch, item) {
                    Change::BlockRemoved { id, .. } => landed.get(&id).copied(),
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(
                commits.len(),
                1,
                "batch {batch} landed in one commit: {commits:?}"
            );
            assert!(!commits.contains(&None), "batch {batch} was committed");
        }
    }

    #[test]
    #[ignore = "a timing check: beside the other tests, or a build, it measures the load; scripts/check.ps1 runs it alone"]
    fn keystroke_commits_take_under_a_millisecond_at_p99() {
        // The backup tests write zips to disk; measuring commit latency
        // beside them would make this budget flaky.
        let _exclusive = crate::test_lock::exclusive();
        let dir = tempfile::tempdir().unwrap();
        let (writer, snapshot) = crate::start(dir.path().join("flumen.db")).wait().unwrap();
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let space = library.create_space(Layout::Pages, Timestamp::now());
        sample::write_document(&mut library, space, 20);
        writer.flush(Duration::from_secs(5)).unwrap();
        let commits = writer.observe_commits();

        let document = library.document(space).unwrap();
        let middle = document.get(100).unwrap();
        let mut caret = flumen_model::Point {
            block: middle.id(),
            offset: middle.text().len() as u32,
        };
        // Other test binaries, and builds, share the machine under `cargo
        // test`, and a burst of their work can push a few commits of one
        // round past the budget. A slower commit path is slow in every
        // round, so the budget holds when any of three rounds keeps it.
        let mut rounds = vec![];
        for _ in 0..3 {
            for n in 0..1000 {
                let c = if n % 6 == 5 { " " } else { "e" };
                let range = library
                    .document(space)
                    .unwrap()
                    .range(caret, caret)
                    .unwrap();
                let edit = flumen_model::Edit::Insert {
                    range,
                    text: c.into(),
                    marks: flumen_model::MarkSet::EMPTY,
                    by: flumen_model::InsertBy::Typing,
                };
                caret = library
                    .edit(
                        space,
                        flumen_model::Selection::caret(caret).into(),
                        edit,
                        Timestamp::now(),
                    )
                    .and_then(|after| after.text())
                    .unwrap()
                    .head;
                writer.flush(Duration::from_secs(2)).unwrap();
            }
            let mut took: Vec<Duration> = commits.try_iter().map(|c| c.took).collect();
            assert_eq!(took.len(), 1000, "one commit per keystroke");
            took.sort();
            let (p50, p99, max) = (took[499], took[989], took[999]);
            eprintln!("keystroke commit n=1000 p50={p50:?} p99={p99:?} max={max:?}");
            rounds.push((p50, p99, max));
            if p99 <= Duration::from_millis(1) {
                return;
            }
        }
        panic!("p99 is past the 1 ms budget in every round (p50, p99, max): {rounds:?}");
    }
}
