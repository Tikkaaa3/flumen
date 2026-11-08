use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use focus_model::{Edit, InsertBy, Layout, Library, MarkSet, Selection, SpaceId, Timestamp};
use focus_store::{AUTOSAVE_WINDOW, start};
use rusqlite::Connection;

const CHILD_DB: &str = "FOCUS_CRASH_CHILD_DB";
const TYPING_CHILD_DB: &str = "FOCUS_TYPING_CHILD_DB";
const KILLS: usize = 100;

/// The child half. Without the variable it returns at once, so a normal test
/// run passes it.
#[test]
fn crash_child() {
    let Some(path) = std::env::var_os(CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer);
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
/// characters the document has after each. Returns at once without the
/// variable.
#[test]
fn typing_child() {
    let Some(path) = std::env::var_os(TYPING_CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer);
    let space = match library.ui().open_space() {
        Some(space) => space,
        None => library.create_space(Layout::Pages, Timestamp::now()),
    };
    let document = library.document(space).unwrap();
    let mut count = document
        .text_in(document.range(document.start(), document.end()).unwrap())
        .chars()
        .count();
    let mut out = std::io::stdout().lock();
    loop {
        let document = library.document(space).unwrap();
        let end = document.end();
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
        library
            .edit(space, Selection::caret(end), edit, Timestamp::now())
            .unwrap();
        count += 1;
        writeln!(out, "typed {count}").unwrap();
        out.flush().unwrap();
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn killed_typing_keeps_a_prefix_of_what_was_typed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(29);
    let mut stored_before = 0;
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
                    let (_, count) = line.split_once("typed ")?;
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
        drop(conn);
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
        let last_reported = reported.last().map_or(stored_before, |(_, n)| *n);
        assert!(
            stored_count <= last_reported + 1,
            "run {run}: {stored_count} stored but {last_reported} reported"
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
            stored_count >= must_survive,
            "run {run}: kept {stored_count} of the {must_survive} characters typed more than the window before the kill"
        );
        if let Some((at, _)) = reported.iter().find(|(_, n)| *n > stored_count) {
            largest_loss = largest_loss.max(killed_at.duration_since(*at));
        }
        stored_before = stored_count;
    }
    eprintln!(
        "typing crash: {KILLS} kills, {stored_before} characters stored, largest loss age {largest_loss:?}"
    );
    assert!(
        stored_before > KILLS * 10,
        "the children did real typing, stored {stored_before} characters"
    );
}
