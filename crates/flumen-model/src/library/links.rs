use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::id::{Id, LinkId, SpaceId};
use crate::link::{Link, LinkFrom};

/// Every link, with the two lookups the pages need: a task's or session's
/// Spaces, and what points at a Space.
#[derive(Clone)]
pub(super) struct Links {
    all: BTreeMap<LinkId, Link>,
    pairs: BTreeMap<(LinkFrom, SpaceId), LinkId>,
    by_space: HashMap<SpaceId, BTreeSet<LinkId>>,
}

impl Links {
    pub(super) fn new(links: Vec<Link>) -> Links {
        let mut all = Links {
            all: BTreeMap::new(),
            pairs: BTreeMap::new(),
            by_space: HashMap::new(),
        };
        for link in links {
            all.insert(link);
        }
        all
    }

    pub(super) fn insert(&mut self, link: Link) {
        self.pairs.insert((link.from(), link.space()), link.id());
        self.by_space
            .entry(link.space())
            .or_default()
            .insert(link.id());
        self.all.insert(link.id(), link);
    }

    pub(super) fn remove(&mut self, id: LinkId) -> Option<Link> {
        let link = self.all.remove(&id)?;
        self.pairs.remove(&(link.from(), link.space()));
        if let Some(ids) = self.by_space.get_mut(&link.space()) {
            ids.remove(&id);
        }
        Some(link)
    }

    pub(super) fn find(&self, from: LinkFrom, space: SpaceId) -> Option<LinkId> {
        self.pairs.get(&(from, space)).copied()
    }

    /// What `from` links, oldest link first.
    pub(super) fn of(&self, from: LinkFrom) -> Vec<&Link> {
        let lowest = Id::from_bytes(&[0; 16]).expect("16 bytes");
        let highest = Id::from_bytes(&[0xff; 16]).expect("16 bytes");
        let mut links: Vec<&Link> = self
            .pairs
            .range((from, lowest)..=(from, highest))
            .map(|(_, id)| &self.all[id])
            .collect();
        links.sort_by_key(|link| link.id());
        links
    }

    /// What points at `space`, oldest link first.
    pub(super) fn to(&self, space: SpaceId) -> impl Iterator<Item = &Link> + '_ {
        self.by_space
            .get(&space)
            .into_iter()
            .flatten()
            .map(|id| &self.all[id])
    }
}
