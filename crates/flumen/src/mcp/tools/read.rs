//! `read`: a page as Markdown or a note space as its boxes and lines in
//! text (canvas JSON with `detail: "full"`), with the notes it links to, the notes linking to it, and its folder's `Index`.

use std::collections::HashSet;

use flumen_model::{
    AiScope, Block, BlockId, BlockKind, CardRef, CardStatus, Day, Document, Layout, LinkTarget,
    SpaceId,
};
use serde_json::{Map, Value, json};

use super::{
    Call, Host, Reply, bool_arg, day_text, diagram, full, keys, kind_of, note_ref, open_note,
    require_read, shown_tags, stamp, str_arg, text,
};
use crate::editor::check_canvas;
use crate::mcp::canvas_json::{
    block_summary, card_notes, document_to_canvas_value, ink_summary, layout_lists, name_card_notes,
};
use crate::mcp::images::{self as note_images, NoteImage};
use crate::shell::AppLibrary;

/// How many blocks `read` gives at once by default, and at most.
pub(super) const PAGE_BLOCKS: usize = 400;
const MAX_PAGE_BLOCKS: usize = 2000;
/// How much of its folder's `Index` a read carries.
const INDEX_CHARS: usize = 2_000;
/// How many links and linking notes a read lists.
const LINKS: usize = 50;
/// How long a linking note's line runs.
const LINE_CHARS: usize = 120;

/// The most notes one read gives.
const NOTES_AT_ONCE: usize = 10;

/// The notes a call names: a list (or a JSON list sent as text), or one
/// path or id, or several of them split at commas when the whole text
/// names no note. Empty when it names none.
fn named_notes<H: Host>(host: &mut H, call: &Call, args: &Value) -> Vec<String> {
    let strings = |list: &[Value]| -> Vec<String> {
        list.iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|note| !note.is_empty())
            .map(str::to_owned)
            .collect()
    };
    match args.get("note") {
        Some(Value::Array(list)) => strings(list),
        Some(Value::String(raw)) => {
            let whole = host.lib(|lib| lib.ai_resolve_note(raw, &call.scope).is_ok());
            // `["A/One", "B/Two"]` as text is that list, unless a note has
            // that very name.
            if !whole
                && raw.trim_start().starts_with('[')
                && let Ok(Value::Array(list)) = serde_json::from_str::<Value>(raw)
                && list.iter().all(Value::is_string)
            {
                return strings(&list);
            }
            match whole || !raw.contains(',') {
                true => vec![raw.clone()],
                false => raw
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect(),
            }
        }
        _ => vec![String::new()],
    }
}

pub(super) async fn read<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_read(&call.settings)?;
    let notes = named_notes(host, call, args);
    if notes.is_empty() {
        return Err(format!(
            "note: it names no note; give a path, or a list of up to {NOTES_AT_ONCE}, as in {}",
            super::call_text(
                call,
                "read",
                json!({ "note": ["Projects/Orbit/Roadmap", "Projects/Orbit/Log"] })
            )
        ));
    }
    // A picture: a note space as drawn, or one image of a note.
    let picture = super::bool_arg(args, "render") || args.get("image").is_some();
    if picture {
        if notes.len() > 1 {
            return Err("note: a picture is of one note; give one path".into());
        }
        let mut one = args.clone();
        one["note"] = json!(notes[0]);
        return super::view::view(host, call, &one).await;
    }
    for field in ["crop", "max_side", "background"] {
        if args.get(field).is_some() {
            return Err(format!(
                "{field}: it is for a picture; add render=true, or image with the image's id"
            ));
        }
    }
    match notes.as_slice() {
        [one] => read_one(host, call, args, one, &mut vec![]).await,
        many if many.len() > NOTES_AT_ONCE => Err(format!(
            "note: {} notes; read at most {NOTES_AT_ONCE} at once",
            many.len()
        )),
        many => {
            // Each note's answer in turn; one that can't be read says why
            // in its place.
            let mut answers = vec![];
            let mut pictures = vec![];
            // Each folder's Index comes once, with the first of its notes.
            let mut given = vec![];
            for raw in many {
                match read_one(host, call, args, raw, &mut given).await {
                    Ok(parts) => {
                        for part in parts {
                            match part["type"].as_str() {
                                Some("text") => answers.push(
                                    part["text"]
                                        .as_str()
                                        .and_then(|t| serde_json::from_str::<Value>(t).ok())
                                        .unwrap_or(Value::Null),
                                ),
                                _ => pictures.push(part),
                            }
                        }
                    }
                    Err(why) => answers.push(json!({ "note": raw, "error": why })),
                }
            }
            let mut out = text(json!({ "notes": answers }));
            out.extend(pictures);
            Ok(out)
        }
    }
}

