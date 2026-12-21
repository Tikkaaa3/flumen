//! SQLite storage for Flumen. One thread opens the file, loads it, and then
//! owns every write. No `rusqlite` type crosses this crate's boundary.

#[cfg(test)]
mod ai_versions_tests;
mod backup;
#[cfg(test)]
mod connections_tests;
pub mod export;
mod images;
mod inbox_split;
#[cfg(test)]
mod inbox_split_tests;
mod legacy;
mod migrate;
#[cfg(test)]
mod migrate_walk_tests;
#[cfg(test)]
mod notes_tests;
mod open;
mod pdfs;
#[cfg(test)]
mod pdfs_tests;
mod rows;
mod search;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod style_tests;
#[cfg(test)]
mod tags_tests;
#[cfg(test)]
mod test_lock;
mod versions;
#[cfg(test)]
mod versions_tests;
mod writer;

use std::collections::{BTreeSet, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use std::future::Future;

use flumen_model::{Change, Document, Layout, Persist, Snapshot, SpaceId, Timestamp, VersionCard};

pub use backup::{
    BackupError, BackupSummary, RestoreError, RestoreInfo, cancel_restore, default_backup_name,
    finish_pending_restore, has_pending_restore, prepare_restore, read_backup_info, restart_self,
};
pub use export::{
    canvas_files_dir, export_canvas, export_markdown, files_dir, write_atomic,
    write_atomic_through_link, write_markdown,
};
pub use flumen_model::AiAuthor;
pub use flumen_model::export::sniff_ext;
pub use images::{
    ImageStore, MAX_DECODED_BYTES, MAX_PIXELS, MAX_SIDE, PutError, png_from_bmp, read_image_file,
    too_large,
};
pub use legacy::{DB_FILE, LEGACY_DB_FILE, Renamed, database_path};
pub use pdfs::{PdfStore, folder_size, hash_bytes};
pub use search::{
    Hit, HitAt, More, Run, SearchError, Snippet, TextHit, TypingTag, in_word, query_words,
    tag_term, typing_tag, unspaced_script,
};
use search::{Parsed, Query};
pub use versions::{AI_COALESCE_MS, AI_NAME_MAX, HISTORY_CAP, VersionId, VersionInfo};
use writer::Msg;

/// The longest a change waits in memory before its commit starts. A killed
/// process loses at most the changes made in the last window, and none
/// that `Persist::commit_now` followed and whose commit had ended.
pub const AUTOSAVE_WINDOW: Duration = Duration::from_millis(100);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum StoreEvent {
    /// A commit failed. The changes stay in memory and retry with backoff.
    SaveFailing { reason: String },
    /// A retry succeeded after `SaveFailing`. Nothing was lost.
    SaveRecovered,
    /// The storage thread ended. Nothing after this is saved.
    Stopped,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum OpenError {
    /// Another Flumen process has the file open.
    InUse,
    /// A newer Flumen wrote the file. It is left untouched.
    TooNew { found: u32, supported: u32 },
    /// The file holds data this version can't read.
    Corrupt { reason: String },
    /// The folder or file can't be opened or written.
    Io { reason: String },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LoadError {
    /// A stored block doesn't parse. The reason names it.
    Corrupt {
        reason: String,
    },
    Stopped,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FlushError {
    Timeout,
    Failed { reason: String },
    Stopped,
}

/// Spawns the storage thread, which opens, migrates, and loads the file
/// while the caller does other work. Returns at once.
pub fn start(db_path: PathBuf) -> Starting {
    let (inbox, messages) = mpsc::channel();
    let (event_sender, events) = async_channel::unbounded();
    let (ready_sender, ready) = mpsc::sync_channel(1);
    let batches = Arc::new(Batches::default());
    let counted = batches.clone();
    let thread = thread::Builder::new()
        .name("flumen-store".into())
        .spawn(move || {
            let _stopped = StoppedOnExit(event_sender.clone());
            match open::open_and_load(&db_path) {
                Ok((conn, snapshot)) => {
                    if ready_sender.send(Ok(snapshot)).is_ok() {
                        writer::run(conn, messages, event_sender, counted);
                    }
                }
                Err(error) => {
                    let _ = ready_sender.send(Err(error));
                }
            }
        })
        .expect("spawn the storage thread");
    Starting {
        ready,
        writer: Writer {
            inner: Arc::new(Inner {
                inbox: Some(inbox),
                events,
                thread: Some(thread),
                batches,
            }),
        },
    }
}

pub struct Starting {
    ready: mpsc::Receiver<Result<Snapshot, OpenError>>,
    writer: Writer,
}

impl Starting {
    /// Blocks until the file is loaded or has failed to open.
    pub fn wait(self) -> Result<(Writer, Snapshot), OpenError> {
        match self.ready.recv() {
            Ok(Ok(snapshot)) => Ok((self.writer, snapshot)),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(OpenError::Io {
                reason: "the storage thread stopped while opening".into(),
            }),
        }
    }
}

/// The handle to the storage thread. Sending a change never blocks. When the
/// last clone is dropped, the thread commits what is pending and closes the
/// file before the drop returns.
#[derive(Clone)]
pub struct Writer {
    inner: Arc<Inner>,
}

struct Inner {
    inbox: Option<mpsc::Sender<Msg>>,
    events: async_channel::Receiver<StoreEvent>,
    thread: Option<JoinHandle<()>>,
    batches: Arc<Batches>,
}

/// Shared by every handle and the storage thread.
#[derive(Default)]
pub(crate) struct Batches {
    sent: AtomicU64,
    committed: AtomicU64,
}

impl Batches {
    /// Called after each commit ends, with how many batches it held.
    pub(crate) fn committed(&self, count: u64) {
        self.committed.fetch_add(count, Ordering::Release);
    }
}

impl Writer {
    /// Makes the next `count` commits fail, as a failing drive would, and
    /// then saves work again. Only a `--replay` step calls it, to show
    /// what the app does while saves fail; nothing else in the app does.
    #[doc(hidden)]
    pub fn fail_next_commits_for_replay(&self, count: u32) {
        let _ = self.send(Msg::FailCommits(count));
    }

    /// Makes each commit take `by` longer, as a slow drive would, until it
    /// is called with zero. Only a `--replay` step calls it, to show what
    /// the app does when a save doesn't finish in time.
    #[doc(hidden)]
    pub fn slow_commits_for_replay(&self, by: Duration) {
        let _ = self.send(Msg::SlowCommits(by));
    }

    /// Commits everything sent before this call and waits up to `timeout`
    /// for the result. A timeout says nothing of whether the changes
    /// reached the file.
    pub fn flush(&self, timeout: Duration) -> Result<(), FlushError> {
        let (reply, result) = mpsc::sync_channel(1);
        self.send(Msg::Flush(reply))
            .map_err(|_| FlushError::Stopped)?;
        match result.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(reason)) => Err(FlushError::Failed { reason }),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(FlushError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(FlushError::Stopped),
        }
    }

    /// Like `load_document`, but waits up to `wait` for the document, for
    /// a save that must not go anywhere else while it loads. `None` when
    /// it took longer; the load still finishes, and its document is
    /// dropped.
    pub fn load_document_within(
        &self,
        space: SpaceId,
        layout: Layout,
        wait: Duration,
    ) -> Option<Result<Document, LoadError>> {
        let (reply, result) = async_channel::bounded(1);
        let sent = self.send(Msg::Load {
            space,
            layout,
            reply,
        });
        if sent.is_err() {
            return Some(Err(LoadError::Stopped));
        }
        let until = Instant::now() + wait;
        loop {
            match result.try_recv() {
                Ok(loaded) => return Some(loaded),
                Err(async_channel::TryRecvError::Closed) => return Some(Err(LoadError::Stopped)),
                Err(async_channel::TryRecvError::Empty) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(async_channel::TryRecvError::Empty) => return None,
            }
        }
    }

    /// Reads one Space's document, built for its `layout`, on the storage
    /// thread, after every batch sent before this call. Never blocks the
    /// caller.
    pub fn load_document(
        &self,
        space: SpaceId,
        layout: Layout,
    ) -> impl Future<Output = Result<Document, LoadError>> + 'static {
        let (reply, result) = async_channel::bounded(1);
        let sent = self
            .send(Msg::Load {
                space,
                layout,
                reply,
            })
            .is_ok();
        async move {
            if !sent {
                return Err(LoadError::Stopped);
            }
            result.recv().await.unwrap_or(Err(LoadError::Stopped))
        }
    }

    /// Finds Spaces whose title and blocks hold every typed word between
    /// them, and tasks whose title holds every word, each word as a word
    /// prefix, without regard to case or diacritics, best first, at most
    /// `limit`. A `#name` or `#"name"` term, where `""` inside the quotes is
    /// one `"`, keeps only Spaces that carry the tag with that key, and no
    /// tasks. Tags alone list every Space that carries them all, whatever
    /// `limit` is, most recently used first, each at its title with an
    /// empty snippet. A tag no tag's key matches is `SearchError::UnknownTag`.
    /// Runs on the storage thread after it commits every batch sent before
    /// this call. Text with no word and no tag finds nothing and never
    /// reaches the storage thread. A search whose future is dropped before
    /// the storage thread reaches it doesn't run. Never blocks the caller.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<Hit>, SearchError>> + 'static {
        self.search_more(query, limit, More::default())
    }

    /// `search`, with `more` of the blocks of its first Spaces after each.
    pub fn search_more(
        &self,
        query: &str,
        limit: usize,
        more: More,
    ) -> impl Future<Output = Result<Vec<Hit>, SearchError>> + 'static {
        let asked = match Query::parse(query) {
            _ if limit == 0 => Ok(None),
            Parsed::Nothing => Ok(None),
            Parsed::NoSuchTag(name) => Err(SearchError::UnknownTag { name }),
            Parsed::Query(query) => {
                let (reply, result) = async_channel::bounded(1);
                self.send(Msg::Search {
                    query,
                    limit,
                    more,
                    reply,
                })
                .map(|()| Some(result))
                .map_err(|_| SearchError::Stopped)
            }
        };
        async move {
            match asked? {
                None => Ok(vec![]),
                Some(result) => result.recv().await.unwrap_or(Err(SearchError::Stopped)),
            }
        }
    }

    /// The active notes, past `skip`, with a block or PDF page that holds
    /// every typed word, as `search` reads words and `#tags`, each at its
    /// best block or page with how many more hold the words, best first, at
    /// most `limit`. Titles and tasks are left out, and tags alone find
    /// nothing. Runs on the storage thread like `search` and never blocks
    /// the caller.
    pub fn search_text(
        &self,
        query: &str,
        limit: usize,
        skip: HashSet<SpaceId>,
    ) -> impl Future<Output = Result<Vec<TextHit>, SearchError>> + 'static {
        let asked = match Query::parse(query) {
            _ if limit == 0 => Ok(None),
            Parsed::Nothing => Ok(None),
            Parsed::NoSuchTag(name) => Err(SearchError::UnknownTag { name }),
            Parsed::Query(query) => {
                let (reply, result) = async_channel::bounded(1);
                self.send(Msg::SearchText {
                    query,
                    limit,
                    skip,
                    reply,
                })
                .map(|()| Some(result))
                .map_err(|_| SearchError::Stopped)
            }
        };
        async move {
            match asked? {
                None => Ok(vec![]),
                Some(result) => result.recv().await.unwrap_or(Err(SearchError::Stopped)),
            }
        }
    }

    /// How many batches `persist` has sent through this writer and its
    /// clones.
    pub fn batches_sent(&self) -> u64 {
        self.inner.batches.sent.load(Ordering::Acquire)
    }

    /// How many of the sent batches are in the file, counted in the order
    /// the storage thread received them. A `persist` that returned before
    /// `batches_sent` read `n` has its batch in the file, safe from a kill of
    /// the process, once this reaches `n`. No event marks it, so reading it
    /// wakes nothing.
    pub fn batches_committed(&self) -> u64 {
        self.inner.batches.committed.load(Ordering::Acquire)
    }

    /// The next save-health event. Pends while saves succeed. `None` once the
    /// thread has ended and its events are drained.
    pub async fn next_event(&self) -> Option<StoreEvent> {
        self.inner.events.recv().await.ok()
    }

    /// Commits pending batches and copies `flumen.db` on the storage thread
    /// (without `VACUUM`), then builds `zip_path` via a unique `.part` file +
    /// rename with `manifest.json`, `flumen.db` (deflated), and `images/<hash>`
    /// (stored) for each image a block names. The zip work runs on the calling
    /// thread after the storage thread finishes the copy, so typing isn't
    /// blocked while compressing. Refuses while a backup or restore already
    /// runs.
    pub fn backup(
        &self,
        data_dir: &Path,
        zip_path: &Path,
        created_at: Timestamp,
    ) -> Result<BackupSummary, BackupError> {
        let _job = backup::JobGuard::acquire("backup").ok_or(BackupError::Busy)?;
        // The list of Recent AI changes is read before the notes are copied,
        // on this thread, so it is never newer than the copy and typing never
        // waits for it. The backup holds these bytes, and stops if the list
        // on disk changed while the notes were copied: the copy may then hold
        // an AI edit the list doesn't.
        let ai_list = backup::read_ai_list(data_dir)?;
        #[cfg(test)]
        let _ = backup::inject::take(zip_path, backup::inject::Fault::AiEditBeforeCopy);
        let temp_db = backup::temp_db_path();
        // The copy runs on the storage thread, so its cleanup must be in place
        // before the message is sent. Every exit path then removes the file.
        let _temp_guard = backup::TempFileGuard(temp_db.clone());
        let (reply, result) = mpsc::sync_channel(1);
        self.send(Msg::Backup {
            dest: temp_db.clone(),
            reply,
        })
        .map_err(|_| BackupError::Stopped)?;
        let copy = result.recv().map_err(|_| BackupError::Stopped)??;
        if backup::read_ai_list(data_dir)? != ai_list {
            return Err(BackupError::AiChangesMoved);
        }
        backup::write_backup_zip(temp_db, copy, data_dir, zip_path, created_at, ai_list)
    }

    /// Deletes `<64 lowercase hex>` files in `<data_dir>/images` that no
    /// stored block names (blocks in trashed Spaces count as using their
    /// images), leaving other files alone. Queries the storage thread for the
    /// used hashes, then removes the unused files on the calling thread.
    pub fn remove_unused_images(&self, data_dir: &Path) -> (usize, u64) {
        let (reply, result) = mpsc::sync_channel(1);
        if self.send(Msg::UsedImages(reply)).is_err() {
            return (0, 0);
        }
        let Ok(Ok(mut used)) = result.recv() else {
            return (0, 0);
        };
        // A pinned version keeps the images it shows, as history does.
        let Ok(pinned) = pinned_images(&data_dir.join(PINNED_DIR)) else {
            return (0, 0);
        };
        used.extend(pinned);
        images::clean_unused_images(&data_dir.join("images"), &used)
    }

    /// Pins a version of each of `spaces` into `dir` once what was sent
    /// before is committed: a file each, holding the note's document and
    /// card as they are now, which nothing changes or thins, unlike note
    /// history. Gives each note's file name, for `read_pinned`; a note that
    /// holds nothing has none. Never blocks the caller.
    pub fn pin_versions(
        &self,
        dir: &Path,
        spaces: Vec<SpaceId>,
    ) -> impl Future<Output = Result<Vec<(SpaceId, String)>, String>> + 'static {
        let (reply, result) = async_channel::bounded(1);
        let sent = self
            .send(Msg::PinVersions {
                dir: dir.to_path_buf(),
                spaces,
                reply,
            })
            .is_ok();
        async move {
            if !sent {
                return Err("the storage thread stopped".into());
            }
            result
                .recv()
                .await
                .unwrap_or_else(|_| Err("the storage thread stopped".into()))
        }
    }

    /// The version of `space` pinned in the file at `path`, read back as
    /// `read_version_card` reads a version. Never blocks the caller.
    pub fn read_pinned(
        &self,
        path: &Path,
        space: SpaceId,
        layout: Layout,
    ) -> impl Future<Output = Result<(Document, Option<VersionCard>), String>> + 'static {
        let (reply, result) = async_channel::bounded(1);
        let sent = self
            .send(Msg::ReadPinned {
                path: path.to_path_buf(),
                space,
                layout,
                reply,
            })
            .is_ok();
        async move {
            if !sent {
                return Err("the storage thread stopped".into());
            }
            result
                .recv()
                .await
                .unwrap_or_else(|_| Err("the storage thread stopped".into()))
        }
    }

    /// Keeps a version of `space` once what was sent before is committed,
    /// when the note changed since its newest version. Nobody waits for it.
    /// Called as a note closes, and before a restore, an import, or an AI
    /// app changes it.
    pub fn keep_version(&self, space: SpaceId) {
        self.keep_version_by(space, None);
    }

    /// `keep_version`, naming the AI app whose change the note now holds.
    /// An AI app's write keeps `keep_version(space)` first, makes its
    /// change, then calls this with its author: messages are served in
    /// order, so this one reads the changed note. When the newest version
    /// is by the same app and model and under five minutes old, this one
    /// takes its place, so a burst of edits is one version.
    pub fn keep_version_by(&self, space: SpaceId, author: Option<AiAuthor>) {
        let _ = self.send(Msg::KeepVersion(space, author));
    }

    /// The notes with a version an AI app's change kept, read on the
    /// storage thread, for the Filter panel's **Changed by AI**. Never
    /// blocks the caller.
    pub fn spaces_changed_by_ai(
        &self,
    ) -> impl Future<Output = Result<Vec<SpaceId>, String>> + 'static {
        let (reply, result) = async_channel::bounded(1);
        let sent = self.send(Msg::ChangedByAi(reply)).is_ok();
        async move {
            if !sent {
                return Err("the storage thread stopped".into());
            }
            result
                .recv()
                .await
                .unwrap_or_else(|_| Err("the storage thread stopped".into()))
        }
    }

    /// `keep_version` for every note changed since its newest version. The
    /// quit path sends it before its flush.
    pub fn keep_versions(&self) {
        let _ = self.send(Msg::KeepVersions);
    }

    /// `space`'s versions, newest first, read on the storage thread. Never
    /// blocks the caller.
    pub fn versions(
        &self,
        space: SpaceId,
    ) -> impl Future<Output = Result<Vec<VersionInfo>, String>> + 'static {
        let (reply, result) = async_channel::bounded(1);
        let sent = self.send(Msg::Versions { space, reply }).is_ok();
        async move {
            if !sent {
                return Err("the storage thread stopped".into());
            }
            result
                .recv()
                .await
                .unwrap_or_else(|_| Err("the storage thread stopped".into()))
        }
    }

    /// Version `version` of `space`, read back as a document built for
    /// `layout`, on the storage thread. Never blocks the caller.
    pub fn read_version(
        &self,
        space: SpaceId,
        version: VersionId,
        layout: Layout,
    ) -> impl Future<Output = Result<Document, String>> + 'static {
        let read = self.read_version_card(space, version, layout);
        async move { read.await.map(|(document, _)| document) }
    }

    /// Version `version` of `space` as `read_version` reads it, with the
    /// note's name, folder, and tags it holds, `None` for a version kept
    /// before versions held them.
    pub fn read_version_card(
        &self,
        space: SpaceId,
        version: VersionId,
        layout: Layout,
    ) -> impl Future<Output = Result<(Document, Option<VersionCard>), String>> + 'static {
        let (reply, result) = async_channel::bounded(1);
        let sent = self
            .send(Msg::ReadVersion {
                space,
                version,
                layout,
                reply,
            })
            .is_ok();
        async move {
            if !sent {
                return Err("the storage thread stopped".into());
            }
            result
                .recv()
                .await
                .unwrap_or_else(|_| Err("the storage thread stopped".into()))
        }
    }

    fn send(&self, msg: Msg) -> Result<(), mpsc::SendError<Msg>> {
        self.inner
            .inbox
            .as_ref()
            .expect("the inbox lives until Inner drops")
            .send(msg)
    }
}

