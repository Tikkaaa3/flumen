//! Fills a data folder through a public release's own verbs, then backs it
//! up with that release's backup. See Cargo.toml for how to run it.
//!
//! It holds one of everything a person can keep: a page of every kind of
//! line, a page with a table, a picture and ink, a canvas of boxes, cards,
//! shapes and lines, a PDF with ink and marks and one with a kept copy,
//! folders, one of them shared with AI apps, tags, tasks of every sort, a
//! board, a read calendar, timer sessions, studied flashcards, kept
//! versions, and a note and a folder in the Trash. All text is made up.
//! Times are fixed, so every run writes the same rows apart from ids.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flumen_model::{
    AiScope, BlockId, BlockKind, BoxFillChange, BoxFrame, BoxId, BoxLookChange, BoxSide,
    CalendarRead, Callout, CalloutLook, CaptureFrom, CardRef, CodeLang, Cover, DEFAULT_AI_TAG,
    Dash, Day, Edit, End, EndAt, Estimate, Fill, Grade, GradientDir, Head, IconOffset, ImageAt,
    InkAnchor, InkColor, InkWidth, InsertBy, Layout, Library, LineStyle, LinkTarget, Look,
    LookChange, MarkSet, Markup, MarkupKind, MonitorKey, NewCard, NewImage, NewLine, NewShape,
    ObjectIds, PageOp, PdfSeen, PenKind, Prefs, Reminder, Repeat, RepeatFrom, Rough, Rule,
    Selected, Selection, ShapeKind, Sight, SpaceId, StrokeLook, TagColor, TagName, TextRange,
    TextSize, Timestamp, Tint, Viewport, WebUrl,
};
use flumen_store::{ImageStore, PdfStore, Writer, hash_bytes};

#[path = "../release/crates/flumen/src/pdf/make.rs"]
#[allow(dead_code)]
mod make_pdf;

type Lib = Library<Writer>;

const T0: i64 = 1_790_000_000_000;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_millis(T0 + seconds * 1000)
}

fn day(after: i32) -> Day {
    Day::from_days((T0 / 86_400_000) as i32 + after)
}

fn png() -> Vec<u8> {
    let mut img = image::RgbImage::new(64, 48);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = image::Rgb([(x * 4) as u8, (y * 5) as u8, 90]);
    }
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encode the PNG");
    bytes
}

/// One edit that must change the note.
fn edit(library: &mut Lib, space: SpaceId, edit: Edit, now: Timestamp) -> Selected {
    let what = format!("{edit:?}");
    library
        .edit(space, Selected::Nothing, edit, now)
        .unwrap_or_else(|| panic!("no change: {what}"))
}

/// The empty range at the end of the line that holds `text`.
fn after(library: &Lib, space: SpaceId, text: &str) -> (BlockId, TextRange) {
    let doc = library.document(space).expect("the note is loaded");
    let (block, _) = doc
        .iter()
        .find(|(block, _)| block.text().contains(text))
        .unwrap_or_else(|| panic!("no line holds {text:?}"));
    let end = flumen_model::Point {
        block: block.id(),
        offset: block.text().len() as u32,
    };
    (block.id(), doc.range(end, end).expect("a line's end"))
}

fn page(library: &mut Lib, title: &str, now: Timestamp) -> SpaceId {
    let id = library.create_space(Layout::Pages, now);
    library.rename_space(id, title, now);
    id
}

/// Writes `markdown` at the end of a note, as an AI app does, so the lines
/// come out of the release's own reader.
fn write(library: &mut Lib, space: SpaceId, scope: &AiScope, markdown: &str, now: Timestamp) {
    library
        .ai_apply_page_ops(
            space,
            scope,
            None,
            vec![PageOp::AppendMarkdown {
                markdown: markdown.to_owned(),
            }],
            now,
        )
        .expect("the note takes Markdown");
}

const LINES: &str = "# Garden plan

A plain line with **bold**, *italic*, `code`, ==marked== and ~~struck~~ words.

## What grows where

- Beans by the fence
    - Runner beans first
        - A line three deep
