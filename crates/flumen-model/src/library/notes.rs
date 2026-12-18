//! Notes as the notes bar lists them, scratch notes, names that follow a
//! note's first line, and tag colours.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use super::{Change, Library, Loaded, Persist, Refused, changes, touch};
use crate::document::{Copied, Document, Selected, Selection, Tx};
use crate::edit::Class;
use crate::id::{FolderId, LinkId, SpaceId, TagId, TaskId};
use crate::image::ImageHash;
use crate::link::LinkFrom;
use crate::space::{Layout, Lifecycle, Space, Title};
use crate::tag::{Tag, TagColor, TagName};
use crate::time::Timestamp;

/// Whether a note's document holds nothing: no text, flashcard, image or
/// other atom, box, stroke, shape or connection.
fn is_blank(document: &Document) -> bool {
    document.boxes().len() == 0
        && document.strokes().len() == 0
        && document.shapes().len() == 0
        && document.connections().len() == 0
        && document
            .iter()
            .all(|(block, _)| !block.has_text() && !block.kind().is_atom())
}

/// The tag every new scratch note carries until it is named or given
/// another tag, so the Scratch filter works as an inbox.
pub const SCRATCH_TAG: &str = "scratch";

/// Days a note stays in the Trash before automatic startup cleanup deletes
/// it permanently.
pub const TRASH_RETENTION_DAYS: i64 = 30;
pub const TRASH_RETENTION_MS: i64 = TRASH_RETENTION_DAYS * 86_400_000;

/// What permanently deleting one or more trashed notes removed.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Purged {
    /// How many trashed notes were permanently removed.
    pub spaces: usize,
    /// Kept PDF copy hashes no remaining note uses, for the caller to delete
    /// from disk once the batch commits.
    pub freed_pdfs: Vec<ImageHash>,
}

/// The most characters a name taken from a first line holds. A longer line
/// is cut at the last word that fits.
pub const FIRST_LINE_MAX: usize = 60;

/// The notes bar's orders.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum NoteSort {
    /// The one opened last first. A note never opened counts from its
    /// last change.
    LastOpened,
    /// The one changed last first.
    LastChanged,
    /// The newest first: the default, as rows then stay where they are
    /// while a note is opened or typed in.
    #[default]
    Created,
    /// By name, ignoring case, untitled notes last.
    Name,
    /// Grouped by primary tag cluster, then by tag count and recency.
    Clustered,
    /// Most tags first, then newest changed.
    MostLinked,
}

impl NoteSort {
    pub const ALL: [NoteSort; 6] = [
        NoteSort::LastOpened,
        NoteSort::LastChanged,
        NoteSort::Created,
        NoteSort::Name,
        NoteSort::Clustered,
        NoteSort::MostLinked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NoteSort::LastOpened => "Last opened",
            NoteSort::LastChanged => "Last changed",
            NoteSort::Created => "Created",
            NoteSort::Name => "Name",
            NoteSort::Clustered => "Clustered",
            NoteSort::MostLinked => "Most linked",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            NoteSort::LastOpened => "opened",
            NoteSort::LastChanged => "changed",
            NoteSort::Created => "created",
            NoteSort::Name => "name",
            NoteSort::Clustered => "clustered",
            NoteSort::MostLinked => "linked",
        }
    }
}

/// How multiple picked tags combine in [`NoteFilter`].
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum TagMatch {
    /// A note must carry every picked tag (`AND ∩`).
    #[default]
    All,
    /// A note must carry at least one picked tag (`OR ∪`).
    Any,
}

/// Which notes the notes bar lists, and in what order. Every part narrows
/// the list, so they combine: a note must be of `kind` when one is set,
/// carry picked `tags` according to `tag_match`, be starred under `favorites`,
/// carry the scratch tag under `scratch`, and hold `query` in its name or tags.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct NoteFilter {
    pub sort: NoteSort,
    pub kind: Option<Layout>,
    pub tags: BTreeSet<TagId>,
    pub tag_match: TagMatch,
    pub favorites: bool,
    pub scratch: bool,
    /// The Trash's notes in place of the active ones.
    pub trash: bool,
    /// Text the name or a tag must hold, ignoring case.
    pub query: String,
}

