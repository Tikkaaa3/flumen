//! The common jobs in one call each: `note` (a quick note), `log` (an
//! entry in a project's Log), `decide` (the next numbered decision), and
//! `tick` (a checklist step done, with a step added beside it). Where each
//! goes and how it is named come from the `## Places` section, so an agent
//! never browses for it or numbers anything.

use flumen_model::{
    AiScope, Block, BlockId, BlockKind, Document, FolderId, InsertAt, Layout, PageOp, ParsedBlock,
    SpaceId,
};
use serde_json::{Map, Value, json};

use super::cards::check_markdown_cards;
use super::create::{converted_json, note_error, page_blocks, title_arg};
use super::edit_page::{unescaped, unmarked};
use super::places::{Quick, naming_in, next_decision, places, project_places};
use super::{
    Call, Host, Reply, keep_after, load_visible, note_ref, open_note, require_write,
    str_arg, tag_names, text,
};
use crate::shell::AppLibrary;

/// The tag a scratch note gets.
const SCRATCH: &str = "scratch";
/// How many checklist items an error about `step` names.
const ITEMS_SHOWN: usize = 8;

/// `field`'s text, which can't be empty.
fn needed<'a>(args: &'a Value, field: &str, what: &str) -> Result<&'a str, String> {
    match str_arg(args, field) {
        Some(value) if !value.trim().is_empty() => Ok(value),
        _ => Err(format!("{field}: it is empty; give {what}")),
    }
}

/// `{path, id}` and more, as one JSON text part.
fn reply(lib: &AppLibrary, scope: &AiScope, id: SpaceId, more: Map<String, Value>) -> Vec<Value> {
    let mut out = match note_ref(lib, scope, id) {
        Value::Object(named) => named,
        _ => Map::new(),
    };
    out.extend(more);
    text(Value::Object(out))
}

/// Markdown as blocks, its cards checked, with what the import changed.
async fn blocks_of<H: Host>(
    host: &mut H,
    field: &str,
    markdown: &str,
) -> Result<(Vec<ParsedBlock>, Vec<Value>), String> {
    let (blocks, notes) = page_blocks(host, markdown)
        .await
        .map_err(|why| format!("{field}: {why}"))?;
    check_markdown_cards(&blocks).map_err(|why| format!("{field}: {why}"))?;
    Ok((blocks, converted_json(Some(field), &notes)))
}

/// A page path inside `base`, as `Projects/Orbit` and `Log`; the name may
/// hold a folder of its own (`Notes/Log`).
fn split_page(base: &str, name: &str) -> (String, String) {
    match name.rsplit_once('/') {
        Some((folder, title)) => (format!("{base}/{folder}"), title.to_owned()),
        None => (base.to_owned(), name.to_owned()),
    }
}

pub(super) async fn note<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let words = needed(args, "text", "the note's words")?;
    let title = title_arg(args, "title")?;
    let mut tags = tag_names(args, "tags")?;
    let project = host.lib(|lib| lib.ai_project(&call.scope));
    let places = places(host, call, project).await;
    let (blocks, converted) = blocks_of(host, "text", words).await?;
    let now = host.now();
    let scope = &call.scope;
    let (id, out) = host.lib_mut(|lib| -> Result<_, String> {
        // A strict connection keeps its quick notes in its project.
        let folder = match (&places.quick, scope.strict) {
            (_, true) => Some(project.ok_or_else(|| {
                "text: this connection is strict and has no project folder; the user picks one in Flumen Settings".to_owned()
            })?),
            (Quick::Scratch, false) => None,
            (Quick::Folder(path), false) => lib
                .ai_ensure_folder(path, scope, now)
                .map_err(|err| format!("text: quick notes go in {path}: {err}"))?,
        };
        if places.quick == Quick::Scratch || scope.strict {
            let scratch = flumen_model::parse_allowlist_tag(SCRATCH).expect("a tag name");
            if !tags.iter().any(|tag| tag.key() == scratch.key()) {
                tags.push(scratch);
            }
        }
        let (id, _) = lib
            .create_ai_page_in(title, blocks, folder, scope, &tags, now)
            .map_err(|err| note_error(err, "text"))?;
        let mut more = Map::new();
        let shown = super::shown_tags(lib, lib.space(id).expect("just made"), call.tag());
        more.insert("tags".into(), json!(shown));
        if !converted.is_empty() {
            more.insert("converted".into(), Value::Array(converted));
        }
        Ok((id, reply(lib, scope, id, more)))
    })?;
    keep_after(host, call, id);
    Ok(out)
}

