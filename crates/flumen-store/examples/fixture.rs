//! Makes a data folder as an older Flumen left it, from a shipped fixture.
//!
//! cargo run --release -p flumen-store --example fixture -- <data-dir> <schema version>
//!
//! It writes `<data-dir>/flumen.db` at that schema version, holding the
//! fixture's two Spaces, so a check can open data from before a migration.

use std::path::Path;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(dir), Some(version)) = (args.next(), args.next()) else {
        eprintln!("usage: fixture <data-dir> <schema version>");
        std::process::exit(2);
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(format!("v{version}.sql"));
    let sql = std::fs::read_to_string(&fixture).unwrap_or_else(|error| {
        eprintln!("fixture: {}: {error}", fixture.display());
        std::process::exit(1);
    });
    std::fs::create_dir_all(&dir).expect("create the data folder");
    let db = Path::new(&dir).join("flumen.db");
    if db.exists() {
        eprintln!("fixture: {} already exists", db.display());
        std::process::exit(1);
    }
    rusqlite::Connection::open(&db)
        .and_then(|conn| conn.execute_batch(&sql))
        .unwrap_or_else(|error| {
            eprintln!("fixture: {}: {error}", db.display());
            std::process::exit(1);
        });
    println!("fixture v{version} at {}", db.display());
}
