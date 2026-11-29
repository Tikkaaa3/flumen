//! **Open a folder...**: a folder of notes, as Obsidian keeps one, brought
//! in. The folder becomes a Flumen folder, each subfolder one inside it,
//! each file a note in its folder, and each `[[link]]` between the files a
//! link between the new notes.
//!
//! The work is split so the window's thread does little of it:
//! `VaultBuild::new` links the files and builds every note page's document
//! without the library, on any thread, and `Library::import_vault_step`
//! then holds the notes a few at a time, a note space's boxes measured as
//! they go in.

use std::collections::{HashMap, VecDeque};

use super::ai::{AiNoteError, CanvasSpec, MeasureBox, NodeCard, canvas_document, page_document};
use super::note_links::NoteNames;
use super::{Change, Library, Loaded, Persist};
use crate::folder::{Folder, folder_name};
use crate::id::{FolderId, SpaceId};
use crate::markdown_import::{ParsedBlock, link_note_titles};
use crate::space::{Layout, Space, Title};
use crate::tag::{Tag, TagName};
use crate::time::Timestamp;
use crate::vault::wiki_target;

/// One file of an opened folder, read and parsed.
#[derive(Clone, PartialEq, Debug)]
pub struct VaultFile {
    /// Where it is in the folder: its subfolders and its name, with its
    /// extension, joined by `/`, as `Work/Plan.md`.
    pub path: String,
    /// The tags its front matter and its text name.
    pub tags: Vec<String>,
    /// Its other names, as its front matter's `aliases:` and a `title:`
    /// other than its file's name give them.
    pub names: Vec<String>,
    /// The details its front matter gives, each a key and a value.
    pub details: Vec<(String, String)>,
    pub body: VaultBody,
}

/// What a file becomes.
#[derive(Clone, PartialEq, Debug)]
pub enum VaultBody {
    /// A note page, its `[[links]]` not yet resolved.
    Page(Vec<ParsedBlock>),
    /// A note space, and the title of each frame its spec keys.
    Canvas {
        spec: CanvasSpec,
        frames: Vec<(String, String)>,
    },
}

/// What an opened folder became.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct VaultImported {
    /// The Flumen folder the opened folder became, if any note came in.
    pub folder: Option<FolderId>,
    /// The new notes, in the order of the files.
    pub notes: Vec<SpaceId>,
    /// The note spaces whose drawing Flumen couldn't keep, by path; each came
    /// in empty.
    pub emptied: Vec<String>,
    /// The first withheld tag a file named, which no note took.
    pub left_off: Option<String>,
    /// How many notes didn't come in because their folder was deleted
    /// while the import ran.
    pub stopped: usize,
}

/// The titles of the notes Flumen holds, taken on the window's thread, so
/// a `[[link]]` a folder's file holds can find one of them while the
/// folder is built elsewhere.
pub struct KnownTitles(NoteNames);

/// The new notes' names by path, which a `[[link]]` in a file finds them by,
/// as Obsidian does: the whole path without its extension, else the file's
/// name alone, the shortest path of two with one name.
struct Paths {
    by_path: HashMap<String, SpaceId>,
    by_name: HashMap<String, (usize, SpaceId)>,
    /// Each new note's other names, lowercased, the first file's of two.
    by_alias: HashMap<String, SpaceId>,
}

impl Paths {
    /// The note `raw` names among the new files, by path or name, then
    /// among the notes Flumen held by title, then by the new files' other
    /// names, and last by the held notes' other names: every title wins
    /// over every other name.
    fn resolve(&self, others: &NoteNames, raw: &str) -> Option<SpaceId> {
        self.find(raw)
            .or_else(|| others.find_titled(raw))
            .or_else(|| self.find_alias(raw))
            .or_else(|| others.find_called(raw))
    }

    fn find_alias(&self, raw: &str) -> Option<SpaceId> {
        let target = wiki_target(raw).to_lowercase();
        self.by_alias.get(&target).copied()
    }

    fn find(&self, raw: &str) -> Option<SpaceId> {
        let target = wiki_target(raw).to_lowercase();
        if target.is_empty() {
            return None;
        }
        if let Some(id) = self.by_path.get(&target) {
            return Some(*id);
        }
        let name = target.rsplit('/').next().unwrap_or(&target);
        self.by_name.get(name).map(|(_, id)| *id)
    }
}

