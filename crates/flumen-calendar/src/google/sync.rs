//! One sync with Google: the account's calendars, the events of those that
//! show, and every task with a due date both ways through Flumen's own
//! calendar. It works from a copy of what it needs, made on the app's
//! thread, and hands back what to keep, so the app's state is never shared
//! with the network.
//!
//! The rules, agreed on 2026-11-19 and 2026-11-20:
//! - A task with a due date is an all-day event on that date in Flumen's
//!   calendar. A repeating task's event repeats by its RRULE, except one
//!   that repeats from when it is finished, which is a plain event Flumen
//!   moves after each check.
//! - A done task's event keeps its place, with a ✓ before its title. A task
//!   that was done before it ever had an event gets none.
//! - When a field changed on both sides since they last agreed, the later
//!   change wins. Fields that changed on one side only are each taken.
//! - An event deleted in Google leaves its task as it is, and the task stops
//!   syncing. A task deleted in Flumen, or whose date is cleared, deletes its
//!   event, which comes back if the task does.
//! - Nothing waits in a separate queue: what changed since the last sync is
//!   what differs from what the two last agreed on, so a change made with no
//!   network goes out at the next sync that reaches Google.

use std::collections::{BTreeMap, HashMap};

use flumen_model::{
    CalendarRead, Day, EventState, Library, ListedCalendar, Persist, Synced, TaskEvent, TaskFields,
    TaskId, TaskSync, Timestamp,
};
use serde_json::{Value, json};

use super::{
    Api, ApiError, LEGACY_TASK_CALENDAR, LEGACY_TASK_CALENDAR_MARK, Remote, TASK_CALENDAR,
    TASK_CALENDAR_MARK, day_text, done_title, event_id_for, moved,
    properties, remote_of, task_body, task_of, time_from_text, written_done,
};

/// One task as the sync sees it.
#[derive(Clone, PartialEq, Debug)]
pub struct TaskInput {
    pub id: TaskId,
    pub fields: TaskFields,
    pub live: bool,
    pub updated_at: Timestamp,
    /// The RRULE its event repeats by: a repeat from the due date.
    pub rule: Option<String>,
    /// Whether it repeats at all. A repeating task is never done.
    pub repeats: bool,
}

/// A Google calendar Flumen knows.
#[derive(Clone, PartialEq, Debug)]
pub struct Known {
    pub id: String,
    pub shown: bool,
    pub token: Option<String>,
}

/// What a sync starts from.
#[derive(Clone, PartialEq, Debug)]
pub struct SyncInput {
    pub tasks: Vec<TaskInput>,
    pub links: Vec<TaskEvent>,
    pub task_calendar: Option<String>,
    pub task_token: Option<String>,
    /// The name Flumen gives its calendar: "Flumen", or a test's own.
    pub task_calendar_name: String,
    pub known: Vec<Known>,
}

impl SyncInput {
    /// Copies what a sync needs out of the library.
    pub fn read<P: Persist>(library: &Library<P>, task_calendar_name: &str) -> SyncInput {
        let linked: std::collections::HashSet<TaskId> =
            library.task_events().map(|l| l.task).collect();
        let tasks = library
            .all_tasks()
            .filter(|task| linked.contains(&task.id()) || (task.is_live() && task.due().is_some()))
            .map(|task| {
                let repeat = task.repeat();
                TaskInput {
                    id: task.id(),
                    fields: TaskFields {
                        title: task.display_title().trim().to_owned(),
                        due: task.due(),
                        done: task.is_done(),
                    },
                    live: task.is_live(),
                    updated_at: task.updated_at(),
                    rule: repeat
                        .filter(|r| r.from() == flumen_model::RepeatFrom::Due)
                        .map(|r| r.rule().rrule()),
                    repeats: repeat.is_some(),
                }
            })
            .collect();
        let task_calendar = library.task_calendar();
        SyncInput {
            tasks,
            links: library.task_events().cloned().collect(),
            task_calendar: task_calendar.and_then(|c| c.google_id().map(str::to_owned)),
            task_token: task_calendar.and_then(|c| c.token.clone()),
            task_calendar_name: task_calendar_name.to_owned(),
            known: library
                .calendars()
                .into_iter()
                .filter(|c| !c.tasks)
                .filter_map(|c| {
                    Some(Known {
                        id: c.google_id()?.to_owned(),
                        shown: c.shown,
                        token: c.token.clone(),
                    })
                })
                .collect(),
        }
    }
}

