//! Images for the Local AI tools: what each image in a note is, the
//! picture itself sized for a model to look at, and images a model adds
//! from a file on this PC.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use focus_model::export::{Asset, AssetSource};
use focus_model::{BlockId, BlockKind, BoxId, Document, Image, ImageHash, ImportNote, ParsedBlock};
use focus_store::{ImageStore, PutError, read_image_file};
use serde_json::{Value, json};

use crate::editor::{canvas_image_width, page_image_width, upright_image};

/// The longest side an image is sent at unless the call asks otherwise:
/// enough to read a screenshot, and about what vision models take in.
pub const SEND_SIDE: u32 = 1568;
/// The longest side a call may ask for.
pub const MAX_SEND_SIDE: u32 = 2048;
/// The longest side `read_note` attaches pictures at unless the call asks
/// otherwise: a smaller payload for several images at once.
pub const READ_SIDE: u32 = 768;
/// The most images `read_note` attaches, and the most bytes they take.
pub const ATTACH_MAX: usize = 6;
pub const ATTACH_BYTES: usize = 4 * 1024 * 1024;
/// The largest file a model may add.
const IMPORT_BYTES: u64 = 25 * 1024 * 1024;
/// A PNG over this goes as a JPEG instead.
const PNG_LIMIT: usize = 1536 * 1024;
/// How much of the text around a Pages image is given with it.
const CONTEXT_CHARS: usize = 160;

/// One image in a note: its block, the node it fills on a canvas, and its
/// file.
#[derive(Clone, Debug)]
pub struct NoteImage {
    pub block: BlockId,
    pub node: Option<BoxId>,
    pub image: Image,
    pub alt: String,
}

/// The note's images in reading order.
pub fn images_in(doc: &Document) -> Vec<NoteImage> {
    doc.iter()
        .filter_map(|(block, _)| match block.kind() {
            BlockKind::Image { image, .. } => Some(NoteImage {
                block: block.id(),
                node: block.textbox(),
                image,
                alt: block.alt().to_owned(),
            }),
            _ => None,
        })
        .collect()
}

/// The image `raw` names in `doc`: an image node's id, an image block's id,
/// or a file's hash.
pub fn find_image(doc: &Document, raw: &str) -> Result<NoteImage, String> {
    let raw = raw.trim();
    let images = images_in(doc);
    let found = images.iter().find(|each| {
        each.block.to_string() == raw
            || each.node.is_some_and(|node| node.to_string() == raw)
            || each.image.hash.to_hex() == raw.to_ascii_lowercase()
    });
    found.cloned().ok_or_else(|| {
        let ids: Vec<String> = images
            .iter()
            .map(|each| match each.node {
                Some(node) => node.to_string(),
                None => each.block.to_string(),
            })
            .collect();
        match ids.is_empty() {
            true => "this note has no images".to_owned(),
            false => format!(
                "no image {raw:?} in this note; its images are {}",
                ids.join(", ")
            ),
        }
    })
}

/// What a model is told about an image without seeing it: its ids, pixel
/// size, file format and size, alt text, and on a page the text around it.
pub fn image_meta(store: &ImageStore, doc: &Document, each: &NoteImage) -> Value {
    let mut out = json!({
        "block_id": each.block.to_string(),
        "image_hash": each.image.hash.to_hex(),
        "pixel_width": each.image.size.width.get(),
        "pixel_height": each.image.size.height.get(),
        "alt": each.alt,
    });
    if let Some(node) = each.node {
        out["node_id"] = json!(node.to_string());
    }
    if let Some(format) = store.sniff_ext(each.image.hash) {
        out["format"] = json!(format);
    }
    if let Ok(meta) = std::fs::metadata(store.path(each.image.hash)) {
        out["bytes"] = json!(meta.len());
    }
    if each.node.is_none() {
        let near = |ix: Option<usize>| {
            let block = doc.get(ix?)?;
            let text = block.text().trim();
            (!text.is_empty()).then(|| text.chars().take(CONTEXT_CHARS).collect::<String>())
        };
        if let Some(ix) = doc.index_of(each.block) {
            if let Some(before) = near(ix.checked_sub(1)) {
                out["text_before"] = json!(before);
            }
            if let Some(after) = near(Some(ix + 1)) {
                out["text_after"] = json!(after);
            }
        }
    }
    out
}

