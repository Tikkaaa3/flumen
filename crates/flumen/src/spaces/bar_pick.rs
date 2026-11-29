//! Picking several rows of the notes bar's tree. `Ctrl`+click picks a note
//! or a folder, or lets it go; `Shift`+click picks the rows between the last
//! pick and this one; `Ctrl+Space` picks the row with the keys. `Esc` or a
//! plain click lets go of them all.
//!
//! A drag of a picked row moves every pick, `Delete` sends them to the
//! Trash as one step Undo takes back, and the right-click menu on a picked
//! row moves, tags, shares, or trashes them all. Each goes through the same
//! library calls that act on one note or folder, so their rules hold here
//! too. A folder picked with a note or folder inside it takes that one along
//! instead of moving it on its own.

use std::collections::HashSet;
use std::rc::Rc;

use flumen_model::{
    FolderId, Library, Persist, Space, SpaceId, TagId, TagName, Timestamp, TrashedFolder,
};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, KeyBinding, Role, Window, actions, div,
    prelude::*, px,
};

use super::ai_share::{self, ShareMove, Shared};
use super::bar_tree::TreeUndo;
use super::tags::{Control, Popover, menu_item};
use super::tree::Row;
use super::{Notice, SpacesPage};
use crate::picker::{Dismissed, Listed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::replay::probe;
use crate::theme::Theme;

actions!(spaces, [TogglePick, TrashPicked]);

/// Around each row of the tree, where `Delete` and `Ctrl+Space` act.
pub(super) const PICK_KEYS: &str = "NotesTreeRow";

/// The notes bar's own key context: `SpaceControls`, as `tags::CONTROLS`
/// names it, and `NotesBar`, where `Delete` sends the picks to the Trash
/// while the bar holds the keys, as it does after a click on a row.
pub(super) const BAR_KEYS: &str = "SpaceControls NotesBar";

pub(super) fn bind_keys(cx: &mut impl crate::keys::Bind) {
    let context = Some("NotesTreeRow && !TextField");
    cx.bind_keys([
        KeyBinding::new("delete", TrashPicked, context),
        KeyBinding::new("ctrl-space", TogglePick, context),
        KeyBinding::new("delete", TrashPicked, Some("NotesBar && !TextField")),
    ]);
}

/// A row of the tree that can be picked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Pick {
    Folder(FolderId),
    Note(SpaceId),
}

impl Pick {
    pub(super) fn of(row: &Row) -> Pick {
        match row {
            Row::Folder { id, .. } => Pick::Folder(*id),
            Row::Note { id, .. } => Pick::Note(*id),
        }
    }
}

/// The picked rows, in the order they were picked, and the row a
/// `Shift`+click's range starts from.
#[derive(Default)]
pub(super) struct Picks {
    items: Vec<Pick>,
    anchor: Option<Pick>,
    /// A click changed the picks since the bar last drew, for the report's
    /// pick timing.
    changed: bool,
}

impl Picks {
    /// Whether a click changed the picks since the last call.
    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn contains(&self, pick: Pick) -> bool {
        self.items.contains(&pick)
    }

    pub(super) fn items(&self) -> &[Pick] {
        &self.items
    }

    pub(super) fn clear(&mut self) {
        self.items.clear();
        self.anchor = None;
    }

    /// Picks only `pick`.
    pub(super) fn only(&mut self, pick: Pick) {
        self.items = vec![pick];
        self.anchor = Some(pick);
    }

    /// Picks `pick`, or lets it go when it is picked.
    pub(super) fn toggle(&mut self, pick: Pick) {
        match self.items.iter().position(|p| *p == pick) {
            Some(at) => {
                self.items.remove(at);
            }
            None => self.items.push(pick),
        }
        self.anchor = Some(pick);
        self.changed = true;
    }

    /// Picks the rows from the anchor, or from `from` without one, to `to`.
    pub(super) fn range(&mut self, rows: &[Row], to: Pick, from: Option<Pick>) {
        let from = self.anchor.or(from).unwrap_or(to);
        self.items = range(rows, from, to);
        self.anchor = Some(from);
        self.changed = true;
    }

    /// Lets go of picks whose rows no longer show.
    pub(super) fn keep_shown(&mut self, rows: &[Row]) -> bool {
        let shown: HashSet<Pick> = rows.iter().map(Pick::of).collect();
        let before = self.items.len();
        self.items.retain(|pick| shown.contains(pick));
        before != self.items.len()
    }
}

/// The rows from `from` to `to`, both in, in the order they show. A row
/// that doesn't show picks only `to`.
pub(super) fn range(rows: &[Row], from: Pick, to: Pick) -> Vec<Pick> {
    let at = |pick: Pick| rows.iter().position(|row| Pick::of(row) == pick);
    let (Some(a), Some(b)) = (at(from), at(to)) else {
        return vec![to];
    };
    rows[a.min(b)..=a.max(b)].iter().map(Pick::of).collect()
}

/// The picks a move or the Trash acts on, in pick order: a note or folder
/// inside a picked folder goes with it, so it is left out, as is what is
/// gone.
pub(super) fn roots<P: Persist>(library: &Library<P>, picks: &[Pick]) -> Vec<Pick> {
    let folders: Vec<FolderId> = picks
        .iter()
        .filter_map(|pick| match pick {
            Pick::Folder(id) => Some(*id),
            Pick::Note(_) => None,
        })
        .collect();
    let inside = |at: Option<FolderId>, not: Option<FolderId>| {
        at.is_some_and(|at| {
            folders
                .iter()
                .any(|f| Some(*f) != not && library.folder_within(at, *f))
        })
    };
    let mut seen = HashSet::new();
    picks
        .iter()
        .copied()
        .filter(|pick| seen.insert(*pick))
        .filter(|pick| match pick {
            Pick::Folder(id) => library.folder(*id).is_some() && !inside(Some(*id), Some(*id)),
            Pick::Note(id) => {
                library.space(*id).is_some_and(Space::is_active)
                    && !inside(library.space_folder(*id), None)
            }
        })
        .collect()
}

