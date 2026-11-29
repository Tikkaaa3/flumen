//! The sync against the fake Google on `127.0.0.1`. Nothing here reaches
//! the network.

use std::time::Duration;

use flumen_model::{
    Change, Day, EventState, Library, MonthDay, Repeat, RepeatFrom, Rule, Snapshot, TaskId,
    Timestamp, Unit,
};
use serde_json::{Value, json};

use super::fake::{Fake, FakeCalendar};
use super::sync::{SyncInput, SyncOutcome, apply, sync};
use super::{Api, ApiError, Client, Endpoints, event_id_for};
use crate::net::WinHttp;

type Lib = Library<Vec<Vec<Change>>>;

struct World {
    fake: Fake,
    http: WinHttp,
    endpoints: Endpoints,
    client: Client,
    lib: Lib,
    /// Flumen's clock, in milliseconds.
    now: i64,
}

fn day(n: i32) -> Day {
    Day::from_civil(2027, 1, 10).unwrap().plus(n)
}

impl World {
    fn new() -> World {
        let fake = Fake::start();
        let endpoints = Endpoints::local(&fake.base());
        let now = fake.with(|s| s.now);
        World {
            fake,
            http: WinHttp::new(Duration::from_secs(5)).unwrap(),
            endpoints,
            client: Client {
                id: "client".into(),
                secret: "secret".into(),
            },
            lib: Library::open(Snapshot::default(), Vec::new(), Timestamp::from_millis(now)),
            now,
        }
    }

    fn at(&mut self) -> Timestamp {
        self.now += 1000;
        Timestamp::from_millis(self.now)
    }

    /// Moves Flumen's clock past Google's, so the next change in Flumen is
    /// the later one.
    fn after_google(&mut self) -> Timestamp {
        self.now = self.now.max(self.fake.with(|s| s.now)) + 1000;
        Timestamp::from_millis(self.now)
    }

    fn sync(&mut self) -> SyncOutcome {
        let mut api = Api::new(&self.http, &self.endpoints, &self.client, "refresh".into());
        let out = sync(&mut api, SyncInput::read(&self.lib, "Flumen"));
        let now = self.at();
        apply(&mut self.lib, out.clone(), now);
        out
    }

    fn calendar(&self) -> String {
        self.fake
            .with(|s| s.find_calendar("Flumen"))
            .expect("Flumen made its calendar")
    }

    fn event(&self, task: TaskId) -> Value {
        let calendar = self.calendar();
        self.fake.with(|s| {
            s.calendar(&calendar).unwrap().events[&event_id_for(task)]
                .body
                .clone()
        })
    }

    fn edit(&self, task: TaskId, change: impl FnOnce(&mut Value)) {
        let calendar = self.calendar();
        self.fake
            .with(|s| s.edit(&calendar, &event_id_for(task), change));
    }

    fn add(&mut self, title: &str, due: Option<Day>) -> TaskId {
        let now = self.at();
        self.lib.add_task(title, due, now).unwrap()
    }
}

fn date_of(event: &Value) -> &str {
    event["start"]["date"].as_str().unwrap()
}

