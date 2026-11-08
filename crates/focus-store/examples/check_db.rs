//! Opens a data folder's database read-only, as it was left, and prints
//! SQLite's own checks on one line:
//!
//! integrity=ok foreign-key-problems=0
//!
//! Exits 1 when either check finds a problem.
//!
//! cargo run --release -p focus-store --example check_db -- <data-dir>

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};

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
    println!("integrity={integrity} foreign-key-problems={problems}");
    if integrity != "ok" || problems != 0 {
        std::process::exit(1);
    }
}
