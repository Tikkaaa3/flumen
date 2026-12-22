//! `edit_page`: ops on a note page, applied in order, all or none, as one
//! undo step. A block is named by text in it, as the page is before the
//! call, or by its id.

use flumen_model::{
    AiNoteError, Block, BlockId, BlockKind, CodeLang, Document, HeadingLevel, InsertAt, Layout,
    PageOp, ParsedBlock, parse_code_lang,
};
use serde_json::{Map, Value, json};

use super::cards::{card_color, check_markdown_cards, parse_card};
use super::create::{blocks_without_alt, converted_json, note_error, page_blocks};
use super::read::block_markdown;
use super::{Call, Host, Reply, keep_after, note_ref, open_note, require_write, str_arg, text};
use crate::mcp::canvas_json::{kind_key, preview};

/// The fields each op takes besides `op`.
fn takes(op: &str) -> &'static [&'static str] {
    match op {
        "replace" => &["find", "with", "all"],
        "change" => &["find", "block", "markdown", "kind", "done", "lang", "color"],
        "insert" => &["after", "before", "markdown", "section"],
        "append" | "prepend" => &["markdown", "under"],
        "remove" => &["find", "block"],
        "cards" => &["cards", "under"],
        "alt" => &["find", "block", "alt"],
        _ => &[],
    }
}

/// One op of the call as far as it can be read without the note.
struct Op<'a> {
    name: String,
    kind: &'a str,
    fields: &'a Map<String, Value>,
}

impl Op<'_> {
    fn str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }

    fn need(&self, key: &str) -> Result<&str, String> {
        self.str(key)
            .ok_or_else(|| format!("{}.{key}: {} needs it", self.name, self.kind))
    }

    fn err(&self, field: &str, why: impl std::fmt::Display) -> String {
        format!("{}.{field}: {why}", self.name)
    }
}

