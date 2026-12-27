use std::cmp::Reverse;
use std::collections::BTreeSet;

use super::{Change, Library, Persist};
use crate::id::{LinkId, SessionId, SpaceId, TaskId};
use crate::link::{Link, LinkFrom};
use crate::playlist::Playlist;
use crate::prefs::Prefs;
use crate::session::{Ending, FocusSession, Mode};
use crate::space::Layout;
use crate::task::Task;
use crate::time::Timestamp;
use crate::timer::{Effect, Picks, Run, State, Timer};

const MS_PER_MINUTE: i64 = 60_000;

/// Whether a timer verb found an interval that ran out, so the chime
/// should play.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chime {
    Ring,
    Quiet,
}

/// What a session that restricts its notes refused to open, which **Add to
/// this session** brings in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Blocked {
    Note(SpaceId),
    /// A new note, which is only made once it joins the session.
    New(Layout),
}

impl<P: Persist> Library<P> {
    /// Each timer verb catches up first, then acts, and persists the timer
    /// with the sessions and links it changed in one batch.
    pub fn start_timer(&mut self, now: Timestamp) -> Chime {
        if self.timer.state() == State::Idle && self.timer.run().is_none() {
            self.pick_linked_notes(now);
            self.plan_countdown();
        }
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
        self.countdown_set = None;
        self.run_timer(|timer, prefs| timer.set_mode(mode, now, prefs))
    }

    /// Picks no mode, so the next session counts up like the stopwatch.
    /// Only in `Idle`.
    pub fn clear_timer_mode(&mut self, now: Timestamp) -> Chime {
        self.countdown_set = None;
        self.run_timer(|timer, prefs| timer.clear_mode(now, prefs))
    }

    /// What "Working on" names. A task or Space that doesn't exist is left
    /// out. During a focus interval the open session points at them.
    pub fn set_picks(
        &mut self,
        tasks: BTreeSet<TaskId>,
        spaces: BTreeSet<SpaceId>,
        now: Timestamp,
    ) -> Chime {
        self.countdown_set = None;
        let picks = self.valid_picks(tasks, spaces);
        self.run_timer(|timer, prefs| timer.set_picks(picks, now, prefs))
    }

    /// Removes one note or PDF from "Working on", both before a session
    /// starts and while one is running.
    pub fn unpick_space(&mut self, space: SpaceId, now: Timestamp) -> Chime {
        let tasks = self.timer.picks().tasks().clone();
        let mut spaces = self.timer.picks().spaces().clone();
        if !spaces.remove(&space) {
            return self.tick(now);
        }
        self.set_picks(tasks, spaces, now)
    }

    /// Adds a task to "Working on", with the notes linked to it.
    pub fn pick_task(&mut self, task: TaskId, now: Timestamp) -> Chime {
        let mut tasks = self.timer.picks().tasks().clone();
        let mut spaces = self.timer.picks().spaces().clone();
        tasks.insert(task);
        spaces.extend(self.linked_notes(task));
        self.set_picks(tasks, spaces, now)
    }

    /// Takes a task out of "Working on". Before a session starts, the notes
    /// it brought go with it, unless another picked task links them too.
    pub fn unpick_task(&mut self, task: TaskId, now: Timestamp) -> Chime {
        let mut tasks = self.timer.picks().tasks().clone();
        let mut spaces = self.timer.picks().spaces().clone();
        tasks.remove(&task);
        if self.timer.run().is_none() {
            let kept: BTreeSet<SpaceId> = tasks
                .iter()
                .flat_map(|other| self.task_spaces(*other))
                .collect();
            for note in self.task_spaces(task) {
                if !kept.contains(&note) {
                    spaces.remove(&note);
                }
            }
        }
        self.set_picks(tasks, spaces, now)
    }

    /// Focus on a live task and its linked notes. During a session they
    /// join it, and otherwise a session starts on them. A session between
    /// focus intervals starts the next one.
    pub fn focus_on_task(&mut self, task: TaskId, now: Timestamp) -> Chime {
        if !self.tasks.get(task).is_some_and(Task::is_live) {
            return self.tick(now);
        }
        let linked = self.linked_notes(task);
        let (tasks, spaces) = if self.timer.run().is_some() {
            let mut tasks = self.timer.picks().tasks().clone();
            let mut spaces = self.timer.picks().spaces().clone();
            tasks.insert(task);
            spaces.extend(linked);
            (tasks, spaces)
        } else {
            (BTreeSet::from([task]), linked)
        };
        let picks = self.valid_picks(tasks, spaces);
        if self.timer.session().is_none() {
            // The countdown counts the tasks this session will hold, not the
            // ones picked before.
            self.plan_countdown_for(&picks.tasks().clone());
        }
        self.run_timer(|timer, prefs| timer.start_from_task(picks, now, prefs))
    }

