//! PDF notes: linking a file or keeping a copy, finding a moved file again,
//! the copies Storage lists, and deleting a PDF for good.

use std::collections::{BTreeMap, BTreeSet};

use super::{Change, Library, Loaded, Persist, Refused};
use crate::connection::{End, EndAt};
use crate::document::Document;
use crate::id::{Id, LinkId, MarkupId, SpaceId};
use crate::image::ImageHash;
use crate::ink::InkAnchor;
use crate::pdf::{KeptCopy, Located, Markup, PdfFile, PdfMarks, PdfSeen};
use crate::space::{Layout, Lifecycle, Space, Title};
use crate::time::Timestamp;

/// What opening a PDF file found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Added {
    /// A new PDF note.
    New(SpaceId),
    /// A PDF note already pointed at the file, so that one opens. `changed`
    /// when the file's bytes are not what Focus last saw.
    Existing { id: SpaceId, changed: bool },
}

impl Added {
    pub fn id(self) -> SpaceId {
        match self {
            Added::New(id) | Added::Existing { id, .. } => id,
        }
    }
}

impl<P: Persist> Library<P> {
    /// The PDF note's file, for a PDF note.
    pub fn pdf(&self, space: SpaceId) -> Option<&PdfFile> {
        self.pdfs.get(&space)
    }

    /// Every PDF note's file, active or in the Trash.
    pub fn pdfs(&self) -> impl Iterator<Item = &PdfFile> {
        self.pdfs.values()
    }

    /// Opens a PDF read just now: the note that already points at `seen`'s
    /// path or keeps a copy of its bytes, restored from the Trash when it is
    /// there, or else a new PDF note named after the file. `kept` keeps a
    /// copy, which the caller has stored by its hash. It opens in the tabs
    /// like any note, so a session that restricts its notes asks first.
    pub fn add_pdf(&mut self, seen: PdfSeen, kept: bool, now: Timestamp) -> Added {
        let existing = self
            .pdfs
            .values()
            .filter(|pdf| pdf.is_at(&seen.path) && (pdf.is_kept() == kept))
            .map(PdfFile::space)
            .max_by_key(|id| self.spaces.get(id).is_some_and(Space::is_active));
        if let Some(id) = existing {
            let mut batch = vec![];
            let mut changed = false;
            if let Some(pdf) = self.pdfs.get_mut(&id) {
                changed = pdf.hash() != seen.hash;
                if pdf.see(seen) {
                    batch.push(Change::Pdf(pdf.clone()));
                }
            }
            self.change(id, &mut batch, |space| {
                if space.is_active() {
                    return false;
                }
                space.restore(now);
                true
            });
            self.commit(batch);
            self.open_space(id, now);
            return Added::Existing { id, changed };
        }
        let title = Title::parse(&file_title(&seen.path));
        let mut space = Space::new(Layout::Pdf, now);
        space.set_title(title, now);
        space.set_auto_title(false);
        let id = space.id();
        let pdf = PdfFile::new(id, seen, kept);
        self.spaces.insert(id, space.clone());
        self.pdfs.insert(id, pdf.clone());
        self.documents
            .insert(id, Loaded::new(Document::new(id, Layout::Pdf)));
        self.commit(vec![Change::Space(space), Change::Pdf(pdf)]);
        self.open_space(id, now);
        Added::New(id)
    }

    /// The linked file was read again at its path and its bytes changed, as
    /// another app's save does. The note keeps its tags and links and takes
    /// the new bytes. A kept copy takes only the page count: its file is
    /// named by its hash, so other bytes read from it mean the copy is
    /// damaged, and taking their hash would point the note at a file that
    /// doesn't exist. True when anything changed.
    pub fn pdf_seen(&mut self, space: SpaceId, seen: PdfSeen) -> bool {
        let Some(pdf) = self.pdfs.get_mut(&space) else {
            return false;
        };
        let changed = match pdf.is_kept() {
            true => pdf.set_pages(seen.pages),
            false => pdf.see(seen),
        };
        if !changed {
            return false;
        }
        let change = Change::Pdf(pdf.clone());
        self.commit(vec![change]);
        true
    }

