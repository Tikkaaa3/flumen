//! Fills a data folder for measurements.
//!
//! cargo run --release -p flumen-store --example seed -- <data-dir> <count>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --document <pages> [--strokes <n>] [--dense-sheet <n>] [--unnamed]
//! cargo run --release -p flumen-store --example seed -- <data-dir> --canvas <boxes> [--strokes <n>]
//! cargo run --release -p flumen-store --example seed -- <data-dir> --canvas-dense <n>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --tasks <n>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --inbox <n>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --damage-inbox
//! cargo run --release -p flumen-store --example seed -- <data-dir> --forget-times
//! cargo run --release -p flumen-store --example seed -- <data-dir> --library <spaces>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --cards <n>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --export
//! cargo run --release -p flumen-store --example seed -- <data-dir> --images <n>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --image-files <out-dir>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --notes
//! cargo run --release -p flumen-store --example seed -- <data-dir> --tree <n>
//! cargo run --release -p flumen-store --example seed -- <data-dir> --pdfs
//! cargo run --release -p flumen-store --example seed -- <data-dir> --tables
//! cargo run --release -p flumen-store --example seed -- <data-dir> --details [canvas] [tags <n>]
//! cargo run --release -p flumen-store --example seed -- <data-dir> --note-cards
//!
//! The first form adds `count` titled Spaces. The second adds one Pages Space
//! holding a document of about `pages` pages and opens it. With `--strokes`
//! it also draws `n` small closed strokes of 12 points, each around a real
//! character, spread evenly over the document. With `--dense-sheet` it draws
//! `n` more in a grid of 40 columns over the top of the first sheet, all in
//! the left margin beside the first row, so the first sheet holds them all
//! and a window of the default size shows them all at once.
//!
//! `--canvas` adds one Canvas Space and opens it. It scatters `boxes` text
//! boxes of one to four blocks of mixed kinds, 240 to 560 units wide, over
//! 4,500 by 3,000 units, about 20 screens at 100%. With `--strokes` it draws
//! `n` closed strokes of 12 points, the even ones around a character of a
//! box and the odd ones on the canvas, anchored there. `--canvas-dense`
//! adds a Canvas Space with no boxes and `n` canvas strokes in a grid of 40
//! columns, all inside one screen at 100%. The same input always writes the
//! same text and draws the same strokes.
//!
//! `--tasks` adds a Pages Space whose `n / 10` checklist lines are tracked
//! tasks, every third of them checked, and five more Spaces to link. The
//! other tasks are typed: a quarter undated, a quarter overdue, a quarter
//! due today, and a quarter due in the next two weeks, every second one
//! linked to a Space and every seventh done. Then `n / 2` Pomodoros run on
//! them half an hour apart, ending an hour before now: two of every three
//! complete and the third is stopped after ten minutes.
//!
//! `--inbox` adds `n` captures to the Inbox a second apart, the last a
//! second before now, every fifth with three lines.
//!
//! `--library` adds `spaces` Spaces of varied text for search, every third
//! a Canvas. A Pages Space holds 20 to 40 blocks of mixed kinds, and a
//! Canvas 6 to 12 boxes of one to four. Words come from a vocabulary of
//! 3,000, drawn so a few are common and most are rare, as in notes, with
//! accented ones among the common. Titles are one to four words, and every
//! fifteenth Space has none. Each Space carries up to three of 24 tags,
//! every ninth is starred, and every fortieth is trashed. Then come
//! `2 * spaces` tasks: one in ten promoted from a checklist line, the rest
//! typed, and every thirtieth typed task deleted. The same input always
//! writes the same text. It prints the tag the most active Spaces carry,
//! and how many do.
//!
//! `--cards` adds a Pages Space titled "Cards" and opens it. It holds a
//! heading, then `n` cards, "Question k" with the answer "Answer k", with a
//! paragraph before every third, then one code block in each language,
//! holding a few lines of it.
//!
//! `--canvas-linked` adds a Canvas Space of 200 boxes joined by 300
//! connections. 20 of them are on its newest box, which sits clear above the
//! others so nothing covers it, and it prints where that box is.
//!
//! `--export` adds a Canvas Space titled "Exported Canvas" and, newer and so
//! listed first, a Pages Space titled "Exported Pages". Each holds a
//! paragraph, a checklist line, a card, a code block, an image, and ink; the
//! canvas also holds 4,000 dense strokes, so exporting it does real drawing
//! work. It stores one generated PNG under `<data-dir>/images`.
//!
//! `--images` stores `n` generated image files under `<data-dir>/images`
//! with `ImageStore::put`, then adds a Pages Space titled "Images" and a
//! Canvas Space titled "Image board". The Pages Space holds a paragraph
//! before each image, each image on its own line at its natural pixel width
//! shrunk to fit 642 units wide and 971 tall, then a closing paragraph. The
//! canvas holds the same `n` images as boxes in a grid of five columns, each
//! `min(natural pixels, 640)` units wide, added as the app adds them. Image
//! `k` takes entry `k % 7` of a fixed cycle: PNG 640x480, PNG 1920x1080, PNG
//! 300x1200, JPEG 4000x3000, JPEG 1280x720, a two-frame GIF 320x240, and WebP
//! 800x600. Every image has pixels of its own and the same input always
//! writes the same files.
//!
//! `--image-files` writes `photo.jpg`, `shot.png`, `tall.png`, `anim.gif`,
//! `pic.webp`, `bitmap.bmp`, and `notes.txt` (not an image) to `out-dir`, and
//! prints each image file's path and SHA-256 separated by a tab, one per line.
//! It reads and writes nothing in `<data-dir>`.
//!
//! `--notes` fills the notes bar: note pages and note spaces named by hand
//! and after their first line, tags with one picked colour, a starred note,
//! two scratch notes, a note a task links, and one in the Trash. Each
//! note's line says what it shows, so a check can find it by name.
//!
//! `--tree` adds `n` note pages tagged as an AI assistant would tag them over
//! months: topics in clusters (#focus #perf, #thesis #ml, #2dgame
//! #leveldesign, ...) with status words such as #todo and #done mixed in,
//! four in five filed in folders such as Projects/Flumen, for trying the
//! notes bar's tree. The same `n` always writes the same
//! notes.
//!
//! `--shapes-dense` adds a Canvas Space of `n` hand-drawn shapes in a grid, all
//! inside one screen at 100%, for measuring a pan over them.
//!
//! `--drawing` adds a note space and a note page to try the drawing tools on:
//! every kind of shape in every fill, dash, and hand-drawn look, arrows that
//! join shapes and boxes, a group, and on the note page shapes anchored to
//! paragraphs and in the margin.
//!
//! `--damage-inbox` gives every stored block of the Inbox marks that reach
//! past its text, so the Inbox's document no longer loads and the rest of
//! the file does. It needs an Inbox that holds a stored block.

// A check tool, like a test: a step that fails stops it with its message.
#![allow(clippy::unwrap_used)]

#[path = "../../flumen/src/pdf/make.rs"]
mod make_pdf;
#[path = "../tests/support/sample.rs"]
mod sample;
#[path = "../tests/support/sample_images.rs"]
mod sample_images;

use std::collections::HashSet;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flumen_model::{
    BlockId, BlockKind, BoxId, BoxSide, CaptureFrom, Captured, CodeLang, Dash, Day, Edit, End,
    EndAt, Fill, Head, HeadingLevel, Image, ImageAt, InkAnchor, InkColor, InkWidth, InsertBy,
    Layout, Library, LineStyle, Look, MarkSet, NewCard, NewImage, NewLine, NewShape, ObjectIds,
    Persist, Rough, Selected, Selection, ShapeId, ShapeKind, SpaceId, TagColor, TagName, TaskId,
    TextRange, Timestamp, Tint,
};
use flumen_model::{Estimate, Repeat, RepeatFrom, Rule, Unit, Weekday, Weekdays};
use flumen_store::ImageStore;
use image::ImageFormat;
use sha2::{Digest, Sha256};

const STROKE_POINTS: usize = 12;

/// The text area of a sheet in page units, which an image's default width
/// keeps within.
const SHEET_TEXT: [f32; 2] = [642., 971.];
/// The widest a new image box is on a canvas.
const CANVAS_NEW_IMAGE: f32 = 640.;
/// The image grid on the canvas: columns, the step between columns, the gap
/// between rows, and the top left corner.
const IMAGE_COLUMNS: usize = 5;
const IMAGE_COLUMN_STEP: f32 = 700.;
const IMAGE_ROW_GAP: f32 = 60.;
const IMAGE_GRID_ORIGIN: [f32; 2] = [40., 40.];

/// Where seeded boxes go: about 20 screens of a default window at 100%.
const CANVAS_AREA: [f32; 2] = [4500., 3000.];
const BOX_WIDTHS: [f32; 4] = [240., 320., 400., 560.];
/// The first block of box `k` takes kind `k % 8`, and each later block the
/// next one.
const BOX_KINDS: [BlockKind; 8] = [
    BlockKind::Heading(HeadingLevel::Two),
    BlockKind::Paragraph,
    BlockKind::Bulleted,
    BlockKind::Numbered,
    BlockKind::Check { done: false },
    BlockKind::Code(flumen_model::CodeLang::Plain),
    BlockKind::Paragraph,
    BlockKind::Check { done: true },
];

/// The dense sheet's grid: columns across the sheet, and the step between
/// strokes in page units.
const DENSE_COLUMNS: usize = 40;
const DENSE_STEP: [f32; 2] = [18., 8.];

fn usage() -> ! {
    eprintln!(
        "usage: seed <data-dir> <count>\n       seed <data-dir> --document <pages> [--strokes <n>] [--dense-sheet <n>] [--unnamed]\n       seed <data-dir> --canvas <boxes> [--strokes <n>]\n       seed <data-dir> --canvas-dense <n>\n       seed <data-dir> --tasks <n>\n       seed <data-dir> --inbox <n>
       seed <data-dir> --damage-inbox
       seed <data-dir> --forget-times
       seed <data-dir> --library <spaces>
       seed <data-dir> --cards <n>
       seed <data-dir> --export
       seed <data-dir> --images <n>
       seed <data-dir> --image-files <out-dir>
       seed <data-dir> --notes
       seed <data-dir> --tree <n>
       seed <data-dir> --pdfs
       seed <data-dir> --shapes-dense <n>
       seed <data-dir> --drawing
       seed <data-dir> --note-cards"
    );
    std::process::exit(2);
}

