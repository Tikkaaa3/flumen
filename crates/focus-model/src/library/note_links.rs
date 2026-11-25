//! Links between notes: which notes link to a note, for its **Linked from**,
//! and link text that follows the title of the note it names.
//!
//! A note link is a link mark whose target is `LinkTarget::Note`. Its text
//! is ordinary block text, the note's title when the link was made, so the
//! caret, search, the find bar, and export need nothing of their own. When
//! a note's title changes, every link to it whose text is still the old
//! title takes the new one, as one undo step in each note that links to
//! it. A link whose text was changed by hand is an alias and keeps it.
//!
//! The store keeps an index of which blocks link to which note, so a note
//! not yet read still counts in **Linked from**. A loaded document is its
//! own truth: its links are read from its blocks.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{Library, Loaded, Persist, changes, notes, pdfs, prune_card_study};
use crate::document::{Selected, Tx};
use crate::edit::Class;
use crate::id::{BlockId, SpaceId};
use crate::marks::LinkTarget;
use crate::space::{Layout, Space, Title};
use crate::time::Timestamp;

/// A line that links to a note, as the store keeps it, so **Linked from**
/// counts a note whose document isn't read yet.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StoredNoteLink {
    /// The note the line links to.
    pub target: SpaceId,
    /// The note the line is in.
    pub space: SpaceId,
    pub block: BlockId,
    /// The line's text.
    pub line: String,
}

/// A note that links to another, for its **Linked from**: the first line
/// in it that holds a link there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinkedFrom {
    pub space: SpaceId,
    pub block: BlockId,
    pub line: String,
}

/// What a note link shows by the state of the note it names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoteLinkState {
    /// The note is there, and the link opens it.
    Live,
    /// The note is in the Trash; opening the link offers to restore it.
    Trashed,
    /// The note was deleted for good; the link keeps its last title, struck
    /// through.
    Gone,
}

/// The title a note link to `space` shows: its title, or "Untitled".
pub fn link_title(space: &Space) -> String {
    space
        .title()
        .map_or_else(|| "Untitled".to_owned(), |title| title.as_str().to_owned())
}

#[derive(Default)]
pub(super) struct NoteLinks {
    /// What the store said links, by the note the lines are in. Only read
    /// for a note whose document isn't in memory.
    stored: HashMap<SpaceId, Vec<StoredNoteLink>>,
    /// The title each note's links were last given.
    titles: HashMap<SpaceId, String>,
    /// For a note whose document isn't in memory: the titles its links to
    /// each note may still show, which it takes the new title for when it
    /// loads.
    stale: HashMap<SpaceId, BTreeMap<SpaceId, BTreeSet<String>>>,
}

impl NoteLinks {
    pub(super) fn new<'a>(
        stored: Vec<StoredNoteLink>,
        spaces: impl Iterator<Item = &'a Space>,
    ) -> NoteLinks {
        let mut by_space: HashMap<SpaceId, Vec<StoredNoteLink>> = HashMap::new();
        for link in stored {
            by_space.entry(link.space).or_default().push(link);
        }
        NoteLinks {
            stored: by_space,
            titles: spaces
                .map(|space| (space.id(), link_title(space)))
                .collect(),
            stale: HashMap::new(),
        }
    }
}

impl<P: Persist> Library<P> {
    /// The notes that link to `target`, without `target` itself and without
    /// notes in the Trash, by title. Each comes with the first line in it
    /// that holds a link to `target`.
    pub fn linked_from(&self, target: SpaceId) -> Vec<LinkedFrom> {
        let mut found: Vec<LinkedFrom> = vec![];
        let counts = |space: SpaceId| {
            space != target && self.spaces.get(&space).is_some_and(Space::is_active)
        };
        for (space, loaded) in &self.documents {
            if !counts(*space) {
                continue;
            }
            let first = loaded.document.iter().find(|(block, _)| {
                block
                    .marks()
                    .links()
                    .iter()
                    .any(|link| link.target == LinkTarget::Note(target))
            });
            if let Some((block, _)) = first {
                found.push(LinkedFrom {
                    space: *space,
                    block: block.id(),
                    line: block.text().to_owned(),
                });
            }
        }
        for (space, lines) in &self.note_links.stored {
            if self.documents.contains_key(space) || !counts(*space) {
                continue;
            }
            if let Some(line) = lines.iter().find(|line| line.target == target) {
                found.push(LinkedFrom {
                    space: *space,
                    block: line.block,
                    line: line.line.clone(),
                });
            }
        }
        found.sort_by_cached_key(|from| {
            let title = self.spaces.get(&from.space).map(link_title);
            (title.map(|t| t.to_lowercase()), from.space)
        });
        found
    }