/// The folders whose `Index` a call gave already, each with the note it
/// came with.
type Given = Vec<(Option<flumen_model::FolderId>, String)>;

async fn read_one<H: Host>(
    host: &mut H,
    call: &Call,
    args: &Value,
    raw: &str,
    given: &mut Given,
) -> Reply {
    let scope = &call.scope;
    // A note that isn't there yet is an answer: the next step makes it.
    if let Some(missing) = host.lib(|lib| super::missing_note(lib, call, raw)) {
        return Ok(text(missing));
    }
    let note = open_note(host, call, "note", raw).await?;
    let blocks = bool_arg(args, "blocks");
    let detail = full(args);
    let from = match str_arg(args, "from") {
        Some(raw) => Some(BlockId::parse_str(raw).ok_or_else(|| {
            format!("from: {raw:?} isn't a block id; pass the next_from a cut-off read gave")
        })?),
        None => None,
    };
    let max_blocks = args
        .get("max_blocks")
        .and_then(Value::as_u64)
        .unwrap_or(PAGE_BLOCKS as u64)
        .clamp(1, MAX_PAGE_BLOCKS as u64) as usize;
    let attach = bool_arg(args, "images");

    // Its folder's Index is read from that note's own text.
    let index = host.lib(|lib| {
        lib.ai_folder_index(lib.space_folder(note), scope)
            .filter(|index| *index != note && lib.needs_document(*index))
    });
    if let Some(index) = index {
        let _ = host.load(index).await;
    }

    let today = host.today();
    let wts = host.text();
    // A note space's boxes and lines are named by their keys; one without
    // a key gets one here, kept for later calls.
    let canvas = host.lib(|lib| lib.space(note).map(|meta| meta.layout())) == Some(Layout::Canvas);
    let mut keys = match canvas {
        true => keys::of_note(host, note),
        false => keys::Keys::default(),
    };
    let mut keys_made = false;
    let (mut payload, images) = host.lib(|lib| -> Result<(Value, Vec<NoteImage>), String> {
        if !lib.ai_visible(note, scope) {
            return Err(super::gone());
        }
        let meta = lib.space(note).ok_or_else(super::gone)?;
        let real = lib
            .document(note)
            .ok_or_else(|| "note: its text couldn't be read; try again".to_owned())?;
        // What it gives out names no note this agent can't see, not even
        // by a link's words.
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let shown_doc = real.hiding_links(&hidden);
        let doc = shown_doc.as_ref().unwrap_or(real);
        let title = flumen_model::link_title(meta);
        // A note card names its note only when this agent sees that note.
        let card_path = |target: SpaceId| {
            lib.ai_visible(target, scope)
                .then(|| lib.ai_note_path(target, scope))
                .flatten()
        };
        let mut obj = Map::new();
        obj.insert(
            "path".into(),
            json!(lib.ai_note_path(note, scope).unwrap_or_default()),
        );
        obj.insert("id".into(), json!(note.to_string()));
        obj.insert("kind".into(), json!(kind_of(meta.layout())));
        if detail {
            obj.insert("tags".into(), json!(shown_tags(lib, meta, call.tag())));
            obj.insert("changed".into(), json!(stamp(meta.updated_at())));
            obj.insert("created".into(), json!(stamp(meta.created_at())));
            // Its other names and its own details, when it has them.
            if !meta.names().is_empty() {
                let names: Vec<&str> = meta.names().iter().map(|n| n.as_str()).collect();
                obj.insert("also_called".into(), json!(names));
            }
            if !meta.details().is_empty() {
                let details: Map<String, Value> = meta
                    .details()
                    .iter()
                    .map(|d| (d.key().to_owned(), json!(d.value())))
                    .collect();
                obj.insert("details".into(), Value::Object(details));
            }
        }
        let images = match meta.layout() {
            Layout::Pages => {
                let total = doc.iter().len();
                let range = page_window(doc, from, max_blocks)?;
                let (start, end) = (range.start, range.end);
                let window;
                let shown = if start == 0 && end == total {
                    doc
                } else {
                    window = window_page(doc, range)?;
                    &window
                };
                let paths = |id| note_path(lib, scope, id);
                let (md, assets) = flumen_model::ai_markdown(shown, &title, &paths, |_| "png");
                obj.insert(
                    "markdown".into(),
                    json!(note_images::link_images(md, &assets)),
                );
                if blocks {
                    let list: Vec<Value> = shown
                        .iter()
                        .map(|(block, _)| block_entry(lib, doc, block, today))
                        .collect();
                    obj.insert("blocks".into(), Value::Array(list));
                }
                if end < total
                    && let Some((next, _)) = doc.iter().nth(end)
                {
                    obj.insert("next_from".into(), json!(next.id().to_string()));
                    obj.insert("blocks_left".into(), json!(total - end));
                }
                note_images::images_in(shown)
            }
            // The JSON with every place and size with `detail: "full"`, and
            // with `blocks`, whose ids it holds.
            Layout::Canvas if detail || blocks => {
                let check = check_canvas(real, &wts);
                let mut canvas = document_to_canvas_value(doc, Some(&check.heights), blocks);
                name_card_notes(&mut canvas, &card_notes(doc, &card_path));
                if blocks {
                    add_card_study(lib, doc, &mut canvas, today);
                }
                obj.insert("canvas".into(), canvas);
                obj.extend(layout_lists(doc, &check.heights, &check.crossings, vec![]));
                note_images::images_in(doc)
            }
            Layout::Canvas => {
                let check = check_canvas(real, &wts);
                keys_made = keys.make_all(doc);
                obj.extend(diagram::read_text(&keys, doc, &card_notes(doc, &card_path)));
                obj.extend(diagram::problems(
                    &keys,
                    doc,
                    &check.heights,
                    &check.crossings,
                    vec![],
                ));
                note_images::images_in(doc)
            }
            Layout::Pdf => {
                obj.insert(
                    "about".into(),
                    json!(
                        "A PDF: search finds its pages by their words; its text isn't read here."
                    ),
                );
                vec![]
            }
        };
        if let Some(cards) = card_counts(lib, doc, today) {
            obj.insert("cards".into(), cards);
        }
        obj.insert("links".into(), Value::Array(links_out(lib, doc, scope)));
        obj.insert(
            "linked_from".into(),
            Value::Array(links_in(lib, note, scope)),
        );
        obj.insert("index".into(), folder_index(lib, note, scope, given));
        if detail && doc.strokes().next().is_some() {
            obj.insert("ink".into(), ink_summary(doc));
        }
        Ok((Value::Object(obj), images))
    })?;
    if keys_made {
        keys::keep(host, note, &mut keys);
    }

    // With `detail: "full"` every image is described; with `images` the
    // first few are attached as pictures, within the byte budget.
    let mut content = vec![];
    if (detail || attach) && !images.is_empty() {
        let store = host.images()?;
        if detail {
            let described = host.lib(|lib| {
                let doc = lib.document(note)?;
                Some(
                    images
                        .iter()
                        .map(|each| note_images::image_meta(&store, doc, each))
                        .collect::<Vec<Value>>(),
                )
            });
            if let Some(described) = described {
                payload["images"] = Value::Array(described);
            }
        }
        if attach {
            let wanted = images.clone();
            let sent = host
                .offload(move || {
                    let mut sent = Vec::new();
                    let mut bytes = 0;
                    for each in wanted.iter().take(note_images::ATTACH_MAX) {
                        let Ok(raw) = store.read(each.image.hash) else {
                            continue;
                        };
                        let Ok(picture) = note_images::picture(&raw, None, note_images::READ_SIDE)
                        else {
                            continue;
                        };
                        if bytes + picture.bytes.len() > note_images::ATTACH_BYTES {
                            break;
                        }
                        bytes += picture.bytes.len();
                        sent.push((each.block, picture));
                    }
                    sent
                })
                .await;
            let attached: Vec<String> = sent.iter().map(|(block, _)| block.to_string()).collect();
            if attached.len() < images.len() {
                payload["images_left"] = json!(format!(
                    "{} more; view with image shows each",
                    images.len() - attached.len()
                ));
            }
            payload["images_attached"] = json!(attached);
            content.extend(
                sent.iter()
                    .map(|(_, picture)| note_images::image_content(picture)),
            );
        }
    }
    let mut out = text(payload);
    out.extend(content);
    Ok(out)
}

