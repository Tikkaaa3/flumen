//! The sync against the real Google Calendar, for `scripts/check-google.ps1`.
//!   google_live            runs every check, then deletes what it made
//!   google_live --clean    only deletes what earlier runs made
//! It reads the sign-in from `FLUMEN_GOOGLE_TEST_REFRESH_TOKEN` and needs a
//! build with the client compiled in. It works only in calendars it creates,
//! named "Flumen test"; the account's own calendars are only counted, and no
//! title of theirs is printed.

// A check tool, like a test: a step that fails stops it with its message.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use flumen_calendar::google::sync::{SyncInput, SyncOutcome, apply, sync};
use flumen_calendar::google::{Api, Client, Endpoints, TASK_CALENDAR_MARK, day_text, event_id_for};
use flumen_calendar::net::WinHttp;
use flumen_model::{
    Change, Day, EventState, Library, Repeat, RepeatFrom, Rule, Snapshot, TaskId, Timestamp, Unit,
};
use serde_json::{Value, json};

const NAME: &str = "Flumen test";

type Lib = Library<Vec<Vec<Change>>>;

struct Live {
    http: WinHttp,
    endpoints: Endpoints,
    client: Client,
    refresh: String,
    lib: Lib,
    failures: u32,
}

fn now() -> Timestamp {
    Timestamp::now()
}

impl Live {
    fn api(&self) -> Api<'_> {
        Api::new(
            &self.http,
            &self.endpoints,
            &self.client,
            self.refresh.clone(),
        )
    }

    fn sync(&mut self) -> SyncOutcome {
        let input = SyncInput::read(&self.lib, NAME);
        let out = {
            let mut api = self.api();
            sync(&mut api, input)
        };
        apply(&mut self.lib, out.clone(), now());
        out
    }

    fn check(&mut self, ok: bool, what: &str) {
        if ok {
            println!("PASS {what}");
        } else {
            println!("FAIL {what}");
            self.failures += 1;
        }
    }

    fn calendar(&self) -> String {
        self.lib
            .task_calendar()
            .and_then(|c| c.google_id())
            .expect("the sync made Flumen test")
            .to_owned()
    }

    fn event(&self, task: TaskId) -> Value {
        let calendar = self.calendar();
        self.api()
            .get_event(&calendar, &event_id_for(task))
            .unwrap_or(Value::Null)
    }

    fn patch(&self, task: TaskId, body: Value) {
        let calendar = self.calendar();
        self.api()
            .patch_event(&calendar, &event_id_for(task), &body)
            .expect("the event can be changed through the API");
    }
}

