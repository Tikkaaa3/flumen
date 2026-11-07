use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use focus_model::{Change, SpaceId};
use rusqlite::{Connection, TransactionBehavior};

use crate::rows::apply;
use crate::{AUTOSAVE_WINDOW, StoreEvent};

const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub(crate) enum Msg {
    Change(Change),
    /// Commit everything sent before this message, then reply.
    Flush(SyncSender<Result<(), String>>),
    #[cfg(test)]
    Test(Hook),
}

#[cfg(test)]
pub(crate) enum Hook {
    FailCommits(u32),
    ObserveCommits(std::sync::mpsc::Sender<Instant>),
}

/// Pending changes coalesce by record. The last write wins.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Ui,
    Space(SpaceId),
}

fn key(change: &Change) -> Key {
    match change {
        Change::Ui(_) => Key::Ui,
        Change::Space(space) => Key::Space(space.id()),
    }
}

enum Health {
    Saving,
    Failing { next_backoff: Duration },
}

struct Storage {
    conn: Connection,
    pending: BTreeMap<Key, Change>,
    /// Set by the first change into an empty batch and never moved later by
    /// further changes, so steady typing can't postpone a save. `None` while
    /// nothing is pending.
    deadline: Option<Instant>,
    health: Health,
    events: async_channel::Sender<StoreEvent>,
    #[cfg(test)]
    fail_commits: u32,
    #[cfg(test)]
    commit_log: Option<std::sync::mpsc::Sender<Instant>>,
}

/// The write loop. It owns the connection until every `Writer` is dropped,
/// then commits what is pending and returns.
pub(crate) fn run(
    conn: Connection,
    inbox: Receiver<Msg>,
    events: async_channel::Sender<StoreEvent>,
) {
    let mut storage = Storage {
        conn,
        pending: BTreeMap::new(),
        deadline: None,
        health: Health::Saving,
        events,
        #[cfg(test)]
        fail_commits: 0,
        #[cfg(test)]
        commit_log: None,
    };
    loop {
        // While clean, block with no timer, so an idle app has no wakeups.
        // Past the deadline, commit before reading more, so a busy inbox
        // can't starve the save.
        let msg = match storage.deadline {
            None => match inbox.recv() {
                Ok(msg) => Some(msg),
                Err(_) => break,
            },
            Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                None => None,
                Some(wait) => match inbox.recv_timeout(wait) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            },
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
    let _ = storage.commit();
}

impl Storage {
    fn receive(&mut self, msg: Msg, replies: &mut Vec<SyncSender<Result<(), String>>>) {
        match msg {
            Msg::Change(change) => {
                if self.pending.is_empty() {
                    self.deadline = Some(Instant::now() + AUTOSAVE_WINDOW);
                }
                self.pending.insert(key(&change), change);
            }
            Msg::Flush(reply) => replies.push(reply),
            #[cfg(test)]
            Msg::Test(Hook::FailCommits(count)) => self.fail_commits = count,
            #[cfg(test)]
            Msg::Test(Hook::ObserveCommits(log)) => self.commit_log = Some(log),
        }
    }

    /// Commits the whole batch in one transaction. On failure the batch is
    /// kept and retried with backoff.
    fn commit(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        match self.write() {
            Ok(()) => {
                self.pending.clear();
                self.deadline = None;
                if let Health::Failing { .. } = self.health {
                    self.health = Health::Saving;
                    let _ = self.events.try_send(StoreEvent::SaveRecovered);
                }
                #[cfg(test)]
                if let Some(log) = &self.commit_log {
                    let _ = log.send(Instant::now());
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

    fn write(&mut self) -> rusqlite::Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for change in self.pending.values() {
            apply(&tx, change)?;
        }
        #[cfg(test)]
        if self.fail_commits > 0 {
            self.fail_commits -= 1;
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
                Some("injected test fault".into()),
            ));
        }
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake};
    use std::thread;

    use focus_model::{Layout, Library, Timestamp};

    use super::*;
    use crate::Writer;

    const SLACK: Duration = Duration::from_millis(50);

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
        let path = dir.path().join("focus.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        let commits = writer.observe_commits();
        let mut library = Library::open(snapshot, writer.clone());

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
            .map(|s| s.title().map(|t| t.as_str().to_owned()))
            .collect();
        assert_eq!(
            titles,
            vec![Some("Title 499".to_owned())],
            "the last title is stored"
        );
    }

    #[test]
    fn steady_changes_never_postpone_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let (writer, snapshot) = crate::start(dir.path().join("focus.db")).wait().unwrap();
        let commits = writer.observe_commits();
        let mut library = Library::open(snapshot, writer.clone());

        let id = library.create_space(Layout::Pages, Timestamp::now());
        let mut sent = vec![Instant::now()];
        let began = Instant::now();
        let mut n = 0;
        while began.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(20));
            n += 1;
            library.rename_space(id, &format!("Draft {n}"), Timestamp::now());
            sent.push(Instant::now());
        }
        thread::sleep(AUTOSAVE_WINDOW + SLACK * 2);
        let commits: Vec<Instant> = commits.try_iter().collect();

        assert!(
            commits.len() >= 10,
            "2 s of edits commit repeatedly, got {} commits",
            commits.len()
        );
        for (i, at) in sent.iter().enumerate() {
            let next = commits.iter().find(|c| *c >= at).copied();
            let waited = next.map(|c| c - *at);
            assert!(
                waited.is_some_and(|w| w <= AUTOSAVE_WINDOW + SLACK),
                "change {i} committed within the window plus slack, waited {waited:?}"
            );
        }
    }

    #[test]
    fn a_failing_commit_reports_once_retries_and_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("focus.db");
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        writer.fail_next_commits(2);
        let mut library = Library::open(snapshot, writer.clone());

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
            .map(|s| (s.id(), s.layout(), s.title().map(|t| t.as_str().to_owned())))
            .collect();
        assert_eq!(
            stored,
            vec![(id, Layout::Canvas, Some("Kept".to_owned()))],
            "the kept batch reached the disk"
        );
    }
}
