//! Backups and restores under failure: a backup that left files out
//! only ever takes a free name, a whole one replaces the old backup in one
//! step or not at all, a restore never replaces the
//! live notes with a library this Flumen can't open, and a restore stopped
//! at any step of its swap comes back as the whole old or the whole new
//! library on the next launch, never an empty one.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flumen_model::{
    Block, BlockId, BlockKind, BoxId, Change, Cover, Image, ImageFit, ImageWidth, Layout, Library,
    Marks, OrderKey, PdfSeen, Persist, SpaceId, TextBox, Timestamp,
};
use image::{DynamicImage, ImageFormat, RgbImage};
use rusqlite::Connection;

use super::inject::{Fault, arm, arm_with};
use super::*;
use crate::{ImageStore, Writer, start};

fn t(ms: i64) -> Timestamp {
    Timestamp::from_millis(ms)
}

fn png(seed: u8) -> Vec<u8> {
    let pixels = RgbImage::from_fn(12, 12, |x, y| {
        image::Rgb([seed.wrapping_add(x as u8), seed.wrapping_add(y as u8), seed])
    });
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(pixels)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

/// A data folder with one note titled `title` showing an image per seed.
struct Source {
    dir: PathBuf,
    writer: Writer,
    library: Library<Writer>,
    space: SpaceId,
    images: Vec<Image>,
}

fn source(parent: &Path, name: &str, title: &str, seeds: &[u8]) -> Source {
    let dir = parent.join(name);
    let store = ImageStore::new(dir.join("images"));
    let images: Vec<Image> = seeds.iter().map(|s| store.put(&png(*s)).unwrap()).collect();
    let (writer, snapshot) = start(dir.join("flumen.db")).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), t(1_000));
    let space = library.create_space(Layout::Pages, t(2_000));
    library.rename_space(space, title, t(2_100));
    let mut sink = writer.clone();
    let blocks = images
        .iter()
        .enumerate()
        .map(|(n, image)| {
            let mut id = [0u8; 16];
            id[0] = 0x6a;
            id[15] = n as u8 + 1;
            Change::Block(
                Block::from_stored(
                    BlockId::from_bytes(&id).unwrap(),
                    space,
                    None,
                    OrderKey::from_bytes(vec![0x80 + n as u8]).unwrap(),
                    BlockKind::Image {
                        image: *image,
                        fit: ImageFit::Own(ImageWidth::from_stored(64).unwrap()),
                    },
                    String::new(),
                    Marks::from_spans("", &[]).unwrap(),
                    Some(t(2_200)),
                )
                .unwrap(),
            )
        })
        .collect();
    sink.persist(blocks);
    writer.flush(Duration::from_secs(5)).unwrap();
    Source {
        dir,
        writer,
        library,
        space,
        images,
    }
}

/// One block in `space` showing `image`, or text when `image` is `None`,
/// under a fixed id, so a later call changes the same block.
fn image_block(space: SpaceId, n: u8, image: Option<Image>) -> Change {
    let mut id = [0u8; 16];
    id[0] = 0x7b;
    id[15] = n;
    let kind = match image {
        Some(image) => BlockKind::Image {
            image,
            fit: ImageFit::Own(ImageWidth::from_stored(64).unwrap()),
        },
        None => BlockKind::Paragraph,
    };
    let text = if image.is_some() {
        ""
    } else {
        "no picture now"
    };
    Change::Block(
        Block::from_stored(
            BlockId::from_bytes(&id).unwrap(),
            space,
            None,
            OrderKey::from_bytes(vec![0x80]).unwrap(),
            kind,
            text.into(),
            Marks::from_spans(text, &[]).unwrap(),
            Some(t(2_200)),
        )
        .unwrap(),
    )
}

/// Every row of every table, as a launch would read them.
fn all_rows(db: &Path) -> BTreeMap<String, Vec<Vec<rusqlite::types::Value>>> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut all = BTreeMap::new();
    for table in tables {
        let mut q = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let n = q.column_count();
        let mut rows: Vec<Vec<rusqlite::types::Value>> = q
            .query_map([], |row| (0..n).map(|i| row.get(i)).collect())
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rows.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        all.insert(table, rows);
    }
    all
}

fn image_path(dir: &Path, image: Image) -> PathBuf {
    dir.join("images").join(image.hash.to_hex())
}

/// The titled notes a data folder opens with, as a launch reads them.
fn titles(dir: &Path) -> Vec<String> {
    let (w, s) = start(dir.join("flumen.db")).wait().unwrap();
    drop(w);
    let mut titles: Vec<String> = s
        .spaces
        .into_iter()
        .filter(|sp| !sp.is_inbox())
        .filter_map(|sp| sp.title().map(|t| t.as_str().to_owned()))
        .collect();
    titles.sort();
    titles
}

/// Restores `zip` into a fresh folder and gives the titles it opens with.
fn restored_titles(parent: &Path, zip: &Path, name: &str) -> Vec<String> {
    let dir = parent.join(name);
    prepare_restore(zip, &dir).unwrap();
    finish_pending_restore(&dir).unwrap().unwrap();
    titles(&dir)
}

fn leftovers(parent: &Path, needle: &str) -> Vec<PathBuf> {
    fs::read_dir(parent)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().contains(needle))
        })
        .collect()
}

