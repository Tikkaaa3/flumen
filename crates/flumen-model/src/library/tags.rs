use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use super::{Change, Library, Persist};
use crate::id::{SpaceId, TagId};
use crate::space::{Cover, Space};
use crate::tag::{Tag, TagKey, TagName};
use crate::time::Timestamp;

/// How far back `SpacesView::Recent` reaches: 14 days.
pub const RECENT_WINDOW_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// The Spaces page's tabs.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum SpacesView {
    /// Newest first.
    #[default]
    All,
    /// Used within `RECENT_WINDOW_MS` of now, the one used last first.
    Recent,
    /// Starred, the one used last first.
    Favorites,
}

/// Which Spaces the Spaces page lists. A Space must carry every tag in
/// `tags`, so a tag no Space carries matches nothing.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct SpaceFilter {
    pub view: SpacesView,
    pub tags: BTreeSet<TagId>,
}

/// What `Library::rename_tag` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Renamed {
    /// The tag kept its id and took the name.
    InPlace,
    /// Another tag already had the name. The renamed tag is gone, and every
    /// Space that carried it carries `into`, which took the name as typed.
    Merged { into: TagId },
}

/// A tag or star verb changed nothing: its Space is the Inbox, trashed, or
/// unknown, or its tag is unknown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Refused;

/// Every tag, findable by id and by key. Keyed by key as well as by id, so
/// two tags with one key can't both be held.
#[derive(Clone)]
pub(super) struct Tags {
    by_id: BTreeMap<TagId, Tag>,
    by_key: BTreeMap<TagKey, TagId>,
}

impl Tags {
    /// Trusts that no two of `tags` share a key, which the store checks.
    pub(super) fn new(tags: Vec<Tag>) -> Tags {
        let mut held = Tags {
            by_id: BTreeMap::new(),
            by_key: BTreeMap::new(),
        };
        for tag in tags {
            held.insert(tag);
        }
        held
    }

    pub(super) fn get(&self, id: TagId) -> Option<&Tag> {
        self.by_id.get(&id)
    }

    pub(super) fn find(&self, key: &TagKey) -> Option<TagId> {
        self.by_key.get(key).copied()
    }

    /// Adds the tag, or replaces the one with its id.
    pub(super) fn insert(&mut self, tag: Tag) {
        if let Some(old) = self.by_id.get(&tag.id()) {
            self.by_key.remove(&old.key());
        }
        self.by_key.insert(tag.key(), tag.id());
        self.by_id.insert(tag.id(), tag);
    }

    pub(super) fn remove(&mut self, id: TagId) {
        if let Some(tag) = self.by_id.remove(&id) {
            self.by_key.remove(&tag.key());
        }
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = TagId> + '_ {
        self.by_id.keys().copied()
    }
}

impl<P: Persist> Library<P> {
    /// Every tag, by key, so names that differ only in case sort together.
    pub fn tags(&self) -> impl Iterator<Item = &Tag> {
        self.tags.by_key.values().map(|id| &self.tags.by_id[id])
    }

    pub fn tag(&self, id: TagId) -> Option<&Tag> {
        self.tags.get(id)
    }

    /// The active Spaces `filter` keeps, without the Inbox, in its view's
    /// order. Recent keeps a Space used at exactly `RECENT_WINDOW_MS` ago.
    pub fn spaces(&self, filter: &SpaceFilter, now: Timestamp) -> Vec<&Space> {
        let since = Timestamp::from_millis(now.as_millis().saturating_sub(RECENT_WINDOW_MS));
        let mut spaces: Vec<&Space> = self
            .spaces
            .values()
            .filter(|space| {
                space.is_active()
                    && !space.is_inbox()
                    && filter.tags.is_subset(space.tags())
                    && match filter.view {
                        SpacesView::All => true,
                        SpacesView::Recent => space.last_used() >= since,
                        SpacesView::Favorites => space.is_favorite(),
                    }
            })
            .collect();
        match filter.view {
            SpacesView::All => spaces.sort_by_key(|s| Reverse((s.created_at(), s.id()))),
            SpacesView::Recent | SpacesView::Favorites => {
                spaces.sort_by_key(|s| Reverse((s.last_used(), s.id())))
            }
        }
        spaces
    }

    /// Puts the tag whose key matches `name` on the Space, making the tag
    /// when there is none. An existing tag keeps its name as first typed.
    pub fn tag_space(
        &mut self,
        space: SpaceId,
        name: &TagName,
        now: Timestamp,
    ) -> Result<TagId, Refused> {
        self.check_taggable(space)?;
        let mut batch = vec![];
        let tag = match self.tags.find(&name.key()) {
            Some(tag) => tag,
            None => {
                let tag = Tag::new(name.clone(), now);
                self.tags.insert(tag.clone());
                batch.push(Change::Tag(tag.clone()));
                tag.id()
            }
        };
        self.change(space, &mut batch, |space| space.add_tag(tag));
        if !batch.is_empty() && self.scratch_tag() != Some(tag) {
            self.unscratch(space, &mut batch);
        }
        self.commit(batch);
        Ok(tag)
    }

