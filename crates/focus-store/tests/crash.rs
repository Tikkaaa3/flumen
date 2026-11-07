use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use focus_model::{Layout, Library, SpaceId, Timestamp};
use focus_store::{AUTOSAVE_WINDOW, start};
use rusqlite::Connection;

const CHILD_DB: &str = "FOCUS_CRASH_CHILD_DB";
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