#[test]
fn an_absent_image_is_left_out_and_named_and_a_restore_accepts_only_that_one() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let src = source(temp.path(), "Flumen", "Partial", &[31, 32]);
    let (kept, lost) = (src.images[0], src.images[1]);
    fs::remove_file(image_path(&src.dir, lost)).unwrap();

    let zip = temp.path().join("partial.zip");
    let summary = src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    assert_eq!(
        (summary.images, summary.missing_images, summary.missing_pdfs),
        (1, 1, 0)
    );
    let info = read_backup_info(&zip).unwrap();
    assert_eq!(
        (info.images, info.missing_images, info.missing_pdfs),
        (1, 1, Some(0))
    );
    let mut archive = ZipReader::open(File::open(&zip).unwrap()).unwrap();
    assert!(!archive.entries.contains_key(MISSING_PDFS_NAME));
    let named = read_missing_list(&mut archive, MISSING_IMAGES_NAME, 1).unwrap();
    assert_eq!(
        named.into_iter().collect::<Vec<_>>(),
        vec![lost.hash.to_hex()]
    );

    assert_eq!(
        restored_titles(temp.path(), &zip, "Restored"),
        vec!["Partial".to_owned()]
    );
    let restored = temp.path().join("Restored");
    assert!(image_path(&restored, kept).is_file());
    assert!(!image_path(&restored, lost).exists());

    // Negative control: the same archive without the image it kept, which
    // it never named as left out, is a damaged backup.
    let damaged = temp.path().join("damaged.zip");
    let mut out = ZipWriter::new(File::create(&damaged).unwrap());
    let names: Vec<String> = archive.entries.keys().cloned().collect();
    for name in names {
        if name.ends_with('/') || name == format!("{IMAGES_PREFIX}{}", kept.hash.to_hex()) {
            continue;
        }
        let bytes = archive.read_entry(&name).unwrap();
        out.write_entry(&name, &bytes, ZipMethod::Stored).unwrap();
    }
    out.finish().unwrap().sync_all().unwrap();
    let target = temp.path().join("Target");
    let refused = prepare_restore(&damaged, &target);
    assert!(
        matches!(&refused, Err(RestoreError::CorruptDatabase { reason }) if reason.contains("missing image")),
        "{refused:?}"
    );
    assert!(leftovers(temp.path(), "Target.restore-").is_empty());
}

#[test]
fn an_image_that_is_there_but_unreadable_fails_and_the_old_backup_stays_byte_identical() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let mut src = source(temp.path(), "Flumen", "Yesterday", &[41]);
    let zip = temp.path().join("Flumen backup.zip");
    src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    let good = fs::read(&zip).unwrap();
    let space = src.space;
    src.library.rename_space(space, "Today", t(3_100));
    src.writer.flush(Duration::from_secs(5)).unwrap();

    // A folder where the image file was: there, but no file to read.
    let path = image_path(&src.dir, src.images[0]);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let err = src.writer.backup(&src.dir, &zip, t(4_000)).unwrap_err();
    assert!(
        matches!(&err, BackupError::Io { reason } if reason.contains("not a file")),
        "{err:?}"
    );
    assert_eq!(fs::read(&zip).unwrap(), good, "the old backup is untouched");

    // A read that fails partway, as a drive error would.
    fs::remove_dir(&path).unwrap();
    fs::write(&path, png(41)).unwrap();
    let fault = arm(&zip, Fault::ImageRead);
    let err = src.writer.backup(&src.dir, &zip, t(5_000)).unwrap_err();
    assert!(matches!(&err, BackupError::Io { reason } if reason.contains("read failed")));
    assert!(!fault.pending(), "the fault fired");
    assert_eq!(fs::read(&zip).unwrap(), good, "the old backup is untouched");
    assert!(
        leftovers(temp.path(), ".part").is_empty(),
        "no part file is left"
    );
    assert_eq!(
        restored_titles(temp.path(), &zip, "Restored"),
        vec!["Yesterday".to_owned()],
        "and still restores"
    );
}

#[test]
fn a_failed_replacement_keeps_the_old_backup_and_a_working_one_replaces_it() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let mut src = source(temp.path(), "Flumen", "Yesterday", &[51]);
    let zip = temp.path().join("Flumen backup.zip");
    src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    let good = fs::read(&zip).unwrap();
    let space = src.space;
    src.library.rename_space(space, "Today", t(3_100));
    src.writer.flush(Duration::from_secs(5)).unwrap();

    let fault = arm(&zip, Fault::Replace);
    let err = src.writer.backup(&src.dir, &zip, t(4_000)).unwrap_err();
    assert!(matches!(&err, BackupError::Io { reason } if reason.contains("replacing rename")));
    assert!(!fault.pending(), "the fault fired");
    assert_eq!(fs::read(&zip).unwrap(), good, "byte for byte");
    assert!(leftovers(temp.path(), ".part").is_empty());
    assert_eq!(
        restored_titles(temp.path(), &zip, "FromOld"),
        vec!["Yesterday".to_owned()]
    );

    // Negative control: without the failure the new backup takes its place.
    src.writer.backup(&src.dir, &zip, t(5_000)).unwrap();
    assert_ne!(fs::read(&zip).unwrap(), good);
    assert_eq!(
        restored_titles(temp.path(), &zip, "FromNew"),
        vec!["Today".to_owned()]
    );
}

