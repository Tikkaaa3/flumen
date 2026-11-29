use crate::id::TagId;
use crate::space::{is_stored_line, one_line};
use crate::time::Timestamp;

/// The most characters a tag name holds.
pub const TAG_NAME_MAX: usize = 40;

/// Trimmed, one line, 1 to `TAG_NAME_MAX` characters, kept as typed. Two
/// names that differ only in case name one tag.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TagName(String);

/// Why text isn't a tag name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TagNameError {
    Blank,
    TooLong,
}

/// What two tag names are compared by: the name case-folded.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TagKey(String);

impl TagName {
    /// Typed text as a tag name, through `one_line`, as a Space's title.
    pub fn parse(raw: &str) -> Result<TagName, TagNameError> {
        TagName::checked(one_line(raw))
    }

    /// A name as a file holds it, kept exactly, so a name stored before
    /// `one_line` keeps its key and two stored tags never come to share one.
    pub fn from_stored(text: &str) -> Result<TagName, TagNameError> {
        if is_stored_line(text) {
            TagName::checked(text.to_owned())
        } else {
            Err(TagNameError::Blank)
        }
    }

    fn checked(line: String) -> Result<TagName, TagNameError> {
        if line.is_empty() {
            Err(TagNameError::Blank)
        } else if line.chars().count() > TAG_NAME_MAX {
            Err(TagNameError::TooLong)
        } else {
            Ok(TagName(line))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn key(&self) -> TagKey {
        TagKey(case_fold(&self.0))
    }
}

impl TagKey {
    /// The folded name, as storage compares it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Unicode full case folding, one character at a time: the upper case of
/// each, in lower case, twice, since the capital `ẞ` lowers to `ß`, which
/// only then uppers to `SS`. So `ß`, `ẞ` and `SS` all fold to `ss`, `ς` and
/// `Σ` to `σ`, and `ﬁ` to `fi`, where lower case alone keeps each pair
/// apart. Dotless `ı` folds to itself, as Unicode's folding has it, so
/// `ılık` and `ilik` stay two names.
fn case_fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars() {
        if c == 'ı' {
            folded.push(c);
        } else {
            folded.extend(
                c.to_uppercase()
                    .flat_map(char::to_lowercase)
                    .flat_map(char::to_uppercase)
                    .flat_map(char::to_lowercase),
            );
        }
    }
    folded
}

/// A tag chip's colour, from a calm fixed palette the theme draws in light
/// and dark.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TagColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
}

impl TagColor {
    /// The palette, in the order the swatch picker shows it.
    pub const ALL: [TagColor; 8] = [
        TagColor::Red,
        TagColor::Orange,
        TagColor::Yellow,
        TagColor::Green,
        TagColor::Teal,
        TagColor::Blue,
        TagColor::Purple,
        TagColor::Pink,
    ];

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            TagColor::Red => "red",
            TagColor::Orange => "orange",
            TagColor::Yellow => "yellow",
            TagColor::Green => "green",
            TagColor::Teal => "teal",
            TagColor::Blue => "blue",
            TagColor::Purple => "purple",
            TagColor::Pink => "pink",
        }
    }

    pub fn from_key(key: &str) -> Option<TagColor> {
        TagColor::ALL.into_iter().find(|color| color.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            TagColor::Red => "Red",
            TagColor::Orange => "Orange",
            TagColor::Yellow => "Yellow",
            TagColor::Green => "Green",
            TagColor::Teal => "Teal",
            TagColor::Blue => "Blue",
            TagColor::Purple => "Purple",
            TagColor::Pink => "Pink",
        }
    }

    /// The colour a tag takes from its name until one is picked: the same
    /// for names that differ only in case, and the same on every run.
    pub fn from_name(key: &TagKey) -> TagColor {
        // FNV-1a, which is stable across runs and builds, unlike std's
        // hasher.
        let hash = key.0.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        TagColor::ALL[hash as usize % TagColor::ALL.len()]
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tag {
    id: TagId,
    name: TagName,
    created_at: Timestamp,
    /// The colour picked for it, or `None` while it takes one from its
    /// name.
    color: Option<TagColor>,
}

impl Tag {
    pub fn from_stored(id: TagId, name: TagName, created_at: Timestamp) -> Tag {
        Tag {
            id,
            name,
            created_at,
            color: None,
        }
    }

    /// The same tag with `color` picked, or with none so it takes one from
    /// its name.
    pub fn with_color(self, color: Option<TagColor>) -> Tag {
        Tag { color, ..self }
    }

    pub(crate) fn new(name: TagName, now: Timestamp) -> Tag {
        Tag::from_stored(TagId::generate(), name, now)
    }

    pub fn id(&self) -> TagId {
        self.id
    }

    pub fn name(&self) -> &TagName {
        &self.name
    }

    pub fn key(&self) -> TagKey {
        self.name.key()
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// The colour picked for it, if one was.
    pub fn picked_color(&self) -> Option<TagColor> {
        self.color
    }

    /// The colour its chips show: the picked one, else its name's.
    pub fn color(&self) -> TagColor {
        self.color
            .unwrap_or_else(|| TagColor::from_name(&self.key()))
    }

    /// True when it changed.
    pub(crate) fn set_color(&mut self, color: Option<TagColor>) -> bool {
        std::mem::replace(&mut self.color, color) != color
    }

    pub(crate) fn rename(&mut self, name: TagName) {
        self.name = name;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_trimmed_flattened_and_kept_as_typed() {
        assert_eq!(
            TagName::parse("  Deep\nWork ").map(|n| n.0),
            Ok("Deep Work".to_owned())
        );
        assert_eq!(TagName::parse(" \t\n"), Err(TagNameError::Blank));
        assert_eq!(TagName::parse(""), Err(TagNameError::Blank));
    }

    #[test]
    fn a_name_holds_at_most_forty_characters() {
        let forty = "é".repeat(40);
        assert_eq!(
            TagName::parse(&forty).map(|n| n.0),
            Ok(forty.clone()),
            "forty two-byte characters fit"
        );
        assert_eq!(
            TagName::parse(&format!("{forty}x")),
            Err(TagNameError::TooLong)
        );
        assert_eq!(
            TagName::parse(&format!("  {forty}  ")).map(|n| n.0),
            Ok(forty),
            "the space trimmed away doesn't count"
        );
    }

    #[test]
    fn typed_names_that_differ_only_in_white_space_are_one_name() {
        let parsed = |raw| TagName::parse(raw).map(|n| n.0);
        assert_eq!(parsed("Deep  Work"), Ok("Deep Work".to_owned()));
        assert_eq!(parsed("Deep\u{2028}Work"), Ok("Deep Work".to_owned()));
        assert_eq!(
            TagName::parse("deep \t work").unwrap().key(),
            TagName::parse("Deep Work").unwrap().key()
        );
        assert_eq!(
            parsed(&format!("{}  b", "a".repeat(38))),
            Ok(format!("{} b", "a".repeat(38))),
            "a collapsed run counts as one character toward forty"
        );
    }

    #[test]
    fn a_stored_name_is_kept_exactly_so_its_key_never_moves() {
        let stored = TagName::from_stored("Deep  Work").unwrap();
        assert_eq!(stored.as_str(), "Deep  Work");
        assert_ne!(
            stored.key(),
            TagName::parse("Deep Work").unwrap().key(),
            "two stored tags that differed by a space never come to share a key"
        );
        assert_eq!(TagName::from_stored(" x"), Err(TagNameError::Blank));
        assert_eq!(TagName::from_stored("a\tb"), Err(TagNameError::Blank));
        assert_eq!(
            TagName::from_stored(&"é".repeat(41)),
            Err(TagNameError::TooLong)
        );
    }

    #[test]
    fn a_tag_takes_a_steady_colour_from_its_name_until_one_is_picked() {
        let tag = |text| {
            Tag::from_stored(
                TagId::from_bytes(&[1; 16]).unwrap(),
                TagName::parse(text).unwrap(),
                Timestamp::from_millis(0),
            )
        };
        assert_eq!(
            tag("Work").color(),
            tag("WORK").color(),
            "case doesn't count"
        );
        assert_eq!(
            TagColor::from_name(&TagName::parse("Work").unwrap().key()),
            tag("Work").color(),
            "the same name gives the same colour"
        );
        let names = [
            "work", "home", "study", "scratch", "ideas", "books", "music", "travel",
        ];
        let colors: std::collections::HashSet<TagColor> =
            names.iter().map(|name| tag(name).color()).collect();
        assert!(
            colors.len() > 2,
            "names spread over the palette: {colors:?}"
        );
        let picked = tag("Work").with_color(Some(TagColor::Teal));
        assert_eq!(picked.color(), TagColor::Teal);
        assert_eq!(picked.picked_color(), Some(TagColor::Teal));
        for color in TagColor::ALL {
            assert_eq!(TagColor::from_key(color.key()), Some(color));
        }
        assert_eq!(TagColor::from_key("grey"), None);
    }

    #[test]
    fn names_that_differ_only_in_case_share_a_key() {
        let key = |text| TagName::parse(text).unwrap().key();
        assert_eq!(key("Études"), key("éTUDES"));
        assert_ne!(key("Work"), key("Works"));
        // Full case folding, where lower case alone keeps each pair apart.
        assert_eq!(key("Straße"), key("STRASSE"));
        assert_eq!(key("straẞe"), key("strasse"));
        assert_eq!(key("ΟΔΟΣ"), key("οδος"));
        assert_eq!(key("ﬁle"), key("FILE"));
        assert_eq!(key("\u{390}"), key("\u{399}\u{308}\u{301}"));
        // Dotless i is its own letter, as Unicode folds it.
        assert_ne!(key("ılık"), key("ilik"));
        assert_eq!(key("ILIK"), key("ilik"));
    }
}