    /// What a countdown starts from: the time set by hand, else the time
    /// left on the picked tasks, else the saved length.
    pub fn countdown_ms(&self) -> i64 {
        self.countdown_set
            .or_else(|| self.time_left_ms())
            .unwrap_or_else(|| self.prefs.countdown_ms())
    }

    /// Changes the time the next countdown starts from, by `by_ms`, from
    /// one minute up to the longest a saved countdown can run.
    pub fn change_countdown(&mut self, by_ms: i64) {
        if self.timer.state() != State::Idle || self.timer.run().is_some() {
            return;
        }
        let most = i64::from(*Prefs::COUNTDOWN_MINUTES.end()) * MS_PER_MINUTE;
        self.countdown_set = Some(
            self.countdown_ms()
                .saturating_add(by_ms)
                .clamp(MS_PER_MINUTE, most),
        );
    }

    /// Whether a note may open now. While a session restricts its notes,
    /// only those may.
    pub fn may_open(&self, id: SpaceId) -> bool {
        !self.restricting() || self.timer.picks().spaces().contains(&id)
    }

    /// The one gate on opening a note: true when `id` may open, and
    /// otherwise it notes what was refused, for the session's message.
    pub fn ask_to_open(&mut self, id: SpaceId) -> bool {
        let allowed = self.may_open(id);
        self.blocked = (!allowed).then_some(Blocked::Note(id));
        allowed
    }

    /// Makes a note and opens it, unless a session restricts its notes, when
    /// it only notes what was refused. Only the app's New actions call it, so
    /// the note is marked as theirs (`mark_made_new`).
    pub fn new_note(&mut self, layout: Layout, now: Timestamp) -> Option<SpaceId> {
        if self.restricting() {
            self.blocked = Some(Blocked::New(layout));
            return None;
        }
        let id = self.create_space(layout, now);
        self.mark_made_new(id);
        Some(id)
    }

    /// What the session's message is about, until it is answered.
    pub fn blocked(&self) -> Option<Blocked> {
        self.blocked
    }

    pub fn dismiss_blocked(&mut self) {
        self.blocked = None;
    }

    /// **Add to this session**: what was refused joins the session and
    /// opens as a tab.
    pub fn add_blocked_to_session(&mut self, now: Timestamp) -> Chime {
        let Some(blocked) = self.blocked.take() else {
            return Chime::Quiet;
        };
        let note = match blocked {
            Blocked::Note(id) => id,
            Blocked::New(layout) => self.create_space(layout, now),
        };
        let chime = self.join_session(note, now);
        self.open_space(note, now);
        chime
    }

    /// A note made during a session joins it, opening nothing.
    pub(super) fn join_session(&mut self, note: SpaceId, now: Timestamp) -> Chime {
        if self.timer.run().is_none() {
            return Chime::Quiet;
        }
        let tasks = self.timer.picks().tasks().clone();
        let mut spaces = self.timer.picks().spaces().clone();
        spaces.insert(note);
        self.set_picks(tasks, spaces, now)
    }

    fn restricting(&self) -> bool {
        self.timer.run().is_some_and(Run::restricted)
    }

    /// A session opens on the notes its tasks link to, even one linked
    /// after the task was picked.
    fn pick_linked_notes(&mut self, now: Timestamp) {
        let tasks = self.timer.picks().tasks().clone();
        let mut spaces = self.timer.picks().spaces().clone();
        spaces.extend(tasks.iter().flat_map(|task| self.linked_notes(*task)));
        let picks = self.valid_picks(tasks, spaces);
        let _ = self.run_timer(|timer, prefs| timer.set_picks(picks, now, prefs));
    }

    /// The active notes linked to a task.
    fn linked_notes(&self, task: TaskId) -> BTreeSet<SpaceId> {
        self.task_spaces(task)
            .into_iter()
            .filter(|note| self.is_active(*note))
            .collect()
    }