impl NoteFilter {
    /// Whether anything but the order narrows the list.
    pub fn narrows(&self) -> bool {
        self.kind.is_some()
            || !self.tags.is_empty()
            || self.favorites
            || self.scratch
            || self.trash
            || !self.query.trim().is_empty()
    }
}

/// The name a note's first line of text gives: on a note page the first
/// block that holds text, and on a note space the oldest text box that
/// holds text. `None` when it holds no text.
pub fn first_line(document: &Document) -> Option<Title> {
    let text = match document.layout() {
        Layout::Pdf => None,
        Layout::Pages => document
            .iter()
            .map(|(block, _)| block)
            .find(|block| !block.kind().is_lone() && block.has_text())
            .map(|block| block.text()),
        // Box ids are UUIDv7s, so the least is the oldest.
        Layout::Canvas => document
            .boxes()
            .filter_map(|textbox| document.box_blocks(textbox.id()).map(|r| (textbox.id(), r)))
            .collect::<BTreeMap<_, _>>()
            .into_values()
            .find_map(|range| {
                range
                    .filter_map(|ix| document.get(ix))
                    .find(|block| !block.kind().is_lone() && block.has_text())
                    .map(|block| block.text())
            }),
    }?;
    let line = text
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .find(|line| line.chars().any(|c| !c.is_whitespace() && !c.is_control()))?;
    // A table's first row names it by its cells, a space apart.
    Title::parse(&cut(&line.replace('\t', " ")))
}

/// `line` cut to `FIRST_LINE_MAX` characters at the last word that fits,
/// or mid-word when one word is longer.
fn cut(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() <= FIRST_LINE_MAX {
        return line.to_owned();
    }
    let head: String = line.chars().take(FIRST_LINE_MAX).collect();
    let next = line.chars().nth(FIRST_LINE_MAX);
    if next.is_some_and(char::is_whitespace) {
        return head;
    }
    match head.rfind(char::is_whitespace) {
        Some(at) if at > 0 => head[..at].to_owned(),
        _ => head,
    }
}

/// Keeps an auto-titled note's name on its first line, adding the note to
/// the batch when the name changed. It doesn't move `updated_at`.
pub(super) fn retitle(
    spaces: &mut BTreeMap<SpaceId, Space>,
    document: &Document,
    batch: &mut Vec<Change>,
) {
    let Some(space) = spaces.get_mut(&document.space()) else {
        return;
    };
    if space.auto_title() && space.follow_first_line(first_line(document)) {
        batch.push(Change::Space(space.clone()));
    }
}

impl<P: Persist> Library<P> {
    /// The notes `filter` keeps, in its order: the active ones without the
    /// Inbox, or the Trash's. A page calls this on every frame, so it is one
    /// pass and one sort.
    pub fn notes(&self, filter: &NoteFilter) -> Vec<&Space> {
        let raw_query = filter.query.trim().to_lowercase();
        let tag_query = raw_query.strip_prefix('#').unwrap_or(&raw_query);
        let scratch = self.scratch_tag();
        let mut notes: Vec<&Space> = self
            .spaces
            .values()
            .filter(|space| {
                let tags_match = filter.tags.is_empty()
                    || match filter.tag_match {
                        TagMatch::All => filter.tags.is_subset(space.tags()),
                        TagMatch::Any => filter.tags.iter().any(|tag| space.tags().contains(tag)),
                    };
                let query_match = tag_query.is_empty()
                    || (!raw_query.starts_with('#')
                        && space
                            .title()
                            .into_iter()
                            .chain(space.names())
                            .any(|name| name.as_str().to_lowercase().contains(&raw_query)))
                    || space.tags().iter().any(|tag_id| {
                        self.tags.get(*tag_id).is_some_and(|tag| {
                            tag.name().as_str().to_lowercase().contains(tag_query)
                        })
                    });
                space.is_active() != filter.trash
                    && !space.is_inbox()
                    && filter.kind.is_none_or(|kind| space.layout() == kind)
                    && tags_match
                    && (!filter.favorites || space.is_favorite())
                    && (!filter.scratch || scratch.is_some_and(|tag| space.tags().contains(&tag)))
                    && query_match
            })
            .collect();
        match filter.sort {
            NoteSort::LastOpened => notes.sort_by_key(|s| Reverse((s.last_used(), s.id()))),
            NoteSort::LastChanged => notes.sort_by_key(|s| Reverse((s.updated_at(), s.id()))),
            NoteSort::Created => notes.sort_by_key(|s| Reverse((s.created_at(), s.id()))),
            NoteSort::Name => notes.sort_by_cached_key(|s| {
                (
                    s.title().is_none(),
                    s.title().map(|t| t.as_str().to_lowercase()),
                    s.id(),
                )
            }),
            NoteSort::Clustered => notes.sort_by_cached_key(|s| {
                let primary = s
                    .tags()
                    .iter()
                    .filter_map(|id| self.tags.get(*id))
                    .map(|tag| tag.key().to_owned())
                    .min();
                (
                    primary.is_none(),
                    primary,
                    Reverse(s.tags().len()),
                    Reverse(s.updated_at()),
                    Reverse(s.id()),
                )
            }),
            NoteSort::MostLinked => {
                notes.sort_by_key(|s| Reverse((s.tags().len(), s.updated_at(), s.id())))
            }
        }
        notes
    }

