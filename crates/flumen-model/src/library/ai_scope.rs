//! What AI apps may see (M31): shared folders, the visibility rule, the
//! trimmed folder tree, notes and folders by path, `Index` notes, and the
//! context an agent reads at the start of a task.
//!
//! A note is visible to an AI app when it is not deleted and carries the
//! allowlist tag, in the Trash too; with `strict`, it must also sit in the
//! connection's project folder. A shared folder gives its notes the tag
//! (`ai_tagging.rs`), so the tag alone decides. A folder shows when it is
//! shared, or a folder or note below it shows, so a private folder never
//! shows, not even its name. Every function here answers only from what
//! shows, and its errors read the same for a private note or folder as for
//! one that doesn't exist.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::fmt;

use super::note_links::{NoteNames, link_title, path_key};
use super::{AddedCards, CanvasOps, CanvasSpec, PageEdits, PageOp, UpdatedCanvas, touch};
use super::{AiNoteError, Change, CreatedCanvas, Library, MeasureBox, Persist, Refused};
use crate::document::{BlockKind, Document};
use crate::folder::{Folder, folder_name};
use crate::id::{BlockId, FolderId, SpaceId};
use crate::markdown_import::{ParsedBlock, link_note_titles};
use crate::marks::Marks;
use crate::space::{Layout, Lifecycle, Space};
use crate::tag::TagName;
use crate::time::Timestamp;

/// The folder Flumen reads the Always preferences from, by this name at the
/// top level.
pub const PREFERENCES_FOLDER: &str = "Preferences";
/// The folder of the user's own skills, by this name at the top level.
pub const SKILLS_FOLDER: &str = "Skills";
/// The folder setup keeps project folders in, by this name at any depth.
pub const PROJECTS_FOLDER: &str = "Projects";
/// The title of a folder's rules for agents.
pub const INDEX_TITLE: &str = "Index";
/// The most Always preferences an agent gets.
pub const ALWAYS_MAX: usize = 10;
/// The most characters of an `Index` line.
pub const INDEX_LINE_MAX: usize = 120;
/// The most characters of the project's `Index` in the context.
pub const PROJECT_INDEX_MAX: usize = 4_000;
/// The most folders deep a path an agent gives may go.
pub const AI_PATH_DEPTH_MAX: usize = 16;
/// The most characters of a path an error repeats.
const PATH_SHOWN_MAX: usize = 200;

/// One Preferences note as AI apps get it: `Preferences/Index`, whose
/// lines are the Always lines, or a topic.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AiPreference {
    pub id: SpaceId,
    /// It is `Preferences/Index`.
    pub index: bool,
    /// Its title and lines. A note whose document isn't in memory has no
    /// lines.
    pub topic: AiTopic,
}

/// What one AI connection may see.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AiScope {
    /// The tag that shares a note on its own, from `McpSettings`.
    pub allowlist_tag: String,
    /// The connection's project folder. New notes go there, and browse and
    /// search start there.
    pub project: Option<FolderId>,
    /// Nothing outside `project` shows. Strict with no project that shows
    /// sees nothing.
    pub strict: bool,
}

impl AiScope {
    /// Everything shared, with no project.
    pub fn new(allowlist_tag: impl Into<String>) -> AiScope {
        AiScope {
            allowlist_tag: allowlist_tag.into(),
            project: None,
            strict: false,
        }
    }

    pub fn with_project(self, project: Option<FolderId>, strict: bool) -> AiScope {
        AiScope {
            project,
            strict,
            ..self
        }
    }

    /// The same scope with nothing held outside the project.
    fn open(&self) -> AiScope {
        AiScope {
            strict: false,
            ..self.clone()
        }
    }
}

/// Who made a change a version holds: the AI app's display name, as
/// "Claude Code", and the model it said it runs, as "Claude Opus 5.5".
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AiAuthor {
    pub app: String,
    pub model: Option<String>,
}

/// Why a path names no note or folder an AI app may use. Each message is
/// one line that says what to do; none names anything that doesn't show.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PathError {
    /// No visible note has this path or id. `folder` is the deepest
    /// visible folder the path named, with how many visible notes sit
    /// directly in it.
    NoNote {
        path: String,
        folder: Option<(String, usize)>,
    },
    /// No visible folder has this path.
    NoFolder {
        path: String,
        folder: Option<(String, usize)>,
    },
    /// Several visible notes have this path.
    Several { path: String, ids: Vec<SpaceId> },
    /// A folder the agent can't see has this name at this place.
    PrivateFolder { path: String },
    /// The connection is strict and the path is outside its project.
    OutsideProject { path: String, project: String },
    /// The connection is strict and has no project folder that shows.
    NoProject,
    /// The path goes deeper than [`AI_PATH_DEPTH_MAX`] folders.
    TooDeep { path: String },
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let browse = |f: &mut fmt::Formatter<'_>, folder: &Option<(String, usize)>| match folder {
            Some((path, notes)) => {
                let s = if *notes == 1 { "" } else { "s" };
                write!(f, "; {path} holds {notes} note{s}, browse it")
            }
            None => write!(f, "; browse the top level to find it"),
        };
        match self {
            PathError::NoNote { path, folder } => {
                write!(f, "no visible note \"{path}\"")?;
                browse(f, folder)
            }
            PathError::NoFolder { path, folder } => {
                write!(f, "no visible folder \"{path}\"")?;
                browse(f, folder)
            }
            PathError::Several { path, ids } => {
                let ids: Vec<String> = ids.iter().map(SpaceId::to_string).collect();
                write!(
                    f,
                    "{} notes have the path \"{path}\": {}; name one by its id",
                    ids.len(),
                    ids.join(", ")
                )
            }
            PathError::PrivateFolder { path } => write!(
                f,
                "You have a private folder named \"{path}\" here. Ask the user to share it in \
                 Flumen (right-click it, Share with AI), or pick another name."
            ),
            PathError::OutsideProject { path, project } => write!(
                f,
                "\"{path}\" is outside the project folder \"{project}\", and this connection \
                 is strict; use a path inside it"
            ),
            PathError::NoProject => write!(
                f,
                "this connection is strict and has no project folder yet, so it sees no \
                 notes; ask the user to allow the project it asks for, or pick one, in Flumen \
                 Settings, Local AI, under this app"
            ),
            PathError::TooDeep { .. } => write!(
                f,
                "the path goes more than {AI_PATH_DEPTH_MAX} folders deep; use a shorter one"
            ),
        }
    }
}