/// A file's path without its extension, lowercased.
fn path_key(path: &str) -> String {
    let stem = match path.rsplit_once('.') {
        Some((stem, _)) if !stem.ends_with('/') && !stem.is_empty() => stem,
        _ => path,
    };
    stem.to_lowercase()
}

/// A file's name without its extension, as its note's title.
fn file_title(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_owned(),
        _ => name.to_owned(),
    }
}

/// A note of an opened folder, built and not yet held.
struct BuiltNote {
    space: Space,
    path: String,
    tags: Vec<String>,
    body: BuiltBody,
}

/// The other names and details a file gives its note, as the note keeps
/// them.
fn give_card(space: &mut Space, names: &[String], details: &[(String, String)]) {
    let names = super::details::other_names(space.title(), names.iter().map(String::as_str));
    space.set_names(names);
    space.set_details(super::details::details_of(
        details
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    ));
}

enum BuiltBody {
    /// A note page's document, and what built it.
    Page(Box<(Loaded, crate::document::Records)>),
    /// A note space, which needs its boxes measured, so it is built as it
    /// goes in.
    Canvas {
        spec: CanvasSpec,
        frames: Vec<(String, String)>,
    },
}

/// An opened folder's notes, built without the library, and how far
/// `Library::import_vault_step` has brought them in.
pub struct VaultBuild {
    root: String,
    notes: VecDeque<BuiltNote>,
    paths: Paths,
    others: NoteNames,
    /// The Flumen folder the opened one became, once the first note is in.
    top: Option<FolderId>,
    /// Each subfolder made so far, by its lowercased path ending in `/`.
    folders: HashMap<String, FolderId>,
    made: VaultImported,
}

/// Looks up the note each note card in `spec` names, as `[[Title]]` in
/// its text would. A card whose note isn't found becomes the link text it
/// was before cards, so nothing is lost.
fn name_cards(spec: &mut CanvasSpec, resolve: &dyn Fn(&str) -> Option<SpaceId>) {
    for node in &mut spec.nodes {
        let Some(NodeCard::Named(name)) = &node.card else {
            continue;
        };
        let name = name.clone();
        match resolve(&name) {
            Some(target) => {
                let title = name.rsplit('/').next().unwrap_or(&name).to_owned();
                node.card = Some(NodeCard::Note { target, title });
            }
            None => {
                node.card = None;
                node.markdown = format!("[[{name}]]");
            }
        }
    }
}

impl VaultBuild {
    /// Builds the notes of `files`, from the folder named `root`: each
    /// titled with its file's name, each `[[link]]` that names one of the
    /// files linked to its new note and any other one to a note of
    /// `others` that has its title, as **Open** links it, and each note
    /// page's document. Touches no library, so it runs on any thread.
    pub fn new(
        root: &str,
        files: Vec<VaultFile>,
        others: KnownTitles,
        now: Timestamp,
    ) -> VaultBuild {
        let mut paths = Paths {
            by_path: HashMap::new(),
            by_name: HashMap::new(),
            by_alias: HashMap::new(),
        };
        let mut spaces = Vec::with_capacity(files.len());
        for file in &files {
            let layout = match file.body {
                VaultBody::Page(_) => Layout::Pages,
                VaultBody::Canvas { .. } => Layout::Canvas,
            };
            let mut space = Space::new(layout, now);
            if let Some(title) = Title::parse(&file_title(&file.path)) {
                space.set_title(Some(title), now);
            }
            space.set_auto_title(false);
            give_card(&mut space, &file.names, &file.details);
            let id = space.id();
            for name in space.names() {
                paths
                    .by_alias
                    .entry(name.as_str().to_lowercase())
                    .or_insert(id);
            }
            let key = path_key(&file.path);
            let depth = key.matches('/').count();
            let name = key.rsplit('/').next().unwrap_or(&key).to_owned();
            paths.by_path.entry(key).or_insert(id);
            let shorter = paths.by_name.get(&name).is_none_or(|(d, _)| depth < *d);
            if shorter {
                paths.by_name.insert(name, (depth, id));
            }
            spaces.push(space);
        }
        let others = others.0;
        let resolve = |title: &str| paths.resolve(&others, title);
        let notes = files
            .into_iter()
            .zip(spaces)
            .map(|(file, space)| {
                let body = match file.body {
                    VaultBody::Page(mut blocks) => {
                        link_note_titles(&mut blocks, &resolve);
                        BuiltBody::Page(Box::new(page_document(space.id(), blocks, now)))
                    }
                    VaultBody::Canvas { mut spec, frames } => {
                        name_cards(&mut spec, &resolve);
                        BuiltBody::Canvas { spec, frames }
                    }
                };
                BuiltNote {
                    space,
                    path: file.path,
                    tags: file.tags,
                    body,
                }
            })
            .collect();
        VaultBuild {
            root: root.to_owned(),
            notes,
            paths,
            others,
            top: None,
            folders: HashMap::new(),
            made: VaultImported::default(),
        }
    }