    /// **Locate**: takes the picked file at once when it holds the bytes
    /// Focus last saw. A file with other bytes is taken only once the
    /// person said yes, with `confirmed`. Tags, links, and everything else
    /// on the note stay. Refused for a note that is not a PDF.
    pub fn locate_pdf(
        &mut self,
        space: SpaceId,
        seen: PdfSeen,
        confirmed: bool,
    ) -> Result<Located, Refused> {
        let pdf = self.pdfs.get_mut(&space).ok_or(Refused)?;
        let located = if pdf.hash() == seen.hash {
            Located::Taken
        } else {
            Located::Changed
        };
        if located == Located::Changed && !confirmed {
            return Ok(Located::Changed);
        }
        if pdf.see(seen) {
            let change = Change::Pdf(pdf.clone());
            self.commit(vec![change]);
        }
        Ok(Located::Taken)
    }

    /// **Keep a copy in Focus**: the note opens Focus's copy from now on.
    /// The caller has stored the bytes by `seen.hash` first.
    pub fn keep_pdf_copy(&mut self, space: SpaceId, seen: PdfSeen) -> Result<(), Refused> {
        let pdf = self.pdfs.get_mut(&space).ok_or(Refused)?;
        let mut changed = pdf.see(seen);
        changed |= pdf.set_kept(true);
        if changed {
            let change = Change::Pdf(pdf.clone());
            self.commit(vec![change]);
        }
        Ok(())
    }

    /// Removes the copy a note keeps, from Storage: the note links to the
    /// file it came from again. Returns the copy's hash when no other note
    /// keeps it, so the caller deletes its file once this has committed.
    pub fn remove_pdf_copy(&mut self, space: SpaceId) -> Result<Option<ImageHash>, Refused> {
        let pdf = self.pdfs.get_mut(&space).ok_or(Refused)?;
        if !pdf.set_kept(false) {
            return Ok(None);
        }
        let hash = pdf.hash();
        let change = Change::Pdf(pdf.clone());
        self.commit(vec![change]);
        self.sink.commit_now();
        Ok(self.unkept(hash))
    }

    /// Deletes a PDF note in the Trash for good, with its links and its
    /// file record. Returns the hash of the copy it kept when no other note
    /// keeps it, so the caller deletes the file once this has committed.
    /// Refused for an active note, a note that isn't a PDF, and one the
    /// timer is set to open.
    pub fn delete_pdf_for_good(&mut self, space: SpaceId) -> Result<Option<ImageHash>, Refused> {
        let trashed = self
            .spaces
            .get(&space)
            .is_some_and(|s| matches!(s.lifecycle(), Lifecycle::Trashed { .. }));
        if !trashed
            || !self.pdfs.contains_key(&space)
            || self.timer.picks().spaces().contains(&space)
        {
            return Err(Refused);
        }
        let mut batch = vec![];
        let links: Vec<LinkId> = self.links.to(space).map(|link| link.id()).collect();
        for id in links {
            self.links.remove(id);
            batch.push(Change::LinkRemoved { id });
        }
        let pdf = self.pdfs.remove(&space).expect("checked above");
        self.pdf_marks.remove(&space);
        self.spaces.remove(&space);
        self.documents.remove(&space);
        batch.push(Change::SpaceRemoved { id: space });
        if self.ui.open_space() == Some(space) {
            self.set_ui(self.ui.showing(self.ui.page(), None), &mut batch);
        }
        self.commit(batch);
        self.drop_unused_tags();
        self.sink.commit_now();
        Ok(pdf.is_kept().then(|| self.unkept(pdf.hash())).flatten())
    }

    /// `hash` when no note keeps a copy of it any more.
    fn unkept(&self, hash: ImageHash) -> Option<ImageHash> {
        (!self
            .pdfs
            .values()
            .any(|pdf| pdf.is_kept() && pdf.hash() == hash))
        .then_some(hash)
    }

    /// Every hash a note keeps a copy of, active or in the Trash.
    pub fn kept_hashes(&self) -> BTreeSet<ImageHash> {
        self.pdfs
            .values()
            .filter(|pdf| pdf.is_kept())
            .map(PdfFile::hash)
            .collect()
    }

