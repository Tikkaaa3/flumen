use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;
use std::time::{Duration, Instant};

use focus_model::{
    BlockKind, Edit, InkAnchor, InkColor, InkWidth, InsertBy, Layout, Library, MarkSet, Selected,
    Selection, SpaceId, TextRange, Timestamp,
};
use focus_store::{AUTOSAVE_WINDOW, start};
use rusqlite::Connection;

const CHILD_DB: &str = "FOCUS_CRASH_CHILD_DB";
const TYPING_CHILD_DB: &str = "FOCUS_TYPING_CHILD_DB";
const CANVAS_CHILD_DB: &str = "FOCUS_CANVAS_CHILD_DB";
const TASKS_CHILD_DB: &str = "FOCUS_TASKS_CHILD_DB";
const KILLS: usize = 100;

/// The tasks test's children write enough to delay another test's commits
/// past the window its timing checks allow, so it runs alone. The others
/// ran side by side before it existed and still do.
static KILLERS: RwLock<()> = RwLock::new(());

fn side_by_side() -> RwLockReadGuard<'static, ()> {
    KILLERS.read().unwrap_or_else(|e| e.into_inner())
}

fn alone() -> RwLockWriteGuard<'static, ()> {
    KILLERS.write().unwrap_or_else(|e| e.into_inner())
}

/// The child half. Without the variable it returns at once, so a normal test
/// run passes it.
#[test]
fn crash_child() {
    let Some(path) = std::env::var_os(CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer, Timestamp::now());
    let mut out = std::io::stdout().lock();
    loop {
        let id = library.create_space(Layout::Pages, Timestamp::now());
        writeln!(out, "created {id}").unwrap();
        out.flush().unwrap();
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn killed_writers_keep_a_gap_free_prefix() {
    let _turn = side_by_side();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(23);
    let mut stored_before: HashSet<String> = HashSet::new();
    let mut created_total = 0;

    for run in 0..KILLS {
        let mut child = Command::new(&exe)
            .args(["crash_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .filter_map(|line| {
                    // The harness prints "test crash_child ... " without a
                    // line break, so the first report shares its line.
                    let (_, id) = line.split_once("created ")?;
                    Some((Instant::now(), id.to_owned()))
                })
                .collect::<Vec<_>>()
        });
        thread::sleep(Duration::from_millis(rng.u64(20..400)));
        let killed_at = Instant::now();
        child.kill().unwrap();
        child.wait().unwrap();
        let reported = reader.join().unwrap();

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        // A kill can land before the child's first migration commits.
        let migrated: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE name = 'space'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let stored: HashSet<String> = if migrated {
            conn.prepare("SELECT id FROM space")
                .unwrap()
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .unwrap()
                .map(|bytes| SpaceId::from_bytes(&bytes.unwrap()).unwrap().to_string())
                .collect()
        } else {
            HashSet::new()
        };
        drop(conn);

        assert!(
            stored.is_superset(&stored_before),
            "run {run}: earlier commits are still there"
        );
        let added: HashSet<String> = stored.difference(&stored_before).cloned().collect();
        assert!(
            added.len() <= reported.len(),
            "run {run}: {} new Spaces stored but only {} reported",
            added.len(),
            reported.len()
        );
        let prefix: HashSet<String> = reported[..added.len()]
            .iter()
            .map(|(_, id)| id.clone())
            .collect();
        assert_eq!(
            added, prefix,
            "run {run}: the new Spaces are the first ones created"
        );
        let must_survive = reported
            .iter()
            .filter(|(at, _)| {
                killed_at.duration_since(*at) > AUTOSAVE_WINDOW + Duration::from_millis(50)
            })
            .count();
        assert!(
            added.len() >= must_survive,
            "run {run}: kept {} of the {must_survive} Spaces created more than the window before the kill",
            added.len()
        );

        created_total += added.len();
        stored_before = stored;
    }
    assert!(
        created_total > KILLS * 10,
        "the children did real work, stored {created_total} Spaces"
    );
}

/// The `n`th thing the typing child types: letters, with an Enter after
/// every 40 of them.
fn typed(n: usize) -> char {
    if n % 41 == 40 {
        '\n'
    } else {
        (b'a' + (n % 26) as u8) as char
    }
}

