//! Google Calendar: the sign-in, the few API calls Flumen makes, and what an
//! event's JSON means to Flumen. Flumen asks for exactly two scopes: reading
//! calendars, and writing only calendars Flumen created.

pub mod credential;
pub mod oauth;
pub mod sync;

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod sync_tests;

use std::time::{Duration, Instant};

use flumen_model::{Day, TaskId, Timestamp};
use serde_json::{Value, json};

use crate::event::{Event, When};
use crate::net::{Http, Request, Response, encode};
use crate::zone::{Local, Zone};

/// What a sign-in asks for, and nothing wider: the list of calendars, the
/// events on them to read, and a calendar of Flumen's own to write to.
pub const SCOPES: &str = "https://www.googleapis.com/auth/calendar.calendarlist.readonly \
    https://www.googleapis.com/auth/calendar.events.readonly \
    https://www.googleapis.com/auth/calendar.app.created";

/// The name of the calendar Flumen creates for tasks.
pub const TASK_CALENDAR: &str = "Flumen";

/// The description Flumen gives its calendar, so a second sign-in finds it.
pub const TASK_CALENDAR_MARK: &str = "Flumen keeps your tasks with a due date here.";

/// The name and description of the task calendar an older Focus made, which
/// a sign-in after the rename finds and keeps using.
pub const LEGACY_TASK_CALENDAR: &str = "Focus";
pub const LEGACY_TASK_CALENDAR_MARK: &str = "Focus keeps your tasks with a due date here.";

/// The private property on a task's event that names its task. It, the
/// done property, and the `focus` start of an event id are what the app
/// wrote on Google as Focus, kept so the events made before the rename
/// are still known as the app's own.
pub const TASK_PROPERTY: &str = "focusTask";

/// The fields Flumen reads of an event, asked for so Google sends no more.
const EVENT_FIELDS: &str = "items(id,status,summary,start,end,recurrence,recurringEventId,\
    originalStartTime,updated,extendedProperties),nextPageToken,nextSyncToken";

/// The app's OAuth client, compiled in from `FLUMEN_GOOGLE_CLIENT_ID` and
/// `FLUMEN_GOOGLE_CLIENT_SECRET`, else `FOCUS_GOOGLE_CLIENT_ID` and
/// `FOCUS_GOOGLE_CLIENT_SECRET`, the names from before the rename. A build
/// without them can't sign in.
#[derive(Clone)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Client { .. }")
    }
}

impl Client {
    pub fn built_in() -> Option<Client> {
        let set = |v: Option<&'static str>| v.map(str::trim).filter(|v| !v.is_empty());
        let id = set(option_env!("FLUMEN_GOOGLE_CLIENT_ID"))
            .or(set(option_env!("FOCUS_GOOGLE_CLIENT_ID")))?;
        let secret = set(option_env!("FLUMEN_GOOGLE_CLIENT_SECRET"))
            .or(set(option_env!("FOCUS_GOOGLE_CLIENT_SECRET")))?;
        (!id.is_empty() && !secret.is_empty()).then(|| Client {
            id: id.to_owned(),
            secret: secret.to_owned(),
        })
    }
}

/// Where Google's servers are, or a local stand-in for them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Endpoints {
    pub api: String,
    pub token: String,
    pub auth: String,
}

impl Endpoints {
    pub fn google() -> Endpoints {
        Endpoints {
            api: "https://www.googleapis.com/calendar/v3".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
        }
    }

    /// A stand-in on this computer at `base`, such as `http://127.0.0.1:5000`.
    pub fn local(base: &str) -> Endpoints {
        let base = base.trim_end_matches('/');
        Endpoints {
            api: format!("{base}/calendar/v3"),
            token: format!("{base}/token"),
            auth: format!("{base}/auth"),
        }
    }
}

/// Why a call failed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ApiError {
    /// No answer: the network is off or the server unreachable.
    Network(String),
    /// Google no longer takes the sign-in.
    SignedOut,
    /// A sync token Google no longer takes: read in full again.
    Gone,
    NotFound,
    /// An event with that id already exists.
    Conflict,
    Status(u16, String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network(reason) => write!(f, "Google can\u{2019}t be reached ({reason})"),
            ApiError::SignedOut => f.write_str("Google asks you to sign in again"),
            ApiError::Gone => f.write_str("Google reset the sync"),
            ApiError::NotFound => f.write_str("Google has no such item"),
            ApiError::Conflict => f.write_str("Google already has that item"),
            ApiError::Status(code, _) => write!(f, "Google refused the request ({code})"),
        }
    }
}