/// The folder in the data folder that holds pinned versions
/// (`Writer::pin_versions`), whose images image cleanup keeps.
pub const PINNED_DIR: &str = "pinned-versions";

/// Whether `name` is a pinned version's file name, as `Writer::pin_versions`
/// gives it: `<note id>-<16 hex digits>.version`, one plain name in
/// [`PINNED_DIR`]. Anything else, such as a path, `..`, or a device name,
/// is no pin, so it is never joined to the folder.
pub fn is_pin_file_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".version") else {
        return false;
    };
    let Some((space, hash)) = stem.rsplit_once('-') else {
        return false;
    };
    hash.len() == 16
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && SpaceId::parse_str(space).is_some_and(|id| id.to_string() == space)
}

/// The images the pinned versions in `dir` show. An error when the folder
/// is there but a file in it can't be read, so cleanup keeps everything.
pub(crate) fn pinned_images(dir: &Path) -> io::Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("version") {
            continue;
        }
        let bytes = std::fs::read(&path)?;
        let images = versions::pin_images(&bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a pinned version"))?;
        out.extend(images);
    }
    Ok(out)
}

impl Persist for Writer {
    fn persist(&mut self, changes: Vec<Change>) {
        // A failed send means the thread stopped, which `StoreEvent::Stopped`
        // already reports.
        self.inner.batches.sent.fetch_add(1, Ordering::AcqRel);
        let _ = self.send(Msg::Changes(changes));
    }

