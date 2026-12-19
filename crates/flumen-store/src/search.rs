//! Full-text search over the indexes migration 9 keeps in step with the
//! block, task, and space tables.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use flumen_model::{BlockId, Id, SpaceId, TagKey, TagName, TagNameError, TaskId};
use rusqlite::{Connection, Row, params};
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

/// How many more of its blocks a search gives for each of its first Spaces
/// that it found at its title or a block: `per_space` hits in all, for at
/// most `spaces` Spaces. The default adds none.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct More {
    pub spaces: usize,
    pub per_space: usize,
}

/// One result row. A Space appears at most once, at its best match, unless
/// a `More` asks for more of its blocks, which then follow it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Hit {
    Space {
        space: SpaceId,
        at: HitAt,
        snippet: Snippet,
    },
    Task {
        task: TaskId,
        snippet: Snippet,
    },
}

/// A note whose text holds every typed word in one of its blocks or PDF
/// pages, as `Writer::search_text` finds it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TextHit {
    pub space: SpaceId,
    /// Its best block or page: never its title.
    pub at: HitAt,
    pub snippet: Snippet,
    /// How many more of its blocks and pages hold every word.
    pub more: usize,
}

/// Where in a Space the words matched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HitAt {
    Title,
    Block(BlockId),
    /// A PDF's page, from 0.
    Page(u32),
}

/// A short excerpt of the matched text on one line, as runs that alternate
/// between matched words and the text around them. No run is empty, and no
/// two neighbours have the same `matched`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Snippet {
    runs: Vec<Run>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Run {
    text: String,
    matched: bool,
}

impl Snippet {
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// The excerpt without its marking.
    pub fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }
}

impl Run {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn matched(&self) -> bool {
        self.matched
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SearchError {
    /// SQLite failed to run the search. The reason says why.
    Failed {
        reason: String,
    },
    /// The query filters by a `#tag` no tag's key matches, so nothing can
    /// carry it. `name` is the tag as typed.
    UnknownTag {
        name: String,
    },
    Stopped,
}

/// One piece of query text: a word, or a tag written `#name` or
/// `#"name with spaces"`.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Term<'a> {
    Words(&'a str),
    Tag {
        name: Cow<'a, str>,
        /// A space follows it, or its quote is closed.
        finished: bool,
    },
}

/// Splits query text at white space into terms, each with its byte offset.
/// A term that starts with `#` is a tag whose name is the rest of the term,
/// so `##` names the tag `#`. One that starts with `#"` runs to the next
/// lone `"`, spaces included, or to the end while the quote is open, and
/// `""` in it is one `"` of the name.
fn terms(text: &str) -> Vec<(usize, Term<'_>)> {
    let mut terms = vec![];
    let mut at = 0;
    loop {
        let rest = &text[at..];
        at += rest.len() - rest.trim_start().len();
        let rest = &text[at..];
        if rest.is_empty() {
            return terms;
        }
        let (term, len) = match rest.strip_prefix("#\"") {
            Some(quoted) => {
                let (name, closed) = unquote(quoted);
                let term = Term::Tag {
                    name,
                    finished: closed.is_some(),
                };
                (term, closed.map_or(rest.len(), |len| len + 2))
            }
            None => {
                let len = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let term = match rest[..len].strip_prefix('#') {
                    Some(name) => Term::Tag {
                        name: Cow::Borrowed(name),
                        finished: len < rest.len(),
                    },
                    None => Term::Words(&rest[..len]),
                };
                (term, len)
            }
        };
        terms.push((at, term));
        at += len;
    }
}

/// The name a quoted tag's text after `#"` holds, with each `""` read as
/// one `"`, and how long that text is up to and with its closing quote,
/// `None` while the quote is open.
fn unquote(quoted: &str) -> (Cow<'_, str>, Option<usize>) {
    let mut end = None;
    let mut at = 0;
    while let Some(found) = quoted[at..].find('"') {
        at += found;
        if !quoted[at + 1..].starts_with('"') {
            end = Some(at);
            break;
        }
        at += 2;
    }
    let raw = &quoted[..end.unwrap_or(quoted.len())];
    let name = match raw.contains("\"\"") {
        true => Cow::Owned(raw.replace("\"\"", "\"")),
        false => Cow::Borrowed(raw),
    };
    (name, end.map(|end| end + 1))
}

/// The `#tag` that query text ends in while it is still being typed: no
/// space after it yet, or its quote still open.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TypingTag<'a> {
    /// The byte offset of its `#`.
    pub start: usize,
    /// What follows the `#`, or the `#"` with each `""` read as one `"`.
    pub typed: Cow<'a, str>,
}

/// The `#tag` `query` ends in, when it isn't finished.
pub fn typing_tag(query: &str) -> Option<TypingTag<'_>> {
    match terms(query).pop()? {
        (start, Term::Tag { name, finished }) if !finished => {
            Some(TypingTag { start, typed: name })
        }
        _ => None,
    }
}

/// `query` without its tags: the words a hit's text is searched for.
pub fn query_words(query: &str) -> String {
    let words: Vec<&str> = terms(query)
        .into_iter()
        .filter_map(|(_, term)| match term {
            Term::Words(words) => Some(words),
            Term::Tag { .. } => None,
        })
        .collect();
    words.join(" ")
}

/// How `name` is written in a query, with the space that finishes it:
/// `#name `, or quoted, with each `"` doubled, when the name holds a space
/// or a `"`.
pub fn tag_term(name: &TagName) -> String {
    let name = name.as_str();
    if name.contains(|c: char| c.is_whitespace() || c == '"') {
        format!("#\"{}\" ", name.replace('"', "\"\""))
    } else {
        format!("#{name} ")
    }
}

/// What a search asks for. Only `parse` makes one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Query {
    Words(Words),
    /// Spaces that carry every tag and, when there are words, hold them.
    Tagged {
        /// At least one, no two with one key.
        tags: Vec<TagName>,
        words: Option<Words>,
    },
}

/// What `Query::parse` makes of text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Parsed {
    /// No word and no tag: nothing to search for.
    Nothing,
    Query(Query),
    /// A tag name longer than any tag's, as typed.
    NoSuchTag(String),
}