/// What a sync brought, to keep with `apply`.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SyncOutcome {
    pub email: Option<String>,
    pub listed: Option<Vec<ListedCalendar>>,
    pub task_calendar: Option<String>,
    /// Flumen's calendar was gone, so every link goes before the steps.
    pub reset_links: bool,
    /// Each calendar's read, by Google's id.
    pub reads: Vec<(String, CalendarRead)>,
    pub steps: Vec<TaskSync>,
    /// Why the sync stopped early. What it did before that is kept.
    pub error: Option<ApiError>,
    /// Events written, and task changes taken from Google.
    pub pushed: usize,
    pub pulled: usize,
}

/// Keeps a sync's result in the library.
pub fn apply<P: Persist>(library: &mut Library<P>, outcome: SyncOutcome, now: Timestamp) {
    if outcome.reset_links {
        library.drop_task_events();
    }
    if let Some(email) = outcome.email {
        library.set_google_account(Some(flumen_model::GoogleAccount { email }));
    }
    if let Some(listed) = outcome.listed {
        library.list_google_calendars(listed, outcome.task_calendar.as_deref(), now);
    }
    for (google_id, read) in outcome.reads {
        if let Some(id) = library.google_calendar(&google_id).map(|c| c.id) {
            library.calendar_read(id, read, now);
        }
    }
    library.apply_task_sync(outcome.steps, now);
}

fn pick<T: PartialEq + Clone>(base: &T, local: &T, remote: &T, local_later: bool) -> T {
    match (local != base, remote != base) {
        (true, true) if local_later => local.clone(),
        (true, true) => remote.clone(),
        (true, false) => local.clone(),
        _ => remote.clone(),
    }
}

fn synced_of(remote: &Remote) -> Synced {
    Synced {
        title: remote.title.clone(),
        due: remote.due,
        done: remote.done,
        rule: remote.rule.clone(),
    }
}

/// The changes that bring `task`'s event `remote` (as `from`) to `to`. The
/// done state Flumen wrote goes with every patch, so an event written before
/// Flumen kept it gains it.
fn patch(task: TaskId, remote: Option<&Value>, from: &Synced, to: &Synced) -> Value {
    let mut body = json!({"extendedProperties": properties(task, to.done)});
    if from.title != to.title || from.done != to.done {
        body["summary"] = Value::String(done_title(&to.title, to.done));
    }
    if from.due != to.due {
        let days = to.due.days() - from.due.days();
        let shifted =
            remote.and_then(|r| Some((moved(&r["start"], days)?, moved(&r["end"], days)?)));
        let (start, end) = shifted.unwrap_or_else(|| {
            (
                json!({"date": day_text(to.due)}),
                json!({"date": day_text(to.due.plus(1))}),
            )
        });
        body["start"] = start;
        body["end"] = end;
    }
    if from.rule != to.rule {
        body["recurrence"] = json!(
            to.rule
                .iter()
                .map(|r| format!("RRULE:{r}"))
                .collect::<Vec<_>>()
        );
    }
    body
}

struct Run<'a, 'b> {
    api: &'a mut Api<'b>,
    calendar: String,
    out: SyncOutcome,
}

impl Run<'_, '_> {
    fn step(&mut self, task: &TaskInput, take: Option<&Synced>, link: Option<TaskEvent>) {
        let mut step = TaskSync {
            task: task.id,
            seen: task.fields.clone(),
            title: None,
            due: None,
            done: None,
            link,
        };
        if let Some(merged) = take {
            if merged.title != task.fields.title {
                step.title = Some(merged.title.clone());
            }
            if Some(merged.due) != task.fields.due {
                step.due = Some(merged.due);
            }
            if merged.done != task.fields.done && !task.repeats {
                step.done = Some(merged.done);
            }
            if step.title.is_some() || step.due.is_some() || step.done.is_some() {
                self.out.pulled += 1;
            }
        }
        self.out.steps.push(step);
    }

    fn link(
        task: TaskId,
        event: &str,
        state: EventState,
        synced: Synced,
        remote_at: Timestamp,
    ) -> TaskEvent {
        TaskEvent {
            task,
            event: event.to_owned(),
            state,
            synced,
            remote_at,
        }
    }

