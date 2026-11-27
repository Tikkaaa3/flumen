//! `create_page` and `create_canvas`: a new note in the folder the call
//! names, the project's, or the default one.

use std::path::{Component, Path, PathBuf, Prefix};

use flumen_model::{
    AI_FOLDER, AiNoteError, BlockId, BlockKind, BoxId, Document, FolderId, HeadingLevel,
    ImportNote, ParsedBlock, PathError, SpaceId, TextBox,
};
use flumen_store::ImageStore;
use serde_json::{Map, Value, json};

use super::auto_layout;
use super::cards::{cards_without_answers, check_markdown_cards};
use super::read::PAGE_BLOCKS;
use super::{
    Call, Host, Reply, full, keep_after, note_ref, require_write, str_arg, tag_names,
    tags_normalized, text,
};
use crate::editor::{check_canvas, measure_box};
use crate::mcp::canvas_json::{
    edge_summary, image_alt, layout_lists, node_name, node_summary, parse_canvas_spec,
    shape_summary,
};
use crate::mcp::images::{self as note_images, NETWORK_PATH, Piece};
use crate::shell::AppLibrary;

/// How many headings a new page's reply lists with `detail: "full"`.
const HEADINGS_MAX: usize = 50;
/// The largest text file `create_page` reads.
const FILE_BYTES: u64 = 2 * 1024 * 1024;
/// The file names `create_page` reads, checked before the file is touched.
const TEXT_EXTENSIONS: [&str; 3] = ["md", "markdown", "txt"];

/// A `title` the call gives, which can't be blank: leaving it out names
/// the note after its first line.
pub(super) fn title_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    // `""` typed as the title is an empty title in quotes.
    let blank = |title: &str| {
        title
            .trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '“' | '”'))
            .is_empty()
    };
    match str_arg(args, key) {
        Some(title) if blank(title) => {
            Err(format!("{key}: it is empty; give a title, or leave it out"))
        }
        other => Ok(other),
    }
}

/// The folder a new note goes in: the one the call names, made where it is
/// missing; else the project folder; else `AI`, until setup has run; else
/// the top level.
pub(super) fn folder_for_new(
    lib: &mut AppLibrary,
    call: &Call,
    args: &Value,
    now: flumen_model::Timestamp,
) -> Result<Option<FolderId>, String> {
    let scope = &call.scope;
    let named = |err: PathError| format!("folder: {err}");
    if let Some(path) = str_arg(args, "folder") {
        return lib.ai_ensure_folder(path, scope, now).map_err(named);
    }
    if let Some(project) = lib.ai_project(scope) {
        return Ok(Some(project));
    }
    if scope.strict {
        return Err(named(PathError::NoProject));
    }
    if lib.ai_folder_index(None, scope).is_some() {
        return Ok(None);
    }
    // Before setup, agents' notes go to `AI`. A private folder of that
    // name is the user's own, so the note goes to the top level instead.
    Ok(lib.ai_ensure_folder(AI_FOLDER, scope, now).unwrap_or(None))
}

pub(super) async fn create_page<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let title = title_arg(args, "title")?;
    let tags = tag_names(args, "tags")?;
    let markdown = match (str_arg(args, "markdown"), str_arg(args, "file")) {
        (Some(_), Some(_)) => return Err("file: give markdown or file, not both".into()),
        (Some(markdown), None) => markdown.to_owned(),
        (None, Some(path)) => {
            let path = text_file(path)?;
            host.offload(move || read_text_file(&path)).await?
        }
        (None, None) if title.is_some() => String::new(),
        (None, None) => {
            return Err(
                "markdown: give the page's text as markdown, a file to read it from, or at least a title"
                    .into(),
            );
        }
    };
    let (blocks, converted) = page_blocks(host, &markdown)
        .await
        .map_err(|why| format!("markdown: {why}"))?;
    check_markdown_cards(&blocks).map_err(|why| format!("markdown: {why}"))?;
    let mut warnings = cards_without_answers(&blocks);
    let now = host.now();
    let detail = full(args);
    let (id, out) = host.lib_mut(|lib| -> Result<(SpaceId, Value), String> {
        let folder = folder_for_new(lib, call, args, now)?;
        let (id, block_ids) = lib
            .create_ai_page_in(title, blocks, folder, &call.scope, &tags, now)
            .map_err(|err| note_error(err, "folder"))?;
        let mut out = created(lib, call, id, args);
        out.insert("blocks".into(), json!(block_ids.len()));
        if let Some(doc) = lib.document(id) {
            warnings.extend(blocks_without_alt(doc, block_ids.iter().copied()));
            if detail {
                out.extend(page_detail(doc, &block_ids));
            }
        }
        if block_ids.len() > PAGE_BLOCKS {
            out.insert(
                "reads".into(),
                json!(format!(
                    "read gives {PAGE_BLOCKS} blocks at a time, so this page takes {} reads",
                    block_ids.len().div_ceil(PAGE_BLOCKS)
                )),
            );
        }
        if !converted.is_empty() {
            out.insert("converted".into(), json!(converted_json(None, &converted)));
        }
        if !warnings.is_empty() {
            out.insert("warnings".into(), json!(warnings));
        }
        Ok((id, Value::Object(out)))
    })?;
    // A new note has no state of the user's to keep first.
    keep_after(host, call, id);
    Ok(text(out))
}

