//! The home folder AI apps keep what they make in: `AI` at the top level,
//! or, for notes setup laid out before there was one, the top level itself.
//! Every look-up of `Index`, `Preferences`, `Skills`, and the `## Places`
//! values goes through [`Library::ai_home`]. Also the one-time move of that
//! older layout into `AI`, and its undo.

use super::note_links::path_key;
use super::{AiScope, Change, Library, PageOp, Persist, Refused};
use crate::document::BlockKind;
use crate::folder::Folder;
use crate::id::{BlockId, FolderId, SpaceId};
use crate::time::Timestamp;

use super::folders::AI_FOLDER;

/// The line setup wrote into the top-level `Index` before the home folder,
/// and what the move makes of it.
const BESIDE_MINE: &str = "Put your notes beside mine, in the folders below.";
const IN_AI: &str = "Put your notes in the AI folder, in the folders below.";

/// Where AI apps keep what they make by default.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AiHome {
    /// The top-level folder `AI`, any case, with its id once it exists.
    Folder(Option<FolderId>),
    /// The top level: notes setup laid out before the home folder, until
    /// the user moves them into `AI`.
    Top,
    /// The top level, because the top-level folder named `AI`, any case,
    /// is the person's own: they made it and never shared it with AI apps.
    /// It is an ordinary folder then, nothing moves into it, and AI apps
    /// never learn its name. Sharing or renaming it ends this.
    Taken,
}

impl AiHome {
    /// The folder the home is, or `None` at the top level or while `AI`
    /// isn't made yet.
    pub fn folder(self) -> Option<FolderId> {
        match self {
            AiHome::Folder(folder) => folder,
            AiHome::Top | AiHome::Taken => None,
        }
    }

    /// Whether the home is the top level of the layout from before `AI`,
    /// which Move takes into `AI`.
    pub fn is_top(self) -> bool {
        self == AiHome::Top
    }

    /// Whether the home is the top level: in the older layout, or while a
    /// private `AI` is the person's own.
    pub fn at_top(self) -> bool {
        matches!(self, AiHome::Top | AiHome::Taken)
    }

    /// The home's path from the top level: `AI`, or `""` for the top level.
    pub fn path(self) -> &'static str {
        match self {
            AiHome::Folder(_) => AI_FOLDER,
            AiHome::Top | AiHome::Taken => "",
        }
    }

    /// The path from the top level of `value`, a path inside the home as a
    /// `## Places` line gives it: `Projects` is `AI/Projects`. A value that
    /// starts with `/`, or with the home folder's own name, is already from
    /// the top level.
    pub fn join(self, value: &str) -> String {
        let value = value.trim();
        if let Some(top) = value.strip_prefix('/') {
            return top.trim_matches('/').trim().to_owned();
        }
        let value = value.trim_matches('/').trim();
        let first = value.split('/').next().unwrap_or_default().trim();
        if self.at_top() || first.eq_ignore_ascii_case(AI_FOLDER) || value.is_empty() {
            return match (self, value.is_empty()) {
                (AiHome::Folder(_), true) => AI_FOLDER.to_owned(),
                _ => value.to_owned(),
            };
        }
        format!("{AI_FOLDER}/{value}")
    }
}

/// Whether `line` is the last line setup writes in the `Index` it makes:
/// `Flumen setup 1, 2026-11-26.` Setup wrote `Focus setup 1, …` while
/// the app had that name, and those notes are in use, so it counts too.
pub fn is_setup_line(line: &str) -> bool {
    let line = line.trim();
    let Some(rest) = ["flumen setup ", "focus setup "].iter().find_map(|head| {
        line.get(..head.len())
            .filter(|start| start.eq_ignore_ascii_case(head))
            .map(|_| &line[head.len()..])
    }) else {
        return false;
    };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && rest[digits..].starts_with(',')
}

/// What the move of the older layout into `AI` did, so Undo can put it
/// back, the last step first.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct HomeMove {
    steps: Vec<HomeStep>,
    /// How many notes and folders the move took into `AI`, for its notice.
    pub moved: usize,
}

