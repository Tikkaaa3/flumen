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
            .map(|s| (s.mode(), s.tasks().next(), s.started_at())),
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
    let mut lib = lib_with(&[(P, "")]);
    let task = lib.add_task("Plain", None, t(1)).unwrap();
    let other = lib.create_space(Layout::Canvas, t(2));
    let _ = lib.set_picks([task].into(), BTreeSet::new(), t(0));
    let _ = lib.start_timer(t(0));
    let _ = lib.set_picks([task].into(), [space_id()].into(), t(0));
    let session = open_session(&lib);
    recorded(&mut lib);

    let _ = lib.set_picks(
        BTreeSet::new(),
        [other, SpaceId::from_bytes(&[0x99; 16]).unwrap()].into(),
        t(MIN),
    );

    assert_eq!(
        shapes(&recorded(&mut lib)),
        vec![vec!["open session", "link removed", "link", "timer"]]
    );
    assert_eq!(lib.session(session).and_then(|s| s.tasks().next()), None);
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
    let _ = lib.set_picks(BTreeSet::new(), BTreeSet::new(), t(40 * MIN));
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
        *lib.sink,
        vec![vec![Change::Session(stored_session(
            1,
            10 * MIN,
            Some((14 * MIN, Ending::Stopped)),
            4 * MIN
        ))]],
        "closed at its start plus its banked time"
    );
}

/// A library with two tasks estimated at 25 and 15 minutes, and two notes.
fn two_tasks() -> (Lib, TaskId, TaskId, SpaceId) {
    let mut lib = lib_with(&[(P, "")]);
    let first = lib.add_task("First", None, t(1)).unwrap();
    let second = lib.add_task("Second", None, t(2)).unwrap();
    lib.set_estimate(first, crate::Estimate::from_minutes(25), t(3));
    lib.set_estimate(second, crate::Estimate::from_minutes(15), t(4));
    let other = lib.create_space(Layout::Pages, t(5));
    recorded(&mut lib);
    (lib, first, second, other)
}

/// Runs a stopwatch session on `tasks` for `minutes` from `start`.
fn worked(lib: &mut Lib, tasks: &[TaskId], start: i64, minutes: i64) {
    let _ = lib.set_timer_mode(Mode::Stopwatch, t(start));
    let _ = lib.set_picks(tasks.iter().copied().collect(), BTreeSet::new(), t(start));
    let _ = lib.start_timer(t(start));
    let _ = lib.stop_timer(t(start + minutes * MIN));
}

#[test]
fn a_session_on_two_tasks_adds_half_its_time_to_each() {
    let (mut lib, first, second, _) = two_tasks();

    worked(&mut lib, &[first, second], 0, 30);

    assert_eq!(lib.time_worked_ms(first), 15 * MIN);
    assert_eq!(lib.time_worked_ms(second), 15 * MIN);
    let history = lib.history();
    assert_eq!(
        (history[0].worked_ms(), history[0].shares().len()),
        (30 * MIN, 2),
        "the session keeps its whole length"
    );
}

#[test]
fn a_session_on_one_task_counts_exactly_as_before() {
    let (mut lib, first, second, _) = two_tasks();

    worked(&mut lib, &[first], 0, 30);

    assert_eq!(lib.time_worked_ms(first), 30 * MIN);
    assert_eq!(lib.time_worked_ms(second), 0);
}

#[test]
fn an_old_sessions_numbers_stay_when_its_tasks_change_later() {
    let (mut lib, first, second, _) = two_tasks();
    worked(&mut lib, &[first, second], 0, 30);
    let session = lib.history()[0].id();

    worked(&mut lib, &[second], 40 * MIN, 10);
    lib.set_estimate(first, crate::Estimate::from_minutes(90), t(60 * MIN));
    lib.delete_task(second, t(61 * MIN));

    let old = lib.session(session).unwrap();
    assert_eq!(old.worked_on(first), 15 * MIN);
    assert_eq!(old.worked_on(second), 15 * MIN);
}