    /// The copies Focus keeps, largest first, as Storage lists them.
    pub fn kept_copies(&self) -> Vec<KeptCopy> {
        let mut by_hash: BTreeMap<ImageHash, KeptCopy> = BTreeMap::new();
        for pdf in self.pdfs.values().filter(|pdf| pdf.is_kept()) {
            let space = self.spaces.get(&pdf.space());
            let copy = by_hash.entry(pdf.hash()).or_insert_with(|| KeptCopy {
                hash: pdf.hash(),
                size: pdf.size(),
                notes: vec![],
                used: false,
                opened_at: None,
            });
            copy.notes.push(pdf.space());
            copy.used |= space.is_some_and(Space::is_active);
            let opened = space.and_then(|s| s.opened_at()).map(Timestamp::as_millis);
            copy.opened_at = copy.opened_at.max(opened);
        }
        let mut copies: Vec<KeptCopy> = by_hash.into_values().collect();
        copies.sort_by(|a, b| b.size.cmp(&a.size).then(a.hash.cmp(&b.hash)));
        copies
    }

    /// The copies Storage offers to remove: no active note uses them and
    /// none of their notes was opened in 90 days.
    pub fn copies_to_offer(&self, now: Timestamp) -> Vec<KeptCopy> {
        self.kept_copies()
            .into_iter()
            .filter(|copy| {
                let since = copy
                    .notes
                    .iter()
                    .filter_map(|id| self.spaces.get(id))
                    .map(|space| space.created_at().as_millis())
                    .max()
                    .unwrap_or(0);
                copy.offered(since, now.as_millis())
            })
            .collect()
    }

    /// Removes a copy every note of which is in the Trash, from Storage's
    /// offer: each of its notes links to the file it came from again.
    /// Returns the hash, for the caller to delete the file once this has
    /// committed. Refused while an active note keeps it.
    pub fn remove_unused_copy(&mut self, hash: ImageHash) -> Result<ImageHash, Refused> {
        let notes: Vec<SpaceId> = self
            .pdfs
            .values()
            .filter(|pdf| pdf.is_kept() && pdf.hash() == hash)
            .map(PdfFile::space)
            .collect();
        if notes.is_empty()
            || notes
                .iter()
                .any(|id| self.spaces.get(id).is_some_and(Space::is_active))
        {
            return Err(Refused);
        }
        let mut batch = vec![];
        for id in notes {
            if let Some(pdf) = self.pdfs.get_mut(&id)
                && pdf.set_kept(false)
            {
                batch.push(Change::Pdf(pdf.clone()));
            }
        }
        self.commit(batch);
        self.sink.commit_now();
        Ok(hash)
    }

    // ---- Marks ----------------------------------------------------------

    /// The note's markups and save state. `None` for a note with neither.
    pub fn pdf_marks(&self, space: SpaceId) -> Option<&PdfMarks> {
        self.pdf_marks.get(&space)
    }

    /// Whether Focus holds marks the note's file doesn't have yet.
    pub fn pdf_behind(&self, space: SpaceId) -> bool {
        self.pdf_marks.get(&space).is_some_and(PdfMarks::is_behind)
    }

    /// Changes a PDF note's marks with `f`, which says whether it changed
    /// anything, and saves them. False for a note that isn't a PDF.
    fn change_marks(&mut self, space: SpaceId, f: impl FnOnce(&mut PdfMarks) -> bool) -> bool {
        if !self.pdfs.contains_key(&space) {
            return false;
        }
        let marks = self
            .pdf_marks
            .entry(space)
            .or_insert_with(|| PdfMarks::new(space));
        if !f(marks) {
            return false;
        }
        let change = Change::PdfMarks(marks.clone());
        self.commit(vec![change]);
        true
    }

    /// Adds a highlight, an underline, or a strike-out, which puts the file
    /// behind.
    pub fn add_markup(&mut self, space: SpaceId, markup: Markup) -> bool {
        self.change_marks(space, |marks| {
            marks.markups_mut().push(markup);
            marks.set_behind(true);
            true
        })
    }

    pub fn remove_markup(&mut self, space: SpaceId, id: MarkupId) -> bool {
        self.change_marks(space, |marks| {
            let before = marks.markups().len();
            marks.markups_mut().retain(|m| m.id() != id);
            let removed = marks.markups().len() != before;
            if removed {
                marks.set_behind(true);
            }
            removed
        })
    }

