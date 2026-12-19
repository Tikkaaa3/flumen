//! `search`: the visible notes that hold every word, each with the lines
//! that match. A note one of whose other names holds every word comes
//! first, as a title would, though the index never sees those names.
//!
//! The index knows nothing of what AI apps may see, so it is asked for the
//! words alone and every note it gives is checked against the scope before
//! anything about it leaves here. The lines come from each note's own text.

use std::collections::HashSet;

use flumen_model::{Block, BlockKind, Document, FolderId, Layout, SpaceId, TagName, Timestamp};
use flumen_store::{Hit, HitAt, SearchError, tag_term};
use serde_json::{Value, json};

use super::browse::trashed_entry;
use super::{
    Call, Host, Reply, SavedFilter, bool_arg, filter_matches, full, kind_from, kind_of,
    named_filter, require_read, require_trash, shown_tags, stamp, str_arg, tag_names, text,
};
use crate::mcp::canvas_json::{kind_key, labelled_shape, node_name, shape_name};
use crate::shell::AppLibrary;

/// How many notes the index is asked for before the scope narrows them.
const INDEX_HITS: usize = 2_000;
/// How many words of a query are looked for.
const WORDS: usize = 32;
/// How many lines a hit gives.
const LINES: usize = 3;
/// How long a matching line and a neighbour of a list item run.
const LINE_CHARS: usize = 200;
const NEIGHBOUR_CHARS: usize = 80;

/// What a search narrows to besides its words.
struct Narrow {
    folder: Option<FolderId>,
    kind: Option<Layout>,
    tags: Vec<TagName>,
    filter: Option<SavedFilter>,
}

impl Narrow {
    fn keeps(&self, lib: &AppLibrary, note: &flumen_model::Space) -> bool {
        let in_folder = match self.folder {
            None => true,
            Some(folder) => lib
                .space_folder(note.id())
                .is_some_and(|at| lib.folder_within(at, folder)),
        };
        let tagged = self.tags.iter().all(|name| {
            note.tags()
                .iter()
                .filter_map(|id| lib.tag(*id))
                .any(|tag| tag.key() == name.key())
        });
        in_folder
            && tagged
            && self.kind.is_none_or(|kind| note.layout() == kind)
            && self
                .filter
                .as_ref()
                .is_none_or(|filter| filter_matches(filter, note))
    }
}