#[test]
fn a_backup_that_leaves_files_out_takes_only_a_free_name() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let src = source(temp.path(), "Flumen", "Pictures", &[61, 62]);
    let zip = temp.path().join("Flumen backup.zip");
    let whole = src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    assert_eq!((whole.images, whole.missing_images), (2, 0));
    let good = fs::read(&zip).unwrap();

    fs::remove_file(image_path(&src.dir, src.images[1])).unwrap();
    let refused = BackupError::WouldReplace { missing: 1 };
    let err = src.writer.backup(&src.dir, &zip, t(4_000)).unwrap_err();
    assert_eq!(err, refused, "over a complete backup");
    assert_eq!(fs::read(&zip).unwrap(), good, "the complete backup stays");
    assert!(leftovers(temp.path(), ".part").is_empty());

    // A free name takes it, and it says what it left out.
    let other = temp.path().join("Flumen backup 2.zip");
    let partial = src.writer.backup(&src.dir, &other, t(5_000)).unwrap();
    assert_eq!((partial.images, partial.missing_images), (1, 1));
    let partial_bytes = fs::read(&other).unwrap();

    // Nothing else already there is replaced either: an older incomplete
    // backup, a file that is no backup, a folder.
    let err = src.writer.backup(&src.dir, &other, t(6_000)).unwrap_err();
    assert_eq!(err, refused, "over an incomplete backup");
    assert_eq!(fs::read(&other).unwrap(), partial_bytes);
    let junk = temp.path().join("notes.zip");
    fs::write(&junk, b"not a backup").unwrap();
    let err = src.writer.backup(&src.dir, &junk, t(7_000)).unwrap_err();
    assert_eq!(err, refused, "over a file that is no backup");
    assert_eq!(fs::read(&junk).unwrap(), b"not a backup");
    let folder = temp.path().join("folder.zip");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("inside.txt"), b"kept").unwrap();
    let err = src.writer.backup(&src.dir, &folder, t(8_000)).unwrap_err();
    assert_eq!(err, refused, "over a folder");
    assert_eq!(fs::read(folder.join("inside.txt")).unwrap(), b"kept");

    // A path whose state can't be read counts as taken: the backup fails
    // closed and makes nothing there. A Mac takes `<`, but no name this long.
    let unreadable = temp.path().join(match cfg!(windows) {
        true => "bad<name>.zip".to_owned(),
        false => format!("{}.zip", "long".repeat(80)),
    });
    let err = src
        .writer
        .backup(&src.dir, &unreadable, t(9_000))
        .unwrap_err();
    assert!(matches!(&err, BackupError::Io { .. }), "{err:?}");
    assert!(fs::symlink_metadata(&unreadable).is_err());

    // Something makes a file at a free name after the check: the final
    // move doesn't replace it either.
    let raced = temp.path().join("Flumen backup 3.zip");
    let fault = arm(&raced, Fault::Taken);
    let err = src.writer.backup(&src.dir, &raced, t(10_000)).unwrap_err();
    assert!(!fault.pending(), "the race was made");
    assert_eq!(err, refused, "over a file made meanwhile");
    assert_eq!(fs::read(&raced).unwrap(), b"made while the backup ran");
    assert!(leftovers(temp.path(), ".part").is_empty());

    // Negative control: the same race against a whole backup is the
    // replacement it asked for, done in one step.
    fs::write(image_path(&src.dir, src.images[1]), png(62)).unwrap();
    let fault = arm(&raced, Fault::Taken);
    let whole = src.writer.backup(&src.dir, &raced, t(11_000)).unwrap();
    assert!(!fault.pending());
    assert_eq!((whole.images, whole.missing_images), (2, 0));
    assert_eq!(read_backup_info(&raced).unwrap().images, 2);
}

/// Adds a kept PDF note whose copy holds `bytes`, or no copy for `None`.
fn add_kept_pdf(src: &mut Source, path: &str, bytes: Option<&[u8]>) -> String {
    let digest: [u8; 32] = Sha256::digest(path.as_bytes()).into();
    let hash = match bytes {
        Some(bytes) => ImageHash::from_bytes(Sha256::digest(bytes).into()),
        None => ImageHash::from_bytes(digest),
    };
    if let Some(bytes) = bytes {
        let dir = src.dir.join("pdfs");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(hash.to_hex()), bytes).unwrap();
    }
    let seen = PdfSeen {
        path: path.into(),
        hash,
        size: 64,
        modified: Some(1_700_000_000_000),
        pages: 1,
    };
    src.library.add_pdf(seen, true, t(2_300));
    src.writer.flush(Duration::from_secs(5)).unwrap();
    hash.to_hex()
}

