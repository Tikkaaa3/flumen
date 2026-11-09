use std::cmp::Reverse;
use std::collections::BTreeSet;

use super::{Change, Library, Persist};
use crate::id::{LinkId, SessionId, SpaceId, TaskId};
use crate::link::{Link, LinkFrom};
use crate::prefs::Prefs;
use crate::session::{Ending, FocusSession, Mode};
use crate::time::Timestamp;
use crate::timer::{Effect, Picks, Timer};

/// Whether a timer verb found an interval that ran out, so the chime
/// should play.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chime {
    Ring,
    Quiet,
}

impl<P: Persist> Library<P> {
    /// Each timer verb catches up first, then acts, and persists the timer
    /// with the sessions and links it changed in one batch.
    pub fn start_timer(&mut self, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.start(now, prefs))
    }

    pub fn pause_timer(&mut self, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.pause(now, prefs))
    }

    pub fn resume_timer(&mut self, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.resume(now, prefs))
    }

    pub fn stop_timer(&mut self, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.stop(now, prefs))
    }

    pub fn reset_timer(&mut self, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.reset(now, prefs))
    }

    /// Runs the phase that waits after an interval ran out.
    pub fn start_next(&mut self, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.start_next(now, prefs))
    }

    /// Catches up, for the once-a-second repaint.
    pub fn tick(&mut self, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.tick(now, prefs))
    }

    /// Changes the mode Start runs. Only in `Idle`.
    pub fn set_timer_mode(&mut self, mode: Mode, now: Timestamp) -> Chime {
        self.run_timer(|timer, prefs| timer.set_mode(mode, now, prefs))
    }

    /// What "Working on" names. A task or Space that doesn't exist is left
    /// out. During a focus interval the open session points at them.
    pub fn set_picks(
        &mut self,
        task: Option<TaskId>,
        spaces: BTreeSet<SpaceId>,
        now: Timestamp,
    ) -> Chime {
        let picks = self.valid_picks(task, spaces);
        self.run_timer(|timer, prefs| timer.set_picks(picks, now, prefs))
    }

    /// Focus on a live task and its linked Spaces: points the open session
    /// at them during a focus interval, and starts one otherwise.
    pub fn focus_on_task(&mut self, task: TaskId, now: Timestamp) -> Chime {
        if !self.tasks.get(task).is_some_and(|t| t.is_live()) {
            return self.tick(now);
        }
        let spaces = self.task_spaces(task).into_iter().collect();
        let picks = self.valid_picks(Some(task), spaces);
        self.run_timer(|timer, prefs| timer.start_from_task(picks, now, prefs))
    }

    /// Saves new timer lengths and switches. They apply to the next
    /// interval, never the running one.
    pub fn set_prefs(&mut self, prefs: Prefs) {
        if self.prefs != prefs {
            self.prefs = prefs;
            self.commit(vec![Change::Prefs(prefs)]);
        }
    }

    pub fn timer(&self) -> &Timer {
        &self.timer
    }

    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    pub fn session(&self, id: SessionId) -> Option<&FocusSession> {
        self.sessions.get(&id)
    }

    /// Ended sessions, the latest start first.
    pub fn history(&self) -> Vec<&FocusSession> {
        let mut sessions: Vec<&FocusSession> =
            self.sessions.values().filter(|s| !s.is_open()).collect();
        sessions.sort_by_key(|s| Reverse((s.started_at(), s.id())));
        sessions
    }

    /// The Spaces a session points at, oldest link first.
    pub fn session_spaces(&self, session: SessionId) -> Vec<SpaceId> {
        self.links
            .of(LinkFrom::Session(session))
            .into_iter()
            .map(Link::space)
            .collect()
    }

    /// The sessions that point at a Space, the latest start first.
    pub fn sessions_linking(&self, space: SpaceId) -> Vec<&FocusSession> {
        let mut sessions: Vec<&FocusSession> = self
            .links
            .to(space)
            .filter_map(|link| match link.from() {
                LinkFrom::Session(id) => self.sessions.get(&id),
                LinkFrom::Task(_) => None,
            })
            .collect();
        sessions.sort_by_key(|s| Reverse((s.started_at(), s.id())));
        sessions
    }

    /// Loading repairs what a hand-edited file could leave, one batch
    /// each, then catches up with no chime, so an interval that ran out
    /// while the app was closed ends at its planned time.
    pub(super) fn resume_timer_at_load(&mut self, now: Timestamp) {
        let named = self.timer.session();
        let mut batch = vec![];
        for session in self
            .sessions
            .values_mut()
            .filter(|s| s.is_open() && Some(s.id()) != named)
        {
            let worked_ms = session.worked_ms();
            let at = Timestamp::from_millis(session.started_at().as_millis() + worked_ms);
            session.close(at, worked_ms, Ending::Stopped);
            batch.push(Change::Session(session.clone()));
        }
        self.commit(batch);

        if let Some(id) = named
            && !self.sessions.get(&id).is_some_and(FocusSession::is_open)
        {
            self.timer.abandon();
            self.commit(vec![Change::Timer(self.timer.clone())]);
        }

        let _ = self.tick(now);
    }

    fn valid_picks(&self, task: Option<TaskId>, spaces: BTreeSet<SpaceId>) -> Picks {
        let task = task.filter(|id| self.tasks.get(*id).is_some());
        let spaces = spaces
            .into_iter()
            .filter(|id| self.spaces.contains_key(id))
            .collect();
        Picks::new(task, spaces)
    }

    fn run_timer(&mut self, verb: impl FnOnce(&mut Timer, &Prefs) -> Vec<Effect>) -> Chime {
        let before = self.timer.clone();
        let effects = verb(&mut self.timer, &self.prefs);
        let mut batch = vec![];
        let mut chime = Chime::Quiet;
        for effect in effects {
            match effect {
                Effect::Opened { session, mode, at } => {
                    let opened = FocusSession::open(session, mode, self.timer.picks().task(), at);
                    self.sessions.insert(session, opened.clone());
                    batch.push(Change::Session(opened));
                    self.relink(session, &mut batch);
                }
                Effect::Banked { session, worked_ms } => {
                    self.change_session(session, &mut batch, |s| s.bank(worked_ms));
                }
                Effect::Closed {
                    session,
                    at,
                    worked_ms,
                    ending,
                } => {
                    self.change_session(session, &mut batch, |s| s.close(at, worked_ms, ending));
                }
                Effect::Removed { session } => {
                    let links: Vec<LinkId> = self
                        .links
                        .of(LinkFrom::Session(session))
                        .into_iter()
                        .map(Link::id)
                        .collect();
                    for id in links {
                        self.links.remove(id);
                        batch.push(Change::LinkRemoved { id });
                    }
                    self.sessions.remove(&session);
                    batch.push(Change::SessionRemoved { id: session });
                }
                Effect::Retargeted { session } => {
                    let task = self.timer.picks().task();
                    if let Some(open) = self.sessions.get_mut(&session)
                        && open.retarget(task)
                    {
                        batch.push(Change::Session(open.clone()));
                    }
                    self.relink(session, &mut batch);
                }
                Effect::Chime => chime = Chime::Ring,
            }
        }
        if !self.timer.same_state_as(&before) {
            batch.push(Change::Timer(self.timer.clone()));
        }
        self.commit(batch);
        chime
    }

    fn change_session(
        &mut self,
        id: SessionId,
        batch: &mut Vec<Change>,
        change: impl FnOnce(&mut FocusSession),
    ) {
        if let Some(session) = self.sessions.get_mut(&id) {
            change(session);
            batch.push(Change::Session(session.clone()));
        }
    }

    /// Makes the session's links name exactly the picked Spaces.
    fn relink(&mut self, session: SessionId, batch: &mut Vec<Change>) {
        let from = LinkFrom::Session(session);
        let wanted = self.timer.picks().spaces().clone();
        let stale: Vec<_> = self
            .links
            .of(from)
            .into_iter()
            .filter(|link| !wanted.contains(&link.space()))
            .map(Link::id)
            .collect();
        for id in stale {
            self.links.remove(id);
            batch.push(Change::LinkRemoved { id });
        }
        for space in wanted {
            if self.links.find(from, space).is_none() {
                let link = Link::new(from, space);
                self.links.insert(link);
                batch.push(Change::Link(link));
            }
        }
    }
}
