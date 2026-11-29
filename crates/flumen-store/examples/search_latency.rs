//! Times `Writer::search` from the call to its reply on a data folder.
//!
//! cargo run --release -p flumen-store --example seed -- <data-dir> --library 1000
//! cargo run --release -p flumen-store --example search_latency -- <data-dir> [--runs <n>]
//!
//! Each round runs every query of every class once, in turn, so a class
//! can't own a warm or a cold stretch of the run. It prints p50, p95, and
//! max per class for a limit of 20 hits, the p50 for a limit of 1, and how
//! many indexed rows each class's queries match on average, with the p50 of
//! FTS5 finding those rows alone (a count, with no ranking, join, or
//! snippet). For a class with `#tags`, the rows column is instead how many
//! active Spaces carry the query's tags, which is what its words are
//! searched among, and the count is `-`. Tags alone list every carrier, so
//! no limit cuts the "1 tag" and "2 tags" lists. Nothing is written before
//! or between searches, so no search waits behind a commit.

#[path = "../tests/support/block_on.rs"]
mod block_on;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use block_on::block_on;

const CLASSES: &[(&str, &[&str])] = &[
    (
        "1 char",
        &["a", "s", "t", "m", "p", "c", "r", "f", "b", "k"],
    ),
    (
        "2 chars",
        &["pl", "me", "dr", "ga", "re", "ka", "lo", "mi", "bu", "in"],
    ),
    (
        "3 chars",
        &[
            "pla", "mee", "dra", "gar", "rev", "kal", "lom", "mis", "bud", "inv",
        ],
    ),
    (
        "5+ chars",
        &[
            "meeting",
            "draft",
            "garden",
            "review",
            "budget",
            "invoice",
            "groceries",
            "project",
            "research",
            "zurich",
        ],
    ),
    (
        "2+ words",
        &[
            "plan week",
            "garden notes",
            "project review",
            "the meeting",
            "cafe notes",
            "draft report",
            "ka lo",
            "budget q",
            "next steps",
            "follow up the",
        ],
    ),
    ("no match", &["zzqx", "qqq", "xylo"]),
    (
        "1 tag",
        &[
            "#work",
            "#home",
            "#reading",
            "#études",
            "#ideas",
            "#travel",
            "#\"side project\"",
            "#q3",
            "#CAFÉ",
            "#money",
        ],
    ),
    (
        "tag + word",
        &[
            "#work budget",
            "#home garden",
            "#reading notes",
            "#travel plan",
            "#ideas meeting",
            "#money invoice",
            "#research project",
            "#client review",
            "#garden notes",
            "#q3 draft",
        ],
    ),
    (
        "2 tags",
        &[
            "#work #home",
            "#reading #ideas",
            "#travel #money",
            "#études #café",
            "#client #urgent",
            "#q3 #q4",
            "#garden #family",
            "#music #writing",
            "#health #fitness",
            "#archive #someday",
        ],
    ),
];