impl HomeMove {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

#[derive(Clone, PartialEq, Debug)]
enum HomeStep {
    /// `AI` was made by the move.
    Made(FolderId),
    /// A folder as it was before the move took it in or emptied it.
    Folder(Folder),
    /// A note's folder before the move.
    Note {
        space: SpaceId,
        before: Option<FolderId>,
    },
    /// The `Index` line the move rewrote.
    Line { space: SpaceId, block: BlockId },
}

impl<P: Persist> Library<P> {
    /// Where AI apps keep what they make, for `scope`: [`AiHome::Taken`]
    /// while the top-level `AI` is a folder the person never shared; `AI`
    /// when it holds a visible `Index`; else the top level when a visible
    /// top-level `Index` is the one setup wrote, so the older layout keeps
    /// working until the user moves it; else `AI`, made or not. A
    /// top-level `Index` whose text isn't in memory counts as setup's.
    /// The notes bar, the tools, and Settings all go by this.
    pub fn ai_home(&self, scope: &AiScope) -> AiHome {
        let ai = self.sibling_named(None, AI_FOLDER, None);
        if ai.is_some_and(|ai| !self.folder_shared(ai)) {
            return AiHome::Taken;
        }
        if let Some(ai) = ai
            && self.ai_folder_index(Some(ai), scope).is_some()
        {
            return AiHome::Folder(Some(ai));
        }
        if let Some(root) = self.ai_folder_index(None, scope)
            && self.setup_wrote(root)
        {
            return AiHome::Top;
        }
        AiHome::Folder(ai)
    }

    /// Whether `index` ends with the line setup writes, or its text isn't
    /// in memory to tell.
    fn setup_wrote(&self, index: SpaceId) -> bool {
        let Some(doc) = self.document(index) else {
            return true;
        };
        doc.iter()
            .flat_map(|(block, _)| block.text().lines().map(str::to_owned).collect::<Vec<_>>())
            .filter(|line| !line.trim().is_empty())
            .last()
            .is_some_and(|line| is_setup_line(&line))
    }

    /// The home's path from the top level as the folder is spelled: `AI`,
    /// `ai`, or `""` for the top level.
    pub fn ai_home_path(&self, home: AiHome) -> String {
        match home {
            AiHome::Folder(Some(id)) => self
                .folder(id)
                .map_or_else(|| AI_FOLDER.to_owned(), |f| f.name().to_owned()),
            other => other.path().to_owned(),
        }
    }

    /// [`AiHome::join`] with the home folder spelled as it is: `ai/Topics`
    /// for `Topics` when the person's folder is `ai`.
    pub fn ai_home_join(&self, home: AiHome, value: &str) -> String {
        let joined = home.join(value);
        let AiHome::Folder(Some(_)) = home else {
            return joined;
        };
        let name = self.ai_home_path(home);
        match joined.split_once('/') {
            Some((first, rest)) if first.eq_ignore_ascii_case(AI_FOLDER) => {
                format!("{name}/{rest}")
            }
            None if joined.eq_ignore_ascii_case(AI_FOLDER) => name,
            _ => joined,
        }
    }

    /// The home's `Index` among the notes `scope` sees.
    pub fn ai_home_index(&self, home: AiHome, scope: &AiScope) -> Option<SpaceId> {
        match home {
            AiHome::Top | AiHome::Taken => self.ai_folder_index(None, scope),
            AiHome::Folder(Some(ai)) => self.ai_folder_index(Some(ai), scope),
            AiHome::Folder(None) => None,
        }
    }

    /// The folder named `name`, ignoring case, directly in the home, when
    /// it shows to `scope`.
    pub fn ai_home_child(&self, home: AiHome, name: &str, scope: &AiScope) -> Option<FolderId> {
        let parent = match home {
            AiHome::Top | AiHome::Taken => None,
            AiHome::Folder(Some(ai)) => Some(ai),
            AiHome::Folder(None) => return None,
        };
        let id = self.sibling_named(parent, name, None)?;
        self.ai_folder_shows(id, scope).then_some(id)
    }

    /// `path` as a path inside the home, when an AI app's path that names
    /// nothing may mean one there: the home is `AI`, and the path's first
    /// folder isn't a top-level folder that shows (`Projects/Flumen/Log`
    /// for `AI/Projects/Flumen/Log`), or it is a bare title (`Index`).
    /// In the older layout, a path in `AI` that has no `AI` folder to be
    /// in is the same path at the top level.
    pub(super) fn in_home(&self, path: &str, scope: &AiScope) -> Option<String> {
        if let Some(top) = self.old_home_path(path, scope) {
            return Some(top.to_owned());
        }
        let AiHome::Folder(Some(ai)) = self.ai_home(scope) else {
            return None;
        };
        if !self.ai_folder_shows(ai, scope) {
            return None;
        }
        let key = path_key(path);
        let mut parts = key.split('/');
        let first = parts.next().filter(|first| !first.is_empty())?;
        if first == AI_FOLDER.to_lowercase() {
            return None;
        }
        if parts.next().is_some()
            && self
                .sibling_named(None, first, None)
                .is_some_and(|top| self.ai_folder_shows(top, scope))
        {
            return None;
        }
        Some(format!("{}/{}", self.folder_path(ai), path.trim()))
    }