/// Whether `block` is a list line: a Log entry, or a checklist item.
fn is_list(block: &Block) -> bool {
    matches!(
        block.kind(),
        BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Check { .. }
    )
}

/// Where a new Log entry goes: before the first entry when the entries run
/// newest first (their dates say so), else after the last list line, or
/// at the end of a page with none.
fn log_place(doc: &Document) -> (InsertAt, &'static str) {
    let entries: Vec<&Block> = doc
        .iter()
        .map(|(block, _)| block)
        .filter(|block| is_list(block) && block.depth() == 0)
        .collect();
    if let [first, .., last] = entries.as_slice()
        && let (Some(newest), Some(oldest)) = (date_key(first.text()), date_key(last.text()))
        && newest > oldest
    {
        return (InsertAt::Before(first.id()), "top");
    }
    let last_line = doc
        .iter()
        .map(|(block, _)| block)
        .filter(|block| is_list(block))
        .last();
    match last_line {
        Some(block) => (InsertAt::After(block.id()), "end"),
        None => (InsertAt::End, "end"),
    }
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// The date a Log entry starts with, as `(year, month, day)`: `2026-11-26`,
/// `26 Nov 2026`, `Nov 26, 2026`, `26.11.2026`, or `11/26/2026`. Only to
/// compare entries with, so a day-month mix-up between two dates of the
/// same form is the only thing that can go wrong.
pub(super) fn date_key(text: &str) -> Option<(u32, u32, u32)> {
    let head: String = text.trim().chars().take(24).collect();
    let words: Vec<String> = head
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | '-' | '/' | '.' | '(' | ')'))
        .filter(|word| !word.is_empty())
        .take(3)
        .map(str::to_lowercase)
        .collect();
    let [a, b, c] = words.as_slice() else {
        return None;
    };
    let num = |w: &str| w.parse::<u32>().ok();
    let month = |w: &str| {
        MONTHS
            .iter()
            .position(|m| w.starts_with(m))
            .map(|ix| ix as u32 + 1)
    };
    let (year, month, day) = match (num(a), num(b), num(c)) {
        (Some(y), Some(m), Some(d)) if y > 999 => (y, m, d),
        (Some(x), Some(y), Some(z)) if z > 999 => match (x > 12, y > 12) {
            (false, true) => (z, x, y),
            _ => (z, y, x),
        },
        (Some(d), None, Some(y)) if y > 999 => (y, month(b)?, d),
        (None, Some(d), Some(y)) if y > 999 => (y, month(a)?, d),
        _ => return None,
    };
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some((year, month, day))
}

/// An entry's Markdown: `text` as a list line, its later lines inside it.
fn entry_markdown(text: &str) -> String {
    let text = text.trim();
    let listed = ["- ", "* ", "+ "].iter().any(|mark| text.starts_with(mark));
    let mut out = String::new();
    for (ix, line) in text.lines().enumerate() {
        match ix {
            0 if listed => out.push_str(line),
            0 => {
                out.push_str("- ");
                out.push_str(line);
            }
            _ => {
                out.push_str("\n  ");
                out.push_str(line);
            }
        }
    }
    out
}