#[test]
fn the_first_sync_makes_the_flumen_calendar_and_an_all_day_event_per_dated_task() {
    let mut w = World::new();
    let dated = w.add("Write the report", Some(day(0)));
    let undated = w.add("Someday", None);
    let old = w.add("Done long ago", Some(day(-30)));
    let now = w.at();
    w.lib.set_task_done(old, true, now).unwrap();
    let weekly = w.add("Team notes", Some(day(1)));
    let rule = Rule::new(1, Unit::Weeks(flumen_model::Weekdays::of(day(1).weekday()))).unwrap();
    let now = w.at();
    w.lib
        .set_repeat(weekly, Repeat::new(rule, RepeatFrom::Due), now);
    let plants = w.add("Water the plants", Some(day(2)));
    let now = w.at();
    w.lib.set_repeat(
        plants,
        Repeat::new(Rule::new(3, Unit::Days).unwrap(), RepeatFrom::Finish),
        now,
    );

    let out = w.sync();
    assert_eq!(out.error, None);
    assert_eq!(w.lib.google_account().unwrap().email, "me@example.com");
    let calendar = w.calendar();
    assert!(
        w.lib
            .task_calendar()
            .is_some_and(|c| c.google_id() == Some(&calendar))
    );
    let report = w.event(dated);
    assert_eq!(
        (
            report["summary"].as_str(),
            date_of(&report),
            report["end"]["date"].as_str()
        ),
        (Some("Write the report"), "2027-01-10", Some("2027-01-11"))
    );
    assert_eq!(report["transparency"], "transparent");
    assert_eq!(
        w.event(weekly)["recurrence"],
        json!([format!("RRULE:{}", rule.rrule())])
    );
    assert_eq!(
        w.event(plants)["recurrence"],
        json!([]),
        "a repeat from when it is finished is a plain event Flumen moves"
    );
    assert!(w.lib.task_event(undated).is_none());
    assert!(
        w.lib.task_event(old).is_none(),
        "a task done before any sync stays out of Google"
    );
    assert_eq!(w.fake.with(|s| s.live(&calendar).len()), 3);

    // A second sync writes nothing.
    let out = w.sync();
    assert_eq!((out.pushed, out.pulled, out.error), (0, 0, None));
}

#[test]
fn a_date_moved_on_either_side_moves_the_other_within_one_sync() {
    let mut w = World::new();
    let task = w.add("Dentist", Some(day(0)));
    w.sync();
    let now = w.after_google();
    w.lib.set_due(task, Some(day(3)), now);
    w.sync();
    assert_eq!(
        date_of(&w.event(task)),
        "2027-01-13",
        "Flumen moved the event"
    );

    w.edit(task, |e| {
        e["start"] = json!({"date": "2027-01-20"});
        e["end"] = json!({"date": "2027-01-21"});
    });
    let out = w.sync();
    assert_eq!(out.pulled, 1);
    assert_eq!(
        w.lib.task(task).unwrap().due(),
        Some(day(10)),
        "Google moved the task"
    );
    assert_eq!(w.sync().pushed, 0, "and nothing goes back");

    // A time of day set in Google stays in Google, and the date still counts.
    w.edit(task, |e| {
        e["start"] = json!({"dateTime": "2027-01-22T09:30:00+01:00", "timeZone": "Europe/Berlin"});
        e["end"] = json!({"dateTime": "2027-01-22T10:00:00+01:00", "timeZone": "Europe/Berlin"});
    });
    w.sync();
    assert_eq!(w.lib.task(task).unwrap().due(), Some(day(12)));
    let now = w.after_google();
    w.lib.set_due(task, Some(day(13)), now);
    w.sync();
    assert_eq!(
        w.event(task)["start"]["dateTime"].as_str(),
        Some("2027-01-23T09:30:00+01:00"),
        "moving the task keeps the time Google has"
    );
}

#[test]
fn a_done_task_gets_a_check_on_its_event_and_unchecking_takes_it_off() {
    let mut w = World::new();
    let task = w.add("Buy milk", Some(day(0)));
    w.sync();
    let now = w.after_google();
    w.lib.set_task_done(task, true, now).unwrap();
    w.sync();
    let event = w.event(task);
    assert_eq!(event["summary"], "\u{2713} Buy milk");
    assert_eq!(date_of(&event), "2027-01-10", "the event stays where it is");
    let now = w.after_google();
    w.lib.set_task_done(task, false, now).unwrap();
    w.sync();
    assert_eq!(w.event(task)["summary"], "Buy milk");

    // A check added in Google checks the task, and its title stays clean.
    w.edit(task, |e| e["summary"] = json!("\u{2713} Buy oat milk"));
    w.sync();
    let kept = w.lib.task(task).unwrap();
    assert_eq!((kept.title(), kept.is_done()), ("Buy oat milk", true));
}

