#![allow(clippy::unwrap_used)]

#[path = "support/block_on.rs"]
mod block_on;

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use flumen_model::{
    BlockKind, CaptureFrom, Captured, DEFAULT_AI_TAG, Document, Edit, InkAnchor, InkColor,
    InkWidth, InsertBy, Layout, Library, MarkSet, MoveError, PageOp, Selected, Selection, SpaceId,
    TextRange, Timestamp,
};
use flumen_store::{AUTOSAVE_WINDOW, Writer, start};
use rusqlite::Connection;

use block_on::block_on;

const CHILD_DB: &str = "FLUMEN_CRASH_CHILD_DB";
const TYPING_CHILD_DB: &str = "FLUMEN_TYPING_CHILD_DB";
const CANVAS_CHILD_DB: &str = "FLUMEN_CANVAS_CHILD_DB";
const TASKS_CHILD_DB: &str = "FLUMEN_TASKS_CHILD_DB";
const CAPTURE_CHILD_DB: &str = "FLUMEN_CAPTURE_CHILD_DB";
const NOTES_CHILD_DB: &str = "FLUMEN_NOTES_CHILD_DB";
/// How many kills each test runs: 100, or `FLUMEN_CRASH_KILLS` when set, as
/// `scripts/check-crash.ps1 -Kills 1000` sets it.
fn kills() -> usize {
    std::env::var("FLUMEN_CRASH_KILLS")
        .ok()
        .and_then(|n| n.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(100)
}

/// How far a child gets before its kill: one kill in `EARLY` waits for none
/// of its verbs, and the others for the store to commit the child's Nth
/// verb, N drawn from `KILL_AFTER`. A child's own progress, not the
/// parent's clock, so a starved child is killed as late in its work as a
/// fast one, and each test's minimum of work holds: the 75 or so late kills
/// commit about 1,900 verbs. The capture child reports two verbs a capture,
/// so its test draws from twice the range.
const EARLY: u32 = 4;
const KILL_AFTER: RangeInclusive<usize> = 1..=50;
const CAPTURE_KILL_AFTER: RangeInclusive<usize> = 2..=100;
/// The kill then waits up to more than one autosave cycle, so it lands
/// anywhere in it: between a verb and its commit, during a commit, or
/// between a commit and the child's report of it.
const KILL_SPREAD: Duration = Duration::from_millis(150);
/// An early kill waits up to about as long as a child takes to open the
/// file and report its first verbs, so it lands before the first commit.
const EARLY_SPREAD: Duration = Duration::from_millis(50);
/// A child that gets no further than this is broken, not slow.
const NO_PROGRESS: Duration = Duration::from_secs(30);

/// A batch waits from the whole window, if it opened the pending set, to
/// nearly nothing, so the median wait sits near half the window and the
/// 95th percentile near the whole of it. Each bound is about twice that, and
/// a window twice as long fails the median's.
const WINDOW_MEDIAN: Duration = AUTOSAVE_WINDOW;
const WINDOW_P95: Duration = AUTOSAVE_WINDOW.saturating_mul(2);
/// `commit_now` commits a capture in a millisecond or two. Left to the
/// window, captures would wait like any batch, half the window at the median.
const CAPTURE_MEDIAN: Duration = Duration::from_millis(25);
const CAPTURE_P95: Duration = Duration::from_millis(50);

/// How a child tells its parent what the store has committed. Each verb's
/// line ends with the number of batches `persist` had been handed when the
/// verb returned. A thread of the child's own prints `committed <n>` when
/// the writer's committed count rises, and `waited <batch> <µs>` for each
/// verb whose batches it then counts, timed from the verb's return.
struct Report {
    writer: Writer,
    returned: Arc<Mutex<VecDeque<(u64, Instant)>>>,
    last: u64,
}

impl Report {
    fn start(writer: Writer) -> Report {
        let returned: Arc<Mutex<VecDeque<(u64, Instant)>>> = Arc::default();
        let (watched, waiting) = (writer.clone(), returned.clone());
        thread::spawn(move || {
            let mut committed = 0;
            loop {
                thread::sleep(Duration::from_millis(1));
                let now = watched.batches_committed();
                if now > committed {
                    committed = now;
                    say(&format!("committed {now}"));
                }
                // A verb can return after the count it waits for rose.
                loop {
                    let front = waiting.lock().unwrap().front().copied();
                    match front {
                        Some((batch, at)) if batch <= committed => {
                            waiting.lock().unwrap().pop_front();
                            say(&format!("waited {batch} {}", at.elapsed().as_micros()));
                        }
                        _ => break,
                    }
                }
            }
        });
        Report {
            writer,
            returned,
            last: 0,
        }
    }

    fn verb(&mut self, what: &str) {
        let batch = self.writer.batches_sent();
        if batch > self.last {
            self.returned
                .lock()
                .unwrap()
                .push_back((batch, Instant::now()));
            self.last = batch;
        }
        say(&format!("{what} batch {batch}"));
    }
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

/// What a child said before its kill.
struct Heard<T> {
    /// Each verb's report and the batch number it reached.
    verbs: Vec<(u64, T)>,
    /// How many batches the store had committed, as last reported.
    committed: u64,
    /// How long each counted verb's batches waited for their commit.
    waits: Vec<(u64, Duration)>,
}

impl<T> Heard<T> {
    /// Whether the kill cut off verbs the child reported and the store had
    /// not yet said it committed: the case the durability rules are about.
    fn cut_off(&self) -> bool {
        self.verbs.iter().any(|(batch, _)| *batch > self.committed)
    }

    /// Whether the store has said it committed the `n`th reported verb.
    fn reached(&self, n: usize) -> bool {
        n == 0
            || self
                .verbs
                .get(n - 1)
                .is_some_and(|(batch, _)| *batch <= self.committed)
    }

    /// The verbs whose batches the store said it had committed.
    fn committed(&self) -> impl Iterator<Item = &T> {
        self.verbs
            .iter()
            .filter(|(batch, _)| *batch <= self.committed)
            .map(|(_, what)| what)
    }
}

/// Reads the child's reports as they arrive, kills it once it has got as
/// far as one draw from `rng` says, and returns what it said.
fn kill_midway<T: Send + 'static>(
    mut child: Child,
    parse: fn(&str) -> Option<T>,
    after: RangeInclusive<usize>,
    rng: &mut fastrand::Rng,
    run: usize,
) -> Heard<T> {
    let stdout = child.stdout.take().unwrap();
    // What the child has said, whether its output has ended, and a signal
    // for each line.
    let hearing = Arc::new((
        Mutex::new((
            Heard {
                verbs: vec![],
                committed: 0,
                waits: vec![],
            },
            false,
        )),
        Condvar::new(),
    ));
    let shared = hearing.clone();
    let reader = thread::spawn(move || {
        let (state, said) = &*shared;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let heard = &mut state.lock().unwrap().0;
            // The harness prints "test <name> ... " without a line break,
            // so the first report shares its line.
            if let Some((_, n)) = line.split_once("committed ") {
                heard.committed = heard.committed.max(n.parse().unwrap());
            } else if let Some((_, wait)) = line.split_once("waited ") {
                let (batch, micros) = wait.split_once(' ').unwrap();
                heard.waits.push((
                    batch.parse().unwrap(),
                    Duration::from_micros(micros.parse().unwrap()),
                ));
            } else if let Some((what, batch)) = line.rsplit_once(" batch ")
                && let Some(what) = parse(what)
            {
                heard.verbs.push((batch.parse().unwrap(), what));
            }
            said.notify_all();
        }
        state.lock().unwrap().1 = true;
        said.notify_all();
    });

    let verbs = if rng.u32(..EARLY) == 0 {
        0
    } else {
        rng.usize(after)
    };
    let (state, said) = &*hearing;
    let (got_there, heard_so_far, ended) = {
        let (state, _) = said
            .wait_timeout_while(state.lock().unwrap(), NO_PROGRESS, |(heard, ended)| {
                !*ended && !heard.reached(verbs)
            })
            .unwrap();
        (state.0.reached(verbs), state.0.verbs.len(), state.1)
    };
    if got_there {
        let spread = if verbs == 0 {
            EARLY_SPREAD
        } else {
            KILL_SPREAD
        };
        thread::sleep(Duration::from_micros(rng.u64(..=spread.as_micros() as u64)));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    reader.join().unwrap();
    let (heard, _) = Arc::into_inner(hearing).unwrap().0.into_inner().unwrap();
    assert!(
        got_there,
        "run {run}: the child made no progress {}: it was to get {verbs} verbs committed, \
         reported {heard_so_far}, and the store said it committed {} batches",
        if ended {
            "before it exited".to_owned()
        } else {
            format!("in {NO_PROGRESS:?}")
        },
        heard.committed
    );
    heard
}

/// Where one test's kills landed.
#[derive(Default)]
struct Kills {
    cut_off: usize,
    before_first_commit: usize,
}

impl Kills {
    fn add<T>(&mut self, heard: &Heard<T>) {
        self.cut_off += heard.cut_off() as usize;
        self.before_first_commit += (heard.committed == 0) as usize;
    }

    fn report(&self, test: &str) {
        eprintln!(
            "{test} kills: {}, {} with reported verbs not yet committed, {} before the first commit",
            kills(),
            self.cut_off,
            self.before_first_commit
        );
    }
}

/// A kill can't leave text and its search index apart, since the triggers
/// write both in one transaction. FTS5's own check compares each index with
/// its table. A kill before migration 9 committed leaves no index.
fn assert_indexes_in_step(conn: &Connection, run: usize) {
    for index in ["block_fts", "task_fts", "space_fts"] {
        let exists: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE name = ?1",
                [index],
                |row| row.get(0),
            )
            .unwrap();
        if exists {
            conn.execute(
                &format!("INSERT INTO {index} ({index}, rank) VALUES ('integrity-check', 1)"),
                [],
            )
            .unwrap_or_else(|e| panic!("run {run}: {index} is out of step with its table: {e}"));
        }
    }
}

