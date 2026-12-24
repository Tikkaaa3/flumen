//! **Open a folder...**: a folder of notes, an Obsidian vault or any folder
//! of Markdown, read on a background thread into the files
//! `Library::import_vault` brings in as one batch. A `.canvas` file opened
//! alone comes through here too.
//!
//! The walk stays inside the folder: it never follows a link or a junction,
//! an embed or a canvas's file node only ever names a file the walk found,
//! and nothing is written into the folder.

use crate::i18n::tr;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use flumen_model::{
    CanvasShapeSpec, CanvasSpec, FrontMatter, Image, Look, ParsedBlock, ShapeKind, VaultBody,
    VaultFile, WebUrl, hash_tags, parse_canvas_markdown, parse_markdown_report, read_front_matter,
};
use flumen_store::ImageStore;
use serde_json::{Map, Value, json};

use crate::editor::{canvas_image_width, page_image_width};
use crate::platform::{DOT_FILES_HIDE, name_text};

/// The most notes one folder brings in. The rest are counted in the notice.
pub const MAX_FILES: usize = 5_000;
/// How deep the walk goes into subfolders.
const MAX_DEPTH: usize = 32;
/// The largest Markdown, text, or `.canvas` file read, as **Open** reads one.
pub const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
/// The largest image read.
const MAX_IMAGE_BYTES: u64 = 25 * 1024 * 1024;
/// The most one folder's files may hold in all; the files past it aren't
/// read, and the notice says so.
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
/// The most folders the walk visits, subfolders counted; past it the walk
/// stops, and the notice says so.
const MAX_DIRS: usize = 20_000;
/// How far from the origin a canvas's node may sit, inside the canvas's reach.
const REACH: f32 = 900_000.;

const IMAGES: [&str; 7] = ["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp"];

/// What a file in the folder is to Flumen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileKind {
    Markdown,
    Text,
    Canvas,
    Image,
}

fn file_kind(name: &str) -> Option<FileKind> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" => Some(FileKind::Markdown),
        "txt" => Some(FileKind::Text),
        "canvas" => Some(FileKind::Canvas),
        e if IMAGES.contains(&e) => Some(FileKind::Image),
        _ => None,
    }
}

/// A file the walk found: where it is in the folder, joined by `/`, and on
/// disk.
#[derive(Clone, Debug)]
struct Found {
    rel: String,
    path: PathBuf,
    kind: FileKind,
}

/// What reading a folder gave.
pub struct FolderPlan {
    /// The folder's own name, which its Flumen folder takes.
    pub root: String,
    pub files: Vec<VaultFile>,
    /// What was left out and why, one line each, for the notice.
    pub left_out: Vec<String>,
    /// How many files had Markdown Flumen has no place for, so it changed.
    pub changed: usize,
}

/// The files of `root` and its subfolders, in path order, and what was left
/// out: links (never followed), folders past `MAX_DEPTH`, files Flumen
/// doesn't open, files past `MAX_FILES`, and every folder past `MAX_DIRS`.
/// Folders whose name starts with `.`, as Obsidian's `.obsidian` settings,
/// are passed over without a word, and so are a Mac's hidden files.
fn walk(root: &Path, left_out: &mut Vec<String>) -> Vec<Found> {
    let mut found = vec![];
    let mut links = 0usize;
    let mut other = 0usize;
    let mut over = 0usize;
    let mut dirs = 0usize;
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        dirs += 1;
        if dirs > MAX_DIRS {
            left_out.push(trf!(
                "every folder past the first {count} (Flumen stopped looking there)",
                count = MAX_DIRS
            ));
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            left_out.push(trf!(
                "{folder} (Flumen couldn’t read the folder)",
                folder = shown(&prefix)
            ));
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = name_text(&entry.file_name());
            let rel = format!("{prefix}{name}");
            if kind.is_symlink() {
                links += 1;
            } else if kind.is_dir() {
                if name.starts_with('.') {
                    continue;
                }
                if depth + 1 > MAX_DEPTH {
                    left_out.push(trf!(
                        "{folder} (more than {depth} folders deep)",
                        folder = rel,
                        depth = MAX_DEPTH
                    ));
                    continue;
                }
                stack.push((entry.path(), format!("{rel}/"), depth + 1));
            } else if name.starts_with('.') && (DOT_FILES_HIDE || is_mac_side_file(&entry.path())) {
                continue;
            } else if let Some(kind) = file_kind(&name) {
                if found.len() >= MAX_FILES {
                    over += 1;
                    continue;
                }
                found.push(Found {
                    rel,
                    path: entry.path(),
                    kind,
                });
            } else {
                other += 1;
            }
        }
    }
    if links > 0 {
        left_out.push(trn!(
            "{count} link (Flumen doesn’t follow links)",
            "{count} links (Flumen doesn’t follow links)",
            links
        ));
    }
    if other > 0 {
        left_out.push(trn!(
            "{count} other file Flumen doesn’t open, such as PDFs",
            "{count} other files Flumen doesn’t open, such as PDFs",
            other
        ));
    }
    if over > 0 {
        left_out.push(trn!(
            "{count} more file past the first {most}",
            "{count} more files past the first {most}",
            over,
            most = MAX_FILES
        ));
    }
    // Path order, a Markdown file before another file of its name, so a
    // `[[link]]` to that name finds the Markdown note.
    found.sort_by_key(|f| {
        let lower = f.rel.to_lowercase();
        let (stem, _) = lower
            .rsplit_once('.')
            .map_or((lower.clone(), String::new()), |(s, e)| {
                (s.to_owned(), e.to_owned())
            });
        (stem, f.kind != FileKind::Markdown, lower)
    });
    found
}