#[test]
fn an_absent_pdf_copy_is_counted_named_and_reported_like_an_image() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let mut src = source(temp.path(), "Flumen", "Reading", &[65, 66]);
    let kept = add_kept_pdf(&mut src, r"C:\Papers\Kept.pdf", Some(b"%PDF-1.4 kept copy"));
    let lost = add_kept_pdf(&mut src, r"C:\Papers\Lost.pdf", None);
    fs::remove_file(image_path(&src.dir, src.images[1])).unwrap();

    let zip = temp.path().join("partial.zip");
    let summary = src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    assert_eq!(
        (summary.images, summary.missing_images, summary.missing_pdfs),
        (1, 1, 1)
    );
    assert_eq!(summary.left_out(), 2, "both kinds count");
    let info = read_backup_info(&zip).unwrap();
    assert_eq!(
        (info.missing_images, info.missing_pdfs),
        (1, Some(1)),
        "the manifest counts both kinds"
    );
    let mut archive = ZipReader::open(File::open(&zip).unwrap()).unwrap();
    let named = read_missing_list(&mut archive, MISSING_PDFS_NAME, 1).unwrap();
    assert_eq!(named.into_iter().collect::<Vec<_>>(), vec![lost.clone()]);
    assert!(
        archive
            .entries
            .contains_key(&format!("{PDFS_PREFIX}{kept}"))
    );

    // It restores, with the copy it held and without the one it named.
    assert_eq!(
        restored_titles(temp.path(), &zip, "Restored"),
        vec!["Kept".to_owned(), "Lost".to_owned(), "Reading".to_owned()]
    );
    let restored = temp.path().join("Restored").join("pdfs");
    assert!(restored.join(&kept).is_file());
    assert!(!restored.join(&lost).exists());

    // A backup that dropped a copy without naming it is damaged.
    let mut rewrite =
        |name: &str, keep: &dyn Fn(&str) -> bool, manifest: &dyn Fn(String) -> String| {
            let out_path = temp.path().join(name);
            let mut out = ZipWriter::new(File::create(&out_path).unwrap());
            let names: Vec<String> = archive.entries.keys().cloned().collect();
            for entry in names {
                if entry.ends_with('/') || !keep(&entry) {
                    continue;
                }
                let mut bytes = archive.read_entry(&entry).unwrap();
                if entry == MANIFEST_NAME {
                    bytes = manifest(String::from_utf8(bytes).unwrap()).into_bytes();
                }
                out.write_entry(&entry, &bytes, ZipMethod::Stored).unwrap();
            }
            out.finish().unwrap().sync_all().unwrap();
            out_path
        };
    let dropped = format!("{PDFS_PREFIX}{kept}");
    let damaged = rewrite("damaged.zip", &|e| e != dropped, &|m| m);
    let refused = prepare_restore(&damaged, &temp.path().join("Target"));
    assert!(
        matches!(&refused, Err(RestoreError::CorruptDatabase { reason }) if reason.contains("missing PDF")),
        "{refused:?}"
    );
    assert!(leftovers(temp.path(), "Target.restore-").is_empty());

    // A list the manifest doesn't count, or a count without its list, is a
    // damaged manifest.
    let uncounted = rewrite("uncounted.zip", &|_| true, &|m| {
        m.replace("\"missing_pdfs\": 1", "\"missing_pdfs\": 0")
    });
    assert!(matches!(
        prepare_restore(&uncounted, &temp.path().join("Uncounted")),
        Err(RestoreError::InvalidManifest { .. })
    ));
    let unlisted = rewrite("unlisted.zip", &|e| e != MISSING_PDFS_NAME, &|m| m);
    assert!(matches!(
        prepare_restore(&unlisted, &temp.path().join("Unlisted")),
        Err(RestoreError::InvalidManifest { .. })
    ));

    // A backup made before copies were counted has no count and no list: it
    // still restores, its notes showing the copy it lacks as missing.
    let older = rewrite("older.zip", &|e| e != MISSING_PDFS_NAME, &|m| {
        m.replace(", \"missing_pdfs\": 1", "")
    });
    assert_eq!(read_backup_info(&older).unwrap().missing_pdfs, None);
    assert_eq!(restored_titles(temp.path(), &older, "FromOlder").len(), 3);
}

#[test]
fn a_fault_armed_for_one_path_never_fires_for_another_and_goes_with_its_guard() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let a = source(temp.path(), "A", "Armed", &[67]);
    let zip_a = temp.path().join("a.zip");
    let read = arm(&zip_a, Fault::ImageRead);
    let replace = arm(&zip_a, Fault::Replace);
    let dir_a = temp.path().join("Restore A");
    let swap = arm(&dir_a, Fault::Swap(1));

    // Another thread backs up and restores on other paths while A's faults
    // wait: none of its operations fires or uses them up.
    let parent = temp.path().to_path_buf();
    let other = std::thread::spawn(move || {
        let b = source(&parent, "B", "Other", &[68]);
        let zip_b = parent.join("b.zip");
        for n in 0..5 {
            b.writer.backup(&b.dir, &zip_b, t(3_000 + n)).unwrap();
        }
        let dir_b = parent.join("Restore B");
        prepare_restore(&zip_b, &dir_b).unwrap();
        finish_pending_restore(&dir_b).unwrap().unwrap();
        titles(&dir_b)
    });
    assert_eq!(other.join().unwrap(), vec!["Other".to_owned()]);
    assert!(read.pending() && replace.pending() && swap.pending());

    // On A's own paths they fire, each once.
    let err = a.writer.backup(&a.dir, &zip_a, t(4_000)).unwrap_err();
    assert!(matches!(&err, BackupError::Io { reason } if reason.contains("read failed")));
    assert!(!read.pending() && replace.pending());
    let err = a.writer.backup(&a.dir, &zip_a, t(4_100)).unwrap_err();
    assert!(matches!(&err, BackupError::Io { reason } if reason.contains("replacing rename")));
    assert!(!replace.pending());

    // A guard dropped before its fault fired takes it with it.
    drop(swap);
    a.writer.backup(&a.dir, &zip_a, t(4_200)).unwrap();
    prepare_restore(&zip_a, &dir_a).unwrap();
    finish_pending_restore(&dir_a).unwrap().unwrap();
    assert_eq!(titles(&dir_a), vec!["Armed".to_owned()]);
    let unarmed = arm(&zip_a, Fault::Replace);
    drop(unarmed);
    a.writer.backup(&a.dir, &zip_a, t(4_300)).unwrap();
}