/// Which blocks of a page one read gives: from `from` (or the top), at
/// most `max_blocks` of them.
pub(super) fn page_window(
    doc: &Document,
    from: Option<BlockId>,
    max_blocks: usize,
) -> Result<std::ops::Range<usize>, String> {
    let start = match from {
        Some(id) => doc.index_of(id).ok_or_else(|| {
            format!("from: block {id} isn't in this note; read without from to start at the top")
        })?,
        None => 0,
    };
    Ok(start..(start + max_blocks).min(doc.iter().len()))
}

/// The blocks in `range` as a page of their own, to export a long page a
/// window at a time.
pub(super) fn window_page(
    doc: &Document,
    range: std::ops::Range<usize>,
) -> Result<Document, String> {
    let blocks: Vec<Block> = doc
        .iter()
        .skip(range.start)
        .take(range.len())
        .map(|(block, _)| block.clone())
        .collect();
    Document::pages(doc.space(), blocks, vec![])
        .map_err(|_| "note: the page couldn't be cut into a window".to_owned())
}

/// A linked note's title and the path the tools name it by, only for a
/// note the call may see: a link to any other note shows its words alone.
fn note_path(lib: &AppLibrary, scope: &AiScope, id: SpaceId) -> Option<(String, String)> {
    let title = flumen_model::link_title(lib.space(id)?);
    if !lib.ai_visible(id, scope) {
        // No path: the export shows the link without this title.
        return Some((title, String::new()));
    }
    Some((title, lib.ai_note_path(id, scope)?))
}