pub(super) async fn edit_page<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    let scope = &call.scope;
    let detail = super::full(args);
    let note = open_note(host, call, "note", str_arg(args, "note").unwrap_or("")).await?;
    let mut items = args
        .get("ops")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // `append` is the common edit without an ops list: Markdown at the
    // end, or under a heading, done after any ops.
    match (str_arg(args, "append"), str_arg(args, "under")) {
        (Some(markdown), under) => {
            let mut op = json!({ "op": "append", "markdown": markdown });
            if let Some(under) = under {
                op["under"] = json!(under);
            }
            items.push(op);
        }
        (None, Some(_)) => {
            return Err(
                "under: it goes with append, the Markdown to add under that heading".into(),
            );
        }
        (None, None) if items.is_empty() => {
            return Err(
                "append: give append, the Markdown to add at the end (or under a heading), or ops to change the page".into(),
            );
        }
        (None, None) => {}
    }
    let appended = str_arg(args, "append").map(|_| items.len() - 1);
    let mut ops = Vec::with_capacity(items.len());
    for (ix, item) in items.iter().enumerate() {
        let name = match appended == Some(ix) {
            true => "append".to_owned(),
            false => format!("ops[{ix}]"),
        };
        let fields = item.as_object().ok_or_else(|| {
            format!("{name}: an op is an object like {{\"op\": \"append\", \"markdown\": \"...\"}}")
        })?;
        let kind = fields
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{name}.op: it is missing"))?;
        // A field another op takes would otherwise do nothing here.
        let known = takes(kind);
        if let Some(stray) = fields
            .keys()
            .find(|key| *key != "op" && !known.contains(&key.as_str()))
        {
            return Err(format!(
                "{name}.{stray}: {kind} doesn't take it; it takes {}",
                known.join(", ")
            ));
        }
        ops.push(Op { name, kind, fields });
    }

    // Blocks are found in the note as it is before the call.
    let (targets, was) = host.lib(|lib| -> Result<(Vec<Target>, Vec<Value>), String> {
        if !lib.ai_visible(note, scope) {
            return Err(super::gone());
        }
        let layout = lib.space(note).map(|space| space.layout());
        if layout != Some(Layout::Pages) {
            return Err(match layout {
                Some(Layout::Canvas) => "note: this note is a note space; edit_canvas changes it (a box whose text holds `?? question` lines adds cards)",
                _ => "note: a PDF can't be edited",
            }
            .into());
        }
        let real = lib.document(note).ok_or_else(super::gone)?;
        // Found, and quoted in a refusal, as this agent reads the note: a
        // link's words never give away a note it can't see.
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let shown = real.hiding_links(&hidden);
        let doc = shown.as_ref().unwrap_or(real);
        let targets = ops
            .iter()
            .map(|op| target_of(doc, op))
            .collect::<Result<Vec<_>, _>>()?;
        // Each changed block's Markdown before the call, so the reply shows
        // what a change replaced and it can be given back.
        let was = ops
            .iter()
            .zip(&targets)
            .filter_map(|(op, target)| match (op.kind, target) {
                ("change", Target::Block(block, _)) => Some(json!({
                    "block": block.to_string(),
                    "markdown": block_markdown(lib, scope, doc, *block),
                })),
                _ => None,
            })
            .collect();
        Ok((targets, was))
    })?;

    // Markdown that adds blocks is parsed here, its images stored and its
    // conversions noted, and goes in as blocks.
    let mut page_ops = Vec::with_capacity(ops.len());
    let mut names = Vec::with_capacity(ops.len());
    let mut converted = Vec::new();
    let mut replaces = false;
    for (op, target) in ops.iter().zip(targets) {
        let mut push = |page_op: PageOp| {
            names.push(op.name.clone());
            page_ops.push(page_op);
        };
        match (op.kind, target) {
            ("replace", target) => {
                replaces = true;
                let find = match target {
                    Target::Text(find) => find,
                    _ => op.need("find")?.to_owned(),
                };
                push(PageOp::ReplaceText {
                    block_id: None,
                    find,
                    replace: op.need("with")?.to_owned(),
                    all: op
                        .fields
                        .get("all")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                });
            }
            ("change", Target::Block(block, was)) => {
                let lang = op
                    .str("lang")
                    .map(|raw| parse_lang(raw).map_err(|why| op.err("lang", why)))
                    .transpose()?;
                let done = op.fields.get("done").and_then(Value::as_bool);
                let kind = op
                    .str("kind")
                    .map(|raw| parse_block_kind(raw, done, lang).map_err(|why| op.err("kind", why)))
                    .transpose()?;
                let markdown = op.str("markdown").map(str::to_owned);
                let color = match op.fields.get("color") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(value) => Some(Some(
                        card_color(value.as_str().unwrap_or(""))
                            .map_err(|why| op.err("color", why))?,
                    )),
                };
                let edits =
                    kind.is_some() || markdown.is_some() || done.is_some() || lang.is_some();
                if !edits && color.is_none() {
                    return Err(format!(
                        "{}: change needs markdown, kind, done, lang, or color",
                        op.name
                    ));
                }
                if let Some(markdown) = &markdown
                    && !kind.unwrap_or(was).is_code()
                {
                    // What the block's new Markdown loses, and a card's
                    // cloze, are checked as a new page's are.
                    let (parsed, notes) = flumen_model::parse_markdown_report(markdown);
                    check_markdown_cards(&parsed).map_err(|why| op.err("markdown", why))?;
                    converted.extend(converted_json(Some(&op.name), &notes));
                }
                if edits {
                    push(PageOp::UpdateBlock {
                        block_id: block,
                        kind,
                        markdown,
                        done,
                        lang,
                    });
                }
                if let Some(color) = color {
                    push(PageOp::SetColor {
                        block_id: block,
                        color,
                    });
                }
            }
            ("remove", Target::Block(block, _)) => push(PageOp::RemoveBlock { block_id: block }),
            ("alt", Target::Block(block, _)) => push(PageOp::SetAlt {
                block_id: block,
                alt: op.str("alt").unwrap_or("").to_owned(),
            }),
            ("insert" | "append" | "prepend", Target::At(at)) => {
                let (blocks, notes) = page_blocks(host, op.need("markdown")?)
                    .await
                    .map_err(|why| op.err("markdown", why))?;
                check_markdown_cards(&blocks).map_err(|why| op.err("markdown", why))?;
                converted.extend(converted_json(Some(&op.name), &notes));
                push(PageOp::InsertBlocks { at, blocks });
            }
            ("cards", Target::At(at)) => {
                let cards = op
                    .fields
                    .get("cards")
                    .and_then(Value::as_array)
                    .ok_or_else(|| op.err("cards", "cards needs a list of cards"))?;
                let blocks = card_blocks(cards).map_err(|why| op.err("cards", why))?;
                push(PageOp::InsertBlocks { at, blocks });
            }
            (kind, _) => {
                return Err(format!(
                    "{}.op: {kind:?} isn't an op; use replace, change, insert, append, prepend, remove, cards, or alt",
                    op.name
                ));
            }
        }
    }

    let now = host.now();
    let before = host.lib(|lib| lib.space(note).map(flumen_model::link_title));
    let out = host.lib_mut(|lib| -> Result<Value, String> {
        let edits = lib
            .ai_apply_page_ops(note, scope, None, page_ops, now)
            .map_err(|err| match err {
                AiNoteError::InOp { index, message } => format!(
                    "{}: {message}{}; nothing in this call was applied",
                    names.get(index).map_or("an op", String::as_str),
                    replace_hint(&ops, names.get(index), &message)
                ),
                other => note_error(other, "note"),
            })?;
        // The path, and what changed; ids and where the new blocks are
        // only with `detail: "full"`.
        let mut out = Map::new();
        match detail {
            true => {
                if let Value::Object(named) = note_ref(lib, scope, note) {
                    out.extend(named);
                }
            }
            false => {
                out.insert(
                    "path".into(),
                    json!(lib.ai_note_path(note, scope).unwrap_or_default()),
                );
            }
        }
        let after = lib.space(note).map(flumen_model::link_title);
        if before != after {
            // A note named after its first line follows it.
            out.insert("retitled".into(), json!({ "from": before, "to": after }));
        }
        for (key, count) in [
            ("added", edits.added.len()),
            ("changed", edits.updated.len()),
            ("removed", edits.removed.len()),
        ] {
            if count > 0 {
                out.insert(key.into(), json!(count));
            }
        }
        if replaces {
            out.insert("replaced".into(), json!(edits.replaced));
        }
        if detail && !was.is_empty() {
            out.insert("was".into(), Value::Array(was));
        }
        let doc = lib.document(note);
        // Where what it added starts and ends on the page, for the next
        // edit to aim at.
        if let Some(doc) = doc.filter(|_| detail) {
            let mut places: Vec<usize> = edits
                .added
                .iter()
                .filter_map(|id| doc.index_of(*id))
                .collect();
            places.sort_unstable();
            let hidden = |id| lib.ai_hidden_title(id, scope);
            let end = |ix: &usize| {
                doc.get(*ix).map(|block| {
                    let text = flumen_model::hide_links(block.text(), block.marks(), &hidden);
                    json!({ "id": block.id().to_string(), "preview": preview(&text) })
                })
            };
            if let Some(first) = places.first().and_then(end) {
                out.insert("added_first".into(), first);
            }
            if places.len() > 1
                && let Some(last) = places.last().and_then(end)
            {
                out.insert("added_last".into(), last);
            }
        }
        let mut warnings: Vec<String> = edits
            .mixed_marks
            .iter()
            .map(|id| {
                format!(
                    "replace in block {id}: the replaced words mixed formatting (such as bold and plain), so the new words took the formatting where they start; a change op with markdown sets it exactly"
                )
            })
            .collect();
        if let Some(doc) = doc {
            // New images, and images whose alt text the call cleared.
            warnings.extend(blocks_without_alt(
                doc,
                edits.added.iter().chain(&edits.updated).copied(),
            ));
        }
        if !warnings.is_empty() {
            out.insert("warnings".into(), json!(warnings));
        }
        if !converted.is_empty() {
            out.insert("converted".into(), Value::Array(converted));
        }
        Ok(Value::Object(out))
    })?;
    // The library kept the note as it was before the change; this keeps it
    // as the app left it.
    keep_after(host, call, note);
    Ok(text(out))
}

