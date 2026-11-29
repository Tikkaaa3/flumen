//! What the companion's bar saves: a thought, a checklist, a list, code,
//! or flashcards, written as the editor's own blocks into a new scratch
//! note or at the end of a note the bar names.

use super::{Change, Library, Loaded, Persist, changes, touch};
use crate::code_lang::CodeLang;
use crate::document::{BlockKind, Copied, Document, Selected, Selection, Tx};
use crate::edit::Class;
use crate::id::SpaceId;
use crate::review::Review;
use crate::space::{Layout, Space};
use crate::time::Timestamp;

/// One capture from the bar, in the type it was typed as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Quick {
    /// A paragraph per line that isn't blank.
    Note(String),
    /// An unchecked item per line that isn't blank.
    Checklist(Vec<String>),
    /// A bulleted item per line that isn't blank.
    List(Vec<String>),
    /// One code block, each line kept as typed, spaces and tabs included.
    /// Only blank lines before the first line and after the last go.
    Code(String),
    /// Cards as (question, answer). A card with only one side keeps it.
    Cards(Vec<(String, String)>),
}

/// Where a capture lands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuickTo {
    /// A new note page tagged scratch, named after its first line.
    NewNote,
    /// After everything already in this note page or note space.
    End(SpaceId),
}

/// Why a capture went nowhere. Nothing changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuickRefused {
    /// The note's document isn't in memory. The caller loads it and asks
    /// again.
    NeedsDocument(SpaceId),
    /// The note is gone, in the Trash, or a PDF.
    NoNote,
}

