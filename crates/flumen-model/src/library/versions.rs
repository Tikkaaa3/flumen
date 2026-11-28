//! Note history in the library: an earlier version shown read-only in a
//! note's place, and a restore of one, which is one undo step.

use std::collections::HashSet;

use super::{
    AiScope, DEFAULT_AI_TAG, Library, Loaded, Persist, changes, notes, parse_allowlist_tag, pdfs,
    prune_card_study,
};
use crate::document::{Document, Record, Selected, Tx};
use crate::edit::Class;
use crate::id::{FolderId, SpaceId};
use crate::tag::TagName;
use crate::time::Timestamp;

/// What a version holds of a note besides its document: its name, its
/// folder, its tags, and its other names and details, so restoring the
/// version before a rename, a move, or a tag change undoes it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct VersionCard {
    /// The note's own name, `None` for a note with none.
    pub title: Option<String>,
    /// Whether the name follows the note's first line.
    pub auto_title: bool,
    /// Its folder, `None` at the top level.
    pub folder: Option<FolderId>,
    /// The names of the tags it carried.
    pub tags: Vec<String>,
    /// Its other names, `None` for a version kept before versions held
    /// them, which leaves the note's as they are.
    pub names: Option<Vec<String>>,
    /// Its details, each a key and a value, `None` as for `names`.
    pub details: Option<Vec<(String, String)>>,
}

/// Each preview's revisions start this far past the last one's, and the
/// first past any a document reaches by editing, so a view's caches, which
/// compare revisions, never take a preview's block for the note's own.
const PREVIEW_REVS: u64 = 1 << 32;

impl<P: Persist> Library<P> {
    /// What a note's view shows: the version it previews, else its
    /// document. Only views read this; every verb acts on the document.
    pub fn shown(&self, space: SpaceId) -> Option<&Document> {
        self.previews
            .get(&space)
            .or_else(|| self.documents.get(&space).map(|loaded| &loaded.document))
    }

    /// Whether a note shows an earlier version in its place, read-only.
    pub fn previewing(&self, space: SpaceId) -> bool {
        self.previews.contains_key(&space)
    }

    /// Shows `version`, an earlier version of an active note whose document
    /// is in memory, in the note's place until `end_preview`. While it
    /// shows, the edits a view makes to the note are refused, so nothing
    /// typed or drawn on the version reaches the note. False when the note
    /// isn't active or loaded, or the version is of another note or layout.
    pub fn preview_version(&mut self, space: SpaceId, version: Document) -> bool {
        let Some(loaded) = self.documents.get(&space) else {
            return false;
        };
        if !self.is_active(space)
            || version.space() != space
            || version.layout() != loaded.document.layout()
        {
            return false;
        }
        self.preview_revs += 1;
        let base = (self.preview_revs + 1).saturating_mul(PREVIEW_REVS);
        let mut version = version.with_revs_from(base);
        if let Some(view) = loaded.document.view() {
            version.set_view(view);
        }
        self.previews.insert(space, version);
        true
    }

    /// Shows the note's own document again.
    pub fn end_preview(&mut self, space: SpaceId) {
        self.previews.remove(&space);
    }

    /// Whether a view may change `space`'s document: it is active and shows
    /// its own document, not an earlier version.
    pub(super) fn is_editable(&self, space: SpaceId) -> bool {
        self.is_active(space) && !self.previewing(space)
    }

    /// Brings an active, loaded note back to `version`: its text, ink,
    /// boxes, shapes, lines, images, and card looks. The note's current
    /// state is kept as a version first. One undo step, which brings back
    /// what was there. A card keeps its schedule, which is stored by its
    /// block. Ends a preview of the note. False when the note isn't active
    /// or loaded, the version is of another note or layout, or it would
    /// leave a note page with no line.
    pub fn restore_version(&mut self, space: SpaceId, version: &Document, now: Timestamp) -> bool {
        if !self.is_active(space) {
            return false;
        }
        let Some(loaded) = self.documents.get(&space) else {
            return false;
        };
        let doc = &loaded.document;
        if version.space() != space
            || version.layout() != doc.layout()
            || (doc.layout() == crate::Layout::Pages && version.iter().len() == 0)
        {
            return false;
        }
        self.previews.remove(&space);
        self.sink.keep_version(space);
        let records = restore_records(doc, version);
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
        let Loaded { document, history } = documents.get_mut(&space).expect("looked up above");
        let mut tx = Tx::new(document, now);
        for record in records {
            tx.restore(record);
        }
        let records = tx.finish();
        if records.is_empty() {
            return true;
        }
        let mut batch = changes(document, &records, tasks, now);
        prune_card_study(document, &records, card_study, &mut batch);
        notes::touched(spaces, document, now, &mut batch);
        pdfs::mark_behind(pdfs, pdf_marks, &mut batch);
        sink.persist(batch);
        history.record(
            document,
            records,
            Selected::Nothing,
            Selected::Nothing,
            Class::Standalone,
            now,
        );
        self.follow_titles(vec![space], now);
        true
    }