/// What an op aims at in the note as it is before the call.
enum Target {
    /// Nothing to find.
    None,
    /// The words `replace` looks for as it runs: as given, or without
    /// their backslash escapes when only that form is in the note.
    Text(String),
    /// One block, with the kind it has.
    Block(BlockId, BlockKind),
    /// Where new blocks go.
    At(InsertAt),
}

fn target_of(doc: &Document, op: &Op<'_>) -> Result<Target, String> {
    let kind_of = |id: BlockId| doc.block(id).map_or(BlockKind::Paragraph, Block::kind);
    match op.kind {
        "change" | "remove" | "alt" => {
            let block = match (op.str("block"), op.str("find")) {
                (Some(_), Some(_)) => {
                    return Err(format!("{}: give find or block, not both", op.name));
                }
                (Some(raw), None) => block_by_id(doc, raw).map_err(|why| op.err("block", why))?,
                (None, Some(find)) => {
                    let block = find_block(doc, find, op.kind == "alt")
                        .map_err(|why| op.err("find", why))?;
                    if op.kind == "change"
                        && let Some(markdown) = op.str("markdown")
                    {
                        keeps_other_words(doc, block, find, markdown)
                            .map_err(|why| op.err("find", why))?;
                    }
                    block
                }
                (None, None) => {
                    return Err(format!(
                        "{}: {} needs find (text in the block) or block (its id)",
                        op.name, op.kind
                    ));
                }
            };
            Ok(Target::Block(block, kind_of(block)))
        }
        "insert" => {
            let section = op.fields.get("section").and_then(Value::as_bool) == Some(true);
            let (field, raw, after) = match (op.str("after"), op.str("before")) {
                (Some(_), Some(_)) => {
                    return Err(format!("{}: give after or before, not both", op.name));
                }
                (Some(raw), None) => ("after", raw, true),
                (None, Some(raw)) => ("before", raw, false),
                (None, None) => {
                    return Err(format!(
                        "{}: insert needs after or before (text in the block beside it); append adds at the end",
                        op.name
                    ));
                }
            };
            let block = named_block(doc, raw).map_err(|why| op.err(field, why))?;
            Ok(Target::At(match (after, section) {
                (true, true) => {
                    InsertAt::After(section_end(doc, block).map_err(|why| op.err("section", why))?)
                }
                (true, false) => InsertAt::After(block),
                (false, false) => InsertAt::Before(block),
                (false, true) => {
                    return Err(op.err("section", "it goes with after, on a heading"));
                }
            }))
        }
        "append" | "prepend" | "cards" => {
            let Some(under) = op.str("under") else {
                return Ok(Target::At(match (op.kind, doc.get(0)) {
                    ("prepend", Some(first)) => InsertAt::Before(first.id()),
                    _ => InsertAt::End,
                }));
            };
            let heading = find_heading(doc, under).map_err(|why| op.err("under", why))?;
            Ok(Target::At(InsertAt::After(match op.kind {
                "prepend" => heading,
                _ => section_end(doc, heading).map_err(|why| op.err("under", why))?,
            })))
        }
        "replace" => {
            let find = op.need("find")?;
            for (field, value) in [("find", find), ("with", op.need("with")?)] {
                if value.contains(['\n', '\r']) {
                    return Err(op.err(
                        field,
                        "it holds a line break, and replace changes words within one block; to change a block's lines, use change with markdown, or insert with markdown to add blocks",
                    ));
                }
            }
            let in_note = |wanted: &str| {
                doc.iter()
                    .any(|(block, _)| !block.kind().is_image() && block.text().contains(wanted))
            };
            let plain = unescaped(find);
            Ok(Target::Text(match !in_note(find) && in_note(&plain) {
                true => plain,
                false => find.to_owned(),
            }))
        }
        _ => Ok(Target::None),
    }
}

