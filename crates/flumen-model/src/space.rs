use std::collections::BTreeSet;

use crate::id::{FolderId, SpaceId, TagId};
use crate::image::ImageHash;
use crate::time::Timestamp;

/// A note page's cover: an image from the data folder's images, shown as
/// a banner above its title, and the part of it the banner keeps in view
/// when the image is taller than the banner.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Cover {
    pub image: ImageHash,
    /// How far down the image the banner's middle sits, in thousandths:
    /// 0 shows its top, 500 its middle, 1000 its bottom.
    focus: u16,
}

impl Cover {
    /// The most `focus` goes to, the image's bottom.
    pub const FOCUS_MAX: u16 = 1000;

    /// A cover of `image` kept at `focus` of the way down, from 0 to 1;
    /// anything else is held to that range, and what isn't a number is
    /// the middle.
    pub fn new(image: ImageHash, focus: f32) -> Cover {
        let focus = match focus.is_finite() {
            true => (focus.clamp(0., 1.) * f32::from(Cover::FOCUS_MAX)).round() as u16,
            false => Cover::FOCUS_MAX / 2,
        };
        Cover { image, focus }
    }

    /// How far down the image the banner's middle sits, from 0 to 1.
    pub fn focus(self) -> f32 {
        f32::from(self.focus) / f32::from(Cover::FOCUS_MAX)
    }

    /// The focal point in thousandths, as the store writes it.
    pub fn focus_units(self) -> u16 {
        self.focus
    }

    /// The cover a stored row names; `None` past `FOCUS_MAX`.
    pub fn from_stored(image: ImageHash, focus: u16) -> Option<Cover> {
        (focus <= Cover::FOCUS_MAX).then_some(Cover { image, focus })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    Pages,
    Canvas,
    /// A PDF note, which shows its file. Its file record is a `PdfFile`.
    Pdf,
}

impl Layout {
    /// Whether things sit at free places, as on a note space: a canvas, and
    /// a PDF note, whose marks sit on its pages.
    pub fn is_free(self) -> bool {
        matches!(self, Layout::Canvas | Layout::Pdf)
    }
}

/// Whether a Space is live or in the Trash. A trashed Space keeps every
/// field, so restoring it only flips this back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lifecycle {
    Active,
    Trashed { at: Timestamp },
}

/// Trimmed, non-empty, single line. An untitled Space has `None`, never a
/// stored "Untitled".
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Title(String);

/// Typed text as one line: every run of white space or control characters
/// (line and paragraph separators, tabs, NUL) becomes one space, and the
/// ends are trimmed, so "Deep  Work" and "Deep Work" are one name. A
/// character that hides text ([`hides_text`]) goes.
pub(crate) fn one_line(raw: &str) -> String {
    let raw = without_hiding(raw);
    raw.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A character that carries text no one sees, or turns the text around it
/// so it reads otherwise than it is: a Unicode tag (U+E0000 to U+E007F),
/// or a text-direction embedding, override, or isolate. Names (titles,
/// folder names, image descriptions) never keep one, and AI writes to
/// note text lose them.
pub fn hides_text(c: char) -> bool {
    matches!(c as u32, 0xE0000..=0xE007F | 0x202A..=0x202E | 0x2066..=0x2069)
}

/// The byte ranges of `text` that hide text ([`hides_text`]), but not an
/// emoji flag of a region, as Scotland's: a black flag, two to five tag
/// letters or digits (the region's code), and the cancel tag. Those show
/// as the flag, and carry no more than its code.
pub fn hiding_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    const BLACK_FLAG: char = '\u{1F3F4}';
    const CANCEL_TAG: char = '\u{E007F}';
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let tag_code = |c: char| matches!(c as u32, 0xE0030..=0xE0039 | 0xE0061..=0xE007A);
    let mut out = Vec::new();
    let mut ix = 0;
    while ix < chars.len() {
        let (at, c) = chars[ix];
        if c == BLACK_FLAG {
            let code = chars[ix + 1..]
                .iter()
                .take_while(|(_, c)| tag_code(*c))
                .count();
            if (2..=5).contains(&code)
                && chars
                    .get(ix + 1 + code)
                    .is_some_and(|(_, c)| *c == CANCEL_TAG)
            {
                ix += code + 2;
                continue;
            }
        }
        if hides_text(c) {
            out.push(at..at + c.len_utf8());
        }
        ix += 1;
    }
    out
}