fn shown(prefix: &str) -> String {
    match prefix.trim_end_matches('/') {
        "" => tr("The folder").to_owned(),
        name => name.to_owned(),
    }
}

/// Whether the file at `path` is one a Mac makes on a USB stick beside
/// `note.md`, named `._note.md`. It holds what the stick has no room for,
/// such as the file's tags, and nothing to read.
fn is_mac_side_file(path: &Path) -> bool {
    use std::io::Read;
    let named = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("._"));
    let mut start = [0; 4];
    named
        && std::fs::File::open(path).is_ok_and(|mut file| file.read_exact(&mut start).is_ok())
        && start == [0, 5, 0x16, 7]
}

/// The files the walk found, by path and by name, which an embed or a
/// canvas's file node is looked up in. Nothing else on disk can be named.
struct Index {
    by_rel: HashMap<String, usize>,
    by_name: HashMap<String, usize>,
}

impl Index {
    fn of(found: &[Found]) -> Index {
        let mut by_rel = HashMap::new();
        let mut by_name = HashMap::new();
        for (ix, f) in found.iter().enumerate() {
            let lower = f.rel.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or(&lower).to_owned();
            by_rel.insert(lower, ix);
            by_name.entry(name).or_insert(ix);
        }
        Index { by_rel, by_name }
    }

    /// The file `target` names, from a file in folder `from` (its path in
    /// the folder, ending in `/`, or empty): beside it, from the folder's
    /// top, or anywhere by its name alone, as Obsidian finds an embed. A
    /// target that climbs out of the folder names nothing.
    fn find(&self, target: &str, from: &str) -> Option<usize> {
        let target = target.trim().replace('\\', "/").replace("%20", " ");
        if target.is_empty() || target.contains(':') || target.starts_with('/') {
            return None;
        }
        let lower = name_text(target.as_ref()).to_lowercase();
        if let Some(joined) = join(from, &lower)
            && let Some(ix) = self.by_rel.get(&joined)
        {
            return Some(*ix);
        }
        if let Some(joined) = join("", &lower)
            && let Some(ix) = self.by_rel.get(&joined)
        {
            return Some(*ix);
        }
        let name = lower.rsplit('/').next()?;
        self.by_name.get(name).copied()
    }
}

/// `target` read from folder `from`, `.` and `..` worked out, or `None` when
/// it climbs above the folder's top.
fn join(from: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').filter(|p| !p.is_empty()).collect();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The folder a file sits in, as its path ending in `/`, or empty at the top.
fn folder_of(rel: &str) -> &str {
    rel.rfind('/').map_or("", |ix| &rel[..=ix])
}

/// One line of Markdown that is only an image or another note, embedded:
/// `![[target]]`, `![[target|300]]`, or `![alt](target)`. Gives the alt
/// text and the target.
fn embed_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if let Some(inner) = line.strip_prefix("![[").and_then(|l| l.strip_suffix("]]")) {
        let (target, _) = inner.split_once('|').unwrap_or((inner, ""));
        return Some((String::new(), target.to_owned()));
    }
    let rest = line.strip_prefix("![")?.strip_suffix(')')?;
    let split = rest.rfind("](")?;
    let target = rest[split + 2..].trim();
    let target = target
        .strip_prefix('<')
        .and_then(|t| t.strip_suffix('>'))
        .unwrap_or(target);
    Some((rest[..split].to_owned(), target.to_owned()))
}