    pub fn recolor_markup(&mut self, space: SpaceId, id: MarkupId, color: [u8; 3]) -> bool {
        self.change_marks(space, |marks| {
            let changed = marks
                .markups_mut()
                .iter_mut()
                .find(|m| m.id() == id)
                .is_some_and(|m| m.set_color(color));
            if changed {
                marks.set_behind(true);
            }
            changed
        })
    }

    /// Deletes another app's annotation, by its `foreign_key`: it goes from
    /// the file at the next Save.
    pub fn drop_foreign(&mut self, space: SpaceId, key: String) -> bool {
        self.change_marks(space, |marks| {
            let added = marks.dropped_mut().insert(key);
            if added {
                marks.set_behind(true);
            }
            added
        })
    }

    /// What opening the file found: its hash, and whether the file holds
    /// every mark Focus holds. Nothing Focus holds changes.
    pub fn pdf_synced(&mut self, space: SpaceId, base: ImageHash, behind: bool) -> bool {
        self.change_marks(space, |marks| {
            let based = marks.set_base(Some(base));
            marks.set_behind(behind) | based
        })
    }

    /// A Save wrote every mark into the file read back as `seen`. The note
    /// takes its new bytes, the other apps' annotations it deleted are gone
    /// from the file, and nothing is behind. A kept copy is the new copy
    /// stored under its hash, which the caller has written.
    pub fn pdf_saved(&mut self, space: SpaceId, seen: PdfSeen) -> bool {
        let cleared = self
            .pdf_marks
            .get(&space)
            .map(|marks| marks.dropped().clone())
            .unwrap_or_default();
        self.pdf_saved_with(space, seen, &cleared, false)
    }

    /// `pdf_saved` for a Save that wrote the marks as they were when it
    /// began: the deleted annotations it took out, `cleared`, are gone from
    /// the file, and any deleted since stay to go at the next Save. The file
    /// stays `behind` when the marks changed while it saved.
    pub fn pdf_saved_with(
        &mut self,
        space: SpaceId,
        seen: PdfSeen,
        cleared: &BTreeSet<String>,
        behind: bool,
    ) -> bool {
        let Some(pdf) = self.pdfs.get_mut(&space) else {
            return false;
        };
        let hash = seen.hash;
        let mut batch = vec![];
        let path = pdf.path().to_owned();
        if pdf.see(PdfSeen { path, ..seen }) {
            batch.push(Change::Pdf(pdf.clone()));
        }
        let marks = self
            .pdf_marks
            .entry(space)
            .or_insert_with(|| PdfMarks::new(space));
        marks.set_base(Some(hash));
        marks.dropped_mut().retain(|key| !cleared.contains(key));
        marks.set_behind(behind || !marks.dropped().is_empty());
        batch.push(Change::PdfMarks(marks.clone()));
        self.commit(batch);
        self.sink.commit_now();
        true
    }