/// Fills in what the tools know only from the store: each image's format
/// and file size, beside the ids `document_to_canvas_value` and
/// `block_summary` give.
pub fn annotate(value: &mut Value, store: &ImageStore) {
    match value {
        Value::Object(map) => {
            if let Some(hash) = map
                .get("image_hash")
                .and_then(Value::as_str)
                .and_then(ImageHash::parse)
            {
                if let Some(format) = store.sniff_ext(hash) {
                    map.insert("format".into(), json!(format));
                }
                if let Ok(meta) = std::fs::metadata(store.path(hash)) {
                    map.insert("bytes".into(), json!(meta.len()));
                }
            }
            map.values_mut().for_each(|v| annotate(v, store));
        }
        Value::Array(items) => items.iter_mut().for_each(|v| annotate(v, store)),
        _ => {}
    }
}

/// A Pages export's links to image files it never wrote, pointed at
/// `focus-image:<hash>` instead, which `read_image` takes.
pub fn link_images(markdown: String, assets: &[Asset]) -> String {
    let mut out = markdown;
    for asset in assets {
        let AssetSource::ImageHash(hash) = asset.source else {
            continue;
        };
        let tail = format!("/{}>)", asset.file_name);
        while let Some(end) = out.find(&tail) {
            let Some(start) = out[..end].rfind("(<") else {
                break;
            };
            out.replace_range(
                start..end + tail.len(),
                &format!("(focus-image:{})", hash.to_hex()),
            );
        }
    }
    out
}

/// A picture ready to send: its bytes, MIME type, and pixel size.
pub struct Sent {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub size: [u32; 2],
    /// The part of the image sent, `[x, y, width, height]`, when cropped:
    /// the asked-for crop cut to the image's edge.
    pub crop: Option<[u32; 4]>,
}

/// The stored image upright, cut to `crop` (`[x, y, width, height]` in its
/// pixels) when given, and no longer than `max_side` on its longest side.
/// A PNG that would run large goes as a JPEG.
pub fn picture(bytes: &[u8], crop: Option<[u32; 4]>, max_side: u32) -> Result<Sent, String> {
    let mut image = upright_image(bytes).map_err(|_| "the image file can't be read".to_owned())?;
    let mut cut = None;
    if let Some([x, y, w, h]) = crop {
        let (iw, ih) = (image.width(), image.height());
        if x >= iw || y >= ih || w == 0 || h == 0 {
            return Err(format!(
                "crop [{x}, {y}, {w}, {h}] lies outside the {iw}×{ih} image"
            ));
        }
        let (w, h) = (w.min(iw - x), h.min(ih - y));
        image = image.crop_imm(x, y, w, h);
        cut = Some([x, y, w, h]);
    }
    let side = max_side.clamp(64, MAX_SEND_SIDE);
    if image.width().max(image.height()) > side {
        image = image.thumbnail(side, side);
    }
    let size = [image.width(), image.height()];
    let mut png = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut png), ::image::ImageFormat::Png)
        .map_err(|e| format!("couldn't encode the image: {e}"))?;
    if png.len() <= PNG_LIMIT {
        return Ok(Sent {
            bytes: png,
            mime: "image/png",
            size,
            crop: cut,
        });
    }
    let mut jpeg = Vec::new();
    let rgb = image.to_rgb8();
    ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut Cursor::new(&mut jpeg), 85)
        .encode_image(&rgb)
        .map_err(|e| format!("couldn't encode the image: {e}"))?;
    Ok(Sent {
        bytes: jpeg,
        mime: "image/jpeg",
        size,
        crop: cut,
    })
}

/// An MCP image content block.
pub fn image_content(sent: &Sent) -> Value {
    json!({
        "type": "image",
        "data": base64::engine::general_purpose::STANDARD.encode(&sent.bytes),
        "mimeType": sent.mime,
    })
}

/// Where an image a model names lives: a file on this PC or an image
/// already in Focus.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    File(PathBuf),
    Stored(ImageHash),
}

