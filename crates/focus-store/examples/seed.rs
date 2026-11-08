//! Fills a data folder for measurements.
//!
//! cargo run --release -p focus-store --example seed -- <data-dir> <count>
//! cargo run --release -p focus-store --example seed -- <data-dir> --document <pages> [--strokes <n>] [--dense-sheet <n>]
//!
//! The first form adds `count` titled Spaces. The second adds one Pages Space
//! holding a document of about `pages` pages and opens it. With `--strokes`
//! it also draws `n` small closed strokes of 12 points, each around a real
//! character, spread evenly over the document. With `--dense-sheet` it draws
//! `n` more in a grid of 40 columns over the top of the first sheet, all in
//! the left margin beside the first row, so the first sheet holds them all
//! and a window of the default size shows them all at once. The same input
//! always draws the same strokes.

#[path = "../tests/support/sample.rs"]
mod sample;

use std::f32::consts::TAU;
use std::path::PathBuf;
use std::time::Duration;

use focus_model::{
    Edit, InkAnchor, InkColor, InkWidth, Layout, Library, Persist, Selection, SpaceId, Timestamp,
};

const STROKE_POINTS: usize = 12;

/// The dense sheet's grid: columns across the sheet, and the step between
/// strokes in page units.
const DENSE_COLUMNS: usize = 40;
const DENSE_STEP: [f32; 2] = [18., 8.];

fn usage() -> ! {
    eprintln!(
        "usage: seed <data-dir> <count>\n       seed <data-dir> --document <pages> [--strokes <n>] [--dense-sheet <n>]"
    );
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
        let (mut strokes, mut dense) = (0, 0);
        while let Some(flag) = args.next() {
            let n: usize = args
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| usage());
            match flag.as_str() {
                "--strokes" => strokes = n,
                "--dense-sheet" => dense = n,
                _ => usage(),
            }
        }
        let id = library.create_space(Layout::Pages, Timestamp::now());
        library.rename_space(id, &format!("{pages} pages"), Timestamp::now());
        sample::write_document(&mut library, id, pages);
        draw_strokes(&mut library, id, strokes);
        draw_dense_sheet(&mut library, id, dense);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the document");
        let document = library.document(id).expect("a Pages Space has a document");
        let chars: usize = document
            .iter()
            .map(|(block, _)| block.text().chars().count())
            .sum();
        println!(
            "seeded a {pages}-page document: {} blocks, {chars} characters, {} strokes",
            document.iter().len(),
            document.strokes().len()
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

/// `n` strokes anchored in the margin beside the document's first row,
/// stroke `k` a flat 12-point ellipse in column `k % 40`, row `k / 40` of a
/// grid that starts 50 units left of the text and 4 below the row's top.
fn draw_dense_sheet<P: Persist>(library: &mut Library<P>, space: SpaceId, n: usize) {
    let document = library
        .document(space)
        .expect("a Pages Space has a document");
    let (first, start) = (document.start().block, document.start());
    for k in 0..n {
        let x = -50. + DENSE_STEP[0] * (k % DENSE_COLUMNS) as f32;
        let y = 4. + DENSE_STEP[1] * (k / DENSE_COLUMNS) as f32;
        let points = (0..STROKE_POINTS)
            .map(|i| {
                let angle = TAU * (i % (STROKE_POINTS - 1)) as f32 / (STROKE_POINTS - 1) as f32;
                [x + 7. * angle.cos(), y + 3.5 * angle.sin()]
            })
            .collect();
        let edit = Edit::AddStroke {
            anchor: InkAnchor::Margin {
                block: first,
                at: 0,
            },
            width: InkWidth::Medium,
            color: InkColor::Ink,
            points,
        };
        library
            .edit(space, Selection::caret(start), edit, Timestamp::now())
            .expect("a stroke beside the first row");
    }
}

/// Stroke `k` of `n` circles a character of block `k * blocks / n`, so the
/// strokes spread over the document, at a character picked by `k` alone.
/// Its 12 points go once around an ellipse and close on the first, centred
/// a little right of the character's leading edge and halfway down its row.
fn draw_strokes<P: Persist>(library: &mut Library<P>, space: SpaceId, n: usize) {
    let document = library
        .document(space)
        .expect("a Pages Space has a document");
    let blocks: Vec<(focus_model::BlockId, Vec<u32>)> = document
        .iter()
        .map(|(block, _)| {
            let chars = block.text().char_indices().map(|(i, _)| i as u32).collect();
            (block.id(), chars)
        })
        .filter(|(_, chars): &(_, Vec<u32>)| !chars.is_empty())
        .collect();
    let start = document.start();
    for k in 0..n {
        let (block, chars) = &blocks[k * blocks.len() / n];
        let at = chars[(k * 7919) % chars.len()];
        let (rx, ry) = (12. + (k % 5) as f32, 11.);
        let points = (0..STROKE_POINTS)
            .map(|i| {
                let angle = TAU * (i % (STROKE_POINTS - 1)) as f32 / (STROKE_POINTS - 1) as f32;
                [5. + rx * angle.cos(), 13. + ry * angle.sin()]
            })
            .collect();
        let edit = Edit::AddStroke {
            anchor: InkAnchor::Text { block: *block, at },
            width: InkWidth::Medium,
            color: InkColor::Ink,
            points,
        };
        library
            .edit(space, Selection::caret(start), edit, Timestamp::now())
            .expect("a stroke on a real character");
    }
}