    fn updated(value: &Value, or: Timestamp) -> Timestamp {
        value["updated"]
            .as_str()
            .and_then(time_from_text)
            .unwrap_or(or)
    }

    /// What Flumen has for `task` now.
    fn local(task: &TaskInput, due: Day) -> Synced {
        Synced {
            title: task.fields.title.clone(),
            due,
            done: task.fields.done && !task.repeats,
            rule: task.rule.clone(),
        }
    }

    /// A task with a date and no event yet.
    fn insert(&mut self, task: &TaskInput, due: Day) -> Result<(), ApiError> {
        let local = Self::local(task, due);
        let body = task_body(
            task.id,
            &local.title,
            local.done,
            due,
            local.rule.as_deref(),
        );
        let id = event_id_for(task.id);
        match self.api.insert_event(&self.calendar, &body) {
            Ok(created) => {
                self.out.pushed += 1;
                let at = Self::updated(&created, task.updated_at);
                let link = Self::link(task.id, &id, EventState::Synced, local, at);
                self.step(task, None, Some(link));
                Ok(())
            }
            // The event is there already: a reply lost on the way, or a
            // second sign-in. It joins its task again.
            Err(ApiError::Conflict) => {
                let found = self.api.get_event(&self.calendar, &id)?;
                self.adopt(task, due, &found)
            }
            Err(other) => Err(other),
        }
    }

    /// Joins a task to an event Flumen wrote before, with nothing agreed:
    /// each field that differs takes the later side.
    fn adopt(&mut self, task: &TaskInput, due: Day, found: &Value) -> Result<(), ApiError> {
        let id = event_id_for(task.id);
        let local = Self::local(task, due);
        let Some(remote) = remote_of(found, None) else {
            self.step(
                task,
                None,
                Some(Self::link(
                    task.id,
                    &id,
                    EventState::Gone,
                    local,
                    task.updated_at,
                )),
            );
            return Ok(());
        };
        if remote.cancelled {
            self.step(
                task,
                None,
                Some(Self::link(
                    task.id,
                    &id,
                    EventState::Gone,
                    local,
                    remote.updated,
                )),
            );
            return Ok(());
        }
        let later = task.updated_at >= remote.updated;
        let theirs = synced_of(&remote);
        let merged = Synced {
            title: if later {
                local.title.clone()
            } else {
                theirs.title.clone()
            },
            due: if later { local.due } else { theirs.due },
            done: if later || task.repeats {
                local.done
            } else {
                theirs.done
            },
            rule: local.rule.clone(),
        };
        self.finish(task, Some(found), &theirs, merged, remote.updated)
    }

    /// Sends what Google lacks of `merged` and keeps the link.
    fn finish(
        &mut self,
        task: &TaskInput,
        remote: Option<&Value>,
        theirs: &Synced,
        merged: Synced,
        remote_at: Timestamp,
    ) -> Result<(), ApiError> {
        let id = event_id_for(task.id);
        let mut at = remote_at;
        // The done state Flumen wrote is out of date, such as after a check
        // taken off in Google, or on an event from before Flumen wrote it.
        let stale = remote.is_some_and(|r| written_done(r) != Some(merged.done));
        if *theirs != merged || stale {
            match self.api.patch_event(
                &self.calendar,
                &id,
                &patch(task.id, remote, theirs, &merged),
            ) {
                Ok(written) => {
                    self.out.pushed += 1;
                    at = Self::updated(&written, at);
                }
                Err(ApiError::NotFound | ApiError::Gone) => {
                    self.step(
                        task,
                        None,
                        Some(Self::link(task.id, &id, EventState::Gone, merged, at)),
                    );
                    return Ok(());
                }
                Err(other) => return Err(other),
            }
        }
        self.step(
            task,
            Some(&merged),
            Some(Self::link(
                task.id,
                &id,
                EventState::Synced,
                merged.clone(),
                at,
            )),
        );
        Ok(())
    }

