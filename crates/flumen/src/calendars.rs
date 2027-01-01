//! Calendars in the app: when each `.ics` link is read and Google synced,
//! what Settings shows of them, and the events the Tasks and Focus pages
//! show. The network is `flumen_calendar`'s, on its own thread; this keeps
//! the schedule and hands each result to the library.

pub mod settings;
pub mod strip;

use crate::i18n::tr;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::time::Duration;

use flumen_calendar::google::sync::{SyncInput, apply};
use flumen_calendar::google::{ApiError, Client, Endpoints, TASK_CALENDAR, event_of};
use flumen_calendar::service::{
    Config, Done, GOOGLE_EVERY_MS, ICS_EVERY_MS, Job, KEEPS_GOOGLE_SIGNED_OUT, Service, backoff_ms,
    read_due, start_signed_out,
};
use flumen_calendar::{Event, Occurrence, Zone, ics, occurrences};
use flumen_model::{CalendarId, Day, Library, Persist, Timestamp};
use gpui::{App, AppContext, Context, Entity, Global};

use crate::clock::Clock;
use crate::shell::AppLibrary;

/// How often the schedule looks at what is due.
const TICK: Duration = Duration::from_secs(2);
/// How long after the last task change a sync waits, so typing a title
/// sends it once.
const QUIET_MS: i64 = 3000;

/// The app's calendars, for any view to read.
pub struct Calendars {
    library: Entity<AppLibrary>,
    service: Service,
    zone: Zone,
    /// Links being read now.
    reading: HashSet<CalendarId>,
    /// Why a link's last read failed, and how many failed in a row.
    problems: HashMap<CalendarId, (String, u32)>,
    /// When a failed link is tried again, in the clock's milliseconds.
    retry_at: HashMap<CalendarId, i64>,
    pub google: Google,
    cache: RefCell<Cache>,
    /// The clock's minute at the last tick.
    minute: i64,
}

#[derive(Default)]
pub struct Google {
    pub signed_in: bool,
    pub signing_in: bool,
    pub syncing: bool,
    /// Google refused the sign-in, so nothing syncs until the next one.
    pub needs_sign_in: bool,
    pub problem: Option<String>,
    pub synced_at: Option<Timestamp>,
    /// Counts sign-ins and sign-outs, so a sync that started before one is
    /// dropped when it ends.
    generation: u64,
    failures: u32,
    next_at: i64,
    /// What the tasks were when the last sync started or ended.
    seen: u64,
    /// What the tasks were when the running sync started.
    sent: u64,
    changed_at: Option<i64>,
    /// Why the sign-in last failed.
    pub sign_in_problem: Option<String>,
}

#[derive(Default)]
struct Cache {
    /// The library's calendars the events came from, and whether Google's
    /// were among them.
    made_from: Option<(u64, bool)>,
    events: Vec<Event>,
    /// The last few spans asked for, latest last, and their occurrences,
    /// so the pages that show events work them out once per change.
    spans: Vec<(Day, Day, Vec<Occurrence>)>,
}

/// How many spans the cache keeps.
const CACHED_SPANS: usize = 4;

pub struct CalendarsHandle(pub Entity<Calendars>);

impl Global for CalendarsHandle {}

/// What a launch says about Google.
pub struct GoogleSetup {
    pub endpoints: Endpoints,
    pub task_calendar: String,
}

impl GoogleSetup {
    /// `--google-endpoint` takes only a stand-in on this computer, so a
    /// flag can never send the sign-in anywhere else.
    pub fn from_flags(
        endpoint: Option<&str>,
        task_calendar: Option<&str>,
    ) -> Result<GoogleSetup, String> {
        let endpoints = match endpoint {
            None => Endpoints::google(),
            Some(url) => {
                let parsed = flumen_calendar::net::Url::parse(url)
                    .filter(|u| u.is_loopback() && !u.secure)
                    .ok_or("--google-endpoint needs a stand-in such as http://127.0.0.1:5000")?;
                Endpoints::local(&format!("http://{}:{}", parsed.host, parsed.port))
            }
        };
        let task_calendar = task_calendar
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(TASK_CALENDAR)
            .to_owned();
        Ok(GoogleSetup {
            endpoints,
            task_calendar,
        })
    }
}

