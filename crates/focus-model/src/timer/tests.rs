use super::*;

const MIN: i64 = 60_000;
const FOCUS: i64 = 25 * MIN;
const SHORT: i64 = 5 * MIN;
const LONG: i64 = 15 * MIN;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn prefs() -> Prefs {
    Prefs::DEFAULT
}

fn task(n: u8) -> TaskId {
    TaskId::from_bytes(&[n; 16]).unwrap()
}

fn space(n: u8) -> SpaceId {
    SpaceId::from_bytes(&[n; 16]).unwrap()
}

fn picks(task_n: u8, spaces: &[u8]) -> Picks {
    Picks::new(
        Some(task(task_n)),
        spaces.iter().map(|n| space(*n)).collect(),
    )
}

/// The session the one `Opened` effect names.
fn opened(effects: &[Effect]) -> SessionId {
    match effects {
        [Effect::Opened { session, .. }] => *session,
        other => panic!("expected one Opened, got {other:?}"),
    }
}

fn running(session: SessionId, since: i64, banked_ms: i64, length_ms: Option<i64>) -> State {
    State::Running {
        interval: Interval::Focus(session),
        since: t(since),
        banked_ms,
        length_ms,
    }
}

/// A Pomodoro timer whose focus interval started at `at`, and its session.
fn focusing(at: i64) -> (Timer, SessionId) {
    let mut timer = Timer::default();
    let session = opened(&timer.start(t(at), &prefs()));
    (timer, session)
}

/// A Pomodoro timer whose first focus interval ran from 0 and was caught up
/// at `FOCUS`, so it waits for a short break with a count of one.
fn waiting_for_a_break() -> Timer {
    let (mut timer, _) = focusing(0);
    timer.tick(t(FOCUS), &prefs());
    assert_eq!(
        (timer.state(), timer.done_in_cycle()),
        (
            State::Waiting {
                next: Phase::ShortBreak
            },
            1
        ),
        "the first interval completed"
    );
    timer
}

#[test]
fn start_opens_a_session_and_runs_25_minutes_of_focus() {
    let mut timer = Timer::default();

    let effects = timer.start(t(1000), &prefs());

    let session = opened(&effects);
    assert_eq!(
        effects,
        vec![Effect::Opened {
            session,
            mode: Mode::Pomodoro,
            at: t(1000)
        }]
    );
    assert_eq!(timer.state(), running(session, 1000, 0, Some(FOCUS)));
    assert_eq!(
        timer.session(),
        Some(session),
        "the session is the open one"
    );
    assert_eq!(
        (timer.elapsed_ms(t(61_000)), timer.left_ms(t(61_000))),
        (Some(MIN), Some(FOCUS - MIN)),
        "a minute in"
    );
    let before = timer.clone();
    assert_eq!(
        timer.start(t(2000), &prefs()),
        vec![],
        "Start runs only from Idle"
    );
    assert!(
        timer.same_state_as(&before),
        "a second Start changes nothing"
    );
}

#[test]
fn pause_banks_the_time_and_resume_runs_on_from_it() {
    let (mut timer, session) = focusing(0);

    assert_eq!(
        timer.pause(t(MIN), &prefs()),
        vec![Effect::Banked {
            session,
            worked_ms: MIN
        }],
        "the session banks a minute"
    );
    assert_eq!(
        timer.state(),
        State::Paused {
            interval: Interval::Focus(session),
            banked_ms: MIN,
            length_ms: Some(FOCUS)
        }
    );
    assert_eq!(
        timer.left_ms(t(10 * MIN)),
        Some(FOCUS - MIN),
        "paused time doesn't count"
    );
    assert_eq!(timer.pause(t(2 * MIN), &prefs()), vec![], "pausing twice");

    assert_eq!(timer.resume(t(10 * MIN), &prefs()), vec![]);
    assert_eq!(timer.state(), running(session, 10 * MIN, MIN, Some(FOCUS)));
    assert_eq!(
        timer.elapsed_ms(t(12 * MIN)),
        Some(3 * MIN),
        "the banked minute plus two"
    );
}

