//! Notes that were synced on one computer and go on in another, against the
//! fake Google: a backup restored before the sign-in, after it, and once the
//! sign-in is lost. No task may get a second event, and nothing in Google may
//! be deleted unless the person deleted its task.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use flumen_model::{
    CalendarRead, Day, EventState, Library, Repeat, RepeatFrom, Rule, TaskEvent, TaskId, Timestamp,
    Unit,
};
use flumen_store::Writer;
use serde_json::{Value, json};

use super::fake::Fake;
use super::sync::{SyncInput, SyncOutcome, apply, sync};
use super::{Api, ApiError, Client, Endpoints, credential, event_id_for, task_of};
use crate::net::WinHttp;
use crate::service::{Config, Done, Job, KEEPS_GOOGLE_SIGNED_OUT, Service, start_signed_out};

const MAC: bool = true;
const PC: bool = false;
const ME: &str = "me@example.com";

/// One backup or restore runs at a time in a process.
static ONE_JOB: Mutex<()> = Mutex::new(());

fn day(n: i32) -> Day {
    Day::from_civil(2027, 1, 10).unwrap().plus(n)
}

fn client() -> Client {
    Client {
        id: "client".into(),
        secret: "secret".into(),
    }
}

/// Flumen open on a notes folder.
struct Flumen {
    library: Library<Writer>,
    writer: Writer,
    data: PathBuf,
}

impl Flumen {
    fn open(data: &Path) -> Flumen {
        std::fs::create_dir_all(data).unwrap();
        let (writer, snapshot) = flumen_store::start(data.join(flumen_store::DB_FILE))
            .wait()
            .unwrap();
        let library = Library::open(snapshot, writer.clone(), Timestamp::from_millis(1000));
        Flumen {
            library,
            writer,
            data: data.to_owned(),
        }
    }

    /// Quits and starts again with no sign-in, as a new build on a Mac does.
    fn reopen_signed_out(self, keeps: bool) -> Flumen {
        self.writer.flush(Duration::from_secs(5)).unwrap();
        let data = self.data.clone();
        drop(self);
        let mut flumen = Flumen::open(&data);
        start_signed_out(&mut flumen.library, keeps);
        flumen
    }

    fn sync(&mut self, google: &Fake) -> SyncOutcome {
        let http = WinHttp::new(Duration::from_secs(5)).unwrap();
        let (endpoints, client) = (Endpoints::local(&google.base()), client());
        let mut api = Api::new(&http, &endpoints, &client, "refresh".into());
        let out = sync(&mut api, SyncInput::read(&self.library, "Flumen"));
        apply(&mut self.library, out.clone(), now(google));
        assert_eq!(out.error, None);
        out
    }

    fn add(&mut self, title: &str, due: Day, google: &Fake) -> TaskId {
        self.library
            .add_task(title, Some(due), now(google))
            .unwrap()
    }

    fn links(&self) -> Vec<TaskEvent> {
        self.library.task_events().cloned().collect()
    }

    /// All the library knows of Google, to compare.
    fn google(&self) -> String {
        let calendars: Vec<_> = self
            .library
            .calendars()
            .into_iter()
            .filter(|c| c.is_google())
            .map(|c| {
                let entries: Vec<_> = self.library.calendar_entries(c.id).collect();
                (c, entries)
            })
            .collect();
        format!(
            "{:?} {calendars:?} {:?}",
            self.library.google_account(),
            self.links()
        )
    }
}

/// A moment after everything Google has seen so far.
fn now(google: &Fake) -> Timestamp {
    google.with(|s| {
        s.now += 1000;
        Timestamp::from_millis(s.now)
    })
}

/// The calls that change something in Google since the last look.
fn changes(google: &Fake) -> Vec<String> {
    google
        .with(|s| std::mem::take(&mut s.log))
        .into_iter()
        .filter(|call| !call.starts_with("GET ") && call != "POST /token")
        .collect()
}