impl Query {
    /// `#name` and `#"name"` terms become tags, matched by key, and the
    /// other terms are words, as `Words::parse` reads them. A tag with a
    /// blank name, such as `#` alone, is dropped.
    pub(crate) fn parse(text: &str) -> Parsed {
        let mut tags: Vec<TagName> = vec![];
        let mut words = String::new();
        for (_, term) in terms(text) {
            match term {
                Term::Words(text) => {
                    words.push_str(text);
                    words.push(' ');
                }
                Term::Tag { name, .. } => match TagName::parse(&name) {
                    Ok(tag) => {
                        if !tags.iter().any(|kept| kept.key() == tag.key()) {
                            tags.push(tag);
                        }
                    }
                    Err(TagNameError::Blank) => {}
                    Err(TagNameError::TooLong) => return Parsed::NoSuchTag(name.trim().to_owned()),
                },
            }
        }
        let words = Words::parse(&words);
        match (tags.is_empty(), words) {
            (true, None) => Parsed::Nothing,
            (true, Some(words)) => Parsed::Query(Query::Words(words)),
            (false, words) => Parsed::Query(Query::Tagged { tags, words }),
        }
    }
}

/// Typed text as FTS5 phrases: each word quoted, with a prefix `*`. Only
/// `parse` makes one, so user text never reaches `MATCH` as query syntax.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Words {
    /// At least one, none twice.
    words: Vec<String>,
}

impl Words {
    /// Splits text where the index's tokenizer does, at anything but a
    /// letter, digit, mark, or private-use character. A word with no letter,
    /// digit, or private-use character, such as a lone combining mark, is
    /// no word to the tokenizer, and as an empty phrase it would match
    /// nothing, so it is dropped. `None` when no word is left.
    pub(crate) fn parse(text: &str) -> Option<Words> {
        let mut words: Vec<String> = vec![];
        for word in text.split(|c: char| !in_word(c)) {
            if !word.chars().any(is_token) {
                continue;
            }
            let phrase = format!("\"{}\"*", word.to_lowercase().replace('"', "\"\""));
            if !words.contains(&phrase) {
                words.push(phrase);
            }
        }
        (!words.is_empty()).then_some(Words { words })
    }

    /// `unicode61` keeps a run of CJK or Thai characters, a sentence up to its
    /// punctuation, as one token, so a word inside one is no prefix of any
    /// token. Each word that holds a CJK or Thai character also matches every token
    /// of the indexes that holds it, read from their term lists. Other
    /// words, and so any Latin query, are left as they are.
    fn within_unspaced_runs(&self, conn: &Connection) -> rusqlite::Result<Words> {
        let mut words = self.words.clone();
        for phrase in &mut words {
            let word = unphrase(phrase);
            if !word.chars().any(unspaced_script) {
                continue;
            }
            let mut held: Vec<String> = vec![];
            for index in INDEXES {
                let terms = format!("{index}_terms");
                conn.execute_batch(&format!(
                    "CREATE VIRTUAL TABLE IF NOT EXISTS temp.{terms}
                     USING fts5vocab(main, {index}, 'row')"
                ))?;
                let mut found = conn.prepare_cached(&format!(
                    "SELECT term FROM temp.{terms} WHERE instr(term, ?1) > 1 LIMIT ?2"
                ))?;
                let mut rows = found.query(params![word, INFIX_TERMS_MAX as i64])?;
                while let Some(row) = rows.next()? {
                    let term: String = row.get(0)?;
                    if held.len() < INFIX_TERMS_MAX && !held.contains(&term) {
                        held.push(term);
                    }
                }
            }
            if held.is_empty() {
                continue;
            }
            let mut any = vec![phrase.clone()];
            any.extend(
                held.iter()
                    .map(|term| format!("\"{}\"", term.replace('"', "\"\""))),
            );
            *phrase = format!("({})", any.join(" OR "));
        }
        Ok(Words { words })
    }

    /// Matches text that holds every word.
    pub(crate) fn every(&self) -> String {
        self.words.join(" AND ")
    }

    /// Matches text that holds any word.
    fn any(&self) -> String {
        self.words.join(" OR ")
    }
}

/// The most tokens a CJK word is matched within, over all indexes. A
/// single common character can be in thousands of sentences; past this
/// many, the ones the index lists first are searched.
const INFIX_TERMS_MAX: usize = 500;

/// The word a `Words` phrase quotes.
fn unphrase(phrase: &str) -> String {
    phrase
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix("\"*"))
        .unwrap_or(phrase)
        .replace("\"\"", "\"")
}

/// True for the scripts written without spaces between words, which
/// `unicode61` reads as one token per run: Han, kana, Hangul, and Thai letters.
pub fn unspaced_script(c: char) -> bool {
    matches!(
        c,
        '\u{0e00}'..='\u{0e7f}' | '\u{1100}'..='\u{11FF}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3130}'..='\u{318F}'
            | '\u{31F0}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{A960}'..='\u{A97F}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF66}'..='\u{FF9F}'
            | '\u{20000}'..='\u{3134F}'
    )
}

impl Query {
    /// The query with each CJK word also matched inside CJK runs, as
    /// `Words::within_unspaced_runs` says.
    fn within_unspaced_runs(&self, conn: &Connection) -> rusqlite::Result<Query> {
        Ok(match self {
            Query::Words(words) => Query::Words(words.within_unspaced_runs(conn)?),
            Query::Tagged { tags, words } => Query::Tagged {
                tags: tags.clone(),
                words: words
                    .as_ref()
                    .map(|words| words.within_unspaced_runs(conn))
                    .transpose()?,
            },
        })
    }
}

/// What `unicode61` reads as part of a word: its default categories, and
/// the marks that `remove_diacritics` folds into the letter they follow.
pub fn in_word(c: char) -> bool {
    is_token(c) || c.general_category_group() == GeneralCategoryGroup::Mark
}

/// The default categories `unicode61` keeps as words: letters, digits, and
/// private-use characters.
fn is_token(c: char) -> bool {
    matches!(
        c.general_category_group(),
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
    ) || c.general_category() == GeneralCategory::PrivateUse
}

/// The search indexes, each an FTS5 table kept by triggers.
const INDEXES: [&str; 4] = ["block_fts", "task_fts", "space_fts", "pdf_fts"];

/// `SQLITE_CONSTRAINT_PRIMARYKEY`.
const PRIMARY_KEY_FAILED: i32 = 1555;