#[test]
fn an_interval_that_ran_out_unseen_ends_at_its_planned_time() {
    let (mut timer, session) = focusing(0);
    timer.pause(t(10 * MIN), &prefs());
    timer.resume(t(12 * MIN), &prefs());

    let effects = timer.tick(t(300 * MIN), &prefs());

    assert_eq!(
        effects,
        vec![
            Effect::Closed {
                session,
                at: t(27 * MIN),
                worked_ms: FOCUS,
                ending: Ending::Completed
            },
            Effect::Chime
        ],
        "25 focused minutes, ended two paused minutes after 25"
    );
    assert_eq!(
        (timer.state(), timer.done_in_cycle()),
        (
            State::Waiting {
                next: Phase::ShortBreak
            },
            1
        ),
        "the break waits for a click"
    );
    assert_eq!(
        timer.tick(t(301 * MIN), &prefs()),
        vec![],
        "nothing more runs out"
    );
}

#[test]
fn pause_or_stop_after_the_end_with_no_tick_finds_the_interval_completed() {
    let completed = |session| Effect::Closed {
        session,
        at: t(FOCUS),
        worked_ms: FOCUS,
        ending: Ending::Completed,
    };

    let (mut timer, session) = focusing(0);
    assert_eq!(
        timer.pause(t(FOCUS + 5000), &prefs()),
        vec![completed(session), Effect::Chime],
        "Pause banks nothing extra"
    );
    assert_eq!(
        timer.state(),
        State::Waiting {
            next: Phase::ShortBreak
        }
    );

    let (mut timer, session) = focusing(0);
    assert_eq!(
        timer.stop(t(FOCUS + 5000), &prefs()),
        vec![completed(session), Effect::Chime],
        "Stop records a completed interval, not a stopped one"
    );
    assert_eq!((timer.state(), timer.done_in_cycle()), (State::Idle, 0));

    let (mut timer, session) = focusing(0);
    assert_eq!(
        timer.reset(t(FOCUS + 5000), &prefs()),
        vec![completed(session), Effect::Chime],
        "Reset finds Waiting and removes nothing"
    );
    assert_eq!(
        (timer.state(), timer.done_in_cycle()),
        (State::Idle, 1),
        "Reset keeps the count"
    );
}

#[test]
fn stop_in_focus_records_the_time_so_far_unless_under_a_second() {
    let (mut timer, session) = focusing(0);
    assert_eq!(
        timer.stop(t(90_000), &prefs()),
        vec![Effect::Closed {
            session,
            at: t(90_000),
            worked_ms: 90_000,
            ending: Ending::Stopped
        }]
    );
    assert_eq!(timer.state(), State::Idle);

    let (mut timer, session) = focusing(0);
    timer.pause(t(30_000), &prefs());
    assert_eq!(
        timer.stop(t(500_000), &prefs()),
        vec![Effect::Closed {
            session,
            at: t(500_000),
            worked_ms: 30_000,
            ending: Ending::Stopped
        }],
        "a paused session ends now with its banked time"
    );

    let (mut timer, session) = focusing(0);
    assert_eq!(
        timer.stop(t(999), &prefs()),
        vec![Effect::Removed { session }],
        "999 ms is removed"
    );
    let (mut timer, session) = focusing(0);
    assert_eq!(
        timer.stop(t(1000), &prefs()),
        vec![Effect::Closed {
            session,
            at: t(1000),
            worked_ms: 1000,
            ending: Ending::Stopped
        }],
        "a second is recorded"
    );
}

#[test]
fn reset_in_focus_removes_the_session_and_keeps_the_count() {
    let mut timer = waiting_for_a_break();
    let session = opened(&timer.start_from_task(picks(1, &[]), t(FOCUS + MIN), &prefs()));

    assert_eq!(
        timer.reset(t(FOCUS + 2 * MIN), &prefs()),
        vec![Effect::Removed { session }]
    );
    assert_eq!((timer.state(), timer.done_in_cycle()), (State::Idle, 1));
}