#[test]
fn countdown_starts_from_the_time_left_on_the_picked_tasks() {
    let (mut lib, first, second, _) = two_tasks();
    worked(&mut lib, &[first], 0, 10);

    let _ = lib.set_timer_mode(Mode::Countdown, t(20 * MIN));
    let _ = lib.set_picks([first, second].into(), BTreeSet::new(), t(20 * MIN));

    assert_eq!(
        lib.countdown_ms(),
        30 * MIN,
        "15 left on one and 15 on the other"
    );
    let _ = lib.start_timer(t(20 * MIN));
    assert_eq!(lib.timer().left_ms(t(20 * MIN)), Some(30 * MIN));
}

#[test]
fn focusing_on_a_task_counts_down_from_that_task_not_the_earlier_picks() {
    let (mut lib, first, second, _) = two_tasks();
    let _ = lib.set_timer_mode(Mode::Countdown, t(0));
    let _ = lib.set_picks([second].into(), BTreeSet::new(), t(0));

    let _ = lib.focus_on_task(first, t(0));

    assert_eq!(
        lib.timer().left_ms(t(0)),
        Some(25 * MIN),
        "the clicked task's estimate, not the earlier pick's"
    );
}

#[test]
fn countdown_keeps_the_saved_length_without_time_left_to_count() {
    let (mut lib, first, _, _) = two_tasks();
    let plain = lib.add_task("No estimate", None, t(5)).unwrap();
    let saved = 10 * MIN;

    let _ = lib.set_picks([plain].into(), BTreeSet::new(), t(6));
    assert_eq!(lib.countdown_ms(), saved, "no picked task has an estimate");

    worked(&mut lib, &[first], 0, 40);
    let _ = lib.set_picks([first].into(), BTreeSet::new(), t(50 * MIN));
    assert_eq!(lib.countdown_ms(), saved, "the time left is zero");
}

#[test]
fn the_time_left_never_counts_below_zero_for_one_task() {
    let (mut lib, first, second, _) = two_tasks();
    worked(&mut lib, &[first], 0, 40);

    let _ = lib.set_picks([first, second].into(), BTreeSet::new(), t(50 * MIN));

    assert_eq!(lib.countdown_ms(), 15 * MIN, "the first has none left");
}

#[test]
fn the_countdown_can_be_changed_before_start_and_picks_set_it_again() {
    let (mut lib, first, _, _) = two_tasks();
    let _ = lib.set_timer_mode(Mode::Countdown, t(0));
    let _ = lib.set_picks([first].into(), BTreeSet::new(), t(0));

    lib.change_countdown(5 * MIN);
    assert_eq!(lib.countdown_ms(), 30 * MIN);
    lib.change_countdown(-120 * MIN);
    assert_eq!(lib.countdown_ms(), MIN, "never below a minute");

    let _ = lib.set_picks(BTreeSet::new(), BTreeSet::new(), t(0));
    assert_eq!(
        lib.countdown_ms(),
        10 * MIN,
        "new picks start from their own time"
    );

    lib.change_countdown(MIN);
    let _ = lib.start_timer(t(0));
    assert_eq!(
        lib.timer().left_ms(t(0)),
        Some(11 * MIN),
        "Start runs what was set"
    );
}

#[test]
fn no_mode_counts_up_like_the_stopwatch() {
    let mut lib = lib_with(&[(P, "")]);

    let _ = lib.clear_timer_mode(t(0));
    assert_eq!(lib.timer().picked_mode(), None);

    let _ = lib.start_timer(t(0));
    assert_eq!(lib.timer().left_ms(t(MIN)), None, "no end to count down to");
    assert_eq!(lib.timer().elapsed_ms(t(MIN)), Some(MIN));
    let _ = lib.stop_timer(t(MIN));
    assert_eq!(lib.history()[0].mode(), Mode::Stopwatch);

    let _ = lib.set_timer_mode(Mode::Countdown, t(2 * MIN));
    assert_eq!(lib.timer().picked_mode(), Some(Mode::Countdown));
}

#[test]
fn a_note_linked_after_the_task_was_picked_joins_at_start() {
    let mut lib = lib_with(&[(P, "")]);
    let task = lib.add_task("Write", None, t(1)).unwrap();
    let _ = lib.pick_task(task, t(2));
    lib.link_task(task, space_id());
    assert_eq!(*lib.timer().picks().spaces(), BTreeSet::new());

    let _ = lib.start_timer(t(3));

    assert_eq!(*lib.timer().picks().spaces(), [space_id()].into());
    assert!(lib.timer().run().is_some_and(|run| run.restricted()));
    assert_eq!(lib.session_spaces(open_session(&lib)), vec![space_id()]);
}