/// FTS5 reports most damage to an index as corrupt. A damaged structure
/// record instead makes it write a segment over pages it already holds,
/// which fails on its own shadow table's key (1555). FTS5 raises that with
/// the bare "constraint failed", where SQLite names the table of any other
/// key that fails, so only an unnamed one, or one naming an index's shadow
/// table, is taken as damage. Each index holds nothing its table doesn't,
/// so `rebuild` repairs both.
pub(crate) fn is_corrupt(error: &rusqlite::Error) -> bool {
    match error {
        rusqlite::Error::SqliteFailure(failure, message) => {
            failure.code == rusqlite::ErrorCode::DatabaseCorrupt
                || (failure.extended_code == PRIMARY_KEY_FAILED
                    && message.as_deref().is_none_or(is_index_failure))
        }
        _ => false,
    }
}

/// True when a key failure's `message` names no table, or a search index's
/// shadow table, as in `UNIQUE constraint failed: block_fts_idx.segid`.
fn is_index_failure(message: &str) -> bool {
    message == "constraint failed"
        || INDEXES.iter().any(|index| {
            message
                .match_indices(index)
                .any(|(at, _)| message[at + index.len()..].starts_with('_'))
        })
}

/// Builds the indexes again from their tables, in one transaction.
pub(crate) fn rebuild(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    for index in INDEXES {
        tx.execute(
            &format!("INSERT INTO {index} ({index}) VALUES ('rebuild')"),
            [],
        )?;
    }
    tx.commit()
}

/// How many tokens a snippet holds at most, about one row of text.
const SNIPPET_TOKENS: i64 = 12;
/// Private-use characters that mark matched words in FTS5's snippet.
const OPEN: char = '\u{E000}';
const CLOSE: char = '\u{E001}';
/// The marks a snippet is made again with when its text holds `OPEN` or
/// `CLOSE` itself, so those characters show as they are: the first pair of
/// noncharacters the text doesn't hold. Text that holds every pair gets an
/// unmarked snippet.
const OTHER_MARKS: [(char, char); 4] = [
    ('\u{FDD0}', '\u{FDD1}'),
    ('\u{FDD2}', '\u{FDD3}'),
    ('\u{FDD4}', '\u{FDD5}'),
    ('\u{FDD6}', '\u{FDD7}'),
];

/// The marks to make `source`'s snippet with, or `None` when it holds
/// every pair.
fn free_marks(source: &str) -> Option<(char, char)> {
    std::iter::once((OPEN, CLOSE))
        .chain(OTHER_MARKS)
        .find(|&(open, close)| !source.contains([open, close]))
}

/// What a match points at. Each kind is one FTS5 index. A block is known by
/// its rowid until it is shown, since only the shown ones need their id.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    SpaceTitle(SpaceId),
    Task(TaskId),
    Block(SpaceId),
    /// A page of a PDF note's text.
    PdfPage(SpaceId),
}

impl Source {
    fn index(self) -> &'static str {
        match self {
            Source::SpaceTitle(_) => "space_fts",
            Source::Task(_) => "task_fts",
            Source::Block(_) => "block_fts",
            Source::PdfPage(_) => "pdf_fts",
        }
    }
}

/// A title or block and the query words it holds.
struct Candidate {
    source: Source,
    rowid: i64,
    words: usize,
    /// FTS5's bm25 summed over the words it holds, which is what one query
    /// for those words would score. Lower is better.
    score: f64,
}

/// bm25 depends on its own index's row count and text lengths, so a title's
/// score and a block's can't be compared as they are. Each score is made
/// relative to the best one its index gave in this search: -1 for that
/// best, nearer 0 for worse, so lower still ranks first.
fn relative_scores(candidates: &mut [Candidate]) {
    let mut best: HashMap<&'static str, f64> = HashMap::new();
    for candidate in candidates.iter() {
        let kept = best.entry(candidate.source.index()).or_insert(0.0);
        *kept = kept.min(candidate.score);
    }
    for candidate in candidates.iter_mut() {
        let of_index = best.get(candidate.source.index()).copied().unwrap_or(0.0);
        candidate.score = relative(candidate.score, of_index);
    }
}

/// One index's scores by rowid, each made relative to their best.
fn relative_map(mut scores: HashMap<i64, f64>) -> HashMap<i64, f64> {
    let best = scores.values().copied().fold(0.0, f64::min);
    for score in scores.values_mut() {
        *score = relative(*score, best);
    }
    scores
}

/// `score` as a share of `best`, both bm25 of one index: -1 at the best.
fn relative(score: f64, best: f64) -> f64 {
    if best < 0.0 { -(score / best) } else { score }
}

impl Candidate {
    /// Titles that hold every word, a Space's or a task's, come first. Then
    /// the rest by how many words their title or block holds, and then by
    /// relevance.
    fn before(&self, other: &Candidate, of: usize) -> Ordering {
        let rank = |c: &Candidate| {
            let whole_title =
                c.words == of && !matches!(c.source, Source::Block(_) | Source::PdfPage(_));
            (!whole_title, of - c.words)
        };
        // Scores are relative to each index's best, so two indexes' bests
        // tie: a Space's title then comes before a task's, and both before
        // text, rather than rowids of two tables deciding.
        let kind = |c: &Candidate| match c.source {
            Source::SpaceTitle(_) => 0,
            Source::Task(_) => 1,
            Source::Block(_) => 2,
            Source::PdfPage(_) => 3,
        };
        rank(self)
            .cmp(&rank(other))
            .then(self.score.total_cmp(&other.score))
            .then(kind(self).cmp(&kind(other)))
            .then(self.rowid.cmp(&other.rowid))
    }
}

/// Runs `query` against the committed rows. Trashed Spaces and deleted
/// tasks are left out. `Ok(Err(UnknownTag))` when a tag of the query names
/// no tag.
pub(crate) fn search(
    conn: &Connection,
    query: &Query,
    limit: usize,
    more: More,
) -> rusqlite::Result<Result<Vec<Hit>, SearchError>> {
    let query = &query.within_unspaced_runs(conn)?;
    Ok(Ok(match query {
        Query::Words(words) => {
            let hits = matching(conn, words, None, limit)?;
            more_of_each(conn, words, hits, more)?
        }
        Query::Tagged { tags, words } => {
            let carrying = match carrying(conn, tags)? {
                Ok(carrying) => carrying,
                Err(name) => return Ok(Err(SearchError::UnknownTag { name })),
            };
            match words {
                None => carriers(conn, &carrying)?,
                Some(words) => {
                    let hits = matching(conn, words, Some(&carrying), limit)?;
                    more_of_each(conn, words, hits, more)?
                }
            }
        }
    }))
}

