#[path = "../tests/support/block_on.rs"]
pub(crate) mod block_on;

use std::path::Path;
use std::time::Duration;

use flumen_model::{
    BlockId, BlockKind, DeleteBy, Edit, InsertBy, Layout, Library, MarkSet, Point, Selection,
    SpaceId, TagName, TaskId, Timestamp,
};
use rusqlite::Connection;

use crate::search::{Parsed, Query, Words};
use crate::{Hit, HitAt, SearchError, Writer, query_words, tag_term, typing_tag};
use block_on::block_on;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open(path: &Path) -> (Writer, Library<Writer>) {
    let (writer, snapshot) = crate::start(path.to_owned()).wait().unwrap();
    let library = Library::open(snapshot, writer.clone(), t(1000));
    (writer, library)
}

fn search(writer: &Writer, query: &str) -> Vec<Hit> {
    block_on(writer.search(query, 20)).unwrap()
}

/// What a person sees of each result: the Space or task, and where in the
/// Space it matched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seen {
    Title(SpaceId),
    Block(SpaceId, BlockId),
    Page(SpaceId, u32),
    Task(TaskId),
}

fn seen(writer: &Writer, query: &str) -> Vec<Seen> {
    search(writer, query)
        .into_iter()
        .map(|hit| match hit {
            Hit::Space {
                space,
                at: HitAt::Title,
                ..
            } => Seen::Title(space),
            Hit::Space {
                space,
                at: HitAt::Block(block),
                ..
            } => Seen::Block(space, block),
            Hit::Space {
                space,
                at: HitAt::Page(page),
                ..
            } => Seen::Page(space, page),
            Hit::Task { task, .. } => Seen::Task(task),
        })
        .collect()
}

/// Each snippet's runs, with matched runs in brackets.
fn snippets(writer: &Writer, query: &str) -> Vec<String> {
    search(writer, query)
        .into_iter()
        .map(|hit| {
            let (Hit::Space { snippet, .. } | Hit::Task { snippet, .. }) = hit;
            snippet
                .runs()
                .iter()
                .map(|run| {
                    if run.matched() {
                        format!("[{}]", run.text())
                    } else {
                        run.text().to_owned()
                    }
                })
                .collect()
        })
        .collect()
}

/// Appends a block of `kind` holding `text` to a Pages Space, the way Enter
/// and a paste would, and returns its id.
fn append(library: &mut Library<Writer>, space: SpaceId, kind: BlockKind, text: &str) -> BlockId {
    let document = library.document(space).unwrap();
    let end = document.end().unwrap();
    let empty = document.iter().len() == 1 && document.block(end.block).unwrap().text().is_empty();
    let mut at = end;
    let apply = |library: &mut Library<Writer>, at: Point, edit: &dyn Fn(_) -> Edit| {
        let range = library.document(space).unwrap().range(at, at).unwrap();
        library
            .edit(space, Selection::caret(at).into(), edit(range), t(1100))
            .unwrap();
        library.document(space).unwrap().end().unwrap()
    };
    if !empty {
        let multiline = document.block(end.block).unwrap().kind().is_multiline();
        // The first Enter in a code block or a card only adds a line.
        for _ in 0..if multiline { 2 } else { 1 } {
            at = apply(library, at, &|range| Edit::Break { range });
        }
    }
    if library
        .document(space)
        .unwrap()
        .block(at.block)
        .unwrap()
        .kind()
        != kind
    {
        at = apply(library, at, &|range| Edit::SetKind { range, kind });
    }
    apply(library, at, &|range| Edit::Insert {
        range,
        text: text.into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Paste,
    })
    .block
}

/// Replaces the whole text of `block`.
fn retype(library: &mut Library<Writer>, space: SpaceId, block: BlockId, text: &str) {
    let len = library
        .document(space)
        .unwrap()
        .block(block)
        .unwrap()
        .text()
        .len() as u32;
    let (from, to) = (Point { block, offset: 0 }, Point { block, offset: len });
    let range = library.document(space).unwrap().range(from, to).unwrap();
    library
        .edit(
            space,
            Selection {
                anchor: from,
                head: to,
            }
            .into(),
            Edit::Insert {
                range,
                text: text.into(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            t(1200),
        )
        .unwrap();
}

/// Removes `block` by deleting from the end of `before` to the end of it.
fn remove(library: &mut Library<Writer>, space: SpaceId, before: BlockId, block: BlockId) {
    let document = library.document(space).unwrap();
    let from = Point {
        block: before,
        offset: document.block(before).unwrap().text().len() as u32,
    };
    let to = Point {
        block,
        offset: document.block(block).unwrap().text().len() as u32,
    };
    let range = document.range(from, to).unwrap();
    library
        .edit(
            space,
            Selection {
                anchor: from,
                head: to,
            }
            .into(),
            Edit::Delete {
                range,
                by: DeleteBy::Selection,
            },
            t(1300),
        )
        .unwrap();
    assert!(library.document(space).unwrap().block(block).is_none());
}

fn titled(library: &mut Library<Writer>, title: &str) -> SpaceId {
    let space = library.create_space(Layout::Pages, t(1000));
    library.rename_space(space, title, t(1000));
    space
}

#[test]
fn words_match_as_prefixes_without_regard_to_case_or_diacritics() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Weekend");
    let café = append(
        &mut library,
        space,
        BlockKind::Paragraph,
        "Meet at the Café Ålesund",
    );
    let groceries = append(
        &mut library,
        space,
        BlockKind::Check { done: false },
        "buy GROCERIES today",
    );

    assert_eq!(seen(&writer, "cafe"), vec![Seen::Block(space, café)]);
    assert_eq!(seen(&writer, "CAFÉ ales"), vec![Seen::Block(space, café)]);
    assert_eq!(seen(&writer, "gro"), vec![Seen::Block(space, groceries)]);
    assert_eq!(seen(&writer, "g"), vec![Seen::Block(space, groceries)]);
    assert_eq!(
        seen(&writer, "groceries"),
        vec![Seen::Block(space, groceries)]
    );
    assert_eq!(
        seen(&writer, "rocer"),
        vec![],
        "a word matches only from its start"
    );
    assert_eq!(
        seen(&writer, "gro zurich"),
        vec![],
        "every word must match somewhere in the Space"
    );
    assert_eq!(seen(&writer, "wEEK"), vec![Seen::Title(space)]);
}

#[test]
fn every_block_kind_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Kinds");
    let kinds = [
        (BlockKind::Paragraph, "alpha paragraph"),
        (
            BlockKind::Heading(flumen_model::HeadingLevel::One),
            "bravo heading",
        ),
        (BlockKind::Bulleted, "charlie bullet"),
        (BlockKind::Numbered, "delta number"),
        (BlockKind::Check { done: true }, "echo checklist"),
        (
            BlockKind::Code(flumen_model::CodeLang::Rust),
            "let foxtrot = 1;\nfoxtrot += golf;",
        ),
        (BlockKind::Card, "hotel question\nindia answer"),
    ];
    for (kind, text) in kinds {
        let block = append(&mut library, space, kind, text);
        // A word past the line break proves the later lines are indexed.
        let word = match kind {
            BlockKind::Code(_) => "golf",
            BlockKind::Card => "india",
            _ => text.split(' ').next().unwrap(),
        };
        assert_eq!(
            seen(&writer, word),
            vec![Seen::Block(space, block)],
            "{kind:?}"
        );
    }
    assert_eq!(
        snippets(&writer, "golf"),
        vec!["let foxtrot = 1; foxtrot += [golf];"],
        "a code block's line breaks become spaces, so its snippet is one line"
    );
}

