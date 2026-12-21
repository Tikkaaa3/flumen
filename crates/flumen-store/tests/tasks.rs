#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use flumen_model::{
    BlockKind, Blocked, Day, Edit, Ending, Estimate, InsertBy, Interval, Layout, Library, MarkSet,
    Mode, MonthDay, Phase, Point, Repeat, RepeatFrom, Rule, Selection, Snapshot, SpaceId, State,
    Task, Timestamp, Unit,
};
use flumen_store::{OpenError, Writer, start};
use rusqlite::Connection;

const MIN: i64 = 60_000;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open(path: &Path, now: i64) -> (Writer, Library<Writer>) {
    let (writer, snapshot) = start(path.to_owned()).wait().unwrap();
    let library = Library::open(snapshot, writer.clone(), t(now));
    (writer, library)
}

fn snapshot(path: &Path) -> Snapshot {
    start(path.to_owned()).wait().unwrap().1
}

/// Types a checklist line reading `text` at the end of the Space's
/// document and returns its block.
fn checklist_line(library: &mut Library<Writer>, space: SpaceId, text: &str, now: i64) -> Point {
    let end = library.document(space).unwrap().end().unwrap();
    let edit = |library: &mut Library<Writer>, at: Point, edit: Edit| {
        library
            .edit(space, Selection::caret(at).into(), edit, t(now))
            .and_then(|after| after.text())
            .unwrap()
            .head
    };
    let range = library.document(space).unwrap().range(end, end).unwrap();
    let at = edit(
        library,
        end,
        Edit::SetKind {
            range,
            kind: BlockKind::Check { done: false },
        },
    );
    let range = library.document(space).unwrap().range(at, at).unwrap();
    edit(
        library,
        at,
        Edit::Insert {
            range,
            text: text.into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
    )
}

#[test]
fn estimates_repeats_completions_and_sessions_survive_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let monday = Day::from_civil(2026, 11, 9).unwrap();
    let (writer, mut library) = open(&path, 0);
    let task = library.add_task("Report", Some(monday), t(1000)).unwrap();
    let rule = Rule::new(1, Unit::Months(MonthDay::On(31))).unwrap();
    let repeat = Repeat::new(rule, RepeatFrom::Finish);
    library.set_repeat(task, repeat, t(2000));
    library.set_estimate(task, Estimate::parse("1h 15m"), t(2000));
    let _ = library.focus_on_task(task, t(10 * MIN));
    let _ = library.stop_timer(t(35 * MIN));
    let first = library
        .complete_repeat(task, monday, t(40 * MIN))
        .expect("the task repeats");
    let _ = library.focus_on_task(task, t(50 * MIN));
    let _ = library.stop_timer(t(60 * MIN));
    let second = library
        .complete_repeat(task, monday.plus(1), t(70 * MIN))
        .expect("the task repeats");
    let _ = library.focus_on_task(task, t(80 * MIN));
    let _ = library.stop_timer(t(90 * MIN));
    writer.flush(Duration::from_secs(2)).unwrap();
    let saved = library.task(task).unwrap().clone();
    drop((library, writer));

    let (writer, mut library) = open(&path, 100 * MIN);

    assert_eq!(
        library.task(task),
        Some(&saved),
        "the task comes back whole"
    );
    assert_eq!(saved.repeat(), Some(repeat));
    assert_eq!(saved.estimate(), Estimate::from_minutes(75));
    assert_eq!(
        library.completions_done(),
        vec![second, first],
        "every completion comes back, the latest first"
    );
    assert_eq!(library.history().len(), 3, "and every linked session");
    assert_eq!(
        library.time_worked_ms(task),
        10 * MIN,
        "this occurrence counts only the session since the last check"
    );

    library.undo_completion(second, t(110 * MIN));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let (_writer, library) = open(&path, 120 * MIN);
    assert_eq!(library.completions_done(), vec![first], "undo is saved");
    assert_eq!(library.task(task).unwrap().due(), Some(second.due()));
}