/// A Markdown file's text split at its embed lines.
enum Piece {
    Text(String),
    Image { alt: String, file: usize },
}

/// `body` split at each line that embeds an image the folder holds. An
/// embedded note, `![[Plan]]`, becomes a link to it; an image the folder
/// doesn't hold stays text.
fn pieces(body: &str, from: &str, index: &Index, found: &[Found]) -> Vec<Piece> {
    let mut out = vec![];
    let mut text = String::new();
    let mut fence = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
        }
        let embed = (!fence).then(|| embed_line(line)).flatten();
        match embed {
            Some((alt, target)) if !target.contains("://") => {
                match index.find(&target, from) {
                    Some(file) if found[file].kind == FileKind::Image => {
                        if !text.trim().is_empty() {
                            out.push(Piece::Text(std::mem::take(&mut text)));
                        }
                        text.clear();
                        out.push(Piece::Image { alt, file });
                    }
                    _ if line.trim_start().starts_with("![[") => {
                        // An embedded note, or a file Flumen can't show: a
                        // link to it, which finds a note of its name.
                        text.push_str(&line.trim().replacen("![[", "[[", 1));
                        text.push('\n');
                    }
                    _ => {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
            }
            _ => {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    if !text.trim().is_empty() {
        out.push(Piece::Text(text));
    }
    out
}

/// Reads a text file of at most `MAX_TEXT_BYTES`, its line endings made
/// `\n` and a byte-order mark taken off.
fn read_text(path: &Path) -> Result<String, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(tr("it isn’t a file").into());
    }
    if meta.len() > MAX_TEXT_BYTES {
        return Err(tr("it is larger than 4 MB").into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .replace("\r\n", "\n"))
}

/// How much of `MAX_TOTAL_BYTES` the files read so far took, and how many
/// files weren't read once it ran out.
#[derive(Default)]
struct Budget {
    read: u64,
    past: usize,
}

impl Budget {
    /// Whether the file at `path` still fits, counting it in when it does.
    /// One that doesn't, and every file after it, isn't read.
    fn take(&mut self, path: &Path) -> bool {
        if self.past > 0 {
            self.past += 1;
            return false;
        }
        let len = std::fs::symlink_metadata(path).map_or(0, |meta| meta.len());
        if self.read + len > MAX_TOTAL_BYTES {
            self.past = 1;
            return false;
        }
        self.read += len;
        true
    }
}

/// Stores an image file the walk found, once, however many notes show it.
struct Stored<'a> {
    store: &'a ImageStore,
    images: HashMap<usize, Option<Image>>,
    budget: Budget,
}

impl Stored<'_> {
    fn get(&mut self, ix: usize, found: &[Found], left_out: &mut Vec<String>) -> Option<Image> {
        if let Some(image) = self.images.get(&ix) {
            return *image;
        }
        if !self.budget.take(&found[ix].path) {
            self.images.insert(ix, None);
            return None;
        }
        let image = match read_image(&found[ix].path)
            .and_then(|bytes| self.store.put(&bytes).map_err(put_error))
        {
            Ok(image) => Some(image),
            Err(why) => {
                left_out.push(trf!("{file} ({why})", file = found[ix].rel, why = why));
                None
            }
        };
        self.images.insert(ix, image);
        image
    }
}

fn read_image(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(tr("it isn’t a file").into());
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(tr("it is larger than 25 MB").into());
    }
    flumen_store::read_image_file(path).map_err(put_error)
}

/// Why an image wasn't stored, in words.
fn put_error(error: flumen_store::PutError) -> String {
    match error {
        flumen_store::PutError::NotAnImage => {
            tr("it isn’t a PNG, JPEG, GIF, WebP, or BMP image").into()
        }
        flumen_store::PutError::TooLarge => tr("the image is too large").into(),
        flumen_store::PutError::Io(error) => error.to_string(),
    }
}

/// Each frame's key in a spec and its title.
pub type Frames = Vec<(String, String)>;

