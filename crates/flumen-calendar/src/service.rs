//! The calendar thread: every network call runs here, one job at a time,
//! and each result goes back to the app on a channel. Signing in waits for
//! the browser on a thread of its own, so it never holds up a refresh.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use flumen_model::{CalendarId, CalendarRead, Library, Persist};

use crate::google::oauth::{SignIn, SignInError, open_browser};
use crate::google::sync::{SyncInput, SyncOutcome, sync};
use crate::google::{Api, ApiError, Client, Endpoints, credential};
use crate::net::{Http, NetError, Request, WinHttp};

/// How long each step of a request may take.
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// How long a sign-in waits for the browser.
pub const SIGN_IN_WAIT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub endpoints: Endpoints,
    pub client: Option<Client>,
    /// The name of Flumen's own calendar in Google.
    pub task_calendar: String,
}

pub enum Job {
    /// Reads an `.ics` link, asking for nothing when it hasn't changed
    /// since `etag`.
    ReadIcs {
        calendar: CalendarId,
        url: String,
        etag: Option<String>,
    },
    SyncGoogle {
        input: SyncInput,
        generation: u64,
    },
    SignIn,
    CancelSignIn,
    /// Forgets the sign-in. Google itself is left as it is.
    SignOut,
}

pub enum Done {
    /// `Ok(None)` when the link hasn't changed.
    Ics {
        calendar: CalendarId,
        result: Result<Option<CalendarRead>, String>,
    },
    Google {
        generation: u64,
        outcome: SyncOutcome,
    },
    /// The browser opened on Google's page.
    SigningIn,
    SignedIn(Result<(), String>),
    SignedOut,
}

pub struct Service {
    jobs: mpsc::Sender<Job>,
    pub done: async_channel::Receiver<Done>,
    target: String,
    pub config: Config,
}

impl Service {
    pub fn start(config: Config) -> Service {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (send, done) = async_channel::unbounded();
        let target = credential::target(&config.data_dir);
        credential::adopt_legacy(&config.data_dir, &target);
        let worker = Worker {
            config: config.clone(),
            target: target.clone(),
            send,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        std::thread::Builder::new()
            .name("calendar".into())
            .spawn(move || worker.run(inbox))
            .expect("the calendar thread starts");
        Service {
            jobs,
            done,
            target,
            config,
        }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Whether a sign-in is kept for this data folder.
    pub fn signed_in(&self) -> bool {
        credential::load(&self.target).is_some()
    }

    pub fn can_sign_in(&self) -> bool {
        self.config.client.is_some()
    }
}

struct Worker {
    config: Config,
    target: String,
    send: async_channel::Sender<Done>,
    cancel: Arc<AtomicBool>,
}

/// A network that couldn't even be set up, which every call reports.
struct NoNetwork(String);

impl Http for NoNetwork {
    fn send(&self, _: &Request) -> Result<crate::net::Response, NetError> {
        Err(NetError(self.0.clone()))
    }
}

impl Worker {
    fn run(self, inbox: mpsc::Receiver<Job>) {
        let http: Arc<dyn Http> = match WinHttp::new(TIMEOUT) {
            Ok(http) => Arc::new(http),
            Err(e) => Arc::new(NoNetwork(e.0)),
        };
        self.serve(http, inbox);
    }

    /// Runs each job in turn. A job that panics, such as on a feed Flumen
    /// reads wrong, answers with an error, and the next job still runs, so
    /// a later sign-out still forgets the sign-in.
    fn serve(&self, http: Arc<dyn Http>, inbox: mpsc::Receiver<Job>) {
        for job in inbox {
            let failed = Self::failed(&job);
            let done = match catch_unwind(AssertUnwindSafe(|| self.handle(&http, job))) {
                Ok(done) => done,
                Err(_) => failed,
            };
            if let Some(done) = done
                && self.send.send_blocking(done).is_err()
            {
                return;
            }
        }
    }

    /// What a job answers if it panics.
    fn failed(job: &Job) -> Option<Done> {
        const WHY: &str = "Flumen hit a problem reading it";
        match job {
            Job::ReadIcs { calendar, .. } => Some(Done::Ics {
                calendar: *calendar,
                result: Err(format!("{WHY}.")),
            }),
            Job::SyncGoogle { generation, .. } => Some(Done::Google {
                generation: *generation,
                outcome: SyncOutcome {
                    error: Some(ApiError::Status(0, WHY.into())),
                    ..SyncOutcome::default()
                },
            }),
            Job::SignIn => Some(Done::SignedIn(Err(format!("{WHY}.")))),
            Job::CancelSignIn => None,
            Job::SignOut => Some(Done::SignedOut),
        }
    }

    /// Does one job, and what to send back, if anything.
    fn handle(&self, http: &Arc<dyn Http>, job: Job) -> Option<Done> {
        Some(match job {
            Job::ReadIcs {
                calendar,
                url,
                etag,
            } => Done::Ics {
                calendar,
                result: read_ics(http.as_ref(), &url, etag.as_deref()),
            },
            Job::SyncGoogle { input, generation } => Done::Google {
                generation,
                outcome: self.sync(http.as_ref(), input),
            },
            Job::SignIn => {
                self.sign_in(http.clone());
                return None;
            }
            Job::CancelSignIn => {
                self.cancel.store(true, Ordering::SeqCst);
                return None;
            }
            Job::SignOut => {
                self.cancel.store(true, Ordering::SeqCst);
                let _ = credential::delete(&self.target);
                Done::SignedOut
            }
        })
    }

    fn sync(&self, http: &dyn Http, input: SyncInput) -> SyncOutcome {
        let (Some(client), Some(refresh)) = (&self.config.client, credential::load(&self.target))
        else {
            return SyncOutcome {
                error: Some(ApiError::SignedOut),
                ..SyncOutcome::default()
            };
        };
        let mut api = Api::new(http, &self.config.endpoints, client, refresh);
        sync(&mut api, input)
    }

    fn sign_in(&self, http: Arc<dyn Http>) {
        let Some(client) = self.config.client.clone() else {
            let _ = self.send.send_blocking(Done::SignedIn(Err(
                "This build of Flumen can\u{2019}t sign in to Google.".into(),
            )));
            return;
        };
        self.cancel.store(false, Ordering::SeqCst);
        let (endpoints, target, send, cancel) = (
            self.config.endpoints.clone(),
            self.target.clone(),
            self.send.clone(),
            self.cancel.clone(),
        );
        std::thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| {
                let pending = SignIn::begin(&endpoints, &client).map_err(|e| e.to_string())?;
                open_browser(&pending.url)?;
                let _ = send.send_blocking(Done::SigningIn);
                let refresh = pending
                    .finish(http.as_ref(), &endpoints, &client, SIGN_IN_WAIT, &cancel)
                    .map_err(|e: SignInError| e.to_string())?;
                credential::save(&target, &refresh)
            }))
            .unwrap_or_else(|_| Err("Flumen hit a problem signing in.".into()));
            let _ = send.send_blocking(Done::SignedIn(result));
        });
    }
}