    /// `path` without its first folder `AI`, when the home is the top level
    /// (the older layout, or a private `AI` is the person's own): the path
    /// an app that knows only the AI folder means. When a top-level folder
    /// named `AI` shows too (the person's own `ai`, say), only a path whose
    /// next part names something of the layout at the top level
    /// ([`Library::old_layout_has`]) that the folder doesn't hold is meant
    /// at the top level; any other stays the path as typed.
    pub(super) fn old_home_path<'p>(&self, path: &'p str, scope: &AiScope) -> Option<&'p str> {
        let trimmed = path.trim().trim_start_matches('/');
        let (first, rest) = trimmed.split_once('/')?;
        let rest = rest.trim();
        if !first.trim().eq_ignore_ascii_case(AI_FOLDER) || rest.is_empty() {
            return None;
        }
        if !self.ai_home(scope).at_top() {
            return None;
        }
        let Some(ai) = self
            .sibling_named(None, AI_FOLDER, None)
            .filter(|top| self.ai_folder_shows(*top, scope))
        else {
            return Some(rest);
        };
        let next = rest.split('/').next().unwrap_or_default().trim();
        let inside = self.sibling_named(Some(ai), next, None).is_some()
            || self.ai_visible_notes(scope).iter().any(|note| {
                self.space_folder(note.id()) == Some(ai)
                    && path_key(&crate::library::link_title(note)) == path_key(next)
            });
        (!inside && self.old_layout_has(next, scope)).then_some(rest)
    }

    /// Whether `name` is something of the older layout at the top level: a
    /// place the top-level `Index` names under `## Places`, `Preferences`,
    /// `Skills`, `Index`, or a top-level note or folder `scope` sees.
    fn old_layout_has(&self, name: &str, scope: &AiScope) -> bool {
        let key = path_key(name);
        if key.is_empty() {
            return false;
        }
        let mut names: Vec<String> = vec![
            crate::PREFERENCES_FOLDER.to_owned(),
            crate::SKILLS_FOLDER.to_owned(),
            crate::INDEX_TITLE.to_owned(),
            "Projects".to_owned(),
            "Topics".to_owned(),
        ];
        if let Some(doc) = self
            .ai_folder_index(None, scope)
            .and_then(|index| self.document(index))
        {
            names.extend(places_first_parts(doc));
        }
        if names.iter().any(|n| path_key(n) == key) {
            return true;
        }
        let ai = self.sibling_named(None, AI_FOLDER, None);
        self.sibling_named(None, name, None)
            .is_some_and(|top| Some(top) != ai && self.ai_folder_shows(top, scope))
            || self.ai_visible_notes(scope).iter().any(|note| {
                self.space_folder(note.id()).is_none()
                    && path_key(&crate::library::link_title(note)) == key
            })
    }

    /// For `ai_ensure_folder`: the home's own folder of the first name in
    /// `parts`, when no top-level folder of that name shows and the home,
    /// `AI`, has one that does.
    pub(super) fn home_first(&self, first: &str, scope: &AiScope) -> Option<FolderId> {
        if self
            .sibling_named(None, first, None)
            .is_some_and(|top| self.ai_folder_shows(top, scope))
        {
            return None;
        }
        let AiHome::Folder(Some(ai)) = self.ai_home(scope) else {
            return None;
        };
        let inside = self.sibling_named(Some(ai), first, None)?;
        (self.ai_folder_shows(ai, scope) && self.ai_folder_shows(inside, scope)).then_some(ai)
    }

    /// The note whose text the move rewrites, to load before calling
    /// [`Library::move_ai_home`]: the top-level `Index` setup wrote.
    pub fn ai_home_move_index(&self, tag: &str) -> Option<SpaceId> {
        let scope = AiScope::new(tag.to_owned());
        match self.ai_home(&scope) {
            AiHome::Top => self.ai_folder_index(None, &scope),
            AiHome::Folder(_) | AiHome::Taken => None,
        }
    }

    /// Moves the older layout into `AI`, made shared when missing: the
    /// top-level `Index` setup wrote, and the top-level folders `names`
    /// gives (Preferences, Skills, and the folders the `## Places` lines
    /// name for projects and topics) that are shared with AI apps. A folder
    /// of the same name already in `AI` takes in what the moved one holds,
    /// at every depth, and two notes of one title both stay. In the moved
    /// `Index`, the line setup wrote about notes beside the user's says they
    /// go in the AI folder, when it is there unchanged and the note's text
    /// is in memory. Refused when the home isn't the top level, and so
    /// while `AI` is taken: the move never puts anything in a folder the
    /// person never shared. Inside a shared `AI` every folder is shared,
    /// so no folder it merges into is private.
    pub fn move_ai_home(
        &mut self,
        tag: &str,
        names: &[String],
        now: Timestamp,
    ) -> Result<HomeMove, Refused> {
        let scope = AiScope::new(tag.to_owned());
        if self.ai_home(&scope) != AiHome::Top {
            return Err(Refused);
        }
        let index = self.ai_folder_index(None, &scope);
        let mut folders: Vec<FolderId> = vec![];
        for name in names {
            if let Some(id) = self.sibling_named(None, name, None)
                && !id_is_ai(self, id)
                && self.folder_shared(id)
                && !folders.contains(&id)
            {
                folders.push(id);
            }
        }
        let mut record = HomeMove::default();
        let mut batch = vec![];
        let ai = match self.sibling_named(None, AI_FOLDER, None) {
            Some(ai) => ai,
            None => {
                let folder = Folder::new(AI_FOLDER.to_owned(), None, now).with_shared_with_ai(true);
                let id = folder.id();
                batch.push(Change::Folder(folder.clone()));
                self.folders.insert(id, folder);
                record.steps.push(HomeStep::Made(id));
                id
            }
        };
        if let Some(index) = index {
            record.steps.push(HomeStep::Note {
                space: index,
                before: None,
            });
            self.change(index, &mut batch, |space| space.set_folder(Some(ai)));
            record.moved += 1;
        }
        for folder in folders {
            self.merge_folder(folder, ai, now, &mut record, &mut batch);
            record.moved += 1;
        }
        self.commit(batch);
        if let Some(index) = index {
            self.rewrite_beside_line(index, &scope, now, &mut record);
        }
        Ok(record)
    }

    /// Puts folder `id` in `into`, or, when `into` holds a folder of its
    /// name, what it holds into that one, and then deletes it, empty.
    fn merge_folder(
        &mut self,
        id: FolderId,
        into: FolderId,
        now: Timestamp,
        record: &mut HomeMove,
        batch: &mut Vec<Change>,
    ) {
        let Some(name) = self.folders.get(&id).map(|f| f.name().to_owned()) else {
            return;
        };
        let Some(same) = self.sibling_named(Some(into), &name, Some(id)) else {
            self.set_folder_parent(id, Some(into), now, record, batch);
            return;
        };
        // Its folders first, the live ones merging by name, then its notes,
        // in the Trash too, so nothing stays in a deleted folder.
        let children: Vec<FolderId> = self
            .folders
            .values()
            .filter(|folder| folder.parent() == Some(id) && folder.id() != id)
            .map(Folder::id)
            .collect();
        for child in children {
            let live = self.folders.get(&child).is_some_and(Folder::is_live);
            match live {
                true => self.merge_folder(child, same, now, record, batch),
                false => self.set_folder_parent(child, Some(same), now, record, batch),
            }
        }
        let notes: Vec<SpaceId> = self
            .spaces
            .values()
            .filter(|space| space.folder() == Some(id))
            .map(|space| space.id())
            .collect();
        for note in notes {
            record.steps.push(HomeStep::Note {
                space: note,
                before: Some(id),
            });
            self.change(note, batch, |space| space.set_folder(Some(same)));
        }
        if let Some(folder) = self.folders.get_mut(&id) {
            record.steps.push(HomeStep::Folder(folder.clone()));
            folder.delete(now);
            batch.push(Change::Folder(folder.clone()));
        }
    }

    fn set_folder_parent(
        &mut self,
        id: FolderId,
        parent: Option<FolderId>,
        now: Timestamp,
        record: &mut HomeMove,
        batch: &mut Vec<Change>,
    ) {
        if let Some(folder) = self.folders.get_mut(&id) {
            record.steps.push(HomeStep::Folder(folder.clone()));
            folder.set_parent(parent, now);
            batch.push(Change::Folder(folder.clone()));
        }
    }

    /// Rewrites setup's line about where agents' notes go in `index`, when
    /// it is there as setup wrote it.
    fn rewrite_beside_line(
        &mut self,
        index: SpaceId,
        scope: &AiScope,
        now: Timestamp,
        record: &mut HomeMove,
    ) {
        let Some(block) = self.document(index).and_then(|doc| {
            doc.iter()
                .find(|(block, _)| {
                    matches!(block.kind(), BlockKind::Bulleted | BlockKind::Paragraph)
                        && block.text().trim().trim_start_matches("- ") == BESIDE_MINE
                })
                .map(|(block, _)| block.id())
        }) else {
            return;
        };
        let op = PageOp::ReplaceText {
            block_id: Some(block),
            find: BESIDE_MINE.to_owned(),
            replace: IN_AI.to_owned(),
            all: false,
        };
        if self
            .ai_apply_page_ops(index, scope, None, vec![op], now)
            .is_ok()
        {
            record.steps.push(HomeStep::Line {
                space: index,
                block,
            });
        }
    }

    /// Puts back what [`Library::move_ai_home`] did, the last step first:
    /// each folder's place and name, each note's folder, a merged folder
    /// brought back, the `Index` line as setup wrote it, and `AI` deleted
    /// again when the move made it and it is empty.
    pub fn undo_ai_home_move(&mut self, record: &HomeMove, tag: &str, now: Timestamp) {
        let scope = AiScope::new(tag.to_owned());
        for step in record.steps.iter().rev() {
            if let HomeStep::Line { space, block } = step {
                let op = PageOp::ReplaceText {
                    block_id: Some(*block),
                    find: IN_AI.to_owned(),
                    replace: BESIDE_MINE.to_owned(),
                    all: false,
                };
                let _ = self.ai_apply_page_ops(*space, &scope, None, vec![op], now);
            }
        }
        let mut batch = vec![];
        for step in record.steps.iter().rev() {
            match step {
                HomeStep::Line { .. } => {}
                HomeStep::Note { space, before } => {
                    let before = *before;
                    self.change(*space, &mut batch, |s| s.set_folder(before));
                }
                HomeStep::Folder(before) => {
                    if let Some(folder) = self.folders.get_mut(&before.id()) {
                        folder.set_parent(before.parent(), now);
                        if before.is_live() && !folder.is_live() {
                            folder.undelete(now);
                        }
                        batch.push(Change::Folder(folder.clone()));
                    }
                }
                HomeStep::Made(id) => {
                    let id = *id;
                    let holds = self.folders.values().any(|f| f.parent() == Some(id))
                        || self.spaces.values().any(|s| s.folder() == Some(id));
                    if !holds && let Some(folder) = self.folders.get_mut(&id) {
                        folder.delete(now);
                        batch.push(Change::Folder(folder.clone()));
                    }
                }
            }
        }
        self.commit(batch);
    }
}

/// Whether `id` is the top-level `AI` folder itself.
fn id_is_ai<P: Persist>(lib: &Library<P>, id: FolderId) -> bool {
    lib.folder(id)
        .is_some_and(|f| f.parent().is_none() && f.name().eq_ignore_ascii_case(AI_FOLDER))
}

/// The first folder of each value of the `## Places` lines in `doc`
/// (`- Projects: Work/Projects` gives `Work`).
fn places_first_parts(doc: &crate::document::Document) -> Vec<String> {
    let mut out = vec![];
    let mut inside = false;
    for (block, _) in doc.iter() {
        if matches!(block.kind(), BlockKind::Heading(_)) {
            if inside {
                break;
            }
            inside = block.text().trim().eq_ignore_ascii_case("Places");
            continue;
        }
        if !inside {
            continue;
        }
        for line in block.text().lines() {
            let Some((_, value)) = line.split_once(':') else {
                continue;
            };
            let first = value.trim().trim_start_matches('/').split('/').next();
            if let Some(first) = first.map(str::trim).filter(|f| !f.is_empty()) {
                out.push(first.to_owned());
            }
        }
    }
    out
}