/// A `.canvas` file read alone: its spec, its frames, and what was left out.
pub type CanvasRead = (CanvasSpec, Frames, Vec<String>);

/// What a `.canvas` file node names: an image, a note to link to by the
/// name a `[[link]]` gives it, or nothing Flumen can show.
pub enum Linked {
    Image(Image),
    Note(String),
    Missing,
}

/// The note a `.canvas` file holds, with what was left out of it. `find`
/// says what each file node names.
pub fn canvas_spec(
    value: &Value,
    find: &mut dyn FnMut(&str) -> Linked,
    left_out: &mut Vec<String>,
) -> Result<(CanvasSpec, Frames), String> {
    let obj = value.as_object().ok_or(tr("it isn’t a JSON Canvas file"))?;
    let empty = vec![];
    let nodes = obj.get("nodes").and_then(Value::as_array).unwrap_or(&empty);
    let mut text_nodes = vec![];
    let mut frames = vec![];
    let mut frame_shapes = vec![];
    let mut ids: HashMap<String, bool> = HashMap::new();
    for (ix, node) in nodes.iter().enumerate() {
        let Some(node) = node.as_object() else {
            continue;
        };
        let id = node
            .get("id")
            .and_then(Value::as_str)
            .map_or_else(|| format!("node-{ix}"), str::to_owned);
        let num = |key: &str, or: f32| {
            node.get(key)
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .unwrap_or(or)
        };
        let x = num("x", 0.).clamp(-REACH, REACH);
        let y = num("y", 0.).clamp(-REACH, REACH);
        let width = num("width", 250.).clamp(16., 1_600.);
        let height = num("height", 60.).clamp(16., 100_000.);
        let mut out = Map::new();
        out.insert("id".into(), json!(id));
        out.insert("x".into(), json!(x));
        out.insert("y".into(), json!(y));
        out.insert("width".into(), json!(width.max(80.)));
        if let Some(color) = node.get("color") {
            out.insert("color".into(), color.clone());
        }
        let kind = node.get("type").and_then(Value::as_str).unwrap_or("text");
        match kind {
            "text" => {
                let text = node.get("text").and_then(Value::as_str).unwrap_or("");
                out.insert("text".into(), json!(text));
                // A text node keeps the height the file gave it, as the
                // least height of its box; its text can still run taller.
                if node.get("height").is_some() {
                    out.insert("height".into(), json!(height));
                }
            }
            "file" => {
                let file = node.get("file").and_then(Value::as_str).unwrap_or("");
                match find(file) {
                    Linked::Image(image) => {
                        out.insert("width".into(), json!(width));
                        out.insert(
                            "image".into(),
                            json!({
                                "hash": image.hash.to_hex(),
                                "pixel_width": image.size.width.get(),
                                "pixel_height": image.size.height.get(),
                            }),
                        );
                    }
                    // A note card, which the import looks up by the file's
                    // name as a `[[link]]` finds it.
                    Linked::Note(name) => {
                        out.insert("note".into(), json!(name));
                        if node.get("height").is_some() {
                            out.insert("height".into(), json!(height));
                        }
                    }
                    Linked::Missing => {
                        let name = file.rsplit('/').next().unwrap_or(file);
                        left_out.push(trf!(
                            "{name} on the canvas (Flumen can’t show it)",
                            name = name
                        ));
                        out.insert("text".into(), json!(escape(name)));
                    }
                }
            }
            // A link card, when its address is one a link card opens, with
            // the title Flumen writes beside it.
            "link" => {
                let url = node.get("url").and_then(Value::as_str).unwrap_or("");
                match WebUrl::parse(url) {
                    Some(url) => {
                        out.insert("url".into(), json!(url.as_str()));
                        if let Some(title) = node.get("title").and_then(Value::as_str) {
                            out.insert("title".into(), json!(title));
                        }
                    }
                    None => {
                        out.insert("text".into(), json!(escape(url)));
                    }
                }
            }
            "group" => {
                let label = node.get("label").and_then(Value::as_str).unwrap_or("");
                frames.push((id.clone(), label.to_owned()));
                // A group keeps its colour as its frame's edge, which tints
                // what it holds faintly.
                let color = node
                    .get("color")
                    .and_then(Value::as_str)
                    .and_then(crate::mcp::parse_tint);
                let look = Look {
                    stroke: color.map_or(Look::frame().stroke, flumen_model::InkColor::Tint),
                    ..Look::frame()
                };
                frame_shapes.push(CanvasShapeSpec {
                    title: String::new(),
                    key: Some(id.clone()),
                    kind: ShapeKind::Frame,
                    x,
                    y,
                    width: num("width", 400.).clamp(16., 2. * REACH),
                    height,
                    angle: 0.,
                    look,
                    layer: None,
                    label: None,
                });
                ids.insert(id, true);
                continue;
            }
            other => {
                left_out.push(trf!("a {other} node on the canvas", other = other));
                continue;
            }
        }
        ids.insert(id, false);
        text_nodes.push(Value::Object(out));
    }
    let edges: Vec<Value> = obj
        .get("edges")
        .and_then(Value::as_array)
        .unwrap_or(&empty)
        .iter()
        .filter_map(|edge| {
            let mut edge = edge.as_object()?.clone();
            let from = edge.get("fromNode")?.as_str()?.to_owned();
            let to = edge.get("toNode")?.as_str()?.to_owned();
            if from == to {
                return None;
            }
            for (key, end) in [("from", &from), ("to", &to)] {
                if *ids.get(end)? {
                    let id = edge.remove(&format!("{key}Node"))?;
                    edge.insert(format!("{key}Shape"), id);
                }
            }
            Some(Value::Object(edge))
        })
        .collect();
    let mut spec = crate::mcp::parse_canvas_spec(&json!({ "nodes": text_nodes, "edges": edges }))?;
    spec.shapes.splice(0..0, frame_shapes);
    Ok((spec, frames))
}

