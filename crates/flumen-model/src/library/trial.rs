//! A trial: a run of verbs the library can take back whole. While one is
//! open, every batch and version request the verbs send waits in the
//! library instead of reaching the store, and the library keeps a copy of
//! its state from before. `keep_trial` sends what waited, in order;
//! `drop_trial` puts the state back and forgets it, so the store never saw
//! it. An AI app's call runs in one, so Flumen can judge what the call
//! did, not what it said it would do, and refuse it after the fact.
//!
//! The caller keeps the user's own verbs out of an open trial: the app
//! runs a call to its end without giving the UI a turn.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Deref, DerefMut};

use super::{Change, Library, Loaded, Persist};
use crate::AiAuthor;
use crate::id::SpaceId;

/// One thing a verb asked of the sink.
#[derive(Debug)]
enum Call {
    Persist(Vec<Change>),
    CommitNow,
    KeepVersion(SpaceId),
    KeepVersionBy(SpaceId, Option<AiAuthor>),
}

/// The library's sink: the store, or, while a trial is open, a queue in
/// front of it.
pub struct Sink<P> {
    inner: P,
    held: Option<Vec<Call>>,
}

impl<P> Sink<P> {
    pub(super) fn new(inner: P) -> Sink<P> {
        Sink { inner, held: None }
    }
}

impl<P> Deref for Sink<P> {
    type Target = P;

    fn deref(&self) -> &P {
        &self.inner
    }
}

impl<P> DerefMut for Sink<P> {
    fn deref_mut(&mut self) -> &mut P {
        &mut self.inner
    }
}

impl<P: Persist> Persist for Sink<P> {
    fn persist(&mut self, changes: Vec<Change>) {
        match &mut self.held {
            Some(held) => held.push(Call::Persist(changes)),
            None => self.inner.persist(changes),
        }
    }

    fn commit_now(&mut self) {
        match &mut self.held {
            Some(held) => held.push(Call::CommitNow),
            None => self.inner.commit_now(),
        }
    }

    fn keep_version(&mut self, space: SpaceId) {
        match &mut self.held {
            Some(held) => held.push(Call::KeepVersion(space)),
            None => self.inner.keep_version(space),
        }
    }

    fn keep_version_by(&mut self, space: SpaceId, author: Option<AiAuthor>) {
        match &mut self.held {
            Some(held) => held.push(Call::KeepVersionBy(space, author)),
            None => self.inner.keep_version_by(space, author),
        }
    }
}

/// The library's state from before a trial: everything but the loaded
/// documents, which are copied the first time the trial touches one.
pub(super) struct Before {
    spaces: BTreeMap<SpaceId, crate::space::Space>,
    tags: super::Tags,
    ui: crate::ui::UiState,
    previews: HashMap<SpaceId, crate::document::Document>,
    preview_revs: u64,
    tasks: super::Tasks,
    columns: BTreeMap<crate::id::ColumnId, crate::board::Column>,
    labels: BTreeMap<crate::id::LabelId, crate::board::Label>,
    folders: BTreeMap<crate::id::FolderId, crate::folder::Folder>,
    completions: super::Completions,
    links: super::Links,
    sessions: BTreeMap<crate::id::SessionId, crate::session::FocusSession>,
    timer: crate::timer::Timer,
    prefs: crate::prefs::Prefs,
    countdown_set: Option<i64>,
    blocked: Option<super::Blocked>,
    capture_draft: String,
    companion: crate::companion::Companion,
    icon_places: BTreeMap<crate::companion::MonitorKey, crate::companion::IconPlace>,
    calendars: super::calendars::Calendars,
    pdfs: BTreeMap<SpaceId, crate::pdf::PdfFile>,
    pdf_marks: BTreeMap<SpaceId, crate::pdf::PdfMarks>,
    card_study: super::study::CardStudy,
    note_links: super::note_links::NoteLinks,
    ai_tag: crate::tag::TagName,
    ai_tagging: super::ai_tagging::AiTagging,
}

/// The loaded documents, which copy each one the first time an open trial
/// changes, adds, or drops it, so the trial can put it back.
#[derive(Default)]
pub(super) struct Docs {
    map: HashMap<SpaceId, Loaded>,
    /// While a trial is open: each document it touched, as it was before
    /// (`None` when it wasn't loaded).
    saved: Option<HashMap<SpaceId, Option<Loaded>>>,
}