    /// How many notes are still to come in.
    pub fn left(&self) -> usize {
        self.notes.len()
    }

    /// What came in so far.
    pub fn made(&self) -> &VaultImported {
        &self.made
    }

    pub fn into_made(self) -> VaultImported {
        self.made
    }
}

impl<P: Persist> Library<P> {
    /// The titles a folder built off the window's thread links to.
    pub fn note_titles(&self) -> KnownTitles {
        KnownTitles(NoteNames::of(
            self.spaces
                .values()
                .filter(|s| s.is_active() && !s.is_inbox()),
        ))
    }

    /// Tags `space` with each of `names` that is a tag name, making the tags
    /// Flumen doesn't have yet in `batch`. A name that is one of `withheld`,
    /// ignoring case and a leading `#`, is left off; the first one left off
    /// comes back.
    pub(super) fn tag_named(
        &mut self,
        space: &mut Space,
        names: &[String],
        withheld: &[&str],
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) -> Option<String> {
        let withheld: Vec<_> = withheld
            .iter()
            .filter_map(|raw| super::ai::parse_allowlist_tag(raw))
            .map(|name| name.key())
            .collect();
        let mut left_off = None;
        for raw in names {
            let Ok(name) = TagName::parse(raw) else {
                continue;
            };
            let bare = super::ai::parse_allowlist_tag(raw).map(|bare| bare.key());
            if bare.is_some_and(|bare| withheld.contains(&bare)) {
                left_off.get_or_insert_with(|| name.as_str().to_owned());
                continue;
            }
            let tag_id = match self.tags.find(&name.key()) {
                Some(id) => id,
                None => {
                    let tag = Tag::new(name, now);
                    self.tags.insert(tag.clone());
                    batch.push(Change::Tag(tag.clone()));
                    tag.id()
                }
            };
            space.add_tag(tag_id);
        }
        left_off
    }