/// The active notes, past `skip`, with a block or PDF page that holds every
/// word of `query`, at most `limit`: those with the most such blocks and
/// pages first, then by their best's bm25, each at that best. Titles and
/// tasks are not looked at, and tags alone find nothing: the notes bar
/// lists names and tags itself, and asks this for the text.
/// `Ok(Err(UnknownTag))` when a tag of the query names no tag.
///
/// A common word is in thousands of blocks, and ranking each costs a bm25.
/// So the blocks are first found and counted by rowid alone, and bm25 runs
/// only on the blocks of the notes that make the cut.
pub(crate) fn search_text(
    conn: &Connection,
    query: &Query,
    limit: usize,
    skip: &HashSet<SpaceId>,
) -> rusqlite::Result<Result<Vec<TextHit>, SearchError>> {
    let query = &query.within_unspaced_runs(conn)?;
    let (words, carried) = match query {
        Query::Words(words) => (words, None),
        Query::Tagged {
            words: Some(words),
            tags,
        } => match carrying(conn, tags)? {
            Ok(carried) => (words, Some(carried)),
            Err(name) => return Ok(Err(SearchError::UnknownTag { name })),
        },
        Query::Tagged { words: None, .. } => return Ok(Ok(vec![])),
    };
    let of = words.words.len();
    let tags = carried.as_ref().map(|carried| carried.0.as_str());
    let every = words.every();
    // Each note's blocks and pages that hold every word, by rowid. Notes
    // are told apart from the trashed or untagged ones here rather than by
    // a join per matched row, which a common word makes thousands of.
    let left_out: HashSet<SpaceId> = conn
        .prepare_cached("SELECT id FROM space WHERE trashed_at IS NOT NULL")?
        .query_map([], |row| id(row, 0))?
        .collect::<rusqlite::Result<_>>()?;
    let carriers: Option<HashSet<SpaceId>> = match tags {
        None => None,
        Some(_) => Some(
            conn.prepare_cached(&format!(
                "SELECT id FROM space WHERE {}",
                carries("space.id", "?1")
            ))?
            .query_map([tags], |row| id(row, 0))?
            .collect::<rusqlite::Result<_>>()?,
        ),
    };
    let mut held: HashMap<SpaceId, (Vec<i64>, Vec<i64>)> = HashMap::new();
    for (sql, page) in [
        (
            "SELECT block.space, block_fts.rowid FROM block_fts
             JOIN block ON block.rowid = block_fts.rowid
             WHERE block_fts MATCH ?1",
            false,
        ),
        (
            "SELECT pdf_page.space, pdf_fts.rowid FROM pdf_fts
             JOIN pdf_page ON pdf_page.rowid = pdf_fts.rowid
             WHERE pdf_fts MATCH ?1",
            true,
        ),
    ] {
        let mut found = conn.prepare_cached(sql)?;
        let mut rows = found.query([&every])?;
        while let Some(row) = rows.next()? {
            let space: SpaceId = id(row, 0)?;
            if skip.contains(&space)
                || left_out.contains(&space)
                || carriers.as_ref().is_some_and(|c| !c.contains(&space))
            {
                continue;
            }
            let (blocks, pages) = held.entry(space).or_default();
            match page {
                true => pages.push(row.get(1)?),
                false => blocks.push(row.get(1)?),
            }
        }
    }
    // The most held first. Notes tied at the cut keep the lowest rowids,
    // the oldest text, so the same query always makes the same cut.
    let mut held: Vec<(SpaceId, Vec<i64>, Vec<i64>)> = held
        .into_iter()
        .map(|(space, (blocks, pages))| (space, blocks, pages))
        .collect();
    let first = |blocks: &[i64], pages: &[i64]| {
        (
            blocks.iter().min().copied().unwrap_or(i64::MAX),
            pages.iter().min().copied().unwrap_or(i64::MAX),
        )
    };
    held.sort_by_cached_key(|(_, blocks, pages)| {
        (
            std::cmp::Reverse(blocks.len() + pages.len()),
            first(blocks, pages),
        )
    });
    held.truncate(limit);

    // bm25 for the kept notes' rows only. `+rowid` keeps the list out of
    // FTS5, which would run the whole query again for each rowid.
    let scores = |index: &str, rowids: Vec<String>| -> rusqlite::Result<HashMap<i64, f64>> {
        if rowids.is_empty() {
            return Ok(HashMap::new());
        }
        conn.prepare_cached(&format!(
            "SELECT rowid, bm25({index}) FROM {index}
             WHERE {index} MATCH ?1 AND +rowid IN (SELECT value FROM json_each(?2))"
        ))?
        .query_map(params![every, format!("[{}]", rowids.join(","))], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect()
    };
    let block_scores = scores(
        "block_fts",
        held.iter()
            .flat_map(|(_, b, _)| b)
            .map(i64::to_string)
            .collect(),
    )?;
    let page_scores = scores(
        "pdf_fts",
        held.iter()
            .flat_map(|(_, _, p)| p)
            .map(i64::to_string)
            .collect(),
    )?;
    let (block_scores, page_scores) = (relative_map(block_scores), relative_map(page_scores));
    let mut best: Vec<(Candidate, usize)> = held
        .into_iter()
        .filter_map(|(space, blocks, pages)| {
            let count = blocks.len() + pages.len();
            let blocks = blocks
                .into_iter()
                .map(|rowid| (Source::Block(space), rowid));
            let pages = pages
                .into_iter()
                .map(|rowid| (Source::PdfPage(space), rowid));
            blocks
                .chain(pages)
                .filter_map(|(source, rowid)| {
                    let score = match source {
                        Source::PdfPage(_) => page_scores.get(&rowid),
                        _ => block_scores.get(&rowid),
                    };
                    Some(Candidate {
                        source,
                        rowid,
                        words: of,
                        score: *score?,
                    })
                })
                .min_by(|a, b| a.before(b, of))
                .map(|best| (best, count))
        })
        .collect();
    best.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.before(&b.0, of)));
    // One pass per index makes every snippet, where one query each would
    // run the words' match again for each.
    let wanted = |page: bool| {
        best.iter()
            .filter(|(c, _)| matches!(c.source, Source::PdfPage(_)) == page)
            .map(|(c, _)| c.rowid)
            .collect::<Vec<_>>()
    };
    let block_snippets = snippets(conn, words, "block_fts", &wanted(false))?;
    let page_snippets = snippets(conn, words, "pdf_fts", &wanted(true))?;
    let mut block_id = conn.prepare_cached("SELECT id FROM block WHERE rowid = ?1")?;
    let mut page_of = conn.prepare_cached("SELECT page FROM pdf_page WHERE rowid = ?1")?;
    best.into_iter()
        .map(|(c, count)| {
            let (space, at, snippet) = match c.source {
                Source::Block(space) => (
                    space,
                    HitAt::Block(block_id.query_row([c.rowid], |row| id(row, 0))?),
                    block_snippets.get(&c.rowid),
                ),
                Source::PdfPage(space) => (
                    space,
                    HitAt::Page(page_of.query_row([c.rowid], |row| row.get(0))?),
                    page_snippets.get(&c.rowid),
                ),
                Source::SpaceTitle(_) | Source::Task(_) => {
                    unreachable!("only blocks and pages are read")
                }
            };
            Ok(TextHit {
                space,
                at,
                snippet: snippet.cloned().unwrap_or(Snippet { runs: vec![] }),
                more: count - 1,
            })
        })
        .collect::<rusqlite::Result<Vec<_>>>()
        .map(Ok)
}

