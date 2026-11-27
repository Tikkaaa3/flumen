use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flumen_model::{
    Change, Day, Ending, FocusSession, Id, Interval, Layout, Lifecycle, Line, Link, LinkFrom, Mode,
    Page, Persist, Picks, Prefs, Snapshot, Space, State, Tag, TagName, Task, TasksView, Timer,
    Timestamp, UiState,
};
use rusqlite::Connection;

use crate::{FlushError, Writer};

fn id<K>(kind: u8, n: u8) -> Id<K> {
    let mut bytes = [0u8; 16];
    bytes[0] = kind;
    bytes[15] = n;
    Id::from_bytes(&bytes).unwrap()
}

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn space(n: u8) -> Space {
    Space::from_stored(
        id(0x5a, n),
        Layout::Pages,
        None,
        Lifecycle::Active,
        t(1),
        t(1),
        None,
        false,
        BTreeSet::new(),
    )
    .unwrap()
}

fn task(n: u8, title: &str, line: Option<Line>, deleted: Option<i64>) -> Task {
    Task::from_stored(
        id(0x7a, n),
        title.into(),
        None,
        None,
        line,
        t(10),
        t(20),
        deleted.map(t),
    )
    .unwrap()
}

fn line(joined: bool) -> Option<Line> {
    Some(Line::new(id(0x5a, 1), id(0xb1, 1), joined))
}

fn session(n: u8, ended: Option<(i64, Ending)>) -> FocusSession {
    FocusSession::from_stored(
        id(0x5e, n),
        Mode::Pomodoro,
        None,
        t(100),
        ended.map(|(at, ending)| (t(at), ending)),
        0,
    )
    .unwrap()
}

fn link(n: u8, from: LinkFrom) -> Link {
    Link::from_stored(id(0x11, n), from, id(0x5a, 1))
}

fn open(path: &Path) -> (Writer, Snapshot) {
    crate::start(path.to_owned()).wait().unwrap()
}

fn commit(writer: &Writer, changes: Vec<Change>) -> Result<(), FlushError> {
    writer.clone().persist(changes);
    writer.flush(Duration::from_secs(2))
}

fn temp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    (dir, path)
}

