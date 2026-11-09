use std::collections::BTreeSet;

use super::fixture::*;
use super::*;
use crate::{
    Ending, Interval, Link, LinkFrom, Mode, Phase, Picks, Prefs, SessionId, State, TaskId,
};

const MIN: i64 = 60_000;
const FOCUS: i64 = 25 * MIN;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

/// A library with one Space and a task linked to it.
fn with_task() -> (Lib, TaskId) {
    let mut lib = lib_with(&[(P, "")]);
    let task = lib.add_task("Write", None, t(1)).unwrap();
    lib.link_task(task, space_id());
    recorded(&mut lib);
    (lib, task)
}

/// The kind of each change in each batch, for checking a batch's shape.
fn shapes(batches: &[Vec<Change>]) -> Vec<Vec<&'static str>> {
    batches
        .iter()
        .map(|batch| {
            batch
                .iter()
                .map(|change| match change {
                    Change::Session(s) if s.is_open() => "open session",
                    Change::Session(_) => "closed session",
                    Change::SessionRemoved { .. } => "session removed",
                    Change::Link(_) => "link",
                    Change::LinkRemoved { .. } => "link removed",
                    Change::Timer(_) => "timer",
                    Change::Prefs(_) => "prefs",
                    _ => "other",
                })
                .collect()
        })
        .collect()
}

fn open_session(lib: &Lib) -> SessionId {
    lib.timer().session().expect("a focus interval runs")
}

#[test]
fn start_saves_the_session_its_links_and_the_timer_in_one_batch() {
    let (mut lib, task) = with_task();

    assert_eq!(
        lib.focus_on_task(task, t(1000)),
        Chime::Quiet,
        "nothing ran out"
    );

    let batches = recorded(&mut lib);
    assert_eq!(
        shapes(&batches),
        vec![vec!["open session", "link", "timer"]]
    );
    let session = open_session(&lib);
    assert_eq!(
        lib.session(session)
            .map(|s| (s.mode(), s.task(), s.started_at())),
        Some((Mode::Pomodoro, Some(task), t(1000)))
    );
    assert_eq!(lib.session_spaces(session), vec![space_id()]);
    assert_eq!(
        *lib.timer().picks(),
        Picks::new(Some(task), [space_id()].into())
    );
    assert_eq!(
        lib.focus_on_task(task, t(2000)),
        Chime::Quiet,
        "the same task again"
    );
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "changes nothing"
    );
}

#[test]
fn an_interval_that_runs_out_closes_its_session_and_rings_once() {
    let (mut lib, task) = with_task();
    let _ = lib.focus_on_task(task, t(0));
    let session = open_session(&lib);
    recorded(&mut lib);

    assert_eq!(lib.tick(t(FOCUS - 1)), Chime::Quiet);
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "a tick that changes nothing saves nothing"
    );
    assert_eq!(lib.tick(t(FOCUS + 700)), Chime::Ring, "the chime plays");
    assert_eq!(
        shapes(&recorded(&mut lib)),
        vec![vec!["closed session", "timer"]]
    );
    assert_eq!(
        lib.session(session)
            .map(|s| (s.ended_at(), s.ending(), s.worked_ms())),
        Some((Some(t(FOCUS)), Some(Ending::Completed), FOCUS))
    );
    assert_eq!(
        lib.timer().state(),
        State::Waiting {
            next: Phase::ShortBreak
        }
    );
    assert_eq!(lib.tick(t(FOCUS + 1700)), Chime::Quiet, "it rings once");
    assert_eq!(
        lib.history().iter().map(|s| s.id()).collect::<Vec<_>>(),
        vec![session]
    );
}

#[test]
fn pause_banks_the_sessions_time() {
    let (mut lib, task) = with_task();
    let _ = lib.focus_on_task(task, t(0));
    recorded(&mut lib);

    let _ = lib.pause_timer(t(90_000));

    assert_eq!(
        shapes(&recorded(&mut lib)),
        vec![vec!["open session", "timer"]]
    );
    assert_eq!(
        lib.session(open_session(&lib)).map(|s| s.worked_ms()),
        Some(90_000)
    );
    let _ = lib.resume_timer(t(100_000));
    assert_eq!(shapes(&recorded(&mut lib)), vec![vec!["timer"]]);
}

