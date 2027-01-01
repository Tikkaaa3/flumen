use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flumen_model::export::{
    Asset, AssetSource, Drawing, canvas_files_dir_name, files_dir_name, is_asset_name,
};
use flumen_model::{Document, ImageHash};

use crate::ImageStore;

/// The sibling `<name> files/` folder path for a `.md` file path.
pub fn files_dir(md_path: &Path) -> PathBuf {
    let stem = md_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    md_path.with_file_name(files_dir_name(stem))
}

/// The sibling `<name>.canvas files/` folder path for a `.canvas` file path.
pub fn canvas_files_dir(canvas_path: &Path) -> PathBuf {
    let stem = canvas_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    canvas_path.with_file_name(canvas_files_dir_name(stem))
}

/// Writes the exported `.md` file and its assets into the sibling
/// `<name> files/` folder. Everything is first written under temporary names
/// beside the target, so a failure leaves an earlier export as it was and no
/// temporary file behind. Once all is written, each asset replaces its
/// namesake, the `.md` replaces the old one, and any file in the folder that
/// has an asset's name but isn't one of `assets` is removed. A file with any
/// other name is left alone.
pub fn write_markdown(
    md_path: &Path,
    markdown: &str,
    assets: &[Asset],
    read_image: impl FnMut(ImageHash) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    write_with_assets(md_path, &files_dir(md_path), markdown, assets, read_image)
}

/// Writes `text` to `path` and `assets` into `dir`, the way `write_markdown`
/// describes.
fn write_with_assets(
    path: &Path,
    dir: &Path,
    text: &str,
    assets: &[Asset],
    read_image: impl FnMut(ImageHash) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    let staged_md = staged(path);
    let staged_dir = staged(dir);
    let written = remove_staged(&staged_md, &staged_dir)
        .and_then(|()| stage(&staged_md, &staged_dir, text, assets, read_image))
        .and_then(|()| swap_in(path, &staged_md, dir, &staged_dir, assets));
    if written.is_err() {
        let _ = remove_staged(&staged_md, &staged_dir);
    }
    written?;
    remove_stale(dir, assets);
    Ok(())
}

/// The temporary name `path`'s new contents are written under.
fn staged(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".export-tmp");
    path.with_file_name(name)
}

