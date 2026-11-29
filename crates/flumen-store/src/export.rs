use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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
    fs::write(staged_md, markdown.as_bytes())?;
    if !assets.is_empty() {
        fs::create_dir(staged_dir)?;
    }
    for asset in assets {
        let dest = staged_dir.join(&asset.file_name);
        match &asset.source {
            AssetSource::ImageHash(hash) => fs::write(dest, read_image(*hash)?)?,
            AssetSource::Bytes(bytes) => fs::write(dest, bytes)?,
        }
    }
    Ok(())
}

/// Moves each staged asset over its namesake, then the `.md` last, so the
/// old `.md` keeps linking files that exist until the new one replaces it.
/// The emptied staged folder goes after that, and only if nothing holds it
/// open; the next export's `remove_staged` clears one left behind.
fn swap_in(
    md_path: &Path,
    staged_md: &Path,
    dir: &Path,
    staged_dir: &Path,
    assets: &[Asset],
) -> io::Result<()> {
    if !assets.is_empty() {
        fs::create_dir_all(dir)?;
        for asset in assets {
            fs::rename(
                staged_dir.join(&asset.file_name),
                dir.join(&asset.file_name),
            )?;
        }
    }
    fs::rename(staged_md, md_path)?;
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

/// Writes a self-contained exported file (such as SVG or PNG) atomically via a
/// temporary file beside `path`. If writing or renaming fails, any existing
/// file at `path` stays untouched and no temporary file is left behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged_path = staged(path);
    match fs::remove_file(&staged_path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = fs::write(&staged_path, bytes).and_then(|()| fs::rename(&staged_path, path));
    if written.is_err() {
        let _ = fs::remove_file(&staged_path);
    }
    written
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
        assert!(
            !dir.path().join("ExistingDir.png.export-tmp").exists(),
            "failed atomic write cleans up its temp file"
        );
    }
}