impl std::error::Error for PathError {}

/// What an agent reads at the start of a task, cheap to build.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct AiContext {
    /// A visible top-level page titled `Index` exists.
    pub setup_done: bool,
    /// That page as Markdown, cut at [`PROJECT_INDEX_MAX`] characters: the
    /// answers setup wrote. `None` until setup has run, and under `strict`,
    /// since it sits outside the project.
    pub root_index: Option<String>,
    /// The list items or lines of `Preferences/Index`, at most
    /// [`ALWAYS_MAX`].
    pub always: Vec<String>,
    /// `Preferences/Index` held more than [`ALWAYS_MAX`].
    pub always_truncated: bool,
    /// The titles of the other visible pages directly in `Preferences/`.
    /// Empty under `strict`, which can't read them.
    pub topics: Vec<String>,
    /// Those pages' lines, in the order of `topics`, as the Always lines
    /// are gathered. A page whose document isn't in memory has none.
    pub topic_lines: Vec<AiTopic>,
    /// The project folder's path.
    pub project: Option<String>,
    /// The project's `Index` as Markdown, cut at [`PROJECT_INDEX_MAX`]
    /// characters.
    pub project_index: Option<String>,
    pub strict: bool,
}

/// One Preferences topic's lines: the rules for one kind of work.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct AiTopic {
    /// The page's title, as `Rust`.
    pub title: String,
    /// Its list items or lines, at most [`ALWAYS_MAX`].
    pub lines: Vec<String>,
    /// It held more than [`ALWAYS_MAX`].
    pub truncated: bool,
}

impl From<&str> for AiTopic {
    /// A topic by its title alone, its lines unknown.
    fn from(title: &str) -> AiTopic {
        AiTopic {
            title: title.to_owned(),
            ..AiTopic::default()
        }
    }
}

impl From<String> for AiTopic {
    fn from(title: String) -> AiTopic {
        AiTopic {
            title,
            ..AiTopic::default()
        }
    }
}

/// What `Library::sees` needs of a scope, worked out once per call.
struct Sight {
    tag: Option<crate::id::TagId>,
    strict: bool,
    /// The project when `strict`; `None` there sees nothing.
    project: Option<FolderId>,
}

/// How the AI verbs of `ai.rs` decide which notes they may touch: by the
/// allowlist tag alone, as the tools before M31 do, or by a scope.
#[derive(Clone, Copy)]
pub(super) enum AiGate<'a> {
    Tag(&'a str),
    Scope(&'a AiScope),
}

/// `text` cut to at most `max` characters.
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => text[..at].to_owned(),
        None => text.to_owned(),
    }
}

/// `text` in at most `max` characters: whole when it fits, otherwise cut at
/// the last word boundary that leaves room for a closing "…". A first word
/// longer than that is cut inside it.
fn cut_words(text: &str, max: usize) -> String {
    if max == 0 || text.chars().nth(max).is_none() {
        return cut(text, max);
    }
    let room = text
        .char_indices()
        .nth(max - 1)
        .map_or(text.len(), |(at, _)| at);
    let head = &text[..room];
    let at_boundary = text[room..].starts_with(char::is_whitespace);
    let kept = match head.rfind(char::is_whitespace) {
        _ if at_boundary => head,
        Some(space) if !head[..space].trim_end().is_empty() => &head[..space],
        _ => head,
    };
    format!("{}…", kept.trim_end())
}