#[test]
fn query_syntax_is_taken_as_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Syntax");
    let or = append(&mut library, space, BlockKind::Paragraph, "salt OR pepper");
    let other = titled(&mut library, "Other");
    let and = append(
        &mut library,
        other,
        BlockKind::Paragraph,
        "salt and pepper, no near draft",
    );

    assert_eq!(
        seen(&writer, "salt OR pepper"),
        vec![Seen::Block(space, or)],
        "OR is a word to find, not a choice"
    );
    assert_eq!(
        seen(&writer, "-draft"),
        vec![Seen::Block(other, and)],
        "- doesn't negate"
    );
    assert_eq!(seen(&writer, "pepper -salt").len(), 2);
    assert_eq!(
        seen(&writer, "NEAR(salt draft)"),
        vec![Seen::Block(other, and)],
        "NEAR is a word, as are its arguments"
    );
    assert_eq!(
        seen(&writer, "\"salt pepper\""),
        seen(&writer, "salt pepper")
    );
    assert_eq!(seen(&writer, "sal*"), seen(&writer, "sal"));
    assert_eq!(
        seen(&writer, "salt:pepper").len(),
        2,
        "a colon isn't a column filter"
    );
    assert_eq!(seen(&writer, "^salt").len(), 2);
    for nothing in ["", "   ", "\"", "*", "-", "\"\"", "(", ")", "^", ":", "—…"] {
        assert_eq!(
            block_on(writer.search(nothing, 20)),
            Ok(vec![]),
            "{nothing:?} finds nothing and fails nothing"
        );
    }
    assert_eq!(block_on(writer.search("salt", 0)), Ok(vec![]));
}

#[test]
fn text_without_a_word_never_reaches_the_index() {
    for text in [
        "",
        " \t\n",
        "\"",
        "*",
        "-",
        "\"*\"",
        "()",
        "—…?!",
        "_",
        "\u{345}",
        "\u{24B6}",
        "\u{93E}\u{301}",
    ] {
        assert_eq!(Words::parse(text), None, "{text:?}");
    }
    assert_eq!(
        Words::parse("say \"hi\" NEAR(x) Say \u{345}")
            .as_ref()
            .map(Words::every)
            .as_deref(),
        Some(r#""say"* AND "hi"* AND "near"* AND "x"*"#)
    );
}

#[test]
fn a_word_the_tokenizer_reads_as_no_word_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Marks");
    let block = append(&mut library, space, BlockKind::Paragraph, "plain words");
    // U+0345 is alphabetic to Rust but a combining mark to the tokenizer,
    // and U+24B6 is a symbol to it. Quoted alone, each is an empty phrase.
    assert_eq!(seen(&writer, "\u{345}"), vec![]);
    for query in ["plain \u{345}", "\u{24B6} plain", "pla\u{301}in"] {
        assert_eq!(
            seen(&writer, query),
            vec![Seen::Block(space, block)],
            "{query:?}"
        );
    }
}

#[test]
fn a_space_matches_when_its_blocks_hold_the_words_between_them() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Trip");
    let tickets = append(&mut library, space, BlockKind::Paragraph, "train tickets");
    append(&mut library, space, BlockKind::Bulleted, "hotel in Lisbon");
    let other = titled(&mut library, "Other");
    append(&mut library, other, BlockKind::Paragraph, "train timetable");

    assert_eq!(
        seen(&writer, "tickets lisbon"),
        vec![Seen::Block(space, tickets)]
    );
    assert_eq!(
        snippets(&writer, "tickets lisbon"),
        vec!["train [tickets]"],
        "the snippet marks the words its block holds"
    );
    assert_eq!(seen(&writer, "train lisbon").len(), 1, "not Other");
    assert_eq!(
        seen(&writer, "tickets lisbon passport"),
        vec![],
        "a word in no block and not in the title leaves the Space out"
    );
}

#[test]
fn a_space_matches_when_its_title_and_a_block_hold_the_words_between_them() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let taxes = titled(&mut library, "Taxes");
    let receipts = append(&mut library, taxes, BlockKind::Paragraph, "receipts 2025");
    let inbox = append(
        &mut library,
        flumen_model::SpaceId::INBOX,
        BlockKind::Paragraph,
        "file the receipts",
    );

    assert_eq!(
        seen(&writer, "tax receipts 2025"),
        vec![Seen::Block(taxes, receipts)],
        "at the block, which holds two of the three words"
    );
    let hits = seen(&writer, "receipts");
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert!(
        hits.contains(&Seen::Block(taxes, receipts))
            && hits.contains(&Seen::Block(flumen_model::SpaceId::INBOX, inbox)),
        "the Inbox's captures are searched too: {hits:?}"
    );
    let hits = seen(&writer, "tax receipts");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(
        matches!(hits[0], Seen::Title(space) | Seen::Block(space, _) if space == taxes),
        "{hits:?}"
    );
    assert_eq!(seen(&writer, "tax 2026"), vec![]);
    library.trash_space(taxes, t(1400));
    assert_eq!(seen(&writer, "tax receipts"), vec![]);
}

#[test]
fn a_space_is_at_the_title_or_block_that_holds_the_most_words() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Garden plans");
    append(&mut library, space, BlockKind::Paragraph, "tomatoes");
    let both = append(
        &mut library,
        space,
        BlockKind::Paragraph,
        "tomatoes and basil by the shed",
    );
    append(&mut library, space, BlockKind::Paragraph, "basil");

    assert_eq!(
        seen(&writer, "tomatoes basil"),
        vec![Seen::Block(space, both)],
        "the block with both words, though each other block scores higher on its one"
    );
    assert_eq!(
        snippets(&writer, "tomatoes basil"),
        vec!["[tomatoes] and [basil] by the shed"]
    );
    assert_eq!(
        seen(&writer, "garden plans basil"),
        vec![Seen::Title(space)],
        "the title holds two of the three words"
    );
    assert_eq!(
        snippets(&writer, "garden plans basil"),
        vec!["[Garden] [plans]"]
    );
    assert_eq!(
        seen(&writer, "garden plans"),
        vec![Seen::Title(space)],
        "a title that holds every word ranks with titles"
    );
}