    /// What a link to `target` shows: live, in the Trash, or gone.
    pub fn note_link_state(&self, target: SpaceId) -> NoteLinkState {
        match self.spaces.get(&target) {
            Some(space) if space.is_active() => NoteLinkState::Live,
            Some(_) => NoteLinkState::Trashed,
            None => NoteLinkState::Gone,
        }
    }

    /// The notes whose documents aren't in memory and hold links that wait
    /// for a new title. The app loads them, and each takes it as it loads.
    pub fn notes_to_relabel(&self) -> Vec<SpaceId> {
        let mut out: Vec<SpaceId> = self
            .note_links
            .stale
            .keys()
            .filter(|space| self.spaces.contains_key(space) && !self.documents.contains_key(space))
            .copied()
            .collect();
        out.sort();
        out
    }

    /// Makes an empty note page named `name` without opening it, for a
    /// link to a note that isn't there yet. `None` when `name` is blank.
    pub fn create_named_page(&mut self, name: &str, now: Timestamp) -> Option<SpaceId> {
        let title = Title::parse(name)?;
        let mut space = Space::new(Layout::Pages, now);
        space.set_title(Some(title), now);
        space.set_auto_title(false);
        let id = space.id();
        self.spaces.insert(id, space.clone());
        self.documents.insert(
            id,
            Loaded::new(crate::document::Document::new(id, Layout::Pages)),
        );
        self.commit(vec![crate::library::Change::Space(space)]);
        Some(id)
    }

    /// Keeps the links to each of `ids` showing its title: when a title
    /// changed since its links were last given one, every link to it whose
    /// text is still the old title takes the new one. A note whose document
    /// isn't in memory takes it when it loads.
    pub(super) fn follow_titles(&mut self, ids: Vec<SpaceId>, now: Timestamp) {
        let mut queue = ids;
        // A relabel can change a first line, and so the title, of a note
        // that follows its first line. Each title changes at most once a
        // turn, so this ends.
        let mut seen: BTreeSet<SpaceId> = BTreeSet::new();
        while let Some(target) = queue.pop() {
            let Some(space) = self.spaces.get(&target) else {
                continue;
            };
            let title = link_title(space);
            let old = match self.note_links.titles.insert(target, title.clone()) {
                Some(old) if old != title => old,
                _ => continue,
            };
            if !seen.insert(target) {
                continue;
            }
            queue.extend(self.relabel(target, &old, now));
        }
    }

    /// Gives each link to `target` whose text is `old` its title now, in
    /// every note in memory, one undo step and one batch in each, and marks
    /// the notes not in memory to take it when they load. Returns the
    /// notes whose own title that changed.
    fn relabel(&mut self, target: SpaceId, old: &str, now: Timestamp) -> Vec<SpaceId> {
        let waiting: Vec<SpaceId> = self
            .note_links
            .stored
            .iter()
            .filter(|(space, lines)| {
                !self.documents.contains_key(space) && lines.iter().any(|l| l.target == target)
            })
            .map(|(space, _)| *space)
            .collect();
        for space in waiting {
            self.note_links
                .stale
                .entry(space)
                .or_default()
                .entry(target)
                .or_default()
                .insert(old.to_owned());
        }
        let loaded: Vec<SpaceId> = self.documents.keys().copied().collect();
        let mut retitled = vec![];
        for space in loaded {
            let olds = BTreeSet::from([old.to_owned()]);
            if self.relabel_in(space, &BTreeMap::from([(target, olds)]), now) {
                retitled.push(space);
            }
        }
        retitled
    }

