#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::time::Duration;

use flumen_model::{
    CalendarRead, Day, EventState, GoogleAccount, Library, ListedCalendar, Synced, TaskEvent,
    TaskFields, TaskSync, Timestamp,
};
use flumen_store::{Writer, start};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open(path: &Path) -> (Writer, Library<Writer>) {
    let (writer, snapshot) = start(path.to_owned()).wait().unwrap();
    let library = Library::open(snapshot, writer.clone(), t(1000));
    (writer, library)
}

#[test]
fn calendars_their_entries_task_links_and_the_account_survive_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let ics = library
        .subscribe_ics("https://example.com/team.ics", t(1000))
        .unwrap();
    library.calendar_read(
        ics,
        CalendarRead {
            name: Some("Team".into()),
            token: Some("\"e1\"".into()),
            full: true,
            entries: vec![(
                "".into(),
                Some("BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".into()),
            )],
        },
        t(2000),
    );
    library.set_google_account(Some(GoogleAccount {
        email: "me@example.com".into(),
    }));
    library.list_google_calendars(
        vec![ListedCalendar {
            id: "focus-cal".into(),
            name: "Focus".into(),
            selected: true,
        }],
        Some("focus-cal"),
        t(2000),
    );
    let task = library
        .add_task("Call the bank", Some(Day::from_days(20766)), t(2000))
        .unwrap();
    let link = TaskEvent {
        task,
        event: "focus1".into(),
        state: EventState::Synced,
        synced: Synced {
            title: "Call the bank".into(),
            due: Day::from_days(20766),
            done: false,
            rule: None,
        },
        remote_at: t(2500),
    };
    library.apply_task_sync(
        vec![TaskSync {
            task,
            seen: TaskFields {
                title: "Call the bank".into(),
                due: Some(Day::from_days(20766)),
                done: false,
            },
            title: None,
            due: Some(Day::from_days(20767)),
            done: None,
            link: Some(link.clone()),
        }],
        t(3000),
    );
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((writer, library));

    let (writer, mut library) = open(&path);
    assert_eq!(library.calendars().len(), 2);
    let team = library.calendar(ics).unwrap();
    assert_eq!(
        (team.name.as_str(), team.token.as_deref(), team.read_at),
        ("Team", Some("\"e1\""), Some(t(2000)))
    );
    assert_eq!(
        library.calendar_entries(ics).collect::<Vec<_>>(),
        vec![("", "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n")]
    );
    assert!(library.task_calendar().is_some_and(|c| c.tasks && c.shown));
    assert_eq!(library.task_event(task), Some(&link));
    assert_eq!(
        library.task(task).unwrap().due(),
        Some(Day::from_days(20767)),
        "the date Google moved"
    );
    assert_eq!(library.google_account().unwrap().email, "me@example.com");

    // Signing out and removing the subscription leave no calendar rows.
    library.sign_out_google();
    library.remove_calendar(ics);
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((writer, library));
    let (writer, library) = open(&path);
    assert!(library.calendars().is_empty());
    assert!(library.task_event(task).is_none());
    assert!(library.google_account().is_none());
    assert_eq!(library.task(task).unwrap().title(), "Call the bank");
    drop((writer, library));
    let conn = rusqlite::Connection::open(&path).unwrap();
    let entries: i64 = conn
        .query_row("SELECT count(*) FROM calendar_entry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(entries, 0);
}