pub fn init(library: Entity<AppLibrary>, data_dir: PathBuf, setup: GoogleSetup, cx: &mut App) {
    let service = Service::start(Config {
        data_dir,
        endpoints: setup.endpoints,
        client: Client::built_in(),
        task_calendar: setup.task_calendar,
    });
    let signed_in = service.signed_in();
    let done = service.done.clone();
    let entity = cx.new(|cx: &mut Context<Calendars>| {
        cx.spawn(async move |this, cx| {
            while let Ok(result) = done.recv().await {
                if this.update(cx, |this, cx| this.done(result, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        let now = Clock::now(cx).as_millis();
        Calendars {
            library,
            service,
            zone: Zone::system(),
            reading: HashSet::new(),
            problems: HashMap::new(),
            retry_at: HashMap::new(),
            google: Google {
                signed_in,
                // The first sync waits a moment, so startup has the machine.
                next_at: now + 1500,
                ..Google::default()
            },
            cache: RefCell::default(),
            minute: 0,
        }
    });
    // A data folder whose sign-in is gone shows no Google events.
    if !signed_in {
        entity.update(cx, |this, cx| {
            this.library.update(cx, |library, cx| {
                if start_signed_out(library, KEEPS_GOOGLE_SIGNED_OUT) {
                    cx.notify();
                }
            });
        });
    }
    cx.set_global(CalendarsHandle(entity));
}

pub fn get(cx: &App) -> Option<Entity<Calendars>> {
    cx.try_global::<CalendarsHandle>().map(|h| h.0.clone())
}

/// What the tasks a sync sends are now, cheaply.
fn fingerprint(library: &AppLibrary) -> u64 {
    let mut hasher = DefaultHasher::new();
    for task in library.all_tasks() {
        if task.due().is_none() && library.task_event(task.id()).is_none() {
            continue;
        }
        task.id().to_bytes().hash(&mut hasher);
        task.title().hash(&mut hasher);
        task.due().hash(&mut hasher);
        task.is_done().hash(&mut hasher);
        task.is_live().hash(&mut hasher);
        task.repeat().hash(&mut hasher);
    }
    hasher.finish()
}

/// The events of every calendar that shows. Google's show only while signed
/// in, so those a Mac keeps without a sign-in wait for it.
fn shown_events<P: Persist>(library: &Library<P>, signed_in: bool) -> Vec<Event> {
    let mut events = vec![];
    for calendar in library.calendars() {
        if !calendar.shown || (calendar.is_google() && !signed_in) {
            continue;
        }
        for (_, body) in library.calendar_entries(calendar.id) {
            if calendar.is_google() {
                if let Some(event) = serde_json::from_str(body).ok().as_ref().and_then(event_of) {
                    events.push(event);
                }
            } else {
                events.extend(ics::parse(body).events);
            }
        }
    }
    events
}

impl Calendars {
    pub fn can_sign_in(&self) -> bool {
        self.service.can_sign_in()
    }

    pub fn reading(&self, id: CalendarId) -> bool {
        self.reading.contains(&id)
    }

    pub fn problem(&self, id: CalendarId) -> Option<&str> {
        self.problems.get(&id).map(|(why, _)| why.as_str())
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        let due: Vec<(CalendarId, String, Option<String>)> = self
            .library
            .read(cx)
            .calendars()
            .into_iter()
            .filter_map(|c| {
                let url = c.url()?;
                let waiting = match self.retry_at.get(&c.id) {
                    Some(at) => now.as_millis() >= *at,
                    None => read_due(c.read_at, now, ICS_EVERY_MS),
                };
                (waiting && !self.reading.contains(&c.id))
                    .then(|| (c.id, url.to_owned(), c.token.clone()))
            })
            .collect();
        for (id, url, etag) in due {
            self.read(id, url, etag, cx);
        }
        if self.google.signed_in && !self.google.needs_sign_in && !self.google.syncing {
            let seen = fingerprint(self.library.read(cx));
            let ms = now.as_millis();
            if seen != self.google.seen {
                self.google.seen = seen;
                self.google.changed_at = Some(ms);
            }
            // A change waits for the backoff after a failure like any sync.
            let changed = self.google.failures == 0
                && self.google.changed_at.is_some_and(|at| ms - at >= QUIET_MS);
            if changed || ms >= self.google.next_at {
                self.sync(cx);
            }
        }
        // "In 25 min" moves on with the clock, once a minute.
        let minute = now.as_millis() / 60_000;
        if minute != self.minute {
            self.minute = minute;
            cx.notify();
        }
    }

    fn read(&mut self, id: CalendarId, url: String, etag: Option<String>, cx: &mut Context<Self>) {
        self.reading.insert(id);
        self.retry_at.remove(&id);
        // A link whose events aren't kept yet is read in full.
        let etag = etag.filter(|_| self.library.read(cx).calendar_entries(id).next().is_some());
        self.service.send(Job::ReadIcs {
            calendar: id,
            url,
            etag,
        });
        cx.notify();
    }

    /// Reads a link now.
    pub fn refresh(&mut self, id: CalendarId, cx: &mut Context<Self>) {
        let found = self
            .library
            .read(cx)
            .calendar(id)
            .and_then(|c| Some((c.url()?.to_owned(), c.token.clone())));
        if let Some((url, etag)) = found
            && !self.reading.contains(&id)
        {
            self.read(id, url, etag, cx);
        }
    }

    /// Subscribes to a link and reads it at once.
    pub fn subscribe(&mut self, text: &str, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let now = Clock::now(cx);
        let id = self
            .library
            .update(cx, |library, cx| {
                let id = library.subscribe_ics(text, now);
                cx.notify();
                id
            })
            .map_err(|_| tr("Paste a link that starts with https:// or webcal://."))?;
        self.refresh(id, cx);
        Ok(())
    }

    pub fn remove(&mut self, id: CalendarId, cx: &mut Context<Self>) {
        self.problems.remove(&id);
        self.retry_at.remove(&id);
        self.library.update(cx, |library, cx| {
            library.remove_calendar(id);
            cx.notify();
        });
        cx.notify();
    }

    pub fn set_shown(&mut self, id: CalendarId, shown: bool, cx: &mut Context<Self>) {
        let google = self.library.update(cx, |library, cx| {
            library.set_calendar_shown(id, shown);
            cx.notify();
            library.calendar(id).is_some_and(|c| c.is_google())
        });
        if google && shown {
            self.google.next_at = 0;
        }
        cx.notify();
    }

    pub fn sync_now(&mut self, cx: &mut Context<Self>) {
        if self.google.signed_in && !self.google.syncing {
            self.sync(cx);
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let input = SyncInput::read(self.library.read(cx), &self.service.config.task_calendar);
        self.google.sent = fingerprint(self.library.read(cx));
        self.google.syncing = true;
        self.google.changed_at = None;
        self.service.send(Job::SyncGoogle {
            input,
            generation: self.google.generation,
        });
        cx.notify();
    }

    pub fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.google.signing_in {
            return;
        }
        self.google.signing_in = true;
        self.google.sign_in_problem = None;
        self.service.send(Job::SignIn);
        cx.notify();
    }

    pub fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.service.send(Job::CancelSignIn);
        self.google.signing_in = false;
        cx.notify();
    }

    /// Google's events leave Flumen, and the sign-in is forgotten. Google
    /// and the tasks are left as they are.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.service.send(Job::SignOut);
        self.library.update(cx, |library, cx| {
            library.sign_out_google();
            cx.notify();
        });
        let generation = self.google.generation + 1;
        self.google = Google {
            generation,
            ..Google::default()
        };
        cx.notify();
    }

    fn done(&mut self, done: Done, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        match done {
            Done::Ics { calendar, result } => {
                self.reading.remove(&calendar);
                match result {
                    Ok(read) => {
                        self.problems.remove(&calendar);
                        self.library.update(cx, |library, cx| {
                            library.calendar_read(calendar, read.unwrap_or_default(), now);
                            cx.notify();
                        });
                    }
                    Err(why) => {
                        let failures = self.problems.get(&calendar).map_or(0, |(_, n)| *n) + 1;
                        self.retry_at
                            .insert(calendar, now.as_millis() + backoff_ms(failures));
                        self.problems.insert(calendar, (why, failures));
                    }
                }
            }
            Done::Google {
                generation,
                outcome,
            } => {
                if generation != self.google.generation {
                    return;
                }
                self.google.syncing = false;
                let error = outcome.error.clone();
                // A task changed while the sync ran goes out with the next.
                let changed_meanwhile = fingerprint(self.library.read(cx)) != self.google.sent;
                self.library.update(cx, |library, cx| {
                    apply(library, outcome, now);
                    cx.notify();
                });
                self.google.seen = fingerprint(self.library.read(cx));
                if changed_meanwhile {
                    self.google.changed_at = Some(now.as_millis());
                }
                match error {
                    None => {
                        self.google.problem = None;
                        self.google.failures = 0;
                        self.google.synced_at = Some(now);
                        self.google.next_at = now.as_millis() + GOOGLE_EVERY_MS;
                    }
                    Some(ApiError::SignedOut) => {
                        self.google.needs_sign_in = true;
                        self.google.problem = Some(tr("Google asks you to sign in again.").into());
                    }
                    Some(other) => {
                        self.google.failures += 1;
                        let wait = backoff_ms(self.google.failures);
                        self.google.next_at = now.as_millis() + wait;
                        self.google.problem = Some(trf!(
                            "{problem}. Flumen tries again in {minutes} min.",
                            problem = other,
                            minutes = (wait / 60_000).max(1)
                        ));
                    }
                }
            }
            Done::SigningIn => {}
            Done::SignedIn(result) => {
                self.google.signing_in = false;
                match result {
                    Ok(()) => {
                        self.google.generation += 1;
                        self.google.signed_in = true;
                        self.google.needs_sign_in = false;
                        self.google.problem = None;
                        self.google.failures = 0;
                        self.sync(cx);
                    }
                    Err(why) => self.google.sign_in_problem = Some(why),
                }
            }
            Done::SignedOut => {}
        }
        cx.notify();
    }

    /// Every event of the shown calendars on the days `from` to `to`.
    pub fn occurrences(&self, from: Day, to: Day, cx: &App) -> Vec<Occurrence> {
        let library = self.library.read(cx);
        let made_from = Some((library.calendar_rev(), self.google.signed_in));
        let mut cache = self.cache.borrow_mut();
        if cache.made_from != made_from {
            *cache = Cache {
                made_from,
                events: shown_events(library, self.google.signed_in),
                spans: vec![],
            };
        }
        if let Some(at) = cache
            .spans
            .iter()
            .position(|(f, t, _)| (*f, *t) == (from, to))
        {
            let span = cache.spans.remove(at);
            let found = span.2.clone();
            cache.spans.push(span);
            return found;
        }
        let found = occurrences(&cache.events, from, to, &self.zone);
        if cache.spans.len() >= CACHED_SPANS {
            cache.spans.remove(0);
        }
        cache.spans.push((from, to, found.clone()));
        found
    }

    /// The next event to start after `now` within a day, with no all-day
    /// ones.
    pub fn next_event(&self, now: Timestamp, cx: &App) -> Option<Occurrence> {
        let today = Clock::today(cx);
        self.occurrences(today, today.plus(1), cx)
            .into_iter()
            .filter(|o| {
                !o.all_day && o.start > now.as_millis() && o.start - now.as_millis() <= 86_400_000
            })
            .min_by_key(|o| o.start)
    }

    /// An occurrence's time of day in the zone it shows in.
    pub fn clock_text(&self, ms: i64) -> String {
        let (h, m) = self.zone.to_local(ms, &self.zone).hour_minute();
        format!("{h:02}:{m:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{CalendarRead, Change, ListedCalendar, Snapshot};

    #[test]
    fn google_s_events_show_only_while_signed_in_and_links_always_do() {
        let now = Timestamp::from_millis(1000);
        let mut library: Library<Vec<Vec<Change>>> =
            Library::open(Snapshot::default(), vec![], now);
        let team = library
            .subscribe_ics("https://example.com/team.ics", now)
            .unwrap();
        let feed = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Team lunch\r\n\
            DTSTART;VALUE=DATE:20270111\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let listed = |id: &str, selected| ListedCalendar {
            id: id.into(),
            name: id.into(),
            selected,
        };
        library.list_google_calendars(vec![listed("me", true), listed("off", false)], None, now);
        let event = r#"{"id":"e1","summary":"Standup",
            "start":{"date":"2027-01-11"},"end":{"date":"2027-01-12"}}"#;
        let me = library.google_calendar("me").unwrap().id;
        let off = library.google_calendar("off").unwrap().id;
        for (id, key, body) in [(team, "", feed), (me, "e1", event), (off, "e1", event)] {
            let read = CalendarRead {
                name: None,
                token: None,
                full: true,
                entries: vec![(key.to_owned(), Some(body.to_owned()))],
            };
            library.calendar_read(id, read, now);
        }
        let titles = |signed_in| -> Vec<String> {
            let mut titles: Vec<String> = shown_events(&library, signed_in)
                .into_iter()
                .map(|e| e.title)
                .collect();
            titles.sort();
            titles
        };
        assert_eq!(titles(true), ["Standup", "Team lunch"]);
        assert_eq!(titles(false), ["Team lunch"]);
        assert_eq!(library.calendar_entries(me).count(), 1, "hidden, not gone");
    }
}