#[test]
fn a_stop_under_a_second_or_a_reset_removes_the_session_with_its_links() {
    for (verb, at) in [("stop", 999), ("reset", 30 * MIN - FOCUS)] {
        let (mut lib, task) = with_task();
        let _ = lib.focus_on_task(task, t(0));
        let session = open_session(&lib);
        recorded(&mut lib);

        let _ = match verb {
            "stop" => lib.stop_timer(t(at)),
            _ => lib.reset_timer(t(at)),
        };

        assert_eq!(
            shapes(&recorded(&mut lib)),
            vec![vec!["link removed", "session removed", "timer"]],
            "{verb}"
        );
        assert_eq!(lib.session(session), None, "{verb}");
        assert_eq!(lib.session_spaces(session), Vec::<SpaceId>::new(), "{verb}");
        assert_eq!(
            lib.sessions_linking(space_id()),
            Vec::<&FocusSession>::new(),
            "{verb}"
        );
        assert_eq!(lib.timer().state(), State::Idle, "{verb}");
    }
}

#[test]
fn changing_the_picks_during_focus_rewrites_the_sessions_task_and_links() {
    let (mut lib, task) = with_task();
    let other = lib.create_space(Layout::Canvas, t(2));
    let _ = lib.focus_on_task(task, t(0));
    let session = open_session(&lib);
    recorded(&mut lib);

    let _ = lib.set_picks(
        None,
        [other, SpaceId::from_bytes(&[0x99; 16]).unwrap()].into(),
        t(MIN),
    );

    assert_eq!(
        shapes(&recorded(&mut lib)),
        vec![vec!["open session", "link removed", "link", "timer"]]
    );
    assert_eq!(lib.session(session).and_then(|s| s.task()), None);
    assert_eq!(
        lib.session_spaces(session),
        vec![other],
        "a missing Space is left out"
    );
    assert_eq!(*lib.timer().picks(), Picks::new(None, [other].into()));
}

#[test]
fn history_and_the_linked_panel_list_sessions_newest_first() {
    let (mut lib, task) = with_task();
    let mut sessions = vec![];
    for n in 0..3 {
        let _ = lib.focus_on_task(task, t(n * 10 * MIN));
        sessions.push(open_session(&lib));
        let _ = lib.stop_timer(t(n * 10 * MIN + 2 * MIN));
    }
    let _ = lib.set_picks(None, BTreeSet::new(), t(40 * MIN));
    let _ = lib.start_timer(t(40 * MIN));
    let unlinked = open_session(&lib);
    let _ = lib.stop_timer(t(41 * MIN));

    let ids = |list: Vec<&FocusSession>| list.into_iter().map(|s| s.id()).collect::<Vec<_>>();
    assert_eq!(
        ids(lib.history()),
        vec![unlinked, sessions[2], sessions[1], sessions[0]]
    );
    assert_eq!(
        ids(lib.sessions_linking(space_id())),
        vec![sessions[2], sessions[1], sessions[0]]
    );
    assert_eq!(
        lib.history()
            .iter()
            .map(|s| (s.ending(), s.worked_ms()))
            .collect::<Vec<_>>(),
        vec![
            (Some(Ending::Stopped), MIN),
            (Some(Ending::Stopped), 2 * MIN),
            (Some(Ending::Stopped), 2 * MIN),
            (Some(Ending::Stopped), 2 * MIN),
        ]
    );
}

#[test]
fn prefs_save_when_they_change_and_apply_to_the_next_interval() {
    let mut lib = lib_with(&[(P, "")]);
    let _ = lib.start_timer(t(0));
    recorded(&mut lib);
    let short = Prefs::new(10, 2, 8, 3, 5, false, false).unwrap();

    lib.set_prefs(short);
    lib.set_prefs(short);

    assert_eq!(recorded(&mut lib), vec![vec![Change::Prefs(short)]]);
    assert_eq!(
        lib.timer().left_ms(t(0)),
        Some(FOCUS),
        "the running one keeps 25"
    );
    let _ = lib.stop_timer(t(MIN));
    let _ = lib.start_timer(t(MIN));
    assert_eq!(
        lib.timer().left_ms(t(MIN)),
        Some(10 * MIN),
        "the next one runs 10"
    );
}