    /// The time left on the picked tasks: each estimate minus the time
    /// worked on it, never below zero, each rounded up to a whole second.
    /// `None` when no picked task has an estimate or no time is left.
    fn time_left_ms(&self) -> Option<i64> {
        self.time_left_of(self.timer.picks().tasks())
    }

    /// `time_left_ms` for `tasks`.
    fn time_left_of(&self, tasks: &BTreeSet<TaskId>) -> Option<i64> {
        let left: Vec<i64> = tasks
            .iter()
            .filter_map(|id| {
                let task = self.tasks.get(*id).filter(|task| task.is_live())?;
                Some((*id, task.estimate()?))
            })
            .map(|(id, estimate)| {
                let planned = i64::from(estimate.minutes()) * MS_PER_MINUTE;
                let rest = planned.saturating_sub(self.time_worked_ms(id)).max(0);
                rest.saturating_add(999) / 1000 * 1000
            })
            .collect();
        let total = left.into_iter().fold(0, i64::saturating_add);
        (total > 0).then_some(total)
    }

    /// Hands the timer the length a countdown started now runs for.
    fn plan_countdown(&mut self) {
        let tasks = self.timer.picks().tasks().clone();
        self.plan_countdown_for(&tasks);
    }

    /// `plan_countdown` for a session that will hold `tasks`.
    fn plan_countdown_for(&mut self, tasks: &BTreeSet<TaskId>) {
        let length = self
            .countdown_set
            .or_else(|| self.time_left_of(tasks))
            .unwrap_or_else(|| self.prefs.countdown_ms());
        self.countdown_set = None;
        self.timer.plan_countdown(length);
    }

    /// Saves new timer lengths and switches. They apply to the next
    /// interval, never the running one.
    pub fn set_prefs(&mut self, prefs: Prefs) {
        if self.prefs != prefs {
            self.prefs = prefs;
            self.commit(vec![Change::Prefs(prefs)]);
        }
    }

    /// Saves the playlist's link and whether it opens with a session.
    pub fn set_playlist(&mut self, playlist: Playlist) {
        if self.playlist != playlist {
            self.playlist = playlist.clone();
            self.commit(vec![Change::Playlist(playlist)]);
        }
    }

    pub fn playlist(&self) -> &Playlist {
        &self.playlist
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

    fn valid_picks(&self, tasks: BTreeSet<TaskId>, spaces: BTreeSet<SpaceId>) -> Picks {
        let tasks = tasks.into_iter().filter(|id| self.tasks.get(*id).is_some());
        let spaces = spaces
            .into_iter()
            .filter(|id| self.spaces.contains_key(id))
            .collect();
        Picks::new(tasks, spaces)
    }

    fn run_timer(&mut self, verb: impl FnOnce(&mut Timer, &Prefs) -> Vec<Effect>) -> Chime {
        let before = self.timer.clone();
        let effects = verb(&mut self.timer, &self.prefs);
        let mut batch = vec![];
        let mut chime = Chime::Quiet;
        for effect in effects {
            match effect {
                Effect::Opened { session, mode, at } => {
                    let opened = FocusSession::open(session, mode, self.timer.picks().tasks(), at);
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
                    let tasks = self.timer.picks().tasks();
                    if let Some(open) = self.sessions.get_mut(&session)
                        && open.retarget(tasks)
                    {
                        batch.push(Change::Session(open.clone()));
                    }
                    self.relink(session, &mut batch);
                }
                Effect::Chime => chime = Chime::Ring,
            }
        }
        if let Some(run) = before.run().filter(|_| self.timer.run().is_none()) {
            self.blocked = None;
            let written: BTreeSet<SpaceId> = self
                .timer
                .picks()
                .spaces()
                .iter()
                .copied()
                .filter(|id| {
                    self.spaces
                        .get(id)
                        .is_some_and(|space| space.created_at() >= run.started_at())
                })
                .collect();
            self.timer.drop_picked_spaces(&written);
        }
        if self.timer.run().is_some_and(Run::restricted) && self.timer.picks().spaces().is_empty() {
            self.timer.unrestrict();
            self.blocked = None;
        }
        if self.restricting()
            && let Some(open) = self.ui.open_space()
            && !self.may_open(open)
        {
            self.set_ui(self.ui.showing(self.ui.page(), None), &mut batch);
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
