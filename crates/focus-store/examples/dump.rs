//! Prints every active Space's document in a canonical form, so two dumps
//! compare with a plain diff. Block ids and keys are left out, and a stroke
//! names its block by index. Strokes follow the blocks in paint order, one
//! line each:
//!
//! stroke <seq> text|margin <block index> <at> <width> <color> <points> <x>,<y>
//! stroke <seq> canvas <origin x>,<origin y> <width> <color> <points> <x>,<y>
//!
//! Pages Spaces come first, so a folder without a Canvas Space dumps as it
//! did before canvases. A Canvas Space's header ends in `canvas`, then its
//! saved view, if any, and each box before its blocks:
//!
//! view <x>,<y> <zoom>
//! box <seq> <x>,<y> <width>
//!
//! Tasks, sessions, and links follow, by Space title, with no ids, then the
//! timer and the prefs when they differ from a new file's:
//!
//! task open|done|deleted <title> due <date>|- line joined|left <space>|- links [<space> ...]
//! session <mode> open|completed|stopped <worked>ms task <title>|- links [<space> ...]
//! timer <mode> idle|running <phase> banked <ms>ms|paused ...|waiting <phase> cycle <n> picks <title>|- [<space> ...]
//! prefs <focus>/<short>/<long> every <n> countdown <min> sound on|off notify on|off
//!
//! The time each load took goes to stderr.
//!
//! cargo run --release -p focus-store --example dump -- <data-dir>

#[path = "../tests/support/block_on.rs"]
mod block_on;

use std::path::PathBuf;
use std::time::Instant;

use focus_model::{
    Block, BlockKind, Day, Document, Ending, HeadingLevel, InkAnchor, InkColor, InkWidth, Layout,
    LinkFrom, Mark, Mode, Phase, Picks, Prefs, Snapshot, Space, SpaceId, State, Stroke,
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
    let in_text = |name, block| {
        let ix = document
            .index_of(block)
            .expect("a loaded stroke's block is in its document");
        format!("{name} {ix}")
    };
    let anchor = match stroke.anchor() {
        InkAnchor::Text { block, at } => format!("{} {at}", in_text("text", block)),
        InkAnchor::Margin { block, at } => format!("{} {at}", in_text("margin", block)),
        InkAnchor::Canvas { origin: [x, y] } => format!("canvas {x},{y}"),
    };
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
        "stroke {} {anchor} {width} {color} {} {x},{y}",
        stroke.seq(),
        stroke.points().len()
    )
}

/// The blocks, each box's header before its run.
fn print_blocks(document: &Document) {
    let mut shown = None;
    for (block, _) in document.iter() {
        if let Some(id) = block.textbox()
            && shown != Some(id)
        {
            let textbox = document.textbox(id).expect("a block's box is loaded");
            let [x, y] = textbox.origin();
            println!("box {} {x},{y} {}", textbox.seq(), textbox.width());
            shown = Some(id);
        }
        println!("{}", line(block));
    }
}

fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: dump <data-dir>");
        std::process::exit(2);
    };
    let (writer, snapshot) = focus_store::start(PathBuf::from(dir).join("focus.db"))
        .wait()
        .expect("open the data folder");
    let mut spaces: Vec<&Space> = snapshot.spaces.iter().filter(|s| s.is_active()).collect();
    spaces.sort_by_key(|s| (s.layout() == Layout::Canvas, s.created_at(), s.id()));
    for space in spaces {
        let began = Instant::now();
        let document =
            block_on(writer.load_document(space.id(), space.layout())).expect("load the document");
        eprintln!(
            "loaded {} blocks of {} in {:?}",
            document.iter().len(),
            space.id(),
            began.elapsed()
        );
        let title = space.title().map_or("Untitled", |t| t.as_str());
        match space.layout() {
            Layout::Pages => println!("space {:?}", title),
            Layout::Canvas => println!("space {:?} canvas", title),
        }
        if let Some(view) = document.view() {
            let [x, y] = view.corner();
            println!("view {x},{y} {}", view.zoom());
        }
        print_blocks(&document);
        let mut strokes: Vec<&Stroke> = document.strokes().collect();
        strokes.sort_by_key(|s| s.seq());
        for stroke in strokes {
            println!("{}", stroke_line(&document, stroke));
        }
    }
    print_focus(&snapshot);
}

