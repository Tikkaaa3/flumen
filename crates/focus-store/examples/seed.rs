//! Fills a data folder for measurements.
//!
//! cargo run --release -p focus-store --example seed -- <data-dir> <count>
//! cargo run --release -p focus-store --example seed -- <data-dir> --document <pages> [--strokes <n>] [--dense-sheet <n>]
//! cargo run --release -p focus-store --example seed -- <data-dir> --canvas <boxes> [--strokes <n>]
//! cargo run --release -p focus-store --example seed -- <data-dir> --canvas-dense <n>
//! cargo run --release -p focus-store --example seed -- <data-dir> --tasks <n>
//! cargo run --release -p focus-store --example seed -- <data-dir> --inbox <n>
//! cargo run --release -p focus-store --example seed -- <data-dir> --damage-inbox
//! cargo run --release -p focus-store --example seed -- <data-dir> --forget-times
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
//! `--damage-inbox` gives every stored block of the Inbox marks that reach
//! past its text, so the Inbox's document no longer loads and the rest of
//! the file does. It needs an Inbox that holds a stored block.

#[path = "../tests/support/sample.rs"]
mod sample;

use std::f32::consts::TAU;
use std::path::PathBuf;
use std::time::Duration;

use focus_model::{
    BlockKind, CaptureFrom, Captured, Day, Edit, HeadingLevel, InkAnchor, InkColor, InkWidth,
    InsertBy, Layout, Library, MarkSet, Persist, Selected, Selection, SpaceId, TaskId, TextRange,
    Timestamp,
};

const STROKE_POINTS: usize = 12;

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
    BlockKind::Code,
    BlockKind::Paragraph,
    BlockKind::Check { done: true },
];

/// The dense sheet's grid: columns across the sheet, and the step between
/// strokes in page units.
const DENSE_COLUMNS: usize = 40;
const DENSE_STEP: [f32; 2] = [18., 8.];

fn usage() -> ! {
    eprintln!(
        "usage: seed <data-dir> <count>\n       seed <data-dir> --document <pages> [--strokes <n>] [--dense-sheet <n>]\n       seed <data-dir> --canvas <boxes> [--strokes <n>]\n       seed <data-dir> --canvas-dense <n>\n       seed <data-dir> --tasks <n>\n       seed <data-dir> --inbox <n>
       seed <data-dir> --damage-inbox
       seed <data-dir> --forget-times"
    );
    std::process::exit(2);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(dir), Some(what)) = (args.next(), args.next()) else {
        usage();
    };
    let path = PathBuf::from(dir).join("focus.db");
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
    let (writer, snapshot) = focus_store::start(path)
        .wait()
        .expect("open the data folder");
    let number = |arg: Option<String>| -> usize {
        arg.and_then(|n| n.parse().ok()).unwrap_or_else(|| usage())
    };

    if what == "--tasks" {
        let n = number(args.next());
        // Sessions are timed back from now, and the timer's time never runs
        // backward, so the library opens at the first of them.
        let first =
            Timestamp::from_millis(Timestamp::now().as_millis() - n as i64 * SESSION_EVERY_MS);
        let mut library = Library::open(snapshot, writer.clone(), first);
        let seeded = seed_tasks(&mut library, n, first);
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
            .edit(space, at, Edit::ResizeBox { id, width }, Timestamp::now())
            .expect("a resize of the new box");
        let mut previous = None;
        for b in 0..1 + k % 4 {
            let kind = BOX_KINDS[(k + b) % BOX_KINDS.len()];
            if let Some(previous) = previous {
                let enters = if previous == BlockKind::Code { 2 } else { 1 };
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
    let blocks: Vec<(focus_model::BlockId, Vec<u32>)> = document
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
    let blocks: Vec<(focus_model::BlockId, Vec<u32>)> = document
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