#[test]
fn the_mode_changes_and_saves_only_in_idle() {
    let mut lib = lib_with(&[(P, "")]);
    let _ = lib.set_timer_mode(Mode::Stopwatch, t(0));
    assert_eq!(shapes(&recorded(&mut lib)), vec![vec!["timer"]]);
    let _ = lib.start_timer(t(0));
    recorded(&mut lib);
    let _ = lib.set_timer_mode(Mode::Countdown, t(MIN));
    assert_eq!(
        (lib.timer().mode(), recorded(&mut lib)),
        (Mode::Stopwatch, vec![]),
        "running: nothing changes"
    );
}

fn stored_session(n: u8, started: i64, ended: Option<(i64, Ending)>, worked: i64) -> FocusSession {
    FocusSession::from_stored(
        SessionId::from_bytes(&[n; 16]).unwrap(),
        Mode::Pomodoro,
        None,
        t(started),
        ended.map(|(at, ending)| (t(at), ending)),
        worked,
    )
    .unwrap()
}

fn loaded(sessions: Vec<FocusSession>, links: Vec<Link>, timer: Timer, now: i64) -> Lib {
    Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            sessions,
            links,
            timer,
            ..Snapshot::default()
        },
        vec![],
        t(now),
    )
}

#[test]
fn an_interval_that_ran_out_while_closed_ends_at_its_planned_time_on_load() {
    let session = stored_session(1, 10 * MIN, None, 0);
    let link = Link::from_stored(
        crate::LinkId::from_bytes(&[2; 16]).unwrap(),
        LinkFrom::Session(session.id()),
        space_id(),
    );
    let timer = Timer::from_stored(
        State::Running {
            interval: Interval::Focus(session.id()),
            since: t(10 * MIN),
            banked_ms: 0,
            length_ms: Some(FOCUS),
        },
        Mode::Pomodoro,
        Picks::default(),
        3,
        t(11 * MIN),
    )
    .unwrap();

    let lib = loaded(vec![session.clone()], vec![link], timer, 600 * MIN);

    let closed = stored_session(1, 10 * MIN, Some((35 * MIN, Ending::Completed)), FOCUS);
    assert_eq!(lib.session(session.id()), Some(&closed));
    assert_eq!(
        (lib.timer().state(), lib.timer().done_in_cycle()),
        (
            State::Waiting {
                next: Phase::LongBreak
            },
            0
        ),
        "the fourth interval waits for a long break"
    );
    assert_eq!(
        shapes(&lib.sink),
        vec![vec!["closed session", "timer"]],
        "one batch, and no chime to play"
    );
    assert_eq!(
        lib.session_spaces(session.id()),
        vec![space_id()],
        "links stay"
    );
}

#[test]
fn loading_closes_an_open_session_the_timer_doesnt_name() {
    let stray = stored_session(1, 10 * MIN, None, 4 * MIN);

    let lib = loaded(vec![stray.clone()], vec![], Timer::default(), 600 * MIN);

    assert_eq!(
        lib.sink,
        vec![vec![Change::Session(stored_session(
            1,
            10 * MIN,
            Some((14 * MIN, Ending::Stopped)),
            4 * MIN
        ))]],
        "closed at its start plus its banked time"
    );
}

#[test]
fn loading_idles_a_timer_whose_session_is_missing_or_closed() {
    let paused = |session: u8| {
        Timer::from_stored(
            State::Paused {
                interval: Interval::Focus(SessionId::from_bytes(&[session; 16]).unwrap()),
                banked_ms: MIN,
                length_ms: Some(FOCUS),
            },
            Mode::Pomodoro,
            Picks::default(),
            2,
            t(20 * MIN),
        )
        .unwrap()
    };
    let closed = stored_session(1, 0, Some((MIN, Ending::Stopped)), MIN);
    for (what, sessions) in [("missing", vec![]), ("closed", vec![closed])] {
        let lib = loaded(sessions, vec![], paused(1), 30 * MIN);

        assert_eq!(
            (lib.timer().state(), lib.timer().done_in_cycle()),
            (State::Idle, 2),
            "{what}"
        );
        assert_eq!(shapes(&lib.sink), vec![vec!["timer"]], "{what}: one repair");
    }
}