/// `snippet` for each of `rowids` in `index`, a block or PDF page index,
/// from one pass over the words' matches.
fn snippets(
    conn: &Connection,
    query: &Words,
    index: &str,
    rowids: &[i64],
) -> rusqlite::Result<HashMap<i64, Snippet>> {
    if rowids.is_empty() {
        return Ok(HashMap::new());
    }
    let listed = format!(
        "[{}]",
        rowids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    );
    let any = query.any();
    conn.prepare_cached(&format!(
        "SELECT rowid, snippet({index}, 0, ?3, ?4, '…', ?5), text FROM {index}
         WHERE {index} MATCH ?1 AND +rowid IN (SELECT value FROM json_each(?2))"
    ))?
    .query_map(
        params![
            any,
            listed,
            OPEN.to_string(),
            CLOSE.to_string(),
            SNIPPET_TOKENS
        ],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?
    .map(|row| {
        let (rowid, marked, text): (i64, String, Option<String>) = row?;
        let snippet = remarked(
            conn,
            (index, "text", &any, rowid),
            marked,
            text.as_deref().unwrap_or(""),
        )?;
        Ok((rowid, snippet))
    })
    .collect()
}

/// `hits`, each of the first `more.spaces` Spaces found at its title or a
/// block followed by its next best blocks that hold any of the words, up
/// to `more.per_space` hits for it in all. The Space holds every word
/// between its title and blocks, but a block may hold only some, so a
/// caller can show where each word is.
fn more_of_each(
    conn: &Connection,
    query: &Words,
    hits: Vec<Hit>,
    more: More,
) -> rusqlite::Result<Vec<Hit>> {
    if more.per_space <= 1 || more.spaces == 0 {
        return Ok(hits);
    }
    let of = query.words.len();
    let mut blocks = conn.prepare_cached(
        "SELECT block_fts.rowid, block.id, bm25(block_fts) AS score
         FROM block_fts JOIN block ON block.rowid = block_fts.rowid
         WHERE block_fts MATCH ?1 AND block.space = ?2
         ORDER BY score, block_fts.rowid LIMIT ?3",
    )?;
    let mut out = Vec::with_capacity(hits.len());
    let mut deepened = 0;
    for hit in hits {
        let shown = match &hit {
            Hit::Space {
                space,
                at: HitAt::Title,
                ..
            } => Some((*space, None)),
            Hit::Space {
                space,
                at: HitAt::Block(block),
                ..
            } => Some((*space, Some(*block))),
            _ => None,
        };
        out.push(hit);
        let Some((space, shown)) = shown.filter(|_| deepened < more.spaces) else {
            continue;
        };
        deepened += 1;
        let found: Vec<(i64, BlockId, f64)> = blocks
            .query_map(
                params![query.any(), space.to_bytes(), more.per_space as i64],
                |row| Ok((row.get(0)?, id(row, 1)?, row.get(2)?)),
            )?
            .collect::<rusqlite::Result<_>>()?;
        for (rowid, block, score) in found
            .into_iter()
            .filter(|(_, block, _)| Some(*block) != shown)
            .take(more.per_space - 1)
        {
            let candidate = Candidate {
                source: Source::Block(space),
                rowid,
                words: of,
                score,
            };
            out.push(Hit::Space {
                space,
                at: HitAt::Block(block),
                snippet: snippet(conn, query, &candidate)?,
            });
        }
    }
    Ok(out)
}

/// Tags a found Space must carry every one of, as a JSON list of their ids
/// in hex, which `carries` reads. Only `carrying` makes one.
struct Carrying(String);

/// The ids of `tags`, or the first tag, as typed, that no tag's key
/// matches. SQLite's `lower` folds ASCII only, which is all a name of ASCII
/// alone needs, so only names with another character are read and folded
/// here, and `#études` still finds `Études`.
fn carrying(conn: &Connection, tags: &[TagName]) -> rusqlite::Result<Result<Carrying, String>> {
    let mut find = conn.prepare_cached(
        "SELECT hex(id), name FROM tag WHERE lower(name) = ?1 OR name GLOB '*[^ -~]*'",
    )?;
    let mut ids = vec![];
    for tag in tags {
        let key: TagKey = tag.key();
        let mut found: Option<String> = None;
        let mut rows = find.query([key.as_str()])?;
        while let Some(row) = rows.next()? {
            if TagName::parse(row.get_ref(1)?.as_str()?).is_ok_and(|name| name.key() == key) {
                found = Some(row.get(0)?);
                break;
            }
        }
        match found {
            Some(id) => ids.push(format!("\"{id}\"")),
            None => return Ok(Err(tag.as_str().to_owned())),
        }
    }
    Ok(Ok(Carrying(format!("[{}]", ids.join(",")))))
}

/// SQL that keeps a Space whose id is the column `space` when the parameter
/// `tags` is NULL, or a `Carrying` list of tags the Space carries all of.
fn carries(space: &str, tags: &str) -> String {
    format!(
        "({tags} IS NULL OR {space} IN (
             SELECT space FROM space_tag
             WHERE tag IN (SELECT unhex(value) FROM json_each({tags}))
             GROUP BY space HAVING count(*) = json_array_length({tags})))"
    )
}