/// Why a network or device path is refused: opening `\\host\share` makes
/// Windows sign in to that host, which can hand it the user's password
/// hash.
pub const NETWORK_PATH: &str =
    "network and device paths aren't allowed; copy the image to this PC first";

/// What `raw` names: a local file or a stored image, `None` for a web
/// address (left alone; Focus doesn't download images), or why it can't be
/// used: a relative path, a network path, a hash Focus doesn't have.
pub fn source_of(raw: &str) -> Result<Option<Source>, String> {
    let raw = raw
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim();
    let lower = raw.to_ascii_lowercase();
    if raw.is_empty() {
        return Err("no path given; give the full path to an image file, or an image_hash".into());
    }
    if let Some(hex) = lower.strip_prefix("focus-image:") {
        return match ImageHash::parse(hex.trim()) {
            Some(hash) => Ok(Some(Source::Stored(hash))),
            None => Err(no_such_hash(hex.trim())),
        };
    }
    if let Some(hash) = ImageHash::parse(&lower) {
        return Ok(Some(Source::Stored(hash)));
    }
    if raw.len() >= 16 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(no_such_hash(&lower));
    }
    // Refused before anything touches the filesystem.
    let two: String = raw.chars().take(2).collect();
    if two.chars().count() == 2 && two.chars().all(|c| c == '\\' || c == '/') {
        return Err(NETWORK_PATH.into());
    }
    let path = if lower.starts_with("file:") {
        // Only `file:///C:/...`: `file://host/...` names another machine.
        let Some(local) = raw["file:".len()..].strip_prefix("///") else {
            return Err(NETWORK_PATH.into());
        };
        if local.starts_with(['/', '\\']) {
            return Err(NETWORK_PATH.into());
        }
        PathBuf::from(local.replace("%20", " "))
    } else if lower.starts_with("data:") {
        return Err(
            "data: images aren't read; save the image to a file and give its full path".into(),
        );
    } else if has_scheme(raw) {
        return Ok(None);
    } else {
        PathBuf::from(raw)
    };
    use std::path::{Component, Prefix};
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && !matches!(prefix.kind(), Prefix::Disk(_))
    {
        return Err(NETWORK_PATH.into());
    }
    match path.is_absolute() {
        true => Ok(Some(Source::File(path))),
        false => Err(
            r"the path is relative; give the full path, like C:\Users\you\Pictures\shot.png".into(),
        ),
    }
}

fn no_such_hash(hex: &str) -> String {
    format!("no image {hex} is stored in Focus (an image_hash is 64 hex characters)")
}

/// Whether `raw` starts with a URL scheme such as `https:`; a drive letter
/// (`C:`) is one letter, so it isn't one.
fn has_scheme(raw: &str) -> bool {
    let Some(colon) = raw.find(':') else {
        return false;
    };
    let scheme = &raw[..colon];
    scheme.len() >= 2
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// Stores the image `source` names and gives it back with its size. A file
/// must be a PNG, JPEG, GIF, WebP, or BMP of at most 25 MB; a stored image
/// must be in Focus.
pub fn import(store: &ImageStore, source: &Source) -> Result<Image, String> {
    let bytes = match source {
        Source::Stored(hash) => store
            .read(*hash)
            .map_err(|_| format!("no image {} is stored in Focus", hash.to_hex()))?,
        Source::File(path) => read_file(path)?,
    };
    store.put(&bytes).map_err(|e| put_error(e, source))
}

/// The file names Focus adds as images, checked before the file is touched.
const IMAGE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp"];

/// Why a file can't be added. Missing, unreadable, a folder, too big and not
/// an image all get these same words, so a caller can't learn from them
/// which paths exist on the PC.
fn no_image_at(path: &Path) -> String {
    format!(
        r"no PNG, JPEG, GIF, WebP, or BMP image of up to 25 MB that Focus can read is at {}; check the path, or give the full path of an image on this PC, like C:\Users\you\Pictures\shot.png",
        path.display()
    )
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let named_as_image = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
    if !named_as_image {
        return Err(format!(
            "{} isn't named as an image; Focus adds only files ending in .png, .jpg, .jpeg, .jfif, .gif, .webp, or .bmp",
            path.display()
        ));
    }
    let meta = std::fs::metadata(path).map_err(|_| no_image_at(path))?;
    if !meta.is_file() || meta.len() > IMPORT_BYTES {
        return Err(no_image_at(path));
    }
    read_image_file(path).map_err(|e| match e {
        PutError::TooLarge => put_error(e, &Source::File(path.to_owned())),
        PutError::NotAnImage | PutError::Io(_) => no_image_at(path),
    })
}

fn put_error(error: PutError, source: &Source) -> String {
    let what = match source {
        Source::File(path) => path.display().to_string(),
        Source::Stored(hash) => hash.to_hex(),
    };
    match error {
        PutError::NotAnImage => format!("{what} is not a PNG, JPEG, GIF, WebP, or BMP image"),
        PutError::TooLarge => format!("{what} is too large an image"),
        PutError::Io(e) => format!("can't read {what}: {e}"),
    }
}

/// One Markdown line that is only an image: its alt text and target.
fn image_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    let rest = line.strip_prefix("![")?.strip_suffix(')')?;
    let split = rest.rfind("](")?;
    let alt = rest[..split].replace("\\]", "]").replace("\\[", "[");
    Some((alt, rest[split + 2..].to_owned()))
}