    /// The tag scratch notes carry, while one does.
    pub fn scratch_tag(&self) -> Option<TagId> {
        let name = TagName::parse(SCRATCH_TAG).expect("a valid name");
        self.tags.find(&name.key())
    }

    /// Whether the note carries the scratch tag.
    pub fn is_scratch(&self, space: SpaceId) -> bool {
        self.scratch_tag().is_some_and(|tag| {
            self.spaces
                .get(&space)
                .is_some_and(|space| space.tags().contains(&tag))
        })
    }

    /// Makes an empty note page tagged scratch, named after its first line
    /// once it has one, and opens it in the tabs. During a session it joins
    /// the session.
    pub fn create_scratch(&mut self, now: Timestamp) -> SpaceId {
        let id = self.create_space(Layout::Pages, now);
        self.tag_scratch(id, now, vec![]);
        let _ = self.join_session(id, now);
        id
    }

    /// Saves `text` as a new note page tagged scratch, a paragraph per line
    /// that isn't blank, named after its first line. It opens nothing, joins
    /// the session while one runs, and asks the store to commit at once.
    /// `None`, and nothing changed, when the text is blank.
    pub fn save_scratch(&mut self, text: &str, now: Timestamp) -> Option<SpaceId> {
        let lines: Vec<String> = text
            .split(['\n', '\r'])
            .map(|line| {
                let flat: String = line
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                flat.trim_end().to_owned()
            })
            .filter(|line| !line.trim().is_empty())
            .collect();
        if lines.is_empty() {
            return None;
        }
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
        tx.append_blocks(
            lines
                .into_iter()
                .map(|line| Copied::paragraph(line, now))
                .collect(),
        );
        let records = tx.finish();
        batch.extend(changes(&loaded.document, &records, tasks, now));
        retitle(spaces, &loaded.document, &mut batch);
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
        self.sink.commit_now();
        Some(id)
    }

    /// Puts the scratch tag on `id`, making the tag when there is none, and
    /// commits it with `batch`.
    pub(super) fn tag_scratch(&mut self, id: SpaceId, now: Timestamp, mut batch: Vec<Change>) {
        let name = TagName::parse(SCRATCH_TAG).expect("a valid name");
        let tag = match self.tags.find(&name.key()) {
            Some(tag) => tag,
            None => {
                let tag = Tag::new(name, now);
                self.tags.insert(tag.clone());
                batch.push(Change::Tag(tag.clone()));
                tag.id()
            }
        };
        self.change(id, &mut batch, |space| space.add_tag(tag));
        self.commit(batch);
    }

    /// Takes the scratch tag off `id`, and removes the tag when no other
    /// note carries it, as naming a scratch note or tagging it does.
    pub(super) fn unscratch(&mut self, id: SpaceId, batch: &mut Vec<Change>) {
        let Some(tag) = self.scratch_tag() else {
            return;
        };
        self.change(id, batch, |space| space.remove_tag(tag));
        if !self
            .spaces
            .values()
            .any(|space| space.tags().contains(&tag))
        {
            self.tags.remove(tag);
            batch.push(Change::TagRemoved { id: tag });
        }
    }