/// Deletes every "Flumen test" calendar Flumen made.
fn clean(live: &Live) -> usize {
    let mut api = live.api();
    let Ok(list) = api.calendar_list() else {
        return 0;
    };
    let mut removed = 0;
    for each in list {
        if each.owner
            && each.name == NAME
            && each.description == TASK_CALENDAR_MARK
            && api.delete_calendar(&each.id).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Whether a Flumen test calendar holds an event titled `title`.
fn expect(live: &Live, title: &str) -> bool {
    let mut api = live.api();
    let Ok(list) = api.calendar_list() else {
        return false;
    };
    list.iter()
        .filter(|c| c.owner && c.name == NAME && c.description == TASK_CALENDAR_MARK)
        .any(|c| {
            api.events(&c.id, None).is_ok_and(|listing| {
                listing
                    .events
                    .iter()
                    .any(|e| e["summary"].as_str() == Some(title))
            })
        })
}

fn main() {
    let Some(client) = Client::built_in() else {
        eprintln!("google_live: this build has no Google client compiled in");
        std::process::exit(2);
    };
    let Some(refresh) = std::env::var("FLUMEN_GOOGLE_TEST_REFRESH_TOKEN")
        .or_else(|_| std::env::var("FOCUS_GOOGLE_TEST_REFRESH_TOKEN"))
        .ok()
        .filter(|t| !t.is_empty())
    else {
        eprintln!("google_live: FLUMEN_GOOGLE_TEST_REFRESH_TOKEN is not set");
        std::process::exit(2);
    };
    let mut live = Live {
        http: WinHttp::new(Duration::from_secs(30)).unwrap(),
        endpoints: Endpoints::google(),
        client,
        refresh,
        lib: Library::open(Snapshot::default(), Vec::new(), now()),
        failures: 0,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(at) = args.iter().position(|a| a == "--expect") {
        // What the app wrote: an event with this title in a Flumen test
        // calendar, which is then deleted.
        let title = args.get(at + 1).cloned().unwrap_or_default();
        let found = expect(&live, &title);
        live.check(
            found,
            &format!("the app wrote its task to Google as an event, {title:?}"),
        );
        println!("cleaned test calendars={}", clean(&live));
        std::process::exit(if live.failures > 0 { 1 } else { 0 });
    }
    let leftovers = clean(&live);
    println!("cleaned earlier test calendars={leftovers}");
    if args.iter().any(|a| a == "--clean") {
        return;
    }

    let today = Day::from_days((now().as_millis() / 86_400_000) as i32);
    let first = live.sync();
    if let Some(error) = &first.error {
        println!("FAIL the first sync: {error}");
        std::process::exit(
            if matches!(error, flumen_calendar::google::ApiError::SignedOut) {
                4
            } else {
                1
            },
        );
    }
    let shown: usize = live
        .lib
        .calendars()
        .iter()
        .filter(|c| !c.tasks)
        .map(|c| live.lib.calendar_entries(c.id).count())
        .sum();
    println!(
        "account calendars={} shown-events={shown}",
        live.lib.calendars().iter().filter(|c| !c.tasks).count()
    );
    live.check(
        live.lib.task_calendar().is_some(),
        "Flumen made its own calendar, Flumen test",
    );

    // 1. A task's date changed in Flumen moves its event within one sync.
    let task = live
        .lib
        .add_task("Flumen check: move me", Some(today.plus(2)), now())
        .unwrap();
    live.sync();
    let event = live.event(task);
    live.check(
        event["start"]["date"].as_str() == Some(&day_text(today.plus(2))),
        "a dated task becomes an all-day event on its date",
    );
    live.lib.set_due(task, Some(today.plus(4)), now());
    let out = live.sync();
    let event = live.event(task);
    live.check(
        out.error.is_none() && event["start"]["date"].as_str() == Some(&day_text(today.plus(4))),
        "a date changed in Flumen moves its event within one sync",
    );

    // 2. An event moved through the API moves its task within one sync.
    std::thread::sleep(Duration::from_millis(1500));
    live.patch(
        task,
        json!({"start": {"date": day_text(today.plus(6))}, "end": {"date": day_text(today.plus(7))}}),
    );
    let out = live.sync();
    live.check(
        out.error.is_none() && live.lib.task(task).unwrap().due() == Some(today.plus(6)),
        "an event moved in Google moves its task within one sync",
    );

    // 3. A done task's event gets a check, and unchecking takes it off.
    live.lib.set_task_done(task, true, now()).unwrap();
    live.sync();
    let event = live.event(task);
    live.check(
        event["summary"].as_str() == Some("\u{2713} Flumen check: move me")
            && event["start"]["date"].as_str() == Some(&day_text(today.plus(6))),
        "a done task's event stays where it is with a check before its title",
    );
    live.lib.set_task_done(task, false, now()).unwrap();
    live.sync();
    live.check(
        live.event(task)["summary"].as_str() == Some("Flumen check: move me"),
        "unchecking the task takes the check off",
    );

    // 4. A repeating task is a repeating event.
    let weekly = live
        .lib
        .add_task("Flumen check: weekly", Some(today.plus(1)), now())
        .unwrap();
    let rule = Rule::new(
        1,
        Unit::Weeks(flumen_model::Weekdays::of(today.plus(1).weekday())),
    )
    .unwrap();
    live.lib
        .set_repeat(weekly, Repeat::new(rule, RepeatFrom::Due), now());
    live.sync();
    let recurrence = live.event(weekly)["recurrence"].clone();
    live.check(
        recurrence == json!([format!("RRULE:{}", rule.rrule())]),
        "a repeating task is a repeating event",
    );

    // 5. An event deleted in Google leaves its task, which stops syncing.
    let calendar = live.calendar();
    live.api()
        .delete_event(&calendar, &event_id_for(weekly))
        .unwrap();
    live.sync();
    let kept = live.lib.task(weekly).unwrap();
    live.check(
        kept.is_live()
            && kept.title() == "Flumen check: weekly"
            && live.lib.task_event(weekly).map(|l| l.state) == Some(EventState::Gone),
        "an event deleted in Google leaves its task with its title and date",
    );

    // 6. A task deleted in Flumen deletes its event.
    live.lib.delete_task(task, now());
    live.sync();
    live.check(
        live.event(task)["status"].as_str() == Some("cancelled"),
        "a task deleted in Flumen deletes its event",
    );

    // 7. Signing out removes Google's events from Flumen and leaves Google and the tasks.
    live.lib.sign_out_google();
    let list = live.api().calendar_list().unwrap_or_default();
    live.check(
        live.lib.calendars().is_empty()
            && live.lib.task(weekly).is_some_and(|t| t.is_live())
            && list.iter().any(|c| c.id == calendar),
        "signing out removes Google's events from Flumen and leaves Google and the tasks",
    );

    let removed = clean(&live);
    println!("cleaned test calendars={removed}");
    if live.failures > 0 {
        std::process::exit(1);
    }
}