/// The lines of a page's text blocks, headings, code, cards, and images
/// left out, each trimmed and none empty, a link to a note `hidden` names
/// as `hide_links` shows it.
fn text_lines<'d>(
    doc: &'d Document,
    hidden: crate::export::HiddenNotes<'d>,
) -> impl Iterator<Item = String> + 'd {
    doc.iter()
        .filter(|(block, _)| {
            matches!(
                block.kind(),
                BlockKind::Paragraph
                    | BlockKind::Bulleted
                    | BlockKind::Numbered
                    | BlockKind::Check { .. }
                    | BlockKind::Quote
                    | BlockKind::Callout(_)
            )
        })
        .flat_map(move |(block, _)| {
            crate::export::hide_links(block.text(), block.marks(), hidden)
                .split('\n')
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
}

impl<P: Persist> Library<P> {
    /// Whether `id` or a folder above it is shared with AI apps.
    pub fn folder_shared(&self, id: FolderId) -> bool {
        let mut at = self.folder(id);
        let mut steps = 0;
        while let Some(folder) = at {
            if folder.shared_with_ai() {
                return true;
            }
            steps += 1;
            if steps > self.folders.len() {
                return false;
            }
            at = folder.parent().and_then(|p| self.folder(p));
        }
        false
    }

    /// Shares a folder with AI apps, which tags every note in it at any
    /// depth, trashed ones too, or stops sharing it, which takes the tag
    /// off every note in it that no longer sits in a shared folder;
    /// `last_ai_tagging` says which, for `undo_folder_shared`. Only the
    /// Flumen UI calls it; no tool or command does. Refused for a folder
    /// that is gone.
    pub fn set_folder_shared(
        &mut self,
        id: FolderId,
        shared: bool,
        now: Timestamp,
    ) -> Result<(), Refused> {
        self.start_ai_tagging();
        let folder = self.folder(id).ok_or(Refused)?;
        if folder.shared_with_ai() != shared {
            let mut batch = vec![];
            self.share_and_tag(id, shared, now, &mut batch);
            self.commit(batch);
        }
        Ok(())
    }

    /// What `sees` needs of a scope, worked out once per call.
    fn sight(&self, scope: &AiScope) -> Sight {
        Sight {
            tag: self.ai_tag_id(&scope.allowlist_tag),
            strict: scope.strict,
            project: if scope.strict {
                self.ai_project(scope)
            } else {
                None
            },
        }
    }

    /// Whether `note` is visible by its tag, in the Trash or not.
    fn sees(&self, note: &Space, sight: &Sight) -> bool {
        if note.is_inbox() || !sight.tag.is_some_and(|tag| note.tags().contains(&tag)) {
            return false;
        }
        if !sight.strict {
            return true;
        }
        // Through the folders it sits in as stored, so a note in a folder
        // in the Trash is still in its project.
        sight
            .project
            .is_some_and(|project| self.stored_within(note, project))
    }

    /// `sees` for one note under `scope`.
    fn ai_shares(&self, note: &Space, scope: &AiScope) -> bool {
        self.sees(note, &self.sight(scope))
    }

    /// Whether an AI app with `scope` may see `space`: an active note, not
    /// the Inbox, that carries the allowlist tag, inside the project when
    /// `strict`.
    pub fn ai_visible(&self, space: SpaceId, scope: &AiScope) -> bool {
        self.spaces
            .get(&space)
            .is_some_and(|note| note.is_active() && self.ai_shares(note, scope))
    }

    /// When `space` is a trashed note the same rule lets `scope` see, when
    /// it went to the Trash.
    pub fn ai_visible_trashed(&self, space: SpaceId, scope: &AiScope) -> Option<Timestamp> {
        let note = self.spaces.get(&space)?;
        match note.lifecycle() {
            Lifecycle::Trashed { at } if self.ai_shares(note, scope) => Some(at),
            _ => None,
        }
    }

    /// Every note `scope` sees, most recently changed first.
    pub fn ai_visible_notes(&self, scope: &AiScope) -> Vec<&Space> {
        let sight = self.sight(scope);
        let mut out: Vec<&Space> = self
            .spaces
            .values()
            .filter(|note| note.is_active() && self.sees(note, &sight))
            .collect();
        out.sort_by_key(|s| Reverse((s.updated_at(), s.id())));
        out
    }

    /// Every trashed note `scope` sees, with when it went to the Trash, the
    /// one trashed last first.
    pub fn ai_trashed_notes(&self, scope: &AiScope) -> Vec<(&Space, Timestamp)> {
        let sight = self.sight(scope);
        let mut out: Vec<(&Space, Timestamp)> = self
            .spaces
            .values()
            .filter_map(|note| match note.lifecycle() {
                Lifecycle::Trashed { at } if self.sees(note, &sight) => Some((note, at)),
                _ => None,
            })
            .collect();
        out.sort_by_key(|(s, at)| Reverse((*at, s.id())));
        out
    }

    /// The connection's project folder, when it shows to the scope without
    /// `strict`. A project that is private counts as none.
    pub fn ai_project(&self, scope: &AiScope) -> Option<FolderId> {
        let project = scope.project?;
        self.shown_folders(&scope.open(), false)
            .contains(&project)
            .then_some(project)
    }

    /// The folders that show to `scope`. `trash` counts trashed notes
    /// instead of active ones, so the Trash tools name their folders too.
    fn shown_folders(&self, scope: &AiScope, trash: bool) -> HashSet<FolderId> {
        let sight = self.sight(scope);
        let mut seeds: Vec<FolderId> = self
            .folders()
            .filter(|f| self.folder_shared(f.id()))
            .map(Folder::id)
            .collect();
        seeds.extend(
            self.spaces
                .values()
                .filter(|note| note.is_active() != trash && self.sees(note, &sight))
                .filter_map(|note| self.space_folder(note.id())),
        );
        let mut shown = HashSet::new();
        for seed in seeds {
            let mut at = Some(seed);
            while let Some(id) = at {
                if !shown.insert(id) || shown.len() > self.folders.len() {
                    break;
                }
                at = self.folder(id).and_then(Folder::parent);
            }
        }
        if scope.strict {
            match sight.project {
                Some(project) => shown.retain(|id| self.folder_within(*id, project)),
                None => shown.clear(),
            }
        }
        shown
    }

    /// Whether folder `id` shows to `scope`: it is shared, or a folder or
    /// note below it shows, and with `strict` it is the project or in it.
    pub fn ai_folder_shows(&self, id: FolderId, scope: &AiScope) -> bool {
        self.shown_folders(scope, false).contains(&id)
    }

    /// The trimmed tree: every folder that shows to `scope`, parents before
    /// children, by path. With `strict` it starts at the project.
    pub fn ai_visible_folders(&self, scope: &AiScope) -> Vec<FolderId> {
        self.sorted_folders(self.shown_folders(scope, false))
    }

    /// The folders that can be a connection's project: every folder that
    /// shows to `scope`. Settings offers these, and Connect copies each
    /// one's `Index`, so a change to any project's rules is told.
    pub fn ai_project_folders(&self, scope: &AiScope) -> Vec<FolderId> {
        self.ai_visible_folders(scope)
    }

    fn sorted_folders(&self, folders: HashSet<FolderId>) -> Vec<FolderId> {
        let mut out: Vec<(String, FolderId)> = folders
            .into_iter()
            .map(|id| (path_key(&self.folder_path(id)), id))
            .collect();
        out.sort_by(|a, b| a.0.split('/').cmp(b.0.split('/')).then(a.1.cmp(&b.1)));
        out.into_iter().map(|(_, id)| id).collect()
    }

    /// The path of a folder that shows to `scope`, as `Projects/Flumen`.
    pub fn ai_folder_path(&self, id: FolderId, scope: &AiScope) -> Option<String> {
        self.ai_folder_shows(id, scope)
            .then(|| self.folder_path(id))
    }

    /// The path of a note `scope` sees, active or trashed: its folder's path
    /// and its title, as `Projects/Flumen/Plans/Sync plan`; a top-level note
    /// is just its title, and an untitled one is `Untitled`.
    pub fn ai_note_path(&self, space: SpaceId, scope: &AiScope) -> Option<String> {
        let note = self.spaces.get(&space)?;
        if !self.ai_shares(note, scope) {
            return None;
        }
        Some(self.note_path(note))
    }

    /// The folders from the top down to `folder`; empty at the top level.
    fn folder_chain(&self, folder: Option<FolderId>) -> Vec<FolderId> {
        let mut chain = Vec::new();
        let mut at = folder.filter(|id| self.folder(*id).is_some());
        while let Some(id) = at {
            // A stored loop stops where it comes round again.
            if chain.contains(&id) {
                break;
            }
            chain.push(id);
            at = self.folder(id).and_then(|f| f.parent());
        }
        chain.reverse();
        chain
    }

    /// The notes `scope` sees, as a `[[Title]]` in a note an AI app writes
    /// in `here` names them: a title the one nearest to `here`, and a
    /// `Folder/Title` path from `here` or from the top. Nothing it can't
    /// see is among them.
    pub(super) fn ai_note_names(&self, scope: &AiScope, here: Option<FolderId>) -> NoteNames {
        let here_path = here
            .filter(|id| self.folder(*id).is_some())
            .map(|id| path_key(&self.folder_path(id)))
            .unwrap_or_default();
        NoteNames::near(
            self.ai_visible_notes(scope).into_iter().map(|note| {
                let folders = self.folder_chain(self.space_folder(note.id()));
                (note, folders, path_key(&self.note_path(note)))
            }),
            self.folder_chain(here),
            here_path,
        )
    }

    fn note_path(&self, note: &Space) -> String {
        let title = link_title(note);
        match self.space_folder(note.id()) {
            Some(folder) => format!("{}/{title}", self.folder_path(folder)),
            None => title,
        }
    }

    /// The deepest folder showing in `shown` that `key`'s parts name from
    /// the top, with the visible notes directly in it.
    fn deepest_shown(
        &self,
        key: &str,
        shown: &HashSet<FolderId>,
        scope: &AiScope,
        trash: bool,
    ) -> Option<(String, usize)> {
        let sight = self.sight(scope);
        // Each shown folder is tried against the path once, so a path of
        // any length costs no more than the folders there are.
        let starts = |folder: &str| {
            !folder.is_empty()
                && key
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        let (_, id) = shown
            .iter()
            .map(|id| (path_key(&self.folder_path(*id)), *id))
            .filter(|(folder, _)| starts(folder))
            .max_by_key(|(folder, id)| (folder.len(), *id))?;
        let notes = self
            .spaces
            .values()
            .filter(|note| {
                note.is_active() != trash
                    && self.sees(note, &sight)
                    && self.space_folder(note.id()) == Some(id)
            })
            .count();
        Some((self.folder_path(id), notes))
    }

    fn resolve_in(
        &self,
        id_or_path: &str,
        scope: &AiScope,
        trash: bool,
    ) -> Result<SpaceId, PathError> {
        let wanted = id_or_path.trim();
        let sight = self.sight(scope);
        let sees = |note: &Space| note.is_active() != trash && self.sees(note, &sight);
        if let Some(id) = SpaceId::parse_str(wanted)
            && self.spaces.get(&id).is_some_and(sees)
        {
            return Ok(id);
        }
        let key = path_key(wanted);
        let mut found: Vec<&Space> = if key.is_empty() {
            vec![]
        } else {
            self.spaces
                .values()
                .filter(|note| sees(note) && path_key(&self.note_path(note)) == key)
                .collect()
        };
        match found.len() {
            1 => Ok(found[0].id()),
            0 => Err(PathError::NoNote {
                path: cut(wanted, PATH_SHOWN_MAX),
                folder: self.deepest_shown(&key, &self.shown_folders(scope, trash), scope, trash),
            }),
            _ => {
                found.sort_by_key(|note| (note.created_at(), note.id()));
                Err(PathError::Several {
                    path: cut(wanted, PATH_SHOWN_MAX),
                    ids: found.iter().map(|note| note.id()).collect(),
                })
            }
        }
    }

    /// The note `id_or_path` names among those `scope` sees: its id, or its
    /// path, matched ignoring case and extra spaces. A note it can't see
    /// never matches, and the error is the one a missing note gives.
    pub fn ai_resolve_note(&self, id_or_path: &str, scope: &AiScope) -> Result<SpaceId, PathError> {
        self.resolve_in(id_or_path, scope, false)
    }

    /// `ai_resolve_note` for the notes in the Trash.
    pub fn ai_resolve_trashed(
        &self,
        id_or_path: &str,
        scope: &AiScope,
    ) -> Result<SpaceId, PathError> {
        self.resolve_in(id_or_path, scope, true)
    }

    /// Refuses `key` under a strict scope when it isn't the project or in
    /// it. `Ok` when the scope isn't strict.
    fn check_in_project(&self, path: &str, key: &str, scope: &AiScope) -> Result<(), PathError> {
        if !scope.strict {
            return Ok(());
        }
        let project = self.ai_project(scope).ok_or(PathError::NoProject)?;
        let project_path = self.folder_path(project);
        let project_key = path_key(&project_path);
        if key == project_key || key.starts_with(&format!("{project_key}/")) {
            Ok(())
        } else {
            Err(PathError::OutsideProject {
                path: cut(path.trim(), PATH_SHOWN_MAX),
                project: project_path,
            })
        }
    }

    /// The folder `path` names among those that show to `scope`; `""` or
    /// `"/"` is the top level, which a strict scope refuses.
    pub fn ai_resolve_folder(
        &self,
        path: &str,
        scope: &AiScope,
    ) -> Result<Option<FolderId>, PathError> {
        let key = path_key(path);
        self.check_in_project(path, &key, scope)?;
        if key.is_empty() {
            return Ok(None);
        }
        let shown = self.shown_folders(scope, false);
        shown
            .iter()
            .find(|id| path_key(&self.folder_path(**id)) == key)
            .map(|id| Some(*id))
            .ok_or_else(|| PathError::NoFolder {
                path: cut(path.trim(), PATH_SHOWN_MAX),
                folder: self.deepest_shown(&key, &shown, scope, false),
            })
    }

    /// The folder at `path` for an agent, made where it is missing. A folder
    /// that shows is used; a missing one is made shared with AI apps, since
    /// it is empty; a folder of that name that doesn't show stops it, and
    /// is never shared. A strict scope refuses a path outside its project.
    /// Nothing is made when it is refused.
    pub fn ai_ensure_folder(
        &mut self,
        path: &str,
        scope: &AiScope,
        now: Timestamp,
    ) -> Result<Option<FolderId>, PathError> {
        let parts: Vec<String> = path
            .split('/')
            .filter_map(folder_name)
            .take(AI_PATH_DEPTH_MAX + 1)
            .collect();
        if parts.len() > AI_PATH_DEPTH_MAX {
            return Err(PathError::TooDeep {
                path: cut(path.trim(), PATH_SHOWN_MAX),
            });
        }
        let key = path_key(&parts.join("/"));
        self.check_in_project(path, &key, scope)?;
        // Inside a strict project the tree is the same with or without
        // `strict`, and above it only the project's parents are walked.
        let shown = self.shown_folders(&scope.open(), false);
        let mut at: Option<FolderId> = None;
        let mut walked: Vec<&str> = vec![];
        let mut made = vec![];
        for part in &parts {
            walked.push(part);
            at = Some(match self.sibling_named(at, part, None) {
                Some(found) if shown.contains(&found) || made.contains(&found) => found,
                Some(_) => {
                    return Err(PathError::PrivateFolder {
                        path: walked.join("/"),
                    });
                }
                None => {
                    let folder = Folder::new(part.clone(), at, now).with_shared_with_ai(true);
                    let id = folder.id();
                    self.folders.insert(id, folder);
                    made.push(id);
                    id
                }
            });
        }
        if !made.is_empty() {
            let batch = made
                .iter()
                .map(|id| Change::Folder(self.folders[id].clone()))
                .collect();
            self.commit(batch);
        }
        Ok(at)
    }

    /// Whether `scope` may put a note in `folder`: the top level unless
    /// strict, else a folder that shows, inside the project when strict.
    fn ai_may_place(&self, folder: Option<FolderId>, scope: &AiScope) -> bool {
        match folder {
            None => !scope.strict,
            Some(folder) => self.ai_folder_shows(folder, scope),
        }
    }

    /// Puts a note an agent made or moves in `folder` and gives it the
    /// allowlist tag, with `extra_tags` too. The tag goes on wherever the
    /// note lands, so an agent's note never hides from it.
    fn place_ai_note(
        &mut self,
        space: SpaceId,
        folder: Option<FolderId>,
        scope: &AiScope,
        extra_tags: &[TagName],
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) -> Result<(), AiNoteError> {
        let allow_name = super::parse_allowlist_tag(&scope.allowlist_tag)
            .ok_or_else(|| AiNoteError::InvalidOp("invalid allowlist tag".into()))?;
        self.change(space, batch, |s| s.set_folder(folder));
        self.apply_ai_tags(space, &allow_name, extra_tags, now, batch);
        Ok(())
    }

    /// `create_ai_page` for a scope: the page goes in `folder`, which must
    /// show to it (the top level unless strict), and gets the allowlist tag.
    /// `[[Title]]` links only notes the scope sees.
    pub fn create_ai_page_in(
        &mut self,
        title: Option<&str>,
        blocks: Vec<ParsedBlock>,
        folder: Option<FolderId>,
        scope: &AiScope,
        extra_tags: &[TagName],
        now: Timestamp,
    ) -> Result<(SpaceId, Vec<BlockId>), AiNoteError> {
        if !self.ai_may_place(folder, scope) {
            return Err(AiNoteError::NotFound);
        }
        let mut blocks = blocks;
        let names = self.ai_note_names(scope, folder);
        link_note_titles(&mut blocks, &|title| names.find(title));
        let (id, block_ids, mut batch) = self.build_page(title, blocks, now);
        self.place_ai_note(id, folder, scope, extra_tags, now, &mut batch)?;
        self.commit(batch);
        self.sink.commit_now();
        Ok((id, block_ids))
    }

    /// `create_ai_canvas` for a scope, placed as `create_ai_page_in` places
    /// a page.
    #[allow(clippy::too_many_arguments)]
    pub fn create_ai_canvas_in(
        &mut self,
        title: Option<&str>,
        spec: CanvasSpec,
        folder: Option<FolderId>,
        scope: &AiScope,
        extra_tags: &[TagName],
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<CreatedCanvas, AiNoteError> {
        if !self.ai_may_place(folder, scope) {
            return Err(AiNoteError::NotFound);
        }
        let mut spec = spec;
        for node in &mut spec.nodes {
            self.ai_look_up_card(&mut node.card, scope)?;
        }
        let (created, mut batch) = self.build_canvas(title, spec, measure, now)?;
        self.place_ai_note(created.space_id, folder, scope, extra_tags, now, &mut batch)?;
        self.commit(batch);
        self.sink.commit_now();
        Ok(created)
    }

    /// Moves a note `scope` sees into `folder`, which must show to it (the
    /// top level unless strict). It keeps the allowlist tag wherever it
    /// goes, so an agent's move never hides a note from it; only the user's
    /// moves out of a shared folder take the tag off.
    pub fn ai_move_note(
        &mut self,
        space: SpaceId,
        folder: Option<FolderId>,
        scope: &AiScope,
        now: Timestamp,
    ) -> Result<(), AiNoteError> {
        if !self.ai_visible(space, scope) || !self.ai_may_place(folder, scope) {
            return Err(AiNoteError::NotFound);
        }
        let mut batch = vec![];
        self.place_ai_note(space, folder, scope, &[], now, &mut batch)?;
        if !batch.is_empty() {
            touch(&mut self.spaces, space, now, &mut batch);
        }
        self.commit(batch);
        Ok(())
    }

    /// The page directly in `folder`, or at the top level, titled `Index`
    /// ignoring case, the oldest if several. Any note, shared or not, so
    /// only for Flumen itself (Connect's copies of `Skills/`); an AI app's
    /// reply uses `ai_folder_index`, which never names a private note.
    pub fn folder_index(&self, folder: Option<FolderId>) -> Option<SpaceId> {
        self.index_among(folder, |_| true)
    }

    /// `folder_index` among the notes `scope` sees.
    pub fn ai_folder_index(&self, folder: Option<FolderId>, scope: &AiScope) -> Option<SpaceId> {
        let sight = self.sight(scope);
        self.index_among(folder, |note| self.sees(note, &sight))
    }

    fn index_among(
        &self,
        folder: Option<FolderId>,
        keep: impl Fn(&Space) -> bool,
    ) -> Option<SpaceId> {
        self.spaces
            .values()
            .filter(|note| {
                note.is_active()
                    && !note.is_inbox()
                    && note.layout() == Layout::Pages
                    && note
                        .title()
                        .is_some_and(|t| t.as_str().trim().eq_ignore_ascii_case(INDEX_TITLE))
                    && self.space_folder(note.id()) == folder
                    && keep(note)
            })
            .min_by_key(|note| (note.created_at(), note.id()))
            .map(Space::id)
    }

    /// An `Index` note's line for a folder listing: its first non-empty
    /// line that isn't a heading, at most [`INDEX_LINE_MAX`] characters; a
    /// longer line ends at a word boundary with "…".
    /// `None` when `scope` can't see the note, its document isn't in
    /// memory, or it holds no such line.
    pub fn index_line(&self, space: SpaceId, scope: &AiScope) -> Option<String> {
        if !self.ai_visible(space, scope) {
            return None;
        }
        let doc = &self.documents.get(&space)?.document;
        if doc.layout() != Layout::Pages {
            return None;
        }
        let hidden = |id| self.ai_hidden_title(id, scope);
        text_lines(doc, &hidden)
            .next()
            .map(|line| cut_words(&line, INDEX_LINE_MAX))
    }

    /// The title of `note` when `scope` can't see it, which a link to it
    /// mustn't show; `None` when `scope` sees it, or Flumen no longer holds
    /// it.
    pub fn ai_hidden_title(&self, note: SpaceId, scope: &AiScope) -> Option<String> {
        let space = self.spaces.get(&note)?;
        (!self.ai_visible(note, scope)).then(|| link_title(space))
    }

    /// The top-level folder named `name`, ignoring case, when it shows to
    /// `scope`.
    fn top_folder_shown(&self, name: &str, scope: &AiScope) -> Option<FolderId> {
        let id = self.sibling_named(None, name, None)?;
        self.ai_folder_shows(id, scope).then_some(id)
    }

    /// The notes whose documents `ai_context` reads, to load before calling
    /// it: the top-level `Index`, `Preferences/Index`, the Preferences
    /// topics unless `strict`, and the project's `Index`.
    pub fn ai_context_notes(&self, scope: &AiScope) -> Vec<SpaceId> {
        let open = scope.open();
        let mut notes = vec![];
        notes.extend(self.ai_folder_index(None, &open));
        if let Some(prefs) = self.top_folder_shown(PREFERENCES_FOLDER, &open) {
            let index = self.ai_folder_index(Some(prefs), &open);
            notes.extend(index);
            if !scope.strict {
                notes.extend(self.topic_notes(prefs, index, scope).iter().map(|n| n.id()));
            }
        }
        if let Some(project) = self.ai_project(scope)
            && let Some(index) = self.ai_folder_index(Some(project), &open)
        {
            notes.push(index);
        }
        notes
    }

    /// What an agent reads at the start of a task. A note whose document
    /// isn't in memory adds nothing; load `ai_context_notes` first. Under
    /// `strict` the Always lines and the project's `Index` still come, as
    /// they are the user's instructions, while the topics don't.
    pub fn ai_context(&self, scope: &AiScope) -> AiContext {
        self.ai_context_with(scope, &self.ai_preferences(&scope.allowlist_tag))
    }

    /// The Preferences notes AI apps see, with no project: `Preferences/Index`
    /// first, then the topics by title, each with its title and lines, a
    /// link to a private note in them as `hide_links` shows it.
    pub fn ai_preferences(&self, tag: &str) -> Vec<AiPreference> {
        let open = AiScope::new(tag.to_owned());
        let Some(prefs) = self.top_folder_shown(PREFERENCES_FOLDER, &open) else {
            return Vec::new();
        };
        let hidden = |id| self.ai_hidden_title(id, &open);
        let lines_of = |id: SpaceId, title: String| {
            let mut topic = AiTopic {
                title,
                ..AiTopic::default()
            };
            if let Some(doc) = self.documents.get(&id).map(|doc| &doc.document) {
                let mut lines = text_lines(doc, &hidden);
                topic.lines = lines.by_ref().take(ALWAYS_MAX).collect();
                topic.truncated = lines.next().is_some();
            }
            topic
        };
        let index = self.ai_folder_index(Some(prefs), &open);
        let mut out: Vec<AiPreference> = index
            .and_then(|id| self.spaces.get(&id))
            .map(|note| AiPreference {
                id: note.id(),
                index: true,
                topic: lines_of(note.id(), link_title(note)),
            })
            .into_iter()
            .collect();
        let mut topics: Vec<AiPreference> = self
            .topic_notes(prefs, index, &open)
            .into_iter()
            .map(|note| AiPreference {
                id: note.id(),
                index: false,
                topic: lines_of(note.id(), link_title(note)),
            })
            .collect();
        topics.sort_by_key(|p| (p.topic.title.to_lowercase(), p.id));
        out.extend(topics);
        out
    }

    /// Every line of a Preferences note as `ai_preferences` reads its
    /// first [`ALWAYS_MAX`], a link to a note AI apps can't see as
    /// `hide_links` shows it: Connect holds an AI app's change to any of
    /// them, since the apps read the rest in the note. `None` while its
    /// document isn't in memory.
    pub fn ai_page_lines(&self, id: SpaceId, tag: &str) -> Option<Vec<String>> {
        let open = AiScope::new(tag.to_owned());
        let hidden = |note| self.ai_hidden_title(note, &open);
        let doc = &self.documents.get(&id)?.document;
        Some(text_lines(doc, &hidden).collect())
    }

    /// `ai_context`, with `prefs` for its Always lines and topics in place
    /// of what Preferences holds now: Connect gives what the user made or
    /// let through of them. The first entry marked `index` gives the Always
    /// lines; the topics come sorted by title.
    pub fn ai_context_with(&self, scope: &AiScope, prefs: &[AiPreference]) -> AiContext {
        let open = scope.open();
        let root = self.ai_folder_index(None, &open);
        let mut context = AiContext {
            setup_done: root.is_some(),
            // A strict connection sees nothing outside its project but the
            // Always lines and the project's own `Index`.
            root_index: root
                .filter(|_| !scope.strict)
                .and_then(|id| self.index_markdown(id, scope)),
            strict: scope.strict,
            ..AiContext::default()
        };
        if let Some(index) = prefs.iter().find(|p| p.index) {
            context.always = index.topic.lines.clone();
            context.always_truncated = index.topic.truncated;
        }
        if !scope.strict {
            let mut topics: Vec<AiTopic> = prefs
                .iter()
                .filter(|p| !p.index)
                .map(|p| p.topic.clone())
                .collect();
            topics.sort_by_key(|topic| topic.title.to_lowercase());
            context.topics = topics.iter().map(|topic| topic.title.clone()).collect();
            context.topic_lines = topics;
        }
        if let Some(project) = self.ai_project(scope) {
            context.project = Some(self.folder_path(project));
            let index = self.ai_folder_index(Some(project), &open);
            context.project_index = index.and_then(|id| self.index_markdown(id, scope));
        }
        context
    }

    /// The Preferences topics `scope` sees: the pages directly in `prefs`
    /// but its `Index`.
    fn topic_notes(&self, prefs: FolderId, index: Option<SpaceId>, scope: &AiScope) -> Vec<&Space> {
        self.ai_visible_notes(scope)
            .into_iter()
            .filter(|note| {
                Some(note.id()) != index
                    && note.layout() == Layout::Pages
                    && self.space_folder(note.id()) == Some(prefs)
            })
            .collect()
    }

    /// An `Index` note as Markdown, cut at [`PROJECT_INDEX_MAX`]
    /// characters, a link to a note `scope` can't see showing neither link
    /// nor title. `None` while its document isn't in memory. The caller has
    /// checked that its scope sees the note.
    fn index_markdown(&self, index: SpaceId, scope: &AiScope) -> Option<String> {
        let doc = &self.documents.get(&index)?.document;
        let hidden = |id| self.ai_hidden_title(id, scope);
        let (markdown, _) = crate::export::markdown_hiding(
            doc,
            INDEX_TITLE,
            &hidden,
            |_| None::<&str>,
            crate::export::Cards::Shorthand,
        );
        Some(cut(markdown.trim_end(), PROJECT_INDEX_MAX))
    }

    /// The Markdown of the `Index` of `folder`, or of the top level, among
    /// the notes `scope` sees, cut at [`PROJECT_INDEX_MAX`] characters.
    /// `None` when there is none or its document isn't in memory.
    pub fn ai_index_markdown(&self, folder: Option<FolderId>, scope: &AiScope) -> Option<String> {
        self.ai_folder_index(folder, scope)
            .and_then(|id| self.index_markdown(id, scope))
    }

    /// The project folder for an app working in a folder named
    /// `repo_folder_name`: the folder of that name, ignoring case, that
    /// shows to `scope` and sits directly in a top-level folder, as
    /// `Projects/Flumen`, or in a folder named `Projects` at any depth, as
    /// `AI/Projects/Flumen` when setup keeps agents' notes under `AI/`.
    /// `None` when there is none or several, so Settings picks.
    pub fn project_for_cwd(&self, repo_folder_name: &str, scope: &AiScope) -> Option<FolderId> {
        let name = folder_name(repo_folder_name)?.to_lowercase();
        let open = scope.open();
        let shown = self.shown_folders(&open, false);
        let mut found = self.folders().filter(|folder| {
            shown.contains(&folder.id())
                && folder.name().to_lowercase() == name
                && folder
                    .parent()
                    .and_then(|p| self.folder(p))
                    .is_some_and(|p| {
                        p.parent().is_none() || p.name().eq_ignore_ascii_case(PROJECTS_FOLDER)
                    })
        });
        let first = found.next()?;
        found.next().is_none().then_some(first.id())
    }

    /// The title of `note` when `gate` doesn't let its caller see it, which
    /// a link to it mustn't show.
    pub(super) fn gate_hidden_title(&self, gate: AiGate<'_>, note: SpaceId) -> Option<String> {
        match gate {
            AiGate::Scope(scope) => self.ai_hidden_title(note, scope),
            AiGate::Tag(_) => {
                let space = self.spaces.get(&note)?;
                (!self.gate_allows(gate, note)).then(|| link_title(space))
            }
        }
    }

    /// The notes `doc` links, or shows a note card of, that `gate` doesn't
    /// let its caller see, with their titles: what its copy masks.
    pub(super) fn hidden_in(
        &self,
        gate: AiGate<'_>,
        doc: &Document,
    ) -> std::collections::HashMap<SpaceId, String> {
        doc.iter()
            .flat_map(|(block, _)| {
                block
                    .marks()
                    .links()
                    .iter()
                    .filter_map(|link| link.target.note())
                    .chain(block.kind().card_target())
                    .collect::<Vec<_>>()
            })
            .filter_map(|note| Some((note, self.gate_hidden_title(gate, note)?)))
            .collect()
    }

    /// Whether block `block` of `space` holds a link to a note `scope`
    /// can't see. `false` while its document isn't in memory.
    pub fn ai_block_hides_link(&self, space: SpaceId, block: BlockId, scope: &AiScope) -> bool {
        let Some(doc) = self.document(space) else {
            return false;
        };
        let Some(ix) = doc.index_of(block) else {
            return false;
        };
        let hidden = |note| self.ai_hidden_title(note, scope);
        !doc.masked_block(ix, &hidden).1.is_empty()
    }

    pub(super) fn gate_allows(&self, gate: AiGate<'_>, space: SpaceId) -> bool {
        match gate {
            AiGate::Tag(tag) => self.is_ai_note(space, tag),
            AiGate::Scope(scope) => self.ai_visible(space, scope),
        }
    }

    pub(super) fn gate_notes(&self, gate: AiGate<'_>) -> Vec<&Space> {
        match gate {
            AiGate::Tag(tag) => self.ai_notes(tag),
            AiGate::Scope(scope) => self.ai_visible_notes(scope),
        }
    }

    /// `apply_ai_page_ops` on a note `scope` sees.
    pub fn ai_apply_page_ops(
        &mut self,
        space: SpaceId,
        scope: &AiScope,
        rename: Option<&str>,
        ops: Vec<PageOp>,
        now: Timestamp,
    ) -> Result<PageEdits, AiNoteError> {
        self.page_ops_gated(AiGate::Scope(scope), space, rename, ops, now)
    }

    /// `find_ai_block` on a note `scope` sees.
    pub fn ai_find_block(
        &self,
        space: SpaceId,
        scope: &AiScope,
        find: &str,
    ) -> Result<BlockId, AiNoteError> {
        self.find_block_gated(AiGate::Scope(scope), space, find)
    }

    /// `apply_ai_canvas_ops` on a note `scope` sees.
    pub fn ai_apply_canvas_ops(
        &mut self,
        space: SpaceId,
        scope: &AiScope,
        rename: Option<&str>,
        ops: CanvasOps,
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<UpdatedCanvas, AiNoteError> {
        if !self.ai_visible(space, scope) {
            return Err(AiNoteError::NotFound);
        }
        let mut ops = ops;
        for card in ops
            .add_nodes
            .iter_mut()
            .map(|node| &mut node.card)
            .chain(ops.update_nodes.iter_mut().map(|node| &mut node.card))
        {
            self.ai_look_up_card(card, scope)?;
        }
        self.canvas_ops_gated(AiGate::Scope(scope), space, rename, ops, measure, now)
    }

    /// Looks up the note a note card names by its path, only among the
    /// notes `scope` sees, so a card never shows a note the agent can't.
    /// A note it can't see is refused as a missing one is.
    fn ai_look_up_card(
        &self,
        card: &mut Option<super::NodeCard>,
        scope: &AiScope,
    ) -> Result<(), AiNoteError> {
        let Some(super::NodeCard::Named(path)) = card else {
            return Ok(());
        };
        let target = self
            .ai_resolve_note(path, scope)
            .map_err(|err| AiNoteError::InvalidOp(format!("note: {err}")))?;
        let title = self.spaces.get(&target).map(link_title).unwrap_or_default();
        *card = Some(super::NodeCard::Note { target, title });
        Ok(())
    }

    /// `add_ai_flashcards` on a note `scope` sees.
    pub fn ai_add_flashcards(
        &mut self,
        space: SpaceId,
        scope: &AiScope,
        cards: Vec<(String, Marks)>,
        now: Timestamp,
    ) -> Result<AddedCards, AiNoteError> {
        self.flashcards_gated(AiGate::Scope(scope), space, cards, now)
    }

    /// `touch_ai_note` on a note `scope` sees.
    pub fn ai_touch_note(&mut self, space: SpaceId, scope: &AiScope, now: Timestamp) {
        self.touch_gated(AiGate::Scope(scope), space, now);
    }
}