/// The picked folder that `target` is or sits in, which can't take the
/// move.
pub(super) fn holds_target<P: Persist>(
    library: &Library<P>,
    picks: &[Pick],
    target: Option<FolderId>,
) -> Option<FolderId> {
    let target = target?;
    picks.iter().find_map(|pick| match pick {
        Pick::Folder(id) if library.folder_within(target, *id) => Some(*id),
        _ => None,
    })
}

/// What a move of the picks did: how to put each back, and what it couldn't
/// move, a folder beside one of its name.
#[derive(Default)]
pub(super) struct Moved {
    pub(super) undo: Vec<TreeUndo>,
    pub(super) notes: Vec<SpaceId>,
    pub(super) folders: Vec<FolderId>,
    pub(super) refused: usize,
}

/// Moves the picks into `target`, each by itself as a single move does.
/// Nothing moves when `target` is a picked folder or inside one.
pub(super) fn move_all<P: Persist>(
    library: &mut Library<P>,
    picks: &[Pick],
    target: Option<FolderId>,
    now: Timestamp,
) -> Moved {
    let mut moved = Moved::default();
    if holds_target(library, picks, target).is_some() {
        moved.refused = picks.len();
        return moved;
    }
    for pick in roots(library, picks) {
        match pick {
            Pick::Note(space) => {
                let before = library.space_folder(space);
                if before == target {
                    continue;
                }
                if library.set_space_folder(space, target).is_ok() {
                    // What the move did to the AI tag, for an exact Undo.
                    let tagging = library.last_ai_tagging();
                    moved.undo.push(TreeUndo::Note {
                        space,
                        before,
                        tagging,
                    });
                    moved.notes.push(space);
                } else {
                    moved.refused += 1;
                }
            }
            Pick::Folder(folder) => {
                let before = library.folder(folder).and_then(|f| f.parent());
                if before == target {
                    continue;
                }
                if library.move_folder(folder, target, now).is_ok() {
                    let tagging = library.last_ai_tagging();
                    moved.undo.push(TreeUndo::Folder {
                        folder,
                        before,
                        tagging,
                    });
                    moved.folders.push(folder);
                } else {
                    moved.refused += 1;
                }
            }
        }
    }
    moved
}

/// What one Delete sent to the Trash, which one Undo brings back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Trashed {
    pub(super) notes: Vec<SpaceId>,
    pub(super) folders: Vec<TrashedFolder>,
}

impl Trashed {
    pub(super) fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.folders.is_empty()
    }
}

/// Sends the picks to the Trash: each note as `trash_space` does, and each
/// folder with all it holds.
pub(super) fn trash_all<P: Persist>(
    library: &mut Library<P>,
    picks: &[Pick],
    now: Timestamp,
) -> Trashed {
    let mut trashed = Trashed::default();
    for pick in roots(library, picks) {
        match pick {
            Pick::Note(id) => {
                if library
                    .space(id)
                    .is_some_and(|s| s.is_active() && !s.is_inbox())
                {
                    library.trash_space(id, now);
                    trashed.notes.push(id);
                }
            }
            Pick::Folder(id) => {
                if let Ok(folder) = library.trash_folder_tree(id, now) {
                    trashed.folders.push(folder);
                }
            }
        }
    }
    trashed
}

/// Puts back one step of an action, the last step of `Many` first, with
/// the AI tag as each step recorded it: Undo never runs the sharing rules
/// again, so a tag set or taken off by hand stays as it was. Every kind is
/// named, so a new one can't be skipped unseen. `MoveAll` isn't an undo:
/// the page does that move forward.
pub(super) fn undo_on<P: Persist>(library: &mut Library<P>, undo: &TreeUndo, now: Timestamp) {
    match undo {
        TreeUndo::Note {
            space,
            before,
            tagging,
        } => {
            let _ = library.undo_space_folder(*space, *before, tagging);
        }
        TreeUndo::Folder {
            folder,
            before,
            tagging,
        } => {
            let _ = library.undo_move_folder(*folder, *before, tagging, now);
        }
        TreeUndo::Share { folder, tagging } => {
            let _ = library.undo_folder_shared(*folder, false, tagging, now);
        }
        TreeUndo::Unshare { folder, tagging } => {
            let _ = library.undo_folder_shared(*folder, true, tagging, now);
        }
        TreeUndo::NoteTag { space, added } => {
            let name = library.ai_tag().clone();
            if *added {
                let tag = library
                    .tags()
                    .find(|t| t.key() == name.key())
                    .map(|t| t.id());
                if let Some(tag) = tag {
                    let _ = library.untag_space(*space, tag);
                }
            } else {
                let _ = library.tag_space(*space, &name, now);
            }
        }
        // The tag by its name, made again when it went, with its colour.
        TreeUndo::Untag { space, name, color } => {
            let fresh = library.tags().all(|t| t.key() != name.key());
            if let Ok(tag) = library.tag_space(*space, name, now)
                && fresh
                && color.is_some()
            {
                let _ = library.set_tag_color(tag, *color);
            }
        }
        // Back in place only: a tag that took the old name since keeps it,
        // where renaming onto it would merge the two.
        TreeUndo::TagRename { tag, before } => {
            if library
                .tags()
                .all(|other| other.id() == *tag || other.key() != before.key())
            {
                let _ = library.rename_tag(*tag, before);
            }
        }
        TreeUndo::Restore { space } => library.trash_space(*space, now),
        TreeUndo::Trash(trashed) => untrash_all(library, trashed, now),
        TreeUndo::Many(steps) => {
            for step in steps.iter().rev() {
                undo_on(library, step, now);
            }
        }
        TreeUndo::MoveAll { .. } => {}
    }
}

