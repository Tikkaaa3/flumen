//! Prints every active Space's document in a canonical form, so two dumps
//! compare with a plain diff. Block ids and keys are left out, and a stroke
//! names its block by index. Strokes follow the blocks in paint order, one
//! line each:
//!
//! stroke <seq> text|margin <block index> <at> <width> <color> <points> <x>,<y>
//! stroke <seq> canvas <origin x>,<origin y> <width> <color> <points> <x>,<y>
//!
//! An image block's kind names the first 12 hex digits of its file's hash,
//! its pixel size, and its own width on Pages or `box` on a canvas, where
//! it fits its box:
//!
//! image <hash> <w>x<h> own=<width>|box [] ""
//!
//! Pages Spaces come first, so a folder without a Canvas Space dumps as it
//! did before canvases. A Canvas Space's header ends in `canvas`, then its
//! saved view, if any, and each box before its blocks:
//!
//! view <x>,<y> <zoom>
//! box <seq> <x>,<y> <width>
//!
//! The Inbox comes after every other Space, and only when it holds a stored
//! block, so a folder whose Inbox was never used dumps as it did before the
//! Inbox. Its header counts its captures, and each of its blocks that has a
//! time ends in it:
//!
//! space "Inbox" inbox captures=<n>
//! p [] "Call the plumber" captured <ms>
//!
//! Tasks, sessions, and links follow, by Space title, with no ids, then the
//! timer and the prefs when they differ from a new file's:
//!
//! task open|done|deleted <title> due <date>|- line joined|left <space>|- links [<space> ...] [estimate <minutes>m] [repeat <rrule> from due|finish]
//! completion <title> day <date> due <date>
//! session <mode> open|completed|stopped <worked>ms task <title>|- links [<space> ...]
//! timer <mode> idle|running <phase> banked <ms>ms|paused ...|waiting <phase> cycle <n> picks <title>|- [<space> ...]
//! prefs <focus>/<short>/<long> every <n> countdown <min> sound on|off notify on|off
//!
//! The companion follows when it differs from a new file's, then where the
//! icon was dragged on each monitor, by monitor, the latest ending in `last`:
//!
//! companion on|off icon shown|hidden hotkey <hotkey>
//! icon-place "<monitor>" <x>,<y> [last]
//!
//! The time each load took goes to stderr.
//!
//! cargo run --release -p flumen-store --example dump -- <data-dir>

#[path = "../tests/support/block_on.rs"]
mod block_on;

use std::path::PathBuf;
use std::time::Instant;

use flumen_model::{
    Block, BlockKind, Companion, Day, Document, End, EndAt, Ending, HeadingLevel, ImageFit,
    InkAnchor, InkWidth, Layout, LinkFrom, Look, Mark, Mode, PenKind, Phase, Picks, Prefs,
    Snapshot, Space, SpaceId, State, Stroke, TaskId,
};

use block_on::block_on;