    /// Takes the marks Focus wrote into a file it never held them for, as
    /// in a new data folder: `document` holds the drawn ones, and `markups`
    /// the rest. Only an empty note takes them, so nothing Focus holds is
    /// ever replaced, and no undo step is made.
    ///
    /// Every record takes a fresh id, with what refers to it renamed too,
    /// because a file's ids are anyone's: a copy of an annotated file
    /// opened as a second note holds the first note's ids, and a stored id
    /// names one record in one note. Markups that repeat an id are taken
    /// once.
    pub fn take_file_marks(
        &mut self,
        space: SpaceId,
        document: Document,
        markups: Vec<Markup>,
        base: ImageHash,
    ) -> bool {
        let empty = self.documents.get(&space).is_some_and(|loaded| {
            let doc = &loaded.document;
            doc.strokes().next().is_none()
                && doc.shapes().next().is_none()
                && doc.connections().next().is_none()
                && doc.boxes().len() == 0
        }) && self
            .pdf_marks
            .get(&space)
            .is_none_or(|marks| marks.markups().is_empty());
        if !empty || document.space() != space || document.layout() != Layout::Pdf {
            return false;
        }
        let Some((document, markups)) = fresh_ids(&document, markups) else {
            return false;
        };
        if self.held_elsewhere(space, &document, &markups) {
            return false;
        }
        let mut batch = vec![];
        for textbox in document.boxes() {
            batch.push(Change::TextBox(textbox.clone()));
        }
        for (block, _) in document.iter() {
            batch.push(Change::Block(block.clone()));
        }
        for stroke in document.strokes() {
            batch.push(Change::Stroke(stroke.clone()));
        }
        for shape in document.shapes() {
            batch.push(Change::Shape(shape.clone()));
        }
        for line in document.connections() {
            batch.push(Change::Connection(line.clone()));
        }
        self.documents.insert(space, Loaded::new(document));
        // The drawn marks put the file behind as they commit, so the state
        // that says it holds them comes after.
        self.commit(batch);
        let marks = self
            .pdf_marks
            .entry(space)
            .or_insert_with(|| PdfMarks::new(space));
        marks.markups_mut().extend(markups);
        marks.set_base(Some(base));
        marks.set_behind(false);
        let settled = Change::PdfMarks(marks.clone());
        self.commit(vec![settled]);
        true
    }

    /// Whether another note holds one of the ids in `document` or
    /// `markups`: taking them would move that note's record to this one.
    fn held_elsewhere(&self, space: SpaceId, document: &Document, markups: &[Markup]) -> bool {
        let docs = self
            .documents
            .iter()
            .filter(|(id, _)| **id != space)
            .map(|(_, loaded)| &loaded.document);
        for doc in docs {
            let clash = document.strokes().any(|s| doc.stroke(s.id()).is_some())
                || document.shapes().any(|s| doc.shape(s.id()).is_some())
                || document
                    .connections()
                    .any(|l| doc.connection(l.id()).is_some())
                || document.boxes().any(|b| doc.textbox(b.id()).is_some())
                || document.iter().any(|(b, _)| doc.block(b.id()).is_some());
            if clash {
                return true;
            }
        }
        self.pdf_marks
            .iter()
            .filter(|(id, _)| **id != space)
            .any(|(_, marks)| markups.iter().any(|m| marks.markup(m.id()).is_some()))
    }

    /// Puts each PDF note whose drawn marks `batch` changes behind its
    /// file, in the same batch.
    pub(super) fn mark_pdfs_behind(&mut self, batch: &mut Vec<Change>) {
        mark_behind(&self.pdfs, &mut self.pdf_marks, batch);
    }

    /// The text of each page, for search. Stored, not kept in memory.
    pub fn index_pdf_text(&mut self, space: SpaceId, pages: Vec<String>) {
        if self.pdfs.contains_key(&space) {
            self.commit(vec![Change::PdfText { space, pages }]);
        }
    }
}

/// `Library::mark_pdfs_behind` over the two maps it reads, for the verbs
/// that hold the library in parts.
pub(super) fn mark_behind(
    pdfs: &BTreeMap<SpaceId, PdfFile>,
    pdf_marks: &mut BTreeMap<SpaceId, PdfMarks>,
    batch: &mut Vec<Change>,
) {
    if pdfs.is_empty() {
        return;
    }
    let mut spaces: Vec<SpaceId> = batch
        .iter()
        .filter_map(|change| match change {
            Change::Block(block) => Some(block.space()),
            Change::Stroke(stroke) => Some(stroke.space()),
            Change::TextBox(textbox) => Some(textbox.space()),
            Change::Connection(line) => Some(line.space()),
            Change::Shape(shape) => Some(shape.space()),
            Change::BlockRemoved { space, .. }
            | Change::StrokeRemoved { space, .. }
            | Change::TextBoxRemoved { space, .. }
            | Change::ConnectionRemoved { space, .. }
            | Change::ShapeRemoved { space, .. } => Some(*space),
            _ => None,
        })
        .filter(|space| pdfs.contains_key(space))
        .collect();
    spaces.dedup();
    for space in spaces {
        let marks = pdf_marks
            .entry(space)
            .or_insert_with(|| PdfMarks::new(space));
        if marks.set_behind(true) {
            batch.push(Change::PdfMarks(marks.clone()));
        }
    }
}