/// Whether `text` is only the date and source that end a preference line,
/// as in `(2026-11-26, Claude Code)`.
fn is_date_and_source(text: &str) -> bool {
    text.trim()
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .filter(|inner| !inner.contains(['(', ')']))
        .and_then(|inner| inner.split_once(", "))
        .is_some_and(|(date, source)| {
            date.contains(|c: char| c.is_ascii_digit()) && !source.trim().is_empty()
        })
}

/// The lowercased words of `text`, its runs of letters and digits.
fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// A `change` that names its block by only part of its text, and whose
/// new Markdown keeps fewer than half of the block's other words, would
/// lose them:
/// an agent fixing a word with it loses the rest of the line. Naming the
/// block by its id, or by its whole text, rewrites it as given.
fn keeps_other_words(
    doc: &Document,
    block: BlockId,
    find: &str,
    markdown: &str,
) -> Result<(), String> {
    let Some(old) = doc.block(block) else {
        return Ok(());
    };
    let text = old.text();
    let Some(form) = find_forms(find)
        .into_iter()
        .find(|form| text.contains(form.as_str()))
    else {
        return Ok(());
    };
    let rest = text.replacen(form.as_str(), " ", 1);
    // A preference named by its whole rule: the new line brings a date and
    // source of its own, so the old ones aren't lost words.
    let new_tail = markdown.trim_end().rfind('(').map(|at| &markdown[at..]);
    if is_date_and_source(&rest) && new_tail.is_some_and(is_date_and_source) {
        return Ok(());
    }
    let mut others = words_of(&rest);
    others.sort_unstable();
    others.dedup();
    let new = words_of(&unescaped(markdown));
    // A shared "the" alone doesn't make it a rewrite of the same line.
    let kept = others.iter().filter(|word| new.contains(word)).count();
    if kept * 2 >= others.len() {
        return Ok(());
    }
    Err(format!(
        "{form:?} is only part of block {block} ({:?}), and change sets the whole block to markdown, which drops most of its other words; to change words, use replace with find and with; to rewrite the block, give its whole text as find, or block (its id)",
        preview(text)
    ))
}