pub(super) async fn search<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_read(&call.settings)?;
    let scope = &call.scope;
    let query = str_arg(args, "query").unwrap_or("").trim();
    let mut words = query_words(query);
    // Every word is looked for in every line of each hit.
    words.truncate(WORDS);
    if words.is_empty() {
        return Err("query: give at least one word to look for".into());
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 50) as usize;
    let detail = full(args);
    let narrow = Narrow {
        folder: match str_arg(args, "folder") {
            // The top level holds everything.
            Some(path) => host.lib(|lib| {
                lib.ai_resolve_folder(path, scope)
                    .map_err(|err| format!("folder: {err}"))
            })?,
            None => None,
        },
        kind: str_arg(args, "kind").and_then(kind_from),
        tags: tag_names(args, "tags")?,
        filter: named_filter(host, call, args)?,
    };
    if bool_arg(args, "in_trash") {
        require_trash(&call.settings)?;
        return search_trash(host, call, &words, &narrow, limit, detail).await;
    }

    // The words and the tags go to the index; a `#tag` typed in the query
    // is only a word here. Every note AI apps see carries the AI tag, so the
    // index is asked for those alone: how many private notes match never
    // shapes the answer.
    let mut narrowing: String = narrow.tags.iter().map(tag_term).collect();
    if let Some(ai) = flumen_model::parse_allowlist_tag(call.tag())
        && !narrow.tags.iter().any(|tag| tag.key() == ai.key())
    {
        narrowing.push_str(&tag_term(&ai));
    }
    let asked = format!("{narrowing}{}", words.join(" "));
    let hits = match host.store().search(&asked, INDEX_HITS).await {
        Ok(hits) => hits,
        Err(SearchError::UnknownTag { .. }) => vec![],
        Err(SearchError::Stopped) => return Err("Flumen's storage stopped; try again".into()),
        Err(SearchError::Failed { reason }) => return Err(format!("the search failed: {reason}")),
    };
    let full_list = hits.len() >= INDEX_HITS;

    // Each visible note once, best first, the project's before the rest.
    let (every_hit_seen, found) = host.lib(|lib| {
        let project = lib.ai_project(scope);
        // What the scope sees, worked out once for all the hits.
        let visible: HashSet<SpaceId> = lib
            .ai_visible_notes(scope)
            .into_iter()
            .map(|note| note.id())
            .collect();
        let mut seen = HashSet::new();
        let mut found: Vec<(SpaceId, Option<String>)> = vec![];
        let mut every_hit_seen = true;
        let mut aliases: Vec<_> = lib
            .ai_visible_notes(scope)
            .into_iter()
            .filter(|note| {
                note.names()
                    .iter()
                    .any(|name| words.iter().all(|w| alias_matches(name.as_str(), w)))
            })
            .collect();
        aliases.sort_by_key(|note| std::cmp::Reverse((note.last_used(), note.id())));
        for note in aliases {
            let space = note.id();
            if visible.contains(&space) && narrow.keeps(lib, note) && seen.insert(space) {
                found.push((space, None));
            }
        }
        for hit in hits {
            let Hit::Space { space, at, snippet } = hit else {
                continue;
            };
            let Some(note) = lib.space(space).filter(|_| visible.contains(&space)) else {
                every_hit_seen = false;
                continue;
            };
            if !narrow.keeps(lib, note) || !seen.insert(space) {
                continue;
            }
            let page = match at {
                HitAt::Page(page) => Some(format!("p. {}: {}", page + 1, snippet.text())),
                _ => None,
            };
            found.push((space, page));
        }
        if let Some(project) = project {
            let inside = |space: &SpaceId| {
                lib.space_folder(*space)
                    .is_some_and(|folder| lib.folder_within(folder, project))
            };
            found.sort_by_key(|(space, _)| !inside(space));
        }
        (every_hit_seen, found)
    });
    // A full list from the index says more may match, but only when every
    // note in it is one this caller sees: with notes held from it, notes it
    // can't see fill the list too, and how many there are mustn't shape the
    // answer.
    let cut_short = full_list && every_hit_seen;

    // The hits are counted after every filter, a hit only the words of a
    // link to a note this caller can't see found among them: a note that
    // links to such a note is looked at, loaded if need be, whether or not
    // it is shown, and the others are counted as the index found them.
    let mut out = Vec::with_capacity(limit.min(found.len()));
    let mut total = 0;
    for (space, page) in found {
        let risky = host.lib(|lib| lib.links_to_any(space, &|id| !lib.ai_visible(id, scope)));
        if out.len() >= limit && !risky {
            total += 1;
            continue;
        }
        // A note that can't load, or stopped being visible, has no lines.
        let loaded = super::load_visible(host, call, space).await.is_ok();
        let hit = host.lib(|lib| {
            let note = lib.space(space).filter(|_| lib.ai_visible(space, scope))?;
            // Paths name notes; the id comes only with `detail: "full"`.
            let mut hit = json!({
                "path": lib.ai_note_path(space, scope).unwrap_or_default(),
                "kind": kind_of(note.layout()),
            });
            if detail {
                hit["id"] = json!(space.to_string());
            }
            let (lines, blocks) = match (lib.document(space).filter(|_| loaded), &page) {
                (_, Some(page)) => (vec![page.clone()], vec![]),
                (Some(doc), None) => {
                    // Its lines name no note this agent can't see, and the
                    // words of a link to one find nothing.
                    let hidden = |id| lib.ai_hidden_title(id, scope);
                    let shown = doc.hiding_links(&hidden);
                    if let Some(shown) = &shown
                        && words.iter().any(|w| only_in_hidden(w, note, shown))
                    {
                        return None;
                    }
                    matching_lines(shown.as_ref().unwrap_or(doc), &words)
                }
                // Unread, a note linking to one this caller can't see may
                // match by that note's title alone: it isn't a hit.
                (None, None) if risky => return None,
                (None, None) => (vec![], vec![]),
            };
            hit["lines"] = json!(lines);
            if detail {
                hit["blocks"] = Value::Array(blocks);
                hit["tags"] = json!(shown_tags(lib, note, call.tag()));
                hit["changed"] = json!(stamp(note.updated_at()));
            }
            Some(hit)
        });
        if let Some(hit) = hit {
            total += 1;
            if out.len() < limit {
                out.push(hit);
            }
        }
    }
    Ok(text(json!({
        "hits": out,
        "total": total,
        "truncated": cut_short || total > out.len(),
    })))
}