    fn commit_now(&mut self) {
        let _ = self.send(Msg::CommitNow);
    }

    fn keep_version(&mut self, space: SpaceId) {
        Writer::keep_version(self, space);
    }

    fn keep_version_by(&mut self, space: SpaceId, author: Option<AiAuthor>) {
        Writer::keep_version_by(self, space, author);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        drop(self.inbox.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct StoppedOnExit(async_channel::Sender<StoreEvent>);

impl Drop for StoppedOnExit {
    fn drop(&mut self) {
        let _ = self.0.try_send(StoreEvent::Stopped);
    }
}

#[cfg(test)]
impl Writer {
    pub(crate) fn fail_next_commits(&self, count: u32) {
        let _ = self.send(Msg::Test(writer::Hook::FailCommits(count)));
    }

    pub(crate) fn set_window(&self, window: Duration) {
        let _ = self.send(Msg::Test(writer::Hook::Window(window)));
    }

    pub(crate) fn set_idle(&self, idle: Duration) {
        let _ = self.send(Msg::Test(writer::Hook::Idle(idle)));
    }

    pub(crate) fn set_version_idle(&self, idle: Duration) {
        let _ = self.send(Msg::Test(writer::Hook::VersionIdle(idle)));
    }

    pub(crate) fn set_clock_ahead(&self, ahead: Duration) {
        let _ = self.send(Msg::Test(writer::Hook::ClockAhead(ahead)));
    }

    /// The writer serves nothing until the returned sender drops.
    pub(crate) fn hold(&self) -> mpsc::Sender<()> {
        let (release, held) = mpsc::channel();
        let _ = self.send(Msg::Test(writer::Hook::Hold(held)));
        release
    }

    pub(crate) fn observe_commits(&self) -> mpsc::Receiver<writer::Committed> {
        let (sender, commits) = mpsc::channel();
        let _ = self.send(Msg::Test(writer::Hook::ObserveCommits(sender)));
        commits
    }
}