#[test]
fn spread_words_rank_below_words_in_one_block() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let spread = titled(&mut library, "Spread");
    append(&mut library, spread, BlockKind::Paragraph, "invoice");
    append(&mut library, spread, BlockKind::Paragraph, "march");
    let together = titled(&mut library, "Together");
    let block = append(
        &mut library,
        together,
        BlockKind::Paragraph,
        "the invoice for march, sent late after a long wait for the numbers",
    );
    let task = library.add_task("March invoice", None, t(1000)).unwrap();

    let hits = seen(&writer, "invoice march");
    assert_eq!(hits.len(), 3, "{hits:?}");
    assert_eq!(hits[0], Seen::Task(task), "a whole title first");
    assert_eq!(hits[1], Seen::Block(together, block));
    assert!(
        matches!(hits[2], Seen::Block(space, _) if space == spread),
        "{hits:?}"
    );
    let top = |limit| -> Vec<Seen> {
        block_on(writer.search("invoice march", limit))
            .unwrap()
            .into_iter()
            .map(|hit| match hit {
                Hit::Space {
                    space,
                    at: HitAt::Block(block),
                    ..
                } => Seen::Block(space, block),
                Hit::Space { space, .. } => Seen::Title(space),
                Hit::Task { task, .. } => Seen::Task(task),
            })
            .collect()
    };
    assert_eq!(top(1), hits[..1]);
    assert_eq!(top(2), hits[..2]);
}

#[test]
fn a_space_with_no_block_is_found_by_its_title() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let board = library.create_space(Layout::Canvas, t(1000));
    library.rename_space(board, "Mood board", t(1000));
    assert_eq!(seen(&writer, "mood bo"), vec![Seen::Title(board)]);
    assert_eq!(seen(&writer, "mood colours"), vec![]);
}

#[test]
fn titles_rank_above_text_and_a_space_appears_once_at_its_best_block() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let in_text = titled(&mut library, "Notes");
    append(
        &mut library,
        in_text,
        BlockKind::Paragraph,
        "a long paragraph that mentions the garden once among many other words",
    );
    let best = append(&mut library, in_text, BlockKind::Paragraph, "garden garden");
    let in_title = titled(&mut library, "Garden plans");
    append(
        &mut library,
        in_title,
        BlockKind::Paragraph,
        "the garden needs water",
    );
    let task = library.add_task("Water the garden", None, t(1000)).unwrap();

    let hits = seen(&writer, "garden");
    assert_eq!(hits.len(), 3, "{hits:?}");
    assert!(
        hits[..2].contains(&Seen::Title(in_title)) && hits[..2].contains(&Seen::Task(task)),
        "title matches first: {hits:?}"
    );
    assert_eq!(hits[2], Seen::Block(in_text, best));
    assert_eq!(
        snippets(&writer, "gard")[2],
        "[garden] [garden]",
        "matched words are marked"
    );
}

#[test]
fn more_gives_the_first_spaces_their_next_best_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let first = titled(&mut library, "First");
    let blocks: Vec<BlockId> = (0..5)
        .map(|n| {
            append(
                &mut library,
                first,
                BlockKind::Paragraph,
                &format!("launch step {n}"),
            )
        })
        .collect();
    let second = titled(&mut library, "Second");
    let other = append(&mut library, second, BlockKind::Paragraph, "launch day");

    let more = crate::More {
        spaces: 2,
        per_space: 3,
    };
    let hits = block_on(writer.search_more("launch", 10, more)).unwrap();
    let at: Vec<(SpaceId, BlockId)> = hits
        .iter()
        .filter_map(|hit| match hit {
            Hit::Space {
                space,
                at: HitAt::Block(block),
                ..
            } => Some((*space, *block)),
            _ => None,
        })
        .collect();
    let in_first: Vec<BlockId> = at
        .iter()
        .filter(|(s, _)| *s == first)
        .map(|(_, b)| *b)
        .collect();
    let in_second: Vec<BlockId> = at
        .iter()
        .filter(|(s, _)| *s == second)
        .map(|(_, b)| *b)
        .collect();
    assert_eq!(in_second, [other], "{hits:?}");
    assert_eq!(in_first.len(), 3, "{hits:?}");
    let unique: std::collections::HashSet<_> = in_first.iter().collect();
    assert_eq!(unique.len(), 3, "no block twice: {hits:?}");
    assert!(in_first.iter().all(|b| blocks.contains(b)));
    // A Space's extra hits follow it.
    let firsts: Vec<SpaceId> = at.iter().map(|(s, _)| *s).collect();
    let runs = firsts.windows(2).filter(|w| w[0] != w[1]).count();
    assert_eq!(runs, 1, "{firsts:?}");

    // Only the first `spaces` Spaces are deepened.
    let top = crate::More {
        spaces: 1,
        per_space: 3,
    };
    let hits = block_on(writer.search_more("launch", 10, top)).unwrap();
    let Hit::Space { space: best, .. } = hits[0] else {
        panic!("{hits:?}");
    };
    let expected = if best == first { 3 + 1 } else { 1 + 1 };
    assert_eq!(hits.len(), expected, "{hits:?}");
    // Without More, each Space once.
    assert_eq!(search(&writer, "launch").len(), 2);
}

#[test]
fn more_hits_include_blocks_that_hold_one_of_the_words() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Release");
    let log = append(
        &mut library,
        space,
        BlockKind::Paragraph,
        "update the changelog",
    );
    let smoke = append(
        &mut library,
        space,
        BlockKind::Paragraph,
        "run the smoke tests",
    );
    let more = crate::More {
        spaces: 1,
        per_space: 5,
    };
    let hits = block_on(writer.search_more("smoke changelog", 10, more)).unwrap();
    let blocks: Vec<BlockId> = hits
        .iter()
        .filter_map(|hit| match hit {
            Hit::Space {
                at: HitAt::Block(block),
                ..
            } => Some(*block),
            _ => None,
        })
        .collect();
    assert!(blocks.contains(&log) && blocks.contains(&smoke), "{hits:?}");
    // A Space must still hold every word to be found at all.
    let none = block_on(writer.search_more("smoke rocket", 10, more)).unwrap();
    assert!(none.is_empty(), "{none:?}");
}