#[test]
fn stop_and_reset_in_a_break_or_waiting_change_only_the_timer() {
    let in_break = || {
        let mut timer = waiting_for_a_break();
        assert_eq!(timer.start_next(t(FOCUS + MIN), &prefs()), vec![]);
        assert_eq!(
            timer.state(),
            State::Running {
                interval: Interval::ShortBreak,
                since: t(FOCUS + MIN),
                banked_ms: 0,
                length_ms: Some(SHORT)
            },
            "the short break runs"
        );
        timer
    };
    let mut timer = in_break();
    assert_eq!(timer.stop(t(FOCUS + 2 * MIN), &prefs()), vec![]);
    assert_eq!((timer.state(), timer.done_in_cycle()), (State::Idle, 0));
    let mut timer = in_break();
    assert_eq!(timer.reset(t(FOCUS + 2 * MIN), &prefs()), vec![]);
    assert_eq!((timer.state(), timer.done_in_cycle()), (State::Idle, 1));

    let mut timer = waiting_for_a_break();
    assert_eq!(timer.stop(t(FOCUS + MIN), &prefs()), vec![]);
    assert_eq!((timer.state(), timer.done_in_cycle()), (State::Idle, 0));
    let mut timer = waiting_for_a_break();
    assert_eq!(timer.reset(t(FOCUS + MIN), &prefs()), vec![]);
    assert_eq!((timer.state(), timer.done_in_cycle()), (State::Idle, 1));
}

/// Runs `n` focus intervals, each with its break, starting each at once,
/// and returns the phase each one waited for, the count after it, and how
/// long the break ran.
fn cycle(prefs: &Prefs, n: usize) -> Vec<(Phase, u8, i64)> {
    let mut timer = Timer::default();
    let mut now = 0;
    timer.start(t(now), prefs);
    let mut seen = vec![];
    for _ in 0..n {
        now += prefs.phase_ms(Phase::Focus);
        assert_eq!(timer.tick(t(now), prefs).last(), Some(&Effect::Chime));
        let State::Waiting { next } = timer.state() else {
            panic!("waiting after focus, got {:?}", timer.state());
        };
        let count = timer.done_in_cycle();
        timer.start_next(t(now), prefs);
        let length = timer.left_ms(t(now)).unwrap();
        seen.push((next, count, length));
        now += length;
        assert_eq!(
            timer.tick(t(now), prefs),
            vec![Effect::Chime],
            "a break ends with only the chime"
        );
        assert_eq!(timer.state(), State::Waiting { next: Phase::Focus });
        opened(&timer.start_next(t(now), prefs));
    }
    seen
}

#[test]
fn every_nth_focus_interval_is_followed_by_a_long_break() {
    assert_eq!(
        cycle(&prefs(), 5),
        vec![
            (Phase::ShortBreak, 1, SHORT),
            (Phase::ShortBreak, 2, SHORT),
            (Phase::ShortBreak, 3, SHORT),
            (Phase::LongBreak, 0, LONG),
            (Phase::ShortBreak, 1, SHORT),
        ]
    );
    let every_second = Prefs::new(25, 5, 15, 2, 10, true, false).unwrap();
    assert_eq!(
        cycle(&every_second, 3),
        vec![
            (Phase::ShortBreak, 1, SHORT),
            (Phase::LongBreak, 0, LONG),
            (Phase::ShortBreak, 1, SHORT)
        ]
    );
}

#[test]
fn a_countdown_completes_into_idle() {
    let mut timer = Timer::default();
    timer.set_mode(Mode::Countdown, t(0), &prefs());
    let session = opened(&timer.start(t(0), &prefs()));
    assert_eq!(timer.state(), running(session, 0, 0, Some(10 * MIN)));

    assert_eq!(
        timer.tick(t(11 * MIN), &prefs()),
        vec![
            Effect::Closed {
                session,
                at: t(10 * MIN),
                worked_ms: 10 * MIN,
                ending: Ending::Completed
            },
            Effect::Chime
        ]
    );
    assert_eq!(
        (timer.state(), timer.done_in_cycle()),
        (State::Idle, 0),
        "a countdown doesn't count toward a long break"
    );
}

#[test]
fn a_stopwatch_runs_until_stopped() {
    let mut timer = Timer::default();
    timer.set_mode(Mode::Stopwatch, t(0), &prefs());
    let session = opened(&timer.start(t(0), &prefs()));
    assert_eq!(timer.state(), running(session, 0, 0, None));

    assert_eq!(
        timer.tick(t(1000 * MIN), &prefs()),
        vec![],
        "no length to reach"
    );
    assert_eq!(
        (
            timer.elapsed_ms(t(1000 * MIN)),
            timer.left_ms(t(1000 * MIN))
        ),
        (Some(1000 * MIN), None)
    );
    assert_eq!(
        timer.stop(t(1000 * MIN), &prefs()),
        vec![Effect::Closed {
            session,
            at: t(1000 * MIN),
            worked_ms: 1000 * MIN,
            ending: Ending::Stopped
        }]
    );
}