/// A line with every control character a space, without what trails it.
fn flat(line: &str) -> String {
    line.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// A plain note's lines as they are kept: tabs stay, other control
/// characters become spaces, and a blank line between two lines stays as
/// an empty paragraph; blank lines at either end go.
fn note_lines(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let rows: Vec<String> = text
        .split('\n')
        .map(|row| {
            row.chars()
                .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    let first = rows.iter().position(|row| !row.trim().is_empty());
    let last = rows.iter().rposition(|row| !row.trim().is_empty());
    match (first, last) {
        (Some(first), Some(last)) => rows[first..=last]
            .iter()
            .map(|row| {
                if row.trim().is_empty() {
                    String::new()
                } else {
                    row.clone()
                }
            })
            .collect(),
        _ => vec![],
    }
}

/// Code as it is kept: `\r\n` and `\r` become `\n`, tabs and spaces stay,
/// other control characters go, and so do blank lines at either end.
pub fn code_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let kept: String = text
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect();
    let rows: Vec<&str> = kept.split('\n').collect();
    let first = rows.iter().position(|row| !row.trim().is_empty());
    let last = rows.iter().rposition(|row| !row.trim().is_empty());
    match (first, last) {
        (Some(first), Some(last)) => rows[first..=last].join("\n"),
        _ => String::new(),
    }
}

impl Quick {
    /// The blocks this capture becomes, empty when it holds nothing to
    /// keep.
    fn copies(&self, now: Timestamp) -> Vec<Copied> {
        let each = |items: &[String], kind: BlockKind| -> Vec<Copied> {
            items
                .iter()
                .map(|item| flat(item).trim().to_owned())
                .filter(|item| !item.is_empty())
                .map(|item| Copied::plain(kind, item, now))
                .collect()
        };
        match self {
            Quick::Note(text) => note_lines(text)
                .into_iter()
                .map(|line| Copied::paragraph(line, now))
                .collect(),
            Quick::Checklist(items) => each(items, BlockKind::Check { done: false }),
            Quick::List(items) => each(items, BlockKind::Bulleted),
            Quick::Code(text) => {
                let code = code_text(text);
                if code.is_empty() {
                    vec![]
                } else {
                    vec![Copied::plain(BlockKind::Code(CodeLang::Plain), code, now)]
                }
            }
            Quick::Cards(cards) => cards
                .iter()
                .filter_map(|(question, answer)| {
                    let question = flat(question).trim().to_owned();
                    let answer = code_text(answer);
                    let answer = answer.trim();
                    if question.is_empty() && answer.is_empty() {
                        return None;
                    }
                    let text = if answer.is_empty() {
                        question
                    } else {
                        format!("{question}\n{answer}")
                    };
                    Some(Copied::plain(BlockKind::Card, text, now))
                })
                .collect(),
        }
    }

    /// Whether saving it would keep nothing.
    pub fn is_blank(&self) -> bool {
        self.copies(Timestamp::from_millis(0)).is_empty()
    }
}

impl<P: Persist> Library<P> {
    /// Saves a capture from the bar. `Ok(None)`, with nothing changed, when
    /// it holds nothing to keep; otherwise the note it is in now. A new
    /// note joins the session while one runs, as a scratch note from the
    /// bar always has. Blocks already in a named note stay as they were:
    /// the capture goes after them, filling only an empty last line. The
    /// store is asked to commit at once.
    pub fn save_quick(
        &mut self,
        quick: &Quick,
        to: QuickTo,
        now: Timestamp,
    ) -> Result<Option<SpaceId>, QuickRefused> {
        let copies = quick.copies(now);
        if copies.is_empty() {
            return Ok(None);
        }
        let id = match to {
            QuickTo::NewNote => self.new_quick_note(copies, now),
            QuickTo::End(id) => self.append_quick(id, copies, now)?,
        };
        self.sink.commit_now();
        Ok(Some(id))
    }

    fn new_quick_note(&mut self, copies: Vec<Copied>, now: Timestamp) -> SpaceId {
        let space = Space::new(Layout::Pages, now);
        let id = space.id();
        self.spaces.insert(id, space.clone());
        let mut batch = vec![Change::Space(space)];
        let Library {
            spaces,
            documents,
            tasks,
            ..
        } = self;
        let loaded = documents
            .entry(id)
            .or_insert_with(|| Loaded::new(Document::new(id, Layout::Pages)));
        let mut tx = Tx::new(&mut loaded.document, now);
        tx.append_filling(copies);
        let records = tx.finish();
        batch.extend(changes(&loaded.document, &records, tasks, now));
        super::notes::retitle(spaces, &loaded.document, &mut batch);
        let end = loaded
            .document
            .end()
            .map_or(Selected::Nothing, |at| Selected::Text(Selection::caret(at)));
        loaded.history.record(
            &loaded.document,
            records,
            Selected::Nothing,
            end,
            Class::Standalone,
            now,
        );
        self.tag_scratch(id, now, batch);
        let _ = self.join_session(id, now);
        id
    }

    fn append_quick(
        &mut self,
        id: SpaceId,
        copies: Vec<Copied>,
        now: Timestamp,
    ) -> Result<SpaceId, QuickRefused> {
        let Some(space) = self.spaces.get(&id) else {
            return Err(QuickRefused::NoNote);
        };
        if !space.is_active() || space.is_inbox() || space.layout() == Layout::Pdf {
            return Err(QuickRefused::NoNote);
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let Some(loaded) = documents.get_mut(&id) else {
            return Err(QuickRefused::NeedsDocument(id));
        };
        let origin = match loaded.document.layout() {
            Layout::Pages => None,
            Layout::Pdf => return Err(QuickRefused::NoNote),
            Layout::Canvas => Some(
                Some(loaded.document.beside_everything())
                    .filter(|origin| origin.iter().all(|v| v.is_finite()))
                    .ok_or(QuickRefused::NoNote)?,
            ),
        };
        let mut tx = Tx::new(&mut loaded.document, now);
        match origin {
            None => {
                tx.append_filling(copies);
            }
            Some(origin) => tx.add_box_of(origin, copies),
        }
        let records = tx.finish();
        let mut batch = changes(&loaded.document, &records, tasks, now);
        touch(spaces, id, now, &mut batch);
        super::notes::retitle(spaces, &loaded.document, &mut batch);
        sink.persist(batch);
        loaded.history.record(
            &loaded.document,
            records,
            Selected::Nothing,
            Selected::Nothing,
            Class::Standalone,
            now,
        );
        self.follow_titles(vec![id], now);
        Ok(id)
    }

    /// How many cards a review of the note would take, `None` while its
    /// document isn't in memory.
    pub fn card_count(&self, id: SpaceId) -> Option<usize> {
        self.document(id).map(|doc| Review::cards(doc).count())
    }

    /// The notes the bar offers to save into: note pages and note spaces,
    /// not in the Trash, the one opened last first.
    pub fn quick_targets(&self, query: &str) -> Vec<&Space> {
        let query = query.trim().to_lowercase();
        let mut notes: Vec<&Space> = self
            .spaces
            .values()
            .filter(|space| {
                space.is_active()
                    && !space.is_inbox()
                    && space.layout() != Layout::Pdf
                    // An untitled note is offered too, by the name the bar
                    // gives it.
                    && (query.is_empty()
                        || space
                            .title()
                            .map_or("untitled".to_owned(), |title| title.as_str().to_lowercase())
                            .contains(&query))
            })
            .collect();
        notes.sort_by_key(|space| std::cmp::Reverse((space.last_used(), space.id())));
        notes
    }
}