/// `text` without what [`hiding_spans`] finds.
pub fn without_hiding(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for span in hiding_spans(text) {
        out.push_str(&text[from..span.start]);
        from = span.end;
    }
    out.push_str(&text[from..]);
    out
}

/// Text a file may hold as a title or a tag name: non-empty, trimmed, and
/// with no control character. Files from before `one_line` can hold runs of
/// spaces, so the stored rule is looser than what `parse` makes.
pub(crate) fn is_stored_line(text: &str) -> bool {
    !text.is_empty() && text.trim() == text && !text.chars().any(char::is_control)
}

/// The most other names a note keeps.
pub const NAMES_MAX: usize = 50;
/// The most details a note keeps.
pub const DETAILS_MAX: usize = 100;
/// The most characters of another name, of a detail's key, and of its value.
pub const NAME_CHARS_MAX: usize = 200;
pub const KEY_CHARS_MAX: usize = 100;
pub const VALUE_CHARS_MAX: usize = 1000;

/// `text` cut to at most `max` characters, trimmed again.
pub(crate) fn cut_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => text[..at].trim_end().to_owned(),
        None => text.to_owned(),
    }
}

/// One of a note's own details: a key, one line, and its value, one line
/// that may be empty, as `status: draft`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Detail {
    key: Title,
    value: String,
}

impl Detail {
    /// A typed key and value, each through `one_line` and cut to
    /// `KEY_CHARS_MAX` and `VALUE_CHARS_MAX` characters. `None` when the
    /// key is blank.
    pub fn parse(key: &str, value: &str) -> Option<Detail> {
        Some(Detail {
            key: Title::parse(&cut_chars(&one_line(key), KEY_CHARS_MAX))?,
            value: cut_chars(&one_line(value), VALUE_CHARS_MAX),
        })
    }

    /// A detail as a file holds it, kept exactly. `None` when the key
    /// breaks the stored rule or the value holds a control character.
    pub fn from_stored(key: &str, value: &str) -> Option<Detail> {
        let key = Title::from_stored(key)?;
        (!value.chars().any(char::is_control)).then(|| Detail {
            key,
            value: value.to_owned(),
        })
    }