/// What a create reply starts with: the new note's path and id, and each
/// tag the call wrote otherwise than the note carries it.
fn created(lib: &AppLibrary, call: &Call, id: SpaceId, args: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    if let Value::Object(named) = note_ref(lib, &call.scope, id) {
        out.extend(named);
    }
    let renamed = tags_normalized(lib, args, &["tags"]);
    if !renamed.is_empty() {
        out.insert("tags_normalized".into(), Value::Array(renamed));
    }
    out
}

/// What `detail: "full"` adds to a new page's reply: its headings with
/// their ids, and its first and last block ids.
fn page_detail(doc: &Document, block_ids: &[BlockId]) -> Map<String, Value> {
    let mut out = Map::new();
    let headings: Vec<Value> = doc
        .iter()
        .filter_map(|(block, _)| {
            let level = match block.kind() {
                BlockKind::Heading(HeadingLevel::One) => 1,
                BlockKind::Heading(HeadingLevel::Two) => 2,
                BlockKind::Heading(HeadingLevel::Three) => 3,
                _ => return None,
            };
            Some(json!({ "id": block.id().to_string(), "level": level, "text": block.text() }))
        })
        .take(HEADINGS_MAX)
        .collect();
    if !headings.is_empty() {
        out.insert("headings".into(), Value::Array(headings));
    }
    if let (Some(first), Some(last)) = (block_ids.first(), block_ids.last()) {
        out.insert("first_block".into(), json!(first.to_string()));
        out.insert("last_block".into(), json!(last.to_string()));
    }
    out
}

/// Why a new note or an edit was refused, as one line. `field` is what a
/// folder the scope can't use is blamed on.
pub(super) fn note_error(err: AiNoteError, field: &str) -> String {
    match err {
        AiNoteError::NotFound => {
            format!("{field}: no visible note or folder is there; browse to find it")
        }
        AiNoteError::NeedsDocument(_) => "note: it couldn't be read; try again".into(),
        AiNoteError::WrongLayout => {
            "note: this tool doesn't fit the note's kind; edit_page changes a page and edit_canvas a note space".into()
        }
        AiNoteError::InvalidOp(message) => message,
        AiNoteError::InOp { index, message } => {
            format!("ops[{index}]: {message}; nothing in this call was applied")
        }
    }
}