#[test]
fn a_snippet_is_a_short_excerpt_around_the_match() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Long");
    let words: Vec<String> = (0..200).map(|n| format!("w{n}")).collect();
    let mut text = words.join(" ");
    text.push_str(" needle");
    text.push_str(&format!(" {}", words.join(" ")));
    append(&mut library, space, BlockKind::Paragraph, &text);

    let hits = search(&writer, "needle");
    let [Hit::Space { snippet, .. }] = hits.as_slice() else {
        panic!("{hits:?}");
    };
    let shown = snippet.text();
    assert!(shown.chars().count() < 80, "{shown}");
    assert!(shown.starts_with('…') && shown.ends_with('…'), "{shown}");
    let matched: Vec<&str> = snippet
        .runs()
        .iter()
        .filter(|run| run.matched())
        .map(|run| run.text())
        .collect();
    assert_eq!(matched, vec!["needle"]);
}

#[test]
fn text_holding_the_marker_characters_keeps_them_and_its_marks() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Odd");
    append(
        &mut library,
        space,
        BlockKind::Paragraph,
        "odd \u{E001}text\u{E000} here",
    );
    assert_eq!(
        snippets(&writer, "here"),
        ["odd \u{E001}text\u{E000} [here]"]
    );
    let hits = block_on(writer.search_text("here", 10, Default::default())).unwrap();
    let [hit] = hits.as_slice() else {
        panic!("{hits:?}");
    };
    assert_eq!(hit.snippet.text(), "odd \u{E001}text\u{E000} here");
    assert!(hit.snippet.runs().iter().any(|run| run.matched()));

    // Text that holds every pair of marks shows unmarked, as it is but for
    // the first pair.
    let every = "\u{E000}\u{E001}\u{FDD0}\u{FDD1}\u{FDD2}\u{FDD3}\u{FDD4}\u{FDD5}\u{FDD6}\u{FDD7}";
    append(
        &mut library,
        space,
        BlockKind::Paragraph,
        &format!("strange {every} there"),
    );
    let strange = snippets(&writer, "strange");
    assert_eq!(strange.len(), 1);
    assert!(!strange[0].contains('['), "{strange:?}");
}

#[test]
fn trashed_spaces_and_deleted_tasks_are_left_out_until_restored() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Trip");
    let block = append(&mut library, space, BlockKind::Paragraph, "passport");
    let task = library.add_task("Renew passport", None, t(1000)).unwrap();
    let both = vec![Seen::Task(task), Seen::Block(space, block)];
    assert_eq!(seen(&writer, "pass"), both);

    library.trash_space(space, t(1400));
    library.delete_task(task, t(1400));
    assert_eq!(seen(&writer, "pass"), vec![]);
    assert_eq!(seen(&writer, "trip"), vec![]);

    library.restore_space(space, t(1500));
    library.restore_task(task, t(1500)).unwrap();
    assert_eq!(seen(&writer, "pass"), both);
    assert_eq!(seen(&writer, "trip"), vec![Seen::Title(space)]);
}

#[test]
fn the_index_follows_edits_removals_renames_and_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let space = titled(&mut library, "Kitchen");
    let first = append(&mut library, space, BlockKind::Paragraph, "flour");
    let second = append(&mut library, space, BlockKind::Bulleted, "sugar");
    let task = library.add_task("Bake bread", None, t(1000)).unwrap();
    assert_eq!(seen(&writer, "sugar"), vec![Seen::Block(space, second)]);

    retype(&mut library, space, second, "honey");
    assert_eq!(seen(&writer, "sugar"), vec![], "the old text is gone");
    assert_eq!(seen(&writer, "honey"), vec![Seen::Block(space, second)]);

    remove(&mut library, space, first, second);
    assert_eq!(seen(&writer, "honey"), vec![], "a removed block is gone");
    assert_eq!(seen(&writer, "flour"), vec![Seen::Block(space, first)]);

    library.rename_space(space, "Pantry", t(1600));
    library.rename_task(task, "Bake rolls", t(1600)).unwrap();
    assert_eq!(seen(&writer, "kitchen"), vec![]);
    assert_eq!(seen(&writer, "bread"), vec![]);
    assert_eq!(seen(&writer, "pantry"), vec![Seen::Title(space)]);
    assert_eq!(seen(&writer, "rolls"), vec![Seen::Task(task)]);
    drop((library, writer));

    let (writer, _library) = open(&path);
    assert_eq!(seen(&writer, "flour"), vec![Seen::Block(space, first)]);
    assert_eq!(seen(&writer, "pantry"), vec![Seen::Title(space)]);
    assert_eq!(seen(&writer, "rolls"), vec![Seen::Task(task)]);
    assert_eq!(seen(&writer, "honey kitchen bread"), vec![]);
    drop((_library, writer));
    assert_eq!(index_check(&path), Ok(()));
}

#[test]
fn a_search_sees_text_sent_in_the_same_autosave_window() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    writer.set_window(Duration::from_secs(60));
    let space = titled(&mut library, "Fresh");
    let block = append(&mut library, space, BlockKind::Paragraph, "just typed");
    assert_ne!(writer.batches_committed(), writer.batches_sent());

    assert_eq!(seen(&writer, "typed"), vec![Seen::Block(space, block)]);
    assert_eq!(writer.batches_committed(), writer.batches_sent());
}

#[test]
fn a_search_nobody_waits_for_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    writer.set_window(Duration::from_secs(60));
    let space = titled(&mut library, "Typed");
    let release = writer.hold();
    drop(writer.search("typ", 20));
    let wanted = writer.search("typed", 20);
    drop(release);

    let hits = block_on(wanted).unwrap();
    assert!(
        matches!(hits.as_slice(), [Hit::Space { space: found, .. }] if *found == space),
        "{hits:?}"
    );
    library.rename_space(space, "Typed again", t(1700));
    let release = writer.hold();
    drop(writer.search("again", 20));
    drop(release);
    block_on(writer.load_document(space, Layout::Pages)).unwrap();
    assert_ne!(
        writer.batches_committed(),
        writer.batches_sent(),
        "the dropped search didn't commit the rename ahead of its window"
    );
}

#[test]
fn a_search_while_saves_fail_sees_the_file_as_last_committed() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Saved");
    assert_eq!(seen(&writer, "saved"), vec![Seen::Title(space)]);
    writer.fail_next_commits(1);
    library.rename_space(space, "Unsaved", t(1700));
    writer.flush(Duration::from_secs(5)).unwrap_err();

    assert_eq!(seen(&writer, "saved"), vec![Seen::Title(space)]);
    assert_eq!(seen(&writer, "unsaved"), vec![]);
}