- Peas in the box

1. Dig
2. Plant
    1. Water twice

- [ ] Order seeds
- [x] Mend the gate

> A quote about patience

---

> [!warning] Frost
> Cover the beds before April.

> [!tip]- Folded
> Hidden until it is opened.

```rust
fn beds() -> usize {
    // four, two a side
    4
}
```

### Smaller heading

See [the seed list](https://example.com/seeds) for more. Grüße, 你好, مرحبا, 🌱.
";

const TABLE: &str = "| Bed | Crop | Rows |
|:---|:---:|---:|
| North | **Beans** | 4 |
| South | Peas and a cell long enough to wrap onto a second line | 12 |
";

fn main() {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: release-data <out-dir>"),
    );
    assert!(!out.exists(), "{} exists; pick a new folder", out.display());
    let data = out.join("data");
    std::fs::create_dir_all(&data).expect("make the data folder");

    let (writer, snapshot) = flumen_store::start(data.join("flumen.db"))
        .wait()
        .expect("the release opens a new data folder");
    let mut library = Library::open(snapshot, writer.clone(), at(0));
    let picture = ImageStore::new(data.join("images"))
        .put(&png())
        .expect("store the picture");

    let shared = folders_and_notes(&mut library, picture);
    canvas(&mut library, shared, picture);
    pdfs(&mut library, &data);
    tasks(&mut library, shared);
    settings(&mut library);

    writer.keep_versions();
    writer
        .flush(Duration::from_secs(30))
        .expect("save everything");
    let summary = writer
        .backup(&data, &out.join("backup.zip"), at(90_000))
        .expect("the release backs the folder up");
    drop(library);
    drop(writer);
    println!("made {}; backup {summary:?}", data.display());
}

