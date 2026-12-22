//! A PDF note's file: where it is, what was in it when Flumen last saw it,
//! and whether Flumen keeps a copy of its own.

use std::collections::BTreeSet;

use crate::id::{MarkupId, SpaceId};
use crate::image::ImageHash;

/// How many days a copy no active note uses waits before Storage offers to
/// remove it.
pub const UNUSED_COPY_DAYS: i64 = 90;

/// What a PDF note points at. A linked PDF is the file at `path`, which
/// Flumen never copies. A kept one is Flumen's own copy, stored once by
/// `hash` like an image, and `path` is where it came from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PdfFile {
    space: SpaceId,
    path: String,
    /// The SHA-256 of the bytes as Flumen last read them.
    hash: ImageHash,
    size: u64,
    /// The file's last write time in milliseconds when Flumen last read it,
    /// so an unchanged file needs no hash to tell.
    modified: Option<i64>,
    pages: u32,
    kept: bool,
}

/// A file as it was read just now.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PdfSeen {
    pub path: String,
    pub hash: ImageHash,
    pub size: u64,
    pub modified: Option<i64>,
    pub pages: u32,
}

impl PdfFile {
    /// `None` for a blank path.
    pub fn from_stored(
        space: SpaceId,
        path: String,
        hash: ImageHash,
        size: u64,
        modified: Option<i64>,
        pages: u32,
        kept: bool,
    ) -> Option<PdfFile> {
        (!path.trim().is_empty()).then_some(PdfFile {
            space,
            path,
            hash,
            size,
            modified,
            pages,
            kept,
        })
    }

    pub(crate) fn new(space: SpaceId, seen: PdfSeen, kept: bool) -> PdfFile {
        PdfFile {
            space,
            path: seen.path,
            hash: seen.hash,
            size: seen.size,
            modified: seen.modified,
            pages: seen.pages,
            kept,
        }
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn hash(&self) -> ImageHash {
        self.hash
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn modified(&self) -> Option<i64> {
        self.modified
    }

    pub fn pages(&self) -> u32 {
        self.pages
    }

    /// Whether Flumen keeps its own copy, which then is what opens.
    pub fn is_kept(&self) -> bool {
        self.kept
    }

    /// Whether `path` names this file. Windows paths ignore case and take
    /// either slash.
    pub fn is_at(&self, path: &str) -> bool {
        same_path(&self.path, path)
    }

    /// Takes what was read. True when anything changed.
    pub(crate) fn see(&mut self, seen: PdfSeen) -> bool {
        let changed = self.path != seen.path
            || self.hash != seen.hash
            || self.size != seen.size
            || self.modified != seen.modified
            || self.pages != seen.pages;
        self.path = seen.path;
        self.hash = seen.hash;
        self.size = seen.size;
        self.modified = seen.modified;
        self.pages = seen.pages;
        changed
    }

    /// Takes the page count PDFium found. True when it changed.
    pub(crate) fn set_pages(&mut self, pages: u32) -> bool {
        std::mem::replace(&mut self.pages, pages) != pages
    }

    pub(crate) fn set_kept(&mut self, kept: bool) -> bool {
        std::mem::replace(&mut self.kept, kept) != kept
    }
}

/// Two spellings of one Windows path: case, the slash, and a trailing
/// separator don't count.
pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// What **Locate** found at the picked file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Located {
    /// The same bytes: the note takes the file.
    Taken,
    /// Other bytes than Flumen last saw. Nothing changed, and the person is
    /// asked before the note takes it.
    Changed,
}

/// One copy Flumen keeps, as Storage lists it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeptCopy {
    pub hash: ImageHash,
    pub size: u64,
    /// The notes that keep it, active or in the Trash.
    pub notes: Vec<SpaceId>,
    /// Whether an active note keeps it.
    pub used: bool,
    /// When one of its notes was last opened, in milliseconds.
    pub opened_at: Option<i64>,
}

impl KeptCopy {
    /// No active note uses it and none of its notes was opened in
    /// `UNUSED_COPY_DAYS`, so Storage offers to remove it. A copy whose
    /// notes were never opened counts from `since`, the newest note's
    /// creation.
    pub fn offered(&self, since: i64, now_ms: i64) -> bool {
        let last = self.opened_at.unwrap_or(since);
        !self.used && now_ms - last >= UNUSED_COPY_DAYS * 24 * 60 * 60 * 1000
    }
}

// ---- Marks on a PDF ------------------------------------------------------

/// How a markup marks the PDF's own text.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MarkupKind {
    Highlight,
    Underline,
    Strike,
}

