//! Fills a data folder with Spaces for measurements.
//!
//! cargo run --release -p focus-store --example seed -- <data-dir> <count>

use std::path::PathBuf;
use std::time::Duration;

use focus_model::{Layout, Library, Timestamp};

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(dir), Some(count)) = (args.next(), args.next()) else {
        eprintln!("usage: seed <data-dir> <count>");
        std::process::exit(2);
    };
    let count: usize = count.parse().expect("count is a number");
    let (writer, snapshot) = focus_store::start(PathBuf::from(dir).join("focus.db"))
        .wait()
        .expect("open the data folder");
    let mut library = Library::open(snapshot, writer.clone());
    for n in 1..=count {
        let layout = if n % 3 == 0 {
            Layout::Canvas
        } else {
            Layout::Pages
        };
        let id = library.create_space(layout, Timestamp::now());
        library.rename_space(id, &format!("Seeded Space {n}"), Timestamp::now());
    }
    writer
        .flush(Duration::from_secs(10))
        .expect("save the seeded Spaces");
    println!("seeded {count} Spaces, {} active", library.active().count());
}