fn main() {
    // `--never-viewed` anywhere leaves the note spaces never viewed, so
    // one with content opens fitted; without it each opens where a new
    // one does, as the checks expect.
    let never_viewed = std::env::args().any(|arg| arg == "--never-viewed");
    let mut args = std::env::args()
        .skip(1)
        .filter(|arg| arg != "--never-viewed");
    let (Some(dir), Some(what)) = (args.next(), args.next()) else {
        usage();
    };
    let dir = PathBuf::from(dir);
    if what == "--image-files" {
        let out = PathBuf::from(args.next().unwrap_or_else(|| usage()));
        write_image_files(&out);
        return;
    }
    let path = dir.join("flumen.db");
    if what == "--damage-inbox" {
        let conn = rusqlite::Connection::open(&path).expect("open the file");
        let damaged = conn
            .execute(
                "UPDATE block SET marks = 'b0-9999' WHERE space = ?1",
                [SpaceId::INBOX.to_bytes()],
            )
            .expect("damage the Inbox's blocks");
        assert!(damaged > 0, "the Inbox holds no stored block to damage");
        println!("damaged {damaged} blocks of the Inbox");
        return;
    }
    if what == "--forget-times" {
        let conn = rusqlite::Connection::open(&path).expect("open the file");
        let untimed = conn
            .execute(
                "UPDATE block SET created_at = NULL WHERE space = ?1",
                [SpaceId::INBOX.to_bytes()],
            )
            .expect("clear the Inbox's times");
        assert!(untimed > 0, "the Inbox holds no stored block");
        println!("forgot the times of {untimed} blocks of the Inbox");
        return;
    }
    let (writer, snapshot) = flumen_store::start(path)
        .wait()
        .expect("open the data folder");
    let number = |arg: Option<String>| -> usize {
        arg.and_then(|n| n.parse().ok()).unwrap_or_else(|| usage())
    };

    if what == "--tree" {
        let n = number(args.next());
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        seed_tree(&mut library, n);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the notes");
        println!(
            "seeded {n} tagged notes, {} active, {} tags",
            library.active().count(),
            library.tags().count()
        );
        return;
    }

    if what == "--notes" {
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let seeded = seed_notes(&mut library);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the notes");
        println!(
            "seeded {seeded} notes, {} active, {} tags",
            library.active().count(),
            library.tags().count()
        );
        return;
    }

    if what == "--pdfs" {
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
        let seeded = seed_pdfs(&mut library, &dir);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the PDFs");
        println!("seeded {seeded} PDF notes");
        return;
    }

    if what == "--tasks" {
        let n = number(args.next());
        // Sessions are timed back from now, and the timer's time never runs
        // backward, so the library opens at the first of them.
        let first =
            Timestamp::from_millis(Timestamp::now().as_millis() - n as i64 * SESSION_EVERY_MS);
        let mut library = Library::open(snapshot, writer.clone(), first);
        let seeded = seed_tasks(&mut library, n, first);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the tasks");
        println!(
            "seeded {n} tasks: {} tracked lines, {} dated, {} done, {} links, {} sessions",
            seeded.lines, seeded.dated, seeded.done, seeded.links, seeded.sessions
        );
        return;
    }

    if what == "--inbox" {
        let n = number(args.next());
        let first = Timestamp::now().as_millis() - n as i64 * 1_000;
        let mut library = Library::open(snapshot, writer.clone(), Timestamp::from_millis(first));
        let mut rng = fastrand::Rng::with_seed(6);
        for k in 0..n {
            let lines = if k % 5 == 4 { 3 } else { 1 };
            let text: Vec<String> = (0..lines)
                .map(|_| {
                    let chars = 20 + rng.usize(0..60);
                    sample::sentence(&mut rng, chars)
                })
                .collect();
            let at = Timestamp::from_millis(first + k as i64 * 1_000);
            assert_eq!(
                library.capture(&text.join("\n"), CaptureFrom::Draft, at),
                Captured::Saved,
                "the Inbox's document loads"
            );
        }
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the captures");
        let inbox = library
            .document(SpaceId::INBOX)
            .expect("the Inbox has a document");
        println!(
            "seeded {n} captures: the Inbox holds {} captures in {} blocks",
            inbox.captures(),
            inbox.iter().len()
        );
        return;
    }

    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());

    if what == "--library" {
        let n = number(args.next());
        let seeded = seed_library(&mut library, n);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(60))
            .expect("save the library");
        println!(
            "seeded {n} Spaces ({} canvas, {} trashed, {} starred, {} untitled) holding {} \
             blocks of {} distinct words, {} tags, and {} tasks ({} promoted lines, {} deleted)",
            seeded.canvases,
            seeded.trashed,
            seeded.starred,
            seeded.untitled,
            seeded.blocks,
            seeded.words,
            library.tags().count(),
            seeded.tasks,
            seeded.promoted,
            seeded.deleted,
        );
        let (most, carriers) = library
            .tags()
            .map(|tag| {
                let carriers = library
                    .active()
                    .filter(|space| space.tags().contains(&tag.id()))
                    .count();
                (tag.name().as_str().to_owned(), carriers)
            })
            .max_by_key(|(_, carriers)| *carriers)
            .expect("the library has tags");
        println!("the most carried tag, {most}, is on {carriers} active Spaces");
        return;
    }

    if what == "--canvas-linked" {
        let id = library.create_space(Layout::Canvas, Timestamp::now());
        library.rename_space(id, "200 boxes, 300 connections", Timestamp::now());
        write_canvas(&mut library, id, 199);
        let top = library
            .document(id)
            .expect("a Canvas Space has a document")
            .boxes()
            .map(|textbox| textbox.origin()[1])
            .fold(f32::INFINITY, f32::min);
        library.edit(
            id,
            Selected::Nothing,
            Edit::AddBox {
                origin: [200., top - 400.],
                text: "The hub".into(),
                kind: BlockKind::Paragraph,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            Timestamp::now(),
        );
        link_canvas(&mut library, id, 300, 20);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the canvas");
        let document = library.document(id).expect("a Canvas Space has a document");
        let hub = document
            .boxes()
            .max_by_key(|textbox| textbox.seq())
            .expect("the canvas has boxes");
        let [x, y] = hub.origin();
        println!(
            "seeded a linked canvas: {} boxes, {} connections, hub seq={} at {x},{y} width={}",
            document.boxes().len(),
            document.connections().len(),
            hub.seq(),
            hub.width()
        );
        return;
    }

    if what == "--shapes-dense" {
        let n = number(args.next());
        let id = library.create_space(Layout::Canvas, Timestamp::now());
        library.rename_space(id, &format!("{n} shapes in one screen"), Timestamp::now());
        draw_dense_shapes(&mut library, id, n);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the canvas");
        let document = library.document(id).expect("a Canvas Space has a document");
        println!("seeded {} shapes in one screen", document.shapes().len());
        return;
    }

    if what == "--note-cards" {
        let cards = seed_note_cards(&mut library);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the note cards");
        println!("seeded a note space with {cards} cards");
        return;
    }

    if what == "--drawing" {
        let (canvas, pages) = seed_drawing(&mut library);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the drawings");
        println!(
            "seeded a note space with {} shapes and {} lines, and a note page with {} shapes",
            canvas.0, canvas.1, pages
        );
        return;
    }

    if what == "--canvas" || what == "--canvas-dense" {
        let n = number(args.next());
        let strokes = match (what.as_str(), args.next().as_deref()) {
            ("--canvas", Some("--strokes")) => number(args.next()),
            (_, None) => 0,
            _ => usage(),
        };
        let id = library.create_space(Layout::Canvas, Timestamp::now());
        if what == "--canvas" {
            library.rename_space(id, &format!("{n} boxes"), Timestamp::now());
            write_canvas(&mut library, id, n);
            draw_canvas_strokes(&mut library, id, strokes);
        } else {
            library.rename_space(id, &format!("{n} strokes in one screen"), Timestamp::now());
            draw_dense_canvas(&mut library, id, n);
        }
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the canvas");
        let document = library.document(id).expect("a Canvas Space has a document");
        let chars: usize = document
            .iter()
            .map(|(block, _)| block.text().chars().count())
            .sum();
        println!(
            "seeded a canvas: {} boxes, {} blocks, {chars} characters, {} strokes",
            document.boxes().len(),
            document.iter().len(),
            document.strokes().len()
        );
        return;
    }

    if what == "--images" {
        let n = number(args.next());
        let started = Instant::now();
        let seeded = seed_images(&mut library, &dir.join("images"), n);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the images");
        println!(
            "seeded {n} images ({} bytes in {} files): {} on Pages, {} boxes on the canvas, in {} ms",
            seeded.bytes,
            seeded.files,
            seeded.pages,
            seeded.boxes,
            started.elapsed().as_millis()
        );
        return;
    }

    if what == "--export" {
        let (blocks, strokes) = seed_export(&mut library, &dir.join("images"));
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(30))
            .expect("save the export spaces");
        println!(
            "seeded export: {blocks} blocks and {strokes} strokes in \"Exported Pages\" and \
             \"Exported Canvas\""
        );
        return;
    }

    if what == "--tables" {
        let page = seed_tables(&mut library);
        viewed(&mut library, never_viewed);
        library.open_space(page, Timestamp::now());
        writer
            .flush(Duration::from_secs(10))
            .expect("save the tables");
        println!("seeded tables in \"Tables\" and \"Table space\"");
        return;
    }

    if what == "--cards" {
        let n = number(args.next());
        let id = library.create_space(Layout::Pages, Timestamp::now());
        library.rename_space(id, "Cards", Timestamp::now());
        seed_cards(&mut library, id, n);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the cards");
        let document = library.document(id).expect("a Pages Space has a document");
        let count = |kind: fn(BlockKind) -> bool| {
            document
                .iter()
                .filter(|(block, _)| kind(block.kind()))
                .count()
        };
        println!(
            "seeded {} cards and {} code blocks in {} blocks",
            count(|k| k == BlockKind::Card),
            count(BlockKind::is_code),
            document.iter().len()
        );
        return;
    }

    // A note page and a note space with other names, details, and a tag,
    // and a page that links to the first, which opens last, or with
    // `canvas` the note space.
    if what == "--details" {
        // `[canvas] [tags <n>]`: with `tags`, the page carries the first `n`
        // of ten tags in place of the one.
        let (mut open_board, mut tags) = (false, None);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "canvas" => open_board = true,
                "tags" => tags = Some(number(args.next())),
                _ => usage(),
            }
        }
        let now = Timestamp::now();
        let page = library.create_space(Layout::Pages, now);
        library.rename_space(page, "Trip plan", now);
        sample::write_document(&mut library, page, 1);
        let names = [
            "travel", "ai", "work", "ideas", "reading", "health", "plans", "rust", "design",
            "music",
        ];
        for name in names.iter().take(tags.unwrap_or(1)) {
            library
                .tag_space(
                    page,
                    &flumen_model::TagName::parse(name).expect("a tag"),
                    now,
                )
                .expect("tag the page");
        }
        library
            .set_space_names(page, &["Holiday", "Summer trip"])
            .expect("name the page");
        library
            .set_space_details(page, &[("status", "draft"), ("owner", "Ann")])
            .expect("detail the page");
        let board = library.create_space(Layout::Canvas, now);
        library.rename_space(board, "Trip board", now);
        write_canvas(&mut library, board, 6);
        library
            .set_space_names(board, &["Route map"])
            .expect("name the board");
        // With `tags`, the board carries them too.
        for name in names.iter().take(tags.unwrap_or(0)) {
            library
                .tag_space(
                    board,
                    &flumen_model::TagName::parse(name).expect("a tag"),
                    now,
                )
                .expect("tag the board");
        }
        library
            .set_space_details(board, &[("stage", "sketch")])
            .expect("detail the board");
        let blocks = flumen_model::parse_markdown("See [[Holiday]] for the dates.");
        let (linking, _) = library.import_page(Some("Packing"), blocks, &[], &[], now);
        let _ = linking;
        library.open_space(if open_board { board } else { page }, now);
        viewed(&mut library, never_viewed);
        writer
            .flush(Duration::from_secs(10))
            .expect("save the notes");
        println!("seeded details: Trip plan, Trip board, and Packing");
        return;
    }

    if what == "--document" {
        let pages: usize = args
            .next()
            .and_then(|pages| pages.parse().ok())
            .unwrap_or_else(|| usage());
        let (mut strokes, mut dense, mut unnamed) = (0, 0, false);
        while let Some(flag) = args.next() {
            // The note's name follows its first line, as a note no one has
            // named, so its first sheet has no room for a heading.
            if flag == "--unnamed" {
                unnamed = true;
                continue;
            }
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
        if unnamed {
            library.rename_space(id, "", Timestamp::now());
        }
        draw_strokes(&mut library, id, strokes);
        draw_dense_sheet(&mut library, id, dense);
        viewed(&mut library, never_viewed);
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
    viewed(&mut library, never_viewed);
    writer
        .flush(Duration::from_secs(10))
        .expect("save the seeded Spaces");
    println!("seeded {count} Spaces, {} active", library.active().count());
}

/// Gives every note space that has no view yet the one a new note space
/// opens at, 40 units in from the corner at 100%, as though it had been
/// opened there, unless `never_viewed`: a note space never viewed opens
/// fitted to what it holds, which would move what every check expects.
fn viewed<P: Persist>(library: &mut Library<P>, never_viewed: bool) {
    if never_viewed {
        return;
    }
    let spaces: Vec<SpaceId> = library
        .active()
        .filter(|space| space.layout() == Layout::Canvas)
        .map(|space| space.id())
        .filter(|id| {
            library
                .document(*id)
                .is_some_and(|doc| doc.view().is_none())
        })
        .collect();
    let view = flumen_model::Viewport::new([-40., -40.], 1.).expect("a view");
    for id in spaces {
        library.set_view(id, view);
    }
}

/// Types `text` at the end of a note page's document, a block per line.
fn type_into<P: Persist>(library: &mut Library<P>, space: SpaceId, text: &str, at: Timestamp) {
    let document = library.document(space).expect("a new note's document");
    let end = document.end().expect("a note page has a block");
    let range = document.range(end, end).expect("a caret's range");
    library.edit(
        space,
        Selected::Text(Selection::caret(end)),
        Edit::Insert {
            range,
            text: text.into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        at,
    );
}

/// What `--notes` makes, a minute apart so each order differs. Returns how
/// many notes it made.
/// How many shapes fit across one screen of the dense grid, and the step
/// between them, so a default window at 100% shows them all.
const DENSE_SHAPE_COLUMNS: usize = 54;
const DENSE_SHAPE_STEP: [f32; 2] = [16., 16.];

/// `n` shapes in a grid over one screen, cycling through the kinds and the
/// hand-drawn look a new shape has.
fn draw_dense_shapes<P: Persist>(library: &mut Library<P>, id: SpaceId, n: usize) {
    let kinds = [ShapeKind::Rectangle, ShapeKind::Diamond, ShapeKind::Ellipse];
    for k in 0..n {
        let (col, row) = (k % DENSE_SHAPE_COLUMNS, k / DENSE_SHAPE_COLUMNS);
        let origin = [
            16. + col as f32 * DENSE_SHAPE_STEP[0],
            16. + row as f32 * DENSE_SHAPE_STEP[1],
        ];
        let shape = NewShape {
            kind: kinds[k % kinds.len()],
            anchor: InkAnchor::Canvas { origin },
            at: [0., 0.],
            size: [13., 13.],
            angle: 0.,
            look: Look {
                width: InkWidth::Fine,
                ..Look::default()
            },
            title: String::new(),
        };
        library.edit(
            id,
            Selected::Nothing,
            Edit::AddShape(shape),
            Timestamp::now(),
        );
    }
}

/// Adds one shape to a note space and returns its id.
fn add_shape<P: Persist>(
    library: &mut Library<P>,
    id: SpaceId,
    kind: ShapeKind,
    origin: [f32; 2],
    size: [f32; 2],
    look: Look,
) -> ShapeId {
    let shape = NewShape {
        kind,
        anchor: InkAnchor::Canvas { origin },
        at: [0., 0.],
        size,
        angle: 0.,
        look,
        title: String::new(),
    };
    let picked = library
        .edit(
            id,
            Selected::Nothing,
            Edit::AddShape(shape),
            Timestamp::now(),
        )
        .expect("the shape is added");
    let Selected::Objects { shapes, .. } = picked else {
        panic!("a new shape is picked");
    };
    *shapes.iter().next().expect("the shape is picked")
}

/// A note space and a note page to try every drawing tool on. Returns the
/// note space's shapes and lines, and the note page's shapes.
/// `--note-cards`: a note space titled "Cards" holding a box of text, a
/// note card to a page, one to a note space, one to a page in the Trash,
/// one to a page deleted for good, and a link card, joined by lines, and
/// opens it. Returns how many cards it holds.
fn seed_note_cards<P: Persist>(library: &mut Library<P>) -> usize {
    let now = Timestamp::now();
    let page = library.create_space(Layout::Pages, now);
    type_into(
        library,
        page,
        "Trip to Lisbon\nBook the flights in May, before the prices climb.\nFind a hotel near the river\nAsk Ana about the tram passes and the museum days.",
        now,
    );
    library.rename_space(page, "Lisbon plan", now);
    let board = library.create_space(Layout::Canvas, now);
    library.edit(
        board,
        Selected::Nothing,
        Edit::AddBox {
            origin: [80., 80.],
            text: "Project board".into(),
            kind: BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        now,
    );
    library.rename_space(board, "Project board", now);
    let trashed = library.create_space(Layout::Pages, now);
    type_into(library, trashed, "Old draft\nNotes from before.", now);
    library.rename_space(trashed, "Old draft", now);
    let gone = library.create_space(Layout::Pages, now);
    type_into(library, gone, "Scratch ideas", now);
    library.rename_space(gone, "Scratch ideas", now);

    let cards = library.create_space(Layout::Canvas, now);
    library.rename_space(cards, "Cards", now);
    library.edit(
        cards,
        Selected::Nothing,
        Edit::AddBox {
            origin: [40., 60.],
            text: "Plans for the spring".into(),
            kind: BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        now,
    );
    let note = |target: SpaceId| NewCard::Note {
        target,
        title: String::new(),
    };
    let url = flumen_model::WebUrl::parse("https://www.visitlisboa.com/en").expect("an address");
    let made = [
        (note(page), [440., 40.], 280., Some(150.)),
        (note(board), [790., 40.], 240., None),
        (note(trashed), [440., 290.], 280., None),
        (note(gone), [790., 290.], 240., None),
        (
            NewCard::Link {
                title: "Visit Lisboa".into(),
                url,
            },
            [40., 290.],
            300.,
            None,
        ),
    ];
    for (card, origin, width, height) in made {
        library.edit(
            cards,
            Selected::Nothing,
            Edit::AddCard {
                card,
                origin,
                width,
                height,
                from: None,
            },
            now,
        );
    }
    let boxes: Vec<BoxId> = {
        let doc = library
            .document(cards)
            .expect("a note space has a document");
        let mut boxes: Vec<_> = doc.boxes().collect();
        boxes.sort_by_key(|textbox| textbox.seq());
        boxes.iter().map(|textbox| textbox.id()).collect()
    };
    library.edit(
        cards,
        Selected::Nothing,
        Edit::AddConnection {
            from: (boxes[0], BoxSide::Right),
            to: (boxes[1], BoxSide::Left),
        },
        now,
    );
    library.trash_space(trashed, now);
    library.trash_space(gone, now);
    library
        .delete_space_for_good(gone, now)
        .expect("a note in the Trash goes for good");
    library.open_space(cards, now);
    boxes.len() - 1
}

fn seed_drawing<P: Persist>(library: &mut Library<P>) -> ((usize, usize), usize) {
    let id = library.create_space(Layout::Canvas, Timestamp::now());
    library.rename_space(id, "Drawing tools", Timestamp::now());
    let kinds = [ShapeKind::Rectangle, ShapeKind::Diamond, ShapeKind::Ellipse];
    let fills = [Fill::None, Fill::Hatch, Fill::Cross, Fill::Solid];
    let dashes = [Dash::Solid, Dash::Dashed, Dash::Dotted];
    let roughs = [Rough::None, Rough::Some, Rough::Full];
    let colors = [
        InkColor::Ink,
        InkColor::Tint(Tint::Tag(TagColor::Blue)),
        InkColor::Tint(Tint::Tag(TagColor::Red)),
        InkColor::Custom([0x2a, 0x9d, 0x8f]),
    ];
    let mut first = vec![];
    for (row, kind) in kinds.into_iter().enumerate() {
        for (col, fill) in fills.into_iter().enumerate() {
            let look = Look {
                stroke: colors[col % colors.len()],
                fill,
                fill_color: colors[(col + 1) % colors.len()],
                width: InkWidth::ALL[row % 3],
                dash: dashes[col % dashes.len()],
                rough: roughs[row % roughs.len()],
                round: col % 2 == 1,
                opacity: if col == 3 { 60 } else { 100 },
                gradient: None,
            };
            let origin = [60. + col as f32 * 220., 80. + row as f32 * 170.];
            let shape = add_shape(library, id, kind, origin, [170., 120.], look);
            if col == 0 {
                first.push(shape);
            }
        }
    }
    library.edit(
        id,
        Selected::Nothing,
        Edit::AddBox {
            origin: [1000., 120.],
            text: "A text box".into(),
            kind: BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        Timestamp::now(),
    );
    let textbox = library
        .document(id)
        .expect("a Canvas Space has a document")
        .boxes()
        .next()
        .expect("the box was added")
        .id();
    let arrow = |at: EndAt, head: Head| End { at, head };
    let anchor = InkAnchor::Canvas { origin: [0., 0.] };
    let lines = [
        (
            arrow(
                EndAt::Shape {
                    shape: first[0],
                    side: BoxSide::Bottom,
                },
                Head::None,
            ),
            arrow(
                EndAt::Shape {
                    shape: first[1],
                    side: BoxSide::Top,
                },
                Head::Arrow,
            ),
            LineStyle::Straight,
        ),
        (
            arrow(
                EndAt::Shape {
                    shape: first[1],
                    side: BoxSide::Bottom,
                },
                Head::None,
            ),
            arrow(
                EndAt::Shape {
                    shape: first[2],
                    side: BoxSide::Top,
                },
                Head::Arrow,
            ),
            LineStyle::Curve,
        ),
        (
            arrow(
                EndAt::Shape {
                    shape: first[0],
                    side: BoxSide::Right,
                },
                Head::Arrow,
            ),
            arrow(
                EndAt::Box {
                    textbox,
                    side: BoxSide::Left,
                },
                Head::Arrow,
            ),
            LineStyle::Elbow,
        ),
        (
            arrow(EndAt::Free { at: [60., 620.] }, Head::None),
            arrow(EndAt::Free { at: [420., 680.] }, Head::Arrow),
            LineStyle::Straight,
        ),
    ];
    for (from, to, line) in lines {
        let new = NewLine {
            anchor,
            from,
            to,
            line,
            look: Look::default(),
            bend: None,
        };
        library.edit(id, Selected::Nothing, Edit::AddLine(new), Timestamp::now());
    }
    // The three shapes of the last row move as one.
    let group: Vec<ShapeId> = library
        .document(id)
        .expect("a Canvas Space has a document")
        .shapes()
        .filter(|shape| shape.at() == [0., 0.] && shape.anchor() != anchor)
        .filter(|shape| match shape.anchor() {
            InkAnchor::Canvas { origin } => origin[1] > 400. && origin[0] < 400.,
            _ => false,
        })
        .map(|shape| shape.id())
        .collect();
    library.edit(
        id,
        Selected::Nothing,
        Edit::GroupObjects {
            objects: ObjectIds {
                shapes: group,
                ..ObjectIds::default()
            },
        },
        Timestamp::now(),
    );
    let canvas = {
        let document = library.document(id).expect("a Canvas Space has a document");
        (document.shapes().len(), document.connections().len())
    };

    let page = library.create_space(Layout::Pages, Timestamp::now());
    library.rename_space(page, "Drawing on a page", Timestamp::now());
    let document = library
        .document(page)
        .expect("a Pages Space has a document");
    let start = document.start().expect("a note page holds a block");
    let selection = Selection::caret(start);
    let range = document
        .range(start, start)
        .expect("the caret is in the note");
    library.edit(
        page,
        Selected::Text(selection),
        Edit::Insert {
            range,
            text: "A first paragraph with a shape on it.\nA second paragraph.\nA third one, longer than the others so it wraps across more than one row of the sheet when it is shown at the usual width of a note page.".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        Timestamp::now(),
    );
    let block = |library: &Library<P>, ix: usize| {
        library
            .document(page)
            .expect("a Pages Space has a document")
            .get(ix)
            .expect("the note holds three paragraphs")
            .id()
    };
    let spots = [
        (
            InkAnchor::Text {
                block: block(library, 0),
                at: 8,
            },
            ShapeKind::Ellipse,
            [-14., -12.],
            [90., 40.],
        ),
        (
            InkAnchor::Margin {
                block: block(library, 1),
                at: 0,
            },
            ShapeKind::Rectangle,
            [-60., -4.],
            [40., 30.],
        ),
    ];
    for (anchor, kind, at, size) in spots {
        let shape = NewShape {
            kind,
            anchor,
            at,
            size,
            angle: 0.,
            look: Look::default(),
            title: String::new(),
        };
        library.edit(
            page,
            Selected::Nothing,
            Edit::AddShape(shape),
            Timestamp::now(),
        );
    }
    let shapes = library
        .document(page)
        .expect("a Pages Space has a document")
        .shapes()
        .len();
    library.open_space(id, Timestamp::now());
    (canvas, shapes)
}

/// `--pdfs`: three PDF notes. "Seeded paper" links a 10-page file in
/// `<data-dir>/seed-files` with "transformer" on page 4, tagged `papers`
/// and starred. "Seeded handbook" keeps a copy of a 5-page file, stored by
/// its hash under `<data-dir>/pdfs`. "Seeded moved" links a file the seed
/// then deletes, so it shows File not found. Each one's text is indexed.
/// The paper carries marks not yet saved into its file: a red pen stroke
/// and an ellipse on its first page and a highlight over its heading, so
/// its tab and row show the dot.
fn seed_pdfs<P: Persist>(library: &mut Library<P>, dir: &Path) -> usize {
    let files = dir.join("seed-files");
    std::fs::create_dir_all(&files).expect("make the seed files folder");
    let now = Timestamp::now();
    let add = |library: &mut Library<P>,
               name: &str,
               pages: usize,
               word: Option<(&str, usize)>,
               kept: bool| {
        let lines: Vec<make_pdf::PageLines> = (1..=pages)
            .map(|n| make_pdf::sample_page(n, word.filter(|(_, at)| *at == n).map(|(w, _)| w)))
            .collect();
        let bytes = make_pdf::pdf(&lines);
        let path = files.join(format!("{name}.pdf"));
        std::fs::write(&path, &bytes).expect("write a seed PDF");
        let hash = flumen_store::hash_bytes(&bytes);
        if kept {
            flumen_store::PdfStore::new(dir.join("pdfs"))
                .put(hash, &bytes)
                .expect("keep a copy");
        }
        let seen = flumen_model::PdfSeen {
            path: path.to_string_lossy().into_owned(),
            hash,
            size: bytes.len() as u64,
            modified: None,
            pages: pages as u32,
        };
        let id = library.add_pdf(seen, kept, now).id();
        library.index_pdf_text(id, lines.iter().map(|page| page.join("\n")).collect());
        (id, path)
    };
    let (paper, _) = add(library, "Seeded paper", 10, Some(("transformer", 4)), false);
    library
        .tag_space(paper, &TagName::parse("papers").unwrap(), now)
        .expect("a PDF takes a tag");
    library
        .set_favorite(paper, true)
        .expect("a PDF takes a star");
    // Canvas units are 96/72 of a point, from the first page's corner.
    let k = 96. / 72.;
    library
        .edit(
            paper,
            flumen_model::Selected::Nothing,
            flumen_model::Edit::AddStroke {
                anchor: flumen_model::InkAnchor::Canvas {
                    origin: [72. * k, 420. * k],
                },
                width: flumen_model::InkWidth::Medium,
                color: flumen_model::InkColor::Red,
                points: (0..24)
                    .map(|n| [n as f32 * 12., (n as f32 * 0.6).sin() * 14.])
                    .collect(),
            },
            now,
        )
        .expect("a stroke draws on a PDF's page");
    library
        .edit(
            paper,
            flumen_model::Selected::Nothing,
            flumen_model::Edit::AddShape(flumen_model::NewShape {
                kind: flumen_model::ShapeKind::Ellipse,
                anchor: flumen_model::InkAnchor::Canvas {
                    origin: [380. * k, 400. * k],
                },
                at: [0., 0.],
                size: [160. * k, 70. * k],
                angle: 0.,
                look: flumen_model::Look {
                    stroke: flumen_model::InkColor::Blue,
                    ..flumen_model::Look::default()
                },
                title: String::new(),
            }),
            now,
        )
        .expect("an ellipse draws on a PDF's page");
    let heading = flumen_model::Markup::new(
        0,
        flumen_model::MarkupKind::Highlight,
        flumen_model::MarkupKind::Highlight.default_color(),
        vec![[72., 62., 196., 78.]],
        "Page 1 of the sample".into(),
    )
    .expect("a highlight over the heading");
    library.add_markups(paper, vec![heading]);
    add(library, "Seeded handbook", 5, None, true);
    let (_, moved) = add(library, "Seeded moved", 3, None, false);
    std::fs::remove_file(moved).expect("move the file away");
    library.close_space();
    3
}

/// The folder each cluster's notes are filed in, in `TREE_CLUSTERS` order.
const TREE_FOLDERS: [&str; 12] = [
    "Projects/Flumen",
    "Projects/Flumen/MCP",
    "School/Thesis",
    "Research/AI",
    "Projects/2D game",
    "School/Biology",
    "Home",
    "Home/Travel",
    "Reading",
    "Work",
    "Home/Fitness",
    "Home/Recipes",
];

/// Topic clusters as an assistant tags notes: the tags every note of the
/// cluster carries, the ones some carry, and titles.
const TREE_CLUSTERS: [(&[&str], &[&str], &[&str]); 12] = [
    (
        &["focus"],
        &["perf", "ui", "mcp", "bugs", "release"],
        &[
            "Notes bar redesign",
            "Startup time",
            "Tab strip polish",
            "Board scrollbar",
            "Search ranking",
            "Installer size",
        ],
    ),
    (
        &["focus", "mcp"],
        &["ai", "tools"],
        &[
            "MCP board tools",
            "MCP image limits",
            "MCP undo",
            "Tag suggestions",
            "Rate limits",
        ],
    ),
    (
        &["thesis"],
        &["ml", "writing", "experiments", "related-work"],
        &[
            "Run 12 results",
            "Chapter 3 outline",
            "Baseline sweep",
            "Advisor meeting",
            "Ablation plan",
        ],
    ),
    (
        &["ai"],
        &["llm", "agents", "evals", "papers"],
        &[
            "Paper: tool use",
            "Agent memory designs",
            "Eval contamination",
            "Long context notes",
            "RLHF overview",
        ],
    ),
    (
        &["2dgame"],
        &["leveldesign", "art", "audio", "physics"],
        &[
            "World 1-1 layout",
            "Jump feel",
            "Tileset palette",
            "Boss arena",
            "Checkpoint spacing",
        ],
    ),
    (
        &["bio"],
        &["flashcards", "exam", "genetics", "cells"],
        &[
            "Deck: cell signalling",
            "Deck: immune system",
            "Krebs cycle",
            "Mendel recap",
            "Lab methods",
        ],
    ),
    (
        &["home"],
        &["garden", "repairs", "budget"],
        &[
            "Tomato beds",
            "Fix the sink",
            "Monthly budget",
            "Paint the hall",
            "Compost",
        ],
    ),
    (
        &["travel"],
        &["lisbon", "japan", "packing"],
        &[
            "Lisbon plan",
            "Kyoto days",
            "Packing list",
            "Rail passes",
            "Food to try",
        ],
    ),
    (
        &["reading-list"],
        &["fiction", "history", "essays"],
        &[
            "Book: Dune",
            "Book: SPQR",
            "Essays to read",
            "Quotes",
            "Library holds",
        ],
    ),
    (
        &["work"],
        &["meetings", "hiring", "roadmap", "oncall"],
        &[
            "Weekly sync",
            "Interview loop",
            "Q3 roadmap",
            "Oncall handoff",
            "1:1 notes",
        ],
    ),
    (
        &["fitness"],
        &["running", "strength"],
        &["5k plan", "Leg day", "Mobility", "Race log", "Shoes"],
    ),
    (
        &["recipes"],
        &["baking", "quick"],
        &[
            "Sourdough",
            "Weeknight pasta",
            "Banana bread",
            "Curry base",
            "Soup stock",
        ],
    ),
];
const TREE_STATUS: [&str; 6] = ["todo", "done", "idea", "plan", "draft", "reading"];

fn seed_tree<P: Persist>(library: &mut Library<P>, n: usize) {
    let mut rng = fastrand::Rng::with_seed(20_261_124);
    let start = Timestamp::now().as_millis() - n as i64 * 3_600_000;
    for k in 0..n {
        let now = Timestamp::from_millis(start + k as i64 * 3_600_000);
        // Bigger clusters first, as a few topics hold most notes.
        let c = ((rng.f32().powf(1.6) * TREE_CLUSTERS.len() as f32) as usize)
            .min(TREE_CLUSTERS.len() - 1);
        let (always, some, titles) = TREE_CLUSTERS[c];
        let title = format!("{} {}", titles[rng.usize(0..titles.len())], k + 1);
        let space = library.create_space(Layout::Pages, now);
        type_into(
            library,
            space,
            &format!("{title}\nWritten while working on it."),
            now,
        );
        library.rename_space(space, &title, now);
        let mut tags: Vec<&str> = always.to_vec();
        for _ in 0..rng.usize(0..=2) {
            let tag = some[rng.usize(0..some.len())];
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        if rng.f32() < 0.45 {
            tags.push(TREE_STATUS[rng.usize(0..TREE_STATUS.len())]);
        }
        if rng.usize(0..20) == 0 {
            tags.clear();
        }
        for tag in tags {
            library
                .tag_space(space, &TagName::parse(tag).unwrap(), now)
                .expect("a note takes a tag");
        }
        // A fifth stay at the top level, waiting to be filed.
        if rng.usize(0..5) > 0 {
            let folder = library
                .ensure_folder_path(TREE_FOLDERS[c], now)
                .expect("a folder path");
            library
                .set_space_folder(space, folder)
                .expect("a note takes a folder");
        }
    }
}

fn seed_notes<P: Persist>(library: &mut Library<P>) -> usize {
    let first = Timestamp::now().as_millis() - 60 * 60_000;
    let at = |k: i64| Timestamp::from_millis(first + k * 60_000);
    let tag = |library: &mut Library<P>, space, name: &str, k| {
        library
            .tag_space(space, &TagName::parse(name).unwrap(), at(k))
            .expect("an active note takes a tag")
    };
    let plan = library.create_space(Layout::Pages, at(1));
    type_into(
        library,
        plan,
        "Trip to Lisbon\nBook the flights\nFind a hotel",
        at(1),
    );
    library.rename_space(plan, "Lisbon plan", at(2));
    let travel = tag(library, plan, "travel", 3);
    let _ = library.set_tag_color(travel, Some(flumen_model::TagColor::Teal));
    tag(library, plan, "home", 4);
    library
        .set_favorite(plan, true)
        .expect("an active note takes a star");

    let board = library.create_space(Layout::Canvas, at(5));
    library.edit(
        board,
        Selected::Nothing,
        Edit::AddBox {
            origin: [80., 80.],
            text: "Project board".into(),
            kind: BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        at(5),
    );
    tag(library, board, "work", 6);

    let reading = library.create_space(Layout::Pages, at(7));
    type_into(library, reading, "Books to read\nThe Overstory", at(7));
    tag(library, reading, "home", 8);

    let linked = library.create_space(Layout::Pages, at(9));
    type_into(library, linked, "Quarterly report", at(9));
    tag(library, linked, "work", 10);
    if let Some(task) = library.add_task("Send the report", None, at(11)) {
        library.link_task(task, linked);
        library.set_estimate(task, Estimate::from_minutes(40), at(11));
    }
    // Two repeating tasks, one on a fixed day and one that counts from the
    // last time it was done, which was yesterday.
    let today = Day::from_days(Timestamp::now().as_millis().div_euclid(86_400_000) as i32);
    let monday = (0..7)
        .map(|n| today.plus(n))
        .find(|day| day.weekday() == Weekday::Monday)
        .unwrap_or(today);
    let weekly = Rule::new(1, Unit::Weeks(Weekdays::of(Weekday::Monday)));
    if let (Some(task), Some(rule)) = (
        library.add_task("Write the weekly report", Some(monday), at(11)),
        weekly,
    ) {
        library.set_repeat(task, Repeat::new(rule, RepeatFrom::Due), at(11));
        library.set_estimate(task, Estimate::from_minutes(90), at(11));
    }
    if let (Some(task), Some(rule)) = (
        library.add_task("Water the plants", Some(today.plus(-1)), at(11)),
        Rule::new(3, Unit::Days),
    ) {
        library.set_repeat(task, Repeat::new(rule, RepeatFrom::Finish), at(11));
        library.complete_repeat(task, today.plus(-1), at(11));
    }

    library.save_scratch("Call the dentist", at(12));
    library.save_scratch("Idea: a shelf for the hall\nmeasure the wall first", at(13));

    let old = library.create_space(Layout::Pages, at(14));
    type_into(library, old, "Old draft", at(14));
    library.trash_space(old, at(15));

    let ideas = library.create_space(Layout::Canvas, at(16));
    library.rename_space(ideas, "Ideas", at(17));
    seed_calendar(library, today, at(18));
    // No note stays open, so the app starts on a new scratch note.
    library.close_space();
    8
}

/// An `.ics` calendar with events around `today`, as if it was just read.
/// Its link is a closed port on this computer, so the app's next read of
/// it fails at once and never reaches the network, and the events stay.
fn seed_calendar<P: Persist>(library: &mut Library<P>, today: Day, now: Timestamp) {
    let date = |day: Day| {
        let (y, m, d) = day.civil();
        format!("{y:04}{m:02}{d:02}")
    };
    let (t, t1, t2, t7) = (
        date(today),
        date(today.plus(1)),
        date(today.plus(2)),
        date(today.plus(7)),
    );
    let feed = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Flumen//Seed//EN\r\nX-WR-CALNAME:Team\r\n\
         BEGIN:VEVENT\r\nUID:standup@seed\r\nSUMMARY:Stand-up\r\nDTSTART:{t}T093000\r\nDTEND:{t}T094500\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:review@seed\r\nSUMMARY:Weekly review\r\nDTSTART:{t}T160000\r\nDTEND:{t}T170000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE:{t7}T160000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:late@seed\r\nSUMMARY:Release call\r\nDTSTART:{t}T233000\r\nDURATION:PT1H\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:offsite@seed\r\nSUMMARY:Team offsite\r\nDTSTART;VALUE=DATE:{t1}\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:dentist@seed\r\nSUMMARY:Dentist\r\nDTSTART:{t2}T140000\r\nDTEND:{t2}T143000\r\nEND:VEVENT\r\n\
         END:VCALENDAR\r\n"
    );
    if let Ok(calendar) = library.subscribe_ics("http://127.0.0.1:9/team.ics", now) {
        library.calendar_read(
            calendar,
            flumen_model::CalendarRead {
                name: Some("Team".into()),
                token: None,
                full: true,
                entries: vec![(String::new(), Some(feed))],
            },
            now,
        );
    }
}

struct SeededImages {
    bytes: usize,
    files: usize,
    pages: usize,
    boxes: usize,
}

fn pages_width(image: &Image) -> f32 {
    let (w, h) = (
        image.size.width.get() as f32,
        image.size.height.get() as f32,
    );
    w * (SHEET_TEXT[0] / w).min(SHEET_TEXT[1] / h).min(1.)
}

fn seed_images<P: Persist>(library: &mut Library<P>, images: &Path, n: usize) -> SeededImages {
    let store = ImageStore::new(images.to_path_buf());
    let files = sample_images::cycle_files(n);
    let stored: Vec<Image> = files
        .iter()
        .map(|bytes| store.put(bytes).expect("store a generated image"))
        .collect();

    let pages = library.create_space(Layout::Pages, Timestamp::now());
    library.rename_space(pages, "Images", Timestamp::now());
    let edit = |library: &mut Library<P>, make: &dyn Fn(TextRange) -> Edit| {
        let end = library.document(pages).unwrap().end().unwrap();
        let range = library.document(pages).unwrap().range(end, end).unwrap();
        library
            .edit(
                pages,
                Selection::caret(end).into(),
                make(range),
                Timestamp::now(),
            )
            .expect("each step changes the document");
    };
    let paragraph = |library: &mut Library<P>, text: String| {
        edit(library, &|range| Edit::Insert {
            range,
            text: text.clone(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        });
    };
    for (k, image) in stored.iter().enumerate() {
        paragraph(library, format!("Image {} of {n}.", k + 1));
        edit(library, &|range| Edit::Break { range });
        edit(library, &|range| Edit::AddImages {
            images: vec![NewImage {
                image: *image,
                width: pages_width(image),
            }],
            at: ImageAt::Text(range),
        });
    }
    paragraph(library, "That is every image.".to_owned());

    let board = library.create_space(Layout::Canvas, Timestamp::now());
    library.rename_space(board, "Image board", Timestamp::now());
    let widths: Vec<f32> = stored
        .iter()
        .map(|image| (image.size.width.get() as f32).min(CANVAS_NEW_IMAGE))
        .collect();
    let mut origins = Vec::with_capacity(n);
    let mut y = IMAGE_GRID_ORIGIN[1];
    for row in stored
        .chunks(IMAGE_COLUMNS)
        .zip(widths.chunks(IMAGE_COLUMNS))
    {
        let mut tallest = 0f32;
        for (column, (image, width)) in row.0.iter().zip(row.1).enumerate() {
            origins.push([IMAGE_GRID_ORIGIN[0] + column as f32 * IMAGE_COLUMN_STEP, y]);
            tallest = tallest.max(width * image.size.aspect());
        }
        y += tallest + IMAGE_ROW_GAP;
    }
    let new: Vec<NewImage> = stored
        .iter()
        .zip(&widths)
        .map(|(image, width)| NewImage {
            image: *image,
            width: *width,
        })
        .collect();
    library
        .edit(
            board,
            Selected::Nothing,
            Edit::AddImages {
                images: new,
                at: ImageAt::Canvas(origins),
            },
            Timestamp::now(),
        )
        .expect("the images land on the canvas");

    let count = |space: SpaceId| {
        library
            .document(space)
            .expect("the Space has a document")
            .iter()
            .filter(|(block, _)| block.kind().is_image())
            .count()
    };
    let distinct: HashSet<_> = stored.iter().map(|image| image.hash).collect();
    assert_eq!(distinct.len(), n, "every image has its own hash");
    SeededImages {
        bytes: files.iter().map(Vec::len).sum(),
        files: distinct.len(),
        pages: count(pages),
        boxes: count(board),
    }
}

fn write_image_files(out: &Path) {
    use sample_images::{Content, Spec};
    std::fs::create_dir_all(out).expect("create the folder");
    let files = [
        (
            "photo.jpg",
            Spec::new(ImageFormat::Jpeg, 4000, 3000, Content::Photo),
            101,
        ),
        (
            "shot.png",
            Spec::new(ImageFormat::Png, 1920, 1080, Content::Graphic),
            102,
        ),
        (
            "tall.png",
            Spec::new(ImageFormat::Png, 300, 1200, Content::Graphic),
            103,
        ),
        (
            "anim.gif",
            Spec::new(ImageFormat::Gif, 320, 240, Content::Graphic),
            104,
        ),
        (
            "pic.webp",
            Spec::new(ImageFormat::WebP, 800, 600, Content::Graphic),
            105,
        ),
        (
            "bitmap.bmp",
            Spec::new(ImageFormat::Bmp, 640, 480, Content::Graphic),
            106,
        ),
    ];
    for (name, spec, seed) in files {
        let bytes = sample_images::encode(spec, seed);
        let path = out.join(name);
        std::fs::write(&path, &bytes).expect("write a sample image");
        println!("{}\t{:x}", path.display(), Sha256::digest(&bytes));
    }
    std::fs::write(
        out.join("notes.txt"),
        "Not an image: a drop or a paste of this file adds nothing.\n",
    )
    .expect("write the text file");
}

/// The 12 points of a closed ellipse around (`x`, `y`), ending on the
/// first.
fn ellipse(x: f32, y: f32, rx: f32, ry: f32) -> Vec<[f32; 2]> {
    (0..STROKE_POINTS)
        .map(|i| {
            let angle = TAU * (i % (STROKE_POINTS - 1)) as f32 / (STROKE_POINTS - 1) as f32;
            [x + rx * angle.cos(), y + ry * angle.sin()]
        })
        .collect()
}

/// `boxes` boxes at random places in `CANVAS_AREA`, box `k` with `1 + k % 4`
/// blocks of 40 to 200 characters, typed as a box is: its first text adds
/// it, and each later block is a line break, a kind, and pasted text.
fn write_canvas<P: Persist>(library: &mut Library<P>, space: SpaceId, boxes: usize) {
    let mut rng = fastrand::Rng::with_seed(4);
    let edit = |library: &mut Library<P>, at: &Selected, make: &dyn Fn(TextRange) -> Edit| {
        let caret = at.text().expect("typing leaves a caret").head;
        let range = library
            .document(space)
            .and_then(|doc| doc.range(caret, caret))
            .expect("the caret is in the canvas");
        library
            .edit(space, at.clone(), make(range), Timestamp::now())
            .expect("each step changes the canvas")
    };
    for k in 0..boxes {
        let width = BOX_WIDTHS[k % BOX_WIDTHS.len()];
        let origin = [
            (rng.f32() * (CANVAS_AREA[0] - width)).round(),
            (rng.f32() * CANVAS_AREA[1]).round(),
        ];
        let chars = 40 + rng.usize(0..160);
        let first = sample::sentence(&mut rng, chars);
        let mut at = library
            .edit(
                space,
                Selected::Nothing,
                Edit::AddBox {
                    origin,
                    text: first,
                    kind: BlockKind::Paragraph,
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Paste,
                },
                Timestamp::now(),
            )
            .expect("a box with its first text");
        let caret = at.text().expect("a new box has a caret").head;
        let id = library
            .document(space)
            .and_then(|doc| doc.block(caret.block)?.textbox())
            .expect("the caret is in the new box");
        at = library
            .edit(
                space,
                at,
                Edit::ResizeBox {
                    id,
                    width,
                    height: None,
                },
                Timestamp::now(),
            )
            .expect("a resize of the new box");
        let mut previous: Option<BlockKind> = None;
        for b in 0..1 + k % 4 {
            let kind = BOX_KINDS[(k + b) % BOX_KINDS.len()];
            if let Some(previous) = previous {
                let enters = if previous.is_code() { 2 } else { 1 };
                for _ in 0..enters {
                    at = edit(library, &at, &|range| Edit::Break { range });
                }
            }
            at = edit(library, &at, &|range| Edit::SetKind { range, kind });
            if previous.is_some() {
                let chars = 40 + rng.usize(0..160);
                let text = sample::sentence(&mut rng, chars);
                at = edit(library, &at, &|range| Edit::Insert {
                    range,
                    text: text.clone(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Paste,
                });
            }
            previous = Some(kind);
        }
    }
}

/// Stroke `k` circles a character of block `k * blocks / n` when `k` is
/// even, and sits at a random place in `CANVAS_AREA` when it is odd.
fn draw_canvas_strokes<P: Persist>(library: &mut Library<P>, space: SpaceId, n: usize) {
    let mut rng = fastrand::Rng::with_seed(5);
    let document = library
        .document(space)
        .expect("a Canvas Space has a document");
    let blocks: Vec<(flumen_model::BlockId, Vec<u32>)> = document
        .iter()
        .map(|(block, _)| {
            let chars = block.text().char_indices().map(|(i, _)| i as u32).collect();
            (block.id(), chars)
        })
        .filter(|(_, chars): &(_, Vec<u32>)| !chars.is_empty())
        .collect();
    for k in 0..n {
        let anchor = if k % 2 == 0 && !blocks.is_empty() {
            let (block, chars) = &blocks[k * blocks.len() / n];
            InkAnchor::Text {
                block: *block,
                at: chars[(k * 7919) % chars.len()],
            }
        } else {
            InkAnchor::Canvas {
                origin: [
                    (rng.f32() * CANVAS_AREA[0]).round(),
                    (rng.f32() * CANVAS_AREA[1]).round(),
                ],
            }
        };
        let edit = Edit::AddStroke {
            anchor,
            width: InkWidth::Medium,
            color: InkColor::Ink,
            points: ellipse(5., 13., 12. + (k % 5) as f32, 11.),
        };
        library
            .edit(space, Selected::Nothing, edit, Timestamp::now())
            .expect("a stroke on a canvas");
    }
}

/// `n` canvas strokes, stroke `k` a flat ellipse in column `k % 40`, row
/// `k / 40` of a grid that starts 20 units right of and below the origin.
fn draw_dense_canvas<P: Persist>(library: &mut Library<P>, space: SpaceId, n: usize) {
    for k in 0..n {
        let origin = [
            20. + DENSE_STEP[0] * (k % DENSE_COLUMNS) as f32,
            20. + DENSE_STEP[1] * (k / DENSE_COLUMNS) as f32,
        ];
        let edit = Edit::AddStroke {
            anchor: InkAnchor::Canvas { origin },
            width: InkWidth::Medium,
            color: InkColor::Ink,
            points: ellipse(0., 0., 7., 3.5),
        };
        library
            .edit(space, Selected::Nothing, edit, Timestamp::now())
            .expect("a stroke on a canvas");
    }
}

/// `n` strokes anchored in the margin beside the document's first row,
/// stroke `k` a flat 12-point ellipse in column `k % 40`, row `k / 40` of a
/// grid that starts 50 units left of the text and 4 below the row's top.
fn draw_dense_sheet<P: Persist>(library: &mut Library<P>, space: SpaceId, n: usize) {
    let document = library
        .document(space)
        .expect("a Pages Space has a document");
    let start = document.start().expect("a Pages document holds a block");
    let first = start.block;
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
            .edit(
                space,
                Selection::caret(start).into(),
                edit,
                Timestamp::now(),
            )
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
    let blocks: Vec<(flumen_model::BlockId, Vec<u32>)> = document
        .iter()
        .map(|(block, _)| {
            let chars = block.text().char_indices().map(|(i, _)| i as u32).collect();
            (block.id(), chars)
        })
        .filter(|(_, chars): &(_, Vec<u32>)| !chars.is_empty())
        .collect();
    let start = document.start().expect("a Pages document holds a block");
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
            .edit(
                space,
                Selection::caret(start).into(),
                edit,
                Timestamp::now(),
            )
            .expect("a stroke on a real character");
    }
}

const MINUTE_MS: i64 = 60_000;
/// One seeded session starts every half hour, two sessions per task.
const SESSION_EVERY_MS: i64 = 15 * MINUTE_MS;

struct Seeded {
    lines: usize,
    dated: usize,
    done: usize,
    links: usize,
    sessions: usize,
}

/// See `--tasks` in the module comment. `first` is when the first session
/// starts, and every record is made with times from there on.
fn seed_tasks<P: Persist>(library: &mut Library<P>, n: usize, first: Timestamp) -> Seeded {
    let at = |ms: i64| Timestamp::from_millis(first.as_millis() + ms);
    let space = library.create_space(Layout::Pages, at(0));
    library.rename_space(space, &format!("{n} tasks"), at(0));
    let others: Vec<SpaceId> = (1..=5)
        .map(|k| {
            let id = library.create_space(Layout::Pages, at(k));
            library.rename_space(id, &format!("Linked Space {k}"), at(k));
            id
        })
        .collect();
    let mut seeded = Seeded {
        lines: n / 10,
        dated: 0,
        done: 0,
        links: 0,
        sessions: n / 2,
    };
    for k in 0..seeded.lines {
        let now = at(10 + k as i64);
        let edit = |library: &mut Library<P>, make: &dyn Fn(TextRange) -> Edit| {
            let end = library.document(space).unwrap().end().unwrap();
            let range = library.document(space).unwrap().range(end, end).unwrap();
            library
                .edit(space, Selection::caret(end).into(), make(range), now)
                .expect("each step changes the document");
        };
        if k > 0 {
            edit(library, &|range| Edit::Break { range });
        }
        edit(library, &|range| Edit::SetKind {
            range,
            kind: BlockKind::Check { done: false },
        });
        edit(library, &|range| Edit::Insert {
            range,
            text: format!("Tracked line {k}"),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        });
        let end = library.document(space).unwrap().end().unwrap();
        let task = library
            .promote_line(space, end.block, now)
            .expect("a checklist line");
        seeded.links += 1;
        if k % 3 == 0 {
            library.set_task_done(task, true, now).unwrap();
            seeded.done += 1;
        }
    }
    let today = Day::from_days((Timestamp::now().as_millis() / (24 * 60 * MINUTE_MS)) as i32);
    let mut typed: Vec<TaskId> = vec![];
    for k in seeded.lines..n {
        let now = at(10 + k as i64);
        let due = match k % 4 {
            0 => None,
            1 => Some(today.plus(-1 - (k % 5) as i32)),
            2 => Some(today),
            _ => Some(today.plus(1 + (k % 14) as i32)),
        };
        seeded.dated += usize::from(due.is_some());
        let task = library
            .add_task(&format!("Seeded task {k}"), due, now)
            .expect("a title");
        if k % 2 == 0 {
            library.link_task(task, others[k % others.len()]);
            seeded.links += 1;
        }
        if k % 7 == 0 {
            library.set_task_done(task, true, now).unwrap();
            seeded.done += 1;
        }
        typed.push(task);
    }
    for s in 0..seeded.sessions {
        let start = s as i64 * 2 * SESSION_EVERY_MS + MINUTE_MS;
        let task = typed[s % typed.len()];
        let _ = library.focus_on_task(task, at(start));
        seeded.links += library.task_spaces(task).len();
        if s % 3 == 2 {
            let _ = library.stop_timer(at(start + 10 * MINUTE_MS));
        } else {
            let _ = library.tick(at(start + 25 * MINUTE_MS));
            let _ = library.stop_timer(at(start + 26 * MINUTE_MS));
        }
    }
    seeded
}

/// Common words first, so the skewed draw in `Vocabulary::word` picks them
/// most.
const COMMON: &[&str] = &[
    "the",
    "and",
    "a",
    "to",
    "of",
    "in",
    "for",
    "on",
    "with",
    "notes",
    "plan",
    "week",
    "meeting",
    "draft",
    "ideas",
    "project",
    "review",
    "call",
    "email",
    "budget",
    "report",
    "garden",
    "groceries",
    "travel",
    "book",
    "reading",
    "list",
    "café",
    "naïve",
    "über",
    "señor",
    "Ålesund",
    "résumé",
    "crème",
    "façade",
    "jalapeño",
    "Zürich",
    "focus",
    "paper",
    "margin",
    "thought",
    "design",
    "sketch",
    "launch",
    "team",
    "client",
    "invoice",
    "recipe",
    "workout",
    "morning",
    "evening",
    "summary",
    "question",
    "answer",
    "follow",
    "up",
    "next",
    "steps",
    "goals",
    "quarter",
    "release",
    "bug",
    "fix",
    "test",
    "deploy",
    "server",
    "music",
    "film",
    "photo",
    "holiday",
    "birthday",
    "gift",
    "house",
    "kitchen",
    "school",
    "class",
    "lecture",
    "chapter",
    "essay",
    "outline",
    "research",
    "data",
    "chart",
    "metric",
    "sprint",
    "retro",
    "standup",
    "interview",
    "hiring",
    "contract",
    "lease",
    "doctor",
    "dentist",
    "pharmacy",
    "bank",
    "taxes",
    "insurance",
    "car",
    "bike",
    "train",
    "flight",
    "hotel",
    "museum",
    "park",
    "漢字",
    "日本語",
    "中文",
    "😀",
];

const SYLLABLES: &[&str] = &[
    "ka", "lo", "mi", "ne", "ru", "sa", "ti", "vo", "pe", "dra", "gle", "mon", "tar", "ber", "fin",
    "gor", "hal", "jen", "kis", "lum", "nor", "pra", "quil", "ros", "sel", "tun", "ver", "wex",
    "yal", "zin",
];

const TAGS: &[&str] = &[
    "Work",
    "Home",
    "Reading",
    "Études",
    "Ideas",
    "Travel",
    "Health",
    "Money",
    "Family",
    "Garden",
    "Music",
    "Writing",
    "Research",
    "Client",
    "Archive",
    "Someday",
    "Urgent",
    "Learn",
    "Recipes",
    "Fitness",
    "Side project",
    "Q3",
    "Q4",
    "Café",
];

const LIBRARY_KINDS: [BlockKind; 9] = [
    BlockKind::Paragraph,
    BlockKind::Paragraph,
    BlockKind::Heading(HeadingLevel::Two),
    BlockKind::Heading(HeadingLevel::Three),
    BlockKind::Bulleted,
    BlockKind::Numbered,
    BlockKind::Check { done: false },
    BlockKind::Check { done: true },
    BlockKind::Code(flumen_model::CodeLang::Plain),
];

struct Vocabulary {
    words: Vec<String>,
}

impl Vocabulary {
    /// The common words, then made-up words of two or three syllables until
    /// there are `size`.
    fn new(rng: &mut fastrand::Rng, size: usize) -> Vocabulary {
        let mut words: Vec<String> = COMMON.iter().map(|w| w.to_string()).collect();
        let mut seen: HashSet<String> = words.iter().cloned().collect();
        while words.len() < size {
            let word: String = (0..rng.usize(2..=3))
                .map(|_| SYLLABLES[rng.usize(0..SYLLABLES.len())])
                .collect();
            if seen.insert(word.clone()) {
                words.push(word);
            }
        }
        Vocabulary { words }
    }

    /// Word `k` with weight falling off about as `1 / k`, so the first few
    /// dozen fill most of the text and the rest appear a few times each.
    fn word(&self, rng: &mut fastrand::Rng) -> &str {
        let k = (self.words.len() as f64).powf(rng.f64()) as usize - 1;
        &self.words[k.min(self.words.len() - 1)]
    }

    fn text(&self, rng: &mut fastrand::Rng, words: usize) -> String {
        (0..words)
            .map(|_| self.word(rng))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn title(&self, rng: &mut fastrand::Rng) -> String {
        let count = rng.usize(1..=4);
        let text = self.text(rng, count);
        let mut chars = text.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => text,
        }
    }

    fn block_text(&self, rng: &mut fastrand::Rng, kind: BlockKind) -> String {
        match kind {
            BlockKind::Heading(_) => self.title(rng),
            BlockKind::Check { .. } => {
                let count = rng.usize(2..=8);
                self.text(rng, count)
            }
            BlockKind::Code(_) => {
                let lines = rng.usize(1..=4);
                (0..lines)
                    .map(|_| {
                        let name = self.word(rng).to_owned();
                        let call = self.word(rng).to_owned();
                        format!("let {name} = {call}({});", rng.u32(0..100))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            _ => {
                let count = rng.usize(4..=40);
                self.text(rng, count)
            }
        }
    }
}

#[derive(Default)]
struct SeededLibrary {
    canvases: usize,
    trashed: usize,
    starred: usize,
    untitled: usize,
    blocks: usize,
    words: usize,
    tasks: usize,
    promoted: usize,
    deleted: usize,
}

/// Joins the canvas's boxes with `total` connections, `on_hub` of them on its
/// newest box and the rest between pairs a fixed sequence picks, each leaving
/// and entering at the sides that face each other.
fn link_canvas<P: Persist>(library: &mut Library<P>, id: SpaceId, total: usize, on_hub: usize) {
    let mut ordered: Vec<(u64, BoxId, [f32; 2])> = library
        .document(id)
        .expect("a Canvas Space has a document")
        .boxes()
        .map(|textbox| (textbox.seq(), textbox.id(), textbox.origin()))
        .collect();
    ordered.sort_by_key(|(seq, ..)| *seq);
    let boxes: Vec<(BoxId, [f32; 2])> = ordered.into_iter().map(|(_, id, at)| (id, at)).collect();
    let mut rng = fastrand::Rng::with_seed(12);
    for k in 0..total {
        let others = boxes.len() - 1;
        let (a, b) = if k < on_hub {
            (others, k)
        } else {
            let a = rng.usize(0..others);
            (a, (a + rng.usize(1..others)) % others)
        };
        let (from, to) = (boxes[a], boxes[b]);
        let (dx, dy) = (to.1[0] - from.1[0], to.1[1] - from.1[1]);
        let (out, back) = if dx.abs() >= dy.abs() {
            match dx >= 0. {
                true => (BoxSide::Right, BoxSide::Left),
                false => (BoxSide::Left, BoxSide::Right),
            }
        } else {
            match dy >= 0. {
                true => (BoxSide::Bottom, BoxSide::Top),
                false => (BoxSide::Top, BoxSide::Bottom),
            }
        };
        library.edit(
            id,
            Selected::Nothing,
            Edit::AddConnection {
                from: (from.0, out),
                to: (to.0, back),
            },
            Timestamp::now(),
        );
    }
}

/// See `--library` in the module comment.
fn seed_library<P: Persist>(library: &mut Library<P>, n: usize) -> SeededLibrary {
    let mut rng = fastrand::Rng::with_seed(9);
    let vocabulary = Vocabulary::new(&mut rng, 3_000);
    let tags: Vec<TagName> = TAGS.iter().map(|t| TagName::parse(t).unwrap()).collect();
    let start = Timestamp::now().as_millis() - 4 * n as i64 * 60_000;
    let at = |k: usize| Timestamp::from_millis(start + k as i64 * 60_000);
    let mut seeded = SeededLibrary::default();
    let mut lines: Vec<(SpaceId, BlockId)> = vec![];
    let mut spaces = vec![];
    for k in 0..n {
        let now = at(k);
        let layout = if k % 3 == 2 {
            seeded.canvases += 1;
            Layout::Canvas
        } else {
            Layout::Pages
        };
        let space = library.create_space(layout, now);
        spaces.push(space);
        if k % 15 == 14 {
            seeded.untitled += 1;
        } else {
            let title = vocabulary.title(&mut rng);
            library.rename_space(space, &title, now);
        }
        let blocks = match layout {
            Layout::Pages => fill_pages(library, space, &vocabulary, &mut rng, now),
            Layout::Canvas => fill_canvas(library, space, &vocabulary, &mut rng, now),
            Layout::Pdf => unreachable!("only note pages and note spaces are filled"),
        };

        lines.extend(
            blocks
                .iter()
                .filter(|(_, kind)| matches!(kind, BlockKind::Check { .. }))
                .map(|(block, _)| (space, *block)),
        );
        seeded.blocks += blocks.len();
        for _ in 0..rng.usize(0..=3) {
            let tag = &tags[rng.usize(0..tags.len())];
            library
                .tag_space(space, tag, now)
                .expect("a Space takes tags");
        }
        if k % 9 == 0 {
            library
                .set_favorite(space, true)
                .expect("a Space takes a star");
            seeded.starred += 1;
        }
    }
    let mut words = HashSet::new();
    for document in spaces.iter().filter_map(|s| library.document(*s)) {
        for (block, _) in document.iter() {
            words.extend(
                block
                    .text()
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|word| !word.is_empty())
                    .map(str::to_lowercase),
            );
        }
    }
    seeded.words = words.len();

    let promote = (2 * n / 10).min(lines.len());
    let step = (lines.len() / promote.max(1)).max(1);
    for (k, (space, block)) in lines.iter().step_by(step).take(promote).enumerate() {
        library
            .promote_line(*space, *block, at(n + k))
            .expect("a checklist line");
        seeded.promoted += 1;
    }
    for k in seeded.promoted..2 * n {
        let now = at(n + k);
        let count = rng.usize(2..=6);
        let title = vocabulary.text(&mut rng, count);
        let task = library.add_task(&title, None, now).expect("a title");
        if k % 30 == 0 {
            library.delete_task(task, now);
            seeded.deleted += 1;
        }
    }
    seeded.tasks = 2 * n;
    for (k, space) in spaces.iter().enumerate() {
        if k % 40 == 39 {
            library.trash_space(*space, at(3 * n + k));
            seeded.trashed += 1;
        }
    }
    seeded
}

/// 20 to 40 blocks of mixed kinds in a Pages document, each added as Enter,
/// a kind, and a paste would.
fn fill_pages<P: Persist>(
    library: &mut Library<P>,
    space: SpaceId,
    vocabulary: &Vocabulary,
    rng: &mut fastrand::Rng,
    now: Timestamp,
) -> Vec<(BlockId, BlockKind)> {
    let edit = |library: &mut Library<P>, make: &dyn Fn(TextRange) -> Edit| {
        let end = library.document(space).unwrap().end().unwrap();
        let range = library.document(space).unwrap().range(end, end).unwrap();
        library
            .edit(space, Selection::caret(end).into(), make(range), now)
            .expect("each step changes the document");
    };
    let mut blocks: Vec<(BlockId, BlockKind)> = vec![];
    for _ in 0..rng.usize(20..=40) {
        let kind = LIBRARY_KINDS[rng.usize(0..LIBRARY_KINDS.len())];
        if let Some((_, previous)) = blocks.last() {
            let enters = if previous.is_code() { 2 } else { 1 };
            for _ in 0..enters {
                edit(library, &|range| Edit::Break { range });
            }
        }
        let end = library.document(space).unwrap().end().unwrap();
        let current = library
            .document(space)
            .unwrap()
            .block(end.block)
            .unwrap()
            .kind();
        if current != kind {
            edit(library, &|range| sample::kind_edit(current, kind, range));
        }
        let text = vocabulary.block_text(rng, kind);
        edit(library, &|range| Edit::Insert {
            range,
            text: text.clone(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        });
        let end = library.document(space).unwrap().end().unwrap();
        blocks.push((end.block, kind));
    }
    blocks
}

/// See `--export` in the module comment. Returns its blocks and strokes.
fn seed_export<P: Persist>(library: &mut Library<P>, images: &Path) -> (usize, usize) {
    let now = Timestamp::now();
    let earlier = Timestamp::from_millis(now.as_millis() - 1_000);
    let png = sample_images::cycle_files(1).remove(0);
    let image = ImageStore::new(images.to_path_buf())
        .put(&png)
        .expect("store the export image");

    let canvas = library.create_space(Layout::Canvas, earlier);
    library.rename_space(canvas, "Exported Canvas", earlier);
    let canvas_blocks = seed_export_canvas(library, canvas, image, earlier);

    let pages = library.create_space(Layout::Pages, now);
    library.rename_space(pages, "Exported Pages", now);
    let pages_blocks = seed_export_pages(library, pages, image, now);
    (pages_blocks + canvas_blocks, 4_000 + 2)
}

fn seed_export_pages<P: Persist>(
    library: &mut Library<P>,
    space: SpaceId,
    image: Image,
    now: Timestamp,
) -> usize {
    let edit = |library: &mut Library<P>, make: &dyn Fn(TextRange) -> Edit| {
        let end = library.document(space).unwrap().end().unwrap();
        let range = library.document(space).unwrap().range(end, end).unwrap();
        library
            .edit(space, Selection::caret(end).into(), make(range), now)
            .expect("each step changes the document");
    };
    let mut previous: Option<BlockKind> = None;
    let mut add = |library: &mut Library<P>, kind: BlockKind, text: &str| -> BlockId {
        if let Some(previous) = previous {
            let enters = if previous.is_multiline() { 2 } else { 1 };
            for _ in 0..enters {
                edit(library, &|range| Edit::Break { range });
            }
        }
        let end = library.document(space).unwrap().end().unwrap();
        let current = library
            .document(space)
            .unwrap()
            .block(end.block)
            .unwrap()
            .kind();
        if current != kind {
            edit(library, &|range| Edit::SetKind { range, kind });
        }
        // A new card already holds its answer line, and the end is in it, so
        // the question goes at the card's start.
        let answer = match text.split_once('\n') {
            Some((question, answer)) if kind == BlockKind::Card => {
                let start = flumen_model::Point {
                    block: end.block,
                    offset: 0,
                };
                let document = library.document(space).unwrap();
                let range = document.range(start, start).unwrap();
                let insert = Edit::Insert {
                    range,
                    text: question.to_owned(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Paste,
                };
                library
                    .edit(space, Selection::caret(start).into(), insert, now)
                    .expect("the question goes in");
                answer
            }
            _ => text,
        };
        edit(library, &|range| Edit::Insert {
            range,
            text: answer.to_owned(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        });
        previous = Some(kind);
        library.document(space).unwrap().end().unwrap().block
    };

    let heading = add(
        library,
        BlockKind::Heading(HeadingLevel::One),
        "Export Checklist",
    );
    let paragraph = add(
        library,
        BlockKind::Paragraph,
        "The quick brown fox jumps over the lazy dog.",
    );
    add(library, BlockKind::Check { done: false }, "Buy milk");
    let done = add(library, BlockKind::Check { done: false }, "Ship the build");
    edit(library, &|_| Edit::ToggleDone { block: done });
    let card = add(library, BlockKind::Card, "What is two plus two?\nFour");
    add(
        library,
        BlockKind::Code(CodeLang::Rust),
        "fn main() {\n    println!(\"exported\");\n}",
    );
    add(library, BlockKind::Paragraph, "A picture follows.");
    edit(library, &|range| Edit::Break { range });
    edit(library, &|range| Edit::AddImages {
        images: vec![NewImage {
            image,
            width: pages_width(&image),
        }],
        at: ImageAt::Text(range),
    });
    add(library, BlockKind::Paragraph, "A closing note.");

    let start = library.document(space).unwrap().start().unwrap();
    let stroke = |library: &mut Library<P>, anchor: InkAnchor, points: Vec<[f32; 2]>| {
        library
            .edit(
                space,
                Selection::caret(start).into(),
                Edit::AddStroke {
                    anchor,
                    width: InkWidth::Medium,
                    color: InkColor::Ink,
                    points,
                },
                now,
            )
            .expect("a stroke on a page block");
    };
    stroke(
        library,
        InkAnchor::Text {
            block: paragraph,
            at: 4,
        },
        ellipse(5., 13., 16., 11.),
    );
    stroke(
        library,
        InkAnchor::Text { block: card, at: 0 },
        ellipse(5., 13., 20., 11.),
    );
    stroke(
        library,
        InkAnchor::Margin {
            block: heading,
            at: 0,
        },
        ellipse(-40., 13., 14., 10.),
    );

    library.document(space).unwrap().iter().len()
}

fn seed_export_canvas<P: Persist>(
    library: &mut Library<P>,
    space: SpaceId,
    image: Image,
    now: Timestamp,
) -> usize {
    let edit_at = |library: &mut Library<P>, at: &Selected, make: &dyn Fn(TextRange) -> Edit| {
        let caret = at.text().expect("typing leaves a caret").head;
        let range = library
            .document(space)
            .and_then(|doc| doc.range(caret, caret))
            .expect("the caret is in the canvas");
        library
            .edit(space, at.clone(), make(range), now)
            .expect("each step changes the canvas")
    };
    let insert = |library: &mut Library<P>, at: &Selected, text: &str| {
        edit_at(library, at, &|range| Edit::Insert {
            range,
            text: text.to_owned(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        })
    };

    let mut at = library
        .edit(
            space,
            Selected::Nothing,
            Edit::AddBox {
                origin: [80., 80.],
                text: "Canvas notes for export".into(),
                kind: BlockKind::Paragraph,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            now,
        )
        .expect("the first box");
    let paragraph = at.text().expect("a new box has a caret").head.block;
    let textbox = library
        .document(space)
        .and_then(|doc| doc.block(paragraph)?.textbox())
        .expect("the caret is in the new box");
    at = library
        .edit(
            space,
            at,
            Edit::ResizeBox {
                id: textbox,
                width: 360.,
                height: None,
            },
            now,
        )
        .expect("a resize of the new box");
    at = edit_at(library, &at, &|range| Edit::Break { range });
    at = edit_at(library, &at, &|range| Edit::SetKind {
        range,
        kind: BlockKind::Check { done: false },
    });
    edit_at(library, &at, &|range| Edit::Insert {
        range,
        text: "Canvas checklist".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    });

    at = library
        .edit(
            space,
            Selected::Nothing,
            Edit::AddBox {
                origin: [520., 80.],
                text: "What is a canvas?".into(),
                kind: BlockKind::Paragraph,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            now,
        )
        .expect("the card's box");
    at = edit_at(library, &at, &|range| Edit::SetKind {
        range,
        kind: BlockKind::Card,
    });
    at = edit_at(library, &at, &|range| Edit::Break { range });
    edit_at(library, &at, &|range| Edit::Insert {
        range,
        text: "A board of boxes.".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    });

    at = library
        .edit(
            space,
            Selected::Nothing,
            Edit::AddBox {
                origin: [80., 380.],
                text: "fn main() {}".into(),
                kind: BlockKind::Paragraph,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            now,
        )
        .expect("the code's box");
    at = edit_at(library, &at, &|range| Edit::SetKind {
        range,
        kind: BlockKind::Code(CodeLang::Rust),
    });
    insert(library, &at, "\nlet x = 1;");

    library
        .edit(
            space,
            Selected::Nothing,
            Edit::AddImages {
                images: vec![NewImage { image, width: 320. }],
                at: ImageAt::Canvas(vec![[560., 420.]]),
            },
            now,
        )
        .expect("the image's box");

    let stroke = |library: &mut Library<P>, anchor: InkAnchor, points: Vec<[f32; 2]>| {
        library
            .edit(
                space,
                Selected::Nothing,
                Edit::AddStroke {
                    anchor,
                    width: InkWidth::Medium,
                    color: InkColor::Ink,
                    points,
                },
                now,
            )
            .expect("a stroke on the canvas");
    };
    stroke(
        library,
        InkAnchor::Text {
            block: paragraph,
            at: 7,
        },
        ellipse(5., 13., 16., 11.),
    );
    stroke(
        library,
        InkAnchor::Canvas {
            origin: [40., 300.],
        },
        ellipse(5., 13., 24., 11.),
    );
    for k in 0..4_000 {
        let origin = [20. + 18. * (k % 40) as f32, 20. + 8. * (k / 40) as f32];
        stroke(
            library,
            InkAnchor::Canvas { origin },
            ellipse(0., 0., 7., 3.5),
        );
    }

    library.document(space).unwrap().iter().len()
}

/// The blocks `--cards` writes, each added as Enter, a kind, and a paste
/// would. A card or a code block is left with a second Enter on its empty
/// last line.
/// `--tables`: a note page "Tables" with a table of three columns and four
/// rows under a header, its columns aligned left, centre, and right, one
/// cell long enough to wrap, then lines enough that a second table crosses
/// the first page break; and a note space "Table space" with a table in a
/// box. Returns the page.
fn seed_tables<P: Persist>(library: &mut Library<P>) -> SpaceId {
    let now = Timestamp::now();
    let page = library.create_space(Layout::Pages, now);
    library.rename_space(page, "Tables", now);
    let edit = |library: &mut Library<P>, make: &dyn Fn(TextRange) -> Edit| {
        let end = library.document(page).unwrap().end().unwrap();
        let range = library.document(page).unwrap().range(end, end).unwrap();
        library
            .edit(page, Selection::caret(end).into(), make(range), now)
            .expect("each step changes the page");
    };
    let paste = |library: &mut Library<P>, text: &str| {
        edit(library, &|range| Edit::Insert {
            range,
            text: text.to_owned(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        });
    };
    let enter = |library: &mut Library<P>| edit(library, &|range| Edit::Break { range });
    paste(
        library,
        "A table with a header, aligned columns, and a cell that wraps.",
    );
    enter(library);
    paste(
        library,
        "| Item | Qty | Price |\n|:---|:---:|---:|\n| Tea | 2 | 4.50 |\n\
         | A long name for a coffee blend from the hills above the lake, roasted dark and slow, that needs more than one line to show | 1 | 12.00 |\n\
         | **Milk** | 10 | 0.99 |",
    );
    enter(library);
    for n in 1..=19 {
        paste(
            library,
            &format!("Line {n} of the text between the two tables."),
        );
        enter(library);
    }
    let mut rows = String::from("| Day | Plan |\n|---|---|\n");
    for day in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] {
        rows.push_str(&format!("| {day} | Rest, read, and write a little |\n"));
    }
    paste(library, rows.trim_end());
    enter(library);
    paste(library, "After the tables.");

    let space = library.create_space(Layout::Canvas, now);
    library.rename_space(space, "Table space", now);
    library
        .edit(
            space,
            Selected::Nothing,
            Edit::AddBox {
                origin: [80., 80.],
                text: "Name\tRole\nAda\tEngineer\nGrace\tRear admiral".into(),
                kind: BlockKind::Table(flumen_model::Table::new(2, true)),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            now,
        )
        .expect("a box with a table");
    page
}

fn seed_cards<P: Persist>(library: &mut Library<P>, space: SpaceId, n: usize) {
    let now = Timestamp::now();
    let mut blocks = vec![(
        BlockKind::Heading(HeadingLevel::One),
        "Flashcards".to_owned(),
    )];
    for k in 1..=n {
        if k % 3 == 1 {
            blocks.push((BlockKind::Paragraph, format!("Notes before question {k}.")));
        }
        blocks.push((BlockKind::Card, format!("Question {k}\nAnswer {k}")));
    }
    for (lang, _, _) in CodeLang::ALL {
        blocks.push((BlockKind::Code(lang), code_sample(lang).to_owned()));
    }
    let edit = |library: &mut Library<P>, make: &dyn Fn(TextRange) -> Edit| {
        let end = library.document(space).unwrap().end().unwrap();
        let range = library.document(space).unwrap().range(end, end).unwrap();
        library
            .edit(space, Selection::caret(end).into(), make(range), now)
            .expect("each step changes the document");
    };
    let mut previous: Option<BlockKind> = None;
    for (kind, text) in blocks {
        if let Some(previous) = previous {
            let enters = if previous.is_multiline() { 2 } else { 1 };
            for _ in 0..enters {
                edit(library, &|range| Edit::Break { range });
            }
        }
        let end = library.document(space).unwrap().end().unwrap();
        let current = library.document(space).unwrap().block(end.block).unwrap();
        if current.kind() != kind {
            edit(library, &|range| Edit::SetKind { range, kind });
        }
        // A new card already holds its answer line, and the end is in it,
        // so the question goes at the card's start, as typing there puts
        // it, and only the answer at the end.
        if kind == BlockKind::Card
            && let Some((question, answer)) = text.split_once('\n')
        {
            let start = flumen_model::Point {
                block: end.block,
                offset: 0,
            };
            let range = library
                .document(space)
                .unwrap()
                .range(start, start)
                .unwrap();
            library
                .edit(
                    space,
                    Selection::caret(start).into(),
                    Edit::Insert {
                        range,
                        text: question.to_owned(),
                        marks: MarkSet::EMPTY,
                        by: InsertBy::Paste,
                    },
                    now,
                )
                .expect("the question goes in");
            edit(library, &|range| Edit::Insert {
                range,
                text: answer.to_owned(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            });
            previous = Some(kind);
            continue;
        }
        edit(library, &|range| Edit::Insert {
            range,
            text: text.clone(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        });
        previous = Some(kind);
    }
}

/// A few lines of `lang` that hold its keywords, strings, comments, and
/// most of its other token classes, for `--cards`.
fn code_sample(lang: CodeLang) -> &'static str {
    match lang {
        CodeLang::Plain => "Plain text keeps\nits one colour.",
        CodeLang::Rust => {
            "// Greets the reader.\nfn main() {\n    let name = \"Ada\";\n    println!(\"Hello, {name}! {}\", 42);\n}"
        }
        CodeLang::Python => {
            "# Count the words.\ndef count(text, limit=10):\n    words = text.split()\n    return min(len(words), limit)\n\nprint(count(\"one two\"))"
        }
        CodeLang::JavaScript => {
            "// Doubles each number.\nconst double = (xs) => xs.map((x) => x * 2);\nfunction greet(name) {\n  return \"Hello, \" + name;\n}"
        }
        CodeLang::TypeScript => {
            "// A point on the plane.\ninterface Point {\n  x: number;\n  y: number;\n}\nconst origin: Point = { x: 0, y: 0 };\nconst label: string = \"origin\";"
        }
        CodeLang::C => {
            "#include <stdio.h>\n/* Print a greeting. */\nint main(void) {\n    printf(\"Hello, %d\\n\", 42);\n    return 0;\n}"
        }
        CodeLang::Cpp => {
            "#include <string>\n// A named thing.\nclass Thing {\npublic:\n    std::string name = \"box\";\n    int size() const { return 3; }\n};"
        }
        CodeLang::CSharp => {
            "// Say hello.\npublic class Greeter {\n    private int count = 0;\n    public string Greet(string name) {\n        return \"Hello, \" + name;\n    }\n}"
        }
        CodeLang::Go => {
            "package main\n\nimport \"fmt\"\n\n// Sum adds the numbers.\nfunc Sum(xs []int) int {\n\ttotal := 0\n\tfor _, x := range xs {\n\t\ttotal += x\n\t}\n\treturn total\n}"
        }
        CodeLang::Java => {
            "// A counter that starts at zero.\npublic class Counter {\n    private int count = 0;\n    public String show() {\n        return \"count \" + String.valueOf(count);\n    }\n}"
        }
        CodeLang::Json => {
            "{\n  \"name\": \"flumen\",\n  \"version\": 10,\n  \"private\": true,\n  \"tags\": [\"notes\", null]\n}"
        }
        CodeLang::Sql => {
            "-- Recent open tasks.\nSELECT title, COUNT(*) AS n\nFROM task\nWHERE done = 0 AND title LIKE 'call%'\nGROUP BY title;"
        }
        CodeLang::Shell => {
            "# Back up the notes.\nfor f in *.md; do\n  cp \"$f\" \"backup/$f\"\ndone\necho \"copied\" && exit 0"
        }
        CodeLang::Html => {
            "<!-- The page's header. -->\n<header class=\"top\">\n  <h1 id=\"title\">Flumen</h1>\n</header>"
        }
        CodeLang::Css => {
            "/* Cards stack on narrow screens. */\n@media (max-width: 600px) {\n  .card { margin: 0 auto; color: #333; }\n}\nh1 { font-family: \"Inter\", sans-serif; }"
        }
    }
}

/// 6 to 12 boxes of one to four blocks of mixed kinds, at random places in
/// `CANVAS_AREA`.
fn fill_canvas<P: Persist>(
    library: &mut Library<P>,
    space: SpaceId,
    vocabulary: &Vocabulary,
    rng: &mut fastrand::Rng,
    now: Timestamp,
) -> Vec<(BlockId, BlockKind)> {
    let edit = |library: &mut Library<P>, at: &Selected, make: &dyn Fn(TextRange) -> Edit| {
        let caret = at.text().expect("typing leaves a caret").head;
        let range = library
            .document(space)
            .and_then(|doc| doc.range(caret, caret))
            .expect("the caret is in the canvas");
        library
            .edit(space, at.clone(), make(range), now)
            .expect("each step changes the canvas")
    };
    let mut blocks: Vec<(BlockId, BlockKind)> = vec![];
    for _ in 0..rng.usize(6..=12) {
        let origin = [
            (rng.f32() * (CANVAS_AREA[0] - 400.)).round(),
            (rng.f32() * CANVAS_AREA[1]).round(),
        ];
        let count = rng.usize(4..=20);
        let mut at = library
            .edit(
                space,
                Selected::Nothing,
                Edit::AddBox {
                    origin,
                    text: vocabulary.text(rng, count),
                    kind: BlockKind::Paragraph,
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Paste,
                },
                now,
            )
            .expect("a box with its first text");
        let mut previous = BlockKind::Paragraph;
        blocks.push((at.text().unwrap().head.block, previous));
        for _ in 1..rng.usize(1..=4) {
            let kind = LIBRARY_KINDS[rng.usize(0..LIBRARY_KINDS.len())];
            let enters = if previous.is_code() { 2 } else { 1 };
            for _ in 0..enters {
                at = edit(library, &at, &|range| Edit::Break { range });
            }
            let caret = at.text().unwrap().head;
            let current = library
                .document(space)
                .unwrap()
                .block(caret.block)
                .unwrap()
                .kind();
            if current != kind {
                at = edit(library, &at, &|range| {
                    sample::kind_edit(current, kind, range)
                });
            }
            let text = vocabulary.block_text(rng, kind);
            at = edit(library, &at, &|range| Edit::Insert {
                range,
                text: text.clone(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            });
            blocks.push((at.text().unwrap().head.block, kind));
            previous = kind;
        }
    }
    blocks
}