#[test]
fn a_backup_with_a_valid_header_that_this_flumen_cannot_open_is_refused_before_the_swap() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let src = source(temp.path(), "Source", "Backed up", &[71]);
    let zip = temp.path().join("good.zip");
    src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    let live = source(temp.path(), "Live", "Live notes", &[72]);
    drop((live.library, live.writer));
    let before = titles(&live.dir);

    // The same backup with its app state row gone: SQLite opens it and every
    // structural check passes, but a launch couldn't load it.
    let mut archive = ZipReader::open(File::open(&zip).unwrap()).unwrap();
    let db = temp.path().join("unloadable.db");
    fs::write(&db, archive.read_entry(DB_NAME).unwrap()).unwrap();
    let conn = Connection::open(&db).unwrap();
    conn.execute("DELETE FROM ui_state", []).unwrap();
    drop(conn);
    let bad = temp.path().join("unloadable.zip");
    let mut out = ZipWriter::new(File::create(&bad).unwrap());
    let names: Vec<String> = archive.entries.keys().cloned().collect();
    for name in names {
        if name.ends_with('/') {
            continue;
        }
        let bytes = match name.as_str() {
            DB_NAME => fs::read(&db).unwrap(),
            _ => archive.read_entry(&name).unwrap(),
        };
        out.write_entry(&name, &bytes, ZipMethod::Stored).unwrap();
    }
    out.finish().unwrap().sync_all().unwrap();

    let refused = prepare_restore(&bad, &live.dir);
    assert!(
        matches!(&refused, Err(RestoreError::CorruptDatabase { reason }) if reason.contains("can't open")),
        "{refused:?}"
    );
    assert!(
        !has_pending_restore(&live.dir),
        "nothing waits for the next launch"
    );
    assert_eq!(finish_pending_restore(&live.dir).unwrap(), None);
    assert!(leftovers(temp.path(), "Live.restore-").is_empty());
    assert_eq!(titles(&live.dir), before, "the live notes are untouched");

    // Negative control: the untouched backup restores over the same folder.
    prepare_restore(&zip, &live.dir).unwrap();
    finish_pending_restore(&live.dir).unwrap().unwrap();
    assert_eq!(titles(&live.dir), vec!["Backed up".to_owned()]);
}

#[test]
fn a_restore_stopped_at_each_swap_step_relaunches_into_the_whole_new_library() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let src = source(temp.path(), "Source", "Restored", &[81]);
    let zip = temp.path().join("backup.zip");
    src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    let restored_image = src.images[0];

    // Step 3 stops before the first rename, 1 between the two, 2 after both.
    for (step, name) in [(3u8, "Before"), (1, "Between"), (2, "After")] {
        let old = source(temp.path(), name, "Old", &[90 + step]);
        drop((old.library, old.writer));
        prepare_restore(&zip, &old.dir).unwrap();
        let stop = arm(&old.dir, Fault::Swap(step));
        assert!(finish_pending_restore(&old.dir).is_err(), "{name}: stopped");
        assert!(!stop.pending(), "{name}: the stop fired");

        // The next launch.
        let _ = finish_pending_restore(&old.dir).unwrap();
        assert!(!has_pending_restore(&old.dir), "{name}");
        assert_eq!(titles(&old.dir), vec!["Restored".to_owned()], "{name}");
        assert!(image_path(&old.dir, restored_image).is_file(), "{name}");
        let kept = leftovers(temp.path(), &format!("{name}-before-restore-"));
        assert_eq!(kept.len(), 1, "{name}: {kept:?}");
        assert_eq!(titles(&kept[0]), vec!["Old".to_owned()], "{name}: old kept");
        assert!(!kept[0].join(RESTORE_PENDING).exists(), "{name}");
    }

    // Stopped between the renames, then something made the data folder
    // again, empty or holding a file: the next launch still restores, never
    // opening the empty folder as a library, and keeps the stray file.
    for (name, stray) in [("Empty", false), ("Stray", true)] {
        let old = source(temp.path(), name, "Old", &[99]);
        drop((old.library, old.writer));
        prepare_restore(&zip, &old.dir).unwrap();
        let stop = arm(&old.dir, Fault::Swap(1));
        assert!(finish_pending_restore(&old.dir).is_err());
        assert!(!stop.pending());
        assert!(!old.dir.exists());
        fs::create_dir(&old.dir).unwrap();
        if stray {
            fs::write(old.dir.join("stray.txt"), b"made in the gap").unwrap();
        }
        assert!(has_pending_restore(&old.dir), "{name}");
        assert!(
            finish_pending_restore(&old.dir).unwrap().is_some(),
            "{name}"
        );
        assert_eq!(titles(&old.dir), vec!["Restored".to_owned()], "{name}");
        let aside = leftovers(temp.path(), &format!("{name}-stray-"));
        match stray {
            true => {
                assert_eq!(aside.len(), 1, "{aside:?}");
                assert_eq!(
                    fs::read(aside[0].join("stray.txt")).unwrap(),
                    b"made in the gap"
                );
            }
            false => assert!(aside.is_empty(), "{aside:?}"),
        }
    }
}

