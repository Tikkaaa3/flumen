//! A stand-in for Google on `127.0.0.1`, for the sync tests: the token
//! endpoint, the calendar list, and the event calls Flumen makes, with sync
//! tokens, a 410 that resets them, paging, and failures on demand.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{Value, json};

use crate::net::decode;

pub struct FakeEvent {
    pub body: Value,
    pub seq: u64,
    pub deleted: bool,
}

pub struct FakeCalendar {
    pub id: String,
    pub summary: String,
    pub description: String,
    pub primary: bool,
    pub selected: bool,
    pub owner: bool,
    pub events: BTreeMap<String, FakeEvent>,
}

pub struct State {
    pub calendars: Vec<FakeCalendar>,
    pub seq: u64,
    /// Google's clock, in milliseconds, for `updated`.
    pub now: i64,
    pub page_size: usize,
    /// The next sync token answers 410 Gone.
    pub gone: bool,
    /// Refuse the refresh token.
    pub signed_out: bool,
    /// The permissions the token answer names, when it names them.
    pub granted: Option<String>,
    /// Answer 500 to this many calls from now on, after `fail_after` more
    /// succeed.
    pub fail_after: Option<usize>,
    /// Each call as `METHOD path`.
    pub log: Vec<String>,
    pub next_calendar: u32,
}

pub struct Fake {
    pub state: Arc<Mutex<State>>,
    pub port: u16,
    stop: Arc<Mutex<bool>>,
    thread: Option<JoinHandle<()>>,
}

fn rfc3339(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).unwrap().to_string()
}

impl Fake {
    /// Google with one account, `me@example.com`, and its primary calendar.
    pub fn start() -> Fake {
        let state = Arc::new(Mutex::new(State {
            calendars: vec![FakeCalendar {
                id: "me@example.com".into(),
                summary: "Me".into(),
                description: String::new(),
                primary: true,
                selected: true,
                owner: true,
                events: BTreeMap::new(),
            }],
            seq: 1,
            now: 1_800_000_000_000,
            page_size: 250,
            gone: false,
            signed_out: false,
            granted: None,
            fail_after: None,
            log: vec![],
            next_calendar: 1,
        }));
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(Mutex::new(false));
        let (shared, stopping) = (state.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if *stopping.lock().unwrap() {
                    return;
                }
                if let Ok(stream) = stream {
                    serve(stream, &shared);
                }
            }
        });
        Fake {
            state,
            port,
            stop,
            thread: Some(thread),
        }
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.state.lock().unwrap())
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        *self.stop.lock().unwrap() = true;
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl State {
    pub fn calendar(&mut self, id: &str) -> Option<&mut FakeCalendar> {
        self.calendars.iter_mut().find(|c| c.id == id)
    }

    fn tick(&mut self) -> (u64, i64) {
        self.seq += 1;
        self.now += 1000;
        (self.seq, self.now)
    }

    /// Changes an event as a person would in Google.
    pub fn edit(&mut self, calendar: &str, id: &str, change: impl FnOnce(&mut Value)) {
        let (seq, now) = self.tick();
        let event = self.calendar(calendar).unwrap().events.get_mut(id).unwrap();
        change(&mut event.body);
        event.body["updated"] = json!(rfc3339(now));
        event.seq = seq;
    }

    pub fn delete(&mut self, calendar: &str, id: &str) {
        let (seq, now) = self.tick();
        let event = self.calendar(calendar).unwrap().events.get_mut(id).unwrap();
        event.deleted = true;
        event.body["status"] = json!("cancelled");
        event.body["updated"] = json!(rfc3339(now));
        event.seq = seq;
    }

    pub fn add(&mut self, calendar: &str, mut body: Value) {
        let (seq, now) = self.tick();
        let id = body["id"].as_str().unwrap().to_owned();
        body["updated"] = json!(rfc3339(now));
        body["status"] = json!(body["status"].as_str().unwrap_or("confirmed"));
        self.calendar(calendar).unwrap().events.insert(
            id,
            FakeEvent {
                body,
                seq,
                deleted: false,
            },
        );
    }

    pub fn live(&self, calendar: &str) -> Vec<&Value> {
        self.calendars
            .iter()
            .find(|c| c.id == calendar)
            .map(|c| {
                c.events
                    .values()
                    .filter(|e| !e.deleted)
                    .map(|e| &e.body)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn find_calendar(&self, name: &str) -> Option<String> {
        self.calendars
            .iter()
            .find(|c| c.summary == name)
            .map(|c| c.id.clone())
    }
}

fn respond(stream: &mut TcpStream, status: u16, body: &Value) {
    let text = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

fn serve(mut stream: TcpStream, state: &Mutex<State>) {
    let mut data = vec![];
    let mut buffer = [0u8; 8192];
    let (head, body) = loop {
        let Ok(n) = stream.read(&mut buffer) else {
            return;
        };
        if n == 0 {
            return;
        }
        data.extend_from_slice(&buffer[..n]);
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..at]).into_owned();
            let length = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            while data.len() < at + 4 + length {
                let Ok(n) = stream.read(&mut buffer) else {
                    return;
                };
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buffer[..n]);
            }
            let body = String::from_utf8_lossy(&data[at + 4..]).into_owned();
            break (head, body);
        }
    };
    let mut line = head.lines().next().unwrap_or("").split_whitespace();
    let method = line.next().unwrap_or("").to_owned();
    let target = line.next().unwrap_or("").to_owned();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query: BTreeMap<String, String> = query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect();
    let mut state = state.lock().unwrap();
    state.log.push(format!("{method} {path}"));
    if let Some(after) = state.fail_after {
        if after == 0 {
            return respond(&mut stream, 500, &json!({"error": {"message": "injected"}}));
        }
        state.fail_after = Some(after - 1);
    }
    let parts: Vec<String> = path
        .split('/')
        .filter(|p| !p.is_empty())
        .map(decode)
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let (status, reply) = route(&mut state, &method, &parts, &query, body);
    respond(&mut stream, status, &reply);
}

