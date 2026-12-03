//! A note's other names, **Also called**, and its own details, each a key
//! and a value. Both sit on the note's card beside its tags: changing them
//! is no undo step and doesn't move the note's edited time, as a tag
//! doesn't, and note history keeps them.

use super::{Library, Persist, Refused};
use crate::id::SpaceId;
use crate::space::{
    DETAILS_MAX, Detail, NAME_CHARS_MAX, NAMES_MAX, Space, Title, cut_chars, one_line,
};
use crate::vault::RESERVED_KEYS;

/// `raw` as other names for a note titled `title`: each made one line and
/// cut to `NAME_CHARS_MAX` characters, a blank one, one that is the title,
/// and a twin of an earlier one but for case left out, and no more than
/// `NAMES_MAX`.
pub(crate) fn other_names<'a>(
    title: Option<&Title>,
    raw: impl IntoIterator<Item = &'a str>,
) -> Vec<Title> {
    let title = title.map(|title| title.as_str().to_lowercase());
    let mut names: Vec<Title> = vec![];
    let parsed = raw
        .into_iter()
        .filter_map(|name| Title::parse(&cut_chars(&one_line(name), NAME_CHARS_MAX)));
    for name in parsed {
        if names.len() == NAMES_MAX {
            break;
        }
        let key = name.as_str().to_lowercase();
        if Some(&key) == title.as_ref() || names.iter().any(|n| n.as_str().to_lowercase() == key) {
            continue;
        }
        names.push(name);
    }
    names
}

/// `raw` as details, as `Detail::parse` cuts them: one with a blank key,
/// or a key front matter gives a meaning of its own (`RESERVED_KEYS`), left
/// out, and no more than `DETAILS_MAX`.
pub(crate) fn details_of<'a>(raw: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Detail> {
    raw.into_iter()
        .filter_map(|(key, value)| Detail::parse(key, value))
        .filter(|detail| !RESERVED_KEYS.contains(&detail.key().to_lowercase().as_str()))
        .take(DETAILS_MAX)
        .collect()
}

impl<P: Persist> Library<P> {
    /// Gives `space` `names` as its other names, in order, as `other_names`
    /// keeps them. Refused for the Inbox, a note in the Trash, or one that
    /// isn't there.
    pub fn set_space_names(&mut self, space: SpaceId, names: &[&str]) -> Result<(), Refused> {
        self.check_taggable(space)?;
        let title = self.spaces.get(&space).and_then(Space::title);
        let names = other_names(title, names.iter().copied());
        let mut batch = vec![];
        let named = !names.is_empty();
        self.change(space, &mut batch, |note| note.set_names(names));
        if named && !batch.is_empty() {
            self.unscratch(space, &mut batch);
        }
        self.commit(batch);
        Ok(())
    }

    /// Gives `space` `details`, in order, as `details_of` keeps them.
    /// Refused as `set_space_names` is.
    pub fn set_space_details(
        &mut self,
        space: SpaceId,
        details: &[(&str, &str)],
    ) -> Result<(), Refused> {
        self.check_taggable(space)?;
        let details = details_of(details.iter().copied());
        let mut batch = vec![];
        let held = !details.is_empty();
        self.change(space, &mut batch, |note| note.set_details(details));
        if held && !batch.is_empty() {
            self.unscratch(space, &mut batch);
        }
        self.commit(batch);
        Ok(())
    }

    /// Adds `name` after `space`'s other names, as `set_space_names` keeps
    /// it.
    pub fn add_space_name(&mut self, space: SpaceId, name: &str) -> Result<(), Refused> {
        let mut names = self.names_of(space);
        names.push(name.to_owned());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.set_space_names(space, &names)
    }