/// The calls Flumen makes, with the access token kept fresh from the sign-in.
pub struct Api<'a> {
    http: &'a dyn Http,
    endpoints: &'a Endpoints,
    client: &'a Client,
    refresh: String,
    access: Option<(String, Instant)>,
}

/// One calendar in the account's list.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ListEntry {
    pub id: String,
    pub name: String,
    pub primary: bool,
    pub selected: bool,
    pub owner: bool,
    pub description: String,
}

/// What reading a calendar's events brought.
#[derive(Clone, PartialEq, Debug)]
pub struct Listing {
    pub events: Vec<Value>,
    pub token: Option<String>,
    /// Whether this was every event, not only the changes since a token.
    pub full: bool,
}

fn status_error(response: &Response) -> ApiError {
    match response.status {
        404 => ApiError::NotFound,
        409 => ApiError::Conflict,
        410 => ApiError::Gone,
        code => {
            let reason = response
                .json()
                .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
                .unwrap_or_default();
            ApiError::Status(code, reason)
        }
    }
}

impl<'a> Api<'a> {
    pub fn new(
        http: &'a dyn Http,
        endpoints: &'a Endpoints,
        client: &'a Client,
        refresh: String,
    ) -> Api<'a> {
        Api {
            http,
            endpoints,
            client,
            refresh,
            access: None,
        }
    }

    /// A fresh access token from the sign-in.
    fn access(&mut self) -> Result<String, ApiError> {
        if let Some((token, until)) = &self.access
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let request = Request::get(&self.endpoints.token).form(&[
            ("client_id", &self.client.id),
            ("client_secret", &self.client.secret),
            ("refresh_token", &self.refresh),
            ("grant_type", "refresh_token"),
        ]);
        let response = self
            .http
            .send(&request)
            .map_err(|e| ApiError::Network(e.0))?;
        let body = response.json().unwrap_or(Value::Null);
        if response.status == 400 || response.status == 401 {
            return Err(match body["error"].as_str() {
                Some("invalid_grant") => ApiError::SignedOut,
                _ => status_error(&response),
            });
        }
        if response.status != 200 {
            return Err(status_error(&response));
        }
        let token = body["access_token"]
            .as_str()
            .ok_or_else(|| ApiError::Status(200, "no access token".into()))?
            .to_owned();
        let life = body["expires_in"]
            .as_u64()
            .unwrap_or(3600)
            .saturating_sub(60);
        self.access = Some((token.clone(), Instant::now() + Duration::from_secs(life)));
        Ok(token)
    }

    /// Sends a call with the access token, and once more with a new one if
    /// Google says the old one ran out.
    fn call(&mut self, request: Request) -> Result<Response, ApiError> {
        for attempt in 0..2 {
            let token = self.access()?;
            let signed = request
                .clone()
                .header("Authorization", format!("Bearer {token}"));
            let response = self
                .http
                .send(&signed)
                .map_err(|e| ApiError::Network(e.0))?;
            if response.status == 401 && attempt == 0 {
                self.access = None;
                continue;
            }
            if (200..300).contains(&response.status) {
                return Ok(response);
            }
            return Err(if response.status == 401 {
                ApiError::SignedOut
            } else {
                status_error(&response)
            });
        }
        Err(ApiError::SignedOut)
    }

    fn json(&mut self, request: Request) -> Result<Value, ApiError> {
        let response = self.call(request)?;
        Ok(response.json().unwrap_or(Value::Null))
    }

    fn calendar_url(&self, calendar: &str) -> String {
        format!("{}/calendars/{}", self.endpoints.api, encode(calendar))
    }

    pub fn calendar_list(&mut self) -> Result<Vec<ListEntry>, ApiError> {
        let mut all = vec![];
        let mut page: Option<String> = None;
        loop {
            let mut url = format!(
                "{}/users/me/calendarList?maxResults=250",
                self.endpoints.api
            );
            if let Some(page) = &page {
                url.push_str(&format!("&pageToken={}", encode(page)));
            }
            let body = self.json(Request::get(url))?;
            for item in body["items"].as_array().into_iter().flatten() {
                let Some(id) = item["id"].as_str() else {
                    continue;
                };
                all.push(ListEntry {
                    id: id.to_owned(),
                    name: item["summaryOverride"]
                        .as_str()
                        .or(item["summary"].as_str())
                        .unwrap_or(id)
                        .to_owned(),
                    primary: item["primary"].as_bool().unwrap_or(false),
                    selected: item["selected"].as_bool().unwrap_or(false),
                    owner: item["accessRole"].as_str() == Some("owner"),
                    description: item["description"].as_str().unwrap_or("").to_owned(),
                });
            }
            match body["nextPageToken"].as_str() {
                Some(next) => page = Some(next.to_owned()),
                None => return Ok(all),
            }
        }
    }

    /// Creates a calendar Flumen owns, and returns its id.
    pub fn create_calendar(&mut self, name: &str) -> Result<String, ApiError> {
        let url = format!("{}/calendars", self.endpoints.api);
        let body = self.json(Request::get(url).json(
            "POST",
            &json!({"summary": name, "description": TASK_CALENDAR_MARK}),
        ))?;
        body["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ApiError::Status(200, "no calendar id".into()))
    }

    /// A calendar's events: the changes since `token`, or all of them. A
    /// token Google no longer takes reads all of them.
    pub fn events(&mut self, calendar: &str, token: Option<&str>) -> Result<Listing, ApiError> {
        match self.events_once(calendar, token) {
            Err(ApiError::Gone) if token.is_some() => self.events_once(calendar, None),
            other => other,
        }
    }

    fn events_once(&mut self, calendar: &str, token: Option<&str>) -> Result<Listing, ApiError> {
        let mut events = vec![];
        let mut page: Option<String> = None;
        loop {
            let mut url = format!(
                "{}/events?maxResults=250&fields={}",
                self.calendar_url(calendar),
                encode(EVENT_FIELDS)
            );
            match token {
                Some(token) => url.push_str(&format!("&syncToken={}", encode(token))),
                None => url.push_str("&showDeleted=false"),
            }
            if let Some(page) = &page {
                url.push_str(&format!("&pageToken={}", encode(page)));
            }
            let body = self.json(Request::get(url))?;
            events.extend(body["items"].as_array().into_iter().flatten().cloned());
            if let Some(next) = body["nextPageToken"].as_str() {
                page = Some(next.to_owned());
                continue;
            }
            return Ok(Listing {
                events,
                token: body["nextSyncToken"].as_str().map(str::to_owned),
                full: token.is_none(),
            });
        }
    }

    pub fn get_event(&mut self, calendar: &str, id: &str) -> Result<Value, ApiError> {
        let url = format!("{}/events/{}", self.calendar_url(calendar), encode(id));
        self.json(Request::get(url))
    }

    pub fn insert_event(&mut self, calendar: &str, body: &Value) -> Result<Value, ApiError> {
        let url = format!("{}/events", self.calendar_url(calendar));
        self.json(Request::get(url).json("POST", body))
    }

    pub fn patch_event(
        &mut self,
        calendar: &str,
        id: &str,
        body: &Value,
    ) -> Result<Value, ApiError> {
        let url = format!("{}/events/{}", self.calendar_url(calendar), encode(id));
        self.json(Request::get(url).json("PATCH", body))
    }

    /// Deletes an event. One already gone counts as deleted.
    pub fn delete_event(&mut self, calendar: &str, id: &str) -> Result<(), ApiError> {
        let url = format!("{}/events/{}", self.calendar_url(calendar), encode(id));
        let mut request = Request::get(url);
        request.method = "DELETE";
        match self.call(request) {
            Ok(_) | Err(ApiError::NotFound) | Err(ApiError::Gone) => Ok(()),
            Err(other) => Err(other),
        }
    }

    /// Deletes a calendar Flumen created, for the end of a test.
    pub fn delete_calendar(&mut self, calendar: &str) -> Result<(), ApiError> {
        let mut request = Request::get(self.calendar_url(calendar));
        request.method = "DELETE";
        self.call(request).map(|_| ())
    }
}