    fn one(
        &mut self,
        task: &TaskInput,
        link: Option<&TaskEvent>,
        pulled: &HashMap<String, Value>,
        full: bool,
    ) -> Result<(), ApiError> {
        let due = task.fields.due.filter(|_| task.live);
        let Some(link) = link else {
            // A task already done when it first meets Google stays out of it,
            // so a first sign-in doesn't fill the calendar with old work.
            return match due {
                Some(due) if !task.fields.done => self.insert(task, due),
                _ => Ok(()),
            };
        };
        match (link.state, due) {
            (EventState::Gone, _) | (EventState::Removed, None) => Ok(()),
            // The task came back, so its event does too.
            (EventState::Removed, Some(due)) => {
                let local = Self::local(task, due);
                let mut body = task_body(
                    task.id,
                    &local.title,
                    local.done,
                    due,
                    local.rule.as_deref(),
                );
                body["status"] = json!("confirmed");
                match self.api.patch_event(&self.calendar, &link.event, &body) {
                    Ok(written) => {
                        self.out.pushed += 1;
                        let at = Self::updated(&written, task.updated_at);
                        self.step(
                            task,
                            None,
                            Some(Self::link(
                                task.id,
                                &link.event,
                                EventState::Synced,
                                local,
                                at,
                            )),
                        );
                        Ok(())
                    }
                    Err(ApiError::NotFound | ApiError::Gone) => self.insert(task, due),
                    Err(other) => Err(other),
                }
            }
            (EventState::Synced, due) => {
                let remote_json = pulled.get(&link.event);
                let agreed = (link.synced.title.as_str(), link.synced.done);
                let remote = remote_json.and_then(|json| remote_of(json, Some(agreed)));
                let deleted =
                    remote.as_ref().is_some_and(|r| r.cancelled) || (full && remote_json.is_none());
                if deleted {
                    let mut gone = link.clone();
                    gone.state = EventState::Gone;
                    self.step(task, None, Some(gone));
                    return Ok(());
                }
                let Some(due) = due else {
                    // Deleted in Flumen, or its date cleared.
                    self.api.delete_event(&self.calendar, &link.event)?;
                    self.out.pushed += 1;
                    let mut removed = link.clone();
                    removed.state = EventState::Removed;
                    self.step(task, None, Some(removed));
                    return Ok(());
                };
                let base = &link.synced;
                let local = Self::local(task, due);
                let theirs = remote.as_ref().map_or_else(|| base.clone(), synced_of);
                let remote_at = remote.as_ref().map_or(link.remote_at, |r| r.updated);
                let later = task.updated_at >= remote_at;
                let mut merged = Synced {
                    title: pick(&base.title, &local.title, &theirs.title, later),
                    due: pick(&base.due, &local.due, &theirs.due, later),
                    done: pick(&base.done, &local.done, &theirs.done, later),
                    // The repeat is Flumen's: Google is told it, never asked.
                    rule: local.rule.clone(),
                };
                if task.repeats {
                    merged.done = false;
                }
                if merged.title.trim().is_empty() {
                    merged.title = local.title.clone();
                }
                if remote_json.is_none() && theirs == merged {
                    // Nothing changed on either side.
                    if link.synced != merged {
                        let mut kept = link.clone();
                        kept.synced = merged;
                        self.step(task, None, Some(kept));
                    }
                    return Ok(());
                }
                // A move needs the event's own times, to keep a time of
                // day set in Google.
                let fetched = match remote_json {
                    None if merged.due != theirs.due => {
                        match self.api.get_event(&self.calendar, &link.event) {
                            Ok(found) => Some(found),
                            Err(ApiError::NotFound | ApiError::Gone) => {
                                let mut gone = link.clone();
                                gone.state = EventState::Gone;
                                self.step(task, None, Some(gone));
                                return Ok(());
                            }
                            Err(other) => return Err(other),
                        }
                    }
                    _ => None,
                };
                self.finish(
                    task,
                    remote_json.or(fetched.as_ref()),
                    &theirs,
                    merged,
                    remote_at,
                )
            }
        }
    }
}