    /// Takes `space`'s other name at `place` off.
    pub fn remove_space_name(&mut self, space: SpaceId, place: usize) -> Result<(), Refused> {
        let mut names = self.names_of(space);
        if place < names.len() {
            names.remove(place);
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.set_space_names(space, &names)
    }

    /// Adds a detail after `space`'s others, or, when one has `key` but for
    /// case, gives that one `value`.
    pub fn add_space_detail(
        &mut self,
        space: SpaceId,
        key: &str,
        value: &str,
    ) -> Result<(), Refused> {
        let mut details = self.details_of_space(space);
        let wanted = crate::space::one_line(key).to_lowercase();
        match details
            .iter_mut()
            .find(|(own, _)| own.to_lowercase() == wanted)
        {
            Some(held) => held.1 = value.to_owned(),
            None => details.push((key.to_owned(), value.to_owned())),
        }
        let details: Vec<(&str, &str)> = details
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.set_space_details(space, &details)
    }

    /// Gives `space`'s detail at `place` `value`.
    pub fn set_space_detail_value(
        &mut self,
        space: SpaceId,
        place: usize,
        value: &str,
    ) -> Result<(), Refused> {
        let mut details = self.details_of_space(space);
        if let Some(held) = details.get_mut(place) {
            held.1 = value.to_owned();
        }
        let details: Vec<(&str, &str)> = details
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.set_space_details(space, &details)
    }

    /// Gives `space`'s detail at `place` the key `key`, keeping its value.
    /// When another of its details has `key` but for case, that one goes,
    /// as a note keeps a key once. Refused for a blank key and a key front
    /// matter gives a meaning of its own, which would drop the detail.
    pub fn rename_space_detail(
        &mut self,
        space: SpaceId,
        place: usize,
        key: &str,
    ) -> Result<(), Refused> {
        let wanted = crate::space::one_line(key);
        let lower = wanted.to_lowercase();
        if wanted.is_empty() || RESERVED_KEYS.contains(&lower.as_str()) {
            return Err(Refused);
        }
        let mut details = self.details_of_space(space);
        if place >= details.len() {
            return Err(Refused);
        }
        details[place].0 = wanted.clone();
        let mut k = 0;
        details.retain(|(own, _)| {
            let keep = k == place || own.to_lowercase() != lower;
            k += 1;
            keep
        });
        let details: Vec<(&str, &str)> = details
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.set_space_details(space, &details)
    }

    /// Takes `space`'s detail at `place` off.
    pub fn remove_space_detail(&mut self, space: SpaceId, place: usize) -> Result<(), Refused> {
        let mut details = self.details_of_space(space);
        if place < details.len() {
            details.remove(place);
        }
        let details: Vec<(&str, &str)> = details
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.set_space_details(space, &details)
    }

    fn names_of(&self, space: SpaceId) -> Vec<String> {
        self.spaces.get(&space).map_or_else(Vec::new, |note| {
            note.names().iter().map(|n| n.as_str().to_owned()).collect()
        })
    }

    fn details_of_space(&self, space: SpaceId) -> Vec<(String, String)> {
        self.spaces.get(&space).map_or_else(Vec::new, |note| {
            note.details()
                .iter()
                .map(|d| (d.key().to_owned(), d.value().to_owned()))
                .collect()
        })
    }

    /// The active notes, without the Inbox, one of whose other names holds
    /// every word of `query`, ignoring case, the one used last first, for a
    /// search that finds notes by them.
    pub fn notes_called(&self, query: &str) -> Vec<&Space> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return vec![];
        }
        let mut found: Vec<&Space> = self
            .spaces
            .values()
            .filter(|space| space.is_active() && !space.is_inbox())
            .filter(|space| {
                space.names().iter().any(|name| {
                    let name = name.as_str().to_lowercase();
                    words.iter().all(|word| name.contains(word.as_str()))
                })
            })
            .collect();
        found.sort_by_key(|space| std::cmp::Reverse((space.last_used(), space.id())));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Change, Snapshot};
    use crate::space::Layout;
    use crate::time::Timestamp;

    type Lib = Library<Vec<Vec<Change>>>;

    fn names(lib: &Lib, id: SpaceId) -> Vec<String> {
        lib.names_of(id)
    }

    #[test]
    fn names_and_details_change_one_at_a_time_and_find_the_note() {
        let t = Timestamp::from_millis;
        let mut lib: Lib = Library::open(Snapshot::default(), vec![], t(1000));
        let id = lib.create_space(Layout::Pages, t(1000));
        lib.rename_space(id, "Trip", t(1001));
        lib.add_space_name(id, "Holiday").unwrap();
        lib.add_space_name(id, "HOLIDAY").unwrap();
        lib.add_space_name(id, "trip").unwrap();
        lib.add_space_name(id, "Summer break").unwrap();
        assert_eq!(names(&lib, id), ["Holiday", "Summer break"]);
        lib.remove_space_name(id, 0).unwrap();
        assert_eq!(names(&lib, id), ["Summer break"]);

        lib.add_space_detail(id, "status", "draft").unwrap();
        lib.add_space_detail(id, "Status", "done").unwrap();
        lib.add_space_detail(id, "tags", "x").unwrap();
        lib.add_space_detail(id, "due", "").unwrap();
        lib.set_space_detail_value(id, 1, "2026-12-01").unwrap();
        let held: Vec<(String, String)> = lib.details_of_space(id);
        assert_eq!(
            held,
            [
                ("status".to_owned(), "done".to_owned()),
                ("due".to_owned(), "2026-12-01".to_owned())
            ],
            "one key once, and a reserved key left out"
        );
        // A key renames in place, and takes over one it now matches.
        lib.add_space_detail(id, "owner", "me").unwrap();
        lib.rename_space_detail(id, 2, "Lead").unwrap();
        assert_eq!(
            lib.details_of_space(id)[2],
            ("Lead".to_owned(), "me".to_owned())
        );
        lib.rename_space_detail(id, 2, "DUE").unwrap();
        assert_eq!(
            lib.details_of_space(id),
            [
                ("status".to_owned(), "done".to_owned()),
                ("DUE".to_owned(), "me".to_owned())
            ]
        );
        assert!(lib.rename_space_detail(id, 1, "  ").is_err());
        assert!(lib.rename_space_detail(id, 1, "tags").is_err());
        assert!(lib.rename_space_detail(id, 9, "x").is_err());
        lib.remove_space_detail(id, 1).unwrap();
        lib.remove_space_detail(id, 0).unwrap();
        lib.add_space_detail(id, "due", "2026-12-01").unwrap();
        assert_eq!(lib.details_of_space(id).len(), 1);

        let found: Vec<SpaceId> = lib.notes_called("summer").iter().map(|s| s.id()).collect();
        assert_eq!(found, [id]);
        assert!(lib.notes_called("winter").is_empty());
        assert!(lib.add_space_name(SpaceId::INBOX, "x").is_err());

        // No more than a note keeps, each cut to its length.
        let many: Vec<String> = (0..70).map(|n| format!("n{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        lib.set_space_names(id, &many).unwrap();
        assert_eq!(names(&lib, id).len(), crate::space::NAMES_MAX);
        let long = "x".repeat(500);
        lib.set_space_names(id, &[long.as_str()]).unwrap();
        assert_eq!(names(&lib, id)[0].len(), crate::space::NAME_CHARS_MAX);
        let keys: Vec<String> = (0..120).map(|n| format!("k{n}")).collect();
        let details: Vec<(&str, &str)> = keys.iter().map(|k| (k.as_str(), long.as_str())).collect();
        lib.set_space_details(id, &details).unwrap();
        let held = lib.details_of_space(id);
        assert_eq!(held.len(), crate::space::DETAILS_MAX);
        assert_eq!(
            held[0].1.len(),
            500,
            "a value up to VALUE_CHARS_MAX stays whole"
        );
    }
}