#[test]
fn a_restore_brings_back_pins_ai_changes_covers_widths_and_history_with_their_images() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let mut src = source(temp.path(), "Flumen", "Shown", &[111]);
    let shown = src.images[0];
    // Images in the folder that no block shows: each is held by one thing.
    let store = ImageStore::new(src.dir.join("images"));
    let [covered, versioned, pinned] = [112, 113, 114].map(|s| store.put(&png(s)).unwrap());
    let mut sink = src.writer.clone();

    // A cover with its focal point (schema 44) and a box of fixed width
    // (schema 43).
    let space = src.space;
    src.library
        .set_cover(space, Some(Cover::new(covered.hash, 0.25)))
        .unwrap();
    let canvas = src.library.create_space(Layout::Canvas, t(2_400));
    let text_box = TextBox::from_stored(
        BoxId::from_bytes(&[7; 16]).unwrap(),
        canvas,
        [10.0, 20.0],
        333.0,
        1,
    )
    .unwrap()
    .with_fixed_width(Some(true));
    sink.persist(vec![Change::TextBox(text_box)]);
    // An image only note history shows.
    let history = src.library.create_space(Layout::Pages, t(2_500));
    sink.persist(vec![image_block(history, 1, Some(versioned))]);
    src.writer.flush(Duration::from_secs(5)).unwrap();
    src.writer.keep_version(history);
    sink.persist(vec![image_block(history, 1, None)]);
    // An image only a pinned version shows, and the list that names it.
    let pinned_note = src.library.create_space(Layout::Pages, t(2_600));
    sink.persist(vec![image_block(pinned_note, 2, Some(pinned))]);
    src.writer.flush(Duration::from_secs(5)).unwrap();
    let pins_dir = src.dir.join(crate::PINNED_DIR);
    let pins = crate::search_tests::block_on::block_on(
        src.writer.pin_versions(&pins_dir, vec![pinned_note]),
    )
    .unwrap();
    assert_eq!(pins.len(), 1);
    sink.persist(vec![image_block(pinned_note, 2, None)]);
    src.writer.flush(Duration::from_secs(5)).unwrap();
    let list = format!("{{\"changes\":[{{\"id\":1,\"pin\":\"{}\"}}]}}", pins[0].1);
    fs::write(src.dir.join(AI_CHANGES_NAME), &list).unwrap();
    fs::write(pins_dir.join("notes.txt"), b"not a pin").unwrap();

    // Quitting keeps a version of each changed note: do it before the
    // backup, so the backup holds every row the source ends with.
    src.writer.keep_versions();
    src.writer.flush(Duration::from_secs(5)).unwrap();
    let zip = temp.path().join("round trip.zip");
    let summary = src.writer.backup(&src.dir, &zip, t(3_000)).unwrap();
    assert_eq!(
        (summary.images, summary.left_out()),
        (4, 0),
        "the pin's image too"
    );
    let restored = temp.path().join("Restored");
    prepare_restore(&zip, &restored).unwrap();
    finish_pending_restore(&restored).unwrap().unwrap();

    // The source's writer holds its file: let it go to read every row.
    let src_dir = src.dir.clone();
    drop((src.library, src.writer, sink));
    // Every row: covers and focal points, box widths, history.
    let (got, want) = (
        all_rows(&restored.join(DB_NAME)),
        all_rows(&src_dir.join(DB_NAME)),
    );
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>()
    );
    for (table, rows) in &want {
        assert_eq!(&got[table], rows, "{table}");
    }
    let pin_file = |dir: &Path| fs::read(dir.join(crate::PINNED_DIR).join(&pins[0].1)).unwrap();
    assert_eq!(
        pin_file(&restored),
        pin_file(&src_dir),
        "the pinned version"
    );
    assert_eq!(
        fs::read_to_string(restored.join(AI_CHANGES_NAME)).unwrap(),
        list
    );
    assert!(
        !restored.join(crate::PINNED_DIR).join("notes.txt").exists(),
        "a file that is no pin stays out"
    );
    for image in [shown, covered, versioned, pinned] {
        assert_eq!(
            fs::read(image_path(&restored, image)).unwrap(),
            fs::read(image_path(&src_dir, image)).unwrap()
        );
    }

    // The next launch's cleanup keeps every image something still shows,
    // the pin's among them.
    let (writer, _) = start(restored.join(DB_NAME)).wait().unwrap();
    assert_eq!(writer.remove_unused_images(&restored).0, 0);
    for image in [shown, covered, versioned, pinned] {
        assert!(image_path(&restored, image).is_file());
    }
    // Negative control: with the pin gone, its image is the one cleanup
    // takes.
    fs::remove_file(restored.join(crate::PINNED_DIR).join(&pins[0].1)).unwrap();
    assert_eq!(writer.remove_unused_images(&restored).0, 1);
    assert!(!image_path(&restored, pinned).exists());
    assert!(image_path(&restored, versioned).is_file());

    // A pin that can't be read fails the backup, so the last one stays.
    let good = fs::read(&zip).unwrap();
    let bad_pin = pins_dir.join(&pins[0].1);
    fs::remove_file(&bad_pin).unwrap();
    fs::create_dir(&bad_pin).unwrap();
    let (again, _) = start(src_dir.join(DB_NAME)).wait().unwrap();
    assert!(again.backup(&src_dir, &zip, t(4_000)).is_err());
    assert_eq!(fs::read(&zip).unwrap(), good);
}