#[test]
fn a_title_that_starts_with_a_check_isnt_read_as_done() {
    let mut w = World::new();
    let task = w.add("\u{2713} Pay rent", Some(day(0)));
    w.sync();
    let event = w.event(task);
    assert_eq!(event["summary"], "\u{2713} Pay rent");
    assert_eq!(event["extendedProperties"]["private"]["focusDone"], "false");
    w.edit(task, |e| {
        e["start"] = json!({"date": "2027-01-12"});
        e["end"] = json!({"date": "2027-01-13"});
    });
    w.sync();
    let kept = w.lib.task(task).unwrap();
    assert_eq!(
        (kept.title(), kept.is_done(), kept.due()),
        ("\u{2713} Pay rent", false, Some(day(2))),
        "moved, and neither checked nor renamed"
    );
    assert_eq!(w.event(task)["summary"], "\u{2713} Pay rent");

    // Done, it gets a second check, which is all that comes off.
    let now = w.after_google();
    w.lib.set_task_done(task, true, now).unwrap();
    w.sync();
    let event = w.event(task);
    assert_eq!(event["summary"], "\u{2713} \u{2713} Pay rent");
    assert_eq!(event["extendedProperties"]["private"]["focusDone"], "true");
    assert!(
        super::task_of(&event) == Some(task),
        "the task's own property stays"
    );
    w.edit(task, |e| e["start"] = json!({"date": "2027-01-14"}));
    w.sync();
    let kept = w.lib.task(task).unwrap();
    assert_eq!((kept.title(), kept.is_done()), ("\u{2713} Pay rent", true));

    // Taking the check off in Google unchecks it, and keeps the title.
    w.edit(task, |e| e["summary"] = json!("\u{2713} Pay rent"));
    w.sync();
    let kept = w.lib.task(task).unwrap();
    assert_eq!((kept.title(), kept.is_done()), ("\u{2713} Pay rent", false));
    let event = w.event(task);
    assert_eq!(event["extendedProperties"]["private"]["focusDone"], "false");
    assert_eq!(event["summary"], "\u{2713} Pay rent");
}

#[test]
fn an_event_without_the_done_property_is_read_by_its_title() {
    use super::read_done;
    let check = |s: &str| format!("\u{2713} {s}");
    assert_eq!(read_done(&check("Old"), None, None), ("Old".into(), true));
    assert_eq!(read_done("Old", None, None), ("Old".into(), false));
    assert_eq!(
        read_done(&check("Rent"), Some(false), None),
        (check("Rent"), false),
        "the property says Flumen wrote it not done"
    );
    assert_eq!(
        read_done(&check(&check("Rent")), Some(true), None),
        (check("Rent"), true)
    );
    assert_eq!(
        read_done("Rent", Some(true), Some(("Rent", true))),
        ("Rent".into(), false),
        "the check was taken off in Google"
    );
}

#[test]
fn the_later_change_wins_when_both_sides_changed_the_same_field() {
    let mut w = World::new();
    let task = w.add("Plan", Some(day(0)));
    w.sync();
    // Flumen first, Google later: Google wins.
    let now = w.at();
    w.lib.rename_task(task, "Plan in Flumen", now).unwrap();
    w.fake.with(|s| s.now = now.as_millis() + 60_000);
    w.edit(task, |e| e["summary"] = json!("Plan in Google"));
    w.sync();
    assert_eq!(w.lib.task(task).unwrap().title(), "Plan in Google");
    assert_eq!(w.event(task)["summary"], "Plan in Google");

    // Google first, Flumen later: Flumen wins.
    w.edit(task, |e| e["summary"] = json!("Google again"));
    let now = w.after_google();
    w.lib.rename_task(task, "Flumen again", now).unwrap();
    w.sync();
    assert_eq!(w.lib.task(task).unwrap().title(), "Flumen again");
    assert_eq!(w.event(task)["summary"], "Flumen again");

    // Different fields on each side are both kept.
    w.edit(task, |e| e["summary"] = json!("Renamed in Google"));
    let now = w.after_google();
    w.lib.set_due(task, Some(day(5)), now);
    w.sync();
    let kept = w.lib.task(task).unwrap();
    assert_eq!(
        (kept.title(), kept.due()),
        ("Renamed in Google", Some(day(5)))
    );
    assert_eq!(date_of(&w.event(task)), "2027-01-15");
}