/// Every active Space that carries the tags, most recently used first, each
/// at its title with no snippet. No limit: the list is the tag's members,
/// not a ranking cut off at its best.
fn carriers(conn: &Connection, carrying: &Carrying) -> rusqlite::Result<Vec<Hit>> {
    conn.prepare_cached(&format!(
        "SELECT space.id FROM space
         WHERE space.trashed_at IS NULL AND {}
         ORDER BY max(space.updated_at, coalesce(space.opened_at, space.updated_at)) DESC,
                  space.id DESC",
        carries("space.id", "?1")
    ))?
    .query_map(params![carrying.0], |row| {
        Ok(Hit::Space {
            space: id(row, 0)?,
            at: HitAt::Title,
            snippet: Snippet { runs: vec![] },
        })
    })?
    .collect()
}

/// A Space matches when each word is in its title or in any of its blocks,
/// a task when every word is in its title. With `carrying`, only Spaces
/// that carry its tags match, and no task does, since tasks carry no tags.
fn matching(
    conn: &Connection,
    query: &Words,
    carrying: Option<&Carrying>,
    limit: usize,
) -> rusqlite::Result<Vec<Hit>> {
    let of = query.words.len();
    let tags = carrying.map(|carrying| carrying.0.as_str());
    let mut candidates = spaces(conn, query, tags, limit)?;
    pdf_pages(conn, query, tags, &mut candidates)?;
    if tags.is_none() {
        let mut tasks = conn.prepare_cached(
            "SELECT task.id, task_fts.rowid, bm25(task_fts) AS score, line.rowid
             FROM task_fts JOIN task ON task.rowid = task_fts.rowid
             LEFT JOIN block AS line ON task.joined = 1 AND line.id = task.line_block
             WHERE task_fts MATCH ?1 AND task.deleted_at IS NULL
             ORDER BY score, task_fts.rowid LIMIT ?2",
        )?;
        let mut rows = tasks.query(params![
            query.every(),
            i64::try_from(limit).unwrap_or(i64::MAX)
        ])?;
        // A joined task's title is its line's text, so a Space hit on that
        // line already shows it, and opening it lands on the line.
        let shown: HashSet<i64> = candidates
            .iter()
            .filter(|c| matches!(c.source, Source::Block(_)))
            .map(|c| c.rowid)
            .collect();
        while let Some(row) = rows.next()? {
            if row
                .get::<_, Option<i64>>(3)?
                .is_some_and(|line| shown.contains(&line))
            {
                continue;
            }
            candidates.push(Candidate {
                source: Source::Task(id(row, 0)?),
                rowid: row.get(1)?,
                words: of,
                score: row.get(2)?,
            });
        }
    }
    relative_scores(&mut candidates);
    candidates.sort_by(|a, b| a.before(b, of));
    let mut block_id = conn.prepare_cached("SELECT id FROM block WHERE rowid = ?1")?;
    let mut page_of = conn.prepare_cached("SELECT page FROM pdf_page WHERE rowid = ?1")?;
    candidates
        .into_iter()
        .take(limit)
        .map(|c| {
            let snippet = snippet(conn, query, &c)?;
            Ok(match c.source {
                Source::SpaceTitle(space) => Hit::Space {
                    space,
                    at: HitAt::Title,
                    snippet,
                },
                Source::Block(space) => Hit::Space {
                    space,
                    at: HitAt::Block(block_id.query_row([c.rowid], |row| id(row, 0))?),
                    snippet,
                },
                Source::PdfPage(space) => Hit::Space {
                    space,
                    at: HitAt::Page(page_of.query_row([c.rowid], |row| row.get(0))?),
                    snippet,
                },
                Source::Task(task) => Hit::Task { task, snippet },
            })
        })
        .collect()
}

/// The page of each active PDF note that holds every word and best, for
/// each PDF that `found` doesn't already hold at its title or a block.
fn pdf_pages(
    conn: &Connection,
    query: &Words,
    tags: Option<&str>,
    found: &mut Vec<Candidate>,
) -> rusqlite::Result<()> {
    let of = query.words.len();
    let shown: HashSet<SpaceId> = found
        .iter()
        .filter_map(|c| match c.source {
            Source::SpaceTitle(space) | Source::Block(space) | Source::PdfPage(space) => {
                Some(space)
            }
            Source::Task(_) => None,
        })
        .collect();
    let mut best: HashMap<SpaceId, Candidate> = HashMap::new();
    let mut pages = conn.prepare_cached(&format!(
        "SELECT pdf_page.space, pdf_fts.rowid, bm25(pdf_fts)
         FROM pdf_fts
         JOIN pdf_page ON pdf_page.rowid = pdf_fts.rowid
         JOIN space ON space.id = pdf_page.space
         WHERE pdf_fts MATCH ?1 AND space.trashed_at IS NULL AND {}",
        carries("space.id", "?2")
    ))?;
    let mut rows = pages.query(params![query.every(), tags])?;
    while let Some(row) = rows.next()? {
        let space = id(row, 0)?;
        if shown.contains(&space) {
            continue;
        }
        let candidate = Candidate {
            source: Source::PdfPage(space),
            rowid: row.get(1)?,
            words: of,
            score: row.get(2)?,
        };
        match best.get(&space) {
            Some(kept) if candidate.before(kept, of).is_ge() => {}
            _ => {
                best.insert(space, candidate);
            }
        }
    }
    found.extend(best.into_values());
    Ok(())
}

/// A Space title that holds at least one word.
struct Title {
    rowid: i64,
    held: Vec<bool>,
    score: f64,
}

impl Title {
    fn words(&self) -> usize {
        self.held.iter().filter(|&&held| held).count()
    }
}

/// A Space that holds every word, before its blocks are ranked.
struct Matched {
    space: SpaceId,
    /// The most words its title or any one block holds.
    most: usize,
    /// Its title, when the title holds `most` words.
    title: Option<Title>,
    /// Its blocks that hold `most` words, by rowid. Empty when the title
    /// holds every word, since the title then wins.
    blocks: Vec<i64>,
}