/// Removes what a failed or killed export left under the temporary names.
fn remove_staged(staged_md: &Path, staged_dir: &Path) -> io::Result<()> {
    for removed in [fs::remove_file(staged_md), fs::remove_dir_all(staged_dir)] {
        match removed {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

fn stage(
    staged_md: &Path,
    staged_dir: &Path,
    markdown: &str,
    assets: &[Asset],
    mut read_image: impl FnMut(ImageHash) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    write_synced(staged_md, markdown.as_bytes())?;
    if !assets.is_empty() {
        fs::create_dir(staged_dir)?;
    }
    for asset in assets {
        let dest = staged_dir.join(&asset.file_name);
        match &asset.source {
            AssetSource::ImageHash(hash) => write_synced(&dest, &read_image(*hash)?)?,
            AssetSource::Bytes(bytes) => write_synced(&dest, bytes)?,
        }
    }
    Ok(())
}

/// The folder the earlier export's assets wait in while the new ones move
/// in, so a failed move can put them back. Its name is this run's own: a
/// folder a killed run left holds the only copy of files from before it,
/// and no later run moves anything over them.
fn replaced_dir(staged_dir: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = staged_dir.file_name().unwrap_or_default().to_os_string();
    name.push(format!(
        "-old-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    staged_dir.with_file_name(name)
}

/// Moves each staged asset over its namesake, then the `.md` last, so the
/// old `.md` keeps linking files that exist until the new one replaces it.
/// Each earlier asset first moves aside, so when any move fails the earlier
/// export is put back as it was: no half of its files are replaced. The
/// emptied staged folders go after that, and only if nothing holds them
/// open; the next export's `remove_staged` clears ones left behind.
fn swap_in(
    md_path: &Path,
    staged_md: &Path,
    dir: &Path,
    staged_dir: &Path,
    assets: &[Asset],
) -> io::Result<()> {
    let old_dir = replaced_dir(staged_dir);
    // (asset name, whether an earlier file waits in `old_dir`)
    let mut moved: Vec<(&str, bool)> = Vec::new();
    let dir_was_there = dir.exists();
    let swapped = (|| -> io::Result<()> {
        if !assets.is_empty() {
            fs::create_dir_all(dir)?;
            for asset in assets {
                let name = asset.file_name.as_str();
                let dest = dir.join(name);
                // A file, or a link, which moves aside as itself.
                let had_old = fs::symlink_metadata(&dest).is_ok_and(|meta| !meta.is_dir());
                if had_old {
                    fs::create_dir_all(&old_dir)?;
                    fs::rename(&dest, old_dir.join(name))?;
                }
                // Only a move that happened is undone below: what is at
                // `dest` after a failed one isn't this export's to move.
                if let Err(error) = fs::rename(staged_dir.join(name), &dest) {
                    if had_old {
                        let _ = fs::rename(old_dir.join(name), &dest);
                    }
                    return Err(error);
                }
                moved.push((name, had_old));
            }
        }
        fs::rename(staged_md, md_path)
    })();
    if let Err(error) = swapped {
        for &(name, had_old) in moved.iter().rev() {
            let dest = dir.join(name);
            let _ = fs::rename(&dest, staged_dir.join(name));
            if had_old {
                let _ = fs::rename(old_dir.join(name), &dest);
            }
        }
        // Each goes only when empty: a file that couldn't be put back stays
        // for the person to find, and a folder this export made goes.
        let _ = fs::remove_dir(&old_dir);
        if !dir_was_there {
            let _ = fs::remove_dir(dir);
        }
        return Err(error);
    }
    let _ = fs::remove_dir_all(&old_dir);
    let _ = fs::remove_dir(staged_dir);
    Ok(())
}

/// Removes the earlier exports' assets the new `.md` doesn't link. The
/// export has already succeeded, so a file that can't be removed stays.
fn remove_stale(dir: &Path, assets: &[Asset]) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let linked = assets.iter().any(|asset| asset.file_name == name);
        if !linked && is_asset_name(name) && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
    if assets.is_empty() {
        // Fails, and keeps the folder, when someone else's file is in it.
        let _ = fs::remove_dir(dir);
    }
}

/// Exports `doc` and `drawings` to `md_path` and its sibling `<name> files/`
/// folder, reading image extensions and bytes from `images`. `front` goes
/// first: the note's front matter, or nothing.
pub fn export_markdown(
    md_path: &Path,
    doc: &Document,
    front: &str,
    drawings: Vec<Drawing>,
    images: &ImageStore,
) -> io::Result<()> {
    let stem = md_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    let (md, assets) =
        flumen_model::export::markdown(doc, stem, drawings, |hash| images.sniff_ext(hash));
    write_markdown(md_path, &format!("{front}{md}"), &assets, |hash| {
        images.read(hash)
    })
}

/// Exports a note space to `canvas_path`, a JSON Canvas file, with its images
/// in the sibling `<name>.canvas files/` folder that file nodes name.
pub fn export_canvas(canvas_path: &Path, doc: &Document, images: &ImageStore) -> io::Result<()> {
    let stem = canvas_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    let (json, assets) =
        flumen_model::export::json_canvas(doc, stem, |hash| images.sniff_ext(hash));
    let dir = canvas_files_dir(canvas_path);
    write_with_assets(canvas_path, &dir, &json, &assets, |hash| images.read(hash))
}

/// Writes a self-contained file (an SVG or PNG export, a settings file, a
/// published skill) atomically via a temporary file beside it. The temporary
/// name is unique to this call, so two writers of one file never share it,
/// and its bytes reach the disk before the rename, so a power cut leaves the
/// old file or the new one, never an empty one. A symbolic link at `path` is
/// replaced by the file, never followed: a link planted where Flumen writes
/// can't send its text anywhere else. If writing or renaming fails, the
/// existing file stays untouched and no temporary file is left behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_atomic(path, bytes, false, |_, _| Ok(()))
}

/// [`write_atomic`] for a file of the person's own that Flumen adds a block
/// to, as an AI app's config or instructions file: when `path` is a symbolic
/// link, as a dotfiles folder makes, the file it points to is replaced and
/// the link stays.
///
/// `keep` gets the file that is there and the one that replaces it, to give
/// that what the system keeps beside a file, such as who may open it. It runs
/// while the new one is still empty: a config can hold a key, which nobody
/// may read there who couldn't before. An error from it leaves the file as it
/// is. On a Mac only its owner may open the new one until then, so `keep`
/// gives it its rights. A file that wasn't there gets those of any new file.
pub fn write_atomic_through_link(
    path: &Path,
    bytes: &[u8],
    keep: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let target = link_target(path)?;
    let replaces = fs::symlink_metadata(&target).is_ok();
    replace_atomic(&target, bytes, replaces, keep)
}

fn replace_atomic(
    path: &Path,
    bytes: &[u8],
    private: bool,
    keep: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    // What a killed write of an earlier version left under the one fixed name,
    // and what a killed write of this one left under its own.
    let _ = fs::remove_file(staged(path));
    remove_stale_staged(path);
    let staged_path = unique_staged(path);
    let written = create_staged(&staged_path, private)
        .and_then(|file| {
            keep(path, &staged_path)?;
            fill_synced(file, bytes)
        })
        .and_then(|()| fs::rename(&staged_path, path));
    if written.is_err() {
        let _ = fs::remove_file(&staged_path);
    }
    written?;
    sync_parent(path);
    Ok(())
}

/// How old a temporary file of [`unique_staged`]'s must be before it counts
/// as a killed write's. A live write keeps one for milliseconds.
const STALE_STAGED: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Removes the temporary files killed writes of `path` left behind, so they
/// neither pile up nor keep a folder from being removed.
fn remove_stale_staged(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let Ok(entries) = fs::read_dir(if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    }) else {
        return;
    };
    let prefix = format!("{}.", name.to_string_lossy());
    for entry in entries.flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        let Some(rest) = file.strip_prefix(&prefix) else {
            continue;
        };
        let Some((pid, n)) = rest.strip_suffix(".tmp").and_then(|r| r.split_once('-')) else {
            continue;
        };
        if pid.parse::<u32>().is_err() || n.parse::<u64>().is_err() {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > STALE_STAGED);
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The file `path` names once every symbolic link on the way is followed,
/// or `path` itself when it isn't a link. A link to a file that doesn't
/// exist yet gives that file.
fn link_target(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    // The most links followed, as Windows and Linux allow.
    for _ in 0..40 {
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = fs::read_link(&path)?;
                path = match path.parent() {
                    Some(parent) if target.is_relative() => parent.join(target),
                    _ => target,
                };
            }
            _ => return Ok(path),
        }
    }
    Err(io::Error::other(format!(
        "{} is a loop of links",
        path.display()
    )))
}

/// A temporary name beside `path` that no other write shares: the process
/// id and a counter.
fn unique_staged(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}

/// A new, empty file at `path`. On a Mac a `private` one is for its owner
/// alone from the start: a program that opened it before its rights were
/// taken away could still read what is written later. On Windows a file has
/// the rights of its folder.
fn create_staged(path: &Path, private: bool) -> io::Result<fs::File> {
    #[cfg(target_os = "macos")]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        return fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path);
    }
    let _ = private;
    fs::File::create(path)
}