/// One sync. It stops at the first call that fails, and what it did before
/// that is in the outcome; Flumen's calendar keeps its old token unless every
/// change it read was taken, so nothing read is lost.
pub fn sync(api: &mut Api, input: SyncInput) -> SyncOutcome {
    let mut out = SyncOutcome::default();
    let list = match api.calendar_list() {
        Ok(list) => list,
        Err(error) => {
            out.error = Some(error);
            return out;
        }
    };
    out.email = list.iter().find(|c| c.primary).map(|c| c.id.clone());
    let mut links: BTreeMap<TaskId, TaskEvent> =
        input.links.iter().map(|l| (l.task, l.clone())).collect();
    let mut token = input.task_token.clone();
    let mut task_calendar = input
        .task_calendar
        .clone()
        .filter(|id| list.iter().any(|c| &c.id == id));
    if input.task_calendar.is_some() && task_calendar.is_none() {
        out.reset_links = true;
        links.clear();
        token = None;
    }
    let mut listed: Vec<ListedCalendar> = list
        .iter()
        .map(|c| ListedCalendar {
            id: c.id.clone(),
            name: c.name.clone(),
            selected: c.selected,
        })
        .collect();
    if task_calendar.is_none() {
        // The calendar an older Focus made counts as the app's own, so a
        // sign-in after the rename keeps its events rather than making a
        // second calendar. Only for the real name: a test's stays its own.
        let legacy = input.task_calendar_name == TASK_CALENDAR;
        task_calendar = list
            .iter()
            .find(|c| {
                c.owner && c.name == input.task_calendar_name && c.description == TASK_CALENDAR_MARK
            })
            .or_else(|| {
                list.iter().find(|c| {
                    legacy
                        && c.owner
                        && c.name == LEGACY_TASK_CALENDAR
                        && c.description == LEGACY_TASK_CALENDAR_MARK
                })
            })
            .map(|c| c.id.clone());
        token = None;
    }
    let calendar = match task_calendar {
        Some(id) => id,
        None => match api.create_calendar(&input.task_calendar_name) {
            Ok(id) => {
                listed.push(ListedCalendar {
                    id: id.clone(),
                    name: input.task_calendar_name.clone(),
                    selected: true,
                });
                id
            }
            Err(error) => {
                out.listed = Some(listed);
                out.error = Some(error);
                return out;
            }
        },
    };
    out.listed = Some(listed.clone());
    out.task_calendar = Some(calendar.clone());

    let listing = match api.events(&calendar, token.as_deref()) {
        Ok(listing) => listing,
        Err(error) => {
            out.error = Some(error);
            return out;
        }
    };
    let pulled: HashMap<String, Value> = listing
        .events
        .iter()
        .filter_map(|e| Some((e["id"].as_str()?.to_owned(), e.clone())))
        .collect();
    let mut run = Run {
        api,
        calendar: calendar.clone(),
        out,
    };
    for task in &input.tasks {
        if let Err(error) = run.one(task, links.get(&task.id), &pulled, listing.full) {
            run.out.error = Some(error);
            return run.out;
        }
    }
    let mut out = run.out;
    // The calendar's own events that aren't tasks show like any other's.
    out.reads.push((
        calendar.clone(),
        CalendarRead {
            name: None,
            token: listing.token.clone(),
            full: listing.full,
            entries: listing
                .events
                .iter()
                .filter_map(|e| {
                    let id = e["id"].as_str()?.to_owned();
                    let keep = task_of(e).is_none() && e["status"].as_str() != Some("cancelled");
                    Some((id, keep.then(|| e.to_string())))
                })
                .collect(),
        },
    ));

    for each in &listed {
        if each.id == calendar {
            continue;
        }
        let known = input.known.iter().find(|k| k.id == each.id);
        let shown = known.map_or(each.selected, |k| k.shown);
        if !shown {
            continue;
        }
        let token = known.and_then(|k| k.token.clone());
        match api.events(&each.id, token.as_deref()) {
            Ok(listing) => out.reads.push((each.id.clone(), read_of(listing))),
            Err(error) => {
                out.error = Some(error);
                return out;
            }
        }
    }
    out
}

/// A shown calendar's events as entries. A cancelled series goes; a
/// cancelled time of a series stays, as the time it cancels.
fn read_of(listing: super::Listing) -> CalendarRead {
    CalendarRead {
        name: None,
        token: listing.token,
        full: listing.full,
        entries: listing
            .events
            .into_iter()
            .filter_map(|e| {
                let id = e["id"].as_str()?.to_owned();
                let gone =
                    e["status"].as_str() == Some("cancelled") && e["recurringEventId"].is_null();
                Some((id, (!gone).then(|| e.to_string())))
            })
            .collect(),
    }
}
