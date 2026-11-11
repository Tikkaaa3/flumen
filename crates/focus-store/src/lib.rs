//! SQLite storage for Focus. One thread opens the file, loads it, and then
//! owns every write. No `rusqlite` type crosses this crate's boundary.

mod migrate;
mod open;
mod rows;
mod writer;

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use std::future::Future;

use focus_model::{Change, Document, Layout, Persist, Snapshot, SpaceId};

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
    /// Another Focus process has the file open.
    InUse,
    /// A newer Focus wrote the file. It is left untouched.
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
    let thread = thread::Builder::new()
        .name("focus-store".into())
        .spawn(move || {
            let _stopped = StoppedOnExit(event_sender.clone());
            match open::open_and_load(&db_path) {
                Ok((conn, snapshot)) => {
                    if ready_sender.send(Ok(snapshot)).is_ok() {
                        writer::run(conn, messages, event_sender);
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
}

impl Writer {
    /// Commits everything sent before this call and waits up to `timeout`
    /// for the result.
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

    /// The next save-health event. Pends while saves succeed. `None` once the
    /// thread has ended and its events are drained.
    pub async fn next_event(&self) -> Option<StoreEvent> {
        self.inner.events.recv().await.ok()
    }

    fn send(&self, msg: Msg) -> Result<(), mpsc::SendError<Msg>> {
        self.inner
            .inbox
            .as_ref()
            .expect("the inbox lives until Inner drops")
            .send(msg)
    }
}

impl Persist for Writer {
    fn persist(&mut self, changes: Vec<Change>) {
        // A failed send means the thread stopped, which `StoreEvent::Stopped`
        // already reports.
        let _ = self.send(Msg::Changes(changes));
    }

    fn commit_now(&mut self) {
        let _ = self.send(Msg::CommitNow);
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

    pub(crate) fn observe_commits(&self) -> mpsc::Receiver<writer::Committed> {
        let (sender, commits) = mpsc::channel();
        let _ = self.send(Msg::Test(writer::Hook::ObserveCommits(sender)));
        commits
    }
}