/// Writes `bytes` to a new file at `path` and waits until they are on disk.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fill_synced(fs::File::create(path)?, bytes)
}

/// [`write_synced`] for a file that is open already, and still empty.
fn fill_synced(mut file: fs::File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    sync_file(&file)
}

/// Waits until what was written to `file` is on the disk, for a file in a
/// folder the person picked, which can be on any drive.
pub fn sync_file(file: &fs::File) -> io::Result<()> {
    let synced = file.sync_all();
    // On a Mac that asks the drive to empty its own cache too, which a
    // shared folder on another computer can refuse. The file is then sent
    // there, and that computer looks after its drive.
    #[cfg(target_os = "macos")]
    if synced.is_err() {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn fsync(fd: std::ffi::c_int) -> std::ffi::c_int;
        }
        // SAFETY: the file is open for as long as the call runs.
        return match unsafe { fsync(file.as_raw_fd()) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        };
    }
    synced
}

/// Makes a rename into `path`'s folder durable where the system needs the
/// folder itself synced; NTFS journals the rename on its own.
pub(crate) fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(dir) = fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{
        Block, BlockId, BlockKind, Image, ImageFit, ImageWidth, Marks, OrderKey, PixelSize, SpaceId,
    };
    use std::num::NonZeroU32;
    use tempfile::tempdir;

    fn space() -> SpaceId {
        SpaceId::from_bytes(&[1; 16]).unwrap()
    }

    /// `/dev/null` refuses to have a drive's cache emptied, as a shared
    /// folder does, and takes a plain sync.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_whose_drive_has_no_cache_to_empty_still_syncs() {
        let file = fs::File::create("/dev/null").unwrap();
        assert!(file.sync_all().is_err());
        sync_file(&file).unwrap();
    }

    fn id(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    fn paragraph(n: u8, text: &str) -> Block {
        Block::from_stored(
            id(n),
            space(),
            None,
            OrderKey::from_bytes(vec![n * 0x10]).unwrap(),
            BlockKind::Paragraph,
            text.to_owned(),
            Marks::from_spans(text, &[]).unwrap(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn write_markdown_creates_no_files_folder_when_there_are_no_assets() {
        let dir = tempdir().unwrap();
        let md_path = dir.path().join("My Notes.md");
        let doc = Document::pages(space(), vec![paragraph(1, "Hello world")], vec![]).unwrap();
        let (md, assets) = flumen_model::export::markdown(&doc, "My Notes", vec![], |_| "png");

        write_markdown(&md_path, &md, &assets, no_image).unwrap();

        assert_eq!(fs::read_to_string(&md_path).unwrap(), "Hello world\n");
        assert!(!files_dir(&md_path).exists(), "no asset folder created");
    }

    fn drawing(name: &str, bytes: &[u8]) -> Asset {
        Asset {
            file_name: name.to_owned(),
            source: AssetSource::Bytes(bytes.to_vec()),
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn no_image(_: ImageHash) -> io::Result<Vec<u8>> {
        panic!("no image should be read")
    }

    #[test]
    fn a_canvas_export_leaves_the_files_of_a_markdown_export_of_the_same_name() {
        let dir = tempdir().unwrap();
        let md_path = dir.path().join("Plan.md");
        let assets = [drawing("drawing-1.png", b"ink")];
        write_markdown(
            &md_path,
            "![](<Plan files/drawing-1.png>)\n",
            &assets,
            no_image,
        )
        .unwrap();
        let doc = Document::pages(space(), vec![paragraph(1, "Hello world")], vec![]).unwrap();
        let images = ImageStore::new(dir.path().join("images"));

        export_canvas(&dir.path().join("Plan.canvas"), &doc, &images).unwrap();

        assert_eq!(
            fs::read(files_dir(&md_path).join("drawing-1.png")).unwrap(),
            b"ink"
        );
    }

    #[test]
    fn a_re_export_removes_the_assets_it_no_longer_links_and_keeps_other_files() {
        let dir = tempdir().unwrap();
        let md_path = dir.path().join("Plan.md");
        let three = [
            drawing("drawing-1.png", b"one"),
            drawing("drawing-2.png", b"two"),
            drawing("drawing-3.png", b"three"),
        ];
        write_markdown(&md_path, "first\n", &three, no_image).unwrap();
        let files = files_dir(&md_path);
        fs::write(files.join("notes.txt"), b"mine").unwrap();
        fs::write(files.join("drawing-final.png"), b"mine too").unwrap();

        write_markdown(
            &md_path,
            "second\n",
            &[drawing("drawing-1.png", b"new")],
            no_image,
        )
        .unwrap();

        assert_eq!(fs::read_to_string(&md_path).unwrap(), "second\n");
        assert_eq!(
            names(&files),
            ["drawing-1.png", "drawing-final.png", "notes.txt"]
        );
        assert_eq!(fs::read(files.join("drawing-1.png")).unwrap(), b"new");
        assert_eq!(names(dir.path()), ["Plan files", "Plan.md"]);

        write_markdown(&md_path, "third\n", &[], no_image).unwrap();
        assert_eq!(names(&files), ["drawing-final.png", "notes.txt"]);

        fs::remove_file(files.join("notes.txt")).unwrap();
        fs::remove_file(files.join("drawing-final.png")).unwrap();
        write_markdown(&md_path, "first\n", &three, no_image).unwrap();
        write_markdown(&md_path, "plain\n", &[], no_image).unwrap();
        assert_eq!(
            names(dir.path()),
            ["Plan.md"],
            "a folder of only its assets goes"
        );
    }

    #[test]
    fn an_export_that_fails_partway_leaves_the_earlier_export_whole_and_no_temporary_files() {
        let dir = tempdir().unwrap();
        let md_path = dir.path().join("Plan.md");
        let hash = ImageHash::from_bytes([0xab; 32]);
        let image = Asset {
            file_name: "image-abababababab.png".to_owned(),
            source: AssetSource::ImageHash(hash),
        };
        write_markdown(
            &md_path,
            "old\n",
            &[drawing("drawing-1.png", b"old one"), image.clone()],
            |_| Ok(b"old image".to_vec()),
        )
        .unwrap();
        let files = files_dir(&md_path);

        let failed = write_markdown(
            &md_path,
            "new\n",
            &[
                drawing("drawing-1.png", b"new one"),
                drawing("drawing-2.png", b"new two"),
                image,
            ],
            |_| Err(io::Error::other("the image is gone")),
        );

        assert_eq!(failed.unwrap_err().to_string(), "the image is gone");
        assert_eq!(fs::read_to_string(&md_path).unwrap(), "old\n");
        assert_eq!(names(&files), ["drawing-1.png", "image-abababababab.png"]);
        assert_eq!(fs::read(files.join("drawing-1.png")).unwrap(), b"old one");
        assert_eq!(
            fs::read(files.join("image-abababababab.png")).unwrap(),
            b"old image"
        );
        assert_eq!(names(dir.path()), ["Plan files", "Plan.md"]);
    }

    #[test]
    fn an_export_whose_swap_fails_puts_the_earlier_export_back_whole() {
        let dir = tempdir().unwrap();
        let md_path = dir.path().join("Plan.md");
        write_markdown(
            &md_path,
            "old\n",
            &[
                drawing("drawing-1.png", b"old one"),
                drawing("drawing-2.png", b"old two"),
            ],
            no_image,
        )
        .unwrap();
        let files = files_dir(&md_path);
        // A folder of the person's own under the third drawing's name: no
        // file can be moved over it, so the swap fails after two moves.
        fs::create_dir(files.join("drawing-3.png")).unwrap();
        fs::write(files.join("drawing-3.png/mine.txt"), b"mine").unwrap();

        let failed = write_markdown(
            &md_path,
            "new\n",
            &[
                drawing("drawing-1.png", b"new one"),
                drawing("drawing-2.png", b"new two"),
                drawing("drawing-3.png", b"new three"),
            ],
            no_image,
        );

        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&md_path).unwrap(), "old\n");
        assert_eq!(fs::read(files.join("drawing-1.png")).unwrap(), b"old one");
        assert_eq!(fs::read(files.join("drawing-2.png")).unwrap(), b"old two");
        assert_eq!(
            fs::read(files.join("drawing-3.png/mine.txt")).unwrap(),
            b"mine"
        );
        assert_eq!(names(dir.path()), ["Plan files", "Plan.md"]);
    }

    #[test]
    fn an_export_clears_what_a_killed_export_left_under_the_temporary_names() {
        let dir = tempdir().unwrap();
        let md_path = dir.path().join("Plan.md");
        fs::write(dir.path().join("Plan.md.export-tmp"), b"half").unwrap();
        fs::create_dir(dir.path().join("Plan files.export-tmp")).unwrap();
        fs::write(
            dir.path().join("Plan files.export-tmp/drawing-9.png"),
            b"half",
        )
        .unwrap();

        write_markdown(
            &md_path,
            "done\n",
            &[drawing("drawing-1.png", b"one")],
            no_image,
        )
        .unwrap();

        assert_eq!(names(dir.path()), ["Plan files", "Plan.md"]);
        assert_eq!(names(&files_dir(&md_path)), ["drawing-1.png"]);
    }

    #[cfg(windows)]
    #[test]
    fn an_export_finishes_when_its_temporary_folder_is_held_open() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ_WRITE: u32 = 0x1 | 0x2;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

        let dir = tempdir().unwrap();
        let md_path = dir.path().join("Plan.md");
        write_markdown(
            &md_path,
            "old\n",
            &[
                drawing("drawing-1.png", b"old one"),
                drawing("drawing-2.png", b"old two"),
            ],
            no_image,
        )
        .unwrap();
        let image = Asset {
            file_name: "image-abababababab.png".to_owned(),
            source: AssetSource::ImageHash(ImageHash::from_bytes([0xab; 32])),
        };
        let staged_dir = dir.path().join("Plan files.export-tmp");
        let mut holder = None;

        write_markdown(
            &md_path,
            "new\n",
            &[drawing("drawing-1.png", b"new one"), image],
            |_| {
                holder = Some(
                    fs::OpenOptions::new()
                        .read(true)
                        .share_mode(FILE_SHARE_READ_WRITE)
                        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                        .open(&staged_dir)?,
                );
                Ok(b"image".to_vec())
            },
        )
        .unwrap();

        assert!(
            holder.is_some() && staged_dir.is_dir(),
            "the held folder stayed"
        );
        assert_eq!(fs::read_to_string(&md_path).unwrap(), "new\n");
        let files = files_dir(&md_path);
        assert_eq!(names(&files), ["drawing-1.png", "image-abababababab.png"]);
        assert_eq!(fs::read(files.join("drawing-1.png")).unwrap(), b"new one");

        drop(holder);
        write_markdown(
            &md_path,
            "next\n",
            &[drawing("drawing-1.png", b"one")],
            no_image,
        )
        .unwrap();
        assert_eq!(names(dir.path()), ["Plan files", "Plan.md"]);
    }

    #[test]
    fn write_markdown_writes_image_and_drawing_assets_into_sibling_folder() {
        let dir = tempdir().unwrap();
        let store = ImageStore::new(dir.path().join("images"));
        let mut png_bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        png_bytes.extend_from_slice(&[1, 2, 3, 4]);
        let hash = ImageHash::from_bytes([0xab; 32]);
        fs::create_dir_all(dir.path().join("images")).unwrap();
        fs::write(store.path(hash), &png_bytes).unwrap();
        assert_eq!(store.sniff_ext(hash), Some("png"));

        let image = Image {
            hash,
            size: PixelSize {
                width: NonZeroU32::new(100).unwrap(),
                height: NonZeroU32::new(80).unwrap(),
            },
        };
        let img_block = Block::from_stored(
            id(2),
            space(),
            None,
            OrderKey::from_bytes(vec![0x20]).unwrap(),
            BlockKind::Image {
                image,
                fit: ImageFit::Own(ImageWidth::from_stored(320).unwrap()),
            },
            String::new(),
            Marks::default(),
            None,
        )
        .unwrap();
        let doc = Document::pages(space(), vec![paragraph(1, "Note"), img_block], vec![]).unwrap();
        let drawing_bytes = vec![9, 8, 7, 6];
        let md_path = dir.path().join("Space Name.md");

        export_markdown(
            &md_path,
            &doc,
            "",
            vec![Drawing {
                after: Some(id(1)),
                png: drawing_bytes.clone(),
            }],
            &store,
        )
        .unwrap();

        let written_md = fs::read_to_string(&md_path).unwrap();
        assert_eq!(
            written_md,
            "Note\n\n![](<Space Name files/drawing-1.png>)\n\n![](<Space Name files/image-abababababab.png>)\n"
        );
        let assets_dir = files_dir(&md_path);
        assert_eq!(
            fs::read(assets_dir.join("drawing-1.png")).unwrap(),
            drawing_bytes
        );
        assert_eq!(
            fs::read(assets_dir.join("image-abababababab.png")).unwrap(),
            png_bytes
        );
    }

    #[test]
    fn write_atomic_replaces_cleanly_clears_stale_tmp_and_keeps_existing_on_failure() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("Board.svg");
        let tmp = dir.path().join("Board.svg.export-tmp");
        fs::write(&tmp, b"partial from crash").unwrap();

        write_atomic(&target, b"<svg>v1</svg>").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"<svg>v1</svg>");
        assert!(!tmp.exists(), "temp file was renamed away");

        write_atomic(&target, b"<svg>v2</svg>").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"<svg>v2</svg>");
        assert_eq!(names(dir.path()), ["Board.svg"]);

        // Writing into a nonexistent parent fails before touching anything,
        // and writing over a directory target fails without leaving a temp file.
        let dir_target = dir.path().join("ExistingDir.png");
        fs::create_dir(&dir_target).unwrap();
        let err = write_atomic(&dir_target, b"png-bytes");
        assert!(err.is_err());
        assert_eq!(
            names(dir.path()),
            ["Board.svg", "ExistingDir.png"],
            "failed atomic write cleans up its temp file"
        );
    }

    #[test]
    fn write_atomic_gives_each_write_its_own_temporary_name() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("mcp.json");
        let first = unique_staged(&target);
        let second = unique_staged(&target);
        assert_ne!(first, second);
        assert_eq!(first.parent(), Some(dir.path()));

        // Two threads writing one file leave it whole, and neither removes
        // or renames the other's temporary file. Windows may refuse a rename
        // while the other's is under way; that write fails cleanly.
        std::thread::scope(|scope| {
            for n in 0..2u8 {
                let target = &target;
                scope.spawn(move || {
                    for _ in 0..50 {
                        let _ = write_atomic(target, &[b'0' + n; 64]);
                    }
                });
            }
        });
        // Whichever write landed last, the file is one of them, whole.
        let written = fs::read(&target).unwrap();
        assert!(
            written == [b'0'; 64] || written == [b'1'; 64],
            "a whole write, not a torn or empty one: {written:?}"
        );
        assert_eq!(names(dir.path()), ["mcp.json"]);
    }

    #[test]
    fn write_atomic_clears_an_old_temporary_file_a_killed_write_left() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("SKILL.md");
        let old = dir.path().join("SKILL.md.4242-7.tmp");
        let fresh = dir.path().join("SKILL.md.4243-0.tmp");
        let other = dir.path().join("SKILL.md.notes.tmp");
        for file in [&old, &fresh, &other] {
            fs::write(file, b"left").unwrap();
        }
        let long_ago = std::time::SystemTime::now() - STALE_STAGED * 2;
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();

        write_atomic(&target, b"skill").unwrap();

        assert_eq!(
            names(dir.path()),
            ["SKILL.md", "SKILL.md.4243-0.tmp", "SKILL.md.notes.tmp"],
            "only the old one of its own goes; a write that may be live stays"
        );
    }

    #[test]
    fn only_the_through_link_write_follows_a_symbolic_link() {
        let dir = tempdir().unwrap();
        let real = dir.path().join("dotfiles");
        fs::create_dir(&real).unwrap();
        let target = real.join("config.json");
        fs::write(&target, b"old").unwrap();
        let link = dir.path().join("config.json");
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&target, &link);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&target, &link);
        if made.is_err() {
            // Windows makes links only with Developer Mode or as admin.
            eprintln!("skipped: this account can't make symbolic links");
            return;
        }

        let keep = |old: &Path, new: &Path| {
            assert_eq!(fs::read(old).unwrap(), b"old");
            assert_eq!(fs::read(new).unwrap(), b"", "nothing is in it yet");
            Ok(())
        };
        write_atomic_through_link(&link, b"new", keep).unwrap();

        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(names(&real), ["config.json"]);

        // A file that can't pass on what it has stays, with nothing beside it.
        let keep = |_: &Path, _: &Path| Err(io::ErrorKind::PermissionDenied.into());
        write_atomic_through_link(&link, b"newer", keep).unwrap_err();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(names(&real), ["config.json"]);

        // The plain write replaces the link, and the file it named stays.
        write_atomic(&link, b"replaced").unwrap();
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&link).unwrap(), b"replaced");
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }

    /// An AI app's config can hold keys, and a program that opens the new
    /// file while it is still empty reads what is written to it later.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_replacement_is_private_until_it_gets_the_old_ones_rights() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().unwrap();
        let dir = dir.path();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let plain = dir.join("plain");
        fs::write(&plain, b"").unwrap();

        // With nothing there before, it is a new file like any other.
        let path = dir.join("config.json");
        write_atomic_through_link(&path, b"first", |_, _| Ok(())).unwrap();
        assert_eq!(mode(&path), mode(&plain));

        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let keep = |old: &Path, new: &Path| {
            assert_eq!((mode(old), mode(new)), (0o640, 0o600));
            fs::set_permissions(new, fs::metadata(old)?.permissions())
        };
        write_atomic_through_link(&path, b"second", keep).unwrap();
        assert_eq!(mode(&path), 0o640);
        assert_eq!(fs::read(&path).unwrap(), b"second");

        // Flumen's own files get no rights from `keep`, so they aren't held
        // back either.
        write_atomic(&path, b"third").unwrap();
        assert_eq!(mode(&path), mode(&plain));
    }
}