fn deletions(calls: &[String]) -> usize {
    calls.iter().filter(|c| c.starts_with("DELETE ")).count()
}

/// The live events that belong to `task`, in every calendar.
fn events_of(google: &Fake, task: TaskId) -> Vec<Value> {
    google.with(|s| {
        let calendars: Vec<String> = s.calendars.iter().map(|c| c.id.clone()).collect();
        calendars
            .iter()
            .flat_map(|id| s.live(id))
            .filter(|e| task_of(e) == Some(task))
            .cloned()
            .collect()
    })
}

fn flumen_calendar(google: &Fake) -> String {
    google.with(|s| {
        assert_eq!(
            s.calendars.iter().filter(|c| c.summary == "Flumen").count(),
            1,
            "Flumen has one calendar"
        );
        s.find_calendar("Flumen").unwrap()
    })
}

/// A PC that syncs, and the tasks its backup holds.
struct Pc {
    google: Fake,
    flumen: Flumen,
    report: TaskId,
    weekly: TaskId,
    /// Done after it synced, so its event has a check.
    done: TaskId,
    /// Its event was deleted in Google, so it stays without one.
    unlinked: TaskId,
    /// Deleted in Flumen after it synced, so its event is gone.
    deleted: TaskId,
    dir: tempfile::TempDir,
}

impl Pc {
    fn new() -> Pc {
        let google = Fake::start();
        google.with(|s| {
            s.add(
                ME,
                json!({"id": "standup", "summary": "Standup",
                    "start": {"date": "2027-01-11"}, "end": {"date": "2027-01-12"}}),
            );
        });
        let dir = tempfile::tempdir().unwrap();
        let mut flumen = Flumen::open(&dir.path().join("PC"));
        let report = flumen.add("Write the report", day(0), &google);
        let weekly = flumen.add("Team notes", day(1), &google);
        let every_two_days = Rule::new(2, Unit::Days).unwrap();
        flumen.library.set_repeat(
            weekly,
            Repeat::new(every_two_days, RepeatFrom::Due),
            now(&google),
        );
        let done = flumen.add("Buy milk", day(0), &google);
        let unlinked = flumen.add("Dentist", day(2), &google);
        let deleted = flumen.add("Old plan", day(3), &google);
        let team = flumen
            .library
            .subscribe_ics("https://example.com/team.ics", now(&google))
            .unwrap();
        flumen.library.calendar_read(
            team,
            CalendarRead {
                name: Some("Team".into()),
                token: None,
                full: true,
                entries: vec![(String::new(), Some("BEGIN:VCALENDAR\r\n".into()))],
            },
            now(&google),
        );
        flumen.sync(&google);
        flumen
            .library
            .set_task_done(done, true, now(&google))
            .unwrap();
        flumen.library.delete_task(deleted, now(&google));
        let calendar = flumen_calendar(&google);
        google.with(|s| s.delete(&calendar, &event_id_for(unlinked)));
        flumen.sync(&google);
        let state = |task| flumen.library.task_event(task).unwrap().state;
        assert_eq!(state(unlinked), EventState::Gone);
        assert_eq!(state(deleted), EventState::Removed);
        changes(&google);
        Pc {
            google,
            flumen,
            report,
            weekly,
            done,
            unlinked,
            deleted,
            dir,
        }
    }

    /// Backs the PC's notes up and restores them in a new folder, which then
    /// opens with no sign-in.
    fn restored(&self, keeps: bool) -> Flumen {
        let _turn = ONE_JOB.lock().unwrap_or_else(|e| e.into_inner());
        let zip = self.dir.path().join("Backup.zip");
        let at = now(&self.google);
        self.flumen
            .writer
            .backup(&self.flumen.data, &zip, at)
            .unwrap();
        let other = self.dir.path().join("Other");
        std::fs::create_dir_all(&other).unwrap();
        flumen_store::prepare_restore(&zip, &other).unwrap();
        flumen_store::finish_pending_restore(&other).unwrap();
        let mut flumen = Flumen::open(&other);
        start_signed_out(&mut flumen.library, keeps);
        flumen
    }