/// Each Space that holds every word somewhere, at its best title or block
/// by `Candidate::before`, leaving out Spaces that `limit` others outrank.
/// Titles that hold every word outrank any block, and a block that holds
/// every word outranks words spread over a Space, so each kind of match is
/// looked for only when the ones above it leave room.
fn spaces(
    conn: &Connection,
    query: &Words,
    tags: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Vec<Candidate>> {
    let of = query.words.len();
    let titles = titles(conn, query, tags)?;
    let mut found: Vec<Candidate> = titles
        .iter()
        .filter(|(_, title)| title.words() == of)
        .map(|(&space, title)| Candidate {
            source: Source::SpaceTitle(space),
            rowid: title.rowid,
            words: of,
            score: title.score,
        })
        .collect();
    if found.len() >= limit {
        return Ok(found);
    }
    let whole_title = |space: &SpaceId| titles.get(space).is_some_and(|t| t.words() == of);
    let mut in_one_block: HashMap<SpaceId, Candidate> = HashMap::new();
    let mut in_blocks = conn.prepare_cached(&format!(
        "SELECT block.space, block_fts.rowid, bm25(block_fts)
         FROM block_fts
         JOIN block ON block.rowid = block_fts.rowid
         JOIN space ON space.id = block.space
         WHERE block_fts MATCH ?1 AND space.trashed_at IS NULL AND {}",
        carries("space.id", "?2")
    ))?;
    let mut rows = in_blocks.query_map(params![query.every(), tags], |row| {
        Ok(Candidate {
            source: Source::Block(id(row, 0)?),
            rowid: row.get(1)?,
            words: of,
            score: row.get(2)?,
        })
    })?;
    while let Some(candidate) = rows.next().transpose()? {
        let Source::Block(space) = candidate.source else {
            unreachable!("the query reads blocks");
        };
        if whole_title(&space) {
            continue;
        }
        match in_one_block.get(&space) {
            Some(kept) if candidate.before(kept, of).is_ge() => {}
            _ => {
                in_one_block.insert(space, candidate);
            }
        }
    }
    if found.len() + in_one_block.len() >= limit {
        found.extend(in_one_block.into_values());
        return Ok(found);
    }
    spread(conn, query, tags, limit, titles)
}

/// Each Space title that holds at least one word.
fn titles(
    conn: &Connection,
    query: &Words,
    tags: Option<&str>,
) -> rusqlite::Result<HashMap<SpaceId, Title>> {
    let of = query.words.len();
    let mut titles: HashMap<SpaceId, Title> = HashMap::new();
    let mut find = conn.prepare_cached(&format!(
        "SELECT space.id, space_fts.rowid, bm25(space_fts)
         FROM space_fts JOIN space ON space.rowid = space_fts.rowid
         WHERE space_fts MATCH ?1 AND space.trashed_at IS NULL AND {}",
        carries("space.id", "?2")
    ))?;
    for (word, phrase) in query.words.iter().enumerate() {
        let mut rows = find.query(params![phrase, tags])?;
        while let Some(row) = rows.next()? {
            let title = titles.entry(id(row, 0)?).or_insert(Title {
                rowid: row.get(1)?,
                held: vec![false; of],
                score: 0.0,
            });
            title.held[word] = true;
            title.score += row.get::<_, f64>(2)?;
        }
    }
    Ok(titles)
}

/// `spaces` for when too few Spaces hold every word in their title or in
/// one block, so Spaces whose title and blocks hold the words between them
/// can be shown.
///
/// Ranking every block that holds any word costs a bm25 and a join for
/// each, and a common word is in most blocks. So the words' blocks are
/// found by rowid alone, one scan of `block_by_space` sorts them into
/// Spaces, and bm25 runs only on the blocks that can be a shown Space's
/// best: those that hold as many words as any block or title of that Space.
fn spread(
    conn: &Connection,
    query: &Words,
    tags: Option<&str>,
    limit: usize,
    mut titles: HashMap<SpaceId, Title>,
) -> rusqlite::Result<Vec<Candidate>> {
    let of = query.words.len();
    let mut blocks_of_word: Vec<HashSet<i64>> = Vec::with_capacity(of);
    let mut find_blocks =
        conn.prepare_cached("SELECT rowid FROM block_fts WHERE block_fts MATCH ?1")?;
    for (word, phrase) in query.words.iter().enumerate() {
        let blocks = find_blocks
            .query_map([phrase], |row| row.get(0))?
            .collect::<rusqlite::Result<HashSet<i64>>>()?;
        if blocks.is_empty() && !titles.values().any(|title| title.held[word]) {
            return Ok(vec![]);
        }
        blocks_of_word.push(blocks);
    }

    let trashed = conn
        .prepare_cached("SELECT id FROM space WHERE trashed_at IS NOT NULL")?
        .query_map([], |row| id(row, 0))?
        .collect::<rusqlite::Result<HashSet<SpaceId>>>()?;
    let mut matched: Vec<Matched> = vec![];
    let mut settle =
        |space: SpaceId, held: &mut [bool], rows: &[(i64, usize)], title: Option<Title>| {
            if let Some(title) = &title {
                for (held, by_title) in held.iter_mut().zip(&title.held) {
                    *held |= by_title;
                }
            }
            let holds_all = held.iter().all(|&held| held);
            held.fill(false);
            if trashed.contains(&space) || !holds_all {
                return;
            }
            let title_words = title.as_ref().map_or(0, Title::words);
            let most = rows
                .iter()
                .map(|&(_, words)| words)
                .max()
                .unwrap_or(0)
                .max(title_words);
            matched.push(Matched {
                space,
                most,
                title: title.filter(|_| title_words == most),
                blocks: if title_words == of {
                    vec![]
                } else {
                    rows.iter()
                        .filter(|&&(_, words)| words == most)
                        .map(|&(rowid, _)| rowid)
                        .collect()
                },
            });
        };
    let mut scan = conn.prepare_cached(&format!(
        "SELECT space, rowid FROM block WHERE {} ORDER BY space, ord",
        carries("space", "?1")
    ))?;
    let mut rows = scan.query([tags])?;
    let mut group: Option<SpaceId> = None;
    let mut held = vec![false; of];
    let mut holding: Vec<(i64, usize)> = vec![];
    while let Some(row) = rows.next()? {
        let space = id(row, 0)?;
        if group != Some(space)
            && let Some(done) = group.replace(space)
        {
            settle(done, &mut held, &holding, titles.remove(&done));
            holding.clear();
        }
        let rowid: i64 = row.get(1)?;
        let mut words = 0;
        for (word, blocks) in blocks_of_word.iter().enumerate() {
            if blocks.contains(&rowid) {
                held[word] = true;
                words += 1;
            }
        }
        if words > 0 {
            holding.push((rowid, words));
        }
    }
    if let Some(done) = group {
        settle(done, &mut held, &holding, titles.remove(&done));
    }
    // Spaces with no block, such as an empty canvas.
    for (space, title) in titles.drain() {
        settle(space, &mut held, &[], Some(title));
    }

    // Keep whole levels, best first, until they hold `limit` Spaces.
    let level = |m: &Matched| (!(m.most == of && m.title.is_some()), of - m.most);
    matched.sort_by_key(level);
    let mut kept = 0;
    while kept < matched.len()
        && (kept < limit || (kept > 0 && level(&matched[kept]) == level(&matched[kept - 1])))
    {
        kept += 1;
    }
    matched.truncate(kept);

    let rowids: Vec<String> = matched
        .iter()
        .flat_map(|m| &m.blocks)
        .map(i64::to_string)
        .collect();
    // `+rowid` keeps the list out of FTS5, which would run the whole query
    // again for each rowid. As a filter, it limits bm25 to the listed rows.
    let scores = if rowids.is_empty() {
        HashMap::new()
    } else {
        conn.prepare_cached(
            "SELECT rowid, bm25(block_fts) FROM block_fts
             WHERE block_fts MATCH ?1 AND +rowid IN (SELECT value FROM json_each(?2))",
        )?
        .query_map(
            params![query.any(), format!("[{}]", rowids.join(","))],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<rusqlite::Result<HashMap<i64, f64>>>()?
    };
    Ok(matched
        .into_iter()
        .filter_map(|m| {
            let title = m.title.map(|title| Candidate {
                source: Source::SpaceTitle(m.space),
                rowid: title.rowid,
                words: m.most,
                score: title.score,
            });
            let blocks = m.blocks.iter().filter_map(|&rowid| {
                Some(Candidate {
                    source: Source::Block(m.space),
                    rowid,
                    words: m.most,
                    score: *scores.get(&rowid)?,
                })
            });
            title
                .into_iter()
                .chain(blocks)
                .min_by(|a, b| a.before(b, of))
        })
        .collect())
}

fn id<K>(row: &Row, column: usize) -> rusqlite::Result<Id<K>> {
    let raw = row.get_ref(column)?.as_blob().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Blob,
            Box::new(error),
        )
    })?;
    Id::from_bytes(raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Blob,
            format!("{raw:02x?} is not 16 bytes").into(),
        )
    })
}