/// Text as Markdown shows it as written.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' | '~' | '='
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A file's path in the folder without its extension, as a `[[link]]`
/// names it.
fn link_name(rel: &str) -> String {
    match rel.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => stem.to_owned(),
        _ => rel.to_owned(),
    }
}

/// How many files Flumen opens folder `root` holds, as **Open a folder...**
/// would read them, for the question a dropped folder asks first.
pub fn count_files(root: &Path) -> usize {
    walk(root, &mut vec![]).len()
}

/// Reads folder `root` into the notes it holds. Runs on a background thread:
/// it reads files and stores images, and touches nothing else.
/// What a file gives its note besides its body: its tags, its other names,
/// and its details.
type Card = (Vec<String>, Vec<String>, Vec<(String, String)>);

pub fn read_folder(root: &Path, store: &ImageStore) -> FolderPlan {
    let mut left_out = vec![];
    let found = walk(root, &mut left_out);
    let index = Index::of(&found);
    let mut stored = Stored {
        store,
        images: HashMap::new(),
        budget: Budget::default(),
    };
    let mut changed = 0;
    // The notes, and which images a note shows, which then make no note of
    // their own.
    let mut shown_images: Vec<bool> = vec![false; found.len()];
    // Each note: its file, its tags, other names, and details, and its body.
    let mut notes: Vec<(usize, Card, VaultBody)> = vec![];
    for (ix, file) in found.iter().enumerate() {
        let from = folder_of(&file.rel);
        if file.kind != FileKind::Image && !stored.budget.take(&file.path) {
            continue;
        }
        match file.kind {
            FileKind::Markdown | FileKind::Text => {
                let text = match read_text(&file.path) {
                    Ok(text) => text,
                    Err(why) => {
                        left_out.push(trf!("{file} ({why})", file = file.rel, why = why));
                        continue;
                    }
                };
                let markdown = file.kind == FileKind::Markdown;
                // Front matter's tags tag the note, its aliases and a
                // `title:` other than the file's name are its other names
                // (the note drops one that is its title), and its other
                // keys its details. A nested value is left out, and the
                // file counts as changed.
                let (body, front) = match markdown {
                    true => read_front_matter(&text),
                    false => (text.as_str(), FrontMatter::default()),
                };
                let mut tags = front.tags.clone();
                let names = front.names_for("");
                let details = front.details.clone();
                let nested = !front.left_out.is_empty();
                let mut blocks: Vec<ParsedBlock> = vec![];
                let mut notes_seen = false;
                for piece in pieces(body, from, &index, &found) {
                    match piece {
                        Piece::Text(text) if markdown => {
                            let (parsed, found_notes) = parse_markdown_report(&text);
                            notes_seen |= !found_notes.is_empty();
                            blocks.extend(parsed);
                        }
                        Piece::Text(text) => blocks.extend(parse_canvas_markdown(&text)),
                        Piece::Image { alt, file } => {
                            shown_images[file] = true;
                            if let Some(image) = stored.get(file, &found, &mut left_out) {
                                blocks.push(ParsedBlock::image(
                                    image,
                                    page_image_width(image),
                                    &alt,
                                ));
                            }
                        }
                    }
                }
                changed += (notes_seen || nested) as usize;
                for tag in hash_tags(&blocks) {
                    if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                        tags.push(tag);
                    }
                }
                notes.push((ix, (tags, names, details), VaultBody::Page(blocks)));
            }
            FileKind::Canvas => {
                let parsed = read_text(&file.path).and_then(|text| {
                    serde_json::from_str::<Value>(&text)
                        .map_err(|e| trf!("it isn’t JSON: {error}", error = e))
                });
                let value = match parsed {
                    Ok(value) => value,
                    Err(why) => {
                        left_out.push(trf!("{file} ({why})", file = file.rel, why = why));
                        continue;
                    }
                };
                let mut find = |target: &str| match index.find(target, from) {
                    Some(at) => match found[at].kind {
                        FileKind::Image => {
                            shown_images[at] = true;
                            match stored.get(at, &found, &mut left_out) {
                                Some(image) => Linked::Image(image),
                                None => Linked::Missing,
                            }
                        }
                        _ => Linked::Note(link_name(&found[at].rel)),
                    },
                    None => Linked::Missing,
                };
                let mut lost = vec![];
                match canvas_spec(&value, &mut find, &mut lost) {
                    Ok((spec, frames)) => {
                        notes.push((ix, Card::default(), VaultBody::Canvas { spec, frames }))
                    }
                    Err(why) => lost.push(trf!("{file} ({why})", file = file.rel, why = why)),
                }
                left_out.extend(lost);
            }
            FileKind::Image => {}
        }
    }
    // An image no note shows is a note of its own, as **Open** makes one.
    for (ix, file) in found.iter().enumerate() {
        if file.kind != FileKind::Image || shown_images[ix] {
            continue;
        }
        let Some(image) = stored.get(ix, &found, &mut left_out) else {
            continue;
        };
        let node = flumen_model::CanvasNodeSpec {
            fill: None,
            key: None,
            x: 0.,
            y: 0.,
            width: canvas_image_width(image),
            height: None,
            border: None,
            markdown: String::new(),
            layer: None,
            image: Some(image),
            alt: String::new(),
            card: None,
        };
        let spec = CanvasSpec {
            nodes: vec![node],
            shapes: vec![],
            edges: vec![],
        };
        notes.push((
            ix,
            Card::default(),
            VaultBody::Canvas {
                spec,
                frames: vec![],
            },
        ));
    }
    if stored.budget.past > 0 {
        left_out.push(trn!(
            "{count} more file (Flumen stopped reading after 1 GB)",
            "{count} more files (Flumen stopped reading after 1 GB)",
            stored.budget.past
        ));
    }
    notes.sort_by_key(|(ix, ..)| *ix);
    let files = notes
        .into_iter()
        .map(|(ix, (tags, names, details), body)| VaultFile {
            path: found[ix].rel.clone(),
            tags,
            names,
            details,
            body,
        })
        .collect();
    FolderPlan {
        root: root
            .file_name()
            .map_or_else(|| "Imported".to_owned(), name_text),
        files,
        left_out,
        changed,
    }
}