/// One block's Markdown, as `read` shows it, so it can be given back as a
/// `change`'s `markdown`.
pub(super) fn block_markdown(
    lib: &AppLibrary,
    scope: &AiScope,
    doc: &Document,
    block: BlockId,
) -> Option<String> {
    let ix = doc.index_of(block)?;
    let one = window_page(doc, ix..ix + 1).ok()?;
    let paths = |id| note_path(lib, scope, id);
    let (md, _) = flumen_model::ai_markdown(&one, "note", &paths, |_| "png");
    Some(md.trim().to_owned())
}

/// A block in a read's `blocks`: its id, kind, and preview, and for a card
/// its colour and how each of its clozes stands for study.
fn block_entry(lib: &AppLibrary, doc: &Document, block: &Block, today: Day) -> Value {
    let mut entry = block_summary(doc, block);
    if block.depth() > 0 {
        entry["depth"] = json!(block.depth());
    }
    if block.kind() == BlockKind::Card {
        if let Some(color) = block.color() {
            entry["color"] = json!(color.key());
        }
        entry["study"] = Value::Array(card_study(lib, block, today));
    }
    entry
}

/// The cloze numbers a card is studied by: each of a cloze card's, or 0
/// for a card with a question and an answer.
fn clozes_of(block: &Block) -> Vec<u16> {
    let clozes: Vec<u16> = flumen_model::cloze_indices(block.text());
    match clozes.is_empty() {
        true => vec![0],
        false => clozes,
    }
}