    /// Makes a note space of one opened `.canvas` file, untagged, each
    /// frame keyed in `frames` titled and each `[[Title]]` in its text a
    /// link as **Open** makes one, commits it, and opens it in the tabs.
    pub fn import_canvas_file(
        &mut self,
        title: Option<&str>,
        spec: CanvasSpec,
        frames: &[(String, String)],
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<SpaceId, AiNoteError> {
        let mut space = Space::new(Layout::Canvas, now);
        if let Some(title) = title.and_then(Title::parse) {
            space.set_title(Some(title), now);
            space.set_auto_title(false);
        }
        let id = space.id();
        let names = NoteNames::of(
            self.spaces
                .values()
                .filter(|s| s.is_active() && !s.is_inbox()),
        );
        let mut spec = spec;
        name_cards(&mut spec, &|t: &str| names.find(t));
        let built = canvas_document(id, spec, frames, measure, &|t| names.find(t), now)?;
        self.spaces.insert(id, space.clone());
        let mut batch = vec![Change::Space(space)];
        self.hold_canvas(built, now, &mut batch);
        self.commit(batch);
        self.sink.commit_now();
        self.open_space(id, now);
        Ok(id)
    }

    /// Brings in the files of the folder named `root` at once, as
    /// `VaultBuild::new` and `import_vault_step` do, for a caller with no
    /// window to keep moving.
    pub fn import_vault(
        &mut self,
        root: &str,
        files: Vec<VaultFile>,
        measure: MeasureBox<'_>,
        withheld: &[&str],
        now: Timestamp,
    ) -> VaultImported {
        let mut build = VaultBuild::new(root, files, self.note_titles(), now);
        while !self.import_vault_step(&mut build, measure, withheld, now, usize::MAX) {}
        build.into_made()
    }

    /// Brings in up to `most` more notes of `build`, and commits them. The
    /// first step makes a folder named after the opened one (with a number
    /// when one at the top level has its name), and each note goes into a
    /// folder in it for its subfolder, tagged with its tags but those of
    /// `withheld`. Each note is its own one undo step, as **Open** makes
    /// it, and none is opened. When the folder the notes go into was
    /// deleted meanwhile, the rest are left out. True once all are in.
    pub fn import_vault_step(
        &mut self,
        build: &mut VaultBuild,
        measure: MeasureBox<'_>,
        withheld: &[&str],
        now: Timestamp,
        most: usize,
    ) -> bool {
        if build.notes.is_empty() {
            return true;
        }
        let mut batch = Vec::new();
        let top_id = match build.top {
            Some(id) if self.folder(id).is_some() => id,
            Some(_) => {
                build.made.stopped += build.notes.len();
                build.notes.clear();
                return true;
            }
            None => {
                let root_name = folder_name(&build.root).unwrap_or_else(|| "Imported".to_owned());
                let root_name = self.free_folder_name(None, &root_name);
                let top = Folder::new(root_name, None, now);
                let id = top.id();
                self.folders.insert(id, top.clone());
                batch.push(Change::Folder(top));
                build.top = Some(id);
                build.made.folder = Some(id);
                id
            }
        };
        let resolve = |title: &str| build.paths.resolve(&build.others, title);
        let mut taken = 0;
        while taken < most {
            let Some(note) = build.notes.pop_front() else {
                break;
            };
            taken += 1;
            let BuiltNote {
                mut space,
                path,
                tags,
                body,
            } = note;
            // Each subfolder once, by its path, made inside the one above
            // it; one deleted meanwhile is made again.
            let mut at = top_id;
            let mut key = String::new();
            let parts: Vec<&str> = path.split('/').collect();
            for part in &parts[..parts.len().saturating_sub(1)] {
                let Some(name) = folder_name(part) else {
                    continue;
                };
                key.push_str(&name.to_lowercase());
                key.push('/');
                at = match build.folders.get(&key) {
                    Some(id) if self.folder(*id).is_some() => *id,
                    _ => {
                        let folder = Folder::new(name, Some(at), now);
                        let id = folder.id();
                        self.folders.insert(id, folder.clone());
                        batch.push(Change::Folder(folder));
                        build.folders.insert(key.clone(), id);
                        id
                    }
                };
            }
            space.set_folder(Some(at));
            let left_off = self.tag_named(&mut space, &tags, withheld, now, &mut batch);
            if build.made.left_off.is_none() {
                build.made.left_off = left_off;
            }
            let id = space.id();
            let title = space
                .title()
                .map_or_else(|| "Untitled".to_owned(), |t| t.as_str().to_owned());
            self.spaces.insert(id, space.clone());
            batch.push(Change::Space(space));
            // Shared with AI apps while the notes came in: they take its
            // tag, as a note moved in would.
            if self.folder_shared(at) {
                self.put_ai_tag(id, now, &mut batch);
            }
            build.made.notes.push(id);
            match body {
                BuiltBody::Page(built) => {
                    let (loaded, records) = *built;
                    self.hold_document(loaded, records, now, &mut batch);
                }
                BuiltBody::Canvas { spec, frames } => {
                    match canvas_document(id, spec, &frames, measure, &resolve, now) {
                        Ok(built) => {
                            self.hold_canvas(built, now, &mut batch);
                        }
                        Err(_) => build.made.emptied.push(title),
                    }
                }
            }
        }
        self.commit(batch);
        self.sink.commit_now();
        build.notes.is_empty()
    }
}