/// Types into the open Pages Space every 5 ms and reports how many
/// characters the document has after each. Every tenth character also gets
/// a stroke on it, whose one point holds the stroke's number and the
/// character's. Returns at once without the variable.
#[test]
fn typing_child() {
    let Some(path) = std::env::var_os(TYPING_CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer, Timestamp::now());
    let space = match library.ui().open_space() {
        Some(space) => space,
        None => library.create_space(Layout::Pages, Timestamp::now()),
    };
    let document = library.document(space).unwrap();
    let mut count = document
        .text_in(
            document
                .range(document.start().unwrap(), document.end().unwrap())
                .unwrap(),
        )
        .chars()
        .count();
    let mut strokes = document.strokes().len();
    let mut out = std::io::stdout().lock();
    loop {
        let document = library.document(space).unwrap();
        let end = document.end().unwrap();
        let range = document.range(end, end).unwrap();
        let edit = match typed(count) {
            '\n' => Edit::Break { range },
            c => Edit::Insert {
                range,
                text: c.to_string(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Typing,
            },
        };
        let caret = library
            .edit(space, Selection::caret(end).into(), edit, Timestamp::now())
            .and_then(|after| after.text())
            .unwrap()
            .head;
        count += 1;
        if count % 10 == 0 && caret.offset > 0 {
            let edit = Edit::AddStroke {
                anchor: InkAnchor::Text {
                    block: caret.block,
                    at: caret.offset - 1,
                },
                width: InkWidth::Medium,
                color: InkColor::Blue,
                points: vec![[strokes as f32, (count - 1) as f32]],
            };
            library
                .edit(
                    space,
                    Selection::caret(caret).into(),
                    edit,
                    Timestamp::now(),
                )
                .unwrap();
            strokes += 1;
        }
        writeln!(out, "typed {count} {strokes}").unwrap();
        out.flush().unwrap();
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn killed_typing_keeps_a_prefix_of_what_was_typed() {
    let _turn = side_by_side();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(29);
    let mut stored_before = 0;
    let mut strokes_before = 0;
    let mut largest_loss = Duration::ZERO;

    for run in 0..KILLS {
        let mut child = Command::new(&exe)
            .args(["typing_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(TYPING_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .filter_map(|line| {
                    let (_, counts) = line.split_once("typed ")?;
                    let (count, strokes) = counts.split_once(' ')?;
                    Some((
                        Instant::now(),
                        count.parse::<usize>().ok()?,
                        strokes.parse::<usize>().ok()?,
                    ))
                })
                .collect::<Vec<_>>()
        });
        thread::sleep(Duration::from_millis(rng.u64(20..400)));
        let killed_at = Instant::now();
        child.kill().unwrap();
        child.wait().unwrap();
        let reported = reader.join().unwrap();

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        let migrated: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE name = 'block'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let blocks: Vec<String> = if migrated {
            conn.prepare("SELECT text FROM block ORDER BY ord, id")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        } else {
            vec![]
        };
        let inked: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE name = 'stroke'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        // Each stroke as its number, the character it was drawn on, and the
        // character its anchor names now.
        let mut strokes: Vec<(usize, usize, Option<char>)> = if inked {
            conn.prepare(
                "SELECT s.points, s.at, b.text FROM stroke s JOIN block b ON b.id = s.block",
            )
            .unwrap()
            .query_map([], |row| {
                let points: Vec<u8> = row.get(0)?;
                let at = row.get::<_, i64>(1)? as usize;
                let text: String = row.get(2)?;
                let value = |i: usize| f32::from_le_bytes(points[i..i + 4].try_into().unwrap());
                Ok((
                    value(0) as usize,
                    value(4) as usize,
                    text.get(at..).and_then(|rest| rest.chars().next()),
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
        } else {
            vec![]
        };
        strokes.sort();
        let dangling: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        drop(conn);
        assert_eq!(dangling, 0, "run {run}: no stroke names a missing block");
        let stored = blocks.join("\n");
        let stored_count = stored.chars().count();

        let expected: String = (0..stored_count).map(typed).collect();
        assert_eq!(
            stored, expected,
            "run {run}: the stored text is a prefix of what was typed"
        );
        assert!(
            stored_count >= stored_before,
            "run {run}: earlier commits are still there"
        );
        let last_reported = reported.last().map_or(stored_before, |(_, n, _)| *n);
        assert!(
            stored_count <= last_reported + 1,
            "run {run}: {stored_count} stored but {last_reported} reported"
        );
        let old_enough = |at: &Instant| {
            killed_at.duration_since(*at) > AUTOSAVE_WINDOW + Duration::from_millis(50)
        };
        let must_survive = reported
            .iter()
            .filter(|(at, _, _)| old_enough(at))
            .map(|(_, n, _)| *n)
            .max()
            .unwrap_or(0);
        assert!(
            stored_count >= must_survive,
            "run {run}: kept {stored_count} of the {must_survive} characters typed more than the window before the kill"
        );
        if let Some((at, _, _)) = reported.iter().find(|(_, n, _)| *n > stored_count) {
            largest_loss = largest_loss.max(killed_at.duration_since(*at));
        }

        let numbers: Vec<usize> = strokes.iter().map(|(k, _, _)| *k).collect();
        assert_eq!(
            numbers,
            (0..strokes.len()).collect::<Vec<_>>(),
            "run {run}: the stored strokes are the first ones drawn"
        );
        for (k, drawn_on, now_on) in &strokes {
            assert_eq!(
                *now_on,
                Some(typed(*drawn_on)),
                "run {run}: stroke {k} is still on character {drawn_on}"
            );
        }
        assert!(
            strokes.len() >= strokes_before,
            "run {run}: earlier strokes are still there"
        );
        let strokes_must_survive = reported
            .iter()
            .filter(|(at, _, _)| old_enough(at))
            .map(|(_, _, strokes)| *strokes)
            .max()
            .unwrap_or(0);
        assert!(
            strokes.len() >= strokes_must_survive,
            "run {run}: kept {} of the {strokes_must_survive} strokes drawn more than the window before the kill",
            strokes.len()
        );
        stored_before = stored_count;
        strokes_before = strokes.len();
    }
    eprintln!(
        "typing crash: {KILLS} kills, {stored_before} characters and {strokes_before} strokes stored, largest loss age {largest_loss:?}"
    );
    assert!(
        stored_before > KILLS * 10,
        "the children did real typing, stored {stored_before} characters"
    );
    assert!(
        strokes_before > KILLS,
        "the children drew real strokes, stored {strokes_before}"
    );
    let (_, snapshot) = start(path).wait().expect("the killed file opens");
    assert_eq!(
        snapshot.open_document.map(|d| d.strokes().len()),
        Some(strokes_before),
        "the open document loads every stored stroke"
    );
}

/// Adds a task named for its number every 5 ms, linked to the open Space,
/// and reports the count after each. Every tenth focuses on the new task,
/// which starts a Pomodoro or points the running one at it, every 250th
/// stops the timer, and every 370th resets it, so sessions open, retarget,
/// close, and go while tasks are added. Every 20th adds a checklist line and
/// promotes it, and every 20th plus 10 checks or unchecks the newest
/// tracked line from the Tasks page. Returns at once without the variable.
#[test]
fn tasks_child() {
    let Some(path) = std::env::var_os(TASKS_CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer, Timestamp::now());
    let space = match library.ui().open_space() {
        Some(space) => space,
        None => library.create_space(Layout::Pages, Timestamp::now()),
    };
    let mut count = library
        .tasks_open()
        .iter()
        .chain(library.tasks_done().iter())
        .filter(|task| task.title().starts_with("task "))
        .count();
    let mut out = std::io::stdout().lock();
    loop {
        let now = Timestamp::now();
        let task = library
            .add_task(&format!("task {count}"), None, now)
            .unwrap();
        library.link_task(task, space);
        count += 1;
        if count % 10 == 0 {
            let _ = library.focus_on_task(task, now);
        }
        if count % 250 == 0 {
            let _ = library.stop_timer(now);
        }
        if count % 370 == 0 {
            let _ = library.reset_timer(now);
        }
        if count % 20 == 0 {
            let edit = |library: &mut Library<_>, make: &dyn Fn(TextRange) -> Edit| {
                let end = library.document(space).unwrap().end().unwrap();
                let range = library.document(space).unwrap().range(end, end).unwrap();
                library
                    .edit(space, Selection::caret(end).into(), make(range), now)
                    .unwrap();
            };
            edit(&mut library, &|range| Edit::Break { range });
            edit(&mut library, &|range| Edit::SetKind {
                range,
                kind: BlockKind::Check { done: false },
            });
            edit(&mut library, &|range| Edit::Insert {
                range,
                text: format!("line {count}"),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            });
            let end = library.document(space).unwrap().end().unwrap();
            library.promote_line(space, end.block, now).unwrap();
        }
        if count % 20 == 10
            && let Some(newest) = library
                .tasks_open()
                .into_iter()
                .chain(library.tasks_done())
                .filter(|task| task.joined_line().is_some())
                .max_by_key(|task| task.created_at())
                .map(|task| (task.id(), task.is_done()))
        {
            library.set_task_done(newest.0, !newest.1, now).unwrap();
        }
        writeln!(out, "added {count}").unwrap();
        out.flush().unwrap();
        thread::sleep(Duration::from_millis(5));
    }
}

/// Counts of rows that break a rule the batches keep: a session without
/// exactly one link, a joined task
/// that doesn't mirror its block, an open session the timer doesn't name
/// or a named one that isn't open, and an open session pointing at another
/// task than the timer's pick.
const BROKEN: &[(&str, &str)] = &[
    (
        "a session's links",
        "SELECT count(*) FROM session s
             WHERE (SELECT count(*) FROM link WHERE link.session = s.id) != 1",
    ),
    (
        "a joined line's mirror",
        "SELECT count(*) FROM task t LEFT JOIN block b ON b.id = t.line_block
             WHERE t.joined = 1 AND (b.id IS NULL OR b.kind != 'check' OR b.text != t.title
                 OR (t.done_at IS NOT NULL) != (b.done = 1))",
    ),
    (
        "the timer's session",
        "SELECT (SELECT count(*) FROM session WHERE ended_at IS NULL)
             != (SELECT count(*) FROM timer t JOIN session s ON s.id = t.session
                 WHERE s.ended_at IS NULL)",
    ),
    (
        "the timer naming a closed session",
        "SELECT count(*) FROM timer t JOIN session s ON s.id = t.session
             WHERE s.ended_at IS NOT NULL",
    ),
    (
        "the open session's task",
        "SELECT count(*) FROM timer t JOIN session s ON s.id = t.session
             WHERE s.task IS NOT t.pick_task",
    ),
];

#[test]
fn killed_task_and_timer_work_keeps_a_prefix_of_tasks_and_every_rule() {
    let _turn = alone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(37);
    let mut stored_before = 0;
    let mut seen = [0usize; 4];
    let mut unlinked_seen = 0;

    for run in 0..KILLS {
        let mut child = Command::new(&exe)
            .args(["tasks_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(TASKS_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .filter_map(|line| {
                    let (_, count) = line.split_once("added ")?;
                    Some((Instant::now(), count.parse::<usize>().ok()?))
                })
                .collect::<Vec<_>>()
        });
        thread::sleep(Duration::from_millis(rng.u64(20..400)));
        let killed_at = Instant::now();
        child.kill().unwrap();
        child.wait().unwrap();
        let reported = reader.join().unwrap();

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        let migrated: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE name = 'timer'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        if !migrated {
            continue;
        }
        let dangling: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(dangling, 0, "run {run}: no row names a missing one");
        for (rule, sql) in BROKEN {
            let broken: i64 = conn.query_row(sql, [], |row| row.get(0)).unwrap();
            assert_eq!(broken, 0, "run {run}: {rule}");
        }
        let mut numbers: Vec<usize> = conn
            .prepare("SELECT title FROM task WHERE line_block IS NULL")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|title| title.unwrap()["task ".len()..].parse().unwrap())
            .collect();
        numbers.sort_unstable();
        // Adding a task and linking it are two verbs, so a kill can land
        // between their batches, at most once a run.
        let unlinked: i64 = conn
            .query_row(
                "SELECT count(*) FROM task t WHERE t.line_block IS NULL
                     AND NOT EXISTS (SELECT 1 FROM link WHERE link.task = t.id)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            unlinked as usize <= run + 1,
            "run {run}: {unlinked} tasks lost their link, more than one a kill"
        );
        unlinked_seen = unlinked as usize;
        let counts: [i64; 4] = [
            "SELECT count(*) FROM session WHERE ending = 'stopped'",
            "SELECT count(*) FROM session WHERE ended_at IS NULL",
            "SELECT count(*) FROM task WHERE line_block IS NOT NULL",
            "SELECT count(*) FROM task WHERE done_at IS NOT NULL",
        ]
        .map(|sql| conn.query_row(sql, [], |row| row.get(0)).unwrap());
        drop(conn);
        for (seen, count) in seen.iter_mut().zip(counts) {
            *seen = (*seen).max(count as usize);
        }

        let stored = numbers.len();
        assert_eq!(
            numbers,
            (0..stored).collect::<Vec<_>>(),
            "run {run}: the stored tasks are the first ones added"
        );
        assert!(
            stored >= stored_before,
            "run {run}: earlier commits are still there"
        );
        let last_reported = reported.last().map_or(stored_before, |(_, n)| *n);
        assert!(
            stored <= last_reported + 1,
            "run {run}: {stored} stored but {last_reported} reported"
        );
        let must_survive = reported
            .iter()
            .filter(|(at, _)| {
                killed_at.duration_since(*at) > AUTOSAVE_WINDOW + Duration::from_millis(50)
            })
            .map(|(_, n)| *n)
            .max()
            .unwrap_or(0);
        assert!(
            stored >= must_survive,
            "run {run}: kept {stored} of the {must_survive} tasks added more than the window before the kill"
        );
        stored_before = stored;
    }
    eprintln!(
        "tasks crash: {KILLS} kills, {stored_before} tasks stored, {unlinked_seen} without their link; at most {} stopped sessions, {} open, {} tracked lines, {} done tasks",
        seen[0], seen[1], seen[2], seen[3]
    );
    assert!(
        stored_before > KILLS * 10,
        "the children did real work, stored {stored_before} tasks"
    );
    assert!(
        seen.iter().all(|n| *n > 0),
        "sessions stopped and stayed open, and lines were tracked and checked: {seen:?}"
    );
    let (writer, snapshot) = start(path).wait().expect("the killed file opens");
    let library = Library::open(snapshot, writer, Timestamp::now());
    assert_eq!(
        library
            .tasks_open()
            .iter()
            .chain(library.tasks_done().iter())
            .filter(|task| task.title().starts_with("task "))
            .count(),
        stored_before,
        "Library opens every stored task"
    );
}

/// A block's box, as stored bytes, and its text.
type BoxedText = (Option<Vec<u8>>, String);

/// Every block's text in document order. Blocks of one box are joined by
/// `'\n'`, as the Enter that split them typed it, and boxes follow each
/// other with nothing between, since a new box starts on a new character.
fn canvas_text(blocks: impl Iterator<Item = BoxedText>) -> String {
    let mut text = String::new();
    let mut last_box = None;
    for (textbox, block) in blocks {
        if last_box.is_some() && last_box == Some(textbox.clone()) {
            text.push('\n');
        }
        text.push_str(&block);
        last_box = Some(textbox);
    }
    text
}

/// Types into the open Canvas Space every 5 ms: every 20th character
/// starts a new box at a click, the rest go to the end of the newest box,
/// and every tenth also gets a stroke on the canvas whose one point holds
/// the stroke's number and the character's. Reports the counts after each.
/// Returns at once without the variable.
#[test]
fn canvas_child() {
    let Some(path) = std::env::var_os(CANVAS_CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer, Timestamp::now());
    let space = match library.ui().open_space() {
        Some(space) => space,
        None => library.create_space(Layout::Canvas, Timestamp::now()),
    };
    let document = library.document(space).unwrap();
    let blocks = document.iter().map(|(b, _)| {
        (
            b.textbox().map(|id| id.to_bytes().to_vec()),
            b.text().to_owned(),
        )
    });
    let mut count = canvas_text(blocks).chars().count();
    let mut strokes = document.strokes().len();
    let mut out = std::io::stdout().lock();
    loop {
        let document = library.document(space).unwrap();
        let c = typed(count);
        let edit = match document.end() {
            Some(end) if count % 20 != 0 => {
                let range = document.range(end, end).unwrap();
                let edit = match c {
                    '\n' => Edit::Break { range },
                    c => Edit::Insert {
                        range,
                        text: c.to_string(),
                        marks: MarkSet::EMPTY,
                        by: InsertBy::Typing,
                    },
                };
                (Selection::caret(end).into(), edit)
            }
            _ => (
                Selected::Nothing,
                Edit::AddBox {
                    origin: [count as f32 * 10.0, -(count as f32)],
                    text: c.to_string(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Typing,
                },
            ),
        };
        library
            .edit(space, edit.0, edit.1, Timestamp::now())
            .unwrap();
        count += 1;
        if count % 10 == 0 {
            let edit = Edit::AddStroke {
                anchor: InkAnchor::Canvas {
                    origin: [count as f32, 0.5],
                },
                width: InkWidth::Fine,
                color: InkColor::Green,
                points: vec![[strokes as f32, (count - 1) as f32]],
            };
            library
                .edit(space, Selected::Nothing, edit, Timestamp::now())
                .unwrap();
            strokes += 1;
        }
        writeln!(out, "typed {count} {strokes}").unwrap();
        out.flush().unwrap();
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn killed_canvas_typing_keeps_a_prefix_of_its_boxes_and_ink() {
    let _turn = side_by_side();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(31);
    let mut stored_before = 0;
    let mut strokes_before = 0;

    for run in 0..KILLS {
        let mut child = Command::new(&exe)
            .args(["canvas_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(CANVAS_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .filter_map(|line| {
                    let (_, counts) = line.split_once("typed ")?;
                    let (count, strokes) = counts.split_once(' ')?;
                    Some((
                        Instant::now(),
                        count.parse::<usize>().ok()?,
                        strokes.parse::<usize>().ok()?,
                    ))
                })
                .collect::<Vec<_>>()
        });
        thread::sleep(Duration::from_millis(rng.u64(20..400)));
        let killed_at = Instant::now();
        child.kill().unwrap();
        child.wait().unwrap();
        let reported = reader.join().unwrap();

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        let migrated: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE name = 'canvas_view'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let (blocks, mut strokes): (Vec<BoxedText>, Vec<usize>) = if migrated {
            let blocks = conn
                .prepare("SELECT textbox, text FROM block ORDER BY ord, id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let strokes = conn
                .prepare("SELECT points FROM stroke WHERE anchor = 'canvas'")
                .unwrap()
                .query_map([], |row| {
                    let points: Vec<u8> = row.get(0)?;
                    Ok(f32::from_le_bytes(points[..4].try_into().unwrap()) as usize)
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            (blocks, strokes)
        } else {
            (vec![], vec![])
        };
        strokes.sort();
        let dangling: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        drop(conn);
        assert_eq!(dangling, 0, "run {run}: no block names a missing box");
        assert!(
            blocks.iter().all(|(textbox, _)| textbox.is_some()),
            "run {run}: every block is in a box"
        );
        let stored = canvas_text(blocks.into_iter());
        let stored_count = stored.chars().count();
        let expected: String = (0..stored_count).map(typed).collect();
        assert_eq!(
            stored, expected,
            "run {run}: the boxes hold a prefix of what was typed"
        );
        assert!(
            stored_count >= stored_before,
            "run {run}: earlier commits are still there"
        );
        let old_enough = |at: &Instant| {
            killed_at.duration_since(*at) > AUTOSAVE_WINDOW + Duration::from_millis(50)
        };
        let must_survive = reported
            .iter()
            .filter(|(at, _, _)| old_enough(at))
            .map(|(_, n, _)| *n)
            .max()
            .unwrap_or(0);
        assert!(
            stored_count >= must_survive,
            "run {run}: kept {stored_count} of the {must_survive} characters typed more than the window before the kill"
        );
        assert_eq!(
            strokes,
            (0..strokes.len()).collect::<Vec<_>>(),
            "run {run}: the stored strokes are the first ones drawn"
        );
        let strokes_must_survive = reported
            .iter()
            .filter(|(at, _, _)| old_enough(at))
            .map(|(_, _, strokes)| *strokes)
            .max()
            .unwrap_or(0);
        assert!(
            strokes.len() >= strokes_must_survive.max(strokes_before),
            "run {run}: kept {} strokes, {strokes_before} before and {strokes_must_survive} drawn more than the window before the kill",
            strokes.len()
        );
        stored_before = stored_count;
        strokes_before = strokes.len();
    }
    eprintln!(
        "canvas crash: {KILLS} kills, {stored_before} characters and {strokes_before} strokes stored"
    );
    assert!(
        stored_before > KILLS * 10,
        "the children did real typing, stored {stored_before} characters"
    );
    let (_, snapshot) = start(path).wait().expect("the killed file opens");
    let document = snapshot.open_document.expect("the canvas is prefetched");
    assert_eq!(
        (
            document.layout(),
            document.strokes().len(),
            document.boxes().len()
        ),
        (Layout::Canvas, strokes_before, stored_before.div_ceil(20)),
        "the canvas loads every stored stroke and one box per 20 characters"
    );
}