/// Searches the visible notes in the Trash, which the index leaves out: a
/// note matches when its title and text hold every word.
async fn search_trash<H: Host>(
    host: &mut H,
    call: &Call,
    words: &[String],
    narrow: &Narrow,
    limit: usize,
    detail: bool,
) -> Reply {
    let now = host.now();
    let trashed: Vec<(SpaceId, String, Layout, Timestamp)> = host.lib(|lib| {
        lib.ai_trashed_notes(&call.scope)
            .into_iter()
            .filter(|(note, _)| narrow.keeps(lib, note))
            .map(|(note, at)| (note.id(), flumen_model::link_title(note), note.layout(), at))
            .collect()
    });
    let mut hits = vec![];
    for (id, title, layout, at) in trashed {
        let doc = match layout {
            Layout::Pdf => None,
            _ => host.store().load_document(id, layout).await.ok(),
        };
        // Its text as this agent may read it: the words of a link to a note
        // it can't see find nothing.
        let doc = doc.map(|doc| {
            host.lib(|lib| {
                let hidden = |id| lib.ai_hidden_title(id, &call.scope);
                doc.hiding_links(&hidden).unwrap_or(doc)
            })
        });
        let every = words.iter().all(|word| {
            holds_word(&title, word)
                || doc
                    .as_ref()
                    .is_some_and(|doc| doc.iter().any(|(block, _)| holds_word(block.text(), word)))
        });
        if !every {
            continue;
        }
        let (lines, blocks) = doc
            .as_ref()
            .map(|doc| matching_lines(doc, words))
            .unwrap_or_default();
        let entry = host.lib(|lib| {
            // Still in the Trash and still visible, now that it has loaded.
            lib.ai_visible_trashed(id, &call.scope)?;
            let mut entry = trashed_entry(lib, call, lib.space(id)?, at, now, detail);
            entry["lines"] = json!(lines);
            if detail {
                entry["blocks"] = Value::Array(blocks);
            }
            Some(entry)
        });
        hits.extend(entry);
    }
    let total = hits.len();
    hits.truncate(limit);
    Ok(text(json!({
        "in_trash": true,
        "hits": hits,
        "total": total,
        "truncated": total > limit,
    })))
}

/// After hiding private links, require positive evidence of a match in
/// visible text. The index may have matched a different spelling.
fn only_in_hidden(word: &str, note: &flumen_model::Space, shown: &Document) -> bool {
    let in_text = |doc: &Document| doc.iter().any(|(block, _)| holds_word(block.text(), word));
    !in_text(shown)
        && !holds_word(&flumen_model::link_title(note), word)
        && !note
            .names()
            .iter()
            .any(|name| alias_matches(name.as_str(), word))
}

/// The words of a query, lowercased, as the index splits them.
fn query_words(raw: &str) -> Vec<String> {
    use unicode_normalization::UnicodeNormalization;
    flumen_store::query_words(raw)
        .nfc()
        .collect::<String>()
        .split(|c| !flumen_store::in_word(c))
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(str::to_lowercase)
        .collect()
}

// Fold Latin diacritics as the search index does. Preserve marks in other
// scripts, where removing one can change the word.
fn folded(text: &str) -> String {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    let mut latin = false;
    text.to_lowercase()
        .nfd()
        .filter(|&c| {
            if is_combining_mark(c) {
                return !latin;
            }
            latin = c.is_ascii_alphabetic();
            true
        })
        .nfc()
        .collect()
}
fn alias_matches(text: &str, word: &str) -> bool {
    folded(text).contains(&folded(word))
}
fn holds_word(text: &str, word: &str) -> bool {
    let needle = folded(word);
    let infix = needle.chars().any(flumen_store::unspaced_script);
    folded(text)
        .split(|c| !flumen_store::in_word(c))
        .any(|token| {
            if infix {
                token.contains(&needle)
            } else {
                token.starts_with(&needle)
            }
        })
}