#[test]
fn picking_a_task_brings_its_notes_and_unpicking_takes_them_away() {
    let (mut lib, task) = with_task();
    let other = lib.add_task("Other", None, t(2)).unwrap();
    lib.link_task(other, space_id());

    let _ = lib.pick_task(task, t(3));
    assert_eq!(*lib.timer().picks().spaces(), [space_id()].into());

    let _ = lib.pick_task(other, t(3));
    let _ = lib.unpick_task(task, t(3));
    assert_eq!(
        *lib.timer().picks().spaces(),
        [space_id()].into(),
        "the other picked task still links it"
    );

    let _ = lib.unpick_task(other, t(3));
    assert_eq!(*lib.timer().picks().spaces(), BTreeSet::new());
}

/// A library in a session that restricts its notes to the first of two.
fn restricted() -> (Lib, SpaceId) {
    let mut lib = lib_with(&[(P, "")]);
    let other = lib.create_space(Layout::Pages, t(1));
    lib.open_space(space_id(), t(2));
    let _ = lib.set_picks(BTreeSet::new(), [space_id()].into(), t(3));
    let _ = lib.start_timer(t(4));
    recorded(&mut lib);
    (lib, other)
}

#[test]
fn a_session_with_notes_refuses_to_open_any_other() {
    let (mut lib, other) = restricted();

    lib.open_space(other, t(5));

    assert_eq!(
        lib.ui().open_space(),
        Some(space_id()),
        "it stays where it was"
    );
    assert_eq!(lib.blocked(), Some(Blocked::Note(other)));
    assert!(!lib.ask_to_open(other));
    assert_eq!(lib.new_note(Layout::Canvas, t(6)), None);
    assert_eq!(lib.blocked(), Some(Blocked::New(Layout::Canvas)));

    lib.open_space(space_id(), t(7));
    assert_eq!(lib.blocked(), None, "a session note opens");
}

#[test]
fn a_session_without_notes_restricts_nothing() {
    let (mut lib, _, _, other) = two_tasks();
    let _ = lib.start_timer(t(10));

    assert!(lib.timer().run().is_some_and(|run| !run.restricted()));
    lib.open_space(other, t(11));

    assert_eq!(lib.ui().open_space(), Some(other));
    assert_eq!(lib.blocked(), None);
    assert!(lib.new_note(Layout::Pages, t(12)).is_some());
}

#[test]
fn add_to_this_session_opens_the_note_and_keeps_it_in_the_session() {
    let (mut lib, other) = restricted();
    lib.open_space(other, t(5));

    let _ = lib.add_blocked_to_session(t(6));

    assert_eq!(lib.ui().open_space(), Some(other));
    assert_eq!(lib.blocked(), None);
    assert!(lib.timer().picks().spaces().contains(&other));
    let session = open_session(&lib);
    assert_eq!(
        lib.session_spaces(session).len(),
        2,
        "the open session links it"
    );
}

#[test]
fn add_to_this_session_makes_the_new_note_it_refused() {
    let (mut lib, _) = restricted();
    assert_eq!(lib.new_note(Layout::Canvas, t(5)), None);
    let before = lib.active().count();

    let _ = lib.add_blocked_to_session(t(6));

    assert_eq!(lib.active().count(), before + 1);
    let opened = lib.ui().open_space().unwrap();
    assert_eq!(lib.space(opened).unwrap().layout(), Layout::Canvas);
    assert!(lib.may_open(opened));
}

#[test]
fn scratch_notes_made_during_a_session_join_it_and_open_nothing_else() {
    let (mut lib, _) = restricted();

    let scratch = lib.create_scratch(t(5));
    assert_eq!(lib.ui().open_space(), Some(scratch), "Scratch still opens");
    assert!(lib.timer().picks().spaces().contains(&scratch));

    let shown = lib.ui().open_space();
    let captured = lib.save_scratch("a thought", t(6)).unwrap();
    assert_eq!(lib.ui().open_space(), shown, "the companion opens nothing");
    assert!(lib.timer().picks().spaces().contains(&captured));
    assert!(lib.may_open(captured));
}