/// The id Flumen gives a task's event: Google takes one made of the digits
/// and the letters a to v, so the same task always asks for the same id,
/// and a second insert after a lost reply finds the first.
pub fn event_id_for(task: TaskId) -> String {
    let mut id = String::from("focus");
    for b in task.to_bytes() {
        id.push_str(&format!("{b:02x}"));
    }
    id
}

/// The task an event of Flumen's calendar carries, if any.
pub fn task_of(event: &Value) -> Option<TaskId> {
    let text = event["extendedProperties"]["private"][TASK_PROPERTY].as_str()?;
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    TaskId::from_bytes(&bytes)
}

/// The ✓ a done task's event title starts with.
pub const DONE_MARK: char = '\u{2713}';

/// The private property on a task's event that says whether Flumen wrote it
/// done, so a title that itself starts with a ✓ isn't read as a check.
pub const DONE_PROPERTY: &str = "focusDone";

/// An event title as a task's title and done state, from the title alone:
/// for an event without `DONE_PROPERTY`.
pub fn split_done(summary: &str) -> (String, bool) {
    let trimmed = summary.trim();
    match trimmed.strip_prefix(DONE_MARK) {
        Some(rest) => (rest.trim().to_owned(), true),
        None => (trimmed.to_owned(), false),
    }
}