#[test]
fn a_session_on_two_tasks_keeps_each_share_through_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let first = library.add_task("First", None, t(1000)).unwrap();
    let second = library.add_task("Second", None, t(2000)).unwrap();
    let _ = library.set_timer_mode(Mode::Stopwatch, t(3000));
    let _ = library.set_picks([first, second].into(), BTreeSet::new(), t(3000));
    let _ = library.start_timer(t(10 * MIN));
    let _ = library.stop_timer(t(40 * MIN + 1));
    writer.flush(Duration::from_secs(2)).unwrap();
    let session = library.history()[0].id();
    drop((library, writer));

    let (writer, mut library) = open(&path, 50 * MIN);

    let stored = library.session(session).unwrap().clone();
    assert_eq!(stored.worked_ms(), 30 * MIN + 1);
    assert_eq!(
        (stored.worked_on(first), stored.worked_on(second)),
        (15 * MIN + 1, 15 * MIN),
        "the odd millisecond stays with one task"
    );
    assert_eq!(library.time_worked_ms(first), 15 * MIN + 1);

    // Editing and deleting the tasks later leaves the old session's numbers.
    library.set_estimate(first, Estimate::from_minutes(90), t(51 * MIN));
    library.delete_task(second, t(52 * MIN));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let (_writer, library) = open(&path, 60 * MIN);
    assert_eq!(library.session(session), Some(&stored));
}

#[test]
fn a_session_that_restricts_its_notes_comes_back_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let note = library.create_space(Layout::Pages, t(1000));
    let other = library.create_space(Layout::Pages, t(2000));
    let task = library.add_task("Write", None, t(3000)).unwrap();
    let _ = library.set_timer_mode(Mode::Countdown, t(4000));
    let _ = library.set_picks([task].into(), [note].into(), t(4000));
    let _ = library.start_timer(t(5000));
    let scratch = library.create_scratch(t(6000));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    // The countdown ran out while the app was closed. It waits to be ended.
    let (writer, mut library) = open(&path, 60 * MIN);

    let run = library.timer().run().expect("the session is still on");
    assert_eq!((run.started_at(), run.restricted()), (t(5000), true));
    assert!(library.timer().is_finished());
    assert_eq!(*library.timer().picks().tasks(), [task].into());
    assert_eq!(*library.timer().picks().spaces(), [note, scratch].into());
    library.open_space(other, t(60 * MIN + 1));
    assert_eq!(library.blocked(), Some(Blocked::Note(other)));

    let _ = library.stop_timer(t(60 * MIN + 2));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (_writer, library) = open(&path, 61 * MIN);
    assert_eq!(library.timer().run(), None, "ending it is saved too");
    assert!(library.may_open(other));
    assert_eq!(*library.timer().picks().spaces(), [note].into());
}

#[test]
fn no_mode_and_the_picked_tasks_survive_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let first = library.add_task("First", None, t(1000)).unwrap();
    let second = library.add_task("Second", None, t(2000)).unwrap();
    let _ = library.clear_timer_mode(t(3000));
    let _ = library.set_picks([first, second].into(), BTreeSet::new(), t(3000));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let (_writer, library) = open(&path, 4000);

    assert_eq!(library.timer().picked_mode(), None);
    assert_eq!(library.timer().mode(), Mode::Stopwatch);
    assert_eq!(*library.timer().picks().tasks(), [first, second].into());
}

#[test]
fn a_reset_session_leaves_no_task_rows_behind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let task = library.add_task("Write", None, t(1000)).unwrap();
    let _ = library.focus_on_task(task, t(2000));
    let _ = library.reset_timer(t(3000));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let rows: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM session_task", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn an_unreadable_stored_rule_ends_the_repeat_and_keeps_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let due = Day::from_civil(2026, 11, 9).unwrap();
    let (writer, mut library) = open(&path, 0);
    let task = library.add_task("Report", Some(due), t(1000)).unwrap();
    let rule = Rule::new(1, Unit::Days).unwrap();
    library.set_repeat(task, Repeat::new(rule, RepeatFrom::Due), t(2000));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE task SET repeat_rule = 'FREQ=SOMETIMES'", [])
        .unwrap();

    let (_writer, library) = open(&path, 3000);

    let loaded = library.task(task).expect("the task still loads");
    assert_eq!(loaded.repeat(), None, "the repeat has ended");
    assert_eq!((loaded.title(), loaded.due()), ("Report", Some(due)));
}

#[test]
fn a_stored_rule_that_isnt_valid_text_ends_the_repeat_and_keeps_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let due = Day::from_civil(2026, 11, 9).unwrap();
    let (writer, mut library) = open(&path, 0);
    let task = library.add_task("Report", Some(due), t(1000)).unwrap();
    let rule = Rule::new(1, Unit::Days).unwrap();
    library.set_repeat(task, Repeat::new(rule, RepeatFrom::Due), t(2000));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE task SET repeat_rule = CAST(x'46524551ff' AS TEXT)",
            [],
        )
        .unwrap();

    let (_writer, library) = open(&path, 3000);

    let loaded = library.task(task).expect("the task still loads");
    assert_eq!(loaded.repeat(), None, "the repeat has ended");
    assert_eq!((loaded.title(), loaded.due()), ("Report", Some(due)));
}