#[test]
fn the_mode_changes_only_in_idle() {
    let (mut timer, _) = focusing(0);
    timer.set_mode(Mode::Stopwatch, t(MIN), &prefs());
    assert_eq!(timer.mode(), Mode::Pomodoro, "fixed while running");
    let mut timer = waiting_for_a_break();
    timer.set_mode(Mode::Countdown, t(FOCUS), &prefs());
    assert_eq!(timer.mode(), Mode::Pomodoro, "fixed while waiting");
    timer.stop(t(FOCUS), &prefs());
    timer.set_mode(Mode::Countdown, t(FOCUS), &prefs());
    assert_eq!(timer.mode(), Mode::Countdown, "changed in Idle");
}

#[test]
fn a_clock_moved_back_stops_the_time_instead_of_reversing_it() {
    let (mut timer, session) = focusing(10 * MIN);
    timer.tick(t(20 * MIN), &prefs());

    assert_eq!(
        timer.elapsed_ms(t(15 * MIN)),
        Some(10 * MIN),
        "running: the shown time doesn't decrease"
    );
    timer.tick(t(15 * MIN), &prefs());
    assert_eq!(timer.high_water(), t(20 * MIN), "high water never drops");

    timer.pause(t(16 * MIN), &prefs());
    assert_eq!(
        timer.state(),
        State::Paused {
            interval: Interval::Focus(session),
            banked_ms: 10 * MIN,
            length_ms: Some(FOCUS)
        },
        "a pause with the clock back banks the time at high water"
    );
    timer.resume(t(5 * MIN), &prefs());
    assert_eq!(
        timer.state(),
        running(session, 20 * MIN, 10 * MIN, Some(FOCUS)),
        "a resume with the clock back runs from high water"
    );
    assert_eq!(
        timer.elapsed_ms(t(21 * MIN)),
        Some(11 * MIN),
        "time runs again once the clock passes high water"
    );
    assert_eq!(
        timer.stop(t(MIN), &prefs()),
        vec![Effect::Closed {
            session,
            at: t(20 * MIN),
            worked_ms: 10 * MIN,
            ending: Ending::Stopped
        }],
        "the session can't end before it started"
    );
}

#[test]
fn a_clock_moved_back_across_a_restart_keeps_the_saved_high_water() {
    let session = SessionId::from_bytes(&[9; 16]).unwrap();
    let mut timer = Timer::from_stored(
        running(session, 10 * MIN, 0, Some(FOCUS)),
        Mode::Pomodoro,
        Picks::default(),
        0,
        t(30 * MIN),
    )
    .unwrap();

    assert_eq!(timer.catch_up(t(MIN), &prefs()), vec![], "nothing ran out");
    assert_eq!(
        (timer.elapsed_ms(t(MIN)), timer.high_water()),
        (Some(20 * MIN), t(30 * MIN)),
        "the time stands at the saved high water"
    );
    assert_eq!(
        timer.catch_up(t(36 * MIN), &prefs()),
        vec![
            Effect::Closed {
                session,
                at: t(35 * MIN),
                worked_ms: FOCUS,
                ending: Ending::Completed
            },
            Effect::Chime
        ],
        "and ends at its planned time once the clock is past it"
    );
}

