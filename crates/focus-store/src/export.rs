use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use focus_model::export::{Asset, AssetSource, Drawing, files_dir_name};
use focus_model::{Document, ImageHash};

use crate::ImageStore;

/// The sibling `<name> files/` folder path for a `.md` file path.
pub fn files_dir(md_path: &Path) -> PathBuf {
    let stem = md_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    md_path.with_file_name(files_dir_name(stem))
}

/// Writes the exported `.md` file and, when `assets` is non-empty, creates
/// the sibling `<name> files/` folder and writes each asset into it.
pub fn write_markdown(
    md_path: &Path,
    markdown: &str,
    assets: &[Asset],
    mut read_image: impl FnMut(ImageHash) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    if !assets.is_empty() {
        let dir = files_dir(md_path);
        fs::create_dir_all(&dir)?;
        for asset in assets {
            let dest = dir.join(&asset.file_name);
            match &asset.source {
                AssetSource::ImageHash(hash) => {
                    let bytes = read_image(*hash)?;
                    fs::write(dest, bytes)?;
                }
                AssetSource::Bytes(bytes) => {
                    fs::write(dest, bytes)?;
                }
            }
        }
    }
    fs::write(md_path, markdown.as_bytes())
}

/// Exports `doc` and `drawings` to `md_path` and its sibling `<name> files/`
/// folder, reading image extensions and bytes from `images`.
pub fn export_markdown(
    md_path: &Path,
    doc: &Document,
    drawings: Vec<Drawing>,
    images: &ImageStore,
) -> io::Result<()> {
    let stem = md_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    let (md, assets) =
        focus_model::export::markdown(doc, stem, drawings, |hash| images.sniff_ext(hash));
    write_markdown(md_path, &md, &assets, |hash| images.read(hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    use focus_model::{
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
        let (md, assets) = focus_model::export::markdown(&doc, "My Notes", vec![], |_| "png");

        write_markdown(&md_path, &md, &assets, |_| {
            panic!("no image should be read")
        })
        .unwrap();

        assert_eq!(fs::read_to_string(&md_path).unwrap(), "Hello world\n");
        assert!(!files_dir(&md_path).exists(), "no asset folder created");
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
}