#[test]
fn a_search_sent_before_the_last_writer_drops_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let space = titled(&mut library, "Last words");
    drop(library);
    let pending = writer.search("last", 5);
    drop(writer);
    let hits = block_on(pending).unwrap();
    assert!(
        matches!(hits.as_slice(), [Hit::Space { space: found, at: HitAt::Title, .. }] if *found == space),
        "{hits:?}"
    );
}

fn fixture_id<K>(high: u8, low: u8) -> flumen_model::Id<K> {
    let mut bytes = [0u8; 16];
    bytes[..2].copy_from_slice(&[0x01, 0x90]);
    bytes[14..].copy_from_slice(&[high, low]);
    flumen_model::Id::from_bytes(&bytes).unwrap()
}

#[test]
fn every_upgraded_fixture_finds_its_text() {
    let notes: SpaceId = fixture_id(0x00, 0x0a);
    let milk_line = Seen::Block(notes, fixture_id(0xb0, 0x03));
    for version in 1..=crate::migrate::MIGRATIONS.len() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let sql = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures")
                .join(format!("v{version}.sql")),
        )
        .unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(&sql)
            .unwrap();
        let (writer, _snapshot) = crate::start(path.clone()).wait().unwrap();
        let expect = |query: &str, from: usize, hits: Vec<Seen>| {
            let wanted = if version >= from { hits } else { vec![] };
            assert_eq!(seen(&writer, query), wanted, "v{version}: {query}");
        };

        expect("cafe", 1, vec![Seen::Title(notes)]);
        // From v5 the milk line is a joined task's line, and the line's hit
        // stands for the task.
        expect("milk", 2, vec![milk_line]);
        expect("bank", 5, vec![Seen::Task(fixture_id(0xe0, 0x02))]);
        // The deleted task is left out, and from v6 migration 41 puts the
        // captures "Ideas" and "older" in two notes, so no note holds both.
        assert_eq!(seen(&writer, "old idea"), vec![], "v{version}");
        expect("canvas", 5, vec![Seen::Task(fixture_id(0xe0, 0x04))]);
        // Migration 41 makes the capture a note named after it.
        expect("plumb", 6, vec![Seen::Title(fixture_id(0xb2, 0x01))]);
        drop(writer);
        assert_eq!(index_check(&path), Ok(()), "v{version}");
    }
}

/// FTS5's own check that each index holds exactly what its table does.
pub(crate) fn index_check(path: &Path) -> Result<(), String> {
    let conn = Connection::open(path).unwrap();
    for index in ["block_fts", "task_fts", "space_fts"] {
        conn.execute(
            &format!("INSERT INTO {index} ({index}, rank) VALUES ('integrity-check', 1)"),
            [],
        )
        .map_err(|e| format!("{index}: {e}"))?;
    }
    Ok(())
}

#[test]
fn the_index_check_catches_text_written_around_the_triggers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let space = titled(&mut library, "Checked");
    append(&mut library, space, BlockKind::Paragraph, "indexed text");
    drop((library, writer));
    assert_eq!(index_check(&path), Ok(()));

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "DROP TRIGGER block_fts_update;
         UPDATE block SET text = 'changed behind its back' WHERE text = 'indexed text';",
    )
    .unwrap();
    drop(conn);
    assert!(index_check(&path).is_err());
}

#[test]
fn a_replaced_block_takes_its_old_words_out_of_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let space = titled(&mut library, "Replaced");
    let block = append(&mut library, space, BlockKind::Paragraph, "indexed text");
    drop((library, writer));

    let conn = crate::open::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TEMP TABLE copy AS SELECT * FROM block WHERE text = 'indexed text';
         UPDATE copy SET text = 'swapped words';
         INSERT OR REPLACE INTO block SELECT * FROM copy;",
    )
    .unwrap();
    drop(conn);
    assert_eq!(index_check(&path), Ok(()));

    let (writer, _library) = open(&path);
    assert_eq!(seen(&writer, "indexed"), vec![]);
    assert_eq!(seen(&writer, "swapped"), vec![Seen::Block(space, block)]);
}

#[test]
fn a_shorter_limit_shows_the_start_of_a_longer_one() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let words = [
        "plan", "week", "garden", "notes", "review", "draft", "report", "the", "meeting", "budget",
    ];
    let mut rng = fastrand::Rng::with_seed(9);
    let mut pick = |n: usize| -> String {
        (0..n)
            .map(|_| words[rng.usize(..words.len())])
            .collect::<Vec<_>>()
            .join(" ")
    };
    for n in 0..40 {
        let space = titled(&mut library, &pick(n % 3));
        for _ in 0..(n % 5) {
            let text = pick(1 + n % 4);
            append(&mut library, space, BlockKind::Paragraph, &text);
        }
        if n % 4 == 0 {
            let title = pick(2);
            library.add_task(&title, None, t(1000)).unwrap();
        }
    }
    for query in [
        "plan week",
        "the meeting",
        "garden",
        "draft report budget",
        "notes the",
    ] {
        let all = block_on(writer.search(query, 100)).unwrap();
        assert!(all.len() > 3, "{query}: {}", all.len());
        for limit in 1..all.len() {
            assert_eq!(
                block_on(writer.search(query, limit)).unwrap(),
                all[..limit],
                "{query}, limit {limit}"
            );
        }
    }
}

/// Edits an index's shadow tables behind FTS5's back, as a bad sector or a
/// write around the triggers would.
fn damage(path: &Path, edit: &str) {
    let conn = Connection::open(path).unwrap();
    assert_eq!(conn.execute(edit, []).unwrap(), 1, "{edit}");
    drop(conn);
    assert!(index_check(path).is_err(), "{edit} damages the index");
}

#[test]
fn a_commit_rebuilds_a_damaged_index_and_saves_go_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let space = titled(&mut library, "Damaged");
    let first = append(&mut library, space, BlockKind::Paragraph, "first words");
    drop((library, writer));
    // FTS5 reads its averages record on every write, so each commit that
    // writes text failed as corrupt.
    damage(
        &path,
        "UPDATE block_fts_data SET block = X'00' WHERE id = 1",
    );

    let (writer, mut library) = open(&path);
    retype(&mut library, space, first, "retyped words");
    writer.flush(Duration::from_secs(5)).unwrap();
    let second = append(&mut library, space, BlockKind::Paragraph, "second words");
    writer.flush(Duration::from_secs(5)).unwrap();
    assert_eq!(seen(&writer, "retyped"), vec![Seen::Block(space, first)]);
    assert_eq!(seen(&writer, "second"), vec![Seen::Block(space, second)]);
    assert_eq!(seen(&writer, "first"), vec![]);
    {
        let mut event = std::pin::pin!(writer.next_event());
        assert!(
            event
                .as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
                .is_pending(),
            "no save was reported failing"
        );
    }
    drop((library, writer));
    assert_eq!(index_check(&path), Ok(()));
}