#[test]
fn time_worked_stops_at_the_most_it_can_count() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let task = library.add_task("Report", None, t(1000)).unwrap();
    for start in [10, 20] {
        let _ = library.focus_on_task(task, t(start * MIN));
        let _ = library.stop_timer(t((start + 5) * MIN));
    }
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE session_task SET worked_ms = 9223372036854775807",
            [],
        )
        .unwrap();

    let (_writer, library) = open(&path, 30 * MIN);

    assert_eq!(library.time_worked_ms(task), i64::MAX);
}

#[test]
fn tasks_links_and_a_running_timer_come_back_and_catch_up_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let space = library.create_space(Layout::Pages, t(1000));
    let milk = checklist_line(&mut library, space, "milk", 2000);
    let tracked = library.promote_line(space, milk.block, t(3000)).unwrap();
    let typed = library
        .add_task("Call the bank", Day::from_civil(2026, 11, 9), t(4000))
        .unwrap();
    library.link_task(typed, space);
    let gone = library.add_task("Old idea", None, t(5000)).unwrap();
    library.delete_task(gone, t(6000));
    let _ = library.focus_on_task(typed, t(10 * MIN));
    let session = library.timer().session().unwrap();
    writer.flush(Duration::from_secs(2)).unwrap();
    let tasks: Vec<Task> = [tracked, typed, gone]
        .map(|id| library.task(id).unwrap().clone())
        .into();
    drop((library, writer));

    let stored = snapshot(&path);
    assert_eq!(stored.tasks, tasks, "every task comes back field by field");
    assert_eq!(
        stored.timer.state(),
        State::Running {
            interval: Interval::Focus(session),
            since: t(10 * MIN),
            banked_ms: 0,
            length_ms: Some(25 * MIN)
        },
        "the timer is saved running"
    );

    let (writer, library) = open(&path, 500 * MIN);
    assert_eq!(
        library
            .session(session)
            .map(|s| (s.ended_at(), s.ending(), s.worked_ms())),
        Some((Some(t(35 * MIN)), Some(Ending::Completed), 25 * MIN)),
        "the interval ended at its planned time while the app was closed"
    );
    assert_eq!(library.session_spaces(session), vec![space]);
    assert_eq!(
        (library.task_spaces(tracked), library.task_spaces(typed)),
        (vec![space], vec![space]),
        "both tasks link the Space"
    );
    assert_eq!(
        library
            .task(tracked)
            .unwrap()
            .joined_line()
            .map(|l| l.block()),
        Some(milk.block),
        "the tracked line is still joined"
    );
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));
    let caught_up = snapshot(&path);
    assert_eq!(
        caught_up.timer.state(),
        State::Waiting {
            next: Phase::ShortBreak
        },
        "the catch-up is saved"
    );
    assert_eq!(
        caught_up
            .sessions
            .iter()
            .map(|s| s.is_open())
            .collect::<Vec<_>>(),
        vec![false]
    );
}

/// A task's title, done time, and joined flag, and its line's kind and done.
type LineRow = (String, Option<i64>, i64, Option<String>, Option<i64>);

#[test]
fn checking_a_tracked_line_saves_its_block_and_task_together() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let space = library.create_space(Layout::Pages, t(1000));
    let milk = checklist_line(&mut library, space, "milk", 2000);
    let empty = {
        let end = library.document(space).unwrap().end().unwrap();
        let range = library.document(space).unwrap().range(end, end).unwrap();
        library
            .edit(
                space,
                Selection::caret(end).into(),
                Edit::Break { range },
                t(2500),
            )
            .and_then(|after| after.text())
            .unwrap()
            .head
    };
    let tracked = library.promote_line(space, milk.block, t(3000)).unwrap();
    let untitled = library.promote_line(space, empty.block, t(3000)).unwrap();
    library.set_task_done(tracked, true, t(4000)).unwrap();
    library
        .edit(
            space,
            Selection::caret(empty).into(),
            Edit::BackspaceAtStart { block: empty.block },
            t(5000),
        )
        .unwrap();
    assert_eq!(
        writer.flush(Duration::from_secs(2)),
        Ok(()),
        "an empty title on a line that left its task commits"
    );
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    let rows: Vec<LineRow> = conn
        .prepare(
            "SELECT t.title, t.done_at, t.joined, b.kind, b.done
             FROM task t LEFT JOIN block b ON b.id = t.line_block ORDER BY t.created_at, t.title DESC",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        vec![
            ("milk".into(), Some(4000), 1, Some("check".into()), Some(1)),
            (String::new(), None, 0, Some("p".into()), Some(0)),
        ],
        "the checked line and its done task, and the empty line's task left behind"
    );
    drop(conn);
    let (_, library) = open(&path, 6000);
    assert_eq!(
        library.task(untitled).map(Task::display_title),
        Some("Untitled task")
    );
}