impl MarkupKind {
    pub const ALL: [MarkupKind; 3] = [
        MarkupKind::Highlight,
        MarkupKind::Underline,
        MarkupKind::Strike,
    ];

    pub fn key(self) -> &'static str {
        match self {
            MarkupKind::Highlight => "highlight",
            MarkupKind::Underline => "underline",
            MarkupKind::Strike => "strike",
        }
    }

    pub fn from_key(key: &str) -> Option<MarkupKind> {
        MarkupKind::ALL.into_iter().find(|kind| kind.key() == key)
    }

    /// The colour a new markup of this kind takes.
    pub fn default_color(self) -> [u8; 3] {
        match self {
            MarkupKind::Highlight => [0xff, 0xd4, 0x00],
            MarkupKind::Underline => [0x1e, 0x6f, 0xd9],
            MarkupKind::Strike => [0xd9, 0x30, 0x25],
        }
    }
}

/// A highlight, an underline, or a strike-out on a run of the PDF's own
/// text, on one page. Each rect is one line's box, in points from the
/// page's top-left corner as it shows: left, top, right, bottom.
#[derive(Clone, PartialEq, Debug)]
pub struct Markup {
    id: MarkupId,
    page: u32,
    kind: MarkupKind,
    color: [u8; 3],
    rects: Vec<[f32; 4]>,
    text: String,
}

impl Markup {
    /// `None` without a rect, or with a rect that isn't finite or has no
    /// area.
    pub fn new(
        page: u32,
        kind: MarkupKind,
        color: [u8; 3],
        rects: Vec<[f32; 4]>,
        text: String,
    ) -> Option<Markup> {
        Markup::from_stored(MarkupId::generate(), page, kind, color, rects, text)
    }

    pub fn from_stored(
        id: MarkupId,
        page: u32,
        kind: MarkupKind,
        color: [u8; 3],
        rects: Vec<[f32; 4]>,
        text: String,
    ) -> Option<Markup> {
        let fits = |r: &[f32; 4]| r.iter().all(|v| v.is_finite()) && r[2] > r[0] && r[3] > r[1];
        (!rects.is_empty() && rects.iter().all(fits)).then_some(Markup {
            id,
            page,
            kind,
            color,
            rects,
            text,
        })
    }

    pub fn id(&self) -> MarkupId {
        self.id
    }

    pub fn page(&self) -> u32 {
        self.page
    }

    pub fn kind(&self) -> MarkupKind {
        self.kind
    }

    pub fn color(&self) -> [u8; 3] {
        self.color
    }

    pub fn rects(&self) -> &[[f32; 4]] {
        &self.rects
    }

    /// The text it marks, as it was selected.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn with_color(self, color: [u8; 3]) -> Markup {
        Markup { color, ..self }
    }

    /// Whether a point on its page, in points, is on one of its lines.
    pub fn contains(&self, page: u32, at: [f32; 2]) -> bool {
        page == self.page
            && self
                .rects
                .iter()
                .any(|r| at[0] >= r[0] && at[0] <= r[2] && at[1] >= r[1] && at[1] <= r[3])
    }
}

/// What a PDF note keeps besides its file and its drawn marks: its text
/// markups, the other apps' annotations deleted in Flumen, and whether the
/// file is behind what Flumen holds. Keyed by its Space.
#[derive(Clone, PartialEq, Debug)]
pub struct PdfMarks {
    space: SpaceId,
    markups: Vec<Markup>,
    /// Another app's annotations deleted in Flumen, by `foreign_key`, which
    /// the next Save takes out of the file.
    dropped: BTreeSet<String>,
    /// Whether Flumen holds marks the file doesn't have yet, which the dot
    /// on the tab and the row shows.
    behind: bool,
    /// The file's hash when Flumen last wrote its marks into it or took them
    /// from it, so a Save can tell a file another app changed since.
    base: Option<ImageHash>,
}

impl PdfMarks {
    pub fn new(space: SpaceId) -> PdfMarks {
        PdfMarks {
            space,
            markups: vec![],
            dropped: BTreeSet::new(),
            behind: false,
            base: None,
        }
    }