/// The list of Recent AI changes a backup holds, the pins it holds, and
/// the pins its manifest counts as already gone.
fn archived_ai(zip: &Path) -> (Option<Vec<u8>>, BTreeSet<String>, i64) {
    let mut archive = ZipReader::open(File::open(zip).unwrap()).unwrap();
    let list = archive
        .entries
        .contains_key(AI_CHANGES_NAME)
        .then(|| archive.read_entry(AI_CHANGES_NAME).unwrap());
    let pins = archive
        .entries
        .keys()
        .filter_map(|name| name.strip_prefix(PINS_PREFIX))
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    let manifest: serde_json::Value =
        serde_json::from_slice(&archive.read_entry(MANIFEST_NAME).unwrap()).unwrap();
    let gone = manifest["missing_pins"].as_i64().unwrap_or(0);
    (list, pins, gone)
}

/// Every pin the backup's list names is in it, or counted as gone before
/// the backup began: never one it gained by an edit while it ran.
fn assert_holds_its_pins(zip: &Path) {
    let (list, pins, gone) = archived_ai(zip);
    let named = list.as_deref().and_then(pin_names).unwrap_or_default();
    let absent = named.iter().filter(|name| !pins.contains(*name)).count();
    assert_eq!(
        absent as i64, gone,
        "{named:?} in a backup holding {pins:?}"
    );
}

fn ai_list(pins: &[&str]) -> Vec<u8> {
    let changes: Vec<String> = pins
        .iter()
        .enumerate()
        .map(|(n, pin)| format!("{{\"id\":{},\"pin\":\"{pin}\"}}", n + 1))
        .collect();
    format!("{{\"changes\":[{}]}}", changes.join(",")).into_bytes()
}

#[test]
fn an_ai_edit_while_a_backup_runs_never_publishes_a_list_naming_a_pin_it_lacks() {
    let _exclusive = crate::test_lock::exclusive();
    let temp = tempfile::tempdir().unwrap();
    let mut src = source(temp.path(), "Flumen", "Notes", &[131]);
    let data = src.dir.clone();
    let pins_dir = data.join(crate::PINNED_DIR);
    let list_path = data.join(AI_CHANGES_NAME);
    let mut sink = src.writer.clone();
    // Two notes an AI app changed, each pinned from before.
    let [a_note, b_note] = [3_000, 3_100].map(|at| src.library.create_space(Layout::Pages, t(at)));
    sink.persist(vec![
        image_block(a_note, 3, None),
        image_block(b_note, 4, None),
    ]);
    src.writer.flush(Duration::from_secs(5)).unwrap();
    let pinned = crate::search_tests::block_on::block_on(
        src.writer.pin_versions(&pins_dir, vec![a_note, b_note]),
    )
    .unwrap();
    let (a, b) = (pinned[0].1.clone(), pinned[1].1.clone());
    fs::write(&list_path, ai_list(&[&a])).unwrap();

    let zip = temp.path().join("Flumen backup.zip");
    src.writer.backup(&data, &zip, t(4_000)).unwrap();
    assert_holds_its_pins(&zip);
    assert_eq!(
        archived_ai(&zip).1,
        BTreeSet::from([a.clone()]),
        "only the pins it names"
    );
    let good = fs::read(&zip).unwrap();
    let stays = |why: &str| {
        assert_eq!(
            fs::read(&zip).unwrap(),
            good,
            "{why}: the last backup stays"
        );
        assert!(leftovers(temp.path(), ".part").is_empty(), "{why}");
    };

    // An AI edit lands while the notes are copied: the note changes and its
    // change joins the list. The copy holds the edit, the list read before
    // it doesn't, so the backup stops.
    let (edit_writer, edit_list, edit_a, edit_b) =
        (src.writer.clone(), list_path.clone(), a.clone(), b.clone());
    let fault = arm_with(&zip, Fault::AiEditBeforeCopy, move || {
        let mut sink = edit_writer.clone();
        sink.persist(vec![image_block(b_note, 4, None)]);
        edit_writer.flush(Duration::from_secs(5)).unwrap();
        fs::write(&edit_list, ai_list(&[&edit_a, &edit_b])).unwrap();
    });
    let err = src.writer.backup(&data, &zip, t(5_000)).unwrap_err();
    assert!(!fault.pending());
    assert_eq!(err, BackupError::AiChangesMoved, "an edit during the copy");
    stays("an edit during the copy");

    // An edit after the copy that drops the change naming A and prunes its
    // pin, before the backup reads it: the list moved, so it stops.
    fs::write(&list_path, ai_list(&[&a])).unwrap();
    let (edit_list, edit_pin, edit_b) = (list_path.clone(), pins_dir.join(&a), b.clone());
    let fault = arm_with(&zip, Fault::AiEditBeforePins, move || {
        fs::write(&edit_list, ai_list(&[&edit_b])).unwrap();
        fs::remove_file(&edit_pin).unwrap();
    });
    let err = src.writer.backup(&data, &zip, t(6_000)).unwrap_err();
    assert!(!fault.pending());
    assert_eq!(
        err,
        BackupError::AiChangesMoved,
        "a pin pruned before it was read"
    );
    stays("a pin pruned before it was read");

    // The same edit after the pins were read: they are held already, so
    // the backup holds the list it read and every pin that list names.
    let pin_a =
        crate::search_tests::block_on::block_on(src.writer.pin_versions(&pins_dir, vec![a_note]))
            .unwrap();
    assert_eq!(pin_a[0].1, a, "A pinned again, unchanged");
    let list_a = ai_list(&[&a]);
    fs::write(&list_path, &list_a).unwrap();
    let (edit_list, edit_pin, edit_b) = (list_path.clone(), pins_dir.join(&a), b.clone());
    let fault = arm_with(&zip, Fault::AiEditBeforeZip, move || {
        fs::write(&edit_list, ai_list(&[&edit_b])).unwrap();
        fs::remove_file(&edit_pin).unwrap();
    });
    let summary = src.writer.backup(&data, &zip, t(7_000)).unwrap();
    assert!(!fault.pending());
    assert_eq!(summary.missing_pins, 0);
    let (list, pins, _) = archived_ai(&zip);
    assert_eq!(
        list.as_deref(),
        Some(list_a.as_slice()),
        "the list read before the copy"
    );
    assert_eq!(pins, BTreeSet::from([a.clone()]), "with the pin it names");
    assert_holds_its_pins(&zip);
    let good = fs::read(&zip).unwrap();

    // A pin the list names that was gone before the backup began, the list
    // unchanged: counted as left out like a missing image, so the backup
    // takes only a free name, and says so.
    fs::write(&list_path, ai_list(&[&a, &b])).unwrap();
    assert!(!pins_dir.join(&a).exists());
    let err = src.writer.backup(&data, &zip, t(8_000)).unwrap_err();
    assert_eq!(err, BackupError::WouldReplace { missing: 1 });
    assert_eq!(fs::read(&zip).unwrap(), good, "the complete backup stays");
    let other = temp.path().join("Flumen backup 2.zip");
    let summary = src.writer.backup(&data, &other, t(8_100)).unwrap();
    assert_eq!((summary.missing_pins, summary.left_out()), (1, 1));
    assert_eq!(archived_ai(&other).1, BTreeSet::from([b.clone()]));
    assert_holds_its_pins(&other);

    // A list naming paths that are no pins: none is read, wherever it
    // points, and the backup holds only real pins.
    fs::write(data.join("outside.version"), b"not to be read").unwrap();
    fs::write(
        &list_path,
        ai_list(&[&b, "../outside.version", "..\\\\outside.version"]),
    )
    .unwrap();
    let third = temp.path().join("Flumen backup 3.zip");
    src.writer.backup(&data, &third, t(9_000)).unwrap();
    assert_eq!(archived_ai(&third).1, BTreeSet::from([b.clone()]));
    assert_holds_its_pins(&third);

    // No list at all: no pins, as older backups had.
    fs::remove_file(&list_path).unwrap();
    let fourth = temp.path().join("Flumen backup 4.zip");
    src.writer.backup(&data, &fourth, t(9_100)).unwrap();
    assert_eq!(archived_ai(&fourth), (None, BTreeSet::new(), 0));
    drop(sink);
}