/// Checks the autosave window over every batch one test's children saw
/// committed: the median wait and the 95th percentile within their bounds,
/// and enough waits to mean something. One late commit on a busy PC moves
/// neither.
fn assert_waits(test: &str, mut waits: Vec<Duration>, median: Duration, p95: Duration) {
    assert!(
        waits.len() > kills() * 10,
        "{test}: the children saw {} batches committed",
        waits.len()
    );
    waits.sort();
    let at = |q: f64| waits[((waits.len() - 1) as f64 * q) as usize];
    let (p50, p95_seen, max) = (at(0.5), at(0.95), at(1.0));
    eprintln!(
        "{test} waits for a commit: n={} median={p50:?} p95={p95_seen:?} max={max:?}",
        waits.len()
    );
    assert!(
        p50 <= median && p95_seen <= p95,
        "{test}: the median wait {p50:?} is within {median:?} and the 95th percentile {p95_seen:?} within {p95:?}"
    );
}

/// The child half. Without the variable it returns at once, so a normal test
/// run passes it.
#[test]
fn crash_child() {
    let Some(path) = std::env::var_os(CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let mut report = Report::start(writer);
    loop {
        let id = library.create_space(Layout::Pages, Timestamp::now());
        report.verb(&format!("created {id}"));
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "100 kills take seconds, so scripts/check-crash.ps1 runs it"]
fn killed_writers_keep_a_gap_free_prefix() {
    let runs = kills();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(23);
    let mut kills = Kills::default();
    let mut stored_before: HashSet<String> = HashSet::new();
    let mut created_total = 0;
    let mut waits = vec![];

    for run in 0..runs {
        let child = Command::new(&exe)
            .args(["crash_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let heard = kill_midway(
            child,
            |line| Some(line.split_once("created ")?.1.to_owned()),
            KILL_AFTER,
            &mut rng,
            run,
        );
        kills.add(&heard);
        let reported = &heard.verbs;

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        assert_indexes_in_step(&conn, run);
        // A kill can land before the child's first migration commits.
        let migrated: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE name = 'space'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        // The file holds the Inbox before the child creates anything, so it
        // is no Space the child added.
        let stored: HashSet<String> = if migrated {
            conn.prepare("SELECT id FROM space")
                .unwrap()
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .unwrap()
                .map(|bytes| SpaceId::from_bytes(&bytes.unwrap()).unwrap())
                .filter(|id| *id != SpaceId::INBOX)
                .map(|id| id.to_string())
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
        let must_survive = heard.committed().count();
        assert!(
            added.len() >= must_survive,
            "run {run}: kept {} of the {must_survive} Spaces the store said it had committed",
            added.len()
        );

        created_total += added.len();
        stored_before = stored;
        waits.extend(heard.waits.iter().map(|(_, wait)| *wait));
    }
    kills.report("spaces");
    assert!(
        created_total > runs * 10,
        "the children did real work, stored {created_total} Spaces"
    );
    assert_waits("spaces", waits, WINDOW_MEDIAN, WINDOW_P95);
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
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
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
    let mut report = Report::start(writer);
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
        report.verb(&format!("typed {count} {strokes}"));
        thread::sleep(Duration::from_millis(5));
    }
}

/// The counts a typing child reports.
fn typed_counts(line: &str) -> Option<(usize, usize)> {
    let (_, counts) = line.split_once("typed ")?;
    let (count, strokes) = counts.split_once(' ')?;
    Some((count.parse().ok()?, strokes.parse().ok()?))
}

#[test]
#[ignore = "100 kills take seconds, so scripts/check-crash.ps1 runs it"]
fn killed_typing_keeps_a_prefix_of_what_was_typed() {
    let runs = kills();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(29);
    let mut kills = Kills::default();
    let mut stored_before = 0;
    let mut strokes_before = 0;
    let mut waits = vec![];

    for run in 0..runs {
        let child = Command::new(&exe)
            .args(["typing_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(TYPING_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let heard = kill_midway(child, typed_counts, KILL_AFTER, &mut rng, run);
        kills.add(&heard);

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        assert_indexes_in_step(&conn, run);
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
        let last_reported = heard.verbs.last().map_or(stored_before, |(_, (n, _))| *n);
        assert!(
            stored_count <= last_reported + 1,
            "run {run}: {stored_count} stored but {last_reported} reported"
        );
        let must_survive = heard.committed().map(|(n, _)| *n).max().unwrap_or(0);
        assert!(
            stored_count >= must_survive,
            "run {run}: kept {stored_count} of the {must_survive} characters the store said it had committed"
        );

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
        let strokes_must_survive = heard.committed().map(|(_, k)| *k).max().unwrap_or(0);
        assert!(
            strokes.len() >= strokes_must_survive,
            "run {run}: kept {} of the {strokes_must_survive} strokes the store said it had committed",
            strokes.len()
        );
        stored_before = stored_count;
        strokes_before = strokes.len();
        waits.extend(heard.waits.iter().map(|(_, wait)| *wait));
    }
    eprintln!(
        "typing crash: {runs} kills, {stored_before} characters and {strokes_before} strokes stored"
    );
    kills.report("typing");
    assert_waits("typing", waits, WINDOW_MEDIAN, WINDOW_P95);
    assert!(
        stored_before > runs * 10,
        "the children did real typing, stored {stored_before} characters"
    );
    assert!(
        strokes_before > runs,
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
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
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
    let mut report = Report::start(writer);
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
        report.verb(&format!("added {count}"));
        thread::sleep(Duration::from_millis(5));
    }
}

/// Counts of rows that break a rule the batches keep: a session without
/// exactly one link, a joined task
/// that doesn't mirror its block, an open session the timer doesn't name
/// or a named one that isn't open, an open session pointing at another
/// task than the timer's pick, an Inbox row that is missing, trashed, or a
/// canvas, and a block of a Space that doesn't exist.
const BROKEN: &[(&str, &str)] = &[
    (
        "the Inbox's row",
        "SELECT count(*) != 1 FROM space
             WHERE id = X'494e424f580070008000000000000001' AND layout = 'pages'
                 AND trashed_at IS NULL",
    ),
    (
        "a block's Space",
        "SELECT count(*) FROM block b LEFT JOIN space s ON s.id = b.space WHERE s.id IS NULL",
    ),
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
#[ignore = "100 kills take seconds, so scripts/check-crash.ps1 runs it"]
fn killed_task_and_timer_work_keeps_a_prefix_of_tasks_and_every_rule() {
    let runs = kills();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(37);
    let mut kills = Kills::default();
    let mut stored_before = 0;
    let mut seen = [0usize; 4];
    let mut unlinked_seen = 0;
    let mut waits = vec![];

    for run in 0..runs {
        let child = Command::new(&exe)
            .args(["tasks_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(TASKS_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let heard: Heard<usize> = kill_midway(
            child,
            |line| line.split_once("added ")?.1.parse().ok(),
            KILL_AFTER,
            &mut rng,
            run,
        );
        kills.add(&heard);
        waits.extend(heard.waits.iter().map(|(_, wait)| *wait));

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        assert_indexes_in_step(&conn, run);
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
        let last_reported = heard.verbs.last().map_or(stored_before, |(_, n)| *n);
        assert!(
            stored <= last_reported + 1,
            "run {run}: {stored} stored but {last_reported} reported"
        );
        let must_survive = heard.committed().copied().max().unwrap_or(0);
        assert!(
            stored >= must_survive,
            "run {run}: kept {stored} of the {must_survive} tasks the store said it had committed"
        );
        stored_before = stored;
    }
    eprintln!(
        "tasks crash: {runs} kills, {stored_before} tasks stored, {unlinked_seen} without their link; at most {} stopped sessions, {} open, {} tracked lines, {} done tasks",
        seen[0], seen[1], seen[2], seen[3]
    );
    assert!(
        stored_before > runs * 10,
        "the children did real work, stored {stored_before} tasks"
    );
    kills.report("tasks");
    assert_waits("tasks", waits, WINDOW_MEDIAN, WINDOW_P95);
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
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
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
    let mut report = Report::start(writer);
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
                    kind: flumen_model::BlockKind::Paragraph,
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
        report.verb(&format!("typed {count} {strokes}"));
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "100 kills take seconds, so scripts/check-crash.ps1 runs it"]
fn killed_canvas_typing_keeps_a_prefix_of_its_boxes_and_ink() {
    let runs = kills();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(31);
    let mut kills = Kills::default();
    let mut stored_before = 0;
    let mut strokes_before = 0;
    let mut waits = vec![];

    for run in 0..runs {
        let child = Command::new(&exe)
            .args(["canvas_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(CANVAS_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let heard = kill_midway(child, typed_counts, KILL_AFTER, &mut rng, run);
        kills.add(&heard);

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        assert_indexes_in_step(&conn, run);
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
        let must_survive = heard.committed().map(|(n, _)| *n).max().unwrap_or(0);
        assert!(
            stored_count >= must_survive,
            "run {run}: kept {stored_count} of the {must_survive} characters the store said it had committed"
        );
        assert_eq!(
            strokes,
            (0..strokes.len()).collect::<Vec<_>>(),
            "run {run}: the stored strokes are the first ones drawn"
        );
        let strokes_must_survive = heard.committed().map(|(_, k)| *k).max().unwrap_or(0);
        assert!(
            strokes.len() >= strokes_must_survive.max(strokes_before),
            "run {run}: kept {} strokes, {strokes_before} before and {strokes_must_survive} the store said it had committed",
            strokes.len()
        );
        stored_before = stored_count;
        strokes_before = strokes.len();
        waits.extend(heard.waits.iter().map(|(_, wait)| *wait));
    }
    eprintln!(
        "canvas crash: {runs} kills, {stored_before} characters and {strokes_before} strokes stored"
    );
    assert!(
        stored_before > runs * 10,
        "the children did real typing, stored {stored_before} characters"
    );
    kills.report("canvas");
    assert_waits("canvas", waits, WINDOW_MEDIAN, WINDOW_P95);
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

/// What the capture child does with capture `n` once it is in the Inbox.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fate {
    Keep,
    ToPages,
    ToCanvas,
    Delete,
}

fn fate(n: usize) -> Fate {
    match n % 4 {
        0 => Fate::Keep,
        1 => Fate::ToPages,
        2 => Fate::ToCanvas,
        _ => Fate::Delete,
    }
}

/// The number of the capture a block reading `cap <n> <a|b|c>` belongs to,
/// and which of its three lines it is.
fn capture_line(text: &str) -> Option<(usize, usize)> {
    let (n, letter) = text.strip_prefix("cap ")?.split_once(' ')?;
    let line = ["a", "b", "c"].iter().position(|l| *l == letter)?;
    Some((n.parse().ok()?, line))
}

/// When capture `n` is made, as its blocks say wherever they end up. It is
/// decades before the moves and deletes, which happen now, so a verb that
/// stamped a capture again would show.
fn capture_time(n: usize) -> Timestamp {
    Timestamp::from_millis(1_000_000 + n as i64 * 1_000)
}

/// Captures three lines every 5 ms and then keeps the capture, moves it to
/// a Pages Space, moves it to a Canvas Space, or deletes it, by its number.
/// It reports after the capture and again after what it did with it. A new
/// child first does again what a kill may have cut off for the newest
/// capture, so every capture but the newest has met its fate. Returns at
/// once without the variable.
#[test]
fn capture_child() {
    let Some(path) = std::env::var_os(CAPTURE_CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let target = |library: &mut Library<Writer>, layout: Layout| {
        let found = library
            .active()
            .find(|space| space.layout() == layout)
            .map(|space| space.id());
        found.unwrap_or_else(|| library.create_space(layout, Timestamp::now()))
    };
    let pages = target(&mut library, Layout::Pages);
    let canvas = target(&mut library, Layout::Canvas);

    let settle = |library: &mut Library<Writer>, n: usize| {
        let first = library
            .document(SpaceId::INBOX)
            .unwrap()
            .iter()
            .find(|(block, _)| capture_line(block.text()) == Some((n, 0)))
            .map(|(block, _)| block.id());
        let Some(block) = first else {
            return;
        };
        let to = match fate(n) {
            Fate::Keep => return,
            Fate::Delete => {
                assert!(library.delete_capture(block, Timestamp::now()));
                return;
            }
            Fate::ToPages => (pages, Layout::Pages),
            Fate::ToCanvas => (canvas, Layout::Canvas),
        };
        if library.move_capture(block, to.0, Timestamp::now())
            == Err(MoveError::NeedsDocument(to.0))
        {
            let document = block_on(writer.load_document(to.0, to.1)).unwrap();
            library.attach_document(document, Timestamp::now());
            library.move_capture(block, to.0, Timestamp::now()).unwrap();
        }
    };

    // The targets load here only to find the newest capture's number. A
    // move into one that isn't open still goes through `NeedsDocument`.
    let numbers = |document: &Document| {
        document
            .iter()
            .filter_map(|(block, _)| capture_line(block.text()))
            .map(|(n, _)| n)
            .max()
    };
    let mut newest = numbers(library.document(SpaceId::INBOX).unwrap());
    for (space, layout) in [(pages, Layout::Pages), (canvas, Layout::Canvas)] {
        let stored = match library.document(space) {
            Some(document) => numbers(document),
            None => numbers(&block_on(writer.load_document(space, layout)).unwrap()),
        };
        newest = newest.max(stored);
    }
    if let Some(newest) = newest {
        settle(&mut library, newest);
    }
    let mut n = newest.map_or(0, |newest| newest + 1);
    let mut report = Report::start(writer.clone());
    loop {
        let text = format!("cap {n} a\ncap {n} b\ncap {n} c");
        assert_eq!(
            library.capture(&text, CaptureFrom::Draft, capture_time(n)),
            Captured::Saved
        );
        report.verb(&format!("captured {n}"));
        settle(&mut library, n);
        report.verb(&format!("settled {n}"));
        n += 1;
        thread::sleep(Duration::from_millis(5));
    }
}

/// Where a whole capture is stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Inbox,
    Pages,
    Canvas,
}

/// Every stored capture's number and place, after checking that each one
/// is whole: its three lines, in order, next to each other in one Space and
/// one text box, each with the time the capture was made, in the Inbox and
/// after a move alike. A capture in two places is in the
/// map's value twice.
fn stored_captures(conn: &Connection, run: usize) -> BTreeMap<usize, Vec<Place>> {
    type Row = (Vec<u8>, String, Option<Vec<u8>>, String, Option<i64>);
    let rows: Vec<Row> = conn
        .prepare(
            "SELECT b.space, s.layout, b.textbox, b.text, b.created_at
             FROM block b JOIN space s ON s.id = b.space
             WHERE b.text != '' ORDER BY b.space, b.ord, b.id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows.len() % 3,
        0,
        "run {run}: every capture has three lines"
    );
    let mut captures: BTreeMap<usize, Vec<Place>> = BTreeMap::new();
    for lines in rows.chunks(3) {
        let (space, layout, textbox, text, _) = &lines[0];
        let (n, _) = capture_line(text)
            .unwrap_or_else(|| panic!("run {run}: {text:?} is no line of a capture"));
        for (k, line) in lines.iter().enumerate() {
            assert_eq!(
                (&line.0, &line.2, capture_line(&line.3), line.4),
                (
                    space,
                    textbox,
                    Some((n, k)),
                    Some(capture_time(n).as_millis())
                ),
                "run {run}: line {k} of capture {n} is with the others, in order, with the time the capture was made"
            );
        }
        let place = match (
            space.as_slice() == SpaceId::INBOX.to_bytes(),
            layout.as_str(),
        ) {
            (true, _) => Place::Inbox,
            (false, "pages") => Place::Pages,
            _ => Place::Canvas,
        };
        assert_eq!(
            textbox.is_some(),
            place == Place::Canvas,
            "run {run}: only a canvas keeps capture {n} in a box"
        );
        captures.entry(n).or_default().push(place);
    }
    captures
}

#[test]
#[ignore = "100 kills take seconds, so scripts/check-crash.ps1 runs it"]
fn killed_captures_stay_whole_and_a_moved_one_is_in_exactly_one_place() {
    let runs = kills();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(41);
    let mut kills = Kills::default();
    let mut newest_before = None;
    let mut capture_waits = vec![];
    let mut seen = [0usize; 3];

    for run in 0..runs {
        let child = Command::new(&exe)
            .args([
                "capture_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CAPTURE_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let heard = kill_midway(
            child,
            |line| {
                let settled = line.contains("settled ");
                let (_, n) = line
                    .split_once("captured ")
                    .or(line.split_once("settled "))?;
                Some((settled, n.parse::<usize>().ok()?))
            },
            CAPTURE_KILL_AFTER,
            &mut rng,
            run,
        );
        kills.add(&heard);
        let captures_by_batch: HashSet<u64> = heard
            .verbs
            .iter()
            .filter(|(_, (settled, _))| !settled)
            .map(|(batch, _)| *batch)
            .collect();
        capture_waits.extend(
            heard
                .waits
                .iter()
                .filter(|(batch, _)| captures_by_batch.contains(batch))
                .map(|(_, wait)| *wait),
        );

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        assert_indexes_in_step(&conn, run);
        let version: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        if version < 6 {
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
        let captures = stored_captures(&conn, run);
        // A moved capture's box arrives with it, 48 right of the one before.
        let boxes: Vec<(f64, f64)> = conn
            .prepare("SELECT x, y FROM textbox ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        drop(conn);

        let newest = captures.keys().next_back().copied();
        for (n, places) in &captures {
            let settled = match fate(*n) {
                Fate::Keep => Some(Place::Inbox),
                Fate::ToPages => Some(Place::Pages),
                Fate::ToCanvas => Some(Place::Canvas),
                Fate::Delete => None,
            };
            if Some(*n) == newest {
                assert!(
                    *places == [Place::Inbox] || places.first().copied() == settled,
                    "run {run}: the newest capture {n} is in the Inbox or where it goes: {places:?}"
                );
                assert_eq!(places.len(), 1, "run {run}: capture {n} is in one place");
            } else {
                assert_eq!(
                    Some(places.as_slice()),
                    settled.as_ref().map(std::slice::from_ref),
                    "run {run}: capture {n} is only where it went, and gone if it was deleted"
                );
            }
        }
        if let Some(newest) = newest {
            let missing: Vec<usize> = (0..newest)
                .filter(|n| fate(*n) != Fate::Delete && !captures.contains_key(n))
                .collect();
            assert_eq!(
                missing,
                Vec::<usize>::new(),
                "run {run}: no kept or moved capture is in neither place"
            );
        }
        // Only a deleted capture leaves, and the one before it was moved.
        assert!(
            newest.map_or(0, |n| n + 1) >= newest_before.unwrap_or(0),
            "run {run}: earlier commits are still there, {newest_before:?} before and {newest:?} now"
        );
        let on_canvas = captures
            .values()
            .filter(|places| **places == [Place::Canvas])
            .count();
        assert_eq!(
            boxes,
            (0..on_canvas)
                .map(|k| (k as f64 * 368.0, 0.0))
                .collect::<Vec<_>>(),
            "run {run}: each capture on the canvas has its own box, in a row"
        );

        for (settled, n) in heard.committed() {
            let place = captures.get(n).map(Vec::as_slice);
            if *settled {
                let expected = match fate(*n) {
                    Fate::Keep => Some(Place::Inbox),
                    Fate::ToPages => Some(Place::Pages),
                    Fate::ToCanvas => Some(Place::Canvas),
                    Fate::Delete => None,
                };
                assert_eq!(
                    place,
                    expected.as_ref().map(std::slice::from_ref),
                    "run {run}: capture {n} met its fate, which the store said it had committed"
                );
            } else if fate(*n) != Fate::Delete {
                assert!(
                    place.is_some(),
                    "run {run}: capture {n}, which the store said it had committed, is stored"
                );
            }
        }
        for places in captures.values() {
            seen[places[0] as usize] += 1;
        }
        newest_before = newest;
    }
    kills.report("captures");
    let newest = newest_before.expect("the children captured");
    eprintln!(
        "capture crash: {runs} kills, newest capture {newest}; over all runs {} seen in the Inbox, {} in the Pages Space, {} on the canvas",
        seen[0], seen[1], seen[2]
    );
    assert!(
        newest > runs * 5,
        "the children did real work, reached capture {newest}"
    );
    assert_waits("captures", capture_waits, CAPTURE_MEDIAN, CAPTURE_P95);

    let (writer, snapshot) = start(path).wait().expect("the killed file opens");
    let layouts: Vec<(SpaceId, Layout)> = snapshot
        .spaces
        .iter()
        .filter(|space| !space.is_inbox())
        .map(|space| (space.id(), space.layout()))
        .collect();
    let library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let kept = (0..=newest).filter(|n| fate(*n) == Fate::Keep).count();
    let in_inbox = library.document(SpaceId::INBOX).unwrap().captures();
    assert!(
        in_inbox == kept || in_inbox == kept + 1,
        "the Inbox loads its {kept} kept captures, and at most the newest beside them, as {in_inbox}"
    );
    for (space, layout) in layouts {
        let document = match library.document(space) {
            Some(document) => document.clone(),
            None => block_on(writer.load_document(space, layout)).unwrap(),
        };
        let moved = (0..=newest)
            .filter(|n| match layout {
                Layout::Pages => fate(*n) == Fate::ToPages,
                Layout::Canvas => fate(*n) == Fate::ToCanvas,
                Layout::Pdf => false,
            })
            .count();
        let loaded = document.captures();
        assert!(
            loaded == moved || loaded + 1 == moved,
            "the {layout:?} target loads the {moved} captures moved to it, less the newest at most, as {loaded}"
        );
    }
}

/// What step `j` of the notes child adds to its note, as `note_shapes`
/// reads it back: a paragraph typed by hand, a table an AI app appends, or
/// a callout one appends.
fn note_step(j: usize) -> String {
    match j % 3 {
        0 => format!("p:step {j}"),
        1 => format!("table:step\t{j}\nx\ty"),
        _ => format!("callout:step {j}\nbody {j}"),
    }
}

/// The Markdown an AI app sends for step `j`, which is never a typed one.
fn note_markdown(j: usize) -> String {
    match j % 3 {
        1 => format!("| step | {j} |\n| --- | --- |\n| x | y |"),
        _ => format!("> [!tip] step {j}\n> body {j}"),
    }
}

/// A note's blocks as `note_step` writes them, without the empty paragraph
/// a page keeps last and the one a kill between a typed step's Enter and
/// its text leaves.
fn note_shapes(document: &Document) -> Vec<String> {
    let mut shapes: Vec<String> = document
        .iter()
        .map(|(block, _)| match block.kind() {
            BlockKind::Paragraph => format!("p:{}", block.text()),
            BlockKind::Table(_) => format!("table:{}", block.text()),
            BlockKind::Callout(_) => format!("callout:{}", block.text()),
            other => format!("{other:?}:{}", block.text()),
        })
        .collect();
    while shapes.last().is_some_and(|shape| shape == "p:") {
        shapes.pop();
    }
    // A kill between the two presses of Enter that leave a callout leaves
    // its empty last line.
    if let Some(last) = shapes.last_mut()
        && last.starts_with("callout:")
        && last.ends_with('\n')
    {
        last.pop();
    }
    shapes
}

/// Works on one note page every 5 ms, step by step: types a paragraph by
/// hand, and every second one gets a stroke on its first letter whose
/// point holds the step's number; or an AI app appends a table or a
/// callout, which keeps a version of the note first, as every AI change
/// does. It reports the steps the note holds after each. Each child makes
/// a new note and opens it first. Returns at once without the variable.
#[test]
fn notes_child() {
    let Some(path) = std::env::var_os(NOTES_CHILD_DB) else {
        return;
    };
    let (writer, snapshot) = start(PathBuf::from(path)).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    // Each child starts a note of its own, so a run costs the same however
    // many came before it.
    let (space, _) = library
        .create_ai_page(
            Some("Kill notes"),
            vec![],
            DEFAULT_AI_TAG,
            &[],
            Timestamp::now(),
        )
        .unwrap();
    library.open_space(space, Timestamp::now());
    if library.document(space).is_none() {
        let document = block_on(writer.load_document(space, Layout::Pages)).unwrap();
        library.attach_document(document, Timestamp::now());
    }
    let mut report = Report::start(writer);
    loop {
        let document = library.document(space).unwrap();
        let j = note_shapes(document).len();
        if j.is_multiple_of(3) {
            let end = document.end().unwrap();
            // Enter leaves a callout or a table from an empty last line, as
            // in the editor, so after one it takes two, or one when a kill
            // came between them.
            let enters = match document.block(end.block) {
                Some(b) if b.kind() == BlockKind::Paragraph && b.text().is_empty() => 0,
                Some(b) if b.kind().is_multiline() && !b.text().ends_with('\n') => 2,
                _ => 1,
            };
            for _ in 0..enters {
                let document = library.document(space).unwrap();
                let end = document.end().unwrap();
                let range = document.range(end, end).unwrap();
                library
                    .edit(
                        space,
                        Selection::caret(end).into(),
                        Edit::Break { range },
                        Timestamp::now(),
                    )
                    .unwrap();
            }
            let document = library.document(space).unwrap();
            let end = document.end().unwrap();
            let range = document.range(end, end).unwrap();
            let edit = Edit::Insert {
                range,
                text: format!("step {j}"),
                marks: MarkSet::EMPTY,
                by: InsertBy::Typing,
            };
            library
                .edit(space, Selection::caret(end).into(), edit, Timestamp::now())
                .unwrap();
            if j.is_multiple_of(2) {
                let edit = Edit::AddStroke {
                    anchor: InkAnchor::Text {
                        block: end.block,
                        at: 0,
                    },
                    width: InkWidth::Fine,
                    color: InkColor::Green,
                    points: vec![[j as f32, 0.0]],
                };
                library
                    .edit(space, Selection::caret(end).into(), edit, Timestamp::now())
                    .unwrap();
            }
        } else {
            library
                .apply_ai_page_ops(
                    space,
                    DEFAULT_AI_TAG,
                    None,
                    vec![PageOp::AppendMarkdown {
                        markdown: note_markdown(j),
                    }],
                    Timestamp::now(),
                )
                .unwrap();
        }
        let held = note_shapes(library.document(space).unwrap()).len();
        report.verb(&format!("noted {held}"));
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "100 kills take seconds, so scripts/check-crash.ps1 runs it"]
fn killed_note_work_keeps_a_prefix_of_its_text_tables_callouts_ink_and_history() {
    let runs = kills();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(32);
    let mut kills = Kills::default();
    // Each note the children made, with the steps it held when last read.
    let mut notes: BTreeMap<SpaceId, usize> = BTreeMap::new();
    let mut versions_read = 0;
    // How many versions each note had when last read: never fewer later.
    let mut version_counts: BTreeMap<SpaceId, usize> = BTreeMap::new();
    let mut waits = vec![];
    let expected: Vec<String> = (0..10_000).map(note_step).collect();
    let check = |document: &Document, run: usize| -> usize {
        let shapes = note_shapes(document);
        let held = shapes.len();
        assert_eq!(
            shapes[..],
            expected[..held],
            "run {run}: the note holds a prefix of its steps"
        );
        // Each stroke is on the first letter of the typed step it names.
        for stroke in document.strokes() {
            let InkAnchor::Text { block, at } = stroke.anchor() else {
                panic!("run {run}: a page stroke is on text");
            };
            let j = stroke.points()[0][0] as usize;
            assert_eq!(
                (document.block(block).map(|b| b.text().to_owned()), at),
                (Some(format!("step {j}")), 0),
                "run {run}: stroke {j} is still on its step"
            );
        }
        // Every inked step keeps its stroke, save perhaps the newest one,
        // whose stroke may not have been committed when the child died.
        let want: Vec<usize> = (0..held).filter(|j| j.is_multiple_of(6)).collect();
        let mut got: Vec<usize> = document
            .strokes()
            .map(|stroke| stroke.points()[0][0] as usize)
            .collect();
        got.sort_unstable();
        assert!(
            got == want || (got.len() + 1 == want.len() && got[..] == want[..got.len()]),
            "run {run}: strokes on steps {got:?} for inked steps {want:?}"
        );
        held
    };

    for run in 0..runs {
        let child = Command::new(&exe)
            .args(["notes_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(NOTES_CHILD_DB, &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let heard = kill_midway(
            child,
            |line| line.split_once("noted ")?.1.parse::<usize>().ok(),
            KILL_AFTER,
            &mut rng,
            run,
        );
        kills.add(&heard);

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "run {run}: the file is intact");
        assert_indexes_in_step(&conn, run);
        let dangling: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(dangling, 0, "run {run}: nothing names a missing row");
        drop(conn);

        // The store reads back the note open last, and every version of it.
        let (writer, snapshot) = start(path.clone())
            .wait()
            .unwrap_or_else(|e| panic!("run {run}: the killed file opens: {e:?}"));
        let must_survive = heard.committed().copied().max().unwrap_or(0);
        let last_reported = heard.verbs.last().map_or(0, |(_, n)| *n);
        let Some(document) = snapshot.open_document else {
            assert_eq!(must_survive, 0, "run {run}: a note with steps is open");
            continue;
        };
        let space = document.space();
        let held = check(&document, run);
        match notes.get(&space) {
            // The kill came before this child opened its own note, so the
            // one open is an earlier child's, as that child left it.
            Some(before) => {
                assert_eq!(held, *before, "run {run}: an earlier note is unchanged");
                assert_eq!(must_survive, 0, "run {run}: its own note was never open");
            }
            None => {
                assert!(
                    held >= must_survive,
                    "run {run}: kept {held} of the {must_survive} steps the store said it had committed"
                );
                assert!(
                    held <= last_reported + 1,
                    "run {run}: {held} stored but {last_reported} reported"
                );
            }
        }
        notes.insert(space, held);
        let versions = block_on(writer.versions(space)).unwrap();
        for version in &versions {
            let old = block_on(writer.read_version(space, version.id, Layout::Pages))
                .unwrap_or_else(|e| panic!("run {run}: a version reads back: {e}"));
            let old_shapes = note_shapes(&old);
            assert!(
                old_shapes.len() <= held && old_shapes[..] == expected[..old_shapes.len()],
                "run {run}: a version holds the note as it was: {old_shapes:?}"
            );
        }
        let before = version_counts.insert(space, versions.len()).unwrap_or(0);
        assert!(
            versions.len() >= before,
            "run {run}: the note had {before} versions and now has {}",
            versions.len()
        );
        versions_read += versions.len();
        drop(writer);
        waits.extend(heard.waits.iter().map(|(_, wait)| *wait));
    }

    // Every note still holds what it held when its child was killed.
    let (writer, snapshot) = start(path).wait().expect("the killed file opens");
    for (id, before) in &notes {
        assert!(
            snapshot
                .spaces
                .iter()
                .any(|s| s.id() == *id && s.is_active()),
            "every note the children made is still there"
        );
        let document = block_on(writer.load_document(*id, Layout::Pages)).unwrap();
        let held = check(&document, runs);
        assert_eq!(held, *before, "every note keeps its steps");
    }
    let steps: usize = notes.values().sum();
    eprintln!(
        "notes crash: {runs} kills, {} notes, {steps} steps stored, {versions_read} versions read back",
        notes.len()
    );
    kills.report("notes");
    assert!(
        steps > runs * 5,
        "the children did real work, stored {steps} steps"
    );
    assert!(
        versions_read > runs / 2,
        "the AI edits kept versions, {versions_read} read back"
    );
    // AI changes commit at once, so the autosave window's bounds don't
    // apply; there must still be commits to have checked.
    assert!(waits.len() > runs * 5, "{} commits seen", waits.len());
}
