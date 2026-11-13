use crate::id::TagId;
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
    /// Turns control characters (line breaks, tabs, NUL) into spaces and
    /// trims, as a Space's title does.
    pub fn parse(raw: &str) -> Result<TagName, TagNameError> {
        let flat: String = raw
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let trimmed = flat.trim();
        if trimmed.is_empty() {
            Err(TagNameError::Blank)
        } else if trimmed.chars().count() > TAG_NAME_MAX {
            Err(TagNameError::TooLong)
        } else {
            Ok(TagName(trimmed.to_owned()))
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
    fn names_that_differ_only_in_case_share_a_key() {
        let key = |text| TagName::parse(text).unwrap().key();
        assert_eq!(key("Études"), key("éTUDES"));
        assert_ne!(key("Work"), key("Works"));
    }
}
