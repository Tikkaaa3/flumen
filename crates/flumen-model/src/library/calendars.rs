//! Calendars, what they sent, and the links between tasks and their events
//! in Google. The network is `flumen-calendar`'s; these verbs only keep what
//! it brought.

use std::collections::{BTreeMap, BTreeSet};

use super::{Change, Library, Persist};
use crate::calendar::{
    Calendar, CalendarEntry, CalendarRead, CalendarSource, GoogleAccount, IcsRefused,
    ListedCalendar, TaskEvent, TaskSync, clean_ics_link,
};
use crate::id::{CalendarId, TaskId};
use crate::space::Title;
use crate::time::Timestamp;

#[derive(Clone)]
pub(super) struct Calendars {
    all: BTreeMap<CalendarId, Calendar>,
    entries: BTreeMap<(CalendarId, String), String>,
    links: BTreeMap<TaskId, TaskEvent>,
    google: Option<GoogleAccount>,
    /// Counts every change to what the calendars show, so the app reads
    /// their events again only when it moved.
    rev: u64,
}

impl Calendars {
    pub(super) fn new(
        calendars: Vec<Calendar>,
        entries: Vec<CalendarEntry>,
        links: Vec<TaskEvent>,
        google: Option<GoogleAccount>,
    ) -> Calendars {
        let all: BTreeMap<CalendarId, Calendar> =
            calendars.into_iter().map(|c| (c.id, c)).collect();
        Calendars {
            entries: entries
                .into_iter()
                .filter(|e| all.contains_key(&e.calendar))
                .map(|e| ((e.calendar, e.key), e.body))
                .collect(),
            all,
            links: links.into_iter().map(|l| (l.task, l)).collect(),
            google,
            rev: 0,
        }
    }

    /// Removes a calendar and its entries, into `batch`.
    fn remove(&mut self, id: CalendarId, batch: &mut Vec<Change>) {
        if self.all.remove(&id).is_none() {
            return;
        }
        let keys: Vec<(CalendarId, String)> = self
            .entries
            .range((id, String::new())..)
            .take_while(|((of, _), _)| *of == id)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.entries.remove(&key);
            batch.push(Change::CalendarEntryRemoved {
                calendar: key.0,
                key: key.1,
            });
        }
        batch.push(Change::CalendarRemoved { id });
        self.rev += 1;
    }

    fn put(&mut self, calendar: Calendar, batch: &mut Vec<Change>) {
        if self.all.get(&calendar.id) != Some(&calendar) {
            self.all.insert(calendar.id, calendar.clone());
            batch.push(Change::Calendar(calendar));
            self.rev += 1;
        }
    }
}

impl<P: Persist> Library<P> {
    /// Every calendar, the oldest first.
    pub fn calendars(&self) -> Vec<&Calendar> {
        let mut all: Vec<&Calendar> = self.calendars.all.values().collect();
        all.sort_by_key(|c| (c.created_at, c.id));
        all
    }

    pub fn calendar(&self, id: CalendarId) -> Option<&Calendar> {
        self.calendars.all.get(&id)
    }

    /// The Google calendar with Google's id `google_id`.
    pub fn google_calendar(&self, google_id: &str) -> Option<&Calendar> {
        self.calendars
            .all
            .values()
            .find(|c| c.google_id() == Some(google_id))
    }

    /// Flumen's own calendar in Google, where tasks go.
    pub fn task_calendar(&self) -> Option<&Calendar> {
        self.calendars.all.values().find(|c| c.tasks)
    }

