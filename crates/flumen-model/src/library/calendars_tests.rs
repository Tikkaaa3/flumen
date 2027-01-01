use super::super::fixture::*;
use super::*;
use crate::calendar::{EventState, Synced, TaskFields};
use crate::{Day, Snapshot};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn day(n: i32) -> Day {
    Day::from_days(20_000 + n)
}

fn empty() -> Lib {
    Library::open(Snapshot::default(), Vec::new(), NOW)
}

fn read(entries: &[(&str, Option<&str>)], full: bool) -> CalendarRead {
    CalendarRead {
        name: Some("Work".into()),
        token: Some("t1".into()),
        full,
        entries: entries
            .iter()
            .map(|(k, b)| ((*k).to_owned(), b.map(str::to_owned)))
            .collect(),
    }
}

fn entries(lib: &Lib, id: CalendarId) -> Vec<(String, String)> {
    lib.calendar_entries(id)
        .map(|(k, b)| (k.to_owned(), b.to_owned()))
        .collect()
}

fn link(task: TaskId, title: &str, due: Day, done: bool) -> TaskEvent {
    TaskEvent {
        task,
        event: "focusabc".into(),
        state: EventState::Synced,
        synced: Synced {
            title: title.into(),
            due,
            done,
            rule: None,
        },
        remote_at: t(5),
    }
}

#[test]
fn a_link_is_subscribed_once_and_a_read_keeps_its_name_token_and_entries() {
    let mut lib = empty();
    assert_eq!(
        lib.subscribe_ics("not a link", NOW),
        Err(IcsRefused::NotALink)
    );
    let id = lib
        .subscribe_ics("webcal://example.com/a.ics", NOW)
        .unwrap();
    assert_eq!(
        lib.subscribe_ics(" https://example.com/a.ics ", NOW),
        Ok(id),
        "the same link is the same calendar"
    );
    assert_eq!(lib.calendar(id).unwrap().name, "example.com");
    let rev = lib.calendar_rev();
    lib.calendar_read(id, read(&[("", Some("BEGIN:VCALENDAR"))], true), t(2000));
    let calendar = lib.calendar(id).unwrap();
    assert_eq!(
        (
            calendar.name.as_str(),
            calendar.token.as_deref(),
            calendar.read_at
        ),
        ("Work", Some("t1"), Some(t(2000)))
    );
    assert_eq!(
        entries(&lib, id),
        vec![("".into(), "BEGIN:VCALENDAR".into())]
    );
    assert!(lib.calendar_rev() > rev, "the events moved");
}

#[test]
fn a_full_read_replaces_every_entry_and_a_partial_one_changes_only_its_own() {
    let mut lib = empty();
    let id = lib.subscribe_ics("https://example.com/a.ics", NOW).unwrap();
    lib.calendar_read(id, read(&[("a", Some("1")), ("b", Some("2"))], true), NOW);
    lib.calendar_read(id, read(&[("b", None), ("c", Some("3"))], false), NOW);
    assert_eq!(
        entries(&lib, id),
        vec![("a".into(), "1".into()), ("c".into(), "3".into())]
    );
    lib.calendar_read(id, read(&[("d", Some("4"))], true), NOW);
    assert_eq!(entries(&lib, id), vec![("d".into(), "4".into())]);
    recorded(&mut lib);
    lib.calendar_read(id, read(&[("d", Some("4"))], true), NOW);
    let batches = recorded(&mut lib);
    assert!(
        batches
            .iter()
            .flatten()
            .all(|c| matches!(c, Change::Calendar(_))),
        "an unchanged read rewrites no entry: {batches:?}"
    );
}

#[test]
fn removing_a_calendar_removes_its_entries_in_the_same_batch() {
    let mut lib = empty();
    let id = lib.subscribe_ics("https://example.com/a.ics", NOW).unwrap();
    let other = lib.subscribe_ics("https://example.com/b.ics", NOW).unwrap();
    lib.calendar_read(id, read(&[("a", Some("1")), ("b", Some("2"))], true), NOW);
    lib.calendar_read(other, read(&[("z", Some("9"))], true), NOW);
    recorded(&mut lib);
    lib.remove_calendar(id);
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            Change::CalendarEntryRemoved {
                calendar: id,
                key: "a".into()
            },
            Change::CalendarEntryRemoved {
                calendar: id,
                key: "b".into()
            },
            Change::CalendarRemoved { id },
        ]]
    );
    lib.calendar_read(id, read(&[("a", Some("1"))], true), NOW);
    assert!(
        lib.calendar(id).is_none(),
        "a read after removal adds nothing"
    );
    assert_eq!(entries(&lib, other), vec![("z".into(), "9".into())]);
}

