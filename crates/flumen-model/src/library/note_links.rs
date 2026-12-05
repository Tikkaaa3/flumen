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
use crate::id::{BlockId, FolderId, SpaceId};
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

#[derive(Default, Clone)]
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
            // A note card to `target` counts as a link to it.
            let first = loaded.document.iter().find(|(block, _)| {
                block.kind().card_target() == Some(target)
                    || block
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

    /// Whether `space` links to a note `named` picks, or holds a note card
    /// of one: its words may then hold that note's title. Read from its
    /// document when it's in memory, else from what the store said it
    /// links.
    pub fn links_to_any(&self, space: SpaceId, named: &dyn Fn(SpaceId) -> bool) -> bool {
        match self.documents.get(&space) {
            Some(loaded) => loaded.document.iter().any(|(block, _)| {
                block.kind().card_target().is_some_and(named)
                    || block.marks().links().iter().any(|link| match link.target {
                        LinkTarget::Note(target) => named(target),
                        _ => false,
                    })
            }),
            None => self
                .note_links
                .stored
                .get(&space)
                .is_some_and(|lines| lines.iter().any(|line| named(line.target))),
        }
    }

    /// `from`'s line for a reader who may not see the notes `hidden` names:
    /// a link to one reads as `hide_links` shows it. A line whose note
    /// isn't in memory keeps no links, only the notes its block links to,
    /// so each such note's title reads as "private note" wherever the line
    /// holds it.
    pub fn linked_line(&self, from: &LinkedFrom, hidden: crate::export::HiddenNotes<'_>) -> String {
        if let Some(block) = self
            .documents
            .get(&from.space)
            .and_then(|loaded| loaded.document.block(from.block))
        {
            return crate::export::hide_links(block.text(), block.marks(), hidden).into_owned();
        }
        let mut line = from.line.clone();
        let targets = self
            .note_links
            .stored
            .get(&from.space)
            .into_iter()
            .flatten()
            .filter(|stored| stored.block == from.block);
        for stored in targets {
            if let Some(title) = hidden(stored.target).filter(|t| !t.trim().is_empty()) {
                line = line.replace(title.trim(), crate::export::PRIVATE_LINK);
            }
        }
        line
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

    /// A task's title as a reader who may not see the notes `hidden` names
    /// reads it. A task that is a checklist line of a note has the line's
    /// text as its title, and a link in the line to such a note gives that
    /// note's title away: it reads as [`crate::export::PRIVATE_LINK`], as
    /// the note's own text does. From the line itself while its note is in
    /// memory and the line reads so, else by the titles of the hidden
    /// notes that note links, as the store keeps them.
    pub fn task_title_hiding(
        &self,
        task: &crate::task::Task,
        hidden: crate::export::HiddenNotes<'_>,
    ) -> String {
        let title = task.display_title();
        let Some(line) = task.line() else {
            return title.to_owned();
        };
        let doc = self.documents.get(&line.space()).map(|l| &l.document);
        if let Some(block) = doc.and_then(|doc| doc.block(line.block()))
            && block.text() == task.title()
        {
            return crate::export::hide_links(block.text(), block.marks(), hidden).into_owned();
        }
        let targets: BTreeSet<SpaceId> = match doc {
            Some(doc) => doc
                .iter()
                .flat_map(|(block, _)| {
                    block
                        .marks()
                        .links()
                        .iter()
                        .filter_map(|link| link.target.note())
                        .collect::<Vec<_>>()
                })
                .collect(),
            None => self
                .note_links
                .stored
                .get(&line.space())
                .into_iter()
                .flatten()
                .map(|link| link.target)
                .collect(),
        };
        let mut out = title.to_owned();
        for target in targets {
            if let Some(name) = hidden(target).filter(|name| !name.trim().is_empty()) {
                out = out.replace(name.trim(), crate::export::PRIVATE_LINK);
            }
        }
        out
    }

    /// `follow_titles` for every note whose title changed since its links
    /// were last given one, whatever changed it. The Local AI bridge runs
    /// it as each AI app's call ends, so every link a call's renames
    /// rewrite is rewritten inside that call, and none later, when the
    /// note is opened or starred. Returns whether any title moved on.
    pub fn follow_all_titles(&mut self, now: Timestamp) -> bool {
        let moved: Vec<SpaceId> = self
            .spaces
            .values()
            .filter(|space| {
                self.note_links
                    .titles
                    .get(&space.id())
                    .is_some_and(|title| *title != link_title(space))
            })
            .map(Space::id)
            .collect();
        let any = !moved.is_empty();
        self.follow_titles(moved, now);
        any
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
    /// step. Returns whether that changed `space`'s own title. A note
    /// Connect copies into AI apps takes the title's plain text only, as
    /// the user's typing there does, and a link there whose text is an old
    /// title's plain text follows too; one whose title has no plain text
    /// keeps the text it has.
    fn relabel_in(
        &mut self,
        space: SpaceId,
        olds: &BTreeMap<SpaceId, BTreeSet<String>>,
        now: Timestamp,
    ) -> bool {
        let plain = self.plain_notes.contains(&space);
        let shown = |title: String| match plain {
            true => crate::plain::plain_only(&title).trim().to_owned(),
            false => title,
        };
        let titles: BTreeMap<SpaceId, String> = olds
            .keys()
            .filter_map(|id| Some((*id, shown(link_title(self.spaces.get(id)?)))))
            .filter(|(_, title)| !title.is_empty())
            .collect();
        let olds: BTreeMap<SpaceId, BTreeSet<String>> = olds
            .iter()
            .map(|(id, was)| {
                let mut was = was.clone();
                was.extend(was.iter().map(|w| shown(w.clone())).collect::<Vec<_>>());
                (*id, was)
            })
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
        // A note card keeps the title it shows now, for when its note is
        // deleted for good.
        let cards: Vec<(BlockId, SpaceId)> = document
            .iter()
            .filter_map(|(block, _)| {
                let to = block.kind().card_target()?;
                let title = titles.get(&to)?;
                (block.card_title() != Some(title.as_str())).then_some((block.id(), to))
            })
            .collect();
        if renames.is_empty() && cards.is_empty() {
            return false;
        }
        let before = spaces.get(&space).map(link_title);
        let mut tx = Tx::new(document, now);
        for (block, to) in cards {
            let ix = tx.ix(block);
            tx.set_aside(ix, &titles[&to]);
        }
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

/// The notes a `[[Title]]` may name, for an import or an AI app's write.
#[derive(Default)]
pub(crate) struct NoteNames {
    /// Names that win first: the text of links a note already holds, so a
    /// note that goes out as Markdown and comes back keeps its links.
    held: Vec<(String, SpaceId)>,
    /// Each titled note.
    titled: Vec<Named>,
    /// For a note an AI app writes: the folders from the top down to the
    /// one it is in (empty at the top level). With it, a title names the
    /// nearest note, and `Folder/Title` a path.
    near: Option<Vec<FolderId>>,
    /// That folder's path key, which a `Folder/Title` path starts from.
    here_path: Option<String>,
}

/// A note a `[[Title]]` may name.
struct Named {
    /// Its title, empty for an untitled note found by its other names.
    title: String,
    /// Its other names, **Also called**, which a link finds it by after
    /// every title.
    names: Vec<String>,
    created: Timestamp,
    id: SpaceId,
    /// Its folders from the top down; empty at the top level, or when the
    /// names are an import's, which go by age alone.
    folders: Vec<FolderId>,
    /// Its path as `ai_resolve_note` matches it: each part trimmed and
    /// lower case, as `projects/orbit/roadmap`.
    path: String,
}

/// A note an AI app may link, for [`NoteNames::near`]: the note, its
/// folders from the top down, and its path key.
pub(crate) type NearNote<'a> = (&'a Space, Vec<FolderId>, String);

impl Named {
    /// `space` as a link may name it, `None` when it has neither a title
    /// nor another name to find it by.
    fn of(space: &Space, folders: Vec<FolderId>, path: String) -> Option<Named> {
        let names: Vec<String> = space
            .names()
            .iter()
            .map(|name| name.as_str().to_owned())
            .collect();
        let title = space.title().map(|title| title.as_str().to_owned());
        if title.is_none() && names.is_empty() {
            return None;
        }
        Some(Named {
            title: title.unwrap_or_default(),
            names,
            created: space.created_at(),
            id: space.id(),
            folders,
            path,
        })
    }
}

impl NoteNames {
    /// The titles and other names of `notes`. An untitled note with no
    /// other name has no name to find it by.
    pub(crate) fn of<'a>(notes: impl Iterator<Item = &'a Space>) -> NoteNames {
        NoteNames {
            held: vec![],
            titled: notes
                .filter_map(|space| Named::of(space, vec![], String::new()))
                .collect(),
            near: None,
            here_path: None,
        }
    }

    /// The notes an AI app may link from a note in the folder `here` (its
    /// folders from the top down, and that folder's path key): a title
    /// names the one nearest to it, and `Folder/Title` a path.
    pub(crate) fn near<'a>(
        notes: impl Iterator<Item = NearNote<'a>>,
        here: Vec<FolderId>,
        here_path: String,
    ) -> NoteNames {
        NoteNames {
            held: vec![],
            titled: notes
                .filter_map(|(space, folders, path)| Named::of(space, folders, path))
                .collect(),
            near: Some(here),
            here_path: Some(here_path),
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
    /// it but for case, else one of whose other names is it exactly, then
    /// but for case. For an import, of two with one title the older
    /// wins, so the same import always links the same note. For an AI
    /// app's write, a `Folder/Title` path is tried first, from the note's
    /// folder and then from the top, and of two with one title the nearer
    /// wins: one in the same folder, then in the closest folder above it,
    /// then in the closest other folder; the older when they are as near.
    pub(crate) fn find(&self, title: &str) -> Option<SpaceId> {
        self.find_titled(title).or_else(|| self.find_called(title))
    }

    /// [`find`](Self::find) by links held, paths, and titles alone, so a
    /// caller can try titles from elsewhere before any other name.
    pub(crate) fn find_titled(&self, title: &str) -> Option<SpaceId> {
        if let Some((_, id)) = self.held.iter().find(|(text, _)| text == title) {
            return Some(*id);
        }
        if let Some(id) = self.by_path(title) {
            return Some(id);
        }
        let lower = title.to_lowercase();
        let titled = |named: &Named| !named.title.is_empty();
        self.best(&|named| titled(named) && named.title == title)
            .or_else(|| self.best(&|named| titled(named) && named.title.to_lowercase() == lower))
    }

    /// [`find`](Self::find) by other names alone: exact, then but for case.
    pub(crate) fn find_called(&self, title: &str) -> Option<SpaceId> {
        let lower = title.to_lowercase();
        self.best(&|named| named.names.iter().any(|n| n == title))
            .or_else(|| self.best(&|named| named.names.iter().any(|n| n.to_lowercase() == lower)))
    }

    /// The nearest, then oldest, note `same` keeps.
    fn best(&self, same: &dyn Fn(&Named) -> bool) -> Option<SpaceId> {
        self.titled
            .iter()
            .filter(|named| same(named))
            .min_by_key(|named| (self.distance(named), named.created, named.id))
            .map(|named| named.id)
    }

    /// How far `named` is from the note being written, nearest first; all
    /// the same for an import.
    fn distance(&self, named: &Named) -> (u8, usize) {
        let Some(here) = &self.near else {
            return (0, 0);
        };
        let shared = here
            .iter()
            .zip(&named.folders)
            .take_while(|(a, b)| a == b)
            .count();
        match shared == named.folders.len() {
            // In the note's folder or one above it: the closest first.
            true => (0, here.len() - shared),
            // Elsewhere: the one sharing the deepest folder first.
            false => (1, usize::MAX - shared),
        }
    }

    /// The note a `Folder/Title` path names, for an AI app's write: from the
    /// note's folder first, then from the top.
    fn by_path(&self, raw: &str) -> Option<SpaceId> {
        let here = self.here_path.as_deref()?;
        let key = path_key(raw);
        if !key.contains('/') {
            return None;
        }
        let at = |path: &str| {
            self.titled
                .iter()
                .filter(|named| named.path == path)
                .min_by_key(|named| (named.created, named.id))
                .map(|named| named.id)
        };
        let relative = match here.is_empty() {
            true => key.clone(),
            false => format!("{here}/{key}"),
        };
        // From the note's folder, from the top, then the nearest note
        // whose path ends with it, as `Flumen/Roadmap` for
        // `Projects/Flumen/Roadmap`.
        let tail = format!("/{key}");
        at(&relative).or_else(|| at(&key)).or_else(|| {
            self.titled
                .iter()
                .filter(|named| named.path.ends_with(&tail))
                .min_by_key(|named| (self.distance(named), named.created, named.id))
                .map(|named| named.id)
        })
    }
}

/// A path as `ai_resolve_note` matches it: each part trimmed, its spaces
/// made one, lower case; empty parts dropped.
pub(crate) fn path_key(path: &str) -> String {
    path.split('/')
        .map(|part| {
            part.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        })
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}