/// Shares every pick with AI apps, or stops: a folder by
/// `set_folder_shared`, as its menu does, and a note by the AI tag, put on
/// or taken off by hand. What each changed, the steps of one Undo, and how
/// many notes and folders changed.
pub(super) fn share_all<P: Persist>(
    library: &mut Library<P>,
    picks: &[Pick],
    share: bool,
    now: Timestamp,
) -> (Vec<TreeUndo>, usize, usize) {
    let mut steps = Vec::new();
    let (mut notes, mut folders) = (0, 0);
    for pick in picks {
        match *pick {
            Pick::Folder(id) => {
                let own = library.folder(id).is_some_and(|f| f.shared_with_ai());
                if own != share && library.set_folder_shared(id, share, now).is_ok() {
                    let tagging = library.last_ai_tagging();
                    steps.push(match share {
                        true => TreeUndo::Share {
                            folder: id,
                            tagging,
                        },
                        false => TreeUndo::Unshare {
                            folder: id,
                            tagging,
                        },
                    });
                    folders += 1;
                }
            }
            Pick::Note(id) => {
                let name = library.ai_tag().clone();
                let tag = library
                    .tags()
                    .find(|t| t.key() == name.key())
                    .map(|t| t.id());
                let carries = tag.is_some_and(|tag| {
                    library
                        .space(id)
                        .is_some_and(|note| note.tags().contains(&tag))
                });
                // Only a change is a step, so Undo never takes off a tag
                // the note had before.
                let done = match (share, carries, tag) {
                    (true, false, _) => library.tag_space(id, &name, now).is_ok(),
                    (false, true, Some(tag)) => library.untag_space(id, tag).is_ok(),
                    _ => false,
                };
                if done {
                    steps.push(TreeUndo::NoteTag {
                        space: id,
                        added: share,
                    });
                    notes += 1;
                }
            }
        }
    }
    (steps, notes, folders)
}

/// Brings back what `trash_all` sent to the Trash.
pub(super) fn untrash_all<P: Persist>(library: &mut Library<P>, trashed: &Trashed, now: Timestamp) {
    for folder in trashed.folders.iter().rev() {
        library.restore_folder_tree(folder, now);
    }
    for note in &trashed.notes {
        library.restore_space(*note, now);
    }
}

/// "3 notes and 1 folder".
pub(super) fn count_words(notes: usize, folders: usize) -> String {
    let say = |n: usize, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    match (notes, folders) {
        (_, 0) => say(notes, "note", "notes"),
        (0, _) => say(folders, "folder", "folders"),
        _ => format!(
            "{} and {}",
            say(notes, "note", "notes"),
            say(folders, "folder", "folders")
        ),
    }
}

/// The picks AI apps still see, by why: the shared folder they sit in, by
/// name, or `None` for one shared on its own still, with how many notes and
/// folders, in the order first met.
pub(super) fn still_shared<P: Persist>(
    library: &Library<P>,
    picks: &[Pick],
    scope: &flumen_model::AiScope,
) -> Vec<(Option<String>, usize, usize)> {
    let mut still: Vec<(Option<String>, usize, usize)> = Vec::new();
    for pick in picks {
        let (why, note) = match pick {
            Pick::Folder(id) => (ai_share::folder_mark(library, *id), false),
            Pick::Note(id) => (ai_share::note_mark(library, *id, scope), true),
        };
        let why = match why {
            None => continue,
            Some(Shared::Through(folder)) => Some(folder),
            Some(Shared::Own | Shared::Tag(_)) => None,
        };
        let at = match still.iter().position(|(w, _, _)| *w == why) {
            Some(at) => at,
            None => {
                still.push((why, 0, 0));
                still.len() - 1
            }
        };
        if note {
            still[at].1 += 1;
        } else {
            still[at].2 += 1;
        }
    }
    still
}

/// One quiet line for `still_shared`, such as "1 note is still shared
/// through “Work”."
pub(super) fn still_shared_line(still: &[(Option<String>, usize, usize)]) -> Option<String> {
    let parts: Vec<String> = still
        .iter()
        .map(|(why, notes, folders)| {
            let verb = if notes + folders == 1 { "is" } else { "are" };
            let words = count_words(*notes, *folders);
            match why {
                Some(folder) => {
                    format!("{words} {verb} still shared through \u{201c}{folder}\u{201d}")
                }
                None => format!("{words} {verb} still shared"),
            }
        })
        .collect();
    (!parts.is_empty()).then(|| format!("{}.", parts.join("; ")))
}

fn split(picks: &[Pick]) -> (Vec<SpaceId>, Vec<FolderId>) {
    let mut notes = Vec::new();
    let mut folders = Vec::new();
    for pick in picks {
        match pick {
            Pick::Note(id) => notes.push(*id),
            Pick::Folder(id) => folders.push(*id),
        }
    }
    (notes, folders)
}

/// The tag picker's rows for several notes: a tag shows checked when every
/// one of them carries it.
fn pick_tag_rows<P: Persist>(library: &Library<P>, notes: &[SpaceId], query: &str) -> Listed {
    let spaces: Vec<&Space> = notes.iter().filter_map(|id| library.space(*id)).collect();
    let all = |tag: TagId| !spaces.is_empty() && spaces.iter().all(|s| s.tags().contains(&tag));
    let in_use: HashSet<TagId> = library
        .active()
        .flat_map(|space| space.tags().iter().copied())
        .collect();
    let needle = query.trim().to_lowercase();
    let mut rows: Vec<PickRow> = library
        .tags()
        .filter(|tag| in_use.contains(&tag.id()))
        .filter(|tag| needle.is_empty() || tag.name().as_str().to_lowercase().contains(&needle))
        .map(|tag| PickRow {
            key: PickKey::Tag(tag.id()),
            title: tag.name().as_str().to_owned().into(),
            detail: None,
            checked: all(tag.id()),
        })
        .collect();
    if let Ok(typed) = TagName::parse(query)
        && !library.tags().any(|tag| tag.key() == typed.key())
    {
        rows.insert(
            0,
            PickRow {
                key: PickKey::NewTag,
                title: format!("Create tag \u{201c}{}\u{201d}", typed.as_str()).into(),
                detail: None,
                checked: false,
            },
        );
    }
    rows.into()
}