#[test]
fn signing_out_removes_google_and_its_links_and_keeps_tasks_and_ics() {
    let mut lib = empty();
    let ics = lib.subscribe_ics("https://example.com/a.ics", NOW).unwrap();
    lib.set_google_account(Some(GoogleAccount {
        email: "me@example.com".into(),
    }));
    lib.list_google_calendars(
        vec![
            ListedCalendar {
                id: "me@example.com".into(),
                name: "Me".into(),
                selected: true,
            },
            ListedCalendar {
                id: "focus-cal".into(),
                name: "Focus".into(),
                selected: false,
            },
        ],
        Some("focus-cal"),
        NOW,
    );
    let me = lib.google_calendar("me@example.com").unwrap().id;
    assert!(lib.calendar(me).unwrap().shown);
    let own = lib.task_calendar().unwrap();
    assert!(own.shown, "Flumen's calendar shows its other events");
    let task = lib.add_task("Write", Some(day(1)), NOW).unwrap();
    lib.calendar_read(me, read(&[("e1", Some("{}"))], true), NOW);
    lib.apply_task_sync(
        vec![TaskSync {
            task,
            seen: TaskFields {
                title: "Write".into(),
                due: Some(day(1)),
                done: false,
            },
            title: None,
            due: None,
            done: None,
            link: Some(link(task, "Write", day(1), false)),
        }],
        NOW,
    );
    assert!(lib.task_event(task).is_some());
    assert!(lib.has_google());

    lib.sign_out_google();
    assert!(!lib.has_google(), "an .ics link isn't Google's");
    assert_eq!(lib.google_account(), None);
    assert!(lib.task_event(task).is_none(), "the link goes");
    assert_eq!(
        lib.calendars().iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![ics],
        "only the .ics calendar stays"
    );
    assert_eq!(entries(&lib, me), vec![]);
    let kept = lib.task(task).unwrap();
    assert_eq!((kept.title(), kept.due()), ("Write", Some(day(1))));
}

#[test]
fn a_calendar_no_longer_listed_goes_and_a_renamed_one_keeps_its_choice() {
    let mut lib = empty();
    let listed = |name: &str, selected| ListedCalendar {
        id: "x".into(),
        name: name.into(),
        selected,
    };
    lib.list_google_calendars(vec![listed("Team", false)], None, NOW);
    let id = lib.google_calendar("x").unwrap().id;
    assert!(!lib.calendar(id).unwrap().shown, "not shown in Google");
    lib.set_calendar_shown(id, true);
    lib.list_google_calendars(vec![listed("Team B", false)], None, NOW);
    let calendar = lib.calendar(id).unwrap();
    assert_eq!((calendar.name.as_str(), calendar.shown), ("Team B", true));
    lib.calendar_read(id, read(&[("e", Some("{}"))], true), NOW);
    lib.set_calendar_shown(id, false);
    assert_eq!(
        entries(&lib, id),
        vec![],
        "a hidden calendar forgets events"
    );
    assert_eq!(lib.calendar(id).unwrap().token, None);
    lib.list_google_calendars(vec![], None, NOW);
    assert!(lib.calendar(id).is_none());
}

#[test]
fn a_sync_sets_only_fields_that_did_not_change_in_flumen_meanwhile() {
    let mut lib = empty();
    let task = lib.add_task("Report", Some(day(1)), NOW).unwrap();
    let seen = TaskFields {
        title: "Report".into(),
        due: Some(day(1)),
        done: false,
    };
    // Renamed in Flumen while the sync ran.
    lib.rename_task(task, "Report v2", t(2000)).unwrap();
    lib.apply_task_sync(
        vec![TaskSync {
            task,
            seen,
            title: Some("Report from Google".into()),
            due: Some(day(3)),
            done: Some(true),
            link: Some(link(task, "Report from Google", day(3), true)),
        }],
        t(3000),
    );
    let kept = lib.task(task).unwrap();
    assert_eq!(
        (kept.title(), kept.due(), kept.is_done()),
        ("Report v2", Some(day(3)), true),
        "the later rename in Flumen wins, the date and the check come from Google"
    );
    assert_eq!(
        lib.task_event(task).unwrap().synced.title,
        "Report from Google",
        "the link says what Google has, so the next sync sends the rename"
    );
}

#[test]
fn a_sync_never_removes_a_task_and_a_dropped_link_leaves_it_whole() {
    let mut lib = empty();
    let task = lib.add_task("Keep me", Some(day(2)), NOW).unwrap();
    lib.apply_task_sync(
        vec![TaskSync {
            task,
            seen: TaskFields {
                title: "Keep me".into(),
                due: Some(day(2)),
                done: false,
            },
            title: Some("   ".into()),
            due: None,
            done: None,
            link: Some(link(task, "Keep me", day(2), false)),
        }],
        NOW,
    );
    assert_eq!(
        lib.task(task).unwrap().title(),
        "Keep me",
        "a blank title is refused"
    );
    lib.apply_task_sync(
        vec![TaskSync {
            task,
            seen: TaskFields {
                title: "Keep me".into(),
                due: Some(day(2)),
                done: false,
            },
            title: None,
            due: None,
            done: None,
            link: None,
        }],
        NOW,
    );
    assert!(lib.task_event(task).is_none());
    let kept = lib.task(task).unwrap();
    assert!(kept.is_live());
    assert_eq!((kept.title(), kept.due()), ("Keep me", Some(day(2))));
}