fn kind(kind: BlockKind) -> String {
    let name = match kind {
        BlockKind::Paragraph => "p",
        BlockKind::Heading(HeadingLevel::One) => "h1",
        BlockKind::Heading(HeadingLevel::Two) => "h2",
        BlockKind::Heading(HeadingLevel::Three) => "h3",
        BlockKind::Bulleted => "bullet",
        BlockKind::Numbered => "number",
        BlockKind::Check { done: false } => "check",
        BlockKind::Check { done: true } => "done",
        BlockKind::Card => "card",
        BlockKind::Quote => "quote",
        BlockKind::Divider => "divider",
        BlockKind::NoteCard { target } => return format!("note-card {target}"),
        BlockKind::LinkCard => "link-card",
        BlockKind::Code(lang) => return format!("code:{}", lang.key()),
        // `callout:tip`, with `-` after it while folded and the type's own
        // word after a `/` when a file wrote another.
        BlockKind::Callout(callout) => {
            let fold = if callout.folded { "-" } else { "" };
            let name = match callout.name {
                Some(name) => format!("/{}", name.as_str()),
                None => String::new(),
            };
            return format!("callout:{}{fold}{name}", callout.look.key());
        }
        // `table:3`, with `h` after it for a header row and the columns'
        // letters after a `/` when one is aligned.
        BlockKind::Table(table) => {
            let header = if table.header { "h" } else { "" };
            let align = table.align_key();
            let align = match align.chars().all(|c| c == '-') {
                true => String::new(),
                false => format!("/{align}"),
            };
            return format!("table:{}{header}{align}", table.cols());
        }
        BlockKind::Image { image, fit } => {
            let fit = match fit {
                ImageFit::Box => "box".to_owned(),
                ImageFit::Own(width) => format!("own={}", width.units()),
            };
            let size = image.size;
            return format!(
                "image {} {}x{} {fit}",
                &image.hash.to_hex()[..12],
                size.width,
                size.height
            );
        }
    };
    name.to_owned()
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
                Mark::Highlight => 'h',
                Mark::Strike => 's',
            };
            format!("{mark}{}-{}", span.start, span.end)
        })
        .chain(block.marks().links().iter().map(|link| match &link.target {
            flumen_model::LinkTarget::Web(url) => {
                format!("l{}-{}={}", link.start, link.end, url.as_str())
            }
            flumen_model::LinkTarget::Note(space) => {
                format!("n{}-{}={space}", link.start, link.end)
            }
        }))
        .collect();
    let depth = match block.depth() {
        0 => String::new(),
        depth => format!(" d{depth}"),
    };
    // A note card's last title and a link card's address, which only cards
    // have, so other lines read as they did.
    let aside = match block.aside() {
        "" => String::new(),
        aside => format!(" {aside:?}"),
    };
    format!(
        "{}{depth} [{}] {:?}{aside}",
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
    let color = stroke.color().key();
    let [x, y] = stroke.points()[0];
    let extra = match stroke.pen() {
        PenKind::Pen => String::new(),
        PenKind::Highlighter => format!(" highlighter opacity={}", stroke.opacity()),
    };
    format!(
        "stroke {} {anchor} {width} {color} {} {x},{y}{extra}",
        stroke.seq(),
        stroke.points().len()
    )
}

/// A shape's anchor as a stroke's prints, with where its block is.
fn anchor_line(document: &Document, anchor: InkAnchor) -> String {
    let in_text = |word: &str, block| {
        let ix = document
            .index_of(block)
            .expect("an anchor's block is loaded");
        format!("{word} {ix}")
    };
    match anchor {
        InkAnchor::Text { block, at } => format!("{} {at}", in_text("text", block)),
        InkAnchor::Margin { block, at } => format!("{} {at}", in_text("margin", block)),
        InkAnchor::Canvas { origin: [x, y] } => format!("canvas {x},{y}"),
    }
}

/// The look of a shape or a line, one word per setting.
fn look_line(look: Look) -> String {
    format!(
        "stroke={} fill={} fill-color={} width={} dash={} rough={} round={} opacity={}",
        look.stroke.key(),
        look.fill.key(),
        look.fill_color.key(),
        look.width.key(),
        look.dash.key(),
        look.rough.key(),
        look.round,
        look.opacity,
    )
}

/// Where a line's end sits.
fn end_line(document: &Document, end: End) -> String {
    let at = match end.at {
        EndAt::Box { textbox, side } => {
            let seq = document.textbox(textbox).map_or(0, |textbox| textbox.seq());
            format!("box:{seq}:{}", side.key())
        }
        EndAt::Shape { shape, side } => {
            let seq = document.shape(shape).map_or(0, |shape| shape.seq());
            format!("shape:{seq}:{}", side.key())
        }
        EndAt::Free { at: [x, y] } => format!("free:{x},{y}"),
    };
    format!("{at}:{}", end.head.key())
}