/// How each cloze of a card stands for study on `today`: new, due, later
/// (with the day it comes back), or suspended.
fn card_study(lib: &AppLibrary, block: &Block, today: Day) -> Vec<Value> {
    clozes_of(block)
        .into_iter()
        .map(|cloze| {
            let card = CardRef {
                space: block.space(),
                block: block.id(),
                cloze,
            };
            let status = match lib.card_status(card, today) {
                CardStatus::New => "new",
                CardStatus::Due => "due",
                CardStatus::Later => "later",
                CardStatus::Suspended => "suspended",
            };
            let mut entry = json!({ "status": status });
            if cloze > 0 {
                entry["cloze"] = json!(cloze);
            }
            if let Some(schedule) = lib.card_schedule(block.id(), cloze) {
                entry["due"] = json!(day_text(schedule.due_day));
                entry["reviews"] = json!(schedule.reps);
            }
            entry
        })
        .collect()
}

/// How many cards a note holds and how many are due and new today, when it
/// holds any.
fn card_counts(lib: &AppLibrary, doc: &Document, today: Day) -> Option<Value> {
    let (mut count, mut due, mut new) = (0, 0, 0);
    for (block, _) in doc.iter().filter(|(b, _)| b.kind() == BlockKind::Card) {
        count += 1;
        for cloze in clozes_of(block) {
            let card = CardRef {
                space: block.space(),
                block: block.id(),
                cloze,
            };
            match lib.card_status(card, today) {
                CardStatus::Due => due += 1,
                CardStatus::New => new += 1,
                CardStatus::Later | CardStatus::Suspended => {}
            }
        }
    }
    (count > 0).then(|| json!({ "count": count, "due": due, "new": new }))
}

/// Puts each card's study state beside it in a note space's box blocks.
fn add_card_study(lib: &AppLibrary, doc: &Document, canvas: &mut Value, today: Day) {
    let nodes = canvas.get_mut("nodes").and_then(Value::as_array_mut);
    for node in nodes.into_iter().flatten() {
        let blocks = node.get_mut("blocks").and_then(Value::as_array_mut);
        for entry in blocks.into_iter().flatten() {
            let block = entry["id"]
                .as_str()
                .and_then(BlockId::parse_str)
                .and_then(|id| doc.block(id))
                .filter(|block| block.kind() == BlockKind::Card);
            if let Some(block) = block {
                if let Some(color) = block.color() {
                    entry["color"] = json!(color.key());
                }
                entry["study"] = Value::Array(card_study(lib, block, today));
            }
        }
    }
}

/// The visible notes this note links to, each once, in reading order. A
/// link to a note the scope can't see is left out. A note card counts as a
/// link to the note it shows.
fn links_out(lib: &AppLibrary, doc: &Document, scope: &AiScope) -> Vec<Value> {
    let mut seen = HashSet::new();
    doc.iter()
        .flat_map(|(block, _)| {
            let links = block
                .marks()
                .links()
                .iter()
                .filter_map(|link| match link.target {
                    LinkTarget::Note(target) => Some(target),
                    LinkTarget::Web(_) => None,
                });
            block.kind().card_target().into_iter().chain(links)
        })
        .filter(|target| lib.ai_visible(*target, scope) && seen.insert(*target))
        .take(LINKS)
        .map(|target| note_ref(lib, scope, target))
        .collect()
}