impl SpacesPage {
    /// A press of the left button on a tree row with `Ctrl` or `Shift`
    /// held: `Ctrl` picks the row or lets it go, `Shift` picks a range, at
    /// once, on the press, and true says it did. The caller stops the press
    /// there, so it never starts a drag, a click, or a double-click, and
    /// never opens a note: a hand that moves a little while it clicks still
    /// picks. The picks change in memory only; nothing is saved or loaded.
    pub(super) fn press_picks(
        &mut self,
        pick: Pick,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keys = event.modifiers;
        if event.button != gpui::MouseButton::Left
            || !(keys.control || keys.shift)
            || keys.alt
            || keys.platform
        {
            return false;
        }
        let pressed = std::time::Instant::now();
        if keys.shift {
            let open = self.open_pick(cx);
            let rows = self.tree_rows.clone();
            self.picks.range(&rows, pick, open);
        } else {
            self.picks.toggle(pick);
        }
        // A menu or field open over the bar closes, as a click elsewhere
        // closes it, and the bar takes the keys for `Delete` and `Esc`.
        self.popover = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
        self.pick_pressed = Some((pressed, pressed.elapsed()));
        true
    }

    /// A plain click on a tree row lets go of the picks, and the row does
    /// what it always does. The row is where a later `Shift`+click starts.
    pub(super) fn plain_click(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if !self.picks.is_empty() {
            self.picks.clear();
            cx.notify();
        }
        self.picks.anchor = Some(pick);
    }

    /// The open note's row, which a `Shift`+click with nothing picked
    /// starts from.
    fn open_pick(&self, cx: &App) -> Option<Pick> {
        let ui = self.library.read(cx).ui();
        ui.open_space()
            .filter(|_| ui.page() == flumen_model::Page::Spaces)
            .map(Pick::Note)
    }

    /// Whether a drag or the menu of `pick` acts on every pick.
    pub(super) fn acts_on_picks(&self, pick: Pick) -> bool {
        self.picks.len() > 1 && self.picks.contains(pick)
    }

    /// What a drag of `pick` shows under the pointer: its name, or how many
    /// picks it carries.
    pub(super) fn drag_name(&self, pick: Pick, name: gpui::SharedString) -> gpui::SharedString {
        if !self.acts_on_picks(pick) {
            return name;
        }
        let (notes, folders) = split(self.picks.items());
        count_words(notes.len(), folders.len()).into()
    }

    /// A note or folder dropped on `target`: every pick when it is one of
    /// them, else itself. A note dragged from a tab moves only itself.
    pub(super) fn drop_on(
        &mut self,
        pick: Pick,
        target: Option<FolderId>,
        from_row: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from_row && self.acts_on_picks(pick) {
            self.move_picks(target, window, cx);
            return;
        }
        match pick {
            Pick::Note(id) => self.move_note_to(id, target, window, cx),
            Pick::Folder(id) => self.move_folder_to(id, target, window, cx),
        }
    }

    /// Moves every pick into `target`, asking first when AI apps would see
    /// a note they don't now, as a single move does. A folder can't go into
    /// itself or a folder inside it.
    pub(super) fn move_picks(
        &mut self,
        target: Option<FolderId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = ai_share::bar_scope(cx);
        let library = self.library.read(cx);
        let picks = roots(library, self.picks.items());
        if let Some(folder) = holds_target(library, &picks, target) {
            let name = library
                .folder(folder)
                .map(|f| f.name().to_owned())
                .unwrap_or_default();
            self.notice = Some(Notice::Brief(format!(
                "\u{201c}{name}\u{201d} can't go into itself or a folder inside it."
            )));
            cx.notify();
            return;
        }
        let shares = picks.iter().any(|pick| match pick {
            Pick::Note(id) => ai_share::note_move_shares(library, *id, target, &scope),
            Pick::Folder(id) => {
                !ai_share::folder_move_shares(library, *id, target, &scope).is_empty()
            }
        });
        if let Some(into) = target
            && shares
        {
            let into = library
                .folder(into)
                .map(|f| f.name().to_owned())
                .unwrap_or_default();
            let (notes, folders) = split(&picks);
            let question = (
                format!(
                    "Share {} with AI apps?",
                    count_words(notes.len(), folders.len())
                ),
                format!("\u{201c}{into}\u{201d} is shared, so connected AI apps will see them."),
            );
            let act = ShareMove::Undo(TreeUndo::MoveAll { picks, target });
            self.ask_share(question, act, window, cx);
            return;
        }
        self.move_picks_now(picks, target, cx);
    }

    /// `move_picks` once it may.
    pub(super) fn move_picks_now(
        &mut self,
        picks: Vec<Pick>,
        target: Option<FolderId>,
        cx: &mut Context<Self>,
    ) {
        let mut moved = Moved::default();
        self.edit(cx, |library, now| {
            moved = move_all(library, &picks, target, now);
        });
        let stayed = match moved.refused {
            0 => String::new(),
            1 => " One stayed: a folder there has its name.".to_owned(),
            n => format!(" {n} stayed: folders there have their names."),
        };
        if moved.undo.is_empty() {
            if !stayed.is_empty() {
                self.notice = Some(Notice::Brief(stayed.trim_start().to_owned()));
                cx.notify();
            }
            return;
        }
        self.open_down_to(target, cx);
        self.flash(None, moved.folders.first().copied(), cx);
        self.flash = moved.notes.iter().copied().collect();
        let text = format!(
            "Moved {} to {}.{stayed}",
            count_words(moved.notes.len(), moved.folders.len()),
            self.place_name(target, cx)
        );
        self.offer_undo(text, TreeUndo::Many(moved.undo), cx);
    }

    /// Sends every pick to the Trash, with Undo on the notice line. With
    /// nothing picked it does nothing: a row is never trashed for holding
    /// the keys.
    pub(super) fn trash_picks(&mut self, cx: &mut Context<Self>) {
        if self.picks.is_empty() {
            return;
        }
        let picks = self.picks.items().to_vec();
        let mut trashed = Trashed::default();
        self.edit(cx, |library, now| trashed = trash_all(library, &picks, now));
        self.picks.clear();
        self.popover = None;
        if trashed.is_empty() {
            cx.notify();
            return;
        }
        let text = format!(
            "Moved {} to the Trash.",
            count_words(trashed.notes.len(), trashed.folders.len())
        );
        self.offer_undo(text, TreeUndo::Trash(trashed), cx);
    }