    /// Puts an active note's name, folder, tags, other names, and details
    /// back as `card` holds them, after `restore_version` brought its document back. A folder
    /// that is gone leaves the note where it is; a tag that is gone is made
    /// again. Not an undo step: these changes never are.
    ///
    /// A note AI apps can't see now stays that way: a restore never shares
    /// it again, so it puts back neither `ai_tag` (nor the default `ai`) nor
    /// a move into a folder shared with AI apps. Taking them away is kept.
    pub fn restore_card(
        &mut self,
        space: SpaceId,
        card: &VersionCard,
        ai_tag: &str,
        now: Timestamp,
    ) {
        let private = !self.ai_visible(space, &AiScope::new(ai_tag));
        let Some(note) = self.spaces.get(&space).filter(|note| note.is_active()) else {
            return;
        };
        let named = match card.auto_title {
            true => note.auto_title(),
            false => {
                !note.auto_title() && note.title().map(|t| t.as_str()) == card.title.as_deref()
            }
        };
        let folder = (note.folder() != card.folder
            && card
                .folder
                .is_none_or(|folder| self.folder(folder).is_some())
            && !(private && card.folder.is_some_and(|folder| self.folder_shared(folder))))
        .then_some(card.folder);
        let sharing: Vec<_> = [ai_tag, DEFAULT_AI_TAG]
            .into_iter()
            .filter_map(parse_allowlist_tag)
            .map(|tag| tag.key())
            .collect();
        let carried: Vec<_> = note.tags().iter().copied().collect();
        if !named {
            let name = card.title.as_deref().filter(|_| !card.auto_title);
            self.rename_space(space, name.unwrap_or(""), now);
        }
        if let Some(folder) = folder {
            let _ = self.set_space_folder(space, folder);
        }
        let wanted: Vec<TagName> = card
            .tags
            .iter()
            .filter_map(|name| TagName::from_stored(name).ok())
            .filter(|name| !(private && sharing.contains(&name.key())))
            .collect();
        for tag in carried {
            let kept = self
                .tag(tag)
                .is_some_and(|tag| wanted.iter().any(|name| name.key() == tag.key()));
            if !kept {
                let _ = self.untag_space(space, tag);
            }
        }
        for name in &wanted {
            let _ = self.tag_space(space, name, now);
        }
        if let Some(names) = &card.names {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let _ = self.set_space_names(space, &names);
        }
        if let Some(details) = &card.details {
            let details: Vec<(&str, &str)> = details
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            let _ = self.set_space_details(space, &details);
        }
    }
}

/// The records that turn `doc` into `version`: every object `doc` holds
/// that `version` doesn't goes, removals first, so no block's place or box
/// is taken twice on the way, and then every object of `version` is put as
/// it was.
fn restore_records(doc: &Document, version: &Document) -> Vec<Record> {
    let mut records = vec![];
    let blocks: HashSet<_> = version.iter().map(|(block, _)| block.id()).collect();
    let strokes: HashSet<_> = version.strokes().map(|stroke| stroke.id()).collect();
    let boxes: HashSet<_> = version.boxes().map(|textbox| textbox.id()).collect();
    let lines: HashSet<_> = version.connections().map(|line| line.id()).collect();
    let shapes: HashSet<_> = version.shapes().map(|shape| shape.id()).collect();
    for line in doc.connections().filter(|line| !lines.contains(&line.id())) {
        records.push(Record::Connection(line.id(), None));
    }
    for shape in doc.shapes().filter(|shape| !shapes.contains(&shape.id())) {
        records.push(Record::Shape(shape.id(), None));
    }
    for stroke in doc
        .strokes()
        .filter(|stroke| !strokes.contains(&stroke.id()))
    {
        records.push(Record::Stroke(stroke.id(), None));
    }
    for (block, _) in doc
        .iter()
        .filter(|(block, _)| !blocks.contains(&block.id()))
    {
        records.push(Record::Block(block.id(), None));
    }
    for textbox in doc.boxes().filter(|textbox| !boxes.contains(&textbox.id())) {
        records.push(Record::TextBox(textbox.id(), None));
    }
    // Blocks that stay come out first too, so a block put back at an order
    // another one holds now never meets it.
    for (block, _) in doc.iter().filter(|(block, _)| blocks.contains(&block.id())) {
        records.push(Record::Block(block.id(), None));
    }
    records.extend(
        version
            .boxes()
            .map(|b| Record::TextBox(b.id(), Some(b.clone()))),
    );
    records.extend(
        version
            .iter()
            .map(|(b, _)| Record::Block(b.id(), Some(b.clone()))),
    );
    records.extend(
        version
            .strokes()
            .map(|s| Record::Stroke(s.id(), Some(s.clone()))),
    );
    records.extend(
        version
            .shapes()
            .map(|s| Record::Shape(s.id(), Some(s.clone()))),
    );
    records.extend(
        version
            .connections()
            .map(|c| Record::Connection(c.id(), Some(c.clone()))),
    );
    records
}