/// Folders, tags, pages of every kind of line, flashcards, and the Trash.
/// Returns the page others link to.
fn folders_and_notes(library: &mut Lib, picture: flumen_model::Image) -> SpaceId {
    let home = library.create_folder("Home", None, at(10)).unwrap();
    let garden = library.create_folder("Garden", Some(home), at(11)).unwrap();
    library.create_folder("Empty", None, at(12)).unwrap();
    library.set_folder_shared(garden, true, at(13)).unwrap();
    let scope = AiScope::new(DEFAULT_AI_TAG);

    let plan = page(library, "Garden plan", at(20));
    library.set_space_folder(plan, Some(garden)).unwrap();
    write(library, plan, &scope, LINES, at(21));
    write(library, plan, &scope, TABLE, at(22));
    library
        .tag_space(plan, &TagName::parse("spring").unwrap(), at(23))
        .unwrap();
    library.set_favorite(plan, true).unwrap();
    library
        .set_space_names(plan, &["Allotment", "Beds"])
        .unwrap();
    library
        .set_space_details(plan, &[("place", "Hill Road"), ("size", "40 m²")])
        .unwrap();
    library
        .set_cover(plan, Some(Cover::new(picture.hash, 0.25)))
        .unwrap();

    // A picture with a description, and ink on a line, in the margin and on
    // the picture.
    let drawn = page(library, "Drawn on", at(30));
    library.set_space_folder(drawn, Some(garden)).unwrap();
    write(
        library,
        drawn,
        &scope,
        "A line with ink on it\n\nThe line under the picture",
        at(31),
    );
    let (line, range) = after(library, drawn, "A line with ink");
    let caret = Selection::caret(range.start());
    library
        .edit(
            drawn,
            caret.into(),
            Edit::AddImages {
                images: vec![NewImage {
                    image: picture,
                    width: 64.,
                }],
                at: ImageAt::Text(range),
            },
            at(32),
        )
        .expect("a picture goes in");
    let picture_line = library
        .document(drawn)
        .unwrap()
        .iter()
        .find(|(block, _)| block.kind().is_image())
        .expect("the picture's line")
        .0
        .id();
    let alt = Edit::SetAlt {
        block: picture_line,
        alt: "A square of colour".into(),
    };
    edit(library, drawn, alt, at(33));
    for (n, anchor) in [
        InkAnchor::Text { block: line, at: 7 },
        InkAnchor::Margin { block: line, at: 0 },
        InkAnchor::Text {
            block: picture_line,
            at: 0,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let stroke = Edit::AddStroke {
            anchor,
            width: InkWidth::Fine,
            color: InkColor::Red,
            points: vec![[1., 2.], [30., 4. + n as f32], [12., 20.]],
        };
        edit(library, drawn, stroke, at(34 + n as i64));
    }
    let highlighter = Edit::AddInk {
        anchor: InkAnchor::Text { block: line, at: 2 },
        width: InkWidth::Bold,
        color: InkColor::Custom([250, 210, 40]),
        points: vec![[0., 5.], [40., 6.], [90., 5.]],
        look: StrokeLook {
            pen: PenKind::Highlighter,
            opacity: 60,
            pace: vec![0.8, 1., 1.2],
            ..StrokeLook::default()
        },
    };
    edit(library, drawn, highlighter, at(38));
    let shape = NewShape {
        kind: ShapeKind::Rectangle,
        anchor: InkAnchor::Margin { block: line, at: 0 },
        at: [4., 30.],
        size: [60., 24.],
        angle: 0.1,
        look: Look::default(),
        title: String::new(),
    };
    edit(library, drawn, Edit::AddShape(shape), at(39));

    // A link to another note, in the words of a line.
    let (_, range) = after(library, drawn, "under the picture");
    let link = Edit::InsertLink {
        range,
        text: " and a link".into(),
        link: LinkTarget::Note(plan),
    };
    library
        .edit(drawn, Selection::caret(range.start()).into(), link, at(40))
        .expect("a link goes in");

    flashcards(library);

    // A quick note, an open draft, and what is in the Trash.
    library.capture("Ring the plumber", CaptureFrom::Aside, at(60));
    library.save_scratch("A scratch note\nof two lines", at(61));
    library.set_capture_draft("half a thought");
    let gone = page(library, "Thrown away", at(62));
    let first = library.document(gone).unwrap().end().unwrap();
    let range = library.document(gone).unwrap().range(first, first).unwrap();
    library
        .edit(
            gone,
            Selection::caret(first).into(),
            Edit::Insert {
                range,
                text: "Still here after a restore".into(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            at(63),
        )
        .unwrap();
    library.trash_space(gone, at(64));
    let old = library.create_folder("Old projects", None, at(65)).unwrap();
    let inside = page(library, "In a thrown-away folder", at(66));
    library.set_space_folder(inside, Some(old)).unwrap();
    library.trash_folder_tree(old, at(67)).unwrap();
    plan
}

/// A question and answer card and one with a gap, graded and put aside.
fn flashcards(library: &mut Lib) {
    let id = page(library, "Words to learn", at(50));
    let caret = library.document(id).unwrap().end().unwrap();
    let range = library.document(id).unwrap().range(caret, caret).unwrap();
    library
        .edit(
            id,
            Selection::caret(caret).into(),
            Edit::SetKind {
                range,
                kind: BlockKind::Card,
            },
            at(51),
        )
        .expect("the first line becomes a card");
    let range = library.document(id).unwrap().range(caret, caret).unwrap();
    library
        .edit(
            id,
            Selection::caret(caret).into(),
            Edit::Insert {
                range,
                text: "What is a bed of beans called?".into(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            at(52),
        )
        .expect("the question goes in");
    let paint = Edit::SetColor {
        block: caret.block,
        color: Some(TagColor::Purple),
    };
    edit(library, id, paint, at(53));
    let card = CardRef {
        space: id,
        block: caret.block,
        cloze: 0,
    };
    library
        .grade_card(card, Grade::Good, Sight::First, day(0))
        .expect("the card is graded");
    assert!(library.set_card_suspended(id, caret.block, true));
}

fn add_box(
    library: &mut Lib,
    space: SpaceId,
    origin: [f32; 2],
    text: &str,
    kind: BlockKind,
    now: Timestamp,
) -> BoxId {
    let selected = edit(
        library,
        space,
        Edit::AddBox {
            origin,
            text: text.into(),
            kind,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
        now,
    );
    let block = selected.text().expect("a new box has a caret").head.block;
    library
        .document(space)
        .and_then(|doc| doc.block(block)?.textbox())
        .expect("the caret is in the new box")
}

/// A canvas with boxes, a picture, cards, shapes, lines of every sort, ink,
/// a group and a locked box.
fn canvas(library: &mut Lib, linked: SpaceId, picture: flumen_model::Image) {
    let id = library.create_space(Layout::Canvas, at(100));
    library.rename_space(id, "Garden map", at(100));
    let north = add_box(
        library,
        id,
        [80., 80.],
        "North bed",
        BlockKind::Paragraph,
        at(101),
    );
    let south = add_box(
        library,
        id,
        [480., 80.],
        "South bed\nPeas",
        BlockKind::Callout(Callout::new(CalloutLook::Tip)),
        at(102),
    );
    let code = add_box(
        library,
        id,
        [80., 380.],
        "let beds = 4;",
        BlockKind::Code(CodeLang::Rust),
        at(103),
    );
    for (change, now) in [
        (BoxFillChange::Color(Some(Tint::Tag(TagColor::Teal))), 104),
        (BoxFillChange::Gradient(Some(GradientDir::Right)), 105),
        (BoxFillChange::To(Tint::Hex([240, 240, 200])), 106),
    ] {
        let boxes = vec![north];
        edit(library, id, Edit::SetBoxFill { boxes, change }, at(now));
    }
    for (change, now) in [
        (BoxLookChange::TextSize(TextSize::Large), 107),
        (BoxLookChange::Border(Some(Tint::Tag(TagColor::Red))), 108),
        (BoxLookChange::Frame(BoxFrame::Plain), 109),
    ] {
        let boxes = vec![south];
        edit(library, id, Edit::SetBoxLook { boxes, change }, at(now));
    }
    let resize = Edit::ResizeBox {
        id: code,
        width: 300.,
        height: Some(Some(140.)),
    };
    edit(library, id, resize, at(110));
    let pictures = Edit::AddImages {
        images: vec![NewImage {
            image: picture,
            width: 64.,
        }],
        at: ImageAt::Canvas(vec![[560., 420.]]),
    };
    edit(library, id, pictures, at(111));
    for (card, origin, now) in [
        (
            NewCard::Note {
                target: linked,
                title: "Garden plan".into(),
            },
            [900., 80.],
            112,
        ),
        (
            NewCard::Link {
                title: "Seeds".into(),
                url: WebUrl::parse("https://example.com/seeds").unwrap(),
            },
            [900., 380.],
            113,
        ),
    ] {
        let card = Edit::AddCard {
            card,
            origin,
            width: 240.,
            height: Some(120.),
            from: None,
        };
        edit(library, id, card, at(now));
    }
    edit(
        library,
        id,
        Edit::AddConnection {
            from: (north, BoxSide::Right),
            to: (south, BoxSide::Left),
        },
        at(114),
    );
    let mut shapes = vec![];
    for (kind, x, title, now) in [
        (ShapeKind::Ellipse, 80., "", 115),
        (ShapeKind::Diamond, 280., "", 116),
        (ShapeKind::Frame, 480., "Shed", 117),
    ] {
        let before: Vec<_> = library
            .document(id)
            .unwrap()
            .shapes()
            .map(|shape| shape.id())
            .collect();
        let shape = NewShape {
            kind,
            anchor: InkAnchor::Canvas { origin: [x, 640.] },
            at: [0., 0.],
            size: [160., 90.],
            angle: 0.,
            look: Look::default(),
            title: title.into(),
        };
        edit(library, id, Edit::AddShape(shape), at(now));
        shapes.push(
            library
                .document(id)
                .unwrap()
                .shapes()
                .map(|shape| shape.id())
                .find(|shape| !before.contains(shape))
                .expect("the new shape"),
        );
    }
    let label = Edit::AddLabel {
        shape: shapes[0],
        text: "Pond".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    };
    edit(library, id, label, at(118));
    let first = ObjectIds {
        shapes: vec![shapes[0]],
        ..ObjectIds::default()
    };
    for (change, now) in [
        (LookChange::Fill(Fill::Solid), 119),
        (
            LookChange::FillColor(InkColor::Tint(Tint::Tag(TagColor::Blue))),
            120,
        ),
        (LookChange::GradientTo(InkColor::Green), 121),
        (LookChange::Dash(Dash::Dashed), 122),
        (LookChange::Rough(Rough::Full), 123),
        (LookChange::Opacity(70), 124),
    ] {
        let objects = first.clone();
        edit(library, id, Edit::SetLook { objects, change }, at(now));
    }
    let line = NewLine {
        anchor: InkAnchor::Canvas { origin: [0., 0.] },
        from: End {
            at: EndAt::Shape {
                shape: shapes[0],
                side: BoxSide::Right,
            },
            head: Head::None,
        },
        to: End {
            at: EndAt::Free { at: [700., 900.] },
            head: Head::Arrow,
        },
        line: LineStyle::Elbow,
        look: Look::default(),
        bend: None,
    };
    edit(library, id, Edit::AddLine(line), at(125));
    let stroke = Edit::AddStroke {
        anchor: InkAnchor::Canvas {
            origin: [40., 300.],
        },
        width: InkWidth::Medium,
        color: InkColor::Ink,
        points: vec![[0., 0.], [20., 14.], [48., 3.], [80., 9.]],
    };
    edit(library, id, stroke, at(126));
    let objects = ObjectIds {
        shapes: vec![shapes[1]],
        boxes: vec![code],
        ..ObjectIds::default()
    };
    edit(library, id, Edit::GroupObjects { objects }, at(127));
    let objects = ObjectIds {
        boxes: vec![south],
        ..ObjectIds::default()
    };
    let locked = true;
    edit(library, id, Edit::LockObjects { objects, locked }, at(128));
    library.set_view(id, Viewport::new([-40., -20.], 0.75).unwrap());
    library.close_space();
}

/// A PDF with ink, a shape and marks, and one with a kept copy. Neither
/// file is on this PC when the tests run, as after moving to a new one.
fn pdfs(library: &mut Lib, data: &Path) {
    let mut add = |name: &str, kept: bool, now: Timestamp| {
        let pages: Vec<make_pdf::PageLines> =
            (1..=2).map(|n| make_pdf::sample_page(n, None)).collect();
        // The name makes the two files differ.
        let mut bytes = make_pdf::pdf(&pages);
        bytes.extend(format!("% {name}\n").into_bytes());
        let hash = hash_bytes(&bytes);
        if kept {
            PdfStore::new(data.join("pdfs"))
                .put(hash, &bytes)
                .expect("keep a copy");
        }
        let seen = PdfSeen {
            path: format!("C:\\Papers\\{name}.pdf"),
            hash,
            size: bytes.len() as u64,
            modified: None,
            pages: 2,
        };
        let id = library.add_pdf(seen, kept, now).id();
        library.index_pdf_text(id, pages.iter().map(|page| page.join("\n")).collect());
        id
    };
    let paper = add("Soil paper", false, at(200));
    add("Shed manual", true, at(201));
    let stroke = Edit::AddStroke {
        anchor: InkAnchor::Canvas {
            origin: [96., 560.],
        },
        width: InkWidth::Medium,
        color: InkColor::Red,
        points: (0..12)
            .map(|n| [n as f32 * 12., (n % 3) as f32 * 7.])
            .collect(),
    };
    edit(library, paper, stroke, at(202));
    let shape = NewShape {
        kind: ShapeKind::Ellipse,
        anchor: InkAnchor::Canvas {
            origin: [500., 530.],
        },
        at: [0., 0.],
        size: [210., 90.],
        angle: 0.,
        look: Look::default(),
        title: String::new(),
    };
    edit(library, paper, Edit::AddShape(shape), at(203));
    for (kind, top) in [
        (MarkupKind::Highlight, 62.),
        (MarkupKind::Underline, 82.),
        (MarkupKind::Strike, 102.),
    ] {
        let mark = Markup::new(
            0,
            kind,
            kind.default_color(),
            vec![[72., top, 196., top + 16.]],
            "Page 1 of the sample".into(),
        )
        .expect("a mark over a line");
        assert!(library.add_markup(paper, mark));
    }
    library.close_space();
}

/// Tasks with a date, reminder, estimate and repeat, a tracked checklist
/// line, a board, a read calendar, and timer sessions.
fn tasks(library: &mut Lib, plan: SpaceId) {
    library.set_tasks_board(true, at(300));
    let column = library.add_column("Waiting", at(301)).unwrap();
    let card = library
        .add_card(column, "Fix the shed door", at(302))
        .unwrap();
    let label = library
        .add_label("Outside", Some(TagColor::Orange), at(303))
        .unwrap();
    library.toggle_card_label(card, label, at(304));
    library.set_card_description(card, "Hinge first, then paint.", at(305));
    library.set_card_cover(card, Some(TagColor::Green), at(306));
    assert!(library.add_card_step(card, "Buy a hinge", at(307)));
    assert!(library.add_card_step(card, "Paint", at(308)));
    library.set_card_step_done(card, 0, true, at(309));

    let dated = library
        .add_task("Order compost", Some(day(3)), at(310))
        .unwrap();
    library.set_reminder(
        dated,
        Some(Reminder::OnDue {
            offset_days: -1,
            hour: 9,
            minute: 30,
        }),
        at(311),
    );
    library.set_estimate(dated, Estimate::from_minutes(45), at(312));
    library.link_task(dated, plan);
    let weekly = library
        .add_task("Water the beds", Some(day(0)), at(313))
        .unwrap();
    let rule = Rule::parse("FREQ=WEEKLY;BYDAY=MO").expect("a rule");
    library.set_repeat(weekly, Repeat::new(rule, RepeatFrom::Due), at(314));
    library
        .complete_repeat(weekly, day(0), at(315))
        .expect("the repeat moves on");
    let done = library
        .add_task("Sharpen the spade", None, at(316))
        .unwrap();
    library.set_task_done(done, true, at(317)).unwrap();
    let deleted = library.add_task("Never mind", None, at(318)).unwrap();
    library.delete_task(deleted, at(319));
    let (seeds, _) = after(library, plan, "Order seeds");
    library
        .promote_line(plan, seeds, at(320))
        .expect("a checklist line becomes a task");

    let calendar = library
        .subscribe_ics("http://127.0.0.1:9/garden.ics", at(330))
        .expect("a calendar address");
    let feed = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\n\
        X-WR-CALNAME:Garden club\r\nBEGIN:VEVENT\r\nUID:meet@example\r\n\
        SUMMARY:Seed swap\r\nDTSTART:20261005T093000\r\nDTEND:20261005T104500\r\n\
        RRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    library.calendar_read(
        calendar,
        CalendarRead {
            name: Some("Garden club".into()),
            token: None,
            full: true,
            entries: vec![(String::new(), Some(feed.into()))],
        },
        at(331),
    );

    // A focus session run to its end, and one stopped early.
    let _ = library.focus_on_task(dated, at(1_000));
    let _ = library.tick(at(1_000 + 25 * 60));
    let _ = library.stop_timer(at(1_000 + 26 * 60));
    let _ = library.focus_on_task(card, at(5_000));
    let _ = library.stop_timer(at(5_000 + 10 * 60));
    // Picked for the next one, with the note linked to it.
    let _ = library.pick_task(dated, at(6_000));
}

fn settings(library: &mut Lib) {
    library.set_prefs(Prefs::new(30, 6, 18, 3, 40, false, true).expect("prefs in range"));
    library.place_icon(
        MonitorKey::new("DISPLAY1").unwrap(),
        IconOffset::new(120, 340).unwrap(),
        at(400),
    );
}