    /// One event for each task that has one, and none for the others.
    fn assert_one_event_each(&self) {
        flumen_calendar(&self.google);
        for task in [self.report, self.weekly, self.done] {
            assert_eq!(events_of(&self.google, task).len(), 1);
        }
        for task in [self.unlinked, self.deleted] {
            assert_eq!(events_of(&self.google, task).len(), 0);
        }
    }
}

#[test]
fn only_a_mac_keeps_google_without_a_sign_in() {
    assert_eq!(KEEPS_GOOGLE_SIGNED_OUT, cfg!(target_os = "macos"));
}

#[test]
fn a_restored_backup_keeps_all_of_google_on_a_mac_and_calls_nobody() {
    let _turn = credential::IN_CREDENTIAL_MANAGER.lock();
    let pc = Pc::new();
    let mut mac = pc.restored(MAC);
    assert_eq!(mac.google(), pc.flumen.google());
    assert!(mac.library.has_google());

    // A sync with no sign-in asks Google nothing and changes nothing.
    let service = Service::start(Config {
        data_dir: mac.data.clone(),
        endpoints: Endpoints::local(&pc.google.base()),
        client: Some(client()),
        task_calendar: "Flumen".into(),
    });
    assert!(!service.signed_in());
    service.send(Job::SyncGoogle {
        input: SyncInput::read(&mac.library, "Flumen"),
        generation: 1,
    });
    let Ok(Done::Google { outcome, .. }) = service.done.recv_blocking() else {
        panic!("the sync's answer");
    };
    assert_eq!(outcome.error, Some(ApiError::SignedOut));
    apply(&mut mac.library, outcome, now(&pc.google));
    assert_eq!(mac.google(), pc.flumen.google());
    assert!(pc.google.with(|s| s.log.is_empty()));

    // It is all still there at the next start.
    let mac = mac.reopen_signed_out(MAC);
    assert_eq!(mac.google(), pc.flumen.google());
}

#[test]
fn signing_in_after_a_restore_changes_nothing_in_google() {
    for token_expired in [false, true] {
        let pc = Pc::new();
        let mut mac = pc.restored(MAC);
        pc.google.with(|s| s.gone = token_expired);
        for _ in 0..2 {
            let out = mac.sync(&pc.google);
            assert!(!out.reset_links);
            assert_eq!((out.pushed, out.pulled), (0, 0));
            assert_eq!(changes(&pc.google), Vec::<String>::new());
        }
        pc.assert_one_event_each();
        assert_eq!(mac.links(), pc.flumen.links());
    }
}

#[test]
fn what_both_computers_changed_meets_at_the_sign_in() {
    let mut pc = Pc::new();
    let errand = pc.flumen.add("Errand", day(4), &pc.google);
    pc.flumen.sync(&pc.google);
    let mut mac = pc.restored(MAC);

    // The PC goes on: it adds a task, moves one, and deletes another.
    let unknown = pc.flumen.add("New on the PC", day(6), &pc.google);
    let at = now(&pc.google);
    pc.flumen.library.set_due(pc.report, Some(day(7)), at);
    let at = now(&pc.google);
    pc.flumen.library.delete_task(pc.done, at);
    pc.flumen.sync(&pc.google);
    // So does the Mac, with no sign-in yet.
    let at = now(&pc.google);
    mac.library.rename_task(pc.weekly, "Notes", at).unwrap();
    let new = mac.add("New on the Mac", day(5), &pc.google);
    mac.library.delete_task(errand, now(&pc.google));
    changes(&pc.google);

    mac.sync(&pc.google);
    let calls = changes(&pc.google);
    assert_eq!(
        deletions(&calls),
        1,
        "only the event whose task was deleted on the Mac: {calls:?}"
    );
    assert!(events_of(&pc.google, errand).is_empty());
    assert_eq!(
        events_of(&pc.google, unknown).len(),
        1,
        "a task the Mac never had keeps its event"
    );
    assert_eq!(mac.library.task(pc.report).unwrap().due(), Some(day(7)));
    assert!(
        mac.library.task(pc.done).unwrap().is_live(),
        "an event deleted elsewhere leaves its task"
    );
    assert!(events_of(&pc.google, pc.done).is_empty());
    assert_eq!(events_of(&pc.google, pc.weekly)[0]["summary"], "Notes");
    for task in [pc.report, pc.weekly, new] {
        assert_eq!(events_of(&pc.google, task).len(), 1);
    }
    mac.sync(&pc.google);
    assert_eq!(changes(&pc.google), Vec::<String>::new());
}