impl Deref for Docs {
    type Target = HashMap<SpaceId, Loaded>;

    fn deref(&self) -> &HashMap<SpaceId, Loaded> {
        &self.map
    }
}

impl Docs {
    fn save(&mut self, space: SpaceId) {
        if let Some(saved) = &mut self.saved {
            saved
                .entry(space)
                .or_insert_with(|| self.map.get(&space).cloned());
        }
    }

    pub fn get_mut(&mut self, space: &SpaceId) -> Option<&mut Loaded> {
        if self.map.contains_key(space) {
            self.save(*space);
        }
        self.map.get_mut(space)
    }

    pub fn insert(&mut self, space: SpaceId, loaded: Loaded) -> Option<Loaded> {
        self.save(space);
        self.map.insert(space, loaded)
    }

    pub fn remove(&mut self, space: &SpaceId) -> Option<Loaded> {
        self.save(*space);
        self.map.remove(space)
    }

    pub fn entry(
        &mut self,
        space: SpaceId,
    ) -> std::collections::hash_map::Entry<'_, SpaceId, Loaded> {
        self.save(space);
        self.map.entry(space)
    }

    pub fn get_disjoint_mut<const N: usize>(
        &mut self,
        spaces: [&SpaceId; N],
    ) -> [Option<&mut Loaded>; N] {
        for space in spaces {
            if self.map.contains_key(space) {
                self.save(*space);
            }
        }
        self.map.get_disjoint_mut(spaces)
    }
}

impl<'a> IntoIterator for &'a Docs {
    type Item = (&'a SpaceId, &'a Loaded);
    type IntoIter = std::collections::hash_map::Iter<'a, SpaceId, Loaded>;

    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

impl<P: Persist> Library<P> {
    /// Opens a trial: from now on nothing reaches the store until
    /// [`Library::keep_trial`], and [`Library::drop_trial`] takes it all
    /// back. `false`, and nothing changes, when one is open already.
    pub fn begin_trial(&mut self) -> bool {
        if self.sink.held.is_some() {
            return false;
        }
        self.sink.held = Some(Vec::new());
        self.documents.saved = Some(HashMap::new());
        self.before = Some(Box::new(Before {
            spaces: self.spaces.clone(),
            tags: self.tags.clone(),
            ui: self.ui,
            previews: self.previews.clone(),
            preview_revs: self.preview_revs,
            tasks: self.tasks.clone(),
            columns: self.columns.clone(),
            labels: self.labels.clone(),
            folders: self.folders.clone(),
            completions: self.completions.clone(),
            links: self.links.clone(),
            sessions: self.sessions.clone(),
            timer: self.timer.clone(),
            prefs: self.prefs,
            countdown_set: self.countdown_set,
            blocked: self.blocked,
            capture_draft: self.capture_draft.clone(),
            companion: self.companion,
            icon_places: self.icon_places.clone(),
            calendars: self.calendars.clone(),
            pdfs: self.pdfs.clone(),
            pdf_marks: self.pdf_marks.clone(),
            card_study: self.card_study.clone(),
            note_links: self.note_links.clone(),
            ai_tag: self.ai_tag.clone(),
            ai_tagging: self.ai_tagging.clone(),
        }));
        true
    }

    /// Note `id` as it was when the open trial began: `None` when it
    /// didn't exist then, or no trial is open.
    pub fn space_before_trial(&self, id: SpaceId) -> Option<&crate::space::Space> {
        self.before.as_ref()?.spaces.get(&id)
    }

    /// Asks the store to keep a version of `space` as it is now, by
    /// `author` when an AI app made the change it holds, in order with the
    /// batches: one asked for in an open trial waits with them.
    pub fn ask_version(&mut self, space: SpaceId, author: Option<AiAuthor>) {
        match author {
            Some(author) => self.sink.keep_version_by(space, Some(author)),
            None => self.sink.keep_version(space),
        }
    }

    /// Whether a trial is open.
    pub fn in_trial(&self) -> bool {
        self.sink.held.is_some()
    }

    /// The notes whose records the open trial changed so far: their Space,
    /// their document, their tasks or links.
    pub fn trial_spaces(&self) -> BTreeSet<SpaceId> {
        let mut out = BTreeSet::new();
        for call in self.sink.held.iter().flatten() {
            match call {
                Call::Persist(batch) => {
                    out.extend(batch.iter().filter_map(|change| match change {
                        Change::Space(space) => Some(space.id()),
                        Change::SpaceRemoved { id } => Some(*id),
                        _ => None,
                    }))
                }
                Call::KeepVersion(space) | Call::KeepVersionBy(space, _) => {
                    out.insert(*space);
                }
                Call::CommitNow => {}
            }
        }
        if let Some(saved) = &self.documents.saved {
            out.extend(saved.keys().copied());
        }
        out
    }

