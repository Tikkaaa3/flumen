//! Opens a data folder's database read-only, as it was left, and prints
//! SQLite's own checks and the task rules every batch keeps on one line:
//!
//! integrity=ok foreign-key-problems=0 task-problems=0
//!
//! A task problem is a joined task that doesn't mirror its checklist line,
//! an open session the timer doesn't name or a named one that isn't open,
//! or an open session pointing at another task than the timer's pick.
//! Exits 1 when any check finds a problem.
//!
//! cargo run --release -p focus-store --example check_db -- <data-dir>

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};

const TASK_RULES: &[&str] = &[
    "SELECT count(*) FROM task t LEFT JOIN block b ON b.id = t.line_block
     WHERE t.joined = 1 AND (b.id IS NULL OR b.kind != 'check' OR b.text != t.title
         OR (t.done_at IS NOT NULL) != (b.done = 1))",
    "SELECT abs((SELECT count(*) FROM session WHERE ended_at IS NULL)
         - (SELECT count(*) FROM timer t JOIN session s ON s.id = t.session
            WHERE s.ended_at IS NULL))",
    "SELECT count(*) FROM timer t LEFT JOIN session s ON s.id = t.session
     WHERE t.session IS NOT NULL AND (s.id IS NULL OR s.task IS NOT t.pick_task)",
    "SELECT count(*) FROM timer t JOIN session s ON s.id = t.session
     WHERE s.ended_at IS NOT NULL",
];

fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: check_db <data-dir>");
        std::process::exit(2);
    };
    let path = PathBuf::from(dir).join("focus.db");
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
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
    let task_problems: i64 = if migrated {
        TASK_RULES
            .iter()
            .map(|sql| {
                conn.query_row(sql, [], |row| row.get::<_, i64>(0))
                    .expect("run a task rule")
            })
            .sum()
    } else {
        0
    };
    println!("integrity={integrity} foreign-key-problems={problems} task-problems={task_problems}");
    if integrity != "ok" || problems != 0 || task_problems != 0 {
        std::process::exit(1);
    }
}
