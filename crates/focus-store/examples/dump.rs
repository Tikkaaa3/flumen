//! Prints every active Pages Space's document in a canonical form, so two
//! dumps compare with a plain diff. Block ids and keys are left out. The
//! time each load took goes to stderr.
//!
//! cargo run --release -p focus-store --example dump -- <data-dir>

#[path = "../tests/support/block_on.rs"]
mod block_on;

use std::path::PathBuf;
use std::time::Instant;

use focus_model::{Block, BlockKind, HeadingLevel, Layout, Mark, Space};

use block_on::block_on;

fn kind(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Paragraph => "p",
        BlockKind::Heading(HeadingLevel::One) => "h1",
        BlockKind::Heading(HeadingLevel::Two) => "h2",
        BlockKind::Heading(HeadingLevel::Three) => "h3",
        BlockKind::Bulleted => "bullet",
        BlockKind::Numbered => "number",
        BlockKind::Check { done: false } => "check",
        BlockKind::Check { done: true } => "done",
        BlockKind::Code => "code",
    }
}

fn line(block: &Block) -> String {
    let marks: Vec<String> = block
        .marks()
        .spans()
        .iter()
        .map(|span| {
            let mark = match span.mark {
                Mark::Bold => 'b',
                Mark::Italic => 'i',
                Mark::Code => 'c',
            };
            format!("{mark}{}-{}", span.start, span.end)
        })
        .collect();
    format!(
        "{} [{}] {:?}",
        kind(block.kind()),
        marks.join(" "),
        block.text()
    )
}

fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: dump <data-dir>");
        std::process::exit(2);
    };
    let (writer, snapshot) = focus_store::start(PathBuf::from(dir).join("focus.db"))
        .wait()
        .expect("open the data folder");
    let mut spaces: Vec<&Space> = snapshot
        .spaces
        .iter()
        .filter(|s| s.is_active() && s.layout() == Layout::Pages)
        .collect();
    spaces.sort_by_key(|s| (s.created_at(), s.id()));
    for space in spaces {
        let began = Instant::now();
        let document = block_on(writer.load_document(space.id())).expect("load the document");
        eprintln!(
            "loaded {} blocks of {} in {:?}",
            document.iter().len(),
            space.id(),
            began.elapsed()
        );
        let title = space.title().map_or("Untitled", |t| t.as_str());
        println!("space {:?}", title);
        for (block, _) in document.iter() {
            println!("{}", line(block));
        }
    }
}