/// The done state Flumen last wrote on a task's event, if it wrote one.
pub fn written_done(event: &Value) -> Option<bool> {
    match event["extendedProperties"]["private"][DONE_PROPERTY].as_str() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

/// A task's event title as its task's title and done state. `written` is
/// the done state Flumen last wrote in `DONE_PROPERTY`, and `agreed` the
/// title and state both sides last agreed on, when there are any.
///
/// A title with no leading ✓ is never done. One with a ✓ reads either as
/// that whole title, not done, or as the rest, done. The reading that
/// matches what was agreed wins, so a task titled "✓ Pay rent" stays as it
/// is. Otherwise `written` decides, except that a ✓ newly typed in Google
/// on a title that had none checks the task.
pub fn read_done(
    summary: &str,
    written: Option<bool>,
    agreed: Option<(&str, bool)>,
) -> (String, bool) {
    let whole = summary.trim();
    let Some(rest) = whole.strip_prefix(DONE_MARK) else {
        return (whole.to_owned(), false);
    };
    let plain = (whole.to_owned(), false);
    let checked = (rest.trim().to_owned(), true);
    if let Some((title, done)) = agreed {
        for reading in [&plain, &checked] {
            if reading.0 == title && reading.1 == done {
                return reading.clone();
            }
        }
        // Only the check changed.
        for reading in [&plain, &checked] {
            if reading.0 == title {
                return reading.clone();
            }
        }
    }
    match (written, agreed) {
        (None | Some(true), _) => checked,
        (Some(false), Some((title, _))) if !title.trim_start().starts_with(DONE_MARK) => checked,
        (Some(false), _) => plain,
    }
}

/// A task's title and done state as its event's title.
pub fn done_title(title: &str, done: bool) -> String {
    if done {
        format!("{DONE_MARK} {title}")
    } else {
        title.to_owned()
    }
}

pub fn day_text(day: Day) -> String {
    let (y, m, d) = day.civil();
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn day_from_text(text: &str) -> Option<Day> {
    let t = text.get(..10)?;
    let mut parts = t.split('-');
    let y = parts.next()?.parse().ok()?;
    let m = parts.next()?.parse().ok()?;
    let d = parts.next()?.parse().ok()?;
    Day::from_civil(y, m, d)
}

pub fn time_from_text(text: &str) -> Option<Timestamp> {
    text.parse::<jiff::Timestamp>()
        .ok()
        .map(|at| Timestamp::from_millis(at.as_millisecond()))
}

/// What a task's event says about its task.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Remote {
    pub title: String,
    pub done: bool,
    pub due: Day,
    pub rule: Option<String>,
    pub updated: Timestamp,
    pub cancelled: bool,
    /// The event has a time of day, which Flumen leaves in Google.
    pub timed: bool,
}

/// Reads a task's event. Its day is the date it starts on, in the time it
/// was written in, so a time of day set in Google doesn't move the task.
/// `agreed` is the title and done state both sides last agreed on.
pub fn remote_of(event: &Value, agreed: Option<(&str, bool)>) -> Option<Remote> {
    let cancelled = event["status"].as_str() == Some("cancelled");
    let start = &event["start"];
    let (due, timed) = match (start["date"].as_str(), start["dateTime"].as_str()) {
        (Some(date), _) => (day_from_text(date), false),
        (None, Some(time)) => (day_from_text(time), true),
        (None, None) if cancelled => (Some(Day::from_days(0)), false),
        _ => (None, false),
    };
    let written = written_done(event);
    let (title, done) = read_done(event["summary"].as_str().unwrap_or(""), written, agreed);
    let rule = event["recurrence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(|line| line.strip_prefix("RRULE:").map(str::to_owned));
    Some(Remote {
        title,
        done,
        due: due?,
        rule,
        updated: event["updated"]
            .as_str()
            .and_then(time_from_text)
            .unwrap_or(Timestamp::from_millis(0)),
        cancelled,
        timed,
    })
}

/// A local time and zone from a Google `dateTime`, read in `zone` when it
/// names one the database knows.
fn google_time(value: &Value) -> Option<When> {
    if let Some(date) = value["date"].as_str() {
        return day_from_text(date).map(When::Date);
    }
    let text = value["dateTime"].as_str()?;
    let at = text.parse::<jiff::Timestamp>().ok()?.as_millisecond();
    let zone = value["timeZone"]
        .as_str()
        .and_then(Zone::named)
        .unwrap_or_else(|| {
            // The offset the text was written with.
            let naive = day_from_text(text).and_then(|day| {
                let clock = text.get(11..19)?;
                let h: u32 = clock.get(..2)?.parse().ok()?;
                let m: u32 = clock.get(3..5)?.parse().ok()?;
                let s: u32 = clock.get(6..8)?.parse().ok()?;
                Some(Local::new(day, h * 3600 + m * 60 + s).naive_ms())
            });
            naive.map_or(Zone::Utc, |naive| Zone::Fixed(((naive - at) / 1000) as i32))
        });
    Some(When::Time(zone.to_local(at, &Zone::Utc), zone))
}

/// An event from Google as Flumen shows it. A task's event is shown as its
/// task, so it is `None` here, and so is a cancelled series.
pub fn event_of(value: &Value) -> Option<Event> {
    if task_of(value).is_some() {
        return None;
    }
    let cancelled = value["status"].as_str() == Some("cancelled");
    let series = value["recurringEventId"].as_str();
    if cancelled && series.is_none() {
        return None;
    }
    let replaces = series.and_then(|_| google_time(&value["originalStartTime"]));
    let start = match google_time(&value["start"]) {
        Some(start) => start,
        // A cancelled time of a series may carry only the time it cancels.
        None if cancelled => replaces.clone()?,
        None => return None,
    };
    let mut event = Event::new(
        series.or(value["id"].as_str()).unwrap_or(""),
        value["summary"].as_str().unwrap_or("(No title)"),
        start,
    );
    event.end = google_time(&value["end"]);
    event.replaces = replaces;
    event.cancelled = cancelled;
    for line in value["recurrence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        crate::ics::recurrence_line(&mut event, line);
    }
    Some(event)
}

/// The fields Flumen writes on a task's event.
pub fn task_body(task: TaskId, title: &str, done: bool, due: Day, rule: Option<&str>) -> Value {
    json!({
        "id": event_id_for(task),
        "summary": done_title(title, done),
        "start": {"date": day_text(due)},
        "end": {"date": day_text(due.plus(1))},
        "recurrence": rule.map(|r| vec![format!("RRULE:{r}")]).unwrap_or_default(),
        "transparency": "transparent",
        "extendedProperties": properties(task, done),
    })
}

/// The private properties of a task's event. Both are always written, so a
/// patch that replaces them whole keeps the task's.
pub fn properties(task: TaskId, done: bool) -> Value {
    json!({"private": {TASK_PROPERTY: task.to_string(), DONE_PROPERTY: done.to_string()}})
}

/// Moves a `start` or `end` by `days`, keeping a time of day set in Google.
pub fn moved(value: &Value, days: i32) -> Option<Value> {
    if let Some(date) = value["date"].as_str() {
        return Some(json!({"date": day_text(day_from_text(date)?.plus(days))}));
    }
    let text = value["dateTime"].as_str()?;
    let day = day_from_text(text)?.plus(days);
    let mut out = value.clone();
    out["dateTime"] = Value::String(format!("{}{}", day_text(day), text.get(10..)?));
    Some(out)
}