fn route(
    state: &mut State,
    method: &str,
    parts: &[&str],
    query: &BTreeMap<String, String>,
    body: Value,
) -> (u16, Value) {
    let page = |items: Vec<Value>,
                query: &BTreeMap<String, String>,
                size: usize,
                token: Option<String>| {
        let from: usize = query
            .get("pageToken")
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        let to = (from + size).min(items.len());
        let mut reply = json!({"items": items[from..to].to_vec()});
        if to < items.len() {
            reply["nextPageToken"] = json!(to.to_string());
        } else if let Some(token) = token {
            reply["nextSyncToken"] = json!(token);
        }
        reply
    };
    match (method, parts) {
        ("POST", ["token"]) => {
            if state.signed_out {
                (400, json!({"error": "invalid_grant"}))
            } else {
                let mut reply = json!({"access_token": "fake-access", "expires_in": 3600,
                    "refresh_token": "fake-refresh"});
                if let Some(granted) = &state.granted {
                    reply["scope"] = json!(granted);
                }
                (200, reply)
            }
        }
        ("GET", ["calendar", "v3", "users", "me", "calendarList"]) => {
            let items: Vec<Value> = state
                .calendars
                .iter()
                .map(|c| {
                    json!({"id": c.id, "summary": c.summary, "description": c.description,
                       "primary": c.primary, "selected": c.selected,
                       "accessRole": if c.owner { "owner" } else { "reader" }})
                })
                .collect();
            (200, page(items, query, state.page_size, None))
        }
        ("POST", ["calendar", "v3", "calendars"]) => {
            let id = format!("cal{}@group.calendar.google.com", state.next_calendar);
            state.next_calendar += 1;
            state.calendars.push(FakeCalendar {
                id: id.clone(),
                summary: body["summary"].as_str().unwrap_or("").into(),
                description: body["description"].as_str().unwrap_or("").into(),
                primary: false,
                selected: true,
                owner: true,
                events: BTreeMap::new(),
            });
            (200, json!({"id": id, "summary": body["summary"]}))
        }
        ("DELETE", ["calendar", "v3", "calendars", id]) => {
            let before = state.calendars.len();
            state.calendars.retain(|c| c.id != *id);
            if state.calendars.len() < before {
                (204, Value::Null)
            } else {
                (404, Value::Null)
            }
        }
        ("GET", ["calendar", "v3", "calendars", id, "events"]) => {
            let size = state.page_size;
            let since = match query.get("syncToken") {
                Some(_) if state.gone => {
                    state.gone = false;
                    return (
                        410,
                        json!({"error": {"message": "Sync token is no longer valid"}}),
                    );
                }
                Some(token) => Some(token.trim_start_matches("tok-").parse::<u64>().unwrap_or(0)),
                None => None,
            };
            let seq = state.seq;
            let Some(calendar) = state.calendar(id) else {
                return (404, Value::Null);
            };
            let mut items: Vec<(u64, Value)> = calendar
                .events
                .values()
                .filter(|e| match since {
                    Some(since) => e.seq > since,
                    None => !e.deleted,
                })
                .map(|e| {
                    if e.deleted {
                        (
                            e.seq,
                            json!({"id": e.body["id"], "status": "cancelled",
                            "recurringEventId": e.body["recurringEventId"],
                            "originalStartTime": e.body["originalStartTime"]}),
                        )
                    } else {
                        (e.seq, e.body.clone())
                    }
                })
                .collect();
            items.sort_by_key(|(seq, _)| *seq);
            let items = items.into_iter().map(|(_, v)| v).collect();
            (200, page(items, query, size, Some(format!("tok-{seq}"))))
        }
        ("GET", ["calendar", "v3", "calendars", cal, "events", id]) => {
            match state.calendar(cal).and_then(|c| c.events.get(*id)) {
                Some(e) => (200, e.body.clone()),
                None => (404, Value::Null),
            }
        }
        ("POST", ["calendar", "v3", "calendars", cal, "events"]) => {
            let id = body["id"].as_str().unwrap_or("").to_owned();
            let exists = state.calendar(cal).map(|c| c.events.contains_key(&id));
            match exists {
                None => (404, Value::Null),
                Some(true) => (
                    409,
                    json!({"error": {"message": "The requested identifier already exists."}}),
                ),
                Some(false) => {
                    let mut body = body;
                    body["kind"] = json!("calendar#event");
                    state.add(cal, body);
                    (200, state.calendar(cal).unwrap().events[&id].body.clone())
                }
            }
        }
        ("PATCH", ["calendar", "v3", "calendars", cal, "events", id]) => {
            let (seq, now) = state.tick();
            let Some(event) = state.calendar(cal).and_then(|c| c.events.get_mut(*id)) else {
                return (404, Value::Null);
            };
            if event.deleted && body["status"].as_str() != Some("confirmed") {
                return (404, Value::Null);
            }
            for (k, v) in body.as_object().into_iter().flatten() {
                if k == "extendedProperties" {
                    // As Google does, a patch sets the properties it names
                    // and keeps the others.
                    for (scope, values) in v.as_object().into_iter().flatten() {
                        for (name, value) in values.as_object().into_iter().flatten() {
                            event.body[k][scope][name] = value.clone();
                        }
                    }
                } else {
                    event.body[k] = v.clone();
                }
            }
            event.deleted = event.body["status"].as_str() == Some("cancelled");
            event.body["updated"] = json!(rfc3339(now));
            event.seq = seq;
            (200, event.body.clone())
        }
        ("DELETE", ["calendar", "v3", "calendars", cal, "events", id]) => {
            let (seq, now) = state.tick();
            let Some(event) = state.calendar(cal).and_then(|c| c.events.get_mut(*id)) else {
                return (404, Value::Null);
            };
            if event.deleted {
                return (410, Value::Null);
            }
            event.deleted = true;
            event.body["status"] = json!("cancelled");
            event.body["updated"] = json!(rfc3339(now));
            event.seq = seq;
            (204, Value::Null)
        }
        _ => (
            404,
            json!({"error": {"message": format!("no route {method} {parts:?}")}}),
        ),
    }
}
