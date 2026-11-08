//! Fills a data folder for measurements.
//!
//! cargo run --release -p focus-store --example seed -- <data-dir> <count>
//! cargo run --release -p focus-store --example seed -- <data-dir> --document <pages>
//!
//! The first form adds `count` titled Spaces. The second adds one Pages Space
//! holding a document of about `pages` pages and opens it.

#[path = "../tests/support/sample.rs"]
mod sample;

use std::path::PathBuf;
use std::time::Duration;

use focus_model::{Layout, Library, Timestamp};

fn usage() -> ! {
    eprintln!("usage: seed <data-dir> <count>\n       seed <data-dir> --document <pages>");
    std::process::exit(2);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(dir), Some(what)) = (args.next(), args.next()) else {
        usage();
    };
    let (writer, snapshot) = focus_store::start(PathBuf::from(dir).join("focus.db"))
        .wait()
        .expect("open the data folder");
    let mut library = Library::open(snapshot, writer.clone());

    if what == "--document" {
        let pages: usize = args
            .next()
            .and_then(|pages| pages.parse().ok())
            .unwrap_or_else(|| usage());
        let id = library.create_space(Layout::Pages, Timestamp::now());
        library.rename_space(id, &format!("{pages} pages"), Timestamp::now());
        sample::write_document(&mut library, id, pages);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the document");
        let document = library.document(id).expect("a Pages Space has a document");
        let chars: usize = document
            .iter()
            .map(|(block, _)| block.text().chars().count())
            .sum();
        println!(
            "seeded a {pages}-page document: {} blocks, {chars} characters",
            document.iter().len()
        );
        return;
    }

    let count: usize = what.parse().unwrap_or_else(|_| usage());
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
