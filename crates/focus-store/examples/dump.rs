//! Prints every active Pages Space's document in a canonical form, so two
//! dumps compare with a plain diff. Block ids and keys are left out, and a
//! stroke names its block by index. Strokes follow the blocks in paint
//! order, one line each:
//!
//! stroke <seq> text|margin <block index> <at> <width> <color> <points> <x>,<y>
//!
//! The time each load took goes to stderr.
//!
//! cargo run --release -p focus-store --example dump -- <data-dir>

#[path = "../tests/support/block_on.rs"]
mod block_on;

use std::path::PathBuf;
use std::time::Instant;

use focus_model::{
    Block, BlockKind, Document, HeadingLevel, InkAnchor, InkColor, InkWidth, Layout, Mark, Space,
    Stroke,
};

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

fn stroke_line(document: &Document, stroke: &Stroke) -> String {
    let (anchor, at) = match stroke.anchor() {
        InkAnchor::Text { at, .. } => ("text", at),
        InkAnchor::Margin { at, .. } => ("margin", at),
    };
    let block = document
        .index_of(stroke.anchor().point().block)
        .expect("a loaded stroke's block is in its document");
    let width = match stroke.width() {
        InkWidth::Fine => "fine",
        InkWidth::Medium => "medium",
        InkWidth::Bold => "bold",
    };
    let color = match stroke.color() {
        InkColor::Ink => "ink",
        InkColor::Red => "red",
        InkColor::Blue => "blue",
        InkColor::Green => "green",
    };
    let [x, y] = stroke.points()[0];
    format!(
        "stroke {} {anchor} {block} {at} {width} {color} {} {x},{y}",
        stroke.seq(),
        stroke.points().len()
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
        let mut strokes: Vec<&Stroke> = document.strokes().collect();
        strokes.sort_by_key(|s| s.seq());
        for stroke in strokes {
            println!("{}", stroke_line(&document, stroke));
        }
    }
}
