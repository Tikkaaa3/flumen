//! Opens a data folder's database read-only, as it was left, and prints
//! SQLite's own checks and the task rules every batch keeps on one line:
//!
//! integrity=ok foreign-key-problems=0 task-problems=0
//!
//! A task problem is a joined task that doesn't mirror its checklist line,
//! an open session the timer doesn't name or a named one that isn't open,
//! an open session pointing at other tasks than the timer's picks, a closed
//! session whose tasks' shares don't add up to its time, or a repeating
//! task with no due date, with a line, or marked done. The
//! count also holds the two Inbox rules, so the line keeps its shape: the
//! Inbox's row exists as an active Pages Space, and no block names a Space
//! that doesn't exist. Exits 1 when any check finds a problem.
//!
//! An image block whose file `<data-dir>/images/<hash>` is missing adds
//! ` missing-images=<n>` to the line, before any table count, and names its
//! hash on stderr. The field shows only when a file is missing, so a clean
//! folder prints the line every check compares with.
//!
//! Each table named after the folder adds its row count to the line, as
//! ` tag=2`, so a check can see rows that the next load would tidy away.
//!
//! With `--recover`, the database and any `flumen.db-wal` or
//! `flumen.db-journal` beside it are copied to a temporary folder and the copy
//! is opened read-write, so SQLite rolls back a hot journal exactly as the
//! app's next launch would. That is for a folder a launch was killed inside:
//! a hot journal is a state the next launch recovers, not damage. The folder
//! itself is never changed; without the flag the file is opened read-only, as
//! it was left.
//!
//! cargo run --release -p flumen-store --example check_db -- <data-dir> [--recover] [<table> ...]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flumen_model::ImageHash;
use rusqlite::{Connection, OpenFlags};

const TASK_RULES: &[&str] = &[
    "SELECT count(*) FROM task t LEFT JOIN block b ON b.id = t.line_block
     WHERE t.joined = 1 AND (b.id IS NULL OR b.kind != 'check' OR b.text != t.title
         OR (t.done_at IS NOT NULL) != (b.done = 1))",
    "SELECT abs((SELECT count(*) FROM session WHERE ended_at IS NULL)
         - (SELECT count(*) FROM timer t JOIN session s ON s.id = t.session
            WHERE s.ended_at IS NULL))",
    "SELECT count(*) FROM timer t JOIN session s ON s.id = t.session
     WHERE s.ended_at IS NOT NULL",
    "SELECT count(*) FROM task WHERE repeat_rule IS NOT NULL
         AND (due IS NULL OR line_block IS NOT NULL OR done_at IS NOT NULL)",
];

/// An open session names the timer's picked tasks, before migration 15 as
/// its one task.
const PICKED_TASK_RULE: &str =
    "SELECT count(*) FROM timer t LEFT JOIN session s ON s.id = t.session
     WHERE t.session IS NOT NULL AND (s.id IS NULL OR s.task IS NOT t.pick_task)";

/// Checked once migration 15 has run.
const SESSION_TASK_RULES: &[&str] = &[
    "SELECT count(*) FROM timer t LEFT JOIN session s ON s.id = t.session
     WHERE t.session IS NOT NULL AND (s.id IS NULL
         OR EXISTS (SELECT task FROM session_task WHERE session = s.id
                    EXCEPT SELECT task FROM timer_pick_task)
         OR EXISTS (SELECT task FROM timer_pick_task
                    EXCEPT SELECT task FROM session_task WHERE session = s.id))",
    "SELECT count(*) FROM session s
     WHERE s.ended_at IS NOT NULL
         AND EXISTS (SELECT 1 FROM session_task x WHERE x.session = s.id)
         AND (SELECT sum(x.worked_ms) FROM session_task x WHERE x.session = s.id) != s.worked_ms",
];

/// Checked once migration 6 has run.
const INBOX_RULES: &[&str] = &[
    "SELECT count(*) != 1 FROM space
     WHERE id = X'494e424f580070008000000000000001' AND layout = 'pages'
         AND trashed_at IS NULL",
    "SELECT count(*) FROM block b LEFT JOIN space s ON s.id = b.space WHERE s.id IS NULL",
];

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(dir) = args.next() else {
        eprintln!("usage: check_db <data-dir> [--recover] [<table> ...]");
        std::process::exit(2);
    };
    let mut recover = false;
    let mut tables = Vec::new();
    for arg in args {
        if arg == "--recover" {
            recover = true;
        } else {
            tables.push(arg);
        }
    }
    if let Err(code) = check(Path::new(&dir), &tables, recover) {
        std::process::exit(code);
    }
}