/// `document` and `markups` with a fresh id for every record, block, and
/// group, and each line's ends, each block's box, and each anchor in text
/// renamed to match. A markup that repeats an earlier one's id is left
/// out. `None` when the renamed records don't make a whole document, which
/// they always do when `document` was whole.
fn fresh_ids(document: &Document, markups: Vec<Markup>) -> Option<(Document, Vec<Markup>)> {
    fn fresh<K>(map: &mut BTreeMap<Id<K>, Id<K>>, id: Id<K>) -> Id<K> {
        *map.entry(id).or_insert_with(Id::generate)
    }
    fn anchored(
        a: InkAnchor,
        blocks: &mut BTreeMap<crate::id::BlockId, crate::id::BlockId>,
    ) -> InkAnchor {
        match a {
            InkAnchor::Text { block, at } => InkAnchor::Text {
                block: fresh(blocks, block),
                at,
            },
            InkAnchor::Margin { block, at } => InkAnchor::Margin {
                block: fresh(blocks, block),
                at,
            },
            canvas @ InkAnchor::Canvas { .. } => canvas,
        }
    }
    let mut blocks_map = BTreeMap::new();
    let mut boxes_map = BTreeMap::new();
    let mut shapes_map = BTreeMap::new();
    let mut groups = BTreeMap::new();
    let boxes: Vec<_> = document
        .boxes()
        .map(|b| {
            let mut b = b.clone();
            b.set_id(fresh(&mut boxes_map, b.id()));
            b.set_group(b.group().map(|g| fresh(&mut groups, g)));
            b
        })
        .collect();
    let blocks: Vec<_> = document
        .iter()
        .map(|(b, _)| {
            let mut b = b.clone();
            let textbox = b.textbox().map(|t| fresh(&mut boxes_map, t));
            b.set_id(fresh(&mut blocks_map, b.id()), textbox);
            b
        })
        .collect();
    let strokes: Vec<_> = document
        .strokes()
        .map(|s| {
            let mut s = s.clone();
            s.set_id(Id::generate());
            s.set_anchor(anchored(s.anchor(), &mut blocks_map));
            s.set_group(s.look().group.map(|g| fresh(&mut groups, g)));
            s
        })
        .collect();
    let shapes: Vec<_> = document
        .shapes()
        .map(|s| {
            let mut s = s.clone();
            s.set_id(fresh(&mut shapes_map, s.id()));
            s.set_anchor(anchored(s.anchor(), &mut blocks_map));
            s.set_group(s.group().map(|g| fresh(&mut groups, g)));
            s
        })
        .collect();
    let lines: Vec<_> = document
        .connections()
        .map(|l| {
            let mut l = l.clone();
            let mut end = |e: End| End {
                at: match e.at {
                    EndAt::Box { textbox, side } => EndAt::Box {
                        textbox: fresh(&mut boxes_map, textbox),
                        side,
                    },
                    EndAt::Shape { shape, side } => EndAt::Shape {
                        shape: fresh(&mut shapes_map, shape),
                        side,
                    },
                    free @ EndAt::Free { .. } => free,
                },
                head: e.head,
            };
            let (from, to) = (end(l.from()), end(l.to()));
            l.set_id(Id::generate(), from, to);
            l.set_anchor(anchored(l.anchor(), &mut blocks_map));
            l.set_group(l.group().map(|g| fresh(&mut groups, g)));
            l
        })
        .collect();
    let renamed = Document::pdf(document.space(), document.view(), boxes, blocks, strokes)
        .ok()?
        .with_shapes(shapes)
        .with_connections(lines);
    let mut seen = BTreeSet::new();
    let markups = markups
        .into_iter()
        .filter(|m| seen.insert(m.id()))
        .filter_map(|m| {
            Markup::from_stored(
                MarkupId::generate(),
                m.page(),
                m.kind(),
                m.color(),
                m.rects().to_vec(),
                m.text().to_owned(),
            )
        })
        .collect();
    Some((renamed, markups))
}

/// A file's name without its folder and its `.pdf`, as a new PDF note's
/// name.
pub fn file_title(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".pdf") => {
            name[..at].to_owned()
        }
        _ => name.to_owned(),
    }
}