/// The local `.md`, `.markdown`, or `.txt` file `raw` names. Refused
/// before anything touches the disk: a relative path, a network or device
/// path (opening `\\host\share` makes Windows sign in to that host), a
/// name that isn't a text file's, and a device name such as `CON.txt`.
fn text_file(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim().trim_matches('"');
    let two: String = raw.chars().take(2).collect();
    if two.chars().count() == 2 && two.chars().all(|c| c == '\\' || c == '/') {
        return Err(format!("file: {NETWORK_PATH}").replace("the image", "the file"));
    }
    let path = PathBuf::from(raw);
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && !matches!(prefix.kind(), Prefix::Disk(_))
    {
        return Err(format!("file: {NETWORK_PATH}").replace("the image", "the file"));
    }
    if !path.is_absolute() {
        return Err(r"file: give the file's full path, like C:\Users\you\Documents\plan.md".into());
    }
    let named_as_text = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| TEXT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    let stem = stem.split('.').next().unwrap_or("");
    let device = matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|port| {
            let mut rest = stem.strip_prefix(port).unwrap_or("").chars();
            // Windows takes the superscript digits for port numbers too.
            matches!(
                (rest.next(), rest.next()),
                (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        });
    // A colon after the drive's names a hidden stream of a file.
    let stream = raw.get(2..).is_some_and(|rest| rest.contains(':'));
    if !named_as_text || device || stream {
        return Err(format!(
            "file: {} isn't named as a text file; Flumen reads only files ending in .md, .markdown, or .txt",
            path.display()
        ));
    }
    Ok(path)
}

/// Why a file can't be read. Missing, unreadable, a folder, a link, too
/// big, and not text all get these same words, so a caller can't learn
/// from them which paths exist on the PC.
fn no_text_at(path: &Path) -> String {
    format!(
        "file: no Markdown or text file of up to 2 MB that Flumen can read is at {}; check the path, or pass the text as markdown",
        path.display()
    )
}

/// The text of the file at `path`, which `text_file` has checked the name
/// of: a plain file, not a link to one, of at most 2 MB of UTF-8.
fn read_text_file(path: &Path) -> Result<String, String> {
    use std::io::Read as _;
    let meta = std::fs::symlink_metadata(path).map_err(|_| no_text_at(path))?;
    if !meta.is_file() || meta.len() > FILE_BYTES {
        return Err(no_text_at(path));
    }
    // Never more than the limit, even if the file grew since it was
    // looked at.
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| no_text_at(path))?;
    if bytes.len() as u64 > FILE_BYTES {
        return Err(no_text_at(path));
    }
    let text = String::from_utf8(bytes).map_err(|_| no_text_at(path))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// Markdown as page blocks, any images stored off the UI thread, with a
/// note for each thing Flumen converted.
pub(super) async fn page_blocks<H: Host>(
    host: &mut H,
    markdown: &str,
) -> Result<(Vec<ParsedBlock>, Vec<ImportNote>), String> {
    let pieces: Vec<Piece> = note_images::pieces(markdown)?;
    if !note_images::has_images(&pieces) {
        return note_images::page_blocks(None, pieces);
    }
    let store = host.images()?;
    host.offload(move || note_images::page_blocks(Some(&store), pieces))
        .await
}

/// The `converted` notes a reply gives, each naming the op it came from
/// when a call had several.
pub(super) fn converted_json(source: Option<&str>, notes: &[ImportNote]) -> Vec<Value> {
    notes
        .iter()
        .map(|note| {
            let mut out = json!({
                "line": note.line,
                "construct": note.construct,
                "became": note.became,
            });
            if let Some(source) = source {
                out["in"] = json!(source);
            }
            out
        })
        .collect()
}

/// A warning for each image among a page's `blocks` with no alt text.
pub(super) fn blocks_without_alt(
    doc: &Document,
    blocks: impl Iterator<Item = BlockId>,
) -> Vec<String> {
    blocks
        .filter(|id| {
            doc.block(*id)
                .is_some_and(|block| block.kind().is_image() && block.alt().trim().is_empty())
        })
        .map(|id| {
            format!(
                "image block {id} has no alt text, so a reader can't tell what it shows; an alt op with block set to its id describes it"
            )
        })
        .collect()
}

/// A warning for each image box among `nodes` with no alt text.
pub(super) fn nodes_without_alt(doc: &Document, nodes: impl Iterator<Item = BoxId>) -> Vec<String> {
    nodes
        .filter(|id| image_alt(doc, *id).is_some_and(|alt| alt.trim().is_empty()))
        .map(|id| {
            format!(
                "image box {id} has no alt text, so a reader can't tell what it shows; update_nodes with its id and alt describes it"
            )
        })
        .collect()
}

/// What Flumen changed in what a call asked for: each box width it held to
/// what a box may be, and each opacity it held to 10 to 100. `requested`
/// pairs a box with the width the call gave it.
pub(super) fn clamp_warnings(
    doc: Option<&Document>,
    requested: &[(BoxId, f32)],
    canvas: &Value,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for (id, want) in requested {
        if let Some(doc) = doc
            && let Some(got) = doc.textbox(*id).map(|tb| tb.width())
            && (got - want).abs() > 0.5
        {
            let name = node_name(doc, *id);
            warnings.push(format!(
                "box {id} ({name:?}): width {want} was held to {got} (a box is {} to {} wide)",
                TextBox::MIN_WIDTH,
                TextBox::MAX_WIDTH
            ));
        }
    }
    fn walk(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                if let Some(op) = map.get("opacity").and_then(Value::as_f64)
                    && !(10.0..=100.0).contains(&op)
                {
                    let held = op.clamp(10.0, 100.0);
                    let who = map.get("id").and_then(Value::as_str).unwrap_or("an item");
                    out.push(format!(
                        "{who}: opacity {op} was held to {held} (10 to 100)"
                    ));
                }
                map.values().for_each(|v| walk(v, out));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    walk(canvas, &mut warnings);
    warnings
}

/// Stores the images that `key`'s boxes name by path or hash, off the UI
/// thread, and gives back the JSON with each in stored form.
pub(super) async fn resolve_node_images<H: Host>(
    host: &mut H,
    mut value: Value,
    key: &'static str,
    field: &'static str,
) -> Result<Value, String> {
    let names_images = value
        .get(key)
        .and_then(Value::as_array)
        .is_some_and(|nodes| nodes.iter().any(|node| node.get("image").is_some()));
    if !names_images {
        return Ok(value);
    }
    let store: std::sync::Arc<ImageStore> = host.images()?;
    host.offload(move || {
        note_images::resolve_canvas_images(value.get_mut(key), &store, field)?;
        Ok(value)
    })
    .await
}

pub(super) async fn create_canvas<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let title = title_arg(args, "title")?;
    let tags = tag_names(args, "tags")?;
    let canvas = args.get("canvas").cloned().unwrap_or_else(|| json!({}));
    let canvas = resolve_node_images(host, canvas, "nodes", "canvas.nodes").await?;
    let spec = parse_canvas_spec(&canvas).map_err(|why| format!("canvas: {why}"))?;
    let wanted = auto_layout::Wanted::for_create(args, &canvas)?;
    let widths: Vec<f32> = spec.nodes.iter().map(|node| node.width).collect();
    let now = host.now();
    let wts = host.text();
    // Laid out from the sizes a dry run measures, then made once.
    let spec = match wanted.runs() {
        false => spec,
        true => {
            let dry = auto_layout::dry_create(&spec, &wts, now)?;
            let mut ops = auto_layout::spec_as_ops(spec);
            // A new note space has nothing locked.
            auto_layout::lay_out_ops(host, &wanted, dry, &mut ops).await?;
            auto_layout::ops_as_spec(ops)
        }
    };
    let (id, out) = host.lib_mut(|lib| -> Result<(SpaceId, Value), String> {
        let measure = |doc: &Document, id: BoxId| measure_box(doc, id, &wts);
        let folder = folder_for_new(lib, call, args, now)?;
        let made = lib
            .create_ai_canvas_in(title, spec, folder, &call.scope, &tags, &measure, now)
            .map_err(|err| match err {
                AiNoteError::InvalidOp(why) => format!("canvas: {why}"),
                other => note_error(other, "folder"),
            })?;
        let id = made.space_id;
        let mut out = created(lib, call, id, args);
        let doc = lib
            .document(id)
            .ok_or_else(|| "the new note space couldn't be read back; read it".to_owned())?;
        let check = check_canvas(doc, &wts);
        let heights = &check.heights;
        let requested: Vec<(BoxId, f32)> = made
            .node_ids
            .iter()
            .map(|(_, id)| *id)
            .zip(widths.iter().copied())
            .collect();
        let mut warnings = clamp_warnings(Some(doc), &requested, &canvas);
        warnings.extend(nodes_without_alt(
            doc,
            made.node_ids.iter().map(|(_, id)| *id),
        ));
        // Each item with the place and size Flumen gave it; the call just
        // sent each line's ends, so they aren't sent back.
        let nodes: Vec<Value> = made
            .node_ids
            .iter()
            .map(|(key, id)| node_summary(doc, key.as_deref(), *id, Some(heights)))
            .collect();
        let shapes: Vec<Value> = made
            .shape_ids
            .iter()
            .map(|(key, id)| shape_summary(doc, key.as_deref(), *id, Some(heights)))
            .collect();
        let edges: Vec<Value> = made
            .edge_ids
            .iter()
            .map(|(key, id)| edge_summary(doc, key.as_deref(), *id))
            .collect();
        out.insert("nodes".into(), Value::Array(nodes));
        out.insert("shapes".into(), Value::Array(shapes));
        out.insert("edges".into(), Value::Array(edges));
        out.extend(layout_lists(doc, heights, &check.crossings, warnings));
        Ok((id, Value::Object(out)))
    })?;
    keep_after(host, call, id);
    match wanted.args.render {
        true => Ok(auto_layout::with_picture(host, call, id, text(out)).await),
        false => Ok(text(out)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_file_is_refused_by_its_path_before_it_is_touched() {
        let err = |raw: &str| text_file(raw).unwrap_err();
        assert!(text_file(r"C:\Users\me\Documents\plan.md").is_ok());
        assert!(text_file(r"D:\notes\Read me.TXT").is_ok());
        assert!(err("plan.md").contains("full path"));
        assert!(err(r"..\plan.md").contains("full path"));
        for network in [
            r"\\server\share\plan.md",
            "//server/share/plan.md",
            r"\\?\C:\plan.md",
            r"\\.\C:\plan.md",
        ] {
            assert!(
                err(network).contains("network and device paths"),
                "{network}"
            );
        }
        for other in [
            r"C:\Windows\win.ini",
            r"C:\Users\me\.ssh\id_rsa",
            r"C:\secrets.md.exe",
            r"C:\notes",
        ] {
            assert!(err(other).contains("isn't named as a text file"), "{other}");
        }
        // A device name reads a device, whatever its extension, and a
        // colon after the drive's names a hidden stream.
        for device in [
            r"C:\x\CON.txt",
            r"C:\x\nul.md",
            r"C:\x\COM1.txt",
            r"C:\x\lpt9.md",
            "C:\\x\\COM\u{b9}.txt",
            "C:\\x\\lpt\u{b3}.md",
            r"C:\x\plan.md:secret.txt",
        ] {
            assert!(
                err(device).contains("isn't named as a text file"),
                "{device}"
            );
        }
        assert!(text_file(r"C:\x\console.md").is_ok());
        assert!(text_file(r"C:\x\com10.md").is_ok());
    }

    #[test]
    fn a_text_file_that_cant_be_read_gets_one_message() {
        let dir = std::env::temp_dir().join(format!("flumen-tools-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("plan.md");
        std::fs::write(&good, "\u{feff}# Plan\n\n- one").unwrap();
        assert_eq!(read_text_file(&good).unwrap(), "# Plan\n\n- one");
        let missing = read_text_file(&dir.join("gone.md")).unwrap_err();
        std::fs::create_dir_all(dir.join("folder.md")).unwrap();
        let folder = read_text_file(&dir.join("folder.md")).unwrap_err();
        std::fs::write(dir.join("binary.txt"), [0xff, 0xfe, 0x00, 0x41]).unwrap();
        let binary = read_text_file(&dir.join("binary.txt")).unwrap_err();
        std::fs::write(dir.join("big.txt"), vec![b'a'; FILE_BYTES as usize + 1]).unwrap();
        let big = read_text_file(&dir.join("big.txt")).unwrap_err();
        let same = |err: &str, name: &str| err.replace(name, "X");
        assert!(missing.starts_with("file: no Markdown or text file of up to 2 MB"));
        assert_eq!(same(&missing, "gone.md"), same(&folder, "folder.md"));
        assert_eq!(same(&missing, "gone.md"), same(&binary, "binary.txt"));
        assert_eq!(same(&missing, "gone.md"), same(&big, "big.txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn titles_cant_be_blank_and_an_opacity_out_of_range_is_reported() {
        assert!(title_arg(&json!({ "title": "  " }), "title").is_err());
        assert!(title_arg(&json!({ "title": "\"\"" }), "title").is_err());
        assert_eq!(
            title_arg(&json!({ "title": "Plan" }), "title"),
            Ok(Some("Plan"))
        );
        assert_eq!(title_arg(&json!({}), "title"), Ok(None));
        let warnings = clamp_warnings(
            None,
            &[],
            &json!({ "shapes": [{ "id": "band", "opacity": 5 }, { "opacity": 40 }] }),
        );
        assert_eq!(warnings, ["band: opacity 5 was held to 10 (10 to 100)"]);
    }
}