    /// Takes the tag off the Space, and removes the tag when no other Space
    /// carries it.
    pub fn untag_space(&mut self, space: SpaceId, tag: TagId) -> Result<(), Refused> {
        self.check_taggable(space)?;
        self.tags.get(tag).ok_or(Refused)?;
        let mut batch = vec![];
        self.change(space, &mut batch, |space| space.remove_tag(tag));
        if !self
            .spaces
            .values()
            .any(|space| space.tags().contains(&tag))
        {
            self.tags.remove(tag);
            batch.push(Change::TagRemoved { id: tag });
        }
        self.commit(batch);
        Ok(())
    }

    /// Renames the tag. When another tag has the name's key, the two merge
    /// into that other tag, which takes the name as typed.
    pub fn rename_tag(&mut self, tag: TagId, name: &TagName) -> Result<Renamed, Refused> {
        let renamed = self.tags.get(tag).ok_or(Refused)?;
        let survivor = match self.tags.find(&name.key()) {
            Some(other) if other != tag => other,
            _ => {
                if renamed.name() != name {
                    let mut renamed = renamed.clone();
                    renamed.rename(name.clone());
                    self.tags.insert(renamed.clone());
                    self.commit(vec![Change::Tag(renamed)]);
                }
                return Ok(Renamed::InPlace);
            }
        };
        let mut batch = self.strip(tag, Some(survivor));
        let kept = &self.tags.by_id[&survivor];
        if kept.name() != name {
            let mut kept = kept.clone();
            kept.rename(name.clone());
            self.tags.insert(kept.clone());
            batch.push(Change::Tag(kept));
        }
        self.commit(batch);
        Ok(Renamed::Merged { into: survivor })
    }

    /// Takes the tag off every Space, trashed ones too, and removes it.
    pub fn delete_tag(&mut self, tag: TagId) -> Result<(), Refused> {
        self.tags.get(tag).ok_or(Refused)?;
        let batch = self.strip(tag, None);
        self.commit(batch);
        Ok(())
    }

    /// Stars or unstars the Space. It doesn't move `updated_at`.
    pub fn set_favorite(&mut self, space: SpaceId, favorite: bool) -> Result<(), Refused> {
        self.check_taggable(space)?;
        let mut batch = vec![];
        self.change(space, &mut batch, |space| space.set_favorite(favorite));
        self.commit(batch);
        Ok(())
    }

    /// Gives a note page a cover, or with `None` takes it off. Only an
    /// active note page other than the Inbox takes one. It doesn't move
    /// `updated_at`.
    pub fn set_cover(&mut self, space: SpaceId, cover: Option<Cover>) -> Result<(), Refused> {
        let fits = self.spaces.get(&space).is_some_and(|it| {
            it.layout() == crate::Layout::Pages && it.is_active() && !it.is_inbox()
        });
        if !fits {
            return Err(Refused);
        }
        let mut batch = vec![];
        self.change(space, &mut batch, |space| space.set_cover(cover));
        self.commit(batch);
        Ok(())
    }

    /// Removes held tags that no Space carries, persisting the removal. A
    /// file only holds one when it was edited by hand.
    pub(super) fn drop_unused_tags(&mut self) {
        let carried: BTreeSet<TagId> = self
            .spaces
            .values()
            .flat_map(|space| space.tags().iter().copied())
            .collect();
        let unused: Vec<TagId> = self.tags.ids().filter(|id| !carried.contains(id)).collect();
        let mut batch = vec![];
        for id in unused {
            self.tags.remove(id);
            batch.push(Change::TagRemoved { id });
        }
        self.commit(batch);
    }

    /// Takes `tag` off every Space, putting `instead` on each one that had
    /// it, and removes `tag`. Returns the batch so far.
    fn strip(&mut self, tag: TagId, instead: Option<TagId>) -> Vec<Change> {
        let mut batch = vec![];
        for space in self.spaces.values_mut() {
            if space.remove_tag(tag) {
                if let Some(instead) = instead {
                    space.add_tag(instead);
                }
                batch.push(Change::Space(space.clone()));
            }
        }
        self.tags.remove(tag);
        batch.push(Change::TagRemoved { id: tag });
        batch
    }

    /// Only an active Space other than the Inbox takes a tag or a star.
    pub(super) fn check_taggable(&self, space: SpaceId) -> Result<(), Refused> {
        match self.spaces.get(&space) {
            Some(space) if space.is_active() && !space.is_inbox() => Ok(()),
            _ => Err(Refused),
        }
    }
}