pub(super) async fn log<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let words = needed(args, "text", "the entry, with its date as the user writes dates")?;
    let (_, base, places) = project_places(host, call, str_arg(args, "project")).await?;
    let (folder_path, title) = split_page(&base, &places.log);
    let path = format!("{folder_path}/{title}");
    let (blocks, converted) = blocks_of(host, "text", &entry_markdown(words)).await?;
    let scope = &call.scope;
    // Several visible Logs is an error that lists them, not a reason to
    // make another.
    let existing = match host.lib(|lib| lib.ai_resolve_note(&path, scope)) {
        Ok(id) => Some(id),
        Err(err @ flumen_model::PathError::Several { .. }) => return Err(format!("project: {err}")),
        Err(_) => None,
    };
    let now = host.now();
    let mut more = Map::new();
    if !converted.is_empty() {
        more.insert("converted".into(), Value::Array(converted));
    }
    let entry_text = |lib: &AppLibrary, id: SpaceId, added: &[flumen_model::BlockId]| {
        let doc = lib.document(id)?;
        let first = added.first().and_then(|block| doc.block(*block))?;
        Some(first.text().to_owned())
    };
    let Some(id) = existing else {
        // No Log yet: one is made with its heading and this entry.
        let mut page = vec![ParsedBlock::plain(
            BlockKind::Heading(flumen_model::HeadingLevel::One),
            title.clone(),
        )];
        page.extend(blocks);
        let (id, out) = host.lib_mut(|lib| -> Result<_, String> {
            let folder = lib
                .ai_ensure_folder(&folder_path, scope, now)
                .map_err(|err| format!("project: {err}"))?;
            let (id, block_ids) = lib
                .create_ai_page_in(Some(&title), page, folder, scope, &[], now)
                .map_err(|err| note_error(err, "project"))?;
            more.insert("entry".into(), json!(entry_text(lib, id, &block_ids[1..])));
            more.insert("at".into(), json!("end"));
            more.insert("made".into(), json!(true));
            Ok((id, reply(lib, scope, id, more)))
        })?;
        keep_after(host, call, id);
        return Ok(out);
    };
    load_visible(host, call, id).await?;
    let out = host.lib_mut(|lib| -> Result<_, String> {
        let doc = lib.document(id).ok_or_else(super::gone)?;
        if doc.layout() != Layout::Pages {
            return Err(format!(
                "project: \"{path}\" is a note space, not a page; the Log must be a page"
            ));
        }
        let (at, end) = log_place(doc);
        let edits = lib
            .ai_apply_page_ops(id, scope, None, vec![PageOp::InsertBlocks { at, blocks }], now)
            .map_err(|err| note_error(err, "text"))?;
        more.insert("entry".into(), json!(entry_text(lib, id, &edits.added)));
        more.insert("at".into(), json!(end));
        Ok(reply(lib, scope, id, more))
    })?;
    keep_after(host, call, id);
    Ok(out)
}

pub(super) async fn decide<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let title = needed(args, "title", "the decision's title, without a number")?.trim();
    let markdown = needed(args, "markdown", "the decision's text")?;
    let (_, base, places) = project_places(host, call, str_arg(args, "project")).await?;
    let (blocks, converted) = blocks_of(host, "markdown", markdown).await?;
    let path = format!("{base}/{}", places.decisions);
    let scope = &call.scope;
    let now = host.now();
    let (id, out) = host.lib_mut(|lib| -> Result<_, String> {
        let folder: Option<FolderId> = lib
            .ai_ensure_folder(&path, scope, now)
            .map_err(|err| format!("project: {err}"))?;
        let naming = &naming_in(lib, scope, folder, &places);
        let mut more = Map::new();
        let full_title = match naming.carries_number(title) {
            true => {
                more.insert(
                    "numbered".into(),
                    json!("the title already starts with a number, so it was used as given; give the title alone and Flumen numbers it"),
                );
                title.to_owned()
            }
            false => {
                let number = next_decision(lib, scope, folder, naming);
                more.insert("number".into(), json!(naming.label(number)));
                naming.title(number, title)
            }
        };
        let (id, _) = lib
            .create_ai_page_in(Some(&full_title), blocks, folder, scope, &[], now)
            .map_err(|err| note_error(err, "project"))?;
        if !converted.is_empty() {
            more.insert("converted".into(), Value::Array(converted));
        }
        Ok((id, reply(lib, scope, id, more)))
    })?;
    keep_after(host, call, id);
    Ok(out)
}