/// Whether Google's calendars and the links between tasks and events stay
/// when Flumen starts with no sign-in. On a Mac every new build starts that
/// way, because the Keychain gives a sign-in only to the build that saved it,
/// so only signing out removes them there.
pub const KEEPS_GOOGLE_SIGNED_OUT: bool = cfg!(target_os = "macos");

/// A start with no sign-in for the data folder: what came from Google leaves
/// the library unless it `keeps` it. Says whether the library changed.
pub fn start_signed_out<P: Persist>(library: &mut Library<P>, keeps: bool) -> bool {
    let clears = !keeps && library.has_google();
    if clears {
        library.sign_out_google();
    }
    clears
}

/// Reads an `.ics` link. A body that isn't a calendar is refused, so a
/// login page never replaces the events.
pub fn read_ics(
    http: &dyn Http,
    url: &str,
    etag: Option<&str>,
) -> Result<Option<CalendarRead>, String> {
    let mut request = Request::get(url).header("Accept", "text/calendar");
    if let Some(etag) = etag {
        request = request.header("If-None-Match", etag);
    }
    let response = http
        .send(&request)
        .map_err(|e| format!("The calendar can\u{2019}t be reached ({}).", e.0))?;
    if response.status == 304 {
        return Ok(None);
    }
    if !(200..300).contains(&response.status) {
        return Err(format!("The calendar answered {}.", response.status));
    }
    let text = response.text();
    if !text.contains("BEGIN:VCALENDAR") {
        return Err("That link doesn\u{2019}t lead to a calendar.".into());
    }
    let name = crate::ics::parse(&text).name;
    Ok(Some(CalendarRead {
        name,
        token: response.header("etag").map(str::to_owned),
        full: true,
        entries: vec![(String::new(), Some(text))],
    }))
}

/// How often an `.ics` link is read.
pub const ICS_EVERY_MS: i64 = 15 * 60 * 1000;
/// How often Google is synced when nothing in Flumen changed.
pub const GOOGLE_EVERY_MS: i64 = 5 * 60 * 1000;
/// How long a sync that failed waits before the next try, at most.
pub const MOST_BACKOFF_MS: i64 = 15 * 60 * 1000;

