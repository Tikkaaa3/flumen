#![allow(clippy::unwrap_used)]
//! Which image files the cleanup of unused images may remove, and when.
//!
//! The app cleans them once at launch, before any undo history exists. A
//! cleanup later in a session, as emptying the Trash once ran, removes the
//! file of an image block Undo can still bring back (M32 review M1).

#[path = "support/block_on.rs"]
mod block_on;

use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use flumen_model::{
    BlockKind, Cover, Edit, Image, ImageAt, ImageHash, Layout, Library, NewImage, PixelSize,
    Selected, Selection, SpaceId, Timestamp,
};
use flumen_store::{PINNED_DIR, Writer, start};

use block_on::block_on;

fn t(ms: i64) -> Timestamp {
    Timestamp::from_millis(ms)
}

/// A stored image file named by `seed`'s hash, as the app keeps them.
fn put(images: &Path, seed: u8) -> Image {
    let hex = format!("{seed:02x}").repeat(32);
    std::fs::write(images.join(&hex), [seed; 8]).unwrap();
    Image {
        hash: ImageHash::parse(&hex).unwrap(),
        size: PixelSize {
            width: NonZeroU32::new(10).unwrap(),
            height: NonZeroU32::new(10).unwrap(),
        },
    }
}

fn exists(images: &Path, image: Image) -> bool {
    images.join(image.hash.to_hex()).is_file()
}

/// A new note page holding `image`, and the image block's id.
fn note_with(
    lib: &mut Library<Writer>,
    image: Image,
    now: i64,
) -> (SpaceId, flumen_model::BlockId) {
    let space = lib.create_space(Layout::Pages, t(now));
    let doc = lib.document(space).unwrap();
    let start = doc.start().unwrap();
    let range = doc.range(start, start).unwrap();
    lib.edit(
        space,
        Selected::Text(Selection::caret(start)),
        Edit::AddImages {
            images: vec![NewImage { image, width: 200. }],
            at: ImageAt::Text(range),
        },
        t(now + 1),
    )
    .unwrap();
    let block = lib
        .document(space)
        .unwrap()
        .iter()
        .find(|(block, _)| matches!(block.kind(), BlockKind::Image { .. }))
        .map(|(block, _)| block.id())
        .unwrap();
    (space, block)
}

/// Deletes the image block, the last thing that shows the image.
fn remove(lib: &mut Library<Writer>, space: SpaceId, block: flumen_model::BlockId, now: i64) {
    let start = lib.document(space).unwrap().start().unwrap();
    lib.edit(
        space,
        Selected::Text(Selection::caret(start)),
        Edit::RemoveBlocks {
            first: block,
            last: block,
        },
        t(now),
    )
    .unwrap();
    assert!(
        lib.document(space)
            .unwrap()
            .iter()
            .all(|(b, _)| b.id() != block),
        "the block is gone"
    );
}

fn shows(lib: &Library<Writer>, space: SpaceId, image: Image) -> bool {
    lib.document(space).unwrap().iter().any(|(block, _)| {
        matches!(block.kind(), BlockKind::Image { image: shown, .. } if shown == image)
    })
}

#[test]
fn launch_cleanup_keeps_what_undo_history_covers_and_pins_show_and_reclaims_a_true_orphan() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let images = data.join("images");
    std::fs::create_dir_all(&images).unwrap();
    let db = data.join("flumen.db");

    let undone = put(&images, 0x11);
    let orphan = put(&images, 0x22);
    let cover = put(&images, 0x33);
    let pinned = put(&images, 0x44);
    let versioned = put(&images, 0x55);
    let mid_session = put(&images, 0x66);

    {
        let (writer, snapshot) = start(db.clone()).wait().unwrap();
        let mut lib = Library::open(snapshot, writer.clone(), t(1_000));

        // Deleted, then Undo brings it back.
        let (u, u_block) = note_with(&mut lib, undone, 2_000);
        remove(&mut lib, u, u_block, 2_100);
        // Deleted for good: nothing names it any more.
        let (o, o_block) = note_with(&mut lib, orphan, 3_000);
        remove(&mut lib, o, o_block, 3_100);
        // A cover only.
        let c = lib.create_space(Layout::Pages, t(4_000));
        lib.set_cover(c, Some(Cover::new(cover.hash, 0.25)))
            .unwrap();
        // Shown only by a pinned version.
        let (p, p_block) = note_with(&mut lib, pinned, 5_000);
        writer.flush(Duration::from_secs(5)).unwrap();
        let pins = block_on(writer.pin_versions(&data.join(PINNED_DIR), vec![p])).unwrap();
        assert_eq!(pins.len(), 1, "the note is pinned");
        remove(&mut lib, p, p_block, 5_100);
        // Shown only by a version in note history.
        let (v, v_block) = note_with(&mut lib, versioned, 6_000);
        writer.flush(Duration::from_secs(5)).unwrap();
        writer.keep_version(v);
        remove(&mut lib, v, v_block, 6_100);
        writer.flush(Duration::from_secs(5)).unwrap();

        // Negative control: a cleanup in the middle of a session, as the
        // Trash once ran it, takes a file Undo can still bring back.
        let (m, m_block) = note_with(&mut lib, mid_session, 7_000);
        remove(&mut lib, m, m_block, 7_100);
        writer.flush(Duration::from_secs(5)).unwrap();
        let (removed, _) = writer.remove_unused_images(data);
        assert!(
            !exists(&images, mid_session),
            "a mid-session cleanup removes it"
        );
        assert!(!exists(&images, undone), "and the one waiting for Undo too");
        assert!(!exists(&images, orphan));
        assert_eq!(removed, 3, "the three no row names");
        lib.undo(m, t(7_200)).unwrap();
        assert!(shows(&lib, m, mid_session), "Undo brings the block back");
        assert!(
            !exists(&images, mid_session),
            "with its file gone: why the app never cleans mid-session"
        );

        // Put the two files back, as if no cleanup had run, and go on as
        // the app does now: Undo first, cleanup only at the next launch.
        let again = put(&images, 0x11);
        assert_eq!(again, undone);
        put(&images, 0x22);
        lib.undo(u, t(8_000)).unwrap();
        assert!(shows(&lib, u, undone));
        writer.flush(Duration::from_secs(5)).unwrap();
        assert!(exists(&images, cover) && exists(&images, pinned) && exists(&images, versioned));
    }

    // The next launch.
    let (writer, _snapshot) = start(db).wait().unwrap();
    let (removed, _) = writer.remove_unused_images(data);
    assert_eq!(removed, 1, "only the true orphan");
    assert!(!exists(&images, orphan), "an orphan is reclaimed at launch");
    assert!(exists(&images, undone), "what Undo brought back stays");
    assert!(exists(&images, cover), "a cover's image stays");
    assert!(exists(&images, pinned), "a pinned version's image stays");
    assert!(
        exists(&images, versioned),
        "a history version's image stays"
    );
    assert_eq!(
        writer.remove_unused_images(data).0,
        0,
        "a second run removes nothing"
    );
}