#[test]
fn every_new_record_comes_back_field_by_field() {
    let (_dir, path) = temp();
    let (writer, _) = open(&path);
    let tasks = vec![
        Task::from_stored(
            id(0x7a, 1),
            "Call the bank".into(),
            Some(t(30)),
            Some(Day::from_civil(2026, 11, 10).unwrap()),
            None,
            t(10),
            t(30),
            None,
        )
        .unwrap(),
        task(2, "", line(false), None),
        task(
            3,
            "Buy milk",
            Some(Line::new(id(0x5a, 2), id(0xb1, 2), true)),
            None,
        ),
        task(4, "Gone", None, Some(15)),
    ];
    let sessions = vec![
        session(1, Some((1_500_100, Ending::Completed))),
        FocusSession::from_stored(
            id(0x5e, 2),
            Mode::Stopwatch,
            Some(id(0x7a, 1)),
            t(2_000_000),
            Some((t(2_090_000), Ending::Stopped)),
            90_000,
        )
        .unwrap(),
        FocusSession::from_stored(id(0x5e, 3), Mode::Countdown, None, t(3_000_000), None, 0)
            .unwrap(),
    ];
    let links = vec![
        link(1, LinkFrom::Task(id(0x7a, 1))),
        Link::from_stored(id(0x11, 2), LinkFrom::Task(id(0x7a, 1)), id(0x5a, 2)),
        link(3, LinkFrom::Session(id(0x5e, 3))),
    ];
    let running = Timer::from_stored(
        State::Running {
            interval: Interval::Focus(id(0x5e, 3)),
            since: t(3_000_000),
            banked_ms: 0,
            length_ms: Some(600_000),
        },
        Mode::Countdown,
        Picks::new(Some(id(0x7a, 1)), [id(0x5a, 1), id(0x5a, 2)].into()),
        2,
        t(3_000_500),
    )
    .unwrap();
    let prefs = Prefs::new(50, 10, 30, 2, 45, false, true).unwrap();
    let ui = UiState::new(Page::Tasks, None).with_tasks_view(TasksView::Upcoming);
    let mut batch = vec![Change::Space(space(1)), Change::Space(space(2))];
    batch.extend(tasks.iter().cloned().map(Change::Task));
    batch.extend(sessions.iter().cloned().map(Change::Session));
    batch.extend(links.iter().copied().map(Change::Link));
    batch.extend([
        Change::Timer(running.clone()),
        Change::Prefs(prefs),
        Change::Ui(ui),
    ]);
    assert_eq!(
        commit(&writer, batch),
        Ok(()),
        "every record commits at once"
    );
    drop(writer);

    let (writer, snapshot) = open(&path);
    assert_eq!(snapshot.tasks, tasks, "tasks, in creation order");
    assert_eq!(snapshot.sessions, sessions, "sessions, in start order");
    assert_eq!(snapshot.links, links, "links, in id order");
    assert_eq!(snapshot.timer, running, "the running timer and its picks");
    assert_eq!(
        (snapshot.prefs, snapshot.ui),
        (prefs, ui),
        "the prefs and the view"
    );

    let idle = Timer::from_stored(
        State::Idle,
        Mode::Countdown,
        Picks::new(None, [id(0x5a, 2)].into()),
        0,
        t(3_100_000),
    )
    .unwrap();
    let stopped = FocusSession::from_stored(
        id(0x5e, 3),
        Mode::Countdown,
        None,
        t(3_000_000),
        Some((t(3_100_000), Ending::Stopped)),
        100_000,
    )
    .unwrap();
    assert_eq!(
        commit(
            &writer,
            vec![
                Change::Timer(idle.clone()),
                Change::Session(stopped.clone())
            ]
        ),
        Ok(())
    );
    drop(writer);
    let (_, snapshot) = open(&path);
    assert_eq!(snapshot.timer, idle, "the picks are replaced, not added to");
    assert_eq!(snapshot.sessions[2], stopped, "the session is closed");
    let picks: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM timer_pick", [], |row| row.get(0))
        .unwrap();
    assert_eq!(picks, 1, "one timer_pick row is left");
}

type Claims = (Vec<u8>, Vec<u8>, Vec<u8>);

/// What a commit leaves: live owners of the line's block, links, and open
/// sessions, by the last byte of their ids.
fn claims(path: &Path) -> Claims {
    let conn = Connection::open(path).unwrap();
    let ids = |sql: &str| -> Vec<u8> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .unwrap()
            .map(|id| id.unwrap()[15])
            .collect()
    };
    (
        ids("SELECT id FROM task WHERE line_block IS NOT NULL AND deleted_at IS NULL ORDER BY id"),
        ids("SELECT id FROM link ORDER BY id"),
        ids("SELECT id FROM session WHERE ended_at IS NULL ORDER BY id"),
    )
}

/// Commits `setup`, then `pair(old, new)` as one batch, with the old
/// record's id sorting first and then last.
fn both_orders(
    setup: impl Fn(u8) -> Vec<Change>,
    pair: impl Fn(u8, u8) -> Vec<Change>,
) -> Vec<(Result<(), FlushError>, Claims)> {
    [(1, 2), (2, 1)]
        .into_iter()
        .map(|(old, new)| {
            let (_dir, path) = temp();
            let (writer, _) = open(&path);
            let mut first = vec![Change::Space(space(1))];
            first.extend(setup(old));
            commit(&writer, first).unwrap();
            let result = commit(&writer, pair(old, new));
            drop(writer);
            (result, claims(&path))
        })
        .collect()
}

#[test]
fn a_removed_link_commits_before_its_replacement() {
    let outcome = both_orders(
        |old| {
            vec![
                Change::Task(task(9, "Write", None, None)),
                Change::Link(link(old, LinkFrom::Task(id(0x7a, 9)))),
            ]
        },
        |old, new| {
            vec![
                Change::LinkRemoved { id: id(0x11, old) },
                Change::Link(link(new, LinkFrom::Task(id(0x7a, 9)))),
            ]
        },
    );
    assert_eq!(
        outcome,
        vec![
            (Ok(()), (vec![], vec![2], vec![])),
            (Ok(()), (vec![], vec![1], vec![]))
        ]
    );
}