#[test]
fn a_corrupt_task_session_or_timer_row_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let task = library.add_task("Write", None, t(10)).unwrap();
    let _ = library.focus_on_task(task, t(20));
    let session = library.timer().session().unwrap();
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let cases = [
        (
            "UPDATE task SET title = 'a' || char(10) || 'b'",
            format!("task {task}: LineBreakInTitle"),
        ),
        (
            "UPDATE session SET mode = 'sprint'",
            format!("session {session}: unknown mode \"sprint\""),
        ),
        (
            "UPDATE timer SET length_ms = NULL",
            "timer: Running { interval: Focus(".to_owned()
                + &session.to_string()
                + "), since: Timestamp(20), banked_ms: 0, length_ms: None } can't happen in Pomodoro",
        ),
    ];
    for (damage, reason) in cases {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(&format!("PRAGMA ignore_check_constraints = ON; {damage}"))
            .unwrap();
        drop(conn);
        assert_eq!(
            start(path.clone()).wait().map(|_| ()),
            Err(OpenError::Corrupt { reason }),
            "{damage}"
        );
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "UPDATE task SET title = 'Write';
                 UPDATE session SET mode = 'pomodoro';
                 UPDATE timer SET length_ms = 1500000;",
            )
            .unwrap();
    }
    assert_eq!(snapshot(&path).tasks.len(), 1, "the repaired rows load");
}

#[test]
fn ten_thousand_tasks_and_sessions_load_and_the_time_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let spaces: Vec<SpaceId> = (0..20)
        .map(|n| library.create_space(Layout::Pages, t(n)))
        .collect();
    let mut now = 1000;
    for n in 0..10_000usize {
        now += 10;
        let due = (n % 3 == 0).then(|| Day::from_days(20_000 + (n % 60) as i32));
        let task = library
            .add_task(&format!("Task number {n}"), due, t(now))
            .unwrap();
        library.link_task(task, spaces[n % spaces.len()]);
        if n % 4 == 0 {
            library.set_task_done(task, true, t(now)).unwrap();
        }
        let _ = library.focus_on_task(task, t(now));
        now += 2000;
        let _ = library.stop_timer(t(now));
    }
    writer.flush(Duration::from_secs(30)).unwrap();
    drop((library, writer));
    let empty_dir = tempfile::tempdir().unwrap();
    let empty = empty_dir.path().join("flumen.db");
    drop(start(empty.clone()).wait().unwrap());

    let time = |path: &Path| {
        let mut runs: Vec<(Duration, Duration, usize)> = (0..7)
            .map(|_| {
                let began = Instant::now();
                let (writer, snapshot) = start(path.to_owned()).wait().unwrap();
                let loaded = began.elapsed();
                let rows = snapshot.tasks.len() + snapshot.sessions.len() + snapshot.links.len();
                let began = Instant::now();
                let library = Library::open(snapshot, writer.clone(), t(0));
                let opened = began.elapsed();
                drop((library, writer));
                (loaded, opened, rows)
            })
            .collect();
        runs.sort();
        runs
    };
    let baseline = time(&empty);
    let full = time(&path);
    let median = |runs: &[(Duration, Duration, usize)]| runs[runs.len() / 2];
    let (base_load, base_open, _) = median(&baseline);
    let (load, open, rows) = median(&full);
    eprintln!(
        "load: 7 runs each, empty file median {base_load:?} (+ Library::open {base_open:?}), \
         10,000 tasks, 10,000 sessions, and {} links median {load:?} (+ Library::open {open:?}), \
         spread {:?} to {:?}",
        rows - 20_000,
        full[0].0,
        full[6].0
    );
    assert_eq!(
        rows, 40_000,
        "10,000 tasks, 10,000 sessions, and 20,000 links"
    );
    assert!(load < Duration::from_millis(500), "loading took {load:?}");
}