/// Each shape, by paint order, after everything else a note prints, so a
/// note with none dumps as it did before them.
fn print_shapes(document: &Document) {
    let mut shapes: Vec<_> = document.shapes().collect();
    shapes.sort_by_key(|shape| shape.seq());
    for shape in shapes {
        let ([x, y], [w, h]) = (shape.at(), shape.size());
        println!(
            "shape {} {} {} at={x},{y} size={w},{h} angle={} {} group={}",
            shape.seq(),
            shape.kind().key(),
            anchor_line(document, shape.anchor()),
            shape.angle(),
            look_line(shape.look()),
            shape.group().is_some(),
        );
    }
}

/// The blocks, each box's header before its run. `timed` adds each block's
/// time, which the Inbox always shows and any other Space only under
/// `--times`, so a dump of a file that never used the Inbox reads as it
/// did before blocks had a time.
fn print_blocks(document: &Document, timed: bool) {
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
        match block.created_at().filter(|_| timed) {
            Some(at) => println!("{} captured {}", line(block), at.as_millis()),
            None => println!("{}", line(block)),
        }
    }
}

/// Each box's border and each connection, by box seq, after everything else
/// a canvas prints, so a canvas with neither dumps as it did before them.
fn print_connections(document: &Document) {
    let mut boxes: Vec<_> = document.boxes().collect();
    boxes.sort_by_key(|textbox| textbox.seq());
    for textbox in &boxes {
        if let Some(border) = textbox.border() {
            println!("border {} {}", textbox.seq(), border.key());
        }
        // Only a box whose text isn't Pages' prints its look, so older
        // dumps compare.
        let text = textbox.text();
        if text != flumen_model::BoxText::default() {
            println!(
                "text {} {} {} {}",
                textbox.seq(),
                text.color.key(),
                text.size.key(),
                text.align.key()
            );
        }
        // Only a plain box prints its frame, since a card is the default.
        if textbox.frame() != flumen_model::BoxFrame::default() {
            println!("frame {} {}", textbox.seq(), textbox.frame().key());
        }
        // Only a box that keeps a least height prints it.
        if let Some(height) = textbox.min_height() {
            println!("height {} {}", textbox.seq(), height.round() as i64);
        }
    }
    let seq = |id| document.textbox(id).map_or(0, |textbox| textbox.seq());
    let mut connections: Vec<_> = document.connections().collect();
    connections.sort_by_key(|connection| connection.seq());
    for c in connections {
        let (from, to) = (c.from(), c.to());
        if let (Some(a), Some(b), Some(out), Some(back)) =
            (from.textbox(), to.textbox(), from.side(), to.side())
        {
            println!(
                "connection {} {}:{}:{} {}:{}:{} {} {:?}",
                c.seq(),
                seq(a),
                out.key(),
                from.head.key(),
                seq(b),
                back.key(),
                to.head.key(),
                c.tint().key(),
                c.label()
            );
        } else {
            // A bend shows only on a bent line, so older dumps compare.
            let bend = c
                .bend()
                .map_or(String::new(), |[x, y]| format!(" bend={x},{y}"));
            println!(
                "line {} {} {} {} {} {} group={}{bend}",
                c.seq(),
                c.line().key(),
                anchor_line(document, c.anchor()),
                end_line(document, from),
                end_line(document, to),
                look_line(c.look()),
                c.group().is_some(),
            );
        }
    }
}

fn print_strokes(document: &Document) {
    let mut strokes: Vec<&Stroke> = document.strokes().collect();
    strokes.sort_by_key(|s| s.seq());
    for stroke in strokes {
        println!("{}", stroke_line(document, stroke));
    }
}