    /// The right-click on `pick`: the menu for every pick when it is one of
    /// several, and true; else the picks go and the row's own menu opens.
    pub(super) fn right_click_picks(
        &mut self,
        pick: Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.acts_on_picks(pick) {
            self.popover = Some(Popover::PickMenu(pick));
            self.notice = None;
            self.controls.focus(Control::PickItem(0), window, cx);
            cx.notify();
            return true;
        }
        self.picks.clear();
        false
    }

    /// The menu or picker over row `pick`, while one is open there, `left`
    /// from the row's start.
    pub(super) fn pick_popup(
        &mut self,
        pick: Pick,
        left: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let body = match &self.popover {
            Some(Popover::PickMenu(at)) if *at == pick => self.pick_menu(theme, cx),
            Some(Popover::PickPicker { picker, at, .. }) if *at == pick => {
                picker.clone().into_any_element()
            }
            _ => return None,
        };
        Some(
            div()
                .absolute()
                .top_full()
                .left(px(left))
                .child(popup_frame(
                    body,
                    Anchor::TopLeft,
                    theme,
                    cx,
                    |page, window, cx| page.close_popover(false, window, cx),
                ))
                .into_any_element(),
        )
    }

    /// The menu for every pick: Move to, Tags, Share with AI or Stop
    /// sharing, and Move to Trash.
    fn pick_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let at = match self.popover {
            Some(Popover::PickMenu(at)) => at,
            _ => return div().into_any_element(),
        };
        let (notes, folders) = split(self.picks.items());
        let words = count_words(notes.len(), folders.len());
        let shared = self.picks_shared(cx);
        let item = |page: &mut Self,
                    k: usize,
                    key: &'static str,
                    label: &'static str,
                    cx: &mut Context<Self>| {
            let handle = page.controls.handle(Control::PickItem(k), cx);
            menu_item(key, label, &handle, theme).child(probe(key, 0))
        };
        let mut items = vec![
            item(self, 0, "pick-move", "Move to\u{2026}", cx)
                .on_click(
                    cx.listener(move |page, _, window, cx| page.open_pick_move(at, window, cx)),
                )
                .into_any_element(),
        ];
        if !notes.is_empty() {
            items.push(
                item(self, 1, "pick-tags", "Tags\u{2026}", cx)
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.open_pick_tags(at, window, cx)),
                    )
                    .into_any_element(),
            );
        }
        let (key, label) = if shared {
            ("pick-unshare", "Stop sharing with AI")
        } else {
            ("pick-share", "Share with AI")
        };
        items.push(
            item(self, 2, key, label, cx)
                .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                    let by_key = matches!(event, ClickEvent::Keyboard(_));
                    page.close_popover(by_key, window, cx);
                    page.share_picks(!shared, cx);
                }))
                .into_any_element(),
        );
        items.push(super::row_menu::menu_rule(theme));
        items.push(
            item(self, 3, "pick-trash", "Move to Trash", cx)
                .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                    let by_key = matches!(event, ClickEvent::Keyboard(_));
                    page.close_popover(by_key, window, cx);
                    page.trash_picks(cx);
                }))
                .into_any_element(),
        );
        div()
            .id("pick-menu")
            .role(Role::Menu)
            .aria_label(format!("{words} picked"))
            .flex()
            .flex_col()
            .w(px(210.))
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .text_size(px(11.))
                    .text_color(theme.faint)
                    .truncate()
                    .child(format!("{words} picked")),
            )
            .children(items)
            .into_any_element()
    }

    /// The AI tag's id, if the library has that tag.
    fn ai_tag_id(&self, cx: &App) -> Option<TagId> {
        let library = self.library.read(cx);
        let name = library.ai_tag();
        library
            .tags()
            .find(|tag| tag.key() == name.key())
            .map(|tag| tag.id())
    }

    /// Whether every pick is shared already: each folder shared itself and
    /// each note carrying the AI tag.
    fn picks_shared(&self, cx: &App) -> bool {
        let tag = self.ai_tag_id(cx);
        let library = self.library.read(cx);
        self.picks.items().iter().all(|pick| match pick {
            Pick::Folder(id) => matches!(ai_share::folder_mark(library, *id), Some(Shared::Own)),
            Pick::Note(id) => tag.is_some_and(|tag| {
                library
                    .space(*id)
                    .is_some_and(|space| space.tags().contains(&tag))
            }),
        })
    }

    /// Shares every pick with AI apps, or stops, with one Undo for all it
    /// changed.
    fn share_picks(&mut self, share: bool, cx: &mut Context<Self>) {
        let picks = self.picks.items().to_vec();
        let mut done = (Vec::new(), 0, 0);
        self.edit(cx, |library, now| {
            done = share_all(library, &picks, share, now)
        });
        let (steps, notes, folders) = done;
        let did = if share { "Shared" } else { "Stopped sharing" };
        let mut text = match notes + folders {
            0 => String::new(),
            _ => format!("{did} {} with AI apps.", count_words(notes, folders)),
        };
        // What stopping couldn't stop, and why, so the line never says a
        // shared note went private.
        if !share {
            let scope = ai_share::bar_scope(cx);
            let library = self.library.read(cx);
            let still = still_shared(library, self.picks.items(), &scope);
            if let Some(line) = still_shared_line(&still) {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&line);
            }
        }
        if !steps.is_empty() {
            self.offer_undo(text, TreeUndo::Many(steps), cx);
            return;
        }
        if text.is_empty() {
            return;
        }
        self.notice = Some(Notice::Brief(text));
        cx.notify();
    }

    /// The tag picker for every picked note.
    fn open_pick_tags(&mut self, at: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let (notes, _) = split(self.picks.items());
        let notes: Rc<[SpaceId]> = notes.into();
        let library = self.library.clone();
        let listed = notes.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                "Find or create a tag",
                "No tag matches.",
                ("tag-picker-field", "tag-picker-item"),
                move |query, cx| pick_tag_rows(library.read(cx), &listed, query),
                window,
                cx,
            )
        });
        cx.subscribe(&picker, move |page, picker, picked: &Picked, cx| {
            let name = match picked.key {
                PickKey::Tag(tag) if picked.checked => {
                    page.edit(cx, |library, _| {
                        for note in notes.iter() {
                            let _ = library.untag_space(*note, tag);
                        }
                    });
                    None
                }
                PickKey::Tag(tag) => page.library.read(cx).tag(tag).map(|tag| tag.name().clone()),
                PickKey::NewTag => TagName::parse(picker.read(cx).query(cx)).ok(),
                _ => None,
            };
            if let Some(name) = name {
                page.edit(cx, |library, now| {
                    for note in notes.iter() {
                        let _ = library.tag_space(*note, &name, now);
                    }
                });
            }
            picker.update(cx, |picker, cx| picker.clear(cx));
        })
        .detach();
        cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        self.popover = Some(Popover::PickPicker {
            picker,
            at,
            tags: true,
        });
        cx.notify();
    }

    /// The folder picker that moves every pick: the top level, then each
    /// folder by its path, leaving out the picked folders and those inside
    /// them.
    fn open_pick_move(&mut self, at: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let picks = roots(library, self.picks.items());
        let mut folders: Vec<(Option<FolderId>, String)> = library
            .folders()
            .filter(|f| holds_target(library, &picks, Some(f.id())).is_none())
            .map(|f| {
                (
                    Some(f.id()),
                    library.folder_path(f.id()).replace('/', " / "),
                )
            })
            .collect();
        folders.sort_by_key(|(_, path)| path.to_lowercase());
        let targets: Rc<[(Option<FolderId>, String)]> =
            std::iter::once((None, "Top level".to_owned()))
                .chain(folders)
                .collect();
        let listed = targets.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                "Move to a folder",
                "No folder matches.",
                ("pick-move-field", "pick-move-item"),
                move |query, _| {
                    let needle = query.trim().to_lowercase();
                    listed
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, path))| {
                            needle.is_empty() || path.to_lowercase().contains(&needle)
                        })
                        .map(|(k, (_, path))| PickRow {
                            key: PickKey::Command(k),
                            title: path.clone().into(),
                            detail: None,
                            checked: false,
                        })
                        .collect::<Vec<_>>()
                },
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &picker,
            window,
            move |page, _, picked: &Picked, window, cx| {
                let PickKey::Command(k) = picked.key else {
                    return;
                };
                let Some((target, _)) = targets.get(k) else {
                    return;
                };
                let target = *target;
                page.close_popover(true, window, cx);
                page.move_picks(target, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        self.popover = Some(Popover::PickPicker {
            picker,
            at,
            tags: false,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use flumen_model::{Change, Layout, Page, Snapshot, UiState};

    use super::*;

    type Lib = Library<Vec<Vec<Change>>>;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn open() -> Lib {
        Library::open(
            Snapshot {
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            t(0),
        )
    }

    fn note(lib: &mut Lib, folder: Option<FolderId>) -> SpaceId {
        let id = lib.new_note(Layout::Pages, t(5)).unwrap();
        lib.set_space_folder(id, folder).unwrap();
        id
    }

    fn folder(lib: &mut Lib, name: &str, parent: Option<FolderId>) -> FolderId {
        lib.create_folder(name, parent, t(1)).unwrap()
    }

    #[test]
    fn a_batch_move_puts_every_pick_in_the_folder_and_undo_knows_where_each_was() {
        let mut lib = open();
        let a_home = folder(&mut lib, "A", None);
        let into = folder(&mut lib, "Into", None);
        let loose = folder(&mut lib, "Loose", None);
        let one = note(&mut lib, None);
        let two = note(&mut lib, Some(a_home));
        let picks = [Pick::Note(one), Pick::Note(two), Pick::Folder(loose)];
        let moved = move_all(&mut lib, &picks, Some(into), t(9));
        assert_eq!(moved.refused, 0);
        assert_eq!(lib.space_folder(one), Some(into));
        assert_eq!(lib.space_folder(two), Some(into));
        assert_eq!(lib.folder(loose).and_then(|f| f.parent()), Some(into));
        assert_eq!(moved.undo.len(), 3);
        assert!(matches!(
            moved.undo[1],
            TreeUndo::Note { space, before, .. } if space == two && before == Some(a_home)
        ));
    }

    #[test]
    fn a_folder_never_moves_into_itself_or_a_folder_inside_it() {
        let mut lib = open();
        let top = folder(&mut lib, "Top", None);
        let inner = folder(&mut lib, "Inner", Some(top));
        let other = note(&mut lib, None);
        let picks = [Pick::Folder(top), Pick::Note(other)];
        assert_eq!(holds_target(&lib, &picks, Some(inner)), Some(top));
        assert_eq!(holds_target(&lib, &picks, Some(top)), Some(top));
        assert_eq!(holds_target(&lib, &picks, None), None);
        let moved = move_all(&mut lib, &picks, Some(inner), t(9));
        assert!(moved.undo.is_empty());
        assert_eq!(lib.folder(top).and_then(|f| f.parent()), None);
        assert_eq!(lib.space_folder(other), None);
    }

    #[test]
    fn a_folder_picked_with_what_it_holds_moves_alone_and_takes_it_along() {
        let mut lib = open();
        let top = folder(&mut lib, "Top", None);
        let inner = folder(&mut lib, "Inner", Some(top));
        let into = folder(&mut lib, "Into", None);
        let child = note(&mut lib, Some(top));
        let deep = note(&mut lib, Some(inner));
        let picks = [
            Pick::Note(child),
            Pick::Folder(inner),
            Pick::Folder(top),
            Pick::Note(deep),
            Pick::Folder(top),
        ];
        assert_eq!(roots(&lib, &picks), vec![Pick::Folder(top)]);
        let moved = move_all(&mut lib, &picks, Some(into), t(9));
        assert_eq!(moved.undo.len(), 1);
        assert_eq!(lib.folder(top).and_then(|f| f.parent()), Some(into));
        assert_eq!(lib.space_folder(child), Some(top));
        assert_eq!(lib.folder(inner).and_then(|f| f.parent()), Some(top));
        assert_eq!(lib.space_folder(deep), Some(inner));
    }

    fn tagged(lib: &Lib, id: SpaceId) -> bool {
        lib.ai_tag_id("ai")
            .is_some_and(|tag| lib.space(id).unwrap().tags().contains(&tag))
    }

    fn tag_by_hand(lib: &mut Lib, id: SpaceId) {
        lib.tag_space(id, &TagName::parse("ai").unwrap(), t(6))
            .unwrap();
    }

    #[test]
    fn a_batch_move_undo_puts_back_only_the_tags_the_move_changed() {
        let mut lib = open();
        let work = folder(&mut lib, "Work", None);
        lib.set_folder_shared(work, true, t(2)).unwrap();
        let private = folder(&mut lib, "Private", None);
        let by_hand = note(&mut lib, Some(private));
        tag_by_hand(&mut lib, by_hand);
        let plain = note(&mut lib, Some(private));
        let picks = [Pick::Note(by_hand), Pick::Note(plain)];
        let moved = move_all(&mut lib, &picks, Some(work), t(9));
        assert!(tagged(&lib, plain), "moving in tagged it");
        undo_on(&mut lib, &TreeUndo::Many(moved.undo), t(10));
        assert_eq!(lib.space_folder(by_hand), Some(private));
        assert_eq!(lib.space_folder(plain), Some(private));
        assert!(
            !tagged(&lib, plain),
            "Undo took off the tag the move put on"
        );
        // A move back out would strip it; Undo leaves the hand's tag.
        assert!(tagged(&lib, by_hand));
    }

    #[test]
    fn undo_puts_back_a_tag_the_head_row_took_off_with_its_colour() {
        let mut lib = open();
        let space = note(&mut lib, None);
        let name = flumen_model::TagName::parse("Trip").unwrap();
        let tag = lib.tag_space(space, &name, t(2)).unwrap();
        lib.set_tag_color(tag, Some(flumen_model::TagColor::Green))
            .unwrap();
        // Its last use: the tag goes, and its colour with it.
        lib.untag_space(space, tag).unwrap();
        assert!(lib.tags().all(|t| t.key() != name.key()));
        let undo = TreeUndo::Untag {
            space,
            name: name.clone(),
            color: Some(flumen_model::TagColor::Green),
        };
        undo_on(&mut lib, &undo, t(3));
        let back = lib.tags().find(|t| t.key() == name.key()).unwrap();
        assert_eq!(back.picked_color(), Some(flumen_model::TagColor::Green));
        assert!(lib.space(space).unwrap().tags().contains(&back.id()));

        // A tag another note still carries keeps its own colour.
        let other = note(&mut lib, None);
        let shared = lib.tag_space(other, &name, t(4)).unwrap();
        lib.untag_space(space, shared).unwrap();
        lib.set_tag_color(shared, Some(flumen_model::TagColor::Blue))
            .unwrap();
        undo_on(&mut lib, &undo, t(5));
        assert!(lib.space(space).unwrap().tags().contains(&shared));
        assert_eq!(
            lib.tag(shared).unwrap().picked_color(),
            Some(flumen_model::TagColor::Blue)
        );
    }

    #[test]
    fn a_batch_share_is_one_undo_for_every_folder_and_note() {
        let mut lib = open();
        let projects = folder(&mut lib, "Projects", None);
        let inside = note(&mut lib, Some(projects));
        let plain = note(&mut lib, None);
        let by_hand = note(&mut lib, None);
        tag_by_hand(&mut lib, by_hand);
        let picks = [
            Pick::Folder(projects),
            Pick::Note(plain),
            Pick::Note(by_hand),
        ];
        let (steps, notes, folders) = share_all(&mut lib, &picks, true, t(9));
        assert_eq!((notes, folders), (1, 1));
        assert_eq!(steps.len(), 2, "a note shared already is no step");
        assert!(tagged(&lib, inside) && tagged(&lib, plain));
        undo_on(&mut lib, &TreeUndo::Many(steps), t(10));
        assert!(!lib.folder(projects).unwrap().shared_with_ai());
        assert!(!tagged(&lib, inside) && !tagged(&lib, plain));
        assert!(tagged(&lib, by_hand));

        // Stop sharing undoes the same way: the folder shares again.
        lib.set_folder_shared(projects, true, t(11)).unwrap();
        let (steps, _, _) = share_all(&mut lib, &[Pick::Folder(projects)], false, t(12));
        assert!(!tagged(&lib, inside));
        undo_on(&mut lib, &TreeUndo::Many(steps), t(13));
        assert!(lib.folder(projects).unwrap().shared_with_ai());
        assert!(tagged(&lib, inside));
    }

    #[test]
    fn stopping_sharing_says_what_a_shared_folder_still_shares() {
        let mut lib = open();
        let work = folder(&mut lib, "Work", None);
        lib.set_folder_shared(work, true, t(2)).unwrap();
        let inner = folder(&mut lib, "Inner", Some(work));
        let held = note(&mut lib, Some(work));
        let loose = note(&mut lib, None);
        let picks = [Pick::Folder(inner), Pick::Note(held), Pick::Note(loose)];
        let still = still_shared(&lib, &picks, &flumen_model::AiScope::new("ai"));
        assert_eq!(still, vec![(Some("Work".to_owned()), 1, 1)]);
        assert_eq!(
            still_shared_line(&still).as_deref(),
            Some("1 note and 1 folder are still shared through \u{201c}Work\u{201d}.")
        );
        assert_eq!(still_shared_line(&[]), None);
    }

    #[test]
    fn a_batch_trash_is_one_step_that_one_undo_takes_back() {
        let mut lib = open();
        let top = folder(&mut lib, "Top", None);
        let inner = folder(&mut lib, "Inner", Some(top));
        let held = note(&mut lib, Some(inner));
        let one = note(&mut lib, None);
        let two = note(&mut lib, None);
        let kept = note(&mut lib, None);
        let picks = [Pick::Note(one), Pick::Folder(top), Pick::Note(two)];
        let trashed = trash_all(&mut lib, &picks, t(9));
        assert_eq!(trashed.notes, vec![one, two]);
        assert_eq!(trashed.folders.len(), 1);
        for id in [one, two, held] {
            assert!(!lib.space(id).unwrap().is_active());
        }
        assert!(lib.folder(top).is_none() && lib.folder(inner).is_none());
        assert!(lib.space(kept).unwrap().is_active());

        untrash_all(&mut lib, &trashed, t(10));
        for id in [one, two, held] {
            assert!(lib.space(id).unwrap().is_active());
        }
        assert_eq!(lib.space_folder(held), Some(inner));
        assert_eq!(lib.folder(inner).and_then(|f| f.parent()), Some(top));
        assert_eq!(lib.space_folder(one), None);
    }

    /// The tree's rows as the bar builds them, folders first.
    fn tree_rows(lib: &Lib) -> Vec<Row> {
        let folders: Vec<(FolderId, Option<FolderId>)> =
            lib.folders().map(|f| (f.id(), f.parent())).collect();
        let notes: Vec<(SpaceId, Option<FolderId>)> = lib
            .active()
            .filter(|note| !note.is_inbox())
            .map(|note| (note.id(), lib.space_folder(note.id())))
            .collect();
        let open = folders.iter().map(|(id, _)| *id).collect();
        crate::spaces::tree::rows(&folders, &notes, &open, false)
    }

    #[test]
    fn ctrl_unpicks_exactly_the_row_clicked_whatever_its_kind() {
        // The user's steps: a PDF, a note space, and a note page, then
        // the note space again; then a folder, Shift, and Ctrl again.
        let mut lib = open();
        let docs = folder(&mut lib, "Docs", None);
        let pdf = lib
            .add_pdf(
                flumen_model::PdfSeen {
                    path: r"C:\scratch\paper.pdf".into(),
                    hash: flumen_model::ImageHash::from_bytes([7; 32]),
                    size: 1000,
                    modified: None,
                    pages: 10,
                },
                false,
                t(3),
            )
            .id();
        lib.set_space_folder(pdf, Some(docs)).unwrap();
        let space = lib.new_note(Layout::Canvas, t(4)).unwrap();
        let page = lib.new_note(Layout::Pages, t(5)).unwrap();
        let rows = tree_rows(&lib);
        let mut picks = Picks::default();
        for pick in [Pick::Note(pdf), Pick::Note(space), Pick::Note(page)] {
            picks.toggle(pick);
        }
        picks.toggle(Pick::Note(space));
        assert_eq!(picks.items(), &[Pick::Note(pdf), Pick::Note(page)]);
        picks.toggle(Pick::Folder(docs));
        picks.toggle(Pick::Note(pdf));
        assert_eq!(picks.items(), &[Pick::Note(page), Pick::Folder(docs)]);
        // Each toggle twice leaves the picks as they were, in any order.
        for pick in [Pick::Note(space), Pick::Folder(docs), Pick::Note(space)] {
            picks.toggle(pick);
        }
        picks.toggle(Pick::Folder(docs));
        assert_eq!(picks.items(), &[Pick::Note(page), Pick::Folder(docs)]);
        // Shift picks every row between the anchor and the row, both
        // kinds, in the order they show, from the last Ctrl row.
        picks.toggle(Pick::Note(pdf));
        picks.range(&rows, Pick::Note(page), None);
        let at = |pick: Pick| rows.iter().position(|row| Pick::of(row) == pick).unwrap();
        let (a, b) = (at(Pick::Note(pdf)), at(Pick::Note(page)));
        let expected: Vec<Pick> = rows[a.min(b)..=a.max(b)].iter().map(Pick::of).collect();
        assert_eq!(picks.items(), expected.as_slice());
        assert!(expected.len() >= 2);
        // Then Ctrl lets go of exactly one in the range and keeps the rest.
        let gone = expected[expected.len() / 2];
        picks.toggle(gone);
        assert!(!picks.contains(gone));
        assert_eq!(picks.len(), expected.len() - 1);
        assert!(expected.iter().all(|p| *p == gone || picks.contains(*p)));
        assert!(!picks.keep_shown(&rows), "nothing shown is let go");
    }

    #[test]
    fn ctrl_and_shift_pick_rows_in_the_order_they_show() {
        let f = |n: u8| FolderId::from_bytes(&[n; 16]).unwrap();
        let s = |n: u8| SpaceId::from_bytes(&[n; 16]).unwrap();
        let rows = [
            Row::Folder {
                id: f(1),
                depth: 0,
                open: true,
                count: 1,
            },
            Row::Note { id: s(1), depth: 1 },
            Row::Note { id: s(2), depth: 0 },
            Row::Note { id: s(3), depth: 0 },
        ];
        let mut picks = Picks::default();
        picks.toggle(Pick::Note(s(3)));
        picks.toggle(Pick::Folder(f(1)));
        assert_eq!(picks.len(), 2);
        picks.toggle(Pick::Note(s(3)));
        assert_eq!(picks.items(), &[Pick::Folder(f(1))]);
        // A range starts from the last row Ctrl picked or let go.
        picks.range(&rows, Pick::Note(s(2)), None);
        assert_eq!(picks.items(), &[Pick::Note(s(2)), Pick::Note(s(3))]);
        // With nothing picked it starts from the open note's row.
        picks.clear();
        picks.range(&rows, Pick::Note(s(2)), Some(Pick::Folder(f(1))));
        assert_eq!(
            picks.items(),
            &[Pick::Folder(f(1)), Pick::Note(s(1)), Pick::Note(s(2))]
        );
        assert!(picks.keep_shown(&rows[..2]));
        assert_eq!(picks.len(), 2);
        assert_eq!(count_words(2, 1), "2 notes and 1 folder");
        // The bar's context keeps the name every `SpaceControls` binding uses.
        assert!(
            BAR_KEYS
                .split(' ')
                .any(|key| key == super::super::tags::CONTROLS)
        );
        assert_eq!(count_words(0, 3), "3 folders");
    }
}