#[test]
fn the_board_its_cards_and_the_shown_board_survive_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let today = Day::from_civil(2026, 11, 24).unwrap();
    let (writer, mut library) = open(&path, 0);
    library.set_tasks_board(true, t(1000));
    let [todo, doing, done] = [0, 1, 2].map(|k| library.board_columns()[k].id());
    let a = library.add_card(todo, "Draft", t(2000)).unwrap();
    let b = library.add_card(todo, "Outline", t(3000)).unwrap();
    library.move_card(b, todo, 0, today, t(4000));
    library.move_card(a, done, 0, today, t(5000));
    library.rename_column(doing, "In progress", t(6000));
    let review = library.add_column("Review", t(7000)).unwrap();
    library.move_column(review, 1, t(8000));
    let listed = library.add_task("Listed", None, t(9000)).unwrap();
    writer.flush(Duration::from_secs(2)).unwrap();
    drop(library);
    drop(writer);

    let (_writer, library) = open(&path, 10_000);
    assert!(library.ui().tasks_board());
    let names: Vec<&str> = library.board_columns().iter().map(|c| c.title()).collect();
    assert_eq!(names, ["To do", "Review", "In progress", "Done"]);
    assert_eq!(library.done_column().map(|c| c.id()), Some(done));
    let titles = |column| {
        library
            .column_cards(column)
            .into_iter()
            .map(Task::title)
            .collect::<Vec<_>>()
    };
    assert_eq!(titles(todo), ["Outline"]);
    assert_eq!(titles(done), ["Draft"]);
    assert!(library.task(a).unwrap().is_done());
    let open: Vec<_> = library.tasks_open().into_iter().map(Task::id).collect();
    assert_eq!(open, [listed], "the list holds no card");
}

#[test]
fn a_cards_details_and_the_boards_labels_survive_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let today = Day::from_civil(2026, 11, 24).unwrap();
    let (writer, mut library) = open(&path, 0);
    library.set_tasks_board(true, t(1000));
    let [todo, doing, _] = [0, 1, 2].map(|k| library.board_columns()[k].id());
    let card = library.add_card(todo, "Paint", t(2000)).unwrap();
    library.move_card(card, doing, 0, today, t(3000));
    library.set_card_description(card, "Two coats.\nWhite, matte.", t(4000));
    library.add_card_step(card, "Buy paint", t(4000));
    library.add_card_step(card, "Sand", t(4000));
    library.set_card_step_done(card, 0, true, t(4000));
    let home = library
        .add_label("Home", Some(flumen_model::TagColor::Green), t(5000))
        .unwrap();
    let gone = library.add_label("Old", None, t(5000)).unwrap();
    library.toggle_card_label(card, home, t(6000));
    library.delete_label(gone, t(6000));
    library.set_card_cover(card, Some(flumen_model::TagColor::Blue), t(7000));
    writer.flush(Duration::from_secs(2)).unwrap();
    drop(library);
    drop(writer);

    let (_writer, library) = open(&path, 10_000);
    let task = library.task(card).unwrap();
    assert_eq!(task.card().unwrap().since(), Some(t(3000)));
    assert_eq!(task.description(), "Two coats.\nWhite, matte.");
    let steps: Vec<(&str, bool)> = task
        .steps()
        .iter()
        .map(|s| (s.text(), s.is_done()))
        .collect();
    assert_eq!(steps, [("Buy paint", true), ("Sand", false)]);
    assert_eq!(task.cover(), Some(flumen_model::TagColor::Blue));
    let labels: Vec<&str> = library
        .card_labels(card)
        .iter()
        .map(|l| l.title())
        .collect();
    assert_eq!(labels, ["Home"]);
    assert_eq!(
        library.board_labels().len(),
        1,
        "the deleted label stays gone"
    );
    assert_eq!(
        library.label(home).unwrap().color(),
        flumen_model::TagColor::Green
    );
}

#[test]
fn folders_and_the_notes_in_them_survive_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path, 0);
    let projects = library.create_folder("Projects", None, t(1000)).unwrap();
    let flumen = library
        .create_folder("Flumen", Some(projects), t(1000))
        .unwrap();
    let gone = library.create_folder("Old", None, t(1000)).unwrap();
    let note = library.create_space(Layout::Pages, t(2000));
    library.set_space_folder(note, Some(flumen)).unwrap();
    let loose = library.create_space(Layout::Pages, t(2000));
    library.set_space_folder(loose, Some(gone)).unwrap();
    library.delete_folder(gone, t(3000)).unwrap();
    writer.flush(Duration::from_secs(2)).unwrap();
    drop(library);
    drop(writer);

    let (_writer, library) = open(&path, 10_000);
    assert_eq!(library.space_folder(note), Some(flumen));
    assert_eq!(library.folder_path(flumen), "Projects/Flumen");
    assert_eq!(
        library.space_folder(loose),
        None,
        "it moved up to the top level"
    );
    assert!(
        library.folder(gone).is_none(),
        "the deleted folder stays gone"
    );
    assert_eq!(library.folders().count(), 2);
}
