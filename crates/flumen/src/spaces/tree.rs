//! The notes bar's tree: the folders people make, and the notes in them.
//! What it keeps between starts, and which rows it shows.

use std::collections::{BTreeSet, HashMap, HashSet};

use flumen_model::{FolderId, SpaceId};
use serde_json::{Value, json};

/// What the tree keeps between starts, in the tabs file.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct TreePrefs {
    /// The folders shown open.
    pub open: BTreeSet<FolderId>,
}

impl TreePrefs {
    pub fn to_json(&self) -> Value {
        json!({
            "open": self.open.iter().map(ToString::to_string).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(value: Option<&Value>) -> TreePrefs {
        let Some(value) = value else {
            return TreePrefs::default();
        };
        let open = value
            .get("open")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .filter_map(FolderId::parse_str)
                    .collect()
            })
            .unwrap_or_default();
        TreePrefs { open }
    }
}

/// A row of the tree.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Folder {
        id: FolderId,
        depth: usize,
        open: bool,
        /// How many of the listed notes it holds, in its folders too.
        count: usize,
    },
    Note {
        id: SpaceId,
        depth: usize,
    },
}

/// The tree's rows. `folders` are each folder and its parent, in the order
/// they show beside each other; `notes` are the listed notes and their
/// folders, in the order they show. A note in a folder not among `folders`
/// shows at the top level. Inside a folder its folders come first, then its
/// notes. `filtered` shows only the folders that hold a listed note, all of
/// them open.
pub fn rows(
    folders: &[(FolderId, Option<FolderId>)],
    notes: &[(SpaceId, Option<FolderId>)],
    open: &BTreeSet<FolderId>,
    filtered: bool,
) -> Vec<Row> {
    let known: HashSet<FolderId> = folders.iter().map(|(id, _)| *id).collect();
    let parent_of: HashMap<FolderId, FolderId> = folders
        .iter()
        .filter_map(|(id, parent)| Some((*id, parent.filter(|p| known.contains(p))?)))
        .collect();
    // A folder whose parents never reach the top level, as a stored loop
    // would, shows at the top level.
    let reaches_top = |id: FolderId| {
        let mut at = id;
        for _ in 0..=folders.len() {
            match parent_of.get(&at) {
                None => return true,
                Some(parent) => at = *parent,
            }
        }
        false
    };
    let mut children: HashMap<Option<FolderId>, Vec<FolderId>> = HashMap::new();
    for (id, _) in folders {
        let parent = parent_of.get(id).copied().filter(|_| reaches_top(*id));
        children.entry(parent).or_default().push(*id);
    }
    let mut held: HashMap<Option<FolderId>, Vec<SpaceId>> = HashMap::new();
    for (id, folder) in notes {
        let folder = folder.filter(|f| known.contains(f));
        held.entry(folder).or_default().push(*id);
    }
    // How many notes each folder holds, in its folders too. A stored loop
    // is walked once.
    fn count(
        at: Option<FolderId>,
        children: &HashMap<Option<FolderId>, Vec<FolderId>>,
        held: &HashMap<Option<FolderId>, Vec<SpaceId>>,
        seen: &mut HashSet<FolderId>,
        counts: &mut HashMap<FolderId, usize>,
    ) -> usize {
        let mut total = held.get(&at).map_or(0, Vec::len);
        for child in children.get(&at).into_iter().flatten() {
            if seen.insert(*child) {
                let n = count(Some(*child), children, held, seen, counts);
                counts.insert(*child, n);
                total += n;
            }
        }
        total
    }
    let mut counts = HashMap::new();
    count(None, &children, &held, &mut HashSet::new(), &mut counts);

    struct Walk<'a> {
        children: &'a HashMap<Option<FolderId>, Vec<FolderId>>,
        held: &'a HashMap<Option<FolderId>, Vec<SpaceId>>,
        counts: &'a HashMap<FolderId, usize>,
        open: &'a BTreeSet<FolderId>,
        filtered: bool,
        seen: HashSet<FolderId>,
        rows: Vec<Row>,
    }
    impl Walk<'_> {
        fn level(&mut self, at: Option<FolderId>, depth: usize) {
            for child in self.children.get(&at).into_iter().flatten() {
                if !self.seen.insert(*child) {
                    continue;
                }
                let count = self.counts.get(child).copied().unwrap_or(0);
                if self.filtered && count == 0 {
                    continue;
                }
                let open = self.filtered || self.open.contains(child);
                self.rows.push(Row::Folder {
                    id: *child,
                    depth,
                    open,
                    count,
                });
                if open {
                    self.level(Some(*child), depth + 1);
                }
            }
            for note in self.held.get(&at).into_iter().flatten() {
                self.rows.push(Row::Note { id: *note, depth });
            }
        }
    }
    let mut walk = Walk {
        children: &children,
        held: &held,
        counts: &counts,
        open,
        filtered,
        seen: HashSet::new(),
        rows: Vec::new(),
    };
    walk.level(None, 0);
    walk.rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fid(n: u8) -> FolderId {
        FolderId::from_bytes(&[n; 16]).unwrap()
    }

    fn sid(n: u8) -> SpaceId {
        SpaceId::from_bytes(&[n; 16]).unwrap()
    }

    #[test]
    fn folders_come_before_notes_and_closed_ones_hide_theirs() {
        let folders = [(fid(1), None), (fid(2), Some(fid(1))), (fid(3), None)];
        let notes = [
            (sid(1), Some(fid(2))),
            (sid(2), None),
            (sid(3), Some(fid(1))),
        ];
        let open: BTreeSet<FolderId> = [fid(1)].into();
        let shown = rows(&folders, &notes, &open, false);
        assert_eq!(
            shown,
            vec![
                Row::Folder {
                    id: fid(1),
                    depth: 0,
                    open: true,
                    count: 2
                },
                Row::Folder {
                    id: fid(2),
                    depth: 1,
                    open: false,
                    count: 1
                },
                Row::Note {
                    id: sid(3),
                    depth: 1
                },
                Row::Folder {
                    id: fid(3),
                    depth: 0,
                    open: false,
                    count: 0
                },
                Row::Note {
                    id: sid(2),
                    depth: 0
                },
            ]
        );
    }

    #[test]
    fn a_filter_shows_only_folders_with_matches_all_open() {
        let folders = [(fid(1), None), (fid(2), Some(fid(1))), (fid(3), None)];
        let notes = [(sid(1), Some(fid(2)))];
        let shown = rows(&folders, &notes, &BTreeSet::new(), true);
        assert_eq!(
            shown,
            vec![
                Row::Folder {
                    id: fid(1),
                    depth: 0,
                    open: true,
                    count: 1
                },
                Row::Folder {
                    id: fid(2),
                    depth: 1,
                    open: true,
                    count: 1
                },
                Row::Note {
                    id: sid(1),
                    depth: 2
                },
            ]
        );
    }

    #[test]
    fn a_note_in_a_gone_folder_and_a_stored_loop_still_show() {
        let folders = [(fid(1), Some(fid(2))), (fid(2), Some(fid(1)))];
        let notes = [(sid(1), Some(fid(9)))];
        let shown = rows(&folders, &notes, &BTreeSet::new(), false);
        assert_eq!(
            shown,
            vec![
                Row::Folder {
                    id: fid(1),
                    depth: 0,
                    open: false,
                    count: 0
                },
                Row::Folder {
                    id: fid(2),
                    depth: 0,
                    open: false,
                    count: 0
                },
                Row::Note {
                    id: sid(1),
                    depth: 0
                },
            ]
        );
    }

    #[test]
    fn prefs_round_trip() {
        let prefs = TreePrefs {
            open: [fid(1), fid(2)].into(),
        };
        assert_eq!(TreePrefs::from_json(Some(&prefs.to_json())), prefs);
        assert_eq!(TreePrefs::from_json(None), TreePrefs::default());
    }
}