/// Up to `LINES` of a note's blocks that hold a query word, in reading
/// order: first one for each word, so a two-word search shows where each
/// is, then the blocks that hold the most. Each comes as its line, and as
/// what `detail: "full"` adds about its block.
fn matching_lines(doc: &Document, words: &[String]) -> (Vec<String>, Vec<Value>) {
    let blocks: Vec<&Block> = doc.iter().map(|(block, _)| block).collect();
    let mut found: Vec<(usize, usize)> = blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| !block.kind().is_image())
        .map(|(ix, block)| {
            (
                ix,
                words.iter().filter(|w| holds_word(block.text(), w)).count(),
            )
        })
        .filter(|(_, count)| *count > 0)
        .collect();
    found.sort_by_key(|(ix, count)| (std::cmp::Reverse(*count), *ix));
    let mut picked: Vec<usize> = vec![];
    let mut uncovered: Vec<&String> = words.iter().collect();
    for (ix, _) in &found {
        if picked.len() >= LINES || uncovered.is_empty() {
            break;
        }
        if uncovered.iter().any(|w| holds_word(blocks[*ix].text(), w)) {
            uncovered.retain(|w| !holds_word(blocks[*ix].text(), w));
            picked.push(*ix);
        }
    }
    for (ix, _) in &found {
        if picked.len() >= LINES {
            break;
        }
        if !picked.contains(ix) {
            picked.push(*ix);
        }
    }
    picked.sort_unstable();
    let lines = picked.iter().map(|ix| line_at(&blocks, *ix)).collect();
    let about = picked
        .iter()
        .map(|ix| block_about(doc, blocks[*ix]))
        .collect();
    (lines, about)
}

/// A block as a search line: its text behind the mark its kind has in
/// Markdown, so a checklist item shows whether it is done. A list item
/// comes with the lines around it, since "3 days" alone says little: the
/// item before it, or what introduces the list, and the item after it.
fn line_at(blocks: &[&Block], ix: usize) -> String {
    let block = blocks[ix];
    let line = marked(block, LINE_CHARS);
    if !is_list(block.kind()) {
        return line;
    }
    let beside = |at: Option<usize>| {
        at.and_then(|at| blocks.get(at).copied())
            .filter(|other| other.textbox() == block.textbox() && !other.text().trim().is_empty())
    };
    let before = beside(ix.checked_sub(1)).filter(|other| !other.kind().is_image());
    let after = beside(Some(ix + 1)).filter(|other| is_list(other.kind()));
    let mut out = String::new();
    if let Some(before) = before {
        out.push_str(&marked(before, NEIGHBOUR_CHARS));
        out.push('\n');
    }
    out.push_str(&line);
    if let Some(after) = after {
        out.push('\n');
        out.push_str(&marked(after, NEIGHBOUR_CHARS));
    }
    out
}

fn is_list(kind: BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Check { .. }
    )
}

/// `block`'s text on one line, at most `max` characters, behind its
/// kind's Markdown mark.
fn marked(block: &Block, max: usize) -> String {
    // A table's cells read apart by bars, as its Markdown parts them.
    let flat = match block.kind().is_table() {
        true => block.text().replace('\t', " | ").replace('\n', " / "),
        false => block.text().replace('\n', " / "),
    };
    let mut cut: String = flat.chars().take(max).collect();
    if flat.chars().count() > max {
        cut.push('…');
    }
    let indent = "  ".repeat(usize::from(block.depth()));
    match block.kind() {
        BlockKind::Heading(level) => {
            let marks = match level {
                flumen_model::HeadingLevel::One => "#",
                flumen_model::HeadingLevel::Two => "##",
                flumen_model::HeadingLevel::Three => "###",
            };
            format!("{marks} {cut}")
        }
        BlockKind::Bulleted => format!("{indent}- {cut}"),
        BlockKind::Numbered => format!("{indent}1. {cut}"),
        BlockKind::Check { done: true } => format!("{indent}- [x] {cut}"),
        BlockKind::Check { done: false } => format!("{indent}- [ ] {cut}"),
        BlockKind::Quote => format!("> {cut}"),
        BlockKind::Callout(callout) => format!("> [!{}] {cut}", callout.type_name()),
        BlockKind::Card => format!("?? {cut}"),
        BlockKind::Table(_) => format!("| {cut}"),
        _ => cut,
    }
}