#[test]
fn starting_from_a_task_retargets_a_focus_interval_and_starts_one_otherwise() {
    let mut timer = Timer::default();
    let session = opened(&timer.start_from_task(picks(1, &[2]), t(0), &prefs()));
    assert_eq!(
        (timer.state(), timer.picks()),
        (running(session, 0, 0, Some(FOCUS)), &picks(1, &[2])),
        "from Idle it opens a session"
    );
    let before = timer.clone();
    assert_eq!(
        timer.start_from_task(picks(1, &[2]), t(MIN), &prefs()),
        vec![],
        "clicking it again changes nothing"
    );
    assert!(timer.same_state_as(&before));

    assert_eq!(
        timer.start_from_task(picks(3, &[]), t(2 * MIN), &prefs()),
        vec![Effect::Retargeted { session }],
        "running: only the session's task and links change"
    );
    assert_eq!(timer.state(), running(session, 0, 0, Some(FOCUS)));

    timer.pause(t(3 * MIN), &prefs());
    assert_eq!(
        timer.start_from_task(picks(4, &[5]), t(4 * MIN), &prefs()),
        vec![Effect::Retargeted { session }],
        "paused: the same"
    );
    assert_eq!(
        timer.session(),
        Some(session),
        "still paused on the same session"
    );
    assert!(matches!(timer.state(), State::Paused { .. }));

    let mut timer = waiting_for_a_break();
    let session = opened(&timer.start_from_task(picks(1, &[]), t(FOCUS + MIN), &prefs()));
    assert_eq!(
        timer.state(),
        running(session, FOCUS + MIN, 0, Some(FOCUS)),
        "from Waiting it runs focus, skipping the break"
    );

    let mut timer = waiting_for_a_break();
    timer.start_next(t(FOCUS), &prefs());
    let session = opened(&timer.start_from_task(picks(1, &[]), t(FOCUS + MIN), &prefs()));
    assert_eq!(
        (timer.state(), timer.done_in_cycle()),
        (running(session, FOCUS + MIN, 0, Some(FOCUS)), 1),
        "in a break it ends the break early"
    );
}

#[test]
fn changing_the_picks_retargets_only_a_focus_interval() {
    let mut timer = Timer::default();
    assert_eq!(timer.set_picks(picks(1, &[2]), t(0), &prefs()), vec![]);
    let session = opened(&timer.start(t(0), &prefs()));
    assert_eq!(
        timer.set_picks(picks(1, &[2]), t(MIN), &prefs()),
        vec![],
        "the same picks"
    );
    assert_eq!(
        timer.set_picks(Picks::default(), t(MIN), &prefs()),
        vec![Effect::Retargeted { session }]
    );
    timer.tick(t(FOCUS), &prefs());
    assert_eq!(
        timer.set_picks(picks(7, &[]), t(FOCUS), &prefs()),
        vec![],
        "in Waiting the picks wait for the next interval"
    );
    let next = opened(&timer.start_from_task(picks(7, &[]), t(FOCUS), &prefs()));
    assert_ne!(next, session, "a later interval is a new session");
    assert_eq!(timer.picks(), &picks(7, &[]), "and starts with the picks");
}

#[test]
fn a_prefs_change_applies_to_the_next_interval() {
    let (mut timer, session) = focusing(0);
    let short = Prefs::new(1, 1, 1, 2, 1, true, false).unwrap();
    assert_eq!(
        timer.tick(t(2 * MIN), &short),
        vec![],
        "the running interval keeps 25"
    );
    timer.stop(t(2 * MIN), &short);
    let next = opened(&timer.start(t(2 * MIN), &short));
    assert_ne!(next, session);
    assert_eq!(
        timer.left_ms(t(2 * MIN)),
        Some(MIN),
        "the next one runs 1 minute"
    );
}

#[test]
fn from_stored_refuses_states_that_cant_happen() {
    let session = SessionId::from_bytes(&[9; 16]).unwrap();
    let stored = |state, mode| Timer::from_stored(state, mode, Picks::default(), 0, t(0));
    let paused = |interval, banked_ms, length_ms| State::Paused {
        interval,
        banked_ms,
        length_ms,
    };
    let refused = [
        (
            paused(Interval::ShortBreak, 0, Some(SHORT)),
            Mode::Countdown,
        ),
        (
            paused(Interval::Focus(session), 0, Some(FOCUS)),
            Mode::Stopwatch,
        ),
        (paused(Interval::Focus(session), 0, None), Mode::Pomodoro),
        (
            paused(Interval::Focus(session), FOCUS, Some(FOCUS)),
            Mode::Pomodoro,
        ),
        (
            paused(Interval::Focus(session), -1, Some(FOCUS)),
            Mode::Pomodoro,
        ),
        (State::Waiting { next: Phase::Focus }, Mode::Stopwatch),
    ];
    for (state, mode) in refused {
        assert_eq!(stored(state, mode), None, "{state:?} in {mode:?}");
    }
    let raised = Timer::from_stored(
        running(session, 5000, 0, None),
        Mode::Stopwatch,
        Picks::default(),
        0,
        t(10),
    )
    .unwrap();
    assert_eq!(
        (raised.high_water(), raised.elapsed_ms(t(0))),
        (t(5000), Some(0)),
        "high water is raised to since"
    );
}
