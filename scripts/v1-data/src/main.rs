//! Fills a Focus 1.0 data folder through 1.0's own verbs, then backs it up
//! with 1.0's backup. See Cargo.toml for how to run it.
//!
//! The Inbox ends up holding, in order: a one-line capture, a two-line
//! capture, a capture with ink on its text and an image under it with ink
//! of its own, a capture with a long first line, and an unsent draft. A
//! fifth capture was moved to the note "Filed" first, as 1.0's Move does.
//! Times are fixed, so every run writes the same rows apart from ids.

use std::io::Cursor;
use std::path::PathBuf;
use std::time::Duration;

use focus_model::{
    CaptureFrom, Captured, Edit, ImageAt, InkAnchor, InkColor, InkWidth, Layout, Library, NewImage,
    Selection, SpaceId, Timestamp,
};
use focus_store::ImageStore;

const T0: i64 = 1_763_000_000_000;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_millis(T0 + seconds * 1000)
}

fn png() -> Vec<u8> {
    let mut img = image::RgbImage::new(64, 48);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = image::Rgb([(x * 4) as u8, (y * 5) as u8, 120]);
    }
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encode the PNG");
    bytes
}

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("usage: v1-data <out-dir>"));
    assert!(!out.exists(), "{} exists; pick a new folder", out.display());
    let data = out.join("data");
    std::fs::create_dir_all(&data).expect("make the data folder");

    let (writer, snapshot) = focus_store::start(data.join("focus.db"))
        .wait()
        .expect("1.0 opens a new data folder");
    let mut library = Library::open(snapshot, writer.clone(), at(0));

    let saved = |captured: Captured| assert_eq!(captured, Captured::Saved);
    saved(library.capture("File me later", CaptureFrom::Aside, at(10)));
    let filed = library.create_space(Layout::Pages, at(20));
    library.rename_space(filed, "Filed", at(20));
    let inbox = library.document(SpaceId::INBOX).expect("the Inbox loads");
    let first = inbox.iter().next().expect("a capture").0.id();
    library
        .move_capture(first, filed, at(30))
        .expect("1.0 moves a capture to a note");

    saved(library.capture("Buy stamps", CaptureFrom::Aside, at(100)));
    saved(library.capture("Trip plan\npack bags", CaptureFrom::Aside, at(200)));
    saved(library.capture("Sketch this", CaptureFrom::Aside, at(300)));

    let sketch = library
        .document(SpaceId::INBOX)
        .unwrap()
        .iter()
        .find(|(block, _)| block.text() == "Sketch this")
        .unwrap()
        .0
        .id();
    fn caret(library: &Library<focus_store::Writer>) -> focus_model::Selected {
        Selection::caret(library.document(SpaceId::INBOX).unwrap().end().unwrap()).into()
    }
    let stroke = |anchor| Edit::AddStroke {
        anchor,
        width: InkWidth::Medium,
        color: InkColor::Red,
        points: vec![[1.0, 2.0], [30.0, 4.0], [12.0, 20.0]],
    };
    library
        .edit(
            SpaceId::INBOX,
            caret(&library),
            stroke(InkAnchor::Text {
                block: sketch,
                at: 3,
            }),
            at(310),
        )
        .expect("ink on the capture");

    let image = ImageStore::new(data.join("images"))
        .put(&png())
        .expect("store the image");
    let end = library.document(SpaceId::INBOX).unwrap().end().unwrap();
    let range = library
        .document(SpaceId::INBOX)
        .unwrap()
        .range(end, end)
        .unwrap();
    library
        .edit(
            SpaceId::INBOX,
            Selection::caret(end).into(),
            Edit::AddImages {
                images: vec![NewImage { image, width: 64.0 }],
                at: ImageAt::Text(range),
            },
            at(320),
        )
        .expect("an image under the capture");
    let image_block = library
        .document(SpaceId::INBOX)
        .unwrap()
        .iter()
        .find(|(block, _)| block.kind().is_image())
        .unwrap()
        .0
        .id();
    library
        .edit(
            SpaceId::INBOX,
            caret(&library),
            stroke(InkAnchor::Text {
                block: image_block,
                at: 0,
            }),
            at(330),
        )
        .expect("ink on the image");

    saved(library.capture(
        "A first line much longer than any note name may be, so the name stops at a word",
        CaptureFrom::Aside,
        at(400),
    ));
    library.set_capture_draft("half a thought\non two lines");

    writer
        .flush(Duration::from_secs(30))
        .expect("save everything");
    let summary = writer
        .backup(&data, &out.join("backup.zip"), at(500))
        .expect("1.0 backs the folder up");
    drop(library);
    drop(writer);

    let inbox = SpaceId::INBOX;
    println!(
        "made {} with {} captures in the Inbox ({inbox:?}); backup {summary:?}",
        data.display(),
        4
    );
}