    /// Ends the open trial and keeps what it did: everything it sent waits
    /// no more, and reaches the store in the order it was sent.
    pub fn keep_trial(&mut self) {
        let held = self.sink.held.take().unwrap_or_default();
        self.documents.saved = None;
        self.before = None;
        for call in held {
            match call {
                Call::Persist(batch) => self.sink.inner.persist(batch),
                Call::CommitNow => self.sink.inner.commit_now(),
                Call::KeepVersion(space) => self.sink.inner.keep_version(space),
                Call::KeepVersionBy(space, author) => {
                    self.sink.inner.keep_version_by(space, author)
                }
            }
        }
    }

    /// Ends the open trial and takes back all it did: the state is as it
    /// was when it began, and the store never hears of it.
    pub fn drop_trial(&mut self) {
        self.sink.held = None;
        if let Some(saved) = self.documents.saved.take() {
            for (space, loaded) in saved {
                match loaded {
                    Some(loaded) => self.documents.map.insert(space, loaded),
                    None => self.documents.map.remove(&space),
                };
            }
        }
        let Some(before) = self.before.take() else {
            return;
        };
        let Before {
            spaces,
            tags,
            ui,
            previews,
            preview_revs,
            tasks,
            columns,
            labels,
            folders,
            completions,
            links,
            sessions,
            timer,
            prefs,
            countdown_set,
            blocked,
            capture_draft,
            companion,
            icon_places,
            calendars,
            pdfs,
            pdf_marks,
            card_study,
            note_links,
            ai_tag,
            ai_tagging,
        } = *before;
        self.spaces = spaces;
        self.tags = tags;
        self.ui = ui;
        self.previews = previews;
        self.preview_revs = preview_revs;
        self.tasks = tasks;
        self.columns = columns;
        self.labels = labels;
        self.folders = folders;
        self.completions = completions;
        self.links = links;
        self.sessions = sessions;
        self.timer = timer;
        self.prefs = prefs;
        self.countdown_set = countdown_set;
        self.blocked = blocked;
        self.capture_draft = capture_draft;
        self.companion = companion;
        self.icon_places = icon_places;
        self.calendars = calendars;
        self.pdfs = pdfs;
        self.pdf_marks = pdf_marks;
        self.card_study = card_study;
        self.note_links = note_links;
        self.ai_tag = ai_tag;
        self.ai_tagging = ai_tagging;
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture::{NOW, P, at, blocks, lib_with, recorded, space_id, type_text};
    use crate::InsertBy;

    #[test]
    fn a_dropped_trial_leaves_memory_and_the_store_as_they_were() {
        let mut lib = lib_with(&[(P, "keep")]);
        recorded(&mut lib);
        assert!(lib.begin_trial());
        assert!(!lib.begin_trial(), "one at a time");
        type_text(&mut lib, at(1, 4), " me", InsertBy::Paste);
        lib.trash_space(space_id(), NOW);
        assert!(lib.trial_spaces().contains(&space_id()));
        assert!(recorded(&mut lib).is_empty(), "nothing reached the store");
        lib.drop_trial();
        assert!(!lib.in_trial());
        assert_eq!(blocks(&lib), vec![(P, "keep".to_owned())]);
        assert!(lib.space(space_id()).is_some_and(|s| s.is_active()));
        assert!(recorded(&mut lib).is_empty(), "and never will");
        assert!(lib.undo(space_id(), NOW).is_none(), "no step left to undo");
        assert!(lib.redo(space_id(), NOW).is_none(), "nor to redo");
    }

    #[test]
    fn a_kept_trial_sends_what_waited_in_order() {
        let mut lib = lib_with(&[(P, "keep")]);
        recorded(&mut lib);
        lib.begin_trial();
        type_text(&mut lib, at(1, 4), " me", InsertBy::Paste);
        lib.trash_space(space_id(), NOW);
        lib.keep_trial();
        assert_eq!(recorded(&mut lib).len(), 2, "both batches, in order");
        assert_eq!(blocks(&lib), vec![(P, "keep me".to_owned())]);
    }
}