    /// Whether `id`'s metadata alone allows it to be an empty scratch note,
    /// without inspecting its document. Used to decide whether an unloaded
    /// closed scratch tab should be loaded and checked before discarding.
    pub fn may_be_empty_scratch(&self, id: SpaceId) -> bool {
        let Some(space) = self.spaces.get(&id) else {
            return false;
        };
        let open_session = self.timer.session();
        space.is_active()
            && !space.is_inbox()
            && !space.is_favorite()
            // A name the person typed is content, and only the Scratch
            // button's note pages are removed: a note space holds a view
            // row a removal would race.
            && space.auto_title()
            && space.title().is_none()
            && space.names().is_empty()
            && space.details().is_empty()
            && space.layout() == Layout::Pages
            && self.is_scratch(id)
            // Keep notes linked to any task or any finished session; an
            // active session's auto-joined link is removed with the scratch.
            && !self.links.to(id).any(|link| match link.from() {
                LinkFrom::Task(_) => true,
                LinkFrom::Session(session) => open_session != Some(session),
            })
            && !self
                .tasks
                .all()
                .any(|task| task.line().is_some_and(|line| line.space() == id))
    }

    /// Whether `id` is an unnamed scratch note page with nothing in it that
    /// no task or past session points at, which `discard_empty_scratch`
    /// removes. False while its document isn't in memory, so a note never
    /// read is never removed.
    pub fn is_empty_scratch(&self, id: SpaceId) -> bool {
        if !self.may_be_empty_scratch(id) {
            return false;
        }
        self.documents
            .get(&id)
            .is_some_and(|loaded| is_blank(&loaded.document))
    }

    /// Marks `id` as made by one of the app's New actions, in the folder it
    /// is in now, so leaving its last tab untouched removes it
    /// (`discard_untouched_new`). A note made any other way is never
    /// marked. The mark lives while the app runs; the tabs file keeps it
    /// over a restart through `made_new` and `restore_made_new`.
    pub fn mark_made_new(&mut self, id: SpaceId) {
        if let Some(space) = self.spaces.get(&id) {
            self.made_new.insert(id, space.folder());
        }
    }