#[test]
fn ending_the_session_lifts_the_rule_and_forgets_its_scratch_notes() {
    let (mut lib, other) = restricted();
    let scratch = lib.create_scratch(t(5));

    let _ = lib.stop_timer(t(MIN));

    assert_eq!(lib.timer().run(), None);
    assert!(lib.may_open(other));
    lib.open_space(other, t(MIN + 1));
    assert_eq!(lib.ui().open_space(), Some(other));
    assert_eq!(
        *lib.timer().picks().spaces(),
        [space_id()].into(),
        "the note picked before stays picked, and the scratch note goes"
    );
    assert!(
        lib.space(scratch).is_some(),
        "the scratch note itself stays"
    );
}

#[test]
fn detaching_notes_during_a_session_updates_picks_links_and_open_space_in_one_batch() {
    let (mut lib, other) = restricted();
    let _ = lib.set_picks(BTreeSet::new(), [space_id(), other].into(), t(5));
    lib.open_space(space_id(), t(6));
    let session = open_session(&lib);
    recorded(&mut lib);

    // Detach the currently open note while another remains attached.
    let _ = lib.unpick_space(space_id(), t(7));
    assert_eq!(*lib.timer().picks().spaces(), [other].into());
    assert_eq!(lib.session_spaces(session), vec![other]);
    assert!(lib.timer().run().is_some_and(|run| run.restricted()));
    assert_eq!(
        lib.ui().open_space(),
        None,
        "clears open space when the currently open note is detached"
    );
    let batches = recorded(&mut lib);
    assert_eq!(batches.len(), 1, "persisted in one batch");

    // Detach the last attached note: restriction lifts so the user isn't
    // locked out of every note.
    let _ = lib.unpick_space(other, t(8));
    assert!(lib.timer().picks().spaces().is_empty());
    assert!(lib.session_spaces(session).is_empty());
    assert!(lib.timer().run().is_some_and(|run| !run.restricted()));
    assert!(lib.may_open(space_id()));
}

#[test]
fn the_rule_stays_through_pomodoro_breaks_and_a_finished_countdown() {
    let (mut lib, other) = restricted();
    let _ = lib.tick(t(4 + FOCUS));
    assert!(matches!(lib.timer().state(), State::Waiting { .. }));
    assert!(!lib.may_open(other), "waiting for the break");

    let _ = lib.start_next(t(5 + FOCUS));
    assert!(!lib.may_open(other), "in the break");
    let _ = lib.stop_timer(t(6 + FOCUS));
    assert!(lib.may_open(other), "only ending it lifts the rule");

    let _ = lib.set_timer_mode(Mode::Countdown, t(7 + FOCUS));
    let _ = lib.start_timer(t(8 + FOCUS));
    assert_eq!(lib.tick(t(8 + FOCUS + 10 * MIN)), Chime::Ring);

    assert_eq!(lib.timer().state(), State::Idle);
    assert!(lib.timer().is_finished(), "it waits to be ended");
    assert!(!lib.may_open(other));
    let _ = lib.start_timer(t(9 + FOCUS + 10 * MIN));
    assert_eq!(
        lib.timer().state(),
        State::Idle,
        "Start doesn't run it again"
    );
    let _ = lib.stop_timer(t(10 + FOCUS + 10 * MIN));
    assert!(lib.may_open(other));
    assert!(!lib.timer().is_finished());
}

#[test]
fn a_restricted_session_comes_back_after_a_restart() {
    let (mut lib, other) = restricted();
    lib.open_space(space_id(), t(5));
    let timer = lib.timer().clone();
    let session = lib.session(open_session(&lib)).unwrap().clone();

    let mut back = Library::open(
        Snapshot {
            spaces: lib.spaces.values().cloned().collect(),
            ui: UiState::new(Page::Spaces, Some(other)),
            sessions: vec![session],
            timer,
            ..Snapshot::default()
        },
        vec![],
        t(MIN),
    );

    assert!(back.timer().run().is_some_and(|run| run.restricted()));
    assert_eq!(
        back.ui().open_space(),
        None,
        "the other note doesn't come back"
    );
    back.open_space(other, t(MIN + 1));
    assert_eq!(back.blocked(), Some(Blocked::Note(other)));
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