    pub fn key(&self) -> &str {
        self.key.as_str()
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

impl Title {
    /// Typed text as a title, through `one_line`. Returns `None` when
    /// nothing is left.
    pub fn parse(raw: &str) -> Option<Title> {
        let line = one_line(raw);
        (!line.is_empty()).then_some(Title(line))
    }

    /// A title as a file holds it, kept exactly. `None` when the text breaks
    /// the stored rule.
    pub fn from_stored(text: &str) -> Option<Title> {
        is_stored_line(text).then(|| Title(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A Space's layout is fixed by its constructor and has no setter.
///
/// ```
/// use flumen_model::{Layout, Space};
/// fn read(space: &Space) -> Layout { space.layout() }
/// ```
///
/// ```compile_fail
/// use flumen_model::{Layout, Space};
/// fn change(space: &mut Space) { space.layout = Layout::Canvas; }
/// ```
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Space {
    id: SpaceId,
    layout: Layout,
    title: Option<Title>,
    lifecycle: Lifecycle,
    created_at: Timestamp,
    updated_at: Timestamp,
    /// When a person last opened it. Restoring the open Space at launch
    /// doesn't count.
    opened_at: Option<Timestamp>,
    favorite: bool,
    tags: BTreeSet<TagId>,
    /// Whether its title follows the first line of its text. A new note's
    /// does until it is renamed, which fixes the name.
    auto_title: bool,
    /// The folder of the notes bar's tree it sits in, or `None` at the top
    /// level.
    folder: Option<FolderId>,
    /// Its other names, **Also called**, which links and search find it
    /// by, in the order it shows them. None is its title or another's twin
    /// but for case.
    names: Vec<Title>,
    /// Its own details, each a key and a value, in the order it shows them.
    details: Vec<Detail>,
    /// The banner above a note page's title, if it has one.
    cover: Option<Cover>,
}

impl Space {
    /// Rebuilds a stored Space. `None` when a time comes before `created_at`,
    /// or for an Inbox that is trashed, a canvas, starred, or tagged.
    #[expect(clippy::too_many_arguments, reason = "one argument per stored column")]
    pub fn from_stored(
        id: SpaceId,
        layout: Layout,
        title: Option<Title>,
        lifecycle: Lifecycle,
        created_at: Timestamp,
        updated_at: Timestamp,
        opened_at: Option<Timestamp>,
        favorite: bool,
        tags: BTreeSet<TagId>,
    ) -> Option<Space> {
        let trashed_in_order = match lifecycle {
            Lifecycle::Active => true,
            Lifecycle::Trashed { at } => at >= created_at,
        };
        let inbox_fits = id != SpaceId::INBOX
            || (layout == Layout::Pages
                && lifecycle == Lifecycle::Active
                && !favorite
                && tags.is_empty());
        (updated_at >= created_at && trashed_in_order && inbox_fits).then_some(Space {
            id,
            layout,
            title,
            lifecycle,
            created_at,
            updated_at,
            opened_at,
            favorite,
            tags,
            auto_title: false,
            folder: None,
            names: vec![],
            details: vec![],
            cover: None,
        })
    }

    /// The same Space with the cover its row names. Only a note page shows
    /// one, so the Inbox and the other layouts take none.
    pub fn with_cover(self, cover: Option<Cover>) -> Space {
        let cover = cover.filter(|_| self.layout == Layout::Pages && !self.is_inbox());
        Space { cover, ..self }
    }

    /// The banner above a note page's title.
    pub fn cover(&self) -> Option<Cover> {
        self.cover
    }

    /// True when it changed. Like a star, a cover doesn't move
    /// `updated_at`.
    pub(crate) fn set_cover(&mut self, cover: Option<Cover>) -> bool {
        std::mem::replace(&mut self.cover, cover) != cover
    }

    /// The same Space with its title following its first line, or fixed.
    /// A stored Space's title is fixed unless its row says otherwise. The
    /// Inbox's never follows.
    pub fn with_auto_title(self, auto_title: bool) -> Space {
        Space {
            auto_title: auto_title && !self.is_inbox(),
            ..self
        }
    }

    /// The same Space in `folder`, as its row says.
    pub fn with_folder(self, folder: Option<FolderId>) -> Space {
        Space { folder, ..self }
    }

    /// The same Space with its other names and details, as its rows say.
    /// The Inbox takes none.
    pub fn with_names(self, names: Vec<Title>, details: Vec<Detail>) -> Space {
        match self.is_inbox() {
            true => self,
            false => Space {
                names,
                details,
                ..self
            },
        }
    }

    /// Its other names, **Also called**, in order.
    pub fn names(&self) -> &[Title] {
        &self.names
    }

    /// Its own details, in order.
    pub fn details(&self) -> &[Detail] {
        &self.details
    }

    /// True when they changed. Like a tag, an other name or a detail
    /// doesn't move `updated_at`.
    pub(crate) fn set_names(&mut self, names: Vec<Title>) -> bool {
        std::mem::replace(&mut self.names, names) != self.names
    }

    /// True when they changed.
    pub(crate) fn set_details(&mut self, details: Vec<Detail>) -> bool {
        std::mem::replace(&mut self.details, details) != self.details
    }

    /// The folder it sits in, or `None` at the top level.
    pub fn folder(&self) -> Option<FolderId> {
        self.folder
    }

    /// True when it changed.
    pub(crate) fn set_folder(&mut self, folder: Option<FolderId>) -> bool {
        std::mem::replace(&mut self.folder, folder) != folder
    }

    /// Whether its title follows the first line of its text, as a note no
    /// one has named does.
    pub fn auto_title(&self) -> bool {
        self.auto_title
    }

    pub fn id(&self) -> SpaceId {
        self.id
    }

    /// The Inbox is always an active Pages Space.
    pub fn is_inbox(&self) -> bool {
        self.id == SpaceId::INBOX
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn title(&self) -> Option<&Title> {
        self.title.as_ref()
    }

    pub fn lifecycle(&self) -> Lifecycle {
        self.lifecycle
    }

    pub fn is_active(&self) -> bool {
        self.lifecycle == Lifecycle::Active
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn opened_at(&self) -> Option<Timestamp> {
        self.opened_at
    }

    /// Starred, so it shows under Favorites.
    pub fn is_favorite(&self) -> bool {
        self.favorite
    }

    pub fn tags(&self) -> &BTreeSet<TagId> {
        &self.tags
    }

    /// The later of its last change and its last opening, so a Space that
    /// was only read counts as used.
    pub fn last_used(&self) -> Timestamp {
        self.opened_at
            .map_or(self.updated_at, |at| at.max(self.updated_at))
    }

    pub(crate) fn new(layout: Layout, now: Timestamp) -> Space {
        Space {
            id: SpaceId::generate(),
            layout,
            title: None,
            lifecycle: Lifecycle::Active,
            created_at: now,
            updated_at: now,
            opened_at: None,
            favorite: false,
            tags: BTreeSet::new(),
            auto_title: true,
            folder: None,
            names: vec![],
            details: vec![],
            cover: None,
        }
    }

    /// A rename: `Some` fixes the title, and `None` hands it back to the
    /// first line. True when it changed.
    pub(crate) fn set_auto_title(&mut self, auto_title: bool) -> bool {
        std::mem::replace(&mut self.auto_title, auto_title) != auto_title
    }

    /// Sets the title the first line gives, without moving `updated_at`:
    /// the edit that changed the line already moved it. True when it
    /// changed.
    pub(crate) fn follow_first_line(&mut self, title: Option<Title>) -> bool {
        if self.title == title {
            return false;
        }
        self.title = title;
        true
    }

    /// True when it changed. Neither this nor the tag setters move
    /// `updated_at`, so starring or tagging doesn't move a Space in Recent.
    pub(crate) fn set_favorite(&mut self, favorite: bool) -> bool {
        std::mem::replace(&mut self.favorite, favorite) != favorite
    }

    /// True when it changed.
    pub(crate) fn add_tag(&mut self, tag: TagId) -> bool {
        self.tags.insert(tag)
    }

    /// True when it changed.
    pub(crate) fn remove_tag(&mut self, tag: TagId) -> bool {
        self.tags.remove(&tag)
    }

    pub(crate) fn open(&mut self, now: Timestamp) {
        self.opened_at = Some(now);
    }

    pub(crate) fn set_title(&mut self, title: Option<Title>, now: Timestamp) {
        self.title = title;
        self.touch(now);
    }

    pub(crate) fn trash(&mut self, now: Timestamp) {
        self.lifecycle = Lifecycle::Trashed {
            at: now.max(self.created_at),
        };
        self.touch(now);
    }

    pub(crate) fn restore(&mut self, now: Timestamp) {
        self.lifecycle = Lifecycle::Active;
        self.touch(now);
    }

    // The clock can move back. Clamping keeps every time at or after
    // `created_at`, which the database checks, so a clock change can't make
    // saves fail.
    pub(crate) fn touch(&mut self, now: Timestamp) {
        self.updated_at = now.max(self.updated_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_parse_trims_and_flattens() {
        assert_eq!(
            Title::parse("  Notes\n ").map(|t| t.0),
            Some("Notes".to_owned()),
            "outer whitespace is trimmed"
        );
        assert_eq!(
            Title::parse("a\nb\0c\td").map(|t| t.0),
            Some("a b c d".to_owned()),
            "inner control characters become spaces"
        );
        assert_eq!(
            Title::parse(" \n\t\u{3000} "),
            None,
            "blank text is untitled"
        );
        assert_eq!(Title::parse(""), None, "empty text is untitled");
    }

    #[test]
    fn title_parse_makes_each_run_of_white_space_one_space() {
        let parsed = |raw| Title::parse(raw).map(|t| t.0);
        assert_eq!(parsed("Q3  plan"), Some("Q3 plan".to_owned()));
        assert_eq!(parsed("a\u{2028}b\u{2029}c"), Some("a b c".to_owned()));
        assert_eq!(parsed("a \t\n b"), Some("a b".to_owned()));
        assert_eq!(parsed("a\u{3000}\u{a0}b"), Some("a b".to_owned()));
    }

    #[test]
    fn a_stored_title_is_kept_exactly_when_it_meets_the_stored_rule() {
        let stored = |text| Title::from_stored(text).map(|t| t.0);
        assert_eq!(
            stored("Q3  plan"),
            Some("Q3  plan".to_owned()),
            "a file from before runs were collapsed still opens"
        );
        assert_eq!(stored("a\u{2028}b"), Some("a\u{2028}b".to_owned()));
        assert_eq!(stored(""), None);
        assert_eq!(stored(" Notes"), None, "untrimmed");
        assert_eq!(stored("a\nb"), None, "a control character");
    }

    #[test]
    fn from_stored_rejects_times_before_creation() {
        let id = SpaceId::from_bytes(&[1; 16]).unwrap();
        let t = Timestamp::from_millis;
        let stored = |lifecycle, created, updated| {
            Space::from_stored(
                id,
                Layout::Pages,
                None,
                lifecycle,
                t(created),
                t(updated),
                None,
                false,
                BTreeSet::new(),
            )
        };
        assert!(
            stored(Lifecycle::Active, 10, 10).is_some(),
            "equal times load"
        );
        assert!(
            stored(Lifecycle::Active, 10, 9).is_none(),
            "update before creation"
        );
        assert!(
            stored(Lifecycle::Trashed { at: t(9) }, 10, 12).is_none(),
            "trash before creation"
        );
    }

    #[test]
    fn from_stored_takes_the_inbox_only_as_an_active_pages_space() {
        let t = Timestamp::from_millis;
        let inbox = |layout, lifecycle| {
            Space::from_stored(
                SpaceId::INBOX,
                layout,
                None,
                lifecycle,
                t(0),
                t(5),
                None,
                false,
                BTreeSet::new(),
            )
            .map(|space| space.is_inbox())
        };
        assert_eq!(inbox(Layout::Pages, Lifecycle::Active), Some(true));
        assert_eq!(inbox(Layout::Canvas, Lifecycle::Active), None, "a canvas");
        assert_eq!(
            inbox(Layout::Pages, Lifecycle::Trashed { at: t(3) }),
            None,
            "trashed"
        );
        let other = Space::from_stored(
            SpaceId::from_bytes(&[1; 16]).unwrap(),
            Layout::Canvas,
            None,
            Lifecycle::Trashed { at: t(3) },
            t(0),
            t(5),
            None,
            false,
            BTreeSet::new(),
        );
        assert_eq!(other.map(|space| space.is_inbox()), Some(false));
    }

    #[test]
    fn from_stored_takes_no_star_or_tag_on_the_inbox() {
        let t = Timestamp::from_millis;
        let stored = |id, favorite, tags: &[u8]| {
            Space::from_stored(
                id,
                Layout::Pages,
                None,
                Lifecycle::Active,
                t(0),
                t(0),
                None,
                favorite,
                tags.iter()
                    .map(|n| TagId::from_bytes(&[*n; 16]).unwrap())
                    .collect(),
            )
            .is_some()
        };
        let other = SpaceId::from_bytes(&[1; 16]).unwrap();
        assert!(!stored(SpaceId::INBOX, true, &[]), "a starred Inbox");
        assert!(!stored(SpaceId::INBOX, false, &[7]), "a tagged Inbox");
        assert!(stored(SpaceId::INBOX, false, &[]), "the plain Inbox");
        assert!(stored(other, true, &[7, 8]), "any other Space takes both");
    }

    #[test]
    fn last_use_is_the_later_of_the_last_change_and_the_last_opening() {
        let t = Timestamp::from_millis;
        let used = |updated, opened: Option<i64>| {
            Space::from_stored(
                SpaceId::from_bytes(&[1; 16]).unwrap(),
                Layout::Pages,
                None,
                Lifecycle::Active,
                t(10),
                t(updated),
                opened.map(t),
                false,
                BTreeSet::new(),
            )
            .unwrap()
            .last_used()
        };
        assert_eq!(used(50, None), t(50), "never opened");
        assert_eq!(used(50, Some(70)), t(70), "read after its last change");
        assert_eq!(used(50, Some(20)), t(50), "changed after it was opened");
    }
}