fn day(day: Option<Day>) -> String {
    day.map_or("-".into(), |day| {
        let (y, m, d) = day.civil();
        format!("{y:04}-{m:02}-{d:02}")
    })
}

fn mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Pomodoro => "pomodoro",
        Mode::Stopwatch => "stopwatch",
        Mode::Countdown => "countdown",
    }
}

fn phase(phase: Phase) -> &'static str {
    match phase {
        Phase::Focus => "focus",
        Phase::ShortBreak => "short",
        Phase::LongBreak => "long",
    }
}

/// Tasks, then sessions, then the timer and prefs when they differ from a
/// new file's. A folder with none of them dumps as it did before tasks.
fn print_focus(snapshot: &Snapshot) {
    let title = |space: SpaceId| {
        snapshot
            .spaces
            .iter()
            .find(|s| s.id() == space)
            .map_or("missing".to_owned(), |s| {
                format!("{:?}", s.title().map_or("Untitled", |t| t.as_str()))
            })
    };
    let spaces = |from: LinkFrom| {
        let mut links: Vec<_> = snapshot.links.iter().filter(|l| l.from() == from).collect();
        links.sort_by_key(|l| l.id());
        let titles: Vec<String> = links.iter().map(|l| title(l.space())).collect();
        format!("[{}]", titles.join(" "))
    };
    for task in &snapshot.tasks {
        let state = match (task.deleted_at(), task.is_done()) {
            (Some(_), _) => "deleted",
            (None, true) => "done",
            (None, false) => "open",
        };
        let line = match task.line() {
            None => "-".to_owned(),
            Some(line) if line.joined() => format!("joined {}", title(line.space())),
            Some(line) => format!("left {}", title(line.space())),
        };
        println!(
            "task {state} {:?} due {} line {line} links {}",
            task.title(),
            day(task.due()),
            spaces(LinkFrom::Task(task.id()))
        );
    }
    for session in &snapshot.sessions {
        let ending = match session.ending() {
            None => "open",
            Some(Ending::Completed) => "completed",
            Some(Ending::Stopped) => "stopped",
        };
        let task = session
            .task()
            .and_then(|id| snapshot.tasks.iter().find(|t| t.id() == id))
            .map_or("-".to_owned(), |t| format!("{:?}", t.title()));
        println!(
            "session {} {ending} {}ms task {task} links {}",
            mode(session.mode()),
            session.worked_ms(),
            spaces(LinkFrom::Session(session.id()))
        );
    }
    let timer = &snapshot.timer;
    let unused = timer.state() == State::Idle
        && timer.mode() == Mode::Pomodoro
        && timer.done_in_cycle() == 0
        && *timer.picks() == Picks::default();
    if !unused {
        let state = match timer.state() {
            State::Idle => "idle".to_owned(),
            State::Running {
                interval,
                banked_ms,
                ..
            } => format!("running {} banked {banked_ms}ms", phase(interval.phase())),
            State::Paused {
                interval,
                banked_ms,
                ..
            } => format!("paused {} banked {banked_ms}ms", phase(interval.phase())),
            State::Waiting { next } => format!("waiting {}", phase(next)),
        };
        let task = timer
            .picks()
            .task()
            .and_then(|id| snapshot.tasks.iter().find(|t| t.id() == id))
            .map_or("-".to_owned(), |t| format!("{:?}", t.title()));
        let picked: Vec<String> = timer.picks().spaces().iter().map(|s| title(*s)).collect();
        println!(
            "timer {} {state} cycle {} picks {task} [{}]",
            mode(timer.mode()),
            timer.done_in_cycle(),
            picked.join(" ")
        );
    }
    let prefs = &snapshot.prefs;
    if *prefs != Prefs::default() {
        let on = |b: bool| if b { "on" } else { "off" };
        println!(
            "prefs {}/{}/{} every {} countdown {} sound {} notify {}",
            prefs.focus_min(),
            prefs.short_break_min(),
            prefs.long_break_min(),
            prefs.long_every(),
            prefs.countdown_min(),
            on(prefs.sound()),
            on(prefs.notify())
        );
    }
}