/// Whether a calendar last read at `read_at` is due to be read at `now`.
/// A clock set back reads it again rather than waiting for the old time.
pub fn read_due(
    read_at: Option<flumen_model::Timestamp>,
    now: flumen_model::Timestamp,
    every_ms: i64,
) -> bool {
    match read_at {
        None => true,
        Some(at) => {
            let since = now.as_millis() - at.as_millis();
            !(0..every_ms).contains(&since)
        }
    }
}

/// The wait after `failures` failed tries in a row: one minute, doubling,
/// up to fifteen.
pub fn backoff_ms(failures: u32) -> i64 {
    (60_000i64 << failures.saturating_sub(1).min(4)).min(MOST_BACKOFF_MS)
}

#[cfg(test)]
mod tests {
    use flumen_model::Timestamp;

    use super::*;

    #[test]
    fn an_ics_link_is_read_every_fifteen_minutes() {
        let t = |m: i64| Timestamp::from_millis(m * 60_000);
        assert!(read_due(None, t(0), ICS_EVERY_MS), "never read");
        assert!(!read_due(Some(t(0)), t(14), ICS_EVERY_MS));
        assert!(read_due(Some(t(0)), t(15), ICS_EVERY_MS));
        assert!(
            read_due(Some(t(30)), t(20), ICS_EVERY_MS),
            "a clock set back"
        );
        assert_eq!(
            (1..=7).map(backoff_ms).collect::<Vec<_>>(),
            vec![60_000, 120_000, 240_000, 480_000, 900_000, 900_000, 900_000]
        );
    }

    /// Feeds by address, and a panic for `/panic`.
    struct Feeds;

    impl Http for Feeds {
        fn send(&self, request: &Request) -> Result<crate::net::Response, NetError> {
            let body = match request.url.rsplit('/').next() {
                Some("panic") => panic!("a job that panics"),
                Some("hostile.ics") => {
                    "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Hostile\r\nBEGIN:VEVENT\r\n\
                    UID:a\r\nDTSTART:20261120T090000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=\u{c9}A\r\n\
                    DURATION:P9223372036854775807W\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
                }
                _ => "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Fine\r\nEND:VCALENDAR\r\n",
            };
            Ok(crate::net::Response {
                status: 200,
                headers: vec![],
                body: body.as_bytes().to_vec(),
            })
        }
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "calendars don't work on a Mac yet")]
    fn the_calendar_thread_outlives_a_hostile_feed_and_a_panic_and_still_signs_out() {
        let _turn = credential::IN_CREDENTIAL_MANAGER.lock();
        let dir = std::env::temp_dir().join(format!("flumen-worker-test-{}", std::process::id()));
        let target = credential::target(&dir);
        credential::save(&target, "refresh").unwrap();
        let (send, done) = async_channel::unbounded();
        let worker = Worker {
            config: Config {
                data_dir: dir,
                endpoints: Endpoints::local("http://127.0.0.1:9"),
                client: None,
                task_calendar: "Flumen".into(),
            },
            target: target.clone(),
            send,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let (jobs, inbox) = mpsc::channel();
        let calendar = |n: u8| CalendarId::from_bytes(&[n; 16]).unwrap();
        for (n, url) in [(1, "hostile.ics"), (2, "panic"), (3, "fine.ics")] {
            jobs.send(Job::ReadIcs {
                calendar: calendar(n),
                url: format!("http://127.0.0.1:9/{url}"),
                etag: None,
            })
            .unwrap();
        }
        jobs.send(Job::SignOut).unwrap();
        drop(jobs);
        let thread = std::thread::spawn(move || worker.serve(Arc::new(Feeds), inbox));
        let mut names = vec![];
        for n in 1..=3 {
            match done.recv_blocking().unwrap() {
                Done::Ics {
                    calendar: c,
                    result,
                } => {
                    assert_eq!(c, calendar(n));
                    names.push(result.map(|read| read.unwrap().name));
                }
                _ => panic!("an .ics answer"),
            }
        }
        assert_eq!(
            names[0],
            Ok(Some("Hostile".into())),
            "BYDAY=\u{c9}A is read"
        );
        assert!(names[1].as_ref().unwrap_err().contains("problem"));
        assert_eq!(names[2], Ok(Some("Fine".into())), "the next job still runs");
        assert!(matches!(done.recv_blocking().unwrap(), Done::SignedOut));
        thread.join().unwrap();
        let kept = credential::load(&target);
        let _ = credential::delete(&target);
        assert_eq!(kept, None, "the sign-out still forgot the sign-in");
    }

    #[test]
    fn a_link_that_isnt_a_calendar_or_cant_be_reached_is_refused() {
        let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let http = WinHttp::new(Duration::from_secs(2)).unwrap();
        let read = read_ics(&http, &format!("http://127.0.0.1:{port}/a.ics"), None);
        assert!(read.unwrap_err().contains("can\u{2019}t be reached"));
    }
}