/// Markdown split at its image lines that name a local file or a stored
/// image: text runs, and each image with its alt text, each with the input
/// line it starts on, counting from 1.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Piece {
    Text {
        text: String,
        line: usize,
    },
    Image {
        alt: String,
        source: Source,
        line: usize,
    },
}

/// The pieces of `markdown`. An image line naming a relative path, a
/// network path, or a hash Focus doesn't have is an error giving its line;
/// one naming a web address stays text, which the parser notes.
pub fn pieces(markdown: &str) -> Result<Vec<Piece>, String> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut text_line = 1;
    let mut fence = false;
    for (ix, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
        }
        let image = match (!fence).then(|| image_line(line)).flatten() {
            Some((alt, target)) => match source_of(&target) {
                Ok(source) => source.map(|source| (alt, source)),
                Err(why) => return Err(format!("line {}: image \"{target}\": {why}", ix + 1)),
            },
            None => None,
        };
        match image {
            Some((alt, source)) => {
                if !text.trim().is_empty() {
                    out.push(Piece::Text {
                        text: std::mem::take(&mut text),
                        line: text_line,
                    });
                }
                text.clear();
                text_line = ix + 2;
                out.push(Piece::Image {
                    alt,
                    source,
                    line: ix + 1,
                });
            }
            None => {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    if !text.trim().is_empty() {
        out.push(Piece::Text {
            text,
            line: text_line,
        });
    }
    Ok(out)
}

/// Whether the pieces hold an image to store.
pub fn has_images(pieces: &[Piece]) -> bool {
    pieces
        .iter()
        .any(|piece| matches!(piece, Piece::Image { .. }))
}

/// Pieces as Pages blocks, each image stored and shown at the width it
/// would land at when dropped in, with a note for each thing the Markdown
/// had that Focus converted, its line counted in the whole input.
pub fn page_blocks(
    store: Option<&ImageStore>,
    pieces: Vec<Piece>,
) -> Result<(Vec<ParsedBlock>, Vec<ImportNote>), String> {
    let mut blocks = Vec::new();
    let mut notes = Vec::new();
    for piece in pieces {
        match piece {
            Piece::Text { text, line } => {
                let (parsed, found) = focus_model::parse_markdown_report(&text);
                blocks.extend(parsed);
                notes.extend(found.into_iter().map(|note| ImportNote {
                    line: note.line + line - 1,
                    ..note
                }));
            }
            Piece::Image { alt, source, line } => {
                let store = store.ok_or_else(|| "images can't be stored right now".to_owned())?;
                let image = import(store, &source).map_err(|e| format!("line {line}: {e}"))?;
                blocks.push(ParsedBlock::image(image, page_image_width(image), &alt));
            }
        }
    }
    Ok((blocks, notes))
}

/// Stores every `"image"` a canvas node names by a path or a hash, and puts
/// `{"hash", "pixel_width", "pixel_height"}` in its place. A node with an
/// image and no `width` takes the width an image dropped in would.
/// Stores each image node's file, or finds its hash, in the list at `field`
/// (such as `canvas.nodes`), whose errors name the node by its place there.
pub fn resolve_canvas_images(
    nodes: Option<&mut Value>,
    store: &ImageStore,
    field: &str,
) -> Result<(), String> {
    let Some(Value::Array(nodes)) = nodes else {
        return Ok(());
    };
    for (ix, node) in nodes.iter_mut().enumerate() {
        let Some(map) = node.as_object_mut() else {
            continue;
        };
        let raw = match map.get("image") {
            Some(Value::String(raw)) => raw.clone(),
            Some(Value::Object(obj)) => match obj.get("hash").and_then(Value::as_str) {
                Some(hash) => hash.to_owned(),
                None => continue,
            },
            _ => continue,
        };
        let at = format!("{field}[{ix}].image");
        let source = source_of(&raw)
            .map_err(|why| format!("{at} \"{raw}\": {why}"))?
            .ok_or_else(|| {
                format!("{at} \"{raw}\": give an absolute path to a file on this PC, or the image_hash of an image already in Focus; Focus doesn't download images")
            })?;
        let image = import(store, &source).map_err(|why| format!("{at}: {why}"))?;
        map.insert(
            "image".into(),
            json!({
                "hash": image.hash.to_hex(),
                "pixel_width": image.size.width.get(),
                "pixel_height": image.size.height.get(),
            }),
        );
        if !map.contains_key("width") {
            map.insert("width".into(), json!(canvas_image_width(image)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_lines_split_markdown_and_keep_web_images_as_text() {
        let hash = "ab".repeat(32);
        let md = format!(
            "# Shots\n\n![The login](C:\\shots\\login.png)\nBetween\n![web](https://x.test/a.png)\n```\n![in code](C:\\a.png)\n```\n![reuse](focus-image:{hash})\n"
        );
        let got = pieces(&md).unwrap();
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!(
            got[0],
            Piece::Text {
                text: "# Shots\n\n".into(),
                line: 1
            }
        );
        assert_eq!(
            got[1],
            Piece::Image {
                alt: "The login".into(),
                source: Source::File(PathBuf::from(r"C:\shots\login.png")),
                line: 3,
            }
        );
        let Piece::Text { text: middle, line } = &got[2] else {
            panic!("text between");
        };
        assert_eq!(*line, 4);
        assert!(middle.contains("https://x.test/a.png") && middle.contains("in code"));
        assert_eq!(
            got[3],
            Piece::Image {
                alt: "reuse".into(),
                source: Source::Stored(ImageHash::parse(&hash).unwrap()),
                line: 9,
            }
        );
        assert_eq!(
            source_of("file:///C:/My%20Shots/a.png"),
            Ok(Some(Source::File(PathBuf::from("C:/My Shots/a.png"))))
        );
        assert_eq!(source_of("https://x.test/a.png"), Ok(None));
    }

    #[test]
    fn a_page_image_line_that_cant_be_used_names_its_line() {
        let err = |md: &str| pieces(md).unwrap_err();
        let relative = err("# A\n\n![shot](shots/a.png)");
        assert!(
            relative.starts_with("line 3: image \"shots/a.png\": the path is relative"),
            "{relative}"
        );
        let short = err("![x](focus-image:abc123)");
        assert!(
            short.starts_with("line 1: ") && short.contains("no image abc123 is stored"),
            "{short}"
        );
        let hexish = err("Text\n![x](0123456789abcdef0123)");
        assert!(
            hexish.starts_with("line 2: ") && hexish.contains("is stored in Focus"),
            "{hexish}"
        );
        assert!(err("![x](data:image/png;base64,AAAA)").contains("data: images"));
        assert!(err("![x](C:shot.png)").contains("relative"));
    }

    #[test]
    fn a_web_image_on_a_page_stays_text_with_a_note() {
        let pieces = pieces("Intro\n\n![chart](https://x.test/c.png)").unwrap();
        let (blocks, notes) = page_blocks(None, pieces).unwrap();
        assert_eq!(blocks[1].text, "chart (https://x.test/c.png)");
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].line, notes[0].construct), (3, "web image"));
        assert!(notes[0].became.contains("doesn't download"));
    }

    #[test]
    fn notes_after_an_image_count_lines_in_the_whole_input() {
        let hash = "ab".repeat(32);
        let md = format!("![a](focus-image:{hash})\nText\n\n~~gone~~");
        let got = pieces(&md).unwrap();
        let Piece::Text { text, line } = &got[1] else {
            panic!("{got:?}");
        };
        let (_, notes) = focus_model::parse_markdown_report(text);
        let strike = notes.iter().find(|n| n.construct == "strikethrough").unwrap();
        assert_eq!(strike.line + line - 1, 4);
    }

    #[test]
    fn network_and_device_paths_are_refused_before_any_file_is_touched() {
        for raw in [
            r"\\localhost\c$\Windows\win.ini",
            r"\\attacker\share\x.png",
            "//host/share/x.png",
            r"\\?\C:\x.png",
            r"\\.\pipe\x",
            r"/\host\x.png",
            "file://host/share/x.png",
            "file:////host/share/x.png",
            "<\\\\host\\x.png>",
        ] {
            assert_eq!(source_of(raw), Err(NETWORK_PATH.to_owned()), "{raw}");
        }
        // A canvas node gets the same refusal.
        let store = ImageStore::new(std::env::temp_dir().join("focus-no-such-store"));
        let mut nodes = json!([{ "image": r"\\host\share\x.png" }]);
        let err = resolve_canvas_images(Some(&mut nodes), &store, "canvas.nodes").unwrap_err();
        assert!(err.contains(NETWORK_PATH), "{err}");
        // The error names the node by its place in the call.
        assert!(err.starts_with("canvas.nodes[0].image "), "{err}");
        let mut web = json!([{ "text": "x" }, { "image": "https://x.test/a.png" }]);
        let err =
            resolve_canvas_images(Some(&mut web), &store, "canvas_ops.add_nodes").unwrap_err();
        assert!(err.contains("doesn't download"), "{err}");
        assert!(err.starts_with("canvas_ops.add_nodes[1].image "), "{err}");
    }

    #[test]
    fn a_file_that_cant_be_added_says_the_same_whatever_is_there() {
        let dir = std::env::temp_dir().join(format!("focus-no-probe-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder.png")).unwrap();
        std::fs::write(dir.join("text.png"), "not an image").unwrap();
        let said = |name: &str| {
            let path = dir.join(name);
            let err = read_file(&path).unwrap_err();
            err.replace(&path.display().to_string(), "PATH")
        };
        let missing = said("missing.png");
        assert!(missing.starts_with("no PNG, JPEG"), "{missing}");
        assert_eq!(said("text.png"), missing);
        assert_eq!(said("folder.png"), missing);
        // A name that isn't an image's is refused before the file is opened.
        std::fs::write(dir.join("win.ini"), "[fonts]").unwrap();
        assert!(said("win.ini").contains("isn't named as an image"));
        assert!(said("no-extension").contains("isn't named as an image"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_is_cropped_and_shrunk_to_send() {
        let mut png = Vec::new();
        ::image::RgbaImage::from_pixel(3000, 1000, ::image::Rgba([10, 20, 30, 255]))
            .write_to(&mut Cursor::new(&mut png), ::image::ImageFormat::Png)
            .unwrap();
        let whole = picture(&png, None, SEND_SIDE).unwrap();
        assert_eq!(whole.size, [1568, 523]);
        assert_eq!(whole.mime, "image/png");
        let part = picture(&png, Some([2900, 900, 400, 400]), SEND_SIDE).unwrap();
        assert_eq!(part.size, [100, 100]);
        assert_eq!(part.crop, Some([2900, 900, 100, 100]));
        assert!(picture(&png, Some([3000, 0, 10, 10]), SEND_SIDE).is_err());
    }

    #[test]
    fn exported_image_paths_point_at_focus_images() {
        let hash = ImageHash::parse(&"cd".repeat(32)).unwrap();
        let assets = vec![Asset {
            file_name: "image-1.png".into(),
            source: AssetSource::ImageHash(hash),
        }];
        let md = "Before\n\n![A chart](<Note files/image-1.png>)\n".to_owned();
        let linked = link_images(md, &assets);
        assert_eq!(
            linked,
            format!("Before\n\n![A chart](focus-image:{})\n", hash.to_hex())
        );
    }
}