    /// What `id` sent, as `(key, text)`, by key.
    pub fn calendar_entries(&self, id: CalendarId) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.calendars
            .entries
            .range((id, String::new())..)
            .take_while(move |((of, _), _)| *of == id)
            .map(|((_, key), body)| (key.as_str(), body.as_str()))
    }

    /// Moves on with every change to calendars or their entries.
    pub fn calendar_rev(&self) -> u64 {
        self.calendars.rev
    }

    /// Every task, live and deleted, for a sync to read.
    pub fn all_tasks(&self) -> impl Iterator<Item = &crate::task::Task> + '_ {
        self.tasks.all()
    }

    pub fn task_event(&self, task: TaskId) -> Option<&TaskEvent> {
        self.calendars.links.get(&task)
    }

    pub fn task_events(&self) -> impl Iterator<Item = &TaskEvent> + '_ {
        self.calendars.links.values()
    }

    pub fn google_account(&self) -> Option<&GoogleAccount> {
        self.calendars.google.as_ref()
    }

    /// Subscribes to an `.ics` link, shown. The same link twice is the one
    /// calendar. It is named after its site until a read gives its name.
    pub fn subscribe_ics(&mut self, text: &str, now: Timestamp) -> Result<CalendarId, IcsRefused> {
        let url = clean_ics_link(text).ok_or(IcsRefused::NotALink)?;
        if let Some(found) = self.calendars.all.values().find(|c| c.url() == Some(&url)) {
            return Ok(found.id);
        }
        let calendar = Calendar::new(
            CalendarSource::Ics { url: url.clone() },
            site_name(&url),
            true,
            now,
        );
        let id = calendar.id;
        let mut batch = vec![];
        self.calendars.put(calendar, &mut batch);
        self.commit(batch);
        Ok(id)
    }

    /// Removes a calendar and what it sent. Its source isn't touched.
    pub fn remove_calendar(&mut self, id: CalendarId) {
        let mut batch = vec![];
        self.calendars.remove(id, &mut batch);
        self.commit(batch);
    }

    /// Shows or hides a calendar's events. A Google calendar that is hidden
    /// forgets its events and its token, and reads them in full when shown
    /// again.
    pub fn set_calendar_shown(&mut self, id: CalendarId, shown: bool) {
        let Some(mut calendar) = self.calendars.all.get(&id).cloned() else {
            return;
        };
        if calendar.shown == shown {
            return;
        }
        calendar.shown = shown;
        let mut batch = vec![];
        if calendar.is_google() && !shown && !calendar.tasks {
            calendar.token = None;
            self.drop_entries(id, &mut batch);
        }
        self.calendars.put(calendar, &mut batch);
        self.commit(batch);
    }

    fn drop_entries(&mut self, id: CalendarId, batch: &mut Vec<Change>) {
        let keys: Vec<String> = self
            .calendar_entries(id)
            .map(|(key, _)| key.to_owned())
            .collect();
        for key in keys {
            self.calendars.entries.remove(&(id, key.clone()));
            batch.push(Change::CalendarEntryRemoved { calendar: id, key });
        }
        self.calendars.rev += 1;
    }

    /// Keeps what one read of a calendar brought, in one batch. A calendar
    /// removed while it was read takes nothing.
    pub fn calendar_read(&mut self, id: CalendarId, read: CalendarRead, now: Timestamp) {
        let Some(mut calendar) = self.calendars.all.get(&id).cloned() else {
            return;
        };
        let mut batch = vec![];
        let mut changed = false;
        if read.full {
            let keep: BTreeSet<&str> = read.entries.iter().map(|(k, _)| k.as_str()).collect();
            let gone: Vec<String> = self
                .calendar_entries(id)
                .filter(|(key, _)| !keep.contains(key))
                .map(|(key, _)| key.to_owned())
                .collect();
            for key in gone {
                self.calendars.entries.remove(&(id, key.clone()));
                batch.push(Change::CalendarEntryRemoved { calendar: id, key });
                changed = true;
            }
        }
        for (key, body) in read.entries {
            let slot = (id, key);
            match body {
                Some(body) => {
                    if self.calendars.entries.get(&slot) != Some(&body) {
                        self.calendars.entries.insert(slot.clone(), body.clone());
                        batch.push(Change::CalendarEntry(CalendarEntry {
                            calendar: id,
                            key: slot.1,
                            body,
                        }));
                        changed = true;
                    }
                }
                None => {
                    if self.calendars.entries.remove(&slot).is_some() {
                        batch.push(Change::CalendarEntryRemoved {
                            calendar: id,
                            key: slot.1,
                        });
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.calendars.rev += 1;
        }
        if let Some(name) = read.name.filter(|n| !n.trim().is_empty()) {
            calendar.name = name.trim().to_owned();
        }
        if read.token.is_some() || read.full {
            calendar.token = read.token;
        }
        calendar.read_at = Some(now);
        self.calendars.put(calendar, &mut batch);
        self.commit(batch);
    }

    /// Forgets a calendar's token, so its next read is in full.
    pub fn reset_calendar_token(&mut self, id: CalendarId) {
        if let Some(mut calendar) = self.calendars.all.get(&id).cloned() {
            calendar.token = None;
            let mut batch = vec![];
            self.calendars.put(calendar, &mut batch);
            self.commit(batch);
        }
    }

    pub fn set_google_account(&mut self, account: Option<GoogleAccount>) {
        if self.calendars.google != account {
            self.calendars.google = account.clone();
            self.commit(vec![Change::Google(account)]);
        }
    }

    /// Brings the Google calendars in line with the account's list: a new
    /// one shows when it shows in Google, a renamed one takes its new name,
    /// and one no longer listed goes with its events. `tasks` names Flumen's
    /// own calendar.
    pub fn list_google_calendars(
        &mut self,
        listed: Vec<ListedCalendar>,
        tasks: Option<&str>,
        now: Timestamp,
    ) {
        let mut batch = vec![];
        let ids: BTreeSet<&str> = listed.iter().map(|c| c.id.as_str()).collect();
        let gone: Vec<CalendarId> = self
            .calendars
            .all
            .values()
            .filter(|c| c.google_id().is_some_and(|id| !ids.contains(id)))
            .map(|c| c.id)
            .collect();
        for id in gone {
            self.calendars.remove(id, &mut batch);
        }
        for each in listed {
            let is_tasks = tasks == Some(each.id.as_str());
            let mut calendar = match self.google_calendar(&each.id) {
                Some(found) => found.clone(),
                None => Calendar::new(
                    CalendarSource::Google {
                        id: each.id.clone(),
                    },
                    each.name.clone(),
                    each.selected || is_tasks,
                    now,
                ),
            };
            if !each.name.trim().is_empty() {
                calendar.name = each.name.trim().to_owned();
            }
            calendar.tasks = is_tasks;
            self.calendars.put(calendar, &mut batch);
        }
        self.commit(batch);
    }

    /// Signing out: Google's calendars and events leave Flumen, and so do the
    /// links between tasks and events. Tasks stay as they are.
    pub fn sign_out_google(&mut self) {
        let mut batch = vec![];
        let google: Vec<CalendarId> = self
            .calendars
            .all
            .values()
            .filter(|c| c.is_google())
            .map(|c| c.id)
            .collect();
        for id in google {
            self.calendars.remove(id, &mut batch);
        }
        for task in std::mem::take(&mut self.calendars.links).into_keys() {
            batch.push(Change::TaskEventRemoved { task });
        }
        if self.calendars.google.take().is_some() {
            batch.push(Change::Google(None));
        }
        self.commit(batch);
    }

    /// Keeps one sync's result. Each field Google changed is set on its task
    /// only when the task still has the value the sync saw. A task joined to
    /// a checklist line takes a new title or done state through its line,
    /// and keeps its own when the line's note isn't loaded: the next sync
    /// sends it back to Google. Each link is kept after its task's changes,
    /// in the same batch where the task changes need no note.
    pub fn apply_task_sync(&mut self, steps: Vec<TaskSync>, now: Timestamp) {
        let mut batch = vec![];
        for step in steps {
            if let Some(task) = self.tasks.get(step.task).filter(|t| t.is_live()).cloned() {
                let joined = task.joined_line().is_some();
                let title = step
                    .title
                    .as_deref()
                    .filter(|_| task.display_title().trim() == step.seen.title)
                    .and_then(Title::parse);
                let done = step.done.filter(|_| task.is_done() == step.seen.done);
                if joined {
                    if let Some(title) = &title {
                        let _ = self.rename_task(step.task, title.as_str(), now);
                    }
                    if let Some(done) = done {
                        let _ = self.set_task_done(step.task, done, now);
                    }
                }
                self.tasks.update(step.task, &mut batch, |task| {
                    let mut changed = false;
                    if !joined {
                        if let Some(title) = &title {
                            changed |= task.set_title(title.as_str(), now);
                        }
                        if let Some(done) = done {
                            changed |= task.set_done(done, now);
                        }
                    }
                    if let Some(due) = step.due.filter(|_| task.due() == step.seen.due) {
                        changed |= task.set_due(Some(due), now);
                    }
                    changed
                });
            }
            match step.link {
                Some(link) => {
                    if self.calendars.links.get(&step.task) != Some(&link) {
                        self.calendars.links.insert(step.task, link.clone());
                        batch.push(Change::TaskEvent(link));
                    }
                }
                None => {
                    if self.calendars.links.remove(&step.task).is_some() {
                        batch.push(Change::TaskEventRemoved { task: step.task });
                    }
                }
            }
        }
        self.commit(batch);
    }

    /// Drops every task's link, as when Flumen's calendar was deleted in
    /// Google and a new one takes its place.
    pub fn drop_task_events(&mut self) {
        let mut batch = vec![];
        for task in std::mem::take(&mut self.calendars.links).into_keys() {
            batch.push(Change::TaskEventRemoved { task });
        }
        self.commit(batch);
    }
}

/// A new subscription's name until its first read: the link's host.
fn site_name(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    if host.is_empty() {
        "Calendar".into()
    } else {
        host.to_owned()
    }
}

#[cfg(test)]
#[path = "calendars_tests.rs"]
mod tests;