#[test]
fn a_task_that_lets_go_of_a_line_commits_before_its_new_owner() {
    for released in [
        task(0, "Buy milk", line(false), Some(30)),
        task(0, "Buy milk", None, None),
    ] {
        let outcome = both_orders(
            |old| vec![Change::Task(task(old, "Buy milk", line(true), None))],
            |old, new| {
                let released = Task::from_stored(
                    id(0x7a, old),
                    released.title().into(),
                    None,
                    None,
                    released.line(),
                    t(10),
                    t(30),
                    released.deleted_at(),
                )
                .unwrap();
                vec![
                    Change::Task(released),
                    Change::Task(task(new, "Buy milk", line(true), None)),
                ]
            },
        );
        assert_eq!(
            outcome,
            vec![
                (Ok(()), (vec![2], vec![], vec![])),
                (Ok(()), (vec![1], vec![], vec![]))
            ],
            "released by {}",
            if released.line().is_some() {
                "a delete"
            } else {
                "dropping the line"
            }
        );
    }
}

#[test]
fn a_closed_or_removed_session_commits_before_the_next_open_one() {
    let outcome = both_orders(
        |old| vec![Change::Session(session(old, None))],
        |old, new| {
            vec![
                Change::Session(session(old, Some((5000, Ending::Stopped)))),
                Change::Session(session(new, None)),
            ]
        },
    );
    assert_eq!(
        outcome,
        vec![
            (Ok(()), (vec![], vec![], vec![2])),
            (Ok(()), (vec![], vec![], vec![1]))
        ],
        "stopped, then the next"
    );

    let outcome = both_orders(
        |old| {
            vec![
                Change::Session(session(old, None)),
                Change::Link(link(old, LinkFrom::Session(id(0x5e, old)))),
            ]
        },
        |old, new| {
            vec![
                Change::LinkRemoved { id: id(0x11, old) },
                Change::SessionRemoved { id: id(0x5e, old) },
                Change::Session(session(new, None)),
            ]
        },
    );
    assert_eq!(
        outcome,
        vec![
            (Ok(()), (vec![], vec![], vec![2])),
            (Ok(()), (vec![], vec![], vec![1]))
        ],
        "reset with its link, then the next"
    );
}

#[test]
fn a_tag_can_take_the_name_another_tag_gives_up_in_one_batch() {
    let tagged = |n: u8, tags: &[u8]| {
        Space::from_stored(
            id(0x5a, n),
            Layout::Pages,
            None,
            Lifecycle::Active,
            t(1),
            t(1),
            None,
            false,
            tags.iter().map(|tag| id(0x7b, *tag)).collect(),
        )
        .unwrap()
    };
    let tag =
        |n: u8, name: &str| Tag::from_stored(id(0x7b, n), TagName::parse(name).unwrap(), t(5));
    for (old, new) in [(1, 2), (2, 1)] {
        let (_dir, path) = temp();
        let (writer, _) = open(&path);
        commit(
            &writer,
            vec![
                Change::Tag(tag(old, "Work")),
                Change::Space(tagged(1, &[old])),
            ],
        )
        .unwrap();

        let renamed = commit(
            &writer,
            vec![
                Change::Tag(tag(old, "Job")),
                Change::Tag(tag(new, "work")),
                Change::Space(tagged(1, &[old, new])),
            ],
        );
        drop(writer);

        assert_eq!(renamed, Ok(()), "the old tag's id sorts {old} of 2");
        let (_, snapshot) = open(&path);
        let mut names: Vec<&str> = snapshot
            .tags
            .iter()
            .map(|tag| tag.name().as_str())
            .collect();
        names.sort();
        assert_eq!(names, vec!["Job", "work"]);
        assert_eq!(
            snapshot.spaces.iter().find(|s| s.id() == id(0x5a, 1)),
            Some(&tagged(1, &[old, new]))
        );
    }
}
