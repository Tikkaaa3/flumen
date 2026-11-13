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

/// What two tag names are compared by: the name in lower case.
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
        TagKey(self.0.to_lowercase())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tag {
    id: TagId,
    name: TagName,
    created_at: Timestamp,
}

impl Tag {
    pub fn from_stored(id: TagId, name: TagName, created_at: Timestamp) -> Tag {
        Tag {
            id,
            name,
            created_at,
        }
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
    fn names_that_differ_only_in_case_share_a_key() {
        let key = |text| TagName::parse(text).unwrap().key();
        assert_eq!(key("Études"), key("éTUDES"));
        assert_ne!(key("Work"), key("Works"));
    }
}