const LIMIT: usize = 20;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(dir) = args.next() else {
        eprintln!("usage: search_latency <data-dir> [--runs <n>]");
        std::process::exit(2);
    };
    let runs: usize = match (args.next().as_deref(), args.next()) {
        (None, _) => 50,
        (Some("--runs"), Some(n)) => n.parse().expect("a number of runs"),
        _ => {
            eprintln!("usage: search_latency <data-dir> [--runs <n>]");
            std::process::exit(2);
        }
    };
    let path = PathBuf::from(dir).join("flumen.db");
    let (writer, snapshot) = flumen_store::start(path.clone())
        .wait()
        .expect("open the data folder");
    let spaces = snapshot.spaces.iter().filter(|s| s.is_active()).count();
    let tasks = snapshot.tasks.iter().filter(|t| t.is_live()).count();
    let carried: Vec<Option<usize>> = CLASSES
        .iter()
        .map(|(_, queries)| {
            let counts: Vec<usize> = queries
                .iter()
                .filter_map(|q| carriers(&snapshot, q))
                .collect();
            (!counts.is_empty()).then(|| counts.iter().sum::<usize>() / counts.len())
        })
        .collect();
    drop(snapshot);

    let mut took: Vec<Vec<Duration>> = vec![vec![]; CLASSES.len()];
    let mut one_hit: Vec<Vec<Duration>> = vec![vec![]; CLASSES.len()];
    let mut hits: Vec<usize> = vec![0; CLASSES.len()];
    for _ in 0..runs {
        for (class, (_, queries)) in CLASSES.iter().enumerate() {
            for query in *queries {
                let began = Instant::now();
                let found = block_on(writer.search(query, LIMIT)).expect("the search runs");
                took[class].push(began.elapsed());
                hits[class] += found.len();
                let began = Instant::now();
                block_on(writer.search(query, 1)).expect("the search runs");
                one_hit[class].push(began.elapsed());
            }
        }
    }
    assert_eq!(
        writer.batches_sent(),
        0,
        "nothing was written, so no search waited behind a commit"
    );
    drop(writer);

    let conn = rusqlite::Connection::open(&path).expect("open the file");
    println!(
        "search latency on {spaces} active Spaces and {tasks} live tasks, {runs} rounds, limit {LIMIT}"
    );
    println!(
        "{:<10} {:>6} {:>9} {:>9} {:>9} {:>11} {:>8} {:>13} {:>10}",
        "class", "n", "p50", "p95", "max", "p50 limit 1", "hits", "rows matched", "count p50"
    );
    for (class, (name, queries)) in CLASSES.iter().enumerate() {
        let samples = &mut took[class];
        samples.sort();
        one_hit[class].sort();
        let at = |samples: &[Duration], q: f64| samples[((samples.len() - 1) as f64 * q) as usize];
        let (matched, counted) = match carried[class] {
            Some(carriers) => (carriers.to_string(), "-".to_owned()),
            None => {
                let matched: i64 = queries.iter().map(|q| matched_rows(&conn, q)).sum();
                let mut counting: Vec<Duration> = (0..runs)
                    .flat_map(|_| queries.iter())
                    .map(|q| {
                        let began = Instant::now();
                        matched_rows(&conn, q);
                        began.elapsed()
                    })
                    .collect();
                counting.sort();
                (
                    (matched / queries.len() as i64).to_string(),
                    format!("{:.2?}", at(&counting, 0.5)),
                )
            }
        };
        println!(
            "{:<10} {:>6} {:>9.2?} {:>9.2?} {:>9.2?} {:>11.2?} {:>8.1} {:>13} {:>10}",
            name,
            samples.len(),
            at(samples, 0.5),
            at(samples, 0.95),
            samples[samples.len() - 1],
            at(&one_hit[class], 0.5),
            hits[class] as f64 / samples.len() as f64,
            matched,
            counted,
        );
    }
}

/// How many active Spaces carry every tag `query` names, by key, or `None`
/// when it names none. The names here are `#word` or `#"two words"`.
fn carriers(snapshot: &flumen_model::Snapshot, query: &str) -> Option<usize> {
    let mut names = vec![];
    let mut rest = query;
    while let Some(at) = rest.find('#') {
        rest = &rest[at + 1..];
        let (name, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').expect("a closed quote"),
            None => rest.split_once(' ').unwrap_or((rest, "")),
        };
        names.push(
            flumen_model::TagName::parse(name)
                .expect("a tag name")
                .key(),
        );
        rest = after;
    }
    if names.is_empty() {
        return None;
    }
    let ids: Vec<_> = names
        .iter()
        .map(|key| {
            snapshot
                .tags
                .iter()
                .find(|tag| tag.key() == *key)
                .expect("the seed made every tag the classes name")
                .id()
        })
        .collect();
    Some(
        snapshot
            .spaces
            .iter()
            .filter(|space| space.is_active() && ids.iter().all(|id| space.tags().contains(id)))
            .count(),
    )
}

/// How many rows of the three indexes hold every word of `query` as a
/// prefix, trashed and deleted ones included, since the index scans them
/// too. The words here are plain ASCII, so quoting each is all the search's
/// parser would do to them.
fn matched_rows(conn: &rusqlite::Connection, query: &str) -> i64 {
    let expression: Vec<String> = query
        .split(' ')
        .map(|word| format!("\"{word}\"*"))
        .collect();
    let expression = expression.join(" AND ");
    ["block_fts", "task_fts", "space_fts"]
        .iter()
        .map(|index| -> i64 {
            conn.query_row(
                &format!("SELECT count(*) FROM {index} WHERE {index} MATCH ?1"),
                [&expression],
                |row| row.get(0),
            )
            .expect("count the matches")
        })
        .sum()
}