#[test]
fn an_event_deleted_in_google_leaves_its_task_and_stops_it_syncing() {
    let mut w = World::new();
    let task = w.add("Call the bank", Some(day(1)));
    w.sync();
    let calendar = w.calendar();
    w.fake.with(|s| s.delete(&calendar, &event_id_for(task)));
    w.sync();
    let kept = w.lib.task(task).unwrap();
    assert!(kept.is_live());
    assert_eq!((kept.title(), kept.due()), ("Call the bank", Some(day(1))));
    assert_eq!(w.lib.task_event(task).unwrap().state, EventState::Gone);
    let now = w.after_google();
    w.lib.set_due(task, Some(day(2)), now);
    let out = w.sync();
    assert_eq!(out.pushed, 0, "the task no longer syncs");
    assert_eq!(
        w.fake.with(|s| s.live(&calendar).len()),
        0,
        "and Flumen never brings the event back"
    );
}

#[test]
fn a_task_deleted_in_flumen_deletes_its_event_which_comes_back_with_it() {
    let mut w = World::new();
    let task = w.add("Old plan", Some(day(1)));
    w.sync();
    let now = w.after_google();
    w.lib.delete_task(task, now);
    w.sync();
    let calendar = w.calendar();
    assert_eq!(w.fake.with(|s| s.live(&calendar).len()), 0);
    assert_eq!(w.lib.task_event(task).unwrap().state, EventState::Removed);
    let now = w.after_google();
    w.lib.restore_task(task, now).unwrap();
    w.sync();
    assert_eq!(w.fake.with(|s| s.live(&calendar).len()), 1);
    assert_eq!(w.lib.task_event(task).unwrap().state, EventState::Synced);
    // Clearing the date takes the event away too.
    let now = w.after_google();
    w.lib.set_due(task, None, now);
    w.sync();
    assert_eq!(w.fake.with(|s| s.live(&calendar).len()), 0);
}

#[test]
fn a_repeating_task_moves_its_series_after_a_check() {
    let mut w = World::new();
    let task = w.add("Report", Some(day(0)));
    let rule = Rule::new(1, Unit::Months(MonthDay::On(10))).unwrap();
    let now = w.at();
    w.lib
        .set_repeat(task, Repeat::new(rule, RepeatFrom::Due), now);
    w.sync();
    let now = w.after_google();
    w.lib.complete_repeat(task, day(0), now).unwrap();
    w.sync();
    let event = w.event(task);
    assert_eq!(
        date_of(&event),
        "2027-02-10",
        "the series starts at the next time"
    );
    assert_eq!(
        event["recurrence"],
        json!([format!("RRULE:{}", rule.rrule())])
    );
    assert_eq!(event["summary"], "Report", "a repeating task is never done");
    // A changed rule in Google is put back: the repeat is Flumen's.
    w.edit(task, |e| e["recurrence"] = json!(["RRULE:FREQ=DAILY"]));
    w.sync();
    assert_eq!(
        w.event(task)["recurrence"],
        json!([format!("RRULE:{}", rule.rrule())])
    );
    assert_eq!(
        w.lib.task(task).unwrap().repeat().map(|r| r.rule()),
        Some(rule)
    );
}

#[test]
fn a_reset_sync_token_reads_everything_again_and_loses_nothing() {
    let mut w = World::new();
    let task = w.add("Keep", Some(day(0)));
    w.sync();
    w.edit(task, |e| e["summary"] = json!("Kept from Google"));
    w.fake.with(|s| s.gone = true);
    let out = w.sync();
    assert_eq!(out.error, None);
    assert_eq!(w.lib.task(task).unwrap().title(), "Kept from Google");
    let log = w.fake.with(|s| s.log.clone());
    assert!(
        log.iter().filter(|l| l.ends_with("/events")).count() >= 2,
        "it read again in full"
    );
}