/// For a `replace` whose words weren't found: the form without backslash
/// escapes, which was looked for too.
fn replace_hint(ops: &[Op<'_>], name: Option<&String>, message: &str) -> String {
    let Some(op) = ops.iter().find(|op| Some(&op.name) == name) else {
        return String::new();
    };
    match (op.kind, op.str("find")) {
        ("replace", Some(find)) if message.contains("isn't in") && unescaped(find) != find => {
            format!(" (nor {:?}, without its backslashes)", unescaped(find))
        }
        _ => String::new(),
    }
}

/// `text` without the backslashes Markdown puts before punctuation: `read`
/// shows the text `Topics/<topic>` as `Topics/\<topic\>`, and `2 * 3` as
/// `2 \* 3`.
pub(super) fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(next) if c == '\\' && next.is_ascii_punctuation() => {
                out.push(*next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// The forms of `find` a block's own text may hold, as given first: then
/// without Markdown marks, without backslash escapes, and without both.
fn find_forms(find: &str) -> Vec<String> {
    let unmarked = unmarked(find);
    let mut forms: Vec<String> = Vec::with_capacity(4);
    for form in [
        find.to_owned(),
        unmarked.clone(),
        unescaped(find),
        unescaped(&unmarked),
    ] {
        if !form.trim().is_empty() && !forms.contains(&form) {
            forms.push(form);
        }
    }
    forms
}

/// The block `raw` is the id of.
fn block_by_id(doc: &Document, raw: &str) -> Result<BlockId, String> {
    BlockId::parse_str(raw.trim())
        .filter(|id| doc.index_of(*id).is_some())
        .ok_or_else(|| {
            format!(
                "no block {raw:?} is in this note; read it with blocks: true for its block ids, or name the block with find"
            )
        })
}

/// The block `raw` names: by its id, or else by text in it.
fn named_block(doc: &Document, raw: &str) -> Result<BlockId, String> {
    match BlockId::parse_str(raw.trim()).filter(|id| doc.index_of(*id).is_some()) {
        Some(id) => Ok(id),
        None => find_block(doc, raw, false),
    }
}

/// `text` without the Markdown marks a block's own text never holds: the
/// mark that starts its line (`## `, `- [ ] `, `- `, `1. `, `> `, `?? `)
/// and the marks around words.
pub(super) fn unmarked(text: &str) -> String {
    let mut line = text.trim();
    for mark in [
        "### ", "## ", "# ", "- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "> ", "?? ",
    ] {
        if let Some(rest) = line.strip_prefix(mark) {
            line = rest;
            break;
        }
    }
    if let Some((number, rest)) = line.split_once(". ")
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
    {
        line = rest;
    }
    line.replace("**", "")
        .replace("==", "")
        .replace("~~", "")
        .replace('`', "")
}

/// The one block whose text holds `find`: exact and case-sensitive, on a
/// block's own text, which holds no Markdown marks. Text written with its
/// marks (`## Plans`, `- [ ] Ship`) is tried without them. With `images`,
/// only images are looked at, by their alt text. No block, or several, is
/// an error that says how many and quotes the first two.
fn find_block(doc: &Document, find: &str, images: bool) -> Result<BlockId, String> {
    if find.trim().is_empty() {
        return Err("it is empty; give text from the block".into());
    }
    let holding = |wanted: &str| -> Vec<&Block> {
        doc.iter()
            .map(|(block, _)| block)
            .filter(|block| match (images, block.kind().is_image()) {
                (true, true) => block.alt().contains(wanted),
                (false, false) => block.text().contains(wanted),
                _ => false,
            })
            .collect()
    };
    let forms = find_forms(find);
    let hits = forms
        .iter()
        .map(|form| holding(form))
        .find(|hits| !hits.is_empty())
        .unwrap_or_default();
    match hits.as_slice() {
        [only] => Ok(only.id()),
        [] if images => Err(format!(
            "no image's alt text holds {find:?}; give block, the image's block id, which a read with blocks: true lists"
        )),
        [] => {
            let others: Vec<String> = forms
                .iter()
                .skip(1)
                .map(|form| format!("{form:?}"))
                .collect();
            let nor = match others.is_empty() {
                true => String::new(),
                false => format!(" (nor {})", others.join(" or ")),
            };
            Err(format!(
                "no block holds the text {find:?}{nor}, as the page was before this call; find is words from one block, exact and case-sensitive, so give fewer of them, or the block's id (a read with blocks: true lists them)"
            ))
        }
        several => {
            let quoted: Vec<String> = several
                .iter()
                .take(2)
                .map(|block| {
                    let shown = match block.kind().is_image() {
                        true => block.alt(),
                        false => block.text(),
                    };
                    format!("{:?} (block {})", preview(shown), block.id())
                })
                .collect();
            Err(format!(
                "{find:?} is in {} blocks: {}; make it longer so it names one, or give its block id instead",
                several.len(),
                quoted.join(", ")
            ))
        }
    }
}

/// The one heading whose text holds `under`.
fn find_heading(doc: &Document, under: &str) -> Result<BlockId, String> {
    let wanted = unmarked(under);
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Err("it is empty; give a heading's text".into());
    }
    let headings: Vec<&Block> = doc
        .iter()
        .map(|(block, _)| block)
        .filter(|block| matches!(block.kind(), BlockKind::Heading(_)))
        .collect();
    // As given, then without backslash escapes; a heading that is exactly
    // the text wins over those that only hold it.
    let plain = unescaped(wanted);
    let forms = [wanted, plain.as_str()];
    let matching = |test: &dyn Fn(&str, &str) -> bool| -> Vec<&&Block> {
        forms
            .iter()
            .map(|form| {
                headings
                    .iter()
                    .filter(|block| test(block.text().trim(), form))
                    .collect::<Vec<_>>()
            })
            .find(|hits| !hits.is_empty())
            .unwrap_or_default()
    };
    let exact = matching(&|text, form| text == form);
    let holding: Vec<&&Block> = match exact.is_empty() {
        true => matching(&|text, form| text.contains(form)),
        false => exact,
    };
    match holding.as_slice() {
        [only] => Ok(only.id()),
        [] => {
            let names: Vec<String> = headings
                .iter()
                .take(8)
                .map(|block| format!("{:?}", preview(block.text())))
                .collect();
            Err(match names.is_empty() {
                true => format!("no heading {under:?}: this page has no headings; leave under out"),
                false => format!(
                    "no heading {under:?}; this page's headings are {}",
                    names.join(", ")
                ),
            })
        }
        several => Err(format!(
            "{under:?} is in {} headings: {}; make it longer so it names one",
            several.len(),
            several
                .iter()
                .take(2)
                .map(|block| format!("{:?}", preview(block.text())))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The last block of the section `heading` starts: the block before the
/// next heading of its level or higher, or the page's last block.
pub(super) fn section_end(doc: &Document, heading: BlockId) -> Result<BlockId, String> {
    let rank = |kind: BlockKind| match kind {
        BlockKind::Heading(HeadingLevel::One) => Some(1),
        BlockKind::Heading(HeadingLevel::Two) => Some(2),
        BlockKind::Heading(HeadingLevel::Three) => Some(3),
        _ => None,
    };
    let ix = doc
        .index_of(heading)
        .ok_or_else(|| "the block isn't in this note".to_owned())?;
    let kind = doc.get(ix).map(|block| block.kind());
    let Some(level) = kind.and_then(rank) else {
        let what = kind.map_or("block", kind_key);
        return Err(format!(
            "it needs a heading, and this block is a {what}; leave section out to insert right after it"
        ));
    };
    let mut last = ix;
    while let Some(block) = doc.get(last + 1) {
        if rank(block.kind()).is_some_and(|other| other <= level) {
            break;
        }
        last += 1;
    }
    Ok(doc.get(last).map_or(heading, |block| block.id()))
}

/// The cards of a `cards` op as card blocks, each with the colour it asks
/// for. One bad card and none is added; the error lists each.
fn card_blocks(cards: &[Value]) -> Result<Vec<ParsedBlock>, String> {
    let mut blocks = Vec::with_capacity(cards.len());
    let mut bad = Vec::new();
    for (ix, item) in cards.iter().enumerate() {
        let mut item = item.clone();
        let color = item
            .as_object_mut()
            .and_then(|fields| fields.remove("color"));
        let color = match color.as_ref().and_then(Value::as_str) {
            Some(raw) => match card_color(raw) {
                Ok(color) => Some(color),
                Err(why) => {
                    bad.push(format!("cards[{ix}]: {why}"));
                    None
                }
            },
            None => None,
        };
        match parse_card(&item) {
            Ok((text, marks)) => {
                blocks
                    .push(ParsedBlock::with_marks(BlockKind::Card, text, marks).with_color(color));
            }
            Err(why) => bad.push(format!("cards[{ix}]: {why}")),
        }
    }
    if !bad.is_empty() {
        return Err(format!(
            "{} of {} cards can't be added, so none were: {}",
            bad.len(),
            cards.len(),
            bad.join("; ")
        ));
    }
    Ok(blocks)
}

/// A code language key, or an error listing the keys.
fn parse_lang(raw: &str) -> Result<CodeLang, String> {
    let lang = parse_code_lang(raw);
    let plain = matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "" | "plain" | "text" | "txt" | "plaintext"
    );
    if lang != CodeLang::Plain || plain {
        return Ok(lang);
    }
    let keys: Vec<&str> = CodeLang::ALL.iter().map(|(_, key, _)| *key).collect();
    Err(format!(
        "unknown language {raw:?}; use one of: {}",
        keys.join(", ")
    ))
}

fn parse_block_kind(
    raw: &str,
    done: Option<bool>,
    lang: Option<CodeLang>,
) -> Result<BlockKind, String> {
    match raw {
        "paragraph" => Ok(BlockKind::Paragraph),
        "heading1" => Ok(BlockKind::Heading(HeadingLevel::One)),
        "heading2" => Ok(BlockKind::Heading(HeadingLevel::Two)),
        "heading3" => Ok(BlockKind::Heading(HeadingLevel::Three)),
        "bulleted" => Ok(BlockKind::Bulleted),
        "numbered" => Ok(BlockKind::Numbered),
        "check" => Ok(BlockKind::Check {
            done: done.unwrap_or(false),
        }),
        "quote" => Ok(BlockKind::Quote),
        "code" => Ok(BlockKind::Code(lang.unwrap_or(CodeLang::Plain))),
        "card" => Ok(BlockKind::Card),
        other => Err(format!("unknown kind {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use flumen_model::{Marks, OrderKey, SpaceId};

    use super::*;

    fn page(lines: &[(BlockKind, &str)]) -> Document {
        let space = SpaceId::from_bytes(&[2; 16]).unwrap();
        let blocks: Vec<Block> = lines
            .iter()
            .enumerate()
            .map(|(n, (kind, text))| {
                Block::from_stored(
                    BlockId::from_bytes(&[&[0x20; 15][..], &[n as u8]].concat()).unwrap(),
                    space,
                    None,
                    OrderKey::from_bytes(vec![n as u8 + 1]).unwrap(),
                    *kind,
                    (*text).to_owned(),
                    Marks::plain(text.len() as u32),
                    None,
                )
                .unwrap()
            })
            .collect();
        Document::pages(space, blocks, vec![]).unwrap()
    }

    fn plan() -> Document {
        let h = BlockKind::Heading;
        page(&[
            (h(HeadingLevel::One), "Plan"),
            (h(HeadingLevel::Two), "Milestones"),
            (BlockKind::Check { done: false }, "Ship sync"),
            (h(HeadingLevel::Three), "Details"),
            (BlockKind::Paragraph, "More about sync"),
            (h(HeadingLevel::Two), "Risks"),
            (BlockKind::Paragraph, "Last"),
        ])
    }

    #[test]
    fn a_section_ends_before_the_next_heading_of_its_level_or_higher() {
        let doc = plan();
        let id = |ix: usize| doc.get(ix).unwrap().id();
        // Milestones runs through its ### subsection, up to Risks.
        assert_eq!(section_end(&doc, id(1)), Ok(id(4)));
        assert_eq!(section_end(&doc, id(3)), Ok(id(4)));
        // The last section and the H1 run to the end of the page.
        assert_eq!(section_end(&doc, id(5)), Ok(id(6)));
        assert_eq!(section_end(&doc, id(0)), Ok(id(6)));
        let err = section_end(&doc, id(2)).unwrap_err();
        assert!(
            err.contains("needs a heading") && err.contains("check"),
            "{err}"
        );
    }

    #[test]
    fn a_block_is_found_by_its_text_with_or_without_markdown_marks() {
        let doc = plan();
        let id = |ix: usize| doc.get(ix).unwrap().id();
        assert_eq!(find_block(&doc, "Ship sync", false), Ok(id(2)));
        assert_eq!(find_block(&doc, "- [ ] Ship sync", false), Ok(id(2)));
        assert_eq!(find_block(&doc, "## Milestones", false), Ok(id(1)));
        assert_eq!(find_block(&doc, "**Last**", false), Ok(id(6)));
        // Exact and case-sensitive.
        let none = find_block(&doc, "ship sync", false).unwrap_err();
        assert!(
            none.starts_with("no block holds the text \"ship sync\""),
            "{none}"
        );
        // Several: how many, and the first two.
        let several = find_block(&doc, "sync", false).unwrap_err();
        assert_eq!(
            several,
            "\"sync\" is in 2 blocks: \"Ship sync\" (block 20202020-2020-2020-2020-202020202002), \"More about sync\" (block 20202020-2020-2020-2020-202020202004); make it longer so it names one, or give its block id instead"
        );
        assert!(find_block(&doc, "  ", false).is_err());
        // The miss says what was looked for, and no longer sends the
        // agent to read the note, which shows the same text.
        assert!(!none.contains("read the note"), "{none}");
        let marked = find_block(&doc, "- [ ] ship", false).unwrap_err();
        assert!(marked.contains(r#"(nor "ship")"#), "{marked}");
        // A heading is named by its text, the whole of it first.
        assert_eq!(find_heading(&doc, "Risks"), Ok(id(5)));
        assert_eq!(find_heading(&doc, "## Risks"), Ok(id(5)));
        assert_eq!(find_heading(&doc, "Plan"), Ok(id(0)));
        let err = find_heading(&doc, "Goals").unwrap_err();
        assert!(
            err.contains("this page's headings are \"Plan\", \"Milestones\""),
            "{err}"
        );
        // An id works where text does.
        assert_eq!(named_block(&doc, &id(4).to_string()), Ok(id(4)));
        assert!(
            block_by_id(&doc, "nope")
                .unwrap_err()
                .contains("blocks: true")
        );
    }

    #[test]
    fn text_copied_from_read_with_markdown_escapes_finds_its_block() {
        let doc = page(&[
            (
                BlockKind::Bulleted,
                "Projects: Projects/<repo folder name>, e.g. Projects/Orbit.",
            ),
            (BlockKind::Paragraph, "2 * 3 [draft] my_var"),
            (BlockKind::Heading(HeadingLevel::Two), "Topics/<topic>"),
        ]);
        let id = |ix: usize| doc.get(ix).unwrap().id();
        // As read shows them: with backslashes before < > * _ [ ].
        assert_eq!(
            find_block(&doc, r"Projects/\<repo folder name\>", false),
            Ok(id(0))
        );
        assert_eq!(
            find_block(&doc, r"- Projects: Projects/\<repo folder name\>", false),
            Ok(id(0))
        );
        assert_eq!(
            find_block(&doc, r"2 \* 3 \[draft\] my\_var", false),
            Ok(id(1))
        );
        // And without them, as search shows them.
        assert_eq!(find_block(&doc, "2 * 3 [draft] my_var", false), Ok(id(1)));
        assert_eq!(find_heading(&doc, r"## Topics/\<topic\>"), Ok(id(2)));
        // A miss names every form it looked for.
        let err = find_block(&doc, r"Projects/\<other\>", false).unwrap_err();
        assert!(
            err.starts_with(
                r#"no block holds the text "Projects/\\<other\\>" (nor "Projects/<other>")"#
            ),
            "{err}"
        );
        assert_eq!(unescaped(r"C:\Users\me \* \\"), r"C:\Users\me * \");
    }

    #[test]
    fn kinds_and_languages_are_known_or_listed() {
        assert!(parse_lang("text").is_ok());
        assert_eq!(parse_lang("py"), Ok(CodeLang::Python));
        assert!(
            parse_lang("rustt")
                .unwrap_err()
                .starts_with("unknown language \"rustt\"; use one of: plain, rust")
        );
        assert_eq!(
            parse_block_kind("check", Some(true), None),
            Ok(BlockKind::Check { done: true })
        );
        assert_eq!(parse_block_kind("quote", None, None), Ok(BlockKind::Quote));
        assert!(parse_block_kind("header", None, None).is_err());
        let blocks = card_blocks(&[
            json!({ "question": "Q?", "answer": "A" }),
            json!({ "cloze": "Paris is in {{c1::France}}", "color": "teal" }),
        ])
        .unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].color, Some(flumen_model::TagColor::Teal));
        assert_eq!(blocks[0].color, None);
        let err =
            card_blocks(&[json!({ "question": "Q?" }), json!({ "cloze": "none" })]).unwrap_err();
        assert!(
            err.starts_with("2 of 2 cards can't be added, so none were: cards[0]:"),
            "{err}"
        );
    }
}