    pub fn from_stored(
        space: SpaceId,
        markups: Vec<Markup>,
        dropped: BTreeSet<String>,
        behind: bool,
        base: Option<ImageHash>,
    ) -> PdfMarks {
        PdfMarks {
            space,
            markups,
            dropped,
            behind,
            base,
        }
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn markups(&self) -> &[Markup] {
        &self.markups
    }

    pub fn markup(&self, id: MarkupId) -> Option<&Markup> {
        self.markups.iter().find(|m| m.id == id)
    }

    pub fn dropped(&self) -> &BTreeSet<String> {
        &self.dropped
    }

    pub fn is_behind(&self) -> bool {
        self.behind
    }

    pub fn base(&self) -> Option<ImageHash> {
        self.base
    }

    /// Puts one mark into `state`, and returns the state it was in. `None`
    /// when that changes nothing.
    pub(crate) fn put(&mut self, state: MarkState) -> Option<MarkState> {
        match state {
            MarkState::Markup { id, is } => {
                let at = self.markups.iter().position(|m| m.id == id);
                let was = match (at, is) {
                    (None, None) => return None,
                    (None, Some((at, markup))) => {
                        self.markups.insert(at.min(self.markups.len()), markup);
                        None
                    }
                    (Some(at), None) => Some((at, self.markups.remove(at))),
                    (Some(at), Some((_, markup))) if self.markups[at] == markup => return None,
                    (Some(at), Some((_, markup))) => {
                        Some((at, std::mem::replace(&mut self.markups[at], markup)))
                    }
                };
                Some(MarkState::Markup { id, is: was })
            }
            MarkState::Foreign { key, dropped } => {
                let changed = match dropped {
                    true => self.dropped.insert(key.clone()),
                    false => self.dropped.remove(&key),
                };
                changed.then_some(MarkState::Foreign {
                    key,
                    dropped: !dropped,
                })
            }
        }
    }

    pub(crate) fn markups_mut(&mut self) -> &mut Vec<Markup> {
        &mut self.markups
    }

    pub(crate) fn dropped_mut(&mut self) -> &mut BTreeSet<String> {
        &mut self.dropped
    }

    pub(crate) fn set_behind(&mut self, behind: bool) -> bool {
        std::mem::replace(&mut self.behind, behind) != behind
    }

    pub(crate) fn set_base(&mut self, base: Option<ImageHash>) -> bool {
        std::mem::replace(&mut self.base, base) != base
    }
}

/// One mark of `PdfMarks` in one state, which an undo step keeps to put it
/// back.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum MarkState {
    /// A markup and its place in the list, or `None` while it isn't there.
    Markup {
        id: MarkupId,
        is: Option<(usize, Markup)>,
    },
    /// Whether another app's annotation is deleted, by its `foreign_key`.
    Foreign { key: String, dropped: bool },
}

/// The key an annotation from another app goes by in `PdfMarks::dropped`:
/// its page, its subtype, and its rect in PDF units to a tenth of a point,
/// which together tell it from its neighbours without depending on where
/// it sits in the page's list.
pub fn foreign_key(page: u32, subtype: i32, rect: [f32; 4]) -> String {
    foreign_key_nth(page, subtype, rect, 0)
}

/// The key of the `nth` annotation from 0, in the page's order, of those
/// with this page, subtype, and rect, so two at one place are two keys. The
/// first one's key is `foreign_key`'s.
pub fn foreign_key_nth(page: u32, subtype: i32, rect: [f32; 4], nth: u32) -> String {
    let r = rect.map(|v| (v * 10.).round() / 10.);
    let key = format!(
        "{page}:{subtype}:{:.1},{:.1},{:.1},{:.1}",
        r[0], r[1], r[2], r[3]
    );
    match nth {
        0 => key,
        n => format!("{key}#{n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_matches_its_other_spellings() {
        assert!(same_path(r"C:\Docs\A.pdf", "c:/docs/a.PDF"));
        assert!(same_path(r"C:\Docs\", r"c:\docs"));
        assert!(!same_path(r"C:\Docs\A.pdf", r"C:\Docs\B.pdf"));
    }

    #[test]
    fn a_blank_path_is_no_stored_file() {
        let space = SpaceId::from_bytes(&[1; 16]).unwrap();
        let hash = ImageHash::from_bytes([2; 32]);
        assert!(PdfFile::from_stored(space, " ".into(), hash, 1, None, 1, false).is_none());
        assert!(PdfFile::from_stored(space, "a.pdf".into(), hash, 1, None, 1, false).is_some());
    }

    #[test]
    fn a_copy_is_offered_only_when_unused_for_ninety_days() {
        let day = 24 * 60 * 60 * 1000;
        let copy = |used, opened_at| KeptCopy {
            hash: ImageHash::from_bytes([3; 32]),
            size: 10,
            notes: vec![],
            used,
            opened_at,
        };
        let now = 200 * day;
        assert!(copy(false, Some(now - 90 * day)).offered(0, now));
        assert!(!copy(false, Some(now - 89 * day)).offered(0, now));
        assert!(
            !copy(true, Some(0)).offered(0, now),
            "an active note uses it"
        );
        assert!(copy(false, None).offered(now - 91 * day, now));
        assert!(!copy(false, None).offered(now - 10 * day, now));
    }
}