#[test]
fn pages_of_events_are_all_read() {
    let mut w = World::new();
    w.fake.with(|s| {
        s.page_size = 2;
        for n in 0..5 {
            s.add(
                "me@example.com",
                json!({"id": format!("e{n}"), "summary": format!("Meeting {n}"),
                "start": {"date": "2027-01-11"}, "end": {"date": "2027-01-12"}}),
            );
        }
    });
    w.sync();
    let me = w.lib.google_calendar("me@example.com").unwrap().id;
    assert_eq!(w.lib.calendar_entries(me).count(), 5);
    // An event cancelled in Google leaves Flumen at the next sync.
    w.fake.with(|s| s.delete("me@example.com", "e3"));
    w.sync();
    assert_eq!(w.lib.calendar_entries(me).count(), 4);
}

#[test]
fn changes_made_offline_wait_and_go_out_when_google_is_back() {
    let mut w = World::new();
    let task = w.add("Offline", Some(day(0)));
    w.sync();
    let now = w.after_google();
    w.lib.set_due(task, Some(day(4)), now);
    let added = w.add("Made offline", Some(day(6)));
    // A closed port: the network is off as far as Flumen can tell.
    let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let offline = Endpoints::local(&format!("http://127.0.0.1:{port}"));
    let out = {
        let mut api = Api::new(&w.http, &offline, &w.client, "refresh".into());
        sync(&mut api, SyncInput::read(&w.lib, "Flumen"))
    };
    assert!(
        matches!(out.error, Some(ApiError::Network(_))),
        "{:?}",
        out.error
    );
    let now = w.at();
    apply(&mut w.lib, out, now);
    assert_eq!(
        w.lib.task(task).unwrap().due(),
        Some(day(4)),
        "Flumen works as before"
    );
    let out = w.sync();
    assert_eq!(out.error, None);
    assert_eq!(date_of(&w.event(task)), "2027-01-14");
    assert_eq!(date_of(&w.event(added)), "2027-01-16");
}

#[test]
fn a_sync_that_fails_halfway_loses_no_task_and_the_next_one_finishes() {
    let mut w = World::new();
    let tasks: Vec<TaskId> = (0..4)
        .map(|n| w.add(&format!("Task {n}"), Some(day(n))))
        .collect();
    w.sync();
    let calendar = w.calendar();
    for (n, task) in tasks.iter().enumerate() {
        w.edit(*task, |e| e["summary"] = json!(format!("Renamed {n}")));
    }
    let now = w.after_google();
    for task in &tasks {
        w.lib.set_due(*task, Some(day(20)), now);
    }
    // The token call, the list, the events, then two writes succeed.
    w.fake.with(|s| s.fail_after = Some(5));
    let out = w.sync();
    assert!(
        matches!(out.error, Some(ApiError::Status(500, _))),
        "{:?}",
        out.error
    );
    for task in &tasks {
        assert!(
            w.lib.task(*task).is_some_and(|t| t.is_live()),
            "no task is lost"
        );
    }
    w.fake.with(|s| s.fail_after = None);
    let out = w.sync();
    assert_eq!(out.error, None);
    for (n, task) in tasks.iter().enumerate() {
        let kept = w.lib.task(*task).unwrap();
        assert_eq!(
            kept.title(),
            format!("Renamed {n}"),
            "the rename read before the failure is kept"
        );
        assert_eq!(kept.due(), Some(day(20)));
        assert_eq!(date_of(&w.event(*task)), "2027-01-30");
    }
    assert_eq!(
        w.fake.with(|s| s.live(&calendar).len()),
        4,
        "no event twice"
    );
}