#[test]
fn only_a_pin_versions_file_name_is_a_pin() {
    let note = "0193f0a4-7c11-7d2e-9f00-0123456789ab";
    assert!(crate::is_pin_file_name(&format!(
        "{note}-0123456789abcdef.version"
    )));
    for name in [
        format!("{note}-0123456789abcdef"),
        format!("{note}-0123456789ABCDEF.version"),
        format!("{note}-0123456789abcde.version"),
        format!("../{note}-0123456789abcdef.version"),
        format!("{note}-0123456789abcdef.version/x"),
        format!("{{{note}}}-0123456789abcdef.version"),
        format!("urn:uuid:{note}-0123456789abcdef.version"),
        "CON.version".into(),
        "..".into(),
        "x-0123456789abcdef.version".into(),
    ] {
        assert!(!crate::is_pin_file_name(&name), "{name}");
    }
}

/// Both renames on whatever disk the tests run on. With `TMPDIR` on an
/// exFAT disk the first one ends in the second, as on a USB stick.
#[cfg(target_os = "macos")]
#[test]
fn a_name_is_claimed_before_an_incomplete_backup_takes_it() {
    let temp = tempfile::tempdir().unwrap();
    let (part, zip) = (temp.path().join("a.part"), temp.path().join("a.zip"));
    for rename in [rename_no_replace, rename_to_claimed] {
        fs::write(&part, b"new").unwrap();
        rename(&part, &zip).unwrap();
        assert_eq!(fs::read(&zip).unwrap(), b"new");
        assert!(!part.exists());

        fs::write(&part, b"newer").unwrap();
        let taken = rename(&part, &zip).unwrap_err();
        assert_eq!(taken.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&zip).unwrap(), b"new", "the old file stays");
        assert_eq!(fs::read(&part).unwrap(), b"newer");
        fs::remove_file(&zip).unwrap();

        // With nothing to rename, no empty file is left at the name.
        fs::remove_file(&part).unwrap();
        assert!(rename(&part, &zip).is_err());
        assert!(fs::symlink_metadata(&zip).is_err());
    }
}