#[test]
fn a_task_that_synced_after_the_backup_joins_its_event() {
    let mut pc = Pc::new();
    let late = pc.flumen.add("Late", day(6), &pc.google);
    let mut mac = pc.restored(MAC);
    assert!(mac.library.task_event(late).is_none());
    pc.flumen.sync(&pc.google);
    assert_eq!(events_of(&pc.google, late).len(), 1);
    changes(&pc.google);

    mac.sync(&pc.google);
    assert_eq!(deletions(&changes(&pc.google)), 0);
    assert_eq!(events_of(&pc.google, late).len(), 1);
    assert_eq!(
        mac.library.task_event(late).unwrap().state,
        EventState::Synced
    );
    pc.assert_one_event_each();
}

#[test]
fn a_sign_in_lost_with_a_new_build_goes_on_where_it_was() {
    let pc = Pc::new();
    let mut mac = pc.restored(MAC);
    mac.sync(&pc.google);
    let before = mac.google();
    changes(&pc.google);

    let mut mac = mac.reopen_signed_out(MAC);
    assert_eq!(mac.google(), before);
    assert!(pc.google.with(|s| s.log.is_empty()));
    let at = now(&pc.google);
    mac.library.set_due(pc.report, Some(day(8)), at);

    mac.sync(&pc.google);
    let calls = changes(&pc.google);
    assert_eq!(calls.len(), 1, "only the moved task: {calls:?}");
    assert!(calls[0].starts_with("PATCH "));
    assert_eq!(
        events_of(&pc.google, pc.report)[0]["start"]["date"],
        "2027-01-18"
    );
    pc.assert_one_event_each();
}