    /// The notes marked as made by a New action, each with the folder it
    /// was made in.
    pub fn made_new(&self) -> impl Iterator<Item = (SpaceId, Option<FolderId>)> + '_ {
        self.made_new.iter().map(|(id, folder)| (*id, *folder))
    }

    /// Takes back the marks the tabs file kept, for notes that still live.
    pub fn restore_made_new(
        &mut self,
        marks: impl IntoIterator<Item = (SpaceId, Option<FolderId>)>,
    ) {
        for (id, folder) in marks {
            if self.spaces.get(&id).is_some_and(Space::is_active) {
                self.made_new.insert(id, folder);
            }
        }
    }

    /// Forgets that `id` was made by a New action: it left its tabs with
    /// something in it, and stays for good.
    pub fn forget_made_new(&mut self, id: SpaceId) {
        self.made_new.remove(&id);
    }

    /// Whether `id` was made by a New action and never touched: no name
    /// typed, nothing in it (text, flashcards, boxes, drawings, images), no
    /// tag, cover or star, still in the folder it was made in, and no task,
    /// session or other note pointing at it. False while its document isn't
    /// in memory, so a note never read is never removed.
    pub fn is_untouched_new(&self, id: SpaceId) -> bool {
        let Some(&born_in) = self.made_new.get(&id) else {
            return false;
        };
        let Some(space) = self.spaces.get(&id) else {
            return false;
        };
        space.is_active()
            && !space.is_inbox()
            && !space.is_favorite()
            && matches!(space.layout(), Layout::Pages | Layout::Canvas)
            && space.auto_title()
            && space.title().is_none()
            && space.names().is_empty()
            && space.details().is_empty()
            && space.tags().is_empty()
            && space.cover().is_none()
            && space.folder() == born_in
            && self.links.to(id).next().is_none()
            && !self
                .tasks
                .all()
                .any(|task| task.line().is_some_and(|line| line.space() == id))
            && self.linked_from(id).is_empty()
            && self
                .documents
                .get(&id)
                .is_some_and(|loaded| is_blank(&loaded.document))
    }

    /// Removes a note made by a New action that left its last tab
    /// untouched, for good: no Trash entry, as an empty note there is no
    /// use. True when it was removed. A touched one stays and loses its
    /// mark; one whose document isn't in memory keeps its mark until it is.
    pub fn discard_untouched_new(&mut self, id: SpaceId) -> bool {
        if !self.made_new.contains_key(&id) {
            return false;
        }
        if self.is_untouched_new(id) {
            self.made_new.remove(&id);
            self.remove_for_good(id);
            return true;
        }
        if self.documents.contains_key(&id) || !self.spaces.contains_key(&id) {
            self.made_new.remove(&id);
        }
        false
    }

    /// Removes a scratch note left empty, for good: an empty note in the
    /// Trash is no use. True when it was removed. A note with any text,
    /// ink, shape, image, or box in it, a starred or retagged one, and one a
    /// task or past session points at, is never removed.
    pub fn discard_empty_scratch(&mut self, id: SpaceId) -> bool {
        if !self.is_empty_scratch(id) {
            return false;
        }
        self.remove_for_good(id);
        true
    }

    /// Removes an empty note at once, with nothing kept: its session links
    /// and timer pick, its blocks, its study, and the tags only it carried.
    fn remove_for_good(&mut self, id: SpaceId) {
        let mut batch = vec![];
        // Drop any link and timer pick from the active session that
        // `create_scratch` auto-joined, before removing the space row.
        let session_links: Vec<_> = self.links.to(id).map(|link| link.id()).collect();
        for link_id in session_links {
            self.links.remove(link_id);
            batch.push(Change::LinkRemoved { id: link_id });
        }
        if self.timer.unpick_space(id) {
            batch.push(Change::Timer(self.timer.clone()));
        }
        if let Some(loaded) = self.documents.remove(&id) {
            // Each block row a pending save would still write goes with it.
            for (block, _) in loaded.document.iter() {
                self.card_study.forget_block(block.id());
                batch.push(Change::BlockRemoved {
                    space: id,
                    id: block.id(),
                });
            }
        }
        self.card_study.forget_space(id);
        self.spaces.remove(&id);
        batch.push(Change::SpaceRemoved { id });
        if self.ui.open_space() == Some(id) {
            self.set_ui(self.ui.showing(self.ui.page(), None), &mut batch);
        }
        let carried: BTreeSet<TagId> = self
            .spaces
            .values()
            .flat_map(|space| space.tags().iter().copied())
            .collect();
        let unused: Vec<TagId> = self
            .tags
            .ids()
            .filter(|tag| !carried.contains(tag))
            .collect();
        for tag in unused {
            self.tags.remove(tag);
            batch.push(Change::TagRemoved { id: tag });
        }
        self.commit(batch);
    }

    /// Permanently deletes a single note (page, space, or PDF) that is in
    /// the Trash, along with its links, tracked-line references, and PDF file
    /// record. Returns the hash of a kept PDF copy no remaining note uses,
    /// so the caller can remove its file once the commit lands. Refused for
    /// active notes and the Inbox.
    pub fn delete_space_for_good(
        &mut self,
        space: SpaceId,
        now: Timestamp,
    ) -> Result<Option<ImageHash>, Refused> {
        let trashed = space != SpaceId::INBOX
            && self
                .spaces
                .get(&space)
                .is_some_and(|s| matches!(s.lifecycle(), Lifecycle::Trashed { .. }));
        if !trashed {
            return Err(Refused);
        }
        let purged = self.purge_trashed(&[space], now);
        Ok(purged.freed_pdfs.into_iter().next())
    }

    /// Permanently deletes every note currently in the Trash in one atomic
    /// batch.
    pub fn empty_trash(&mut self, now: Timestamp) -> Purged {
        let ids: Vec<SpaceId> = self
            .spaces
            .values()
            .filter(|s| !s.is_inbox() && matches!(s.lifecycle(), Lifecycle::Trashed { .. }))
            .map(Space::id)
            .collect();
        self.purge_trashed(&ids, now)
    }

    /// Permanently deletes trashed notes whose deletion time is at least
    /// [`TRASH_RETENTION_DAYS`] before `now`, in one atomic batch.
    pub fn purge_expired_trash(&mut self, now: Timestamp) -> Purged {
        let ids: Vec<SpaceId> = self
            .spaces
            .values()
            .filter(|s| {
                !s.is_inbox()
                    && match s.lifecycle() {
                        Lifecycle::Trashed { at } => {
                            now.as_millis().saturating_sub(at.as_millis()) >= TRASH_RETENTION_MS
                        }
                        Lifecycle::Active => false,
                    }
            })
            .map(Space::id)
            .collect();
        self.purge_trashed(&ids, now)
    }

    /// Removes every trashed Space in `ids` together in one batch, clearing
    /// links, task tracked-line references, timer picks, PDF records, and
    /// newly unused tags so every foreign key stays valid.
    pub(super) fn purge_trashed(&mut self, ids: &[SpaceId], now: Timestamp) -> Purged {
        if ids.is_empty() {
            return Purged::default();
        }
        let removing: BTreeSet<SpaceId> = ids.iter().copied().collect();
        let mut batch = vec![];
        let mut candidate_hashes = BTreeSet::new();
        let mut timer_changed = false;

        // Release every task's tracked-line reference to any removed space
        // (including deleted tasks, which still have a `line_space` FK row).
        let tasks_referencing: Vec<TaskId> = self
            .tasks
            .all()
            .filter(|task| task.line().is_some_and(|l| removing.contains(&l.space())))
            .map(|task| task.id())
            .collect();
        for task_id in tasks_referencing {
            self.tasks.update(task_id, &mut batch, |task| {
                task.drop_line(now);
                true
            });
        }

        for &id in &removing {
            let links: Vec<LinkId> = self.links.to(id).map(|link| link.id()).collect();
            for link_id in links {
                self.links.remove(link_id);
                batch.push(Change::LinkRemoved { id: link_id });
            }
            if self.timer.unpick_space(id) {
                timer_changed = true;
            }
            if let Some(pdf) = self.pdfs.remove(&id)
                && pdf.is_kept()
            {
                candidate_hashes.insert(pdf.hash());
            }
            self.pdf_marks.remove(&id);
            self.card_study.forget_space(id);
            self.documents.remove(&id);
            self.spaces.remove(&id);
            batch.push(Change::SpaceRemoved { id });
            if self.ui.open_space() == Some(id) {
                self.set_ui(self.ui.showing(self.ui.page(), None), &mut batch);
            }
        }

        if timer_changed {
            if self.timer.run().is_some_and(|run| run.restricted())
                && self.timer.picks().spaces().is_empty()
            {
                self.timer.unrestrict();
                self.blocked = None;
            }
            batch.push(Change::Timer(self.timer.clone()));
        }

        let carried: BTreeSet<TagId> = self
            .spaces
            .values()
            .flat_map(|space| space.tags().iter().copied())
            .collect();
        let unused: Vec<TagId> = self
            .tags
            .ids()
            .filter(|tag| !carried.contains(tag))
            .collect();
        for tag in unused {
            self.tags.remove(tag);
            batch.push(Change::TagRemoved { id: tag });
        }

        self.commit(batch);
        self.sink.commit_now();

        let freed_pdfs = candidate_hashes
            .into_iter()
            .filter_map(|hash| self.unkept(hash))
            .collect();
        Purged {
            spaces: removing.len(),
            freed_pdfs,
        }
    }

    /// Picks the colour a tag's chips show, or with `None` hands it back to
    /// the tag's name.
    pub fn set_tag_color(&mut self, tag: TagId, color: Option<TagColor>) -> Result<(), Refused> {
        let mut changed = self.tags.get(tag).ok_or(Refused)?.clone();
        if changed.set_color(color) {
            self.tags.insert(changed.clone());
            self.commit(vec![Change::Tag(changed)]);
        }
        Ok(())
    }

    /// Brings an auto-titled note's name in step with its document, as
    /// loading a note no edit has named yet does.
    pub(super) fn retitle_loaded(&mut self, id: SpaceId, batch: &mut Vec<Change>) {
        if let Some(loaded) = self.documents.get(&id) {
            retitle(&mut self.spaces, &loaded.document, batch);
        }
    }
}

/// `touch` and `retitle` together, for a verb that changed a document.
pub(super) fn touched(
    spaces: &mut BTreeMap<SpaceId, Space>,
    document: &Document,
    now: Timestamp,
    batch: &mut Vec<Change>,
) {
    retitle(spaces, document, batch);
    touch(spaces, document.space(), now, batch);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_first_line_is_cut_at_the_last_word_that_fits() {
        let long = "word ".repeat(20);
        let cut = cut(&long);
        assert!(cut.chars().count() <= FIRST_LINE_MAX);
        assert!(cut.ends_with("word"), "{cut:?}");
        let one = "x".repeat(100);
        assert_eq!(super::cut(&one).chars().count(), FIRST_LINE_MAX);
        assert_eq!(super::cut("  short  "), "short");
    }
}