#[test]
fn a_commit_rebuilds_an_index_whose_structure_record_went_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let space = titled(&mut library, "Stale");
    writer.flush(Duration::from_secs(5)).unwrap();
    drop((library, writer));
    // The structure record from before the index held a segment.
    let read_structure = || -> Vec<u8> {
        Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT block FROM block_fts_data WHERE id = 10",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    let empty = read_structure();

    let (writer, mut library) = open(&path);
    let first = append(&mut library, space, BlockKind::Paragraph, "first words");
    writer.flush(Duration::from_secs(5)).unwrap();
    drop((library, writer));
    assert_ne!(read_structure(), empty);
    // Its segments are still there, so the next one FTS5 writes takes a
    // number they hold and fails on its own key (1555), not as corrupt.
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE block_fts_data SET block = ?1 WHERE id = 10",
        [&empty],
    )
    .unwrap();
    let failed = conn
        .execute(
            "INSERT INTO block_fts (rowid, text) VALUES (999999, 'probe words')",
            [],
        )
        .unwrap_err();
    assert_eq!(failed.sqlite_error().map(|e| e.extended_code), Some(1555));
    assert!(crate::search::is_corrupt(&failed), "{failed}");
    drop(conn);

    let (writer, mut library) = open(&path);
    let second = append(&mut library, space, BlockKind::Paragraph, "second words");
    writer.flush(Duration::from_secs(5)).unwrap();
    assert_eq!(seen(&writer, "second"), vec![Seen::Block(space, second)]);
    assert_eq!(seen(&writer, "first"), vec![Seen::Block(space, first)]);
    drop((library, writer));
    assert_eq!(index_check(&path), Ok(()));
}

#[test]
fn a_word_inside_a_cjk_sentence_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let chinese = titled(&mut library, "日记");
    let block = append(
        &mut library,
        chinese,
        BlockKind::Paragraph,
        "我喜欢学习中文。今天很好",
    );
    let japanese = titled(&mut library, "メモ");
    let kana = append(
        &mut library,
        japanese,
        BlockKind::Paragraph,
        "東京へ行きました",
    );
    let latin = titled(&mut library, "Plain");
    let plain = append(&mut library, latin, BlockKind::Paragraph, "learning words");
    writer.flush(Duration::from_secs(5)).unwrap();

    assert_eq!(seen(&writer, "学习"), vec![Seen::Block(chinese, block)]);
    assert_eq!(seen(&writer, "中文"), vec![Seen::Block(chinese, block)]);
    assert_eq!(seen(&writer, "我喜欢"), vec![Seen::Block(chinese, block)]);
    assert_eq!(seen(&writer, "很好"), vec![Seen::Block(chinese, block)]);
    assert_eq!(seen(&writer, "行き"), vec![Seen::Block(japanese, kana)]);
    assert_eq!(
        seen(&writer, "学习 很好"),
        vec![Seen::Block(chinese, block)]
    );
    assert_eq!(seen(&writer, "学习 words"), vec![]);
    assert_eq!(seen(&writer, "汉字"), vec![]);
    assert_eq!(seen(&writer, "learn"), vec![Seen::Block(latin, plain)]);
    assert_eq!(
        seen(&writer, "earn"),
        vec![],
        "Latin words still match from their start"
    );
    drop((library, writer));
}

#[test]
fn a_key_failure_elsewhere_is_not_taken_for_a_damaged_index() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE block_ftsx (id INTEGER PRIMARY KEY); INSERT INTO block_ftsx VALUES (1);",
    )
    .unwrap();
    let failed = conn
        .execute("INSERT INTO block_ftsx VALUES (1)", [])
        .unwrap_err();
    assert_eq!(failed.sqlite_error().map(|e| e.extended_code), Some(1555));
    assert!(!crate::search::is_corrupt(&failed));
}

#[test]
fn a_search_rebuilds_a_damaged_index() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, mut library) = open(&path);
    let space = titled(&mut library, "Damaged title");
    let block = append(&mut library, space, BlockKind::Paragraph, "lost page");
    drop((library, writer));
    damage(
        &path,
        "UPDATE block_fts_data SET block = substr(block, 1, 4) WHERE id = (SELECT max(id) FROM block_fts_data)",
    );

    let (writer, _library) = open(&path);
    assert_eq!(seen(&writer, "lost"), vec![Seen::Block(space, block)]);
    drop((_library, writer));
    assert_eq!(index_check(&path), Ok(()));
}

/// A parse as a person would read it back: the tags by name, then the
/// words as the index is asked for them.
fn parsed(text: &str) -> String {
    let words = |words: &Option<Words>| words.as_ref().map_or("-".to_owned(), Words::every);
    match Query::parse(text) {
        Parsed::Nothing => "nothing".into(),
        Parsed::NoSuchTag(name) => format!("no such tag {name:?}"),
        Parsed::Query(Query::Words(w)) => format!("tags [] words {}", w.every()),
        Parsed::Query(Query::Tagged { tags, words: w }) => {
            let tags: Vec<&str> = tags.iter().map(TagName::as_str).collect();
            format!("tags {tags:?} words {}", words(&w))
        }
    }
}