/// Reads one `.canvas` file into a note space's spec, with what was left
/// out. A file node may name an image beside the file, or in a folder under
/// it, which is stored; a Markdown or canvas file becomes a link by its
/// name, as **Open** links `[[Title]]`.
pub fn read_canvas_file(path: &Path, store: &ImageStore) -> Result<CanvasRead, String> {
    let text = read_text(path)?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| trf!("it isn’t JSON: {error}", error = e))?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut left_out = vec![];
    let mut find = |target: &str| {
        let name = target.rsplit(['/', '\\']).next().unwrap_or(target);
        match file_kind(name) {
            Some(FileKind::Image) => {
                let Some(rel) = join("", &target.replace('\\', "/")) else {
                    return Linked::Missing;
                };
                if rel.is_empty() || target.contains(':') {
                    return Linked::Missing;
                }
                let Some(at) = inside(&dir, &rel) else {
                    return Linked::Missing;
                };
                match read_image(&at).and_then(|bytes| store.put(&bytes).map_err(put_error)) {
                    Ok(image) => Linked::Image(image),
                    Err(_) => Linked::Missing,
                }
            }
            Some(_) => Linked::Note(link_name(name)),
            None => Linked::Missing,
        }
    };
    let (spec, frames) = canvas_spec(&value, &mut find, &mut left_out)?;
    Ok((spec, frames, left_out))
}