    /// In `space`'s document, gives each link to a note in `olds` whose
    /// text is one of its old titles that note's title now, as one undo
    /// step. Returns whether that changed `space`'s own title.
    fn relabel_in(
        &mut self,
        space: SpaceId,
        olds: &BTreeMap<SpaceId, BTreeSet<String>>,
        now: Timestamp,
    ) -> bool {
        let titles: BTreeMap<SpaceId, String> = olds
            .keys()
            .filter_map(|id| Some((*id, link_title(self.spaces.get(id)?))))
            .collect();
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            pdfs,
            pdf_marks,
            card_study,
            ..
        } = self;
        let Some(Loaded { document, history }) = documents.get_mut(&space) else {
            return false;
        };
        // Each link to rename, by block, last first so earlier offsets hold.
        let mut renames: Vec<(BlockId, u32, u32, SpaceId)> = vec![];
        for (block, _) in document.iter() {
            for link in block.marks().links().iter().rev() {
                let Some(to) = link.target.note() else {
                    continue;
                };
                let (Some(was), Some(now_title)) = (olds.get(&to), titles.get(&to)) else {
                    continue;
                };
                let text = &block.text()[link.start as usize..link.end as usize];
                if was.contains(text) && text != now_title {
                    renames.push((block.id(), link.start, link.end, to));
                }
            }
        }
        if renames.is_empty() {
            return false;
        }
        let before = spaces.get(&space).map(link_title);
        let mut tx = Tx::new(document, now);
        for (block, start, end, to) in renames {
            let ix = tx.ix(block);
            let title = &titles[&to];
            let set = tx.block(ix).marks().inherited_at(end);
            tx.insert_text(ix, end, title, set);
            tx.remove_text(ix, start..end);
            let len = title.len() as u32;
            tx.set_link(ix, start..start + len, Some(LinkTarget::Note(to)));
        }
        let records = tx.finish();
        if records.is_empty() {
            return false;
        }
        let mut batch = changes(document, &records, tasks, now);
        prune_card_study(document, &records, card_study, &mut batch);
        notes::retitle(spaces, document, &mut batch);
        pdfs::mark_behind(pdfs, pdf_marks, &mut batch);
        sink.persist(batch);
        history.record(
            document,
            records,
            Selected::Nothing,
            Selected::Nothing,
            Class::Relabel,
            now,
        );
        spaces.get(&space).map(link_title) != before
    }

    /// A document that just loaded takes the titles its links waited for.
    pub(super) fn relabel_loaded(&mut self, space: SpaceId, now: Timestamp) {
        if let Some(olds) = self.note_links.stale.remove(&space)
            && self.relabel_in(space, &olds, now)
        {
            self.follow_titles(vec![space], now);
        }
    }

    /// Forgets what the store said of a note removed for good.
    pub(super) fn forget_note_links(&mut self, space: SpaceId) {
        self.note_links.stored.remove(&space);
        self.note_links.stale.remove(&space);
    }
}

/// The notes a `[[Title]]` may name, for an import.
#[derive(Default)]
pub(crate) struct NoteNames {
    /// Names that win first: the text of links a note already holds, so a
    /// note that goes out as Markdown and comes back keeps its links.
    held: Vec<(String, SpaceId)>,
    /// Each titled note's title, when it was made, and its id.
    titled: Vec<(String, Timestamp, SpaceId)>,
}

impl NoteNames {
    /// The titles of `notes`. An untitled note has no name to find it by.
    pub(crate) fn of<'a>(notes: impl Iterator<Item = &'a Space>) -> NoteNames {
        NoteNames {
            held: vec![],
            titled: notes
                .filter_map(|space| {
                    let title = space.title()?.as_str().to_owned();
                    Some((title, space.created_at(), space.id()))
                })
                .collect(),
        }
    }

    /// The same, with the links `document` already holds named by their
    /// text.
    pub(crate) fn holding(mut self, document: &crate::document::Document) -> NoteNames {
        for (block, _) in document.iter() {
            for link in block.marks().links() {
                if let Some(to) = link.target.note() {
                    let text = &block.text()[link.start as usize..link.end as usize];
                    self.held.push((text.trim().to_owned(), to));
                }
            }
        }
        self
    }

    /// The note `title` names: a link the note already holds by that text,
    /// else the note with exactly that title, else the one whose title is
    /// it but for case. Of two with one title, the older wins, so the same
    /// import always links the same note.
    pub(crate) fn find(&self, title: &str) -> Option<SpaceId> {
        if let Some((_, id)) = self.held.iter().find(|(text, _)| text == title) {
            return Some(*id);
        }
        let oldest = |same: &dyn Fn(&str) -> bool| {
            self.titled
                .iter()
                .filter(|(name, ..)| same(name))
                .min_by_key(|(_, created, id)| (*created, *id))
                .map(|(.., id)| *id)
        };
        let lower = title.to_lowercase();
        oldest(&|name| name == title).or_else(|| oldest(&|name| name.to_lowercase() == lower))
    }
}