/// The visible notes that link to this one, each with its linking line.
fn links_in(lib: &AppLibrary, note: SpaceId, scope: &AiScope) -> Vec<Value> {
    lib.linked_from(note)
        .into_iter()
        .filter(|from| lib.ai_visible(from.space, scope))
        .take(LINKS)
        .map(|from| {
            let mut entry = note_ref(lib, scope, from.space);
            let hidden = |id| lib.ai_hidden_title(id, scope);
            let line = lib.linked_line(&from, &hidden).replace('\n', " / ");
            let mut cut: String = line.chars().take(LINE_CHARS).collect();
            if line.chars().count() > LINE_CHARS {
                cut.push('…');
            }
            entry["line"] = json!(cut);
            entry
        })
        .collect()
}

/// The text of the `Index` of the note's folder, cut short; null when
/// there is none the scope sees, the note is that `Index`, or the folder
/// is the home, whose `Index` is the layout (`context` gives its first
/// line, and it reads by name). A folder whose `Index` this call gave
/// already names the note it came with.
fn folder_index(lib: &AppLibrary, note: SpaceId, scope: &AiScope, given: &mut Given) -> Value {
    let folder = lib.space_folder(note);
    let home = match lib.ai_home(scope) {
        flumen_model::AiHome::Folder(home) => home.is_some() && folder == home,
        flumen_model::AiHome::Top | flumen_model::AiHome::Taken => folder.is_none(),
    };
    if home || lib.ai_folder_index(folder, scope) == Some(note) {
        return Value::Null;
    }
    if let Some((_, with)) = given.iter().find(|(at, _)| *at == folder) {
        return json!(format!("as given with {with}"));
    }
    let Some(markdown) = lib.ai_index_markdown(folder, scope) else {
        return Value::Null;
    };
    let mut cut: String = markdown.chars().take(INDEX_CHARS).collect();
    if markdown.chars().count() > INDEX_CHARS {
        cut.push('…');
    }
    given.push((folder, lib.ai_note_path(note, scope).unwrap_or_default()));
    json!(cut)
}

#[cfg(test)]
mod tests {
    use flumen_model::{Marks, OrderKey};

    use super::*;

    #[test]
    fn a_long_page_reads_in_windows_that_join_with_no_gaps() {
        let space = SpaceId::from_bytes(&[1; 16]).unwrap();
        let blocks: Vec<Block> = (0..1000u32)
            .map(|n| {
                let text = format!("line {n}");
                Block::from_stored(
                    BlockId::from_bytes(&[&[0x10; 12][..], &n.to_be_bytes()].concat()).unwrap(),
                    space,
                    None,
                    OrderKey::from_bytes(vec![(n >> 8) as u8, n as u8, 1]).unwrap(),
                    BlockKind::Paragraph,
                    text.clone(),
                    Marks::plain(text.len() as u32),
                    None,
                )
                .unwrap()
            })
            .collect();
        let doc = Document::pages(space, blocks, vec![]).unwrap();
        let all: Vec<BlockId> = doc.iter().map(|(b, _)| b.id()).collect();

        let mut seen = Vec::new();
        let mut from = None;
        let mut reads = 0;
        loop {
            let range = page_window(&doc, from, PAGE_BLOCKS).unwrap();
            assert!(range.len() <= PAGE_BLOCKS);
            let window = window_page(&doc, range.clone()).unwrap();
            let (md, _) = flumen_model::markdown(&window, "T", vec![], |_| "png");
            assert!(md.contains(&format!("line {}\n", range.start)), "{reads}");
            seen.extend(window.iter().map(|(b, _)| b.id()));
            reads += 1;
            match all.get(range.end) {
                Some(next) => from = Some(*next),
                None => break,
            }
        }
        assert_eq!(reads, 3);
        assert_eq!(seen, all);
        assert_eq!(page_window(&doc, None, PAGE_BLOCKS).unwrap(), 0..400);
        let stray = BlockId::from_bytes(&[9; 16]).unwrap();
        assert!(
            page_window(&doc, Some(stray), 10)
                .unwrap_err()
                .contains("isn't in this note")
        );
    }
}