/// `rel`, a path under `dir` joined by `/`, on disk, when no folder along
/// the way and not the file itself is a link or a junction, so nothing
/// outside `dir` is read.
fn inside(dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut at = dir.to_path_buf();
    for part in rel.split('/') {
        at.push(part);
        let meta = std::fs::symlink_metadata(&at).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_never_climbs_out_of_the_folder() {
        assert_eq!(join("a/b/", "../c.png"), Some("a/c.png".into()));
        assert_eq!(join("a/", "./x/y.png"), Some("a/x/y.png".into()));
        assert_eq!(join("", "../x.png"), None);
        assert_eq!(join("a/", "../../x.png"), None);
    }

    #[test]
    fn a_macs_side_files_on_a_usb_stick_make_no_notes() {
        let base = std::env::temp_dir().join(format!("flumen-side-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("note.md"), "text").unwrap();
        std::fs::write(base.join("._note.md"), [0, 5, 0x16, 7, 0, 2, 0, 0]).unwrap();
        std::fs::write(base.join("._mine.md"), "a person's own").unwrap();
        let mut left_out = vec![];
        let found: Vec<String> = walk(&base, &mut left_out)
            .into_iter()
            .map(|found| found.rel)
            .collect();
        match DOT_FILES_HIDE {
            true => assert_eq!(found, ["note.md"]),
            false => assert_eq!(found, ["._mine.md", "note.md"]),
        }
        assert!(left_out.is_empty(), "nothing is said: {left_out:?}");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_canvas_opened_alone_never_reads_through_a_junction() {
        let base =
            std::env::temp_dir().join(format!("flumen-canvas-junction-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let outside = base.join("outside");
        let board = base.join("board");
        std::fs::create_dir_all(outside.join("deep")).unwrap();
        std::fs::create_dir_all(board.join("pics")).unwrap();
        std::fs::write(outside.join("deep/x.png"), b"x").unwrap();
        std::fs::write(board.join("pics/y.png"), b"y").unwrap();
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(board.join("away"))
                .arg(&outside)
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        // A Mac has no junctions, and links a folder the same way as a file.
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, board.join("away")).unwrap();
        assert!(
            board.join("away/deep/x.png").exists(),
            "the junction leads out"
        );
        assert_eq!(inside(&board, "away/deep/x.png"), None);
        assert_eq!(inside(&board, "away"), None);
        assert_eq!(
            inside(&board, "pics/y.png"),
            Some(board.join("pics").join("y.png"))
        );
        assert_eq!(inside(&board, "pics/gone.png"), None);
        #[cfg(windows)]
        std::fs::remove_dir(board.join("away")).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_folder_past_the_byte_budget_stops_reading() {
        let base = std::env::temp_dir().join(format!("flumen-budget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let small = base.join("a.md");
        std::fs::write(&small, b"12345").unwrap();
        let mut budget = Budget {
            read: MAX_TOTAL_BYTES - 7,
            past: 0,
        };
        assert!(budget.take(&small));
        assert!(!budget.take(&small), "5 more bytes don't fit");
        assert!(!budget.take(&small), "and nothing after it is read");
        assert_eq!(budget.past, 2);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn embeds_name_their_target() {
        assert_eq!(
            embed_line("![[shot.png|300]]"),
            Some((String::new(), "shot.png".into()))
        );
        assert_eq!(
            embed_line("  ![A cat](<pics/my cat.png>)"),
            Some(("A cat".into(), "pics/my cat.png".into()))
        );
        assert_eq!(embed_line("Text ![[x.png]]"), None);
    }

    #[test]
    fn a_canvas_keeps_text_links_groups_and_edges_between_what_it_kept() {
        let value: Value = serde_json::from_str(
            r##"{"nodes":[
                {"id":"g","type":"group","x":-50,"y":-50,"width":600,"height":400,"label":"Ideas"},
                {"id":"t","type":"text","x":0,"y":0,"width":250,"height":60,"text":"Hello","color":"#ff8800"},
                {"id":"f","type":"file","x":300,"y":0,"width":250,"height":60,"file":"Notes/Plan.md"},
                {"id":"l","type":"link","x":0,"y":200,"width":250,"height":60,"url":"https://example.com"},
                {"id":"lt","type":"link","x":300,"y":200,"width":250,"height":60,"url":"https://example.org","title":"The example"},
                {"id":"m","type":"file","x":0,"y":300,"width":250,"height":60,"file":"gone.pdf"}
            ],"edges":[
                {"id":"e1","fromNode":"t","toNode":"f","fromSide":"right","toSide":"left"},
                {"id":"e2","fromNode":"t","toNode":"g"},
                {"id":"e3","fromNode":"t","toNode":"nobody"},
                {"id":"e4","fromNode":"t","toNode":"t"}
            ]}"##,
        )
        .unwrap();
        let mut find = |target: &str| match target {
            "Notes/Plan.md" => Linked::Note("Notes/Plan".into()),
            _ => Linked::Missing,
        };
        let mut left_out = vec![];
        let (spec, frames) = canvas_spec(&value, &mut find, &mut left_out).unwrap();
        assert_eq!(frames, vec![("g".to_owned(), "Ideas".to_owned())]);
        assert_eq!(spec.shapes.len(), 1);
        assert!(spec.shapes[0].kind.is_frame());
        // A colour off the palette is kept exactly.
        assert_eq!(
            spec.nodes[0].border,
            Some(flumen_model::Tint::Hex([0xff, 0x88, 0x00]))
        );
        let texts: Vec<&str> = spec.nodes.iter().map(|n| n.markdown.as_str()).collect();
        assert_eq!(texts, ["Hello", "", "", "", "gone.pdf"]);
        // A file node naming a note comes in as a note card, which the import
        // looks up by its name, and a link node as a link card.
        assert_eq!(
            spec.nodes[1].card,
            Some(flumen_model::NodeCard::Named("Notes/Plan".into()))
        );
        assert_eq!(
            spec.nodes[2].card,
            Some(flumen_model::NodeCard::Link {
                url: WebUrl::parse("https://example.com").unwrap(),
                title: String::new(),
            })
        );
        // A link node Flumen wrote keeps its card's title.
        assert_eq!(
            spec.nodes[3].card,
            Some(flumen_model::NodeCard::Link {
                url: WebUrl::parse("https://example.org").unwrap(),
                title: "The example".into(),
            })
        );
        assert_eq!(
            spec.edges.len(),
            2,
            "an edge to nothing and a loop are left out"
        );
        assert_eq!(left_out.len(), 1, "{left_out:?}");
        let heights: Vec<Option<f32>> = spec.nodes.iter().map(|n| n.height).collect();
        assert_eq!(
            heights,
            [Some(60.), Some(60.), None, None, None],
            "a text node and a note card keep their height as their least height"
        );
    }

    #[test]
    fn a_folder_reads_into_notes_and_its_images_into_them() {
        let base = std::env::temp_dir().join(format!("flumen-open-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let vault = base.join("Vault");
        std::fs::create_dir_all(vault.join("Work/pics")).unwrap();
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        std::fs::write(vault.join(".obsidian/app.json"), "{}").unwrap();
        std::fs::write(
            vault.join("Home.md"),
            "---\ntags: [hub]\n---\n# Home #start\n\n![[dot.png]]\n\n[[Plan]]",
        )
        .unwrap();
        std::fs::write(vault.join("Work/Plan.md"), "Plan").unwrap();
        std::fs::write(vault.join("Work/report.pdf"), "%PDF").unwrap();
        // A 1x1 PNG.
        let png = [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(vault.join("Work/pics/dot.png"), png).unwrap();
        std::fs::write(vault.join("Work/pics/alone.png"), png).unwrap();
        let store = ImageStore::new(base.join("data"));
        let plan = read_folder(&vault, &store);
        assert_eq!(plan.root, "Vault");
        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["Home.md", "Work/pics/alone.png", "Work/Plan.md"]);
        assert_eq!(plan.files[0].tags, ["hub", "start"]);
        let VaultBody::Page(blocks) = &plan.files[0].body else {
            panic!("a page")
        };
        assert!(
            blocks.iter().any(|b| b.kind.is_image()),
            "the embed is an image"
        );
        assert_eq!(plan.left_out.len(), 1, "{:?}", plan.left_out);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