/// What `detail: "full"` says of a hit's block: its id and kind, a
/// checklist item's `done`, and on a note space the box its text is in, or
/// the shape it labels, which `edit_canvas` takes.
fn block_about(doc: &Document, block: &Block) -> Value {
    let mut about = json!({
        "id": block.id().to_string(),
        "kind": kind_key(block.kind()),
    });
    if let BlockKind::Check { done } = block.kind() {
        about["done"] = json!(done);
    }
    if let Some(node) = block.textbox() {
        match labelled_shape(doc, node) {
            Some(shape) => {
                about["shape"] = json!(shape.to_string());
                about["shape_name"] = json!(shape_name(doc, shape));
            }
            None => {
                about["node"] = json!(node.to_string());
                about["node_name"] = json!(node_name(doc, node));
            }
        }
    }
    about
}

#[cfg(test)]
mod tests {
    use flumen_model::{BlockId, Marks, OrderKey};

    use super::*;

    fn page(lines: &[(BlockKind, u8, &str)]) -> Document {
        let space = SpaceId::from_bytes(&[3; 16]).unwrap();
        let blocks: Vec<Block> = lines
            .iter()
            .enumerate()
            .map(|(n, (kind, depth, text))| {
                Block::from_stored(
                    BlockId::from_bytes(&[&[0x30; 15][..], &[n as u8]].concat()).unwrap(),
                    space,
                    None,
                    OrderKey::from_bytes(vec![n as u8 + 1]).unwrap(),
                    *kind,
                    (*text).to_owned(),
                    Marks::plain(text.len() as u32),
                    None,
                )
                .unwrap()
                .with_depth(*depth)
            })
            .collect();
        Document::pages(space, blocks, vec![]).unwrap()
    }

    #[test]
    fn multilingual_matches() {
        for (text, word) in [
            ("今日は東京へ行く", "東京"),
            ("ภาษาไทยของฉัน", "ไทย"),
            ("한국어입니다", "국어"),
            ("İstanbul", "istanbul"),
            ("cafe\u{301}", "café"),
            ("नमस्ते", "नमस्ते"),
        ] {
            assert!(super::holds_word(text, word), "{text}");
        }
        assert!(!super::holds_word("educate", "cat"));
    }
    #[test]
    fn a_list_hit_comes_with_the_lines_around_it() {
        let h2 = BlockKind::Heading(flumen_model::HeadingLevel::Two);
        let doc = page(&[
            (h2, 0, "Release steps"),
            (BlockKind::Check { done: true }, 0, "Run the smoke test"),
            (BlockKind::Check { done: false }, 1, "Write the changelog"),
            (BlockKind::Check { done: false }, 0, "Tag the build"),
            (BlockKind::Paragraph, 0, "The changelog lives in the repo."),
        ]);
        let words = vec!["smoke".to_owned(), "changelog".to_owned()];
        let (lines, about) = matching_lines(&doc, &words);
        // One line for each word first, in reading order.
        assert_eq!(
            lines,
            [
                "## Release steps\n- [x] Run the smoke test\n  - [ ] Write the changelog",
                "- [x] Run the smoke test\n  - [ ] Write the changelog\n- [ ] Tag the build",
                "The changelog lives in the repo.",
            ]
        );
        assert_eq!(about[0]["kind"], "check");
        assert_eq!(about[0]["done"], true);
        assert_eq!(about[2]["kind"], "paragraph");
        // A word starts a word, as the index matches.
        assert!(holds_word("Changelogs", "changelog"));
        assert!(!holds_word("unchanged", "changelog"));
        assert_eq!(query_words("PDF  export!"), ["pdf", "export"]);
    }
}