fn check(dir: &Path, tables: &[String], recover: bool) -> Result<(), i32> {
    let images = dir.join("images");
    let (db_dir, _copy) = if recover {
        let (copy_dir, guard) = recovery_copy(dir);
        (copy_dir, Some(guard))
    } else {
        (dir.to_path_buf(), None)
    };
    let path = db_dir.join("flumen.db");
    let conn = if recover {
        // Opening the copy read-write rolls back SQLite's hot journal, the
        // same recovery the app's next launch performs.
        Connection::open(&path)
    } else {
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
    }
    .unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("run integrity_check");
    let problems: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .expect("run foreign_key_check");
    let migrated: bool = conn
        .query_row(
            "SELECT count(*) = 1 FROM sqlite_schema WHERE name = 'timer'",
            [],
            |row| row.get(0),
        )
        .expect("read the schema");
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read the schema version");
    let rules = TASK_RULES
        .iter()
        .filter(|_| migrated)
        .chain(
            [&PICKED_TASK_RULE]
                .into_iter()
                .filter(|_| migrated && version < 15),
        )
        .chain(SESSION_TASK_RULES.iter().filter(|_| version >= 15))
        .chain(INBOX_RULES.iter().filter(|_| version >= 6));
    let task_problems: i64 = rules
        .map(|sql| {
            conn.query_row(sql, [], |row| row.get::<_, i64>(0))
                .expect("run a rule")
        })
        .sum();
    let missing: Vec<String> = if version >= 11 {
        let mut stmt = conn
            .prepare("SELECT image FROM block WHERE image IS NOT NULL ORDER BY image, id")
            .expect("read the image rows");
        stmt.query_map([], |row| row.get::<_, String>(0))
            .expect("read the image rows")
            .map(|hash| hash.expect("read an image row"))
            .filter(|hash| !images.join(hash).is_file())
            .collect()
    } else {
        vec![]
    };
    for hash in &missing {
        eprintln!("check_db: missing image {hash}");
    }
    let missing_field = match missing.len() {
        0 => String::new(),
        n => format!(" missing-images={n}"),
    };
    // Report an unknown table before the counts, so the check can return its
    // exit code instead of leaving `check` early from inside the map.
    for table in tables
        .iter()
        .filter(|table| *table != "images" && *table != "unused-images")
    {
        let known: bool = conn
            .query_row(
                "SELECT count(*) = 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .expect("read the schema");
        if !known {
            eprintln!("check_db: no table {table}");
            return Err(2);
        }
    }
    let counts: String = tables
        .iter()
        .map(|table| {
            if table == "images" || table == "unused-images" {
                let used: BTreeSet<String> = if version >= 11 {
                    let mut stmt = conn
                        .prepare("SELECT DISTINCT image FROM block WHERE image IS NOT NULL")
                        .expect("read the image rows");
                    stmt.query_map([], |row| row.get::<_, String>(0))
                        .expect("read the image rows")
                        .map(|h| h.expect("read an image row"))
                        .collect()
                } else {
                    BTreeSet::new()
                };
                let mut total_hash_files = 0usize;
                let mut unused_hash_files = 0usize;
                if let Ok(entries) = std::fs::read_dir(&images) {
                    for entry in entries.flatten() {
                        if let Some(name) = entry.file_name().to_str()
                            && ImageHash::parse(name).is_some()
                            && entry.metadata().is_ok_and(|m| m.is_file())
                        {
                            total_hash_files += 1;
                            if !used.contains(name) {
                                unused_hash_files += 1;
                            }
                        }
                    }
                }
                let n = if table == "images" {
                    total_hash_files
                } else {
                    unused_hash_files
                };
                return format!(" {table}={n}");
            }
            let rows: i64 = conn
                .query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |row| {
                    row.get(0)
                })
                .expect("count a table's rows");
            format!(" {table}={rows}")
        })
        .collect();
    println!(
        "integrity={integrity} foreign-key-problems={problems} task-problems={task_problems}{missing_field}{counts}"
    );
    if integrity != "ok" || problems != 0 || task_problems != 0 || !missing.is_empty() {
        return Err(1);
    }
    Ok(())
}

/// A folder holding the recovery copy, removed when the check ends.
struct RecoveryCopy(PathBuf);

impl Drop for RecoveryCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copies the database and its journal files into a fresh temporary folder,
/// so a read-write open can recover a hot journal without changing the folder
/// the check inspects.
fn recovery_copy(dir: &Path) -> (PathBuf, RecoveryCopy) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let target = std::env::temp_dir().join(format!(
        "flumen-check-db-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&target).expect("create the recovery copy's folder");
    let copy = RecoveryCopy(target.clone());
    // The -shm is only a cache another process built; a read-write open
    // rebuilds it from the database and WAL.
    for suffix in ["", "-wal", "-journal"] {
        let name = format!("flumen.db{suffix}");
        let source = dir.join(&name);
        if source.is_file() {
            std::fs::copy(&source, target.join(&name))
                .unwrap_or_else(|e| panic!("copy {}: {e}", source.display()));
        }
    }
    (target, copy)
}