/// The checklist item `step` names: its text exactly (marks and
/// backslashes taken off), then ignoring case, then the one item that
/// holds it. Several at any of those is an error that lists them.
fn find_step(doc: &Document, step: &str, path: &str) -> Result<BlockId, String> {
    let items: Vec<&Block> = doc
        .iter()
        .map(|(block, _)| block)
        .filter(|block| matches!(block.kind(), BlockKind::Check { .. }))
        .collect();
    if items.is_empty() {
        return Err(format!(
            "note: \"{path}\" has no checklist items; give note, the page whose step this is"
        ));
    }
    let wanted = unescaped(&unmarked(step)).trim().to_owned();
    if wanted.is_empty() {
        return Err("step: it holds only Markdown marks; give the item's text".into());
    }
    let lower = wanted.to_lowercase();
    let tries: [&dyn Fn(&str) -> bool; 3] = [
        &|text| text.trim() == wanted,
        &|text| text.trim().to_lowercase() == lower,
        &|text| text.to_lowercase().contains(&lower),
    ];
    let quote = |blocks: &[&Block], ids: bool| {
        blocks
            .iter()
            .take(ITEMS_SHOWN)
            .map(|block| match ids {
                true => format!("{:?} (block {})", block.text(), block.id()),
                false => format!("{:?}", block.text()),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    for matches in tries {
        let hits: Vec<&Block> = items
            .iter()
            .copied()
            .filter(|block| matches(block.text()))
            .collect();
        match hits.as_slice() {
            [] => continue,
            [only] => return Ok(only.id()),
            many => {
                // Items with the same text can only be told apart by id.
                let same = many.iter().all(|block| block.text().trim() == many[0].text().trim());
                let how = match same {
                    true => "give block, the id of the one to tick",
                    false => "give one's whole text, or block, its id",
                };
                return Err(format!(
                    "step: {} checklist items in \"{path}\" match {wanted:?}: {}; {how}",
                    many.len(),
                    quote(many, true)
                ));
            }
        }
    }
    Err(format!(
        "step: no checklist item in \"{path}\" matches {wanted:?}; its items are {}",
        quote(&items, false)
    ))
}

/// The checklist item whose block id is `raw`.
fn step_by_id(doc: &Document, raw: &str, path: &str) -> Result<BlockId, String> {
    BlockId::parse_str(raw.trim())
        .filter(|id| {
            doc.block(*id)
                .is_some_and(|block| matches!(block.kind(), BlockKind::Check { .. }))
        })
        .ok_or_else(|| {
            format!(
                "block: no checklist item {raw:?} is in \"{path}\"; give step, its text, or an id a read with blocks: true lists"
            )
        })
}

/// A new unticked item from `field`'s text, at `depth` like the item it
/// goes beside.
async fn new_item<H: Host>(
    host: &mut H,
    field: &str,
    raw: &str,
    depth: u8,
) -> Result<ParsedBlock, String> {
    let words = unmarked(raw);
    if words.trim().is_empty() || words.contains(['\n', '\r']) {
        return Err(format!("{field}: give the new step as one line of text"));
    }
    let (mut blocks, _) = blocks_of(host, field, &format!("- [ ] {}", words.trim())).await?;
    match (blocks.len(), blocks.first().map(|b| b.kind)) {
        (1, Some(BlockKind::Check { .. })) => {
            let mut item = blocks.remove(0);
            item.depth = depth;
            Ok(item)
        }
        _ => Err(format!("{field}: give the new step as one line of text")),
    }
}

pub(super) async fn tick<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let by_id = str_arg(args, "block");
    let step = match (by_id, str_arg(args, "step")) {
        (Some(_), Some(_)) => return Err("step: give step or block, not both".into()),
        (Some(_), None) => "",
        (None, _) => needed(args, "step", "the checklist item's text, or block, its id")?,
    };
    let done = args.get("done").and_then(Value::as_bool).unwrap_or(true);
    let scope = &call.scope;
    let note = match str_arg(args, "note") {
        Some(raw) => open_note(host, call, "note", raw).await?,
        None => {
            let (_, base, places) = project_places(host, call, str_arg(args, "project")).await?;
            let (folder, title) = split_page(&base, &places.roadmap);
            let path = format!("{folder}/{title}");
            let found = host.lib(|lib| lib.ai_resolve_note(&path, scope));
            let id = found.map_err(|_| {
                format!(
                    "note: the project has no {title} page at \"{path}\"; give note, the path or id of the page with the checklist"
                )
            })?;
            load_visible(host, call, id).await?;
            id
        }
    };
    let (block, depth, was, item_text) = host.lib(|lib| -> Result<_, String> {
        let path = lib.ai_note_path(note, scope).ok_or_else(super::gone)?;
        let doc = lib.document(note).ok_or_else(super::gone)?;
        if doc.layout() != Layout::Pages {
            return Err(format!(
                "note: \"{path}\" is a note space; tick changes a page's checklist"
            ));
        }
        let block = match by_id {
            Some(raw) => step_by_id(doc, raw, &path)?,
            None => find_step(doc, step, &path)?,
        };
        let item = doc.block(block).ok_or_else(super::gone)?;
        let was = matches!(item.kind(), BlockKind::Check { done: true });
        Ok((block, item.depth(), was, item.text().trim().to_owned()))
    })?;
    let mut ops = vec![PageOp::UpdateBlock {
        block_id: block,
        kind: None,
        markdown: None,
        done: Some(done),
        lang: None,
    }];
    let mut adds = vec![];
    for (field, after) in [("add_after", true), ("add_before", false)] {
        if let Some(raw) = str_arg(args, field) {
            // The new step's text, not the step being ticked: the same
            // text would add a copy of it.
            let words = unescaped(&unmarked(raw));
            if words.trim().to_lowercase() == item_text.to_lowercase() {
                return Err(format!(
                    "{field}: it is the ticked step's own text, {item_text:?}; {field} is the text of a new step to add, so leave it out to only tick"
                ));
            }
            let item = new_item(host, field, raw, depth).await?;
            let at = match after {
                true => InsertAt::After(block),
                false => InsertAt::Before(block),
            };
            ops.push(PageOp::InsertBlocks {
                at,
                blocks: vec![item],
            });
            adds.push(if after { "after" } else { "before" });
        }
    }
    let now = host.now();
    let out = host.lib_mut(|lib| -> Result<_, String> {
        let edits = lib
            .ai_apply_page_ops(note, scope, None, ops, now)
            .map_err(|err| note_error(err, "step"))?;
        let doc = lib.document(note).ok_or_else(super::gone)?;
        let text_of = |id: BlockId| doc.block(id).map(|b| b.text().to_owned());
        let mut more = Map::new();
        more.insert(
            "item".into(),
            json!({ "text": text_of(block), "done": done, "was_done": was }),
        );
        let added: Vec<Value> = edits
            .added
            .iter()
            .zip(&adds)
            .map(|(id, at)| json!({ "text": text_of(*id), "done": false, "at": at }))
            .collect();
        match added.len() {
            0 => {}
            1 => {
                more.insert("added".into(), added[0].clone());
            }
            _ => {
                more.insert("added".into(), Value::Array(added));
            }
        }
        Ok(reply(lib, scope, note, more))
    })?;
    keep_after(host, call, note);
    Ok(out)
}