#[test]
fn hash_terms_parse_as_tags_and_the_rest_as_words() {
    let long = "x".repeat(41);
    let too_long = format!("#{long} plan");
    let named_too_long = format!("no such tag {long:?}");
    for (text, want) in [
        ("#a b", r#"tags ["a"] words "b"*"#),
        ("b #a", r#"tags ["a"] words "b"*"#),
        ("#\"deep work\" x", r#"tags ["deep work"] words "x"*"#),
        (r#"#"5"" pipe" x"#, r#"tags ["5\" pipe"] words "x"*"#),
        (r#"#"a""""b" x"#, r#"tags ["a\"\"b"] words "x"*"#),
        (r#"#"""x" y"#, r#"tags ["\"x"] words "y"*"#),
        (r#"#a"b x"#, r#"tags ["a\"b"] words "x"*"#),
        (r#"#"5"" pi"#, r#"tags ["5\" pi"] words -"#),
        (r#"#"5" pipe""#, r#"tags ["5"] words "pipe"*"#),
        ("#", "nothing"),
        ("#  budget", r#"tags [] words "budget"*"#),
        ("#\"\" #\"  \"", "nothing"),
        ("##", r##"tags ["#"] words -"##),
        ("##work", r##"tags ["#work"] words -"##),
        ("#\"deep wo", r#"tags ["deep wo"] words -"#),
        ("plan #\"deep work", r#"tags ["deep work"] words "plan"*"#),
        (
            "#\"deep work\"notes",
            r#"tags ["deep work"] words "notes"*"#,
        ),
        ("#Work #WORK #work", r#"tags ["Work"] words -"#),
        (
            "#c++ notes, #q3/2026",
            r#"tags ["c++", "q3/2026"] words "notes"*"#,
        ),
        (
            "budget#x \"#y\"",
            r#"tags [] words "budget"* AND "x"* AND "y"*"#,
        ),
        (too_long.as_str(), named_too_long.as_str()),
    ] {
        assert_eq!(parsed(text), want, "{text:?}");
    }
}

#[test]
fn the_tag_being_typed_is_the_unfinished_one_the_text_ends_in() {
    let typing = |text| typing_tag(text).map(|t| (t.start, t.typed.into_owned()));
    assert_eq!(typing("#wo"), Some((0, "wo".to_owned())));
    assert_eq!(typing("plan #"), Some((5, String::new())));
    assert_eq!(typing("#a #\"deep w"), Some((3, "deep w".to_owned())));
    assert_eq!(
        typing("#\"5\"\" p"),
        Some((0, "5\" p".to_owned())),
        "\"\" in the quote is one \" of the name being typed"
    );
    assert_eq!(typing("#wo "), None, "a space finishes it");
    assert_eq!(
        typing("#\"deep work\""),
        None,
        "and so does the closing quote"
    );
    assert_eq!(typing("#wo budget"), None, "only the last term is typed");
    assert_eq!(typing("budget"), None);
    assert_eq!(typing(""), None);

    for name in [
        "Work",
        "deep work",
        "c++",
        "Études",
        "5\" pipe",
        "\"x",
        "a\"\"b",
    ] {
        let name = TagName::parse(name).unwrap();
        let term = tag_term(&name);
        assert!(term.ends_with(' '), "{term:?} is finished");
        assert_eq!(
            parsed(&format!("{term}plan")),
            format!("tags [{:?}] words \"plan\"*", name.as_str()),
            "{term:?} names its tag"
        );
    }
    assert_eq!(
        tag_term(&TagName::parse("deep work").unwrap()),
        "#\"deep work\" "
    );
    assert_eq!(tag_term(&TagName::parse("Work").unwrap()), "#Work ");
    assert_eq!(
        tag_term(&TagName::parse("5\" pipe").unwrap()),
        "#\"5\"\" pipe\" "
    );
    assert_eq!(
        query_words("#work budget #\"deep work\" plan"),
        "budget plan"
    );
}

fn tag(library: &mut Library<Writer>, space: SpaceId, name: &str) {
    library
        .tag_space(space, &TagName::parse(name).unwrap(), t(1000))
        .unwrap();
}

fn err(writer: &Writer, query: &str) -> Option<SearchError> {
    block_on(writer.search(query, 20)).err()
}

/// Spaces tagged Work, Home, both, or neither, with "budget" in each title
/// or text, a task and a capture with it too, and a trashed Work Space.
struct Tagged {
    writer: Writer,
    library: Library<Writer>,
    /// Work and Home, "budget" in its title.
    both: SpaceId,
    /// Work, "budget" in a block.
    work: SpaceId,
    work_block: BlockId,
    /// Home, "budget" in its title, "quarter" and "forecast" in two blocks.
    home: SpaceId,
    /// Untagged, "budget" in its title and "forecast quarter" in a block.
    plain: SpaceId,
    task: TaskId,
    _dir: tempfile::TempDir,
}

fn tagged() -> Tagged {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let both = titled(&mut library, "Budget plan");
    let work = titled(&mut library, "Quarter");
    let work_block = append(
        &mut library,
        work,
        BlockKind::Paragraph,
        "the budget forecast",
    );
    let home = titled(&mut library, "House budget");
    let plain = titled(&mut library, "Budget notes");
    append(
        &mut library,
        plain,
        BlockKind::Paragraph,
        "forecast quarter",
    );
    append(&mut library, home, BlockKind::Paragraph, "quarter");
    append(&mut library, home, BlockKind::Paragraph, "forecast");
    let trashed = titled(&mut library, "Old budget");
    tag(&mut library, both, "Work");
    tag(&mut library, both, "Home");
    tag(&mut library, work, "work");
    tag(&mut library, home, "HOME");
    tag(&mut library, trashed, "Work");
    library.trash_space(trashed, t(1200));
    let task = library.add_task("Budget review", None, t(1000)).unwrap();
    library.capture("budget receipts", flumen_model::CaptureFrom::Draft, t(1000));
    Tagged {
        writer,
        library,
        both,
        work,
        work_block,
        home,
        plain,
        task,
        _dir: dir,
    }
}

#[test]
fn tags_alone_list_their_active_carriers_most_recently_used_first() {
    let Tagged {
        writer,
        mut library,
        both,
        work,
        home,
        ..
    } = tagged();
    library.open_space(work, t(5000));
    library.open_space(both, t(6000));
    assert_eq!(
        seen(&writer, "#work"),
        vec![Seen::Title(both), Seen::Title(work)],
        "the trashed carrier is left out, and the one opened last is first"
    );
    library.rename_space(work, "Quarter 2", t(7000));
    assert_eq!(
        seen(&writer, "#Work"),
        vec![Seen::Title(work), Seen::Title(both)],
        "an edit after the last opening counts as a use, and case doesn't matter"
    );
    assert_eq!(
        snippets(&writer, "#work"),
        vec![String::new(), String::new()],
        "with no words, nothing is marked"
    );
    assert_eq!(
        seen(&writer, "#home #work"),
        vec![Seen::Title(both)],
        "two tags keep the Spaces that carry both"
    );
    assert_eq!(
        seen(&writer, "#home"),
        vec![Seen::Title(both), Seen::Title(home)]
    );
    assert_eq!(
        block_on(writer.search("#work", 1)).unwrap().len(),
        2,
        "every carrier is listed, whatever the limit"
    );
}

#[test]
fn a_tag_alone_lists_every_carrier_and_a_word_keeps_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let carriers: Vec<SpaceId> = (0..25)
        .map(|k| {
            let space = titled(&mut library, &format!("Budget {k}"));
            tag(&mut library, space, "Work");
            space
        })
        .collect();
    let listed = search(&writer, "#work");
    assert_eq!(listed.len(), 25, "all 25 carriers, past a limit of 20");
    for space in &carriers {
        assert!(
            listed
                .iter()
                .any(|hit| matches!(hit, Hit::Space { space: s, .. } if s == space)),
            "{space} is listed"
        );
    }
    assert_eq!(
        search(&writer, "#work budget").len(),
        20,
        "with a word the limit holds"
    );
}

/// The id of the Inbox's one block that holds `word`.
fn inbox_block(writer: &Writer, word: &str) -> BlockId {
    match &search(writer, word)[..] {
        [
            Hit::Space {
                space,
                at: HitAt::Block(block),
                ..
            },
        ] if *space == SpaceId::INBOX => *block,
        other => panic!("{word} finds the capture: {other:?}"),
    }
}

#[test]
fn tags_with_words_search_only_their_carriers_and_no_tasks() {
    let Tagged {
        writer,
        both,
        work,
        work_block,
        home,
        plain,
        task,
        ..
    } = tagged();
    let capture = inbox_block(&writer, "receipts");
    let all = seen(&writer, "budget");
    for found in [
        Seen::Title(both),
        Seen::Block(work, work_block),
        Seen::Title(home),
        Seen::Title(plain),
        Seen::Task(task),
        Seen::Block(SpaceId::INBOX, capture),
    ] {
        assert!(
            all.contains(&found),
            "budget alone finds {found:?} in {all:?}"
        );
    }
    assert_eq!(
        seen(&writer, "#work budget"),
        vec![Seen::Title(both), Seen::Block(work, work_block)],
        "the title first, then the block, and no task, Inbox, or trashed carrier"
    );
    assert_eq!(seen(&writer, "budget #home #work"), vec![Seen::Title(both)]);
    assert_eq!(
        seen(&writer, "#work forecast"),
        vec![Seen::Block(work, work_block)]
    );
    assert_eq!(
        seen(&writer, "#work quarter forecast"),
        vec![Seen::Title(work)],
        "words spread over a carrier's title and block, at the title on a tie"
    );
    assert_eq!(seen(&writer, "#home #work forecast"), vec![]);
    assert_eq!(
        seen(&writer, "forecast").len(),
        3,
        "untagged, three Spaces hold forecast"
    );
    assert_eq!(
        block_on(writer.search("#work forecast", 1)).unwrap(),
        search(&writer, "#work forecast"),
        "a search that stops at blocks holding every word keeps to carriers too"
    );
    assert_eq!(seen(&writer, "#work review"), vec![], "the task is hidden");
}

#[test]
fn a_tag_no_tag_matches_is_named_in_the_error() {
    let Tagged { writer, .. } = tagged();
    let unknown = |name: &str| {
        Some(SearchError::UnknownTag {
            name: name.to_owned(),
        })
    };
    assert_eq!(err(&writer, "#Nope"), unknown("Nope"));
    assert_eq!(err(&writer, "#work #nope budget"), unknown("nope"));
    assert_eq!(err(&writer, "#\"no such\" #nope"), unknown("no such"));
    assert_eq!(
        err(&writer, "#wor"),
        unknown("wor"),
        "a tag is matched whole"
    );
    let long = "x".repeat(41);
    assert_eq!(err(&writer, &format!("#{long}")), unknown(&long));
    assert_eq!(err(&writer, "#work"), None);
}

#[test]
fn a_renamed_tag_is_found_by_its_new_key_without_regard_to_case() {
    let Tagged {
        writer,
        mut library,
        both,
        work,
        ..
    } = tagged();
    let id = library
        .tags()
        .find(|tag| tag.name().as_str() == "Work")
        .unwrap()
        .id();
    library
        .rename_tag(id, &TagName::parse("Études sérieuses").unwrap())
        .unwrap();
    let mut found = seen(&writer, "#\"éTUDES SÉRIEUSES\"");
    let mut want = vec![Seen::Title(both), Seen::Title(work)];
    found.sort_by_key(|seen| format!("{seen:?}"));
    want.sort_by_key(|seen| format!("{seen:?}"));
    assert_eq!(found, want, "a key folds case beyond ASCII");
    assert_eq!(
        err(&writer, "#work"),
        Some(SearchError::UnknownTag {
            name: "work".into()
        }),
        "the old name is gone"
    );
}

/// Each note `search_text` finds: where, and how many more blocks hold it.
fn text_seen(
    writer: &Writer,
    query: &str,
    skip: &[SpaceId],
) -> Result<Vec<(SpaceId, HitAt, usize)>, SearchError> {
    block_on(writer.search_text(query, 20, skip.iter().copied().collect()))
        .map(|hits| hits.into_iter().map(|h| (h.space, h.at, h.more)).collect())
}

#[test]
fn text_search_finds_blocks_not_titles_or_tasks_and_counts_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, mut library) = open(&dir.path().join("flumen.db"));
    let plan = titled(&mut library, "Budget plan");
    let first = append(&mut library, plan, BlockKind::Paragraph, "budget for March");
    append(
        &mut library,
        plan,
        BlockKind::Paragraph,
        "a second budget line",
    );
    append(&mut library, plan, BlockKind::Paragraph, "nothing here");
    let ideas = titled(&mut library, "Ideas");
    let idea = append(&mut library, ideas, BlockKind::Bulleted, "budgeting app");
    titled(&mut library, "Budget only in the name");
    library.add_task("Budget review", None, t(1000)).unwrap();

    let mut found = text_seen(&writer, "budget", &[]).unwrap();
    found.sort_by_key(|(space, ..)| *space);
    let mut want = vec![
        (plan, HitAt::Block(first), 1),
        (ideas, HitAt::Block(idea), 0),
    ];
    want.sort_by_key(|(space, ..)| *space);
    assert_eq!(found, want);

    assert_eq!(
        text_seen(&writer, "budget", &[plan]).unwrap(),
        vec![(ideas, HitAt::Block(idea), 0)],
        "a note the bar lists by name is skipped"
    );
    assert_eq!(text_seen(&writer, "  ", &[]).unwrap(), vec![]);

    library.trash_space(ideas, t(1400));
    assert_eq!(text_seen(&writer, "budgeting", &[]).unwrap(), vec![]);
}

#[test]
fn text_search_wants_every_word_in_one_block_and_takes_tags() {
    let tagged = tagged();
    let writer = &tagged.writer;
    // Home holds "quarter" and "forecast" in two blocks, so only the note
    // that holds both in one is found.
    let found = text_seen(writer, "forecast quarter", &[]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, tagged.plain);

    assert_eq!(
        text_seen(writer, "#work forecast", &[]).unwrap(),
        vec![(tagged.work, HitAt::Block(tagged.work_block), 0)]
    );
    assert_eq!(text_seen(writer, "#work", &[]).unwrap(), vec![]);
    assert_eq!(
        text_seen(writer, "#nosuch forecast", &[]),
        Err(SearchError::UnknownTag {
            name: "nosuch".into()
        })
    );
}