/// The whole way with the sign-in kept in a keychain: none after a restore,
/// then one, then one that only another build can read, and then none again.
#[cfg(target_os = "macos")]
#[test]
fn a_new_build_that_cant_read_the_sign_in_touches_nothing_until_the_next_one() {
    let _turn = credential::IN_CREDENTIAL_MANAGER.lock();
    let pc = Pc::new();
    let mut mac = pc.restored(MAC);
    let target = credential::target(&mac.data);
    let config = Config {
        data_dir: mac.data.clone(),
        endpoints: Endpoints::local(&pc.google.base()),
        client: Some(client()),
        task_calendar: "Flumen".into(),
    };
    // Starts the calendars again, syncs, and says whether it was signed in.
    let start_and_sync = |mac: &mut Flumen| {
        let service = Service::start(config.clone());
        let signed_in = service.signed_in();
        service.send(Job::SyncGoogle {
            input: SyncInput::read(&mac.library, "Flumen"),
            generation: 1,
        });
        let Ok(Done::Google { outcome, .. }) = service.done.recv_blocking() else {
            panic!("the sync's answer");
        };
        let error = (!signed_in).then_some(ApiError::SignedOut);
        assert_eq!(outcome.error, error);
        apply(&mut mac.library, outcome, now(&pc.google));
        signed_in
    };

    // Before the sign-in.
    let restored = mac.google();
    assert!(!start_and_sync(&mut mac));
    assert_eq!(mac.google(), restored);
    assert!(pc.google.with(|s| s.log.is_empty()));

    // After it.
    credential::save(&target, "refresh").unwrap();
    assert!(start_and_sync(&mut mac));
    assert!(pc.google.with(|s| !s.log.is_empty()));
    assert_eq!(changes(&pc.google), Vec::<String>::new());
    pc.assert_one_event_each();

    // A new build can't read it.
    credential::tests::save_as_another_build(&target, "refresh");
    let before = mac.google();
    let mut mac = mac.reopen_signed_out(MAC);
    let new = mac.add("New on the Mac", day(5), &pc.google);
    assert!(!start_and_sync(&mut mac));
    assert_eq!(mac.google(), before);
    assert!(pc.google.with(|s| s.log.is_empty()));

    // Signed in again, it sends what is new and nothing twice.
    credential::save(&target, "refresh").unwrap();
    assert!(start_and_sync(&mut mac));
    let calls = changes(&pc.google);
    assert_eq!(calls.len(), 1, "only the new task: {calls:?}");
    assert!(calls[0].starts_with("POST "));
    assert_eq!(events_of(&pc.google, new).len(), 1);
    pc.assert_one_event_each();

    // Signing out also removes a sign-in only another build can read.
    credential::tests::save_as_another_build(&target, "refresh");
    let service = Service::start(config.clone());
    service.send(Job::SignOut);
    assert!(matches!(service.done.recv_blocking(), Ok(Done::SignedOut)));
    mac.library.sign_out_google();
    assert!(!credential::tests::is_there(&target));
    assert!(!start_and_sync(&mut mac));
    assert!(pc.google.with(|s| s.log.is_empty()));
    pc.assert_one_event_each();
}

#[test]
fn another_account_starts_its_own_calendar_and_leaves_the_first_alone() {
    let pc = Pc::new();
    let mut mac = pc.restored(MAC);
    let other = Fake::start();
    other.with(|s| {
        s.now = pc.google.with(|s| s.now);
        s.calendars[0].id = "you@example.com".into();
        s.next_calendar = 50;
    });
    mac.sync(&other);
    assert!(pc.google.with(|s| s.log.is_empty()));
    pc.assert_one_event_each();
    assert_eq!(deletions(&changes(&other)), 0);
    assert_eq!(events_of(&other, pc.report).len(), 1);
    let account = mac.library.google_account().unwrap();
    assert_eq!(account.email, "you@example.com");

    // Back in the first account, the tasks join their events again.
    mac.sync(&pc.google);
    assert_eq!(deletions(&changes(&pc.google)), 0);
    pc.assert_one_event_each();
}

#[test]
fn a_pc_without_a_sign_in_starts_without_google_and_finds_its_events_again() {
    let pc = Pc::new();
    let mut next = pc.restored(PC);
    assert!(!next.library.has_google());
    assert!(next.links().is_empty());
    assert_eq!(next.library.calendars().len(), 1, "the .ics link stays");
    assert!(
        !start_signed_out(&mut next.library, PC),
        "nothing is left to clear"
    );
    assert!(pc.google.with(|s| s.log.is_empty()));

    next.sync(&pc.google);
    assert_eq!(deletions(&changes(&pc.google)), 0);
    pc.assert_one_event_each();
}

#[test]
fn signing_out_is_what_removes_google_on_a_mac() {
    let pc = Pc::new();
    let mut mac = pc.restored(MAC);
    mac.library.sign_out_google();
    let mac = mac.reopen_signed_out(MAC);
    assert!(!mac.library.has_google());
    assert!(mac.links().is_empty());
    assert_eq!(mac.library.calendars().len(), 1, "the .ics link stays");
    assert!(mac.library.task(pc.report).is_some());
    assert!(pc.google.with(|s| s.log.is_empty()));
    pc.assert_one_event_each();
}