#[test]
fn a_lost_reply_or_a_second_sign_in_joins_the_event_again_without_a_copy() {
    let mut w = World::new();
    let task = w.add("Once only", Some(day(0)));
    w.sync();
    // Sign out and in again: the links go, the events stay in Google.
    w.lib.sign_out_google();
    assert!(w.lib.calendars().is_empty());
    assert_eq!(w.lib.task(task).unwrap().title(), "Once only", "tasks stay");
    let calendar = w.calendar();
    assert_eq!(
        w.fake.with(|s| s.live(&calendar).len()),
        1,
        "Google is left as it is"
    );
    let out = w.sync();
    assert_eq!(out.error, None);
    assert_eq!(
        w.calendar(),
        calendar,
        "the same Flumen calendar is found again"
    );
    assert_eq!(w.fake.with(|s| s.live(&calendar).len()), 1, "no copy");
    assert_eq!(w.lib.task_event(task).unwrap().state, EventState::Synced);
}

#[test]
fn a_refused_sign_in_stops_the_sync_and_keeps_everything() {
    let mut w = World::new();
    let task = w.add("Kept", Some(day(0)));
    w.sync();
    w.fake.with(|s| s.signed_out = true);
    let out = w.sync();
    assert_eq!(out.error, Some(ApiError::SignedOut));
    assert!(w.lib.task_event(task).is_some());
    assert!(w.lib.google_account().is_some());
}

#[test]
fn shown_calendars_bring_their_events_and_a_hidden_one_does_not() {
    let mut w = World::new();
    w.fake.with(|s| {
        s.calendars.push(super::fake::FakeCalendar {
            id: "team".into(),
            summary: "Team".into(),
            description: String::new(),
            primary: false,
            selected: false,
            owner: false,
            events: Default::default(),
        });
        s.add("team", json!({"id": "t1", "summary": "Team lunch",
            "start": {"dateTime": "2027-01-11T12:00:00Z"}, "end": {"dateTime": "2027-01-11T13:00:00Z"}}));
        s.add("me@example.com", json!({"id": "m1", "summary": "Mine",
            "start": {"date": "2027-01-11"}, "end": {"date": "2027-01-12"}}));
    });
    w.sync();
    let team = w.lib.google_calendar("team").unwrap().id;
    assert!(
        !w.lib.calendar(team).unwrap().shown,
        "not shown in Google, so not shown here"
    );
    assert_eq!(w.lib.calendar_entries(team).count(), 0);
    w.lib.set_calendar_shown(team, true);
    w.sync();
    let entries: Vec<String> = w
        .lib
        .calendar_entries(team)
        .map(|(k, _)| k.to_owned())
        .collect();
    assert_eq!(entries, vec!["t1"]);
    let me = w.lib.google_calendar("me@example.com").unwrap().id;
    let (_, body) = w.lib.calendar_entries(me).next().unwrap();
    let event = super::event_of(&serde_json::from_str(body).unwrap()).unwrap();
    assert_eq!(event.title, "Mine");
    // Flumen's own task events never show as events.
    let task = w.add("Not an event", Some(day(1)));
    w.sync();
    w.sync();
    let own = w.lib.task_calendar().unwrap().id;
    assert_eq!(w.lib.calendar_entries(own).count(), 0);
    assert!(super::event_of(&w.event(task)).is_none());
}

#[test]
fn a_sign_in_after_the_rename_keeps_the_calendar_focus_made() {
    let mut w = World::new();
    w.fake.with(|s| {
        s.calendars.push(FakeCalendar {
            id: "focus-made".into(),
            summary: super::LEGACY_TASK_CALENDAR.into(),
            description: super::LEGACY_TASK_CALENDAR_MARK.into(),
            primary: false,
            selected: true,
            owner: true,
            events: Default::default(),
        })
    });
    let task = w.add("Dated before the rename", Some(day(1)));
    w.sync();
    assert_eq!(
        w.lib.task_calendar().unwrap().google_id(),
        Some("focus-made"),
        "the old Focus calendar is the app's own again"
    );
    assert_eq!(
        w.fake.with(|s| s.find_calendar("Flumen")),
        None,
        "no second calendar is made"
    );
    assert!(w.fake.with(|s| {
        s.calendar("focus-made")
            .unwrap()
            .events
            .contains_key(&event_id_for(task))
    }));
}