fn snippet(conn: &Connection, query: &Words, candidate: &Candidate) -> rusqlite::Result<Snippet> {
    let index = candidate.source.index();
    let column = match candidate.source {
        Source::Block { .. } | Source::PdfPage(_) => "text",
        Source::SpaceTitle(_) | Source::Task(_) => "title",
    };
    let any = query.any();
    let (marked, text) = mark(conn, index, column, &any, candidate.rowid, (OPEN, CLOSE))?;
    remarked(
        conn,
        (index, column, &any, candidate.rowid),
        marked,
        text.as_deref().unwrap_or(""),
    )
}

/// `index`'s snippet of row `rowid` for the words `any`, marked with
/// `marks`, and the `column` it comes from.
fn mark(
    conn: &Connection,
    index: &str,
    column: &str,
    any: &str,
    rowid: i64,
    (open, close): (char, char),
) -> rusqlite::Result<(String, Option<String>)> {
    conn.prepare_cached(&format!(
        "SELECT snippet({index}, 0, ?3, ?4, '…', ?5), {index}.{column}
         FROM {index} WHERE {index} MATCH ?1 AND rowid = ?2"
    ))?
    .query_row(
        params![
            any,
            rowid,
            open.to_string(),
            close.to_string(),
            SNIPPET_TOKENS
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

/// The runs of `marked`, a snippet made with `OPEN` and `CLOSE` from
/// `source`. When `source` holds those itself, the snippet is made again
/// with marks it doesn't hold, so its own characters show.
fn remarked(
    conn: &Connection,
    (index, column, any, rowid): (&str, &str, &str, i64),
    marked: String,
    source: &str,
) -> rusqlite::Result<Snippet> {
    Ok(match free_marks(source) {
        Some((OPEN, CLOSE)) => runs(&marked, Some((OPEN, CLOSE))),
        Some(marks) => runs(
            &mark(conn, index, column, any, rowid, marks)?.0,
            Some(marks),
        ),
        None => runs(&marked, None),
    })
}

/// Turns FTS5's marked snippet into runs on one line: each stretch of
/// white space, line breaks included, becomes one space. `marks` are the
/// characters it was marked with, or `None` when its text holds every pair
/// and the snippet goes unmarked.
fn runs(marked: &str, marks: Option<(char, char)>) -> Snippet {
    let (open, close, marks_are_text) = match marks {
        Some((open, close)) => (open, close, false),
        None => (OPEN, CLOSE, true),
    };
    let mut runs: Vec<Run> = vec![];
    let mut matched = false;
    let mut text = String::new();
    let flush = |text: &mut String, matched: bool, runs: &mut Vec<Run>| {
        if text.is_empty() {
            return;
        }
        match runs.last_mut() {
            Some(last) if last.matched == matched => last.text.push_str(text),
            _ => runs.push(Run {
                text: text.clone(),
                matched,
            }),
        }
        text.clear();
    };
    let mut space = false;
    for c in marked.trim().chars() {
        match c {
            c if (c == open || c == close) && marks_are_text => {}
            c if c == open || c == close => {
                if space {
                    text.push(' ');
                    space = false;
                }
                flush(&mut text, matched, &mut runs);
                matched = c == open;
            }
            c if c.is_whitespace() => space = true,
            c => {
                if space {
                    text.push(' ');
                    space = false;
                }
                text.push(c);
            }
        }
    }
    flush(&mut text, matched, &mut runs);
    Snippet { runs }
}