/// What every line shows a Space as.
fn title(space: &Space) -> &str {
    if space.is_inbox() {
        "Inbox"
    } else {
        space.title().map_or("Untitled", |t| t.as_str())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (dir, every_time) = match (args.next(), args.next().as_deref()) {
        (Some(dir), None) => (dir, false),
        (Some(dir), Some("--times")) => (dir, true),
        _ => {
            eprintln!("usage: dump <data-dir> [--times]");
            std::process::exit(2);
        }
    };
    let (writer, mut snapshot) = flumen_store::start(PathBuf::from(dir).join("flumen.db"))
        .wait()
        .expect("open the data folder");
    let inbox = [
        snapshot.inbox_document.take(),
        snapshot.open_document.take(),
    ]
    .into_iter()
    .flatten()
    .find(|document| document.space() == SpaceId::INBOX);
    let mut spaces: Vec<&Space> = snapshot
        .spaces
        .iter()
        .filter(|s| s.is_active() && !s.is_inbox())
        .collect();
    spaces.sort_by_key(|s| (s.layout() == Layout::Canvas, s.created_at(), s.id()));
    for space in spaces {
        if space.layout() == Layout::Pdf {
            match snapshot.pdfs.iter().find(|pdf| pdf.space() == space.id()) {
                Some(pdf) => println!(
                    "space {:?} pdf pages={} kept={} size={} hash={} path={:?}",
                    title(space),
                    pdf.pages(),
                    pdf.is_kept(),
                    pdf.size(),
                    pdf.hash().to_hex(),
                    pdf.path()
                ),
                None => println!("space {:?} pdf with no file record", title(space)),
            }
            continue;
        }
        let began = Instant::now();
        let document =
            block_on(writer.load_document(space.id(), space.layout())).expect("load the document");
        eprintln!(
            "loaded {} blocks of {} in {:?}",
            document.iter().len(),
            space.id(),
            began.elapsed()
        );
        match space.layout() {
            Layout::Pages => println!("space {:?}", title(space)),
            Layout::Canvas => println!("space {:?} canvas", title(space)),
            Layout::Pdf => unreachable!("printed above"),
        }
        // Its other names and details, only when it has some, so the lines
        // scripts match for every other note stay as they were.
        for name in space.names() {
            println!("name {:?}", name.as_str());
        }
        for detail in space.details() {
            println!("detail {:?} {:?}", detail.key(), detail.value());
        }

        // Its cover, and how far down the picture its middle is.
        if let Some(cover) = space.cover() {
            println!("cover {}", cover.focus_units());
        }

        if let Some(view) = document.view() {
            let [x, y] = view.corner();
            println!("view {x},{y} {}", view.zoom());
        }
        print_blocks(&document, every_time);
        print_strokes(&document);
        print_shapes(&document);
        print_connections(&document);
    }
    match inbox {
        Some(document) if !document.is_untouched() => {
            println!("space \"Inbox\" inbox captures={}", document.captures());
            print_blocks(&document, true);
            print_strokes(&document);
        }
        Some(_) => {}
        None => eprintln!("the Inbox's document doesn't load"),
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
            .map_or("missing".to_owned(), |s| format!("{:?}", title(s)))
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
        let estimate = task
            .estimate()
            .map_or(String::new(), |e| format!(" estimate {}m", e.minutes()));
        let repeat = task.repeat().map_or(String::new(), |r| {
            format!(" repeat {} from {}", r.rule().rrule(), r.from().key())
        });
        println!(
            "task {state} {:?} due {} line {line} links {}{estimate}{repeat}",
            task.title(),
            day(task.due()),
            spaces(LinkFrom::Task(task.id()))
        );
    }
    // The folders, by path of names, with whether AI apps see them.
    let named = |id| snapshot.folders.iter().find(|f| f.id() == id);
    let mut folders: Vec<String> = (snapshot.folders.iter().filter(|f| f.deleted_at().is_none()))
        .map(|folder| {
            let mut path = folder.name().to_owned();
            let mut up = folder.parent().and_then(named);
            while let Some(above) = up {
                path = format!("{}/{path}", above.name());
                up = above.parent().and_then(named);
            }
            let shared = if folder.shared_with_ai() {
                " shared"
            } else {
                ""
            };
            format!("folder {path:?}{shared}")
        })
        .collect();
    folders.sort();
    for folder in folders {
        println!("{folder}");
    }
    // The board's columns as they stand, once someone has changed them.
    let mut columns: Vec<_> = snapshot.columns.iter().filter(|c| c.is_live()).collect();
    columns.sort_by(|a, b| a.ord().cmp(b.ord()));
    for column in columns {
        let done = if column.is_done() { " done" } else { "" };
        println!("column {:?}{done}", column.title());
        // Its cards from the top, with what only a card has.
        let mut cards: Vec<_> = (snapshot.tasks.iter().filter(|t| t.is_live()))
            .filter_map(|t| {
                t.card()
                    .filter(|c| c.column() == column.id())
                    .map(|c| (c, t))
            })
            .collect();
        cards.sort_by(|a, b| (a.0.ord(), a.1.id()).cmp(&(b.0.ord(), b.1.id())));
        for (_, task) in cards {
            let (checked, steps) = task.steps_done();
            println!(
                "card {:?} in {:?} colour {} steps {checked}/{steps} labels {} about {:?}",
                task.title(),
                column.title(),
                task.cover().map_or("-".to_owned(), |c| format!("{c:?}")),
                task.labels().len(),
                task.description()
            );
        }
    }
    for completion in &snapshot.completions {
        let task = snapshot.tasks.iter().find(|t| t.id() == completion.task());
        println!(
            "completion {:?} day {} due {}",
            task.map_or("?", |t| t.title()),
            day(Some(completion.day())),
            day(Some(completion.due()))
        );
    }
    for session in &snapshot.sessions {
        let ending = match session.ending() {
            None => "open",
            Some(Ending::Completed) => "completed",
            Some(Ending::Stopped) => "stopped",
        };
        let named = |id: TaskId| {
            snapshot
                .tasks
                .iter()
                .find(|t| t.id() == id)
                .map_or("?".to_owned(), |t| format!("{:?}", t.title()))
        };
        // One task reads as it always did, and several say each one's share.
        let task = match session.shares() {
            [] => "task -".to_owned(),
            [(id, _)] => format!("task {}", named(*id)),
            shares => {
                let each: Vec<String> = shares
                    .iter()
                    .map(|(id, ms)| format!("{} {ms}ms", named(*id)))
                    .collect();
                format!("tasks [{}]", each.join(" "))
            }
        };
        println!(
            "session {} {ending} {}ms {task} links {}",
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
        let tasks: Vec<String> = timer
            .picks()
            .tasks()
            .iter()
            .filter_map(|id| snapshot.tasks.iter().find(|t| t.id() == *id))
            .map(|t| format!("{:?}", t.title()))
            .collect();
        let task = match tasks.is_empty() {
            true => "-".to_owned(),
            false => tasks.join(" "),
        };
        let picked: Vec<String> = timer.picks().spaces().iter().map(|s| title(*s)).collect();
        let run = match timer.run() {
            Some(run) if run.restricted() => " session restricted",
            Some(_) => " session open",
            None => "",
        };
        println!(
            "timer {} {state} cycle {} picks {task} [{}]{run}",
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
    let companion = snapshot.companion;
    if companion != Companion::DEFAULT {
        println!(
            "companion {} icon {} hotkey {}",
            if companion.enabled() { "on" } else { "off" },
            if companion.icon_shown() {
                "shown"
            } else {
                "hidden"
            },
            companion.hotkey()
        );
    }
    let latest = snapshot.icon_places.iter().map(|p| p.placed_at()).max();
    for place in &snapshot.icon_places {
        let at = place.offset();
        let last = if Some(place.placed_at()) == latest {
            " last"
        } else {
            ""
        };
        println!(
            "icon-place \"{}\" {},{}{last}",
            place.monitor().as_str(),
            at.x(),
            at.y()
        );
    }
}
