//! The notes bar's tree: the folders people make with the notes in them.
//! A note or a folder drags onto a folder to move into it, or onto the
//! line over the tree to move to the top level. A folder's menu makes notes and folders in it,
//! renames it, shares it with AI apps, and deletes it, which moves what it holds up a level.
//! A move that would let AI apps see a private note asks first.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use flumen_model::{AiTagging, FolderId, Layout, NoteFilter, Page, SpaceId};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, EntityInputHandler, Focusable,
    MouseButton, Role, ScrollStrategy, SharedString, Toggled, Window, div, prelude::*, px,
    uniform_list,
};

use super::ai_share::{self, ShareMove};
use super::bar_pick::{self, PICK_KEYS, Pick, TogglePick, TrashPicked, Trashed};
use super::tags::{self, Control, Popover};
use super::text_hits::HitRow;
use super::tree::{self, Row};
use super::{Notice, RowTip, SpacesPage, layout_glyph, layout_label};
use crate::picker::popup_frame;
use crate::platform::{CAPTION_FONT, GLYPH_DOWN, GLYPH_RIGHT, GLYPH_STAR_FILLED};
use crate::replay::probe;
use crate::tabs::{NoteDrag, Tab};
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// A row of the tree: a folder or a note.
const TREE_ROW: f32 = 30.;
/// How far each level steps in.
const INDENT: f32 = 14.;

/// A row of the bar's list: the tree's, then the search's text hits.
#[derive(Clone, Copy)]
enum Line {
    Tree(Row),
    Hit(HitRow),
}
/// How long a note or folder that just moved stays lit.
const FLASH_FOR: Duration = Duration::from_millis(2400);
/// How long the line that offers Undo stays.
const UNDO_FOR: Duration = Duration::from_secs(10);
/// The most tags a tree row shows beside its name: fewer deeper in, where
/// the name has less room.
fn tree_chips(depth: usize) -> usize {
    if depth >= 2 { 1 } else { 2 }
}
const GLYPH_FOLDER: &str = "\u{E8B7}";
const GLYPH_FOLDER_OPEN: &str = "\u{E838}";
const GLYPH_NEW_FOLDER: &str = "\u{E8F4}";
const GLYPH_COLLAPSE: &str = "\u{F165}";

/// The name an icon button shows under the pointer.
pub(super) struct IconTip(pub(super) &'static str);

impl Render for IconTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        div()
            .px(px(7.))
            .py(px(3.))
            .rounded(px(5.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .text_color(theme.text)
            .text_size(px(11.5))
            .child(self.0)
    }
}

/// A small square button with a glyph, named in its tooltip.
fn icon_button(
    id: &'static str,
    glyph: &'static str,
    name: &'static str,
    handle: &gpui::FocusHandle,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (hover, accent) = (theme.hover, theme.accent);
    div()
        .id(id)
        .track_focus(handle)
        .role(Role::Button)
        .aria_label(name)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded(px(5.))
        .border_1()
        .border_color(gpui::transparent_black())
        .font_family(CAPTION_FONT)
        .text_size(px(12.))
        .text_color(theme.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(hover).text_color(theme.text))
        .focus_visible(move |s| s.border_color(accent))
        .tooltip(move |_, cx| cx.new(|_| IconTip(name)).into())
        .child(glyph)
        .child(probe(id, 0))
}

/// A folder on its way to another.
#[derive(Clone)]
pub(super) struct FolderDrag {
    id: FolderId,
    name: SharedString,
}

/// What the pointer carries while a folder drags: its name.
struct FolderGhost(SharedString);

impl Render for FolderGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.accent)
            .bg(theme.surface)
            .text_size(px(12.5))
            .text_color(theme.text)
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child(GLYPH_FOLDER),
            )
            .child(self.0.clone())
    }
}

/// What Undo on the bar's notice line puts back. A move or a share keeps
/// what it did to the AI tag, so Undo puts back exactly that and leaves a
/// tag set or taken off by hand as it was.
pub(super) enum TreeUndo {
    /// A note's folder before it moved.
    Note {
        space: SpaceId,
        before: Option<FolderId>,
        tagging: AiTagging,
    },
    /// A folder's parent before it moved.
    Folder {
        folder: FolderId,
        before: Option<FolderId>,
        tagging: AiTagging,
    },
    /// A note just brought back from the Trash.
    Restore { space: SpaceId },
    /// A folder just shared with AI apps from its menu.
    Share {
        folder: FolderId,
        tagging: AiTagging,
    },
    /// A folder the picks' **Stop sharing with AI** stopped sharing.
    Unshare {
        folder: FolderId,
        tagging: AiTagging,
    },
    /// The AI tag the picks' **Share with AI** put on a note, or their
    /// **Stop sharing** took off: `added` says which.
    NoteTag { space: SpaceId, added: bool },
    /// A tag a note's head row took off the note, by name, with the colour
    /// picked for it, so Undo brings the tag back even when it was the
    /// last use and went.
    Untag {
        space: SpaceId,
        name: flumen_model::TagName,
        color: Option<flumen_model::TagColor>,
    },
    /// A tag's name before it was renamed in place. Note history keeps the
    /// names of a note's tags, not a tag's own renames, so this is how one
    /// is taken back.
    TagRename {
        tag: flumen_model::TagId,
        before: flumen_model::TagName,
    },
    /// Every step of one action on the picks, each put back, the last
    /// first.
    Many(Vec<TreeUndo>),
    /// What one Delete of the picked rows sent to the Trash.
    Trash(Trashed),
    /// Not an undo: a move of the picks that waits on "Share ... with AI
    /// apps?", which does it once answered.
    MoveAll { picks: Vec<Pick>, target: Target },
    /// What one AI app's call saved to the notes Connect copies, by its
    /// ids in Recent AI changes, which the Local AI bridge undoes.
    AiChanges(Vec<u64>),
}

/// Where a drop lands: in a folder, or at the top level.
type Target = Option<FolderId>;

fn notes_word(count: usize) -> String {
    match count {
        1 => "1 note".to_owned(),
        n => format!("{n} notes"),
    }
}

impl SpacesPage {
    /// Whether the bar shows its tree now: everywhere but the Trash, which
    /// lists its notes flat.
    pub(super) fn shows_tree(&self) -> bool {
        !self.filter.trash
    }

    fn set_folder_open(&mut self, id: FolderId, open: bool, cx: &mut Context<Self>) {
        self.workspace.update(cx, |workspace, cx| {
            workspace.edit_tree(cx, |prefs| {
                if open {
                    prefs.open.insert(id);
                } else {
                    prefs.open.remove(&id);
                }
            });
        });
        cx.notify();
    }

    /// Opens `folder` and every folder it sits in.
    pub(super) fn open_down_to(&self, folder: Option<FolderId>, cx: &mut Context<Self>) {
        let mut ids = Vec::new();
        let library = self.library.read(cx);
        let mut at = folder;
        while let Some(id) = at {
            if ids.contains(&id) {
                break;
            }
            ids.push(id);
            at = library.folder(id).and_then(|f| f.parent());
        }
        if ids.is_empty() {
            return;
        }
        let workspace = self.workspace.clone();
        cx.defer(move |cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.edit_tree(cx, |prefs| prefs.open.extend(ids));
            });
        });
    }

    /// Keeps the tree in step with the open note without opening a folder:
    /// when another note opens, or **Show in notes bar** waits on one, its
    /// row scrolls into view if it shows. A note a closed folder hides
    /// marks the nearest folder that shows instead.
    fn reveal_open(&mut self, ids: &[SpaceId], rows: &[Row], cx: &mut Context<Self>) {
        let ui = self.library.read(cx).ui();
        let open = ui.open_space().filter(|_| ui.page() == Page::Spaces);
        let row_of = |id: SpaceId| {
            rows.iter()
                .position(|row| matches!(row, Row::Note { id: at, .. } if *at == id))
        };
        if open != self.revealed {
            self.revealed = open;
            if let Some(ix) = open.and_then(row_of) {
                self.tree_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
        }
        if let Some(id) = self.show_pending {
            let library = self.library.read(cx);
            let tree_open = &self.workspace.read(cx).tree().open;
            // Whether a folder down to it is still closed: its folders open
            // a frame after the menu asks.
            let mut closed = false;
            let mut at = library.space_folder(id);
            for _ in 0..256 {
                let Some(folder) = at else {
                    break;
                };
                closed |= !tree_open.contains(&folder);
                at = library.folder(folder).and_then(|f| f.parent());
            }
            if let Some(ix) = row_of(id) {
                self.tree_scroll.scroll_to_item(ix, ScrollStrategy::Center);
                self.show_pending = None;
            } else if !closed || !ids.contains(&id) {
                self.show_pending = None;
            }
        }
        self.hidden_open = open
            .filter(|id| ids.contains(id) && row_of(*id).is_none())
            .and_then(|id| {
                let library = self.library.read(cx);
                let mut at = library.space_folder(id);
                let mut steps = 0;
                while let Some(folder) = at {
                    if rows
                        .iter()
                        .any(|row| matches!(row, Row::Folder { id, .. } if *id == folder))
                    {
                        return Some(folder);
                    }
                    steps += 1;
                    if steps > 256 {
                        break;
                    }
                    at = library.folder(folder).and_then(|f| f.parent());
                }
                None
            });
    }

    /// **Show in notes bar**: opens the bar and the folders down to note
    /// `id`, picks it, and scrolls to it. A filter that hides it goes.
    pub(super) fn show_in_bar(&mut self, id: SpaceId, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| workspace.set_bar_open(true, cx));
        let listed = self.listed(self.library.read(cx)).contains(&id);
        if self.filter.trash || !listed {
            self.clear_filters();
            self.filter.trash = false;
            self.filter.query.clear();
            self.search.update(cx, |field, cx| field.set_text("", cx));
        }
        let folder = self.library.read(cx).space_folder(id);
        self.open_down_to(folder, cx);
        self.picks.only(Pick::Note(id));
        self.popover = None;
        self.show_pending = Some(id);
        cx.notify();
    }

    /// Lights up a moved note or folder a moment.
    pub(super) fn flash(
        &mut self,
        note: Option<SpaceId>,
        folder: Option<FolderId>,
        cx: &mut Context<Self>,
    ) {
        self.flash = note.into_iter().collect();
        self.flash_folder = folder;
        self.flash_token += 1;
        let token = self.flash_token;
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(FLASH_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if page.flash_token == token {
                    page.flash.clear();
                    page.flash_folder = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn place_name(&self, folder: Option<FolderId>, cx: &App) -> String {
        match folder {
            Some(id) => self.library.read(cx).folder_path(id).replace('/', " / "),
            None => "the top level".to_owned(),
        }
    }

    /// Puts note `id` in `target`, and offers Undo. Into a shared folder,
    /// a note AI apps don't see asks first.
    pub(super) fn move_note_to(
        &mut self,
        id: SpaceId,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = ai_share::bar_scope(cx);
        let library = self.library.read(cx);
        if let Some(folder) = target
            && ai_share::note_move_shares(library, id, target, &scope)
        {
            let title = library
                .space(id)
                .map(super::display_title)
                .unwrap_or_default();
            let folder = library
                .folder(folder)
                .map(|f| f.name().to_owned())
                .unwrap_or_default();
            let question = ai_share::question(&title, &folder, true);
            let act = ShareMove::Note { space: id, target };
            self.ask_share(question, act, window, cx);
            return;
        }
        self.move_note_now(id, target, cx);
    }

    /// `move_note_to` once it may.
    pub(super) fn move_note_now(&mut self, id: SpaceId, target: Target, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let before = library.space_folder(id);
        if before == target {
            return;
        }
        let Some(title) = library.space(id).map(super::display_title) else {
            return;
        };
        let mut moved = None;
        self.edit(cx, |library, _| {
            moved = library
                .set_space_folder(id, target)
                .ok()
                .map(|()| library.last_ai_tagging());
        });
        let Some(tagging) = moved else {
            return;
        };
        self.open_down_to(target, cx);
        self.flash(Some(id), None, cx);
        let text = format!(
            "Moved \u{201c}{title}\u{201d} to {}.",
            self.place_name(target, cx)
        );
        let undo = TreeUndo::Note {
            space: id,
            before,
            tagging,
        };
        self.offer_undo(text, undo, cx);
    }

    /// Puts folder `id` in `target`, and offers Undo. A folder can't go into
    /// itself or a folder inside it, nor beside one of its name. Into a
    /// shared folder, a folder that holds a note AI apps don't see asks
    /// first.
    pub(super) fn move_folder_to(
        &mut self,
        id: FolderId,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = ai_share::bar_scope(cx);
        let library = self.library.read(cx);
        let Some(folder) = library.folder(id) else {
            return;
        };
        // A move the library refuses says why on its own, without asking.
        let movable = folder.parent() != target
            && target.is_none_or(|t| !library.folder_within(t, id))
            && !library.folders().any(|f| {
                f.id() != id
                    && f.parent() == target
                    && f.name().to_lowercase() == folder.name().to_lowercase()
            });
        if let Some(into) = target
            && movable
            && ai_share::folder_move_shares(library, id, target, &scope)
        {
            let name = folder.name().to_owned();
            let into = library
                .folder(into)
                .map(|f| f.name().to_owned())
                .unwrap_or_default();
            let question = ai_share::question(&name, &into, false);
            let act = ShareMove::Folder { folder: id, target };
            self.ask_share(question, act, window, cx);
            return;
        }
        self.move_folder_now(id, target, cx);
    }

    /// `move_folder_to` once it may.
    pub(super) fn move_folder_now(&mut self, id: FolderId, target: Target, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let Some(folder) = library.folder(id) else {
            return;
        };
        let before = folder.parent();
        let name = folder.name().to_owned();
        if before == target || target == Some(id) {
            return;
        }
        let mut moved = Err(flumen_model::Refused);
        self.edit(cx, |library, now| {
            moved = library
                .move_folder(id, target, now)
                .map(|()| library.last_ai_tagging());
        });
        let Ok(tagging) = moved else {
            let why = match target {
                Some(t) if self.library.read(cx).folder_within(t, id) => {
                    format!("\u{201c}{name}\u{201d} can't go into a folder inside it.")
                }
                _ => format!(
                    "{} already has a folder named \u{201c}{name}\u{201d}.",
                    self.place_name(target, cx)
                ),
            };
            self.notice = Some(Notice::Brief(why));
            cx.notify();
            return;
        };
        self.open_down_to(target, cx);
        self.flash(None, Some(id), cx);
        let text = format!(
            "Moved the folder \u{201c}{name}\u{201d} to {}.",
            self.place_name(target, cx)
        );
        let undo = TreeUndo::Folder {
            folder: id,
            before,
            tagging,
        };
        self.offer_undo(text, undo, cx);
    }

    /// Says where a note just restored from the Trash went, with Undo.
    pub(super) fn restored(&mut self, id: SpaceId, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let Some(title) = library.space(id).map(super::display_title) else {
            return;
        };
        let place = library.space_folder(id);
        let text = format!(
            "Restored \u{201c}{title}\u{201d} to {}.",
            self.place_name(place, cx)
        );
        self.offer_undo(text, TreeUndo::Restore { space: id }, cx);
    }

    /// Undo on an AI app's notice: the bridge puts its changes back, and
    /// says here why when it can't.
    fn undo_ai_changes(&mut self, ids: Vec<u64>, cx: &mut Context<Self>) {
        let Some(bridge) = crate::mcp::get(cx) else {
            return;
        };
        let page = cx.weak_entity();
        bridge.update(cx, |bridge, cx| {
            bridge.undo_changes(
                ids,
                move |done, cx| {
                    if let Err(why) = done {
                        let _ = page.update(cx, |page, cx| {
                            page.notice = Some(Notice::Brief(why.said()));
                            cx.notify();
                        });
                    }
                },
                cx,
            );
        });
    }

    /// A notice about AI changes, with Undo when `undo` says what it
    /// undoes. It waits ([`waits`]) behind an Undo notice it would
    /// otherwise take away, and shows when that one ends.
    pub(super) fn ai_notice(
        &mut self,
        text: String,
        undo: Option<TreeUndo>,
        cx: &mut Context<Self>,
    ) {
        let notice = match undo {
            Some(undo) => Notice::Undo {
                text,
                undo,
                token: 0,
            },
            None => Notice::Brief(text),
        };
        match waits(self.notice.as_ref(), &notice) {
            true => self.queued.push(notice),
            false => self.show_queued(notice, cx),
        }
    }

    /// The notice line is done with what it showed: it clears, and the
    /// next notice that waited shows. Every way a notice ends comes here:
    /// its time running out, its Undo, `Ctrl+Z`, and its close button.
    pub(super) fn clear_notice(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        self.show_next(cx);
    }

    /// Shows the next notice that waited, unless one shows: its Undo may
    /// have said something of its own.
    pub(super) fn show_next(&mut self, cx: &mut Context<Self>) {
        if self.notice.is_none()
            && let Some(notice) = next_waiting(&mut self.queued)
        {
            self.show_queued(notice, cx);
        }
        cx.notify();
    }

    fn show_queued(&mut self, notice: Notice, cx: &mut Context<Self>) {
        match notice {
            Notice::Undo { text, undo, .. } => self.offer_undo(text, undo, cx),
            other => {
                self.notice = Some(other);
                cx.notify();
            }
        }
    }

    pub(super) fn offer_undo(&mut self, text: String, undo: TreeUndo, cx: &mut Context<Self>) {
        self.undo_token += 1;
        let token = self.undo_token;
        self.notice = Some(Notice::Undo { text, undo, token });
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if matches!(page.notice, Some(Notice::Undo { token: at, .. }) if at == token) {
                    page.clear_notice(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// What Undo on the notice line does. Putting a note or folder back
    /// into a shared folder asks first when AI apps would see a note they
    /// don't see now, as a drag does, even one they saw before the move:
    /// its tag may have come off since.
    pub(super) fn undo_tree(
        &mut self,
        undo: TreeUndo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = ai_share::bar_scope(cx);
        let library = self.library.read(cx);
        let asks = match &undo {
            TreeUndo::Note { space, before, .. }
                if ai_share::note_move_shares(library, *space, *before, &scope) =>
            {
                library
                    .space(*space)
                    .map(super::display_title)
                    .map(|title| (title.to_string(), *before, true))
            }
            TreeUndo::Folder { folder, before, .. }
                if ai_share::folder_move_shares(library, *folder, *before, &scope) =>
            {
                library
                    .folder(*folder)
                    .map(|f| (f.name().to_owned(), *before, false))
            }
            // Putting back several asks once, for the first that would.
            TreeUndo::Many(moves) => {
                let notes = moves
                    .iter()
                    .filter(|each| matches!(each, TreeUndo::Note { .. }))
                    .count();
                let words = bar_pick::count_words(notes, moves.len() - notes);
                moves
                    .iter()
                    .find_map(|each| match each {
                        TreeUndo::Note { space, before, .. }
                            if ai_share::note_move_shares(library, *space, *before, &scope) =>
                        {
                            Some(*before)
                        }
                        TreeUndo::Folder { folder, before, .. }
                            if ai_share::folder_move_shares(library, *folder, *before, &scope) =>
                        {
                            Some(*before)
                        }
                        _ => None,
                    })
                    .map(|before| (words, before, false))
            }
            _ => None,
        };
        if let Some((name, Some(into), note)) = asks {
            let into = library
                .folder(into)
                .map(|f| f.name().to_owned())
                .unwrap_or_default();
            let question = ai_share::question(&name, &into, note);
            self.ask_share(question, ShareMove::Undo(undo), window, cx);
            return;
        }
        self.undo_tree_now(undo, cx);
    }

    /// `undo_tree` once it may.
    pub(super) fn undo_tree_now(&mut self, undo: TreeUndo, cx: &mut Context<Self>) {
        match undo {
            TreeUndo::Note {
                space,
                before,
                tagging,
            } => {
                self.edit(cx, |library, _| {
                    let _ = library.undo_space_folder(space, before, &tagging);
                });
                self.open_down_to(before, cx);
                self.flash(Some(space), None, cx);
            }
            TreeUndo::Folder {
                folder,
                before,
                tagging,
            } => {
                self.edit(cx, |library, now| {
                    let _ = library.undo_move_folder(folder, before, &tagging, now);
                });
                self.open_down_to(before, cx);
                self.flash(None, Some(folder), cx);
            }
            TreeUndo::Restore { space } => {
                self.edit(cx, |library, now| library.trash_space(space, now));
            }
            TreeUndo::Share { folder, tagging } => {
                self.edit(cx, |library, now| {
                    let _ = library.undo_folder_shared(folder, false, &tagging, now);
                });
            }
            // Each step with its own recorded tag changes, the last first.
            TreeUndo::Many(steps) => {
                let notes: Vec<SpaceId> = steps
                    .iter()
                    .filter_map(|step| match step {
                        TreeUndo::Note { space, .. } => Some(*space),
                        _ => None,
                    })
                    .collect();
                let folder = steps.iter().find_map(|step| match step {
                    TreeUndo::Folder { folder, .. } => Some(*folder),
                    _ => None,
                });
                let undo = TreeUndo::Many(steps);
                self.edit(cx, |library, now| bar_pick::undo_on(library, &undo, now));
                self.flash(None, folder, cx);
                self.flash = notes.into_iter().collect();
            }
            TreeUndo::Unshare { .. }
            | TreeUndo::NoteTag { .. }
            | TreeUndo::Untag { .. }
            | TreeUndo::TagRename { .. } => {
                self.edit(cx, |library, now| bar_pick::undo_on(library, &undo, now));
            }
            TreeUndo::Trash(trashed) => {
                self.edit(cx, |library, now| {
                    bar_pick::untrash_all(library, &trashed, now)
                });
            }
            TreeUndo::MoveAll { picks, target } => self.move_picks_now(picks, target, cx),
            TreeUndo::AiChanges(ids) => self.undo_ai_changes(ids, cx),
        }
        cx.notify();
    }

    /// Makes a folder in `parent`, or at the top level, and opens its name
    /// to type over.
    pub(super) fn new_folder(
        &mut self,
        parent: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popover = None;
        let mut made = None;
        self.edit(cx, |library, now| {
            let name = library.free_folder_name(parent, "New folder");
            made = library.create_folder(&name, parent, now).ok();
        });
        let Some(id) = made else {
            return;
        };
        self.filter.trash = false;
        self.open_down_to(parent, cx);
        self.start_folder_rename(id, window, cx);
    }

    /// Makes a note in `folder` and opens it, as `+` does.
    fn new_note_in(&mut self, layout: Layout, folder: FolderId, cx: &mut Context<Self>) {
        self.popover = None;
        self.filter.trash = false;
        self.edit(cx, |library, now| {
            if let Some(id) = library.new_note(layout, now) {
                let _ = library.set_space_folder(id, Some(folder));
            }
        });
        // A note made in a shared folder is shared from the start; the line
        // says so, as nothing else would.
        let shared = match ai_share::folder_mark(self.library.read(cx), folder) {
            Some(ai_share::Shared::Own) => self
                .library
                .read(cx)
                .folder(folder)
                .map(|f| f.name().to_owned()),
            Some(ai_share::Shared::Through(name)) => Some(name),
            _ => None,
        };
        if let Some(name) = shared {
            self.notice = Some(Notice::Brief(format!(
                "Connected AI apps see the new note, as \u{201c}{name}\u{201d} is shared."
            )));
        }
        self.open_down_to(Some(folder), cx);
    }

    fn start_folder_rename(&mut self, id: FolderId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self
            .library
            .read(cx)
            .folder(id)
            .map(|f| f.name().to_owned())
        else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new("Folder name", cx)
                .named("Folder name")
                .compact();
            field.set_text(&name, cx);
            field
        });
        field.update(cx, |field, cx| {
            let all = name.encode_utf16().count();
            field.set_selected_text_range(0..all, window, cx);
        });
        cx.subscribe_in(
            &field,
            window,
            move |page, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                let mut done = Ok(());
                page.edit(cx, |library, now| {
                    done = library.rename_folder_typed(id, &text, now)
                });
                if done.is_err() && !text.trim().is_empty() {
                    page.notice = Some(Notice::Brief(format!(
                        "A folder beside it is already named \u{201c}{}\u{201d}.",
                        text.trim()
                    )));
                }
                page.close_popover(true, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        let _blur = cx.on_blur(&field.focus_handle(cx), window, move |page, window, cx| {
            if matches!(page.popover, Some(Popover::FolderRename { folder, .. }) if folder == id) {
                page.popover = None;
                cx.notify();
                if window.focused(cx).is_none() {
                    window.focus(&page.list_focus, cx);
                }
            }
        });
        window.focus(&field.focus_handle(cx), cx);
        self.popover = Some(Popover::FolderRename {
            folder: id,
            field,
            _blur,
        });
        cx.notify();
    }

    fn folder_rename_field(&self, id: FolderId) -> Option<Entity<TextField>> {
        match &self.popover {
            Some(Popover::FolderRename { folder, field, .. }) if *folder == id => {
                Some(field.clone())
            }
            _ => None,
        }
    }

    fn open_folder_menu(&mut self, id: FolderId, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_delete_armed = None;
        self.popover = Some(Popover::FolderMenu(id));
        self.controls.focus(Control::FolderItem(0), window, cx);
        cx.notify();
    }

    /// A folder's menu: new notes and folders in it, Rename, Share with AI,
    /// and Delete.
    fn folder_menu(
        &mut self,
        id: FolderId,
        count: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self
            .library
            .read(cx)
            .folder(id)
            .map_or(String::new(), |f| f.name().to_owned());
        let armed = self.folder_delete_armed == Some(id);
        let item = |page: &mut Self,
                    k: usize,
                    key: &'static str,
                    label: String,
                    cx: &mut Context<Self>| {
            let handle = page.controls.handle(Control::FolderItem(k), cx);
            tags::menu_item(key, label, &handle, theme).child(probe(key, 0))
        };
        let page_item = item(self, 0, "folder-new-page", "New note page here".into(), cx)
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.new_note_in(Layout::Pages, id, cx)));
        let space_item = item(
            self,
            1,
            "folder-new-space",
            "New note space here".into(),
            cx,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, _, cx| page.new_note_in(Layout::Canvas, id, cx)));
        let folder_item = item(self, 2, "folder-new-folder", "New folder inside".into(), cx)
            .cursor_pointer()
            .on_click(
                cx.listener(move |page, _, window, cx| page.new_folder(Some(id), window, cx)),
            );
        let rename_item = item(self, 3, "folder-rename", "Rename".into(), cx)
            .cursor_pointer()
            .on_click(
                cx.listener(move |page, _, window, cx| page.start_folder_rename(id, window, cx)),
            );
        // Share with AI, or Stop sharing for a folder shared itself; a
        // folder shared by one it sits in says so instead.
        let share_item = match ai_share::folder_mark(self.library.read(cx), id) {
            Some(ai_share::Shared::Through(through)) => super::row_menu::menu_text(
                format!("Shared with AI through \u{201c}{through}\u{201d}"),
                "folder-shared-through",
                theme,
            ),
            mark => {
                let shared = mark.is_some();
                let (key, label) = if shared {
                    ("folder-unshare", "Stop sharing with AI")
                } else {
                    ("folder-share", "Share with AI")
                };
                item(self, 5, key, label.into(), cx)
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.close_popover(false, window, cx);
                        page.set_shared(id, !shared, cx);
                    }))
                    .into_any_element()
            }
        };
        let delete_label = if armed {
            "Delete? Its notes move up a level".to_owned()
        } else {
            "Delete folder\u{2026}".to_owned()
        };
        let delete_item = item(self, 4, "folder-delete", delete_label, cx)
            .when(armed, |item| item.text_color(theme.accent))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| {
                if page.folder_delete_armed != Some(id) {
                    page.folder_delete_armed = Some(id);
                    cx.notify();
                    return;
                }
                page.folder_delete_armed = None;
                page.close_popover(false, window, cx);
                let parent = page.library.read(cx).folder(id).and_then(|f| f.parent());
                page.edit(cx, |library, now| {
                    let _ = library.delete_folder(id, now);
                });
                page.open_down_to(parent, cx);
                page.notice = Some(Notice::Brief(
                    "Deleted the folder. What it held moved up a level.".to_owned(),
                ));
                cx.notify();
            }));
        div()
            .id("folder-menu")
            .role(Role::Menu)
            .aria_label(format!("{name} menu"))
            .flex()
            .flex_col()
            .w(px(230.))
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .text_size(px(11.))
                    .text_color(theme.faint)
                    .truncate()
                    .child(format!("{name} \u{b7} {}", notes_word(count))),
            )
            .child(page_item)
            .child(space_item)
            .child(folder_item)
            .child(rename_item)
            .child(share_item)
            .child(delete_item)
            .into_any_element()
    }

    /// The tree's line over its list: how many notes and folders, the
    /// sort, and Collapse while any folder is open. A note or folder
    /// dropped on it goes to the top level, as anywhere outside a folder.
    fn tree_head(
        &mut self,
        notes: usize,
        folders: usize,
        filtered: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let summary = {
            let folders = match folders {
                1 => "1 folder".to_owned(),
                n => format!("{n} folders"),
            };
            format!("{} \u{b7} {folders}", notes_word(notes))
        };
        let any_open = !self.workspace.read(cx).tree().open.is_empty();
        let new_folder = {
            let handle = self.controls.handle(Control::NewFolder, cx);
            icon_button(
                "tree-new-folder",
                GLYPH_NEW_FOLDER,
                "New folder",
                &handle,
                theme,
            )
            .cursor_pointer()
            .on_click(cx.listener(|page, _, window, cx| page.new_folder(None, window, cx)))
        };
        let collapse = (!filtered && any_open).then(|| {
            let handle = self.controls.handle(Control::Collapse, cx);
            icon_button(
                "tree-collapse",
                GLYPH_COLLAPSE,
                "Collapse all folders",
                &handle,
                theme,
            )
            .text_size(px(11.))
            .cursor_pointer()
            .on_click(cx.listener(|page, _, _, cx| {
                page.workspace.update(cx, |workspace, cx| {
                    workspace.edit_tree(cx, |prefs| prefs.open.clear());
                });
                cx.notify();
            }))
        });
        let sort = self.sort_button(theme, cx);
        let head = self
            .drops_to_top(div().id("tree-head"), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(27.))
            .px(px(10.))
            .mx(px(4.))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(theme.faint)
                    .child(summary)
                    .child(probe("tree-head", 0)),
            )
            .child(new_folder)
            .children(collapse)
            .child(sort);
        div()
            .flex_none()
            .pb(px(2.))
            .border_b_1()
            .border_color(theme.edge)
            .child(head)
            .into_any_element()
    }

    /// The Starred row at the top of the bar's list: how many listed notes
    /// are starred, and a click that shows only those, or all again. It is
    /// the filter's Favorites toggle (toggle 2), moved out of the panel.
    pub(super) fn starred_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.filter.favorites;
        let count = {
            let filter = NoteFilter {
                favorites: true,
                ..self.filter.clone()
            };
            let changed = self.changed_by_ai.as_ref();
            self.library
                .read(cx)
                .notes(&filter)
                .into_iter()
                .filter(|space| changed.is_none_or(|ids| ids.contains(&space.id())))
                .count()
        };
        let handle = self.controls.handle(Control::Toggle(2), cx);
        let (hover, accent) = (theme.hover, theme.accent);
        let tip = if on {
            "Show all notes"
        } else {
            "Show only starred notes"
        };
        let line = div()
            .id("filter-favorites")
            .track_focus(&handle)
            .role(Role::CheckBox)
            .aria_label("Starred")
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(TREE_ROW - 2.))
            .pl(px(8.))
            .pr(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(12.5))
            .text_color(theme.text)
            .cursor_pointer()
            .when(on, |line| {
                line.bg(theme.selected)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
            })
            .when(!on, |line| line.hover(move |s| s.bg(hover)))
            .focus_visible(move |s| s.border_color(accent))
            .tooltip(move |_, cx| cx.new(|_| IconTip(tip)).into())
            .child(probe("filter-toggle", 2))
            .child(
                div()
                    .flex_none()
                    .w(px(14.))
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child(GLYPH_STAR_FILLED),
            )
            .child(div().flex_1().min_w_0().truncate().child("Starred"))
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_color(theme.faint)
                    .child(count.to_string()),
            )
            .on_click(cx.listener(|page, _, _, cx| {
                page.filter.favorites = !page.filter.favorites;
                page.clear_notice(cx);
                page.popover = None;
                cx.notify();
            }));
        let row = div()
            .flex_none()
            .px(px(6.))
            .pt(px(4.))
            .child(line)
            .child(div().h(px(1.)).mx(px(6.)).mt(px(4.)).bg(theme.edge));
        if self.shows_tree() {
            self.drops_to_top(row.id("tree-starred"), cx)
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    /// Makes `element` take a dragged note or folder to the top level. The
    /// tree's head and its list do, so a drop anywhere but on a folder or
    /// a note inside one moves it out of every folder. A row's own drop
    /// comes first and ends there.
    fn drops_to_top<E: InteractiveElement>(&self, element: E, cx: &mut Context<Self>) -> E {
        element
            .on_drop(cx.listener(|page, drag: &NoteDrag, window, cx| {
                if let Tab::Note(id) = drag.tab
                    && drag.from_row
                {
                    page.drop_on(Pick::Note(id), None, true, window, cx);
                }
            }))
            .on_drop(cx.listener(|page, drag: &FolderDrag, window, cx| {
                page.drop_on(Pick::Folder(drag.id), None, true, window, cx);
            }))
    }

    /// The tree for what the bar lists: every folder, and the listed notes
    /// in them. A search or a filter shows only the folders that hold a
    /// match, all open.
    pub(super) fn tree_view(
        &mut self,
        ids: &[SpaceId],
        empty: Option<&'static str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let filtered = self.narrows();
        let (folders, notes) = {
            let library = self.library.read(cx);
            // Folders by name beside each other: a parent's children come
            // in the order they are listed.
            let mut folders: Vec<(FolderId, Option<FolderId>, String)> = library
                .folders()
                .map(|f| (f.id(), f.parent(), f.name().to_lowercase()))
                .collect();
            folders.sort_by(|a, b| a.2.cmp(&b.2).then(a.0.cmp(&b.0)));
            let folders: Vec<(FolderId, Option<FolderId>)> = folders
                .into_iter()
                .map(|(id, parent, _)| (id, parent))
                .collect();
            let notes: Vec<(SpaceId, Option<FolderId>)> = ids
                .iter()
                .map(|id| (*id, library.space_folder(*id)))
                .collect();
            (folders, notes)
        };
        let open = self.workspace.read(cx).tree().open.clone();
        let rows: Rc<[Row]> = tree::rows(&folders, &notes, &open, filtered).into();
        self.reveal_open(ids, &rows, cx);
        // Picks whose rows went, by a filter or a closed folder, let go,
        // but not while Show in notes bar waits on its folders.
        if self.show_pending.is_none()
            && self.picks.keep_shown(&rows)
            && self.picks.len() < 2
            && matches!(
                self.popover,
                Some(Popover::PickMenu(_) | Popover::PickPicker { .. })
            )
        {
            self.popover = None;
        }
        self.tree_rows = rows.clone();
        let shown_folders = if filtered {
            rows.iter()
                .filter(|r| matches!(r, Row::Folder { .. }))
                .count()
        } else {
            folders.len()
        };
        let head = self.tree_head(ids.len(), shown_folders, filtered, theme, cx);
        let hits = self.text_hits(ids, self.library.read(cx));
        if empty.is_some() && (filtered || folders.is_empty()) && hits.is_empty() {
            return (head, self.list(Rc::from([]), empty, theme, cx));
        }
        // The search's text hits follow the tree, so its rows keep their
        // places in the list.
        let lines: Rc<[Line]> = rows
            .iter()
            .copied()
            .map(Line::Tree)
            .chain(
                HitRow::rows(hits.len(), self.text_capped(), ids.is_empty())
                    .into_iter()
                    .map(Line::Hit),
            )
            .collect();
        let list = uniform_list(
            "notes-tree",
            lines.len(),
            cx.processor(move |page, range: std::ops::Range<usize>, window, cx| {
                let theme = *cx.global::<Theme>();
                let first = range.start;
                let shown = lines.get(range).unwrap_or_default().to_vec();
                page.drawn = shown
                    .iter()
                    .filter_map(|line| match line {
                        Line::Tree(Row::Note { id, .. }) => Some(*id),
                        Line::Tree(Row::Folder { .. }) | Line::Hit(_) => None,
                    })
                    .collect();
                shown
                    .into_iter()
                    .enumerate()
                    .map(|(k, line)| match line {
                        Line::Tree(Row::Folder {
                            id,
                            depth,
                            open,
                            count,
                        }) => page.folder_row(first + k, id, depth, open, count, &theme, cx),
                        Line::Tree(Row::Note { id, depth }) => {
                            page.tree_note(first + k, id, depth, &theme, window, cx)
                        }
                        Line::Hit(row) => page.hit_row(row, &hits, TREE_ROW, &theme, cx),
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.tree_scroll)
        .key_context(crate::keys::ITEMS)
        .flex_1();
        let list = self.drops_to_top(list, cx);
        let list = crate::autoscroll::list(
            list,
            |page: &mut Self| &mut page.auto,
            |page| page.tree_scroll.0.borrow().base_handle.clone(),
            cx,
        )
        .into_any_element();
        (head, list)
    }

    #[expect(clippy::too_many_arguments, reason = "one folder's parts")]
    fn folder_row(
        &mut self,
        ix: usize,
        id: FolderId,
        depth: usize,
        open: bool,
        count: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name: SharedString = self
            .library
            .read(cx)
            .folder(id)
            .map_or(SharedString::default(), |f| f.name().to_owned().into());
        let keys = self
            .folder_keys
            .entry(id)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let (hover, accent, accent_soft) = (theme.hover, theme.accent, theme.accent_soft);
        let menu_open = matches!(self.popover, Some(Popover::FolderMenu(at)) if at == id);
        let popup = menu_open.then(|| {
            let body = self.folder_menu(id, count, theme, cx);
            div()
                .absolute()
                .top_full()
                .left(px(24. + depth as f32 * INDENT))
                .child(popup_frame(
                    body,
                    Anchor::TopLeft,
                    theme,
                    cx,
                    |page, window, cx| page.close_popover(false, window, cx),
                ))
        });
        let renaming = self.folder_rename_field(id);
        let flash = self.flash_folder == Some(id);
        let title: AnyElement = match renaming.clone() {
            Some(field) => div()
                .relative()
                .flex_1()
                .min_w_0()
                .child(field)
                .child(probe("folder-rename-field", 0))
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(
                    cx.listener(|page, _, window, cx| page.close_popover(false, window, cx)),
                )
                .into_any_element(),
            None => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(name.clone())
                .into_any_element(),
        };
        let shared = ai_share::folder_mark(self.library.read(cx), id);
        let mut label = match shared {
            Some(_) => format!("{name}, {}, shared with AI apps", notes_word(count)),
            None => format!("{name}, {}", notes_word(count)),
        };
        // A closed folder that hides the open note says so by its glyph,
        // in the accent, and its tooltip.
        let holds_open = self.hidden_open == Some(id);
        if holds_open {
            label.push_str(", holds the open note");
        }
        let pick = Pick::Folder(id);
        let picked = self.picks.contains(pick);
        let pick_popup = self.pick_popup(pick, 24. + depth as f32 * INDENT, theme, cx);
        let mark = shared
            .map(|shared| ai_share::mark(format!("tree-folder-ai-{id}").into(), &shared, theme));
        let drag = FolderDrag {
            id,
            name: self.drag_name(pick, name.clone()),
        };
        let line = crate::keys::tab_stop(
            div().id(SharedString::from(format!("tree-folder-{id}"))),
            Role::TreeItem,
            label,
            theme,
        )
        .track_focus(&keys)
        .aria_expanded(open)
        .aria_selected(picked)
        .relative()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(TREE_ROW - 2.))
        .pl(px(6. + depth as f32 * INDENT))
        .pr(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .when(menu_open, |line| line.bg(theme.selected))
        .when(flash && !menu_open, |line| line.bg(accent_soft))
        .when(picked, |line| line.bg(theme.selection))
        .hover(move |s| s.bg(hover))
        .when(holds_open, |line| {
            line.tooltip(|_, cx| cx.new(|_| IconTip("Holds the open note")).into())
        })
        .child(probe("tree-folder", ix))
        .when(picked, |line| line.child(probe("tree-picked", ix)))
        .when(holds_open, |line| line.child(probe("tree-holds-open", ix)))
        .child(
            div()
                .flex_none()
                .w(px(10.))
                .font_family(CAPTION_FONT)
                .text_size(px(8.))
                .text_color(theme.faint)
                .child(if open { GLYPH_DOWN } else { GLYPH_RIGHT }),
        )
        .child(
            div()
                .flex_none()
                .font_family(CAPTION_FONT)
                .text_size(px(12.))
                .text_color(if holds_open { accent } else { theme.muted })
                .child(if open {
                    GLYPH_FOLDER_OPEN
                } else {
                    GLYPH_FOLDER
                }),
        )
        .child(title)
        .children(mark)
        .child(
            div()
                .flex_none()
                .text_size(px(10.5))
                .text_color(theme.faint)
                .child(count.to_string()),
        )
        .drag_over::<NoteDrag>(move |style, _, _, _| style.bg(accent_soft).border_color(accent))
        .drag_over::<FolderDrag>(move |style, drag, _, _| {
            if drag.id == id {
                style
            } else {
                style.bg(accent_soft).border_color(accent)
            }
        })
        .on_drop(cx.listener(move |page, drag: &NoteDrag, window, cx| {
            if let Tab::Note(note) = drag.tab {
                page.drop_on(Pick::Note(note), Some(id), drag.from_row, window, cx);
            }
        }))
        .on_drop(cx.listener(move |page, drag: &FolderDrag, window, cx| {
            page.drop_on(Pick::Folder(drag.id), Some(id), true, window, cx);
        }))
        .when(renaming.is_none(), |line| {
            line.on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                page.plain_click(pick, cx);
                if event.click_count() == 2 {
                    page.start_folder_rename(id, window, cx);
                } else {
                    page.set_folder_open(id, !open, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |page, _, window, cx| {
                    window.prevent_default();
                    if !page.right_click_picks(pick, window, cx) {
                        page.open_folder_menu(id, window, cx);
                    }
                }),
            )
            .on_drag(drag, |drag, _, _, cx| {
                cx.new(|_| FolderGhost(drag.name.clone()))
            })
        });
        // A click gives the keys to the bar, as a note row's does, so the
        // folder clicked never holds them for a `Delete` meant for the picks.
        let line = self.row_stop(line, cx);
        self.pick_keys(pick, renaming.is_none(), div(), cx)
            .relative()
            .px(px(6.))
            .py(px(1.))
            .child(line)
            .children(popup)
            .children(pick_popup)
            .into_any_element()
    }

    /// Row `pick`'s `Delete`, which sends every pick to the Trash while it
    /// is one of them and does nothing otherwise, and its `Ctrl+Space`,
    /// which picks it or lets it go.
    fn pick_keys(
        &self,
        pick: Pick,
        picks_on_press: bool,
        row: gpui::Div,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        row.key_context(PICK_KEYS)
            // `Ctrl` and `Shift` pick on the press, before the row's drag,
            // click, or menu can hear it: see `press_picks`. A row being
            // renamed keeps its presses for the field.
            .when(picks_on_press, |row| {
                row.capture_any_mouse_down(cx.listener(
                    move |page, event: &gpui::MouseDownEvent, window, cx| {
                        if page.press_picks(pick, event, window, cx) {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    },
                ))
            })
            .on_action(cx.listener(move |page, _: &TrashPicked, _, cx| {
                if page.picks.contains(pick) && page.popover.is_none() && page.share_ask.is_none() {
                    page.trash_picks(cx);
                }
            }))
            .on_action(cx.listener(move |page, _: &TogglePick, _, cx| {
                page.picks.toggle(pick);
                cx.notify();
            }))
    }

    fn tree_note(
        &mut self,
        ix: usize,
        id: SpaceId,
        depth: usize,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope = ai_share::bar_scope(cx);
        let library = self.library.read(cx);
        let Some(space) = library.space(id) else {
            return div().h(px(TREE_ROW)).into_any_element();
        };
        let row = super::RowData::read(space, library, &self.filter.tags);
        let folder = library.space_folder(id);
        // Its tags, past the ones the filter picked, which every row has.
        let rest: Vec<SharedString> = tags::tag_names(library, space, &BTreeSet::new())
            .into_iter()
            .filter(|(tag, _)| !self.filter.tags.contains(tag))
            .map(|(_, name)| name)
            .collect();
        let most = tree_chips(depth);
        let more = rest.len().saturating_sub(most);
        let open = library.ui().open_space() == Some(id) && library.ui().page() == Page::Spaces;
        let star = space.is_favorite();
        let flash = self.flash.contains(&id);
        let kind = layout_label(row.layout);
        let tip = RowTip {
            title: row.title.clone(),
            kind,
            star: row.star,
            tags: row.tags.clone(),
        };
        let shared = ai_share::note_mark(library, id, &scope);
        let name = match shared {
            Some(_) => format!("{}, {kind}, shared with AI apps", row.title),
            None => format!("{}, {kind}", row.title),
        };
        let mark = shared
            .map(|shared| ai_share::mark(format!("tree-note-ai-{id}").into(), &shared, theme));
        let pick = Pick::Note(id);
        let picked = self.picks.contains(pick);
        let drag_name = self.drag_name(pick, row.title.clone());
        let pick_popup = self.pick_popup(pick, 24. + depth as f32 * INDENT, theme, cx);
        let keys = self.row_keys(id, cx);
        let renaming = self.row_rename_field(id);
        let title = match renaming.clone() {
            Some(field) => self.row_rename(field, cx),
            None => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .child(row.title)
                .into_any_element(),
        };
        // Its tags as faint plain text, `#ai #plan +1`: colour lives only
        // in the filter panel.
        let tag_text = (!rest.is_empty()).then(|| {
            let mut text = rest
                .iter()
                .take(most)
                .map(|name| format!("#{name}"))
                .collect::<Vec<_>>()
                .join(" ");
            if more > 0 {
                text.push_str(&format!(" +{more}"));
            }
            div()
                .min_w(px(24.))
                .max_w(px(104.))
                .truncate()
                .text_size(px(10.5))
                .text_color(theme.faint)
                .child(text)
        });
        let (hover, accent, accent_soft) = (theme.hover, theme.accent, theme.accent_soft);
        let line = self
            .row_stop(
                crate::keys::tab_stop(
                    div().id(SharedString::from(id.to_string())),
                    Role::TreeItem,
                    name,
                    theme,
                )
                .track_focus(&keys)
                .aria_selected(picked || open),
                cx,
            )
            .group(super::row_menu::ROW_GROUP)
            .relative()
            .child(probe("tree-note", ix))
            .when(picked, |line| line.child(probe("tree-picked", ix)))
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(TREE_ROW - 2.))
            .pl(px(6. + depth as f32 * INDENT + 10.))
            .pr(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(open, |line| line.bg(theme.selected))
            .when(flash && !open, |line| line.bg(accent_soft))
            .when(picked, |line| line.bg(theme.selection))
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .flex_none()
                    .w(px(14.))
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.))
                    .text_color(theme.faint)
                    .child(layout_glyph(row.layout)),
            )
            .child(title)
            .children(mark)
            .children(tag_text)
            .child(self.row_more(ix, id, star, theme, window, cx))
            // A drop on a note lands beside it, in its folder; on one at
            // the top level, at the top level, so only a note in a folder
            // lights up.
            .drag_over::<NoteDrag>(move |style, drag, _, _| {
                if drag.tab == Tab::Note(id) || folder.is_none() {
                    style
                } else {
                    style.border_color(accent)
                }
            })
            .drag_over::<FolderDrag>(move |style, _, _, _| {
                if folder.is_none() {
                    style
                } else {
                    style.border_color(accent)
                }
            })
            .on_drop(cx.listener(move |page, drag: &NoteDrag, window, cx| {
                if let Tab::Note(note) = drag.tab
                    && note != id
                {
                    page.drop_on(Pick::Note(note), folder, drag.from_row, window, cx);
                }
            }))
            .on_drop(cx.listener(move |page, drag: &FolderDrag, window, cx| {
                page.drop_on(Pick::Folder(drag.id), folder, true, window, cx);
            }));
        let picks_on_press = renaming.is_none();
        let line = match renaming {
            Some(_) => line,
            None => {
                let workspace = self.workspace.downgrade();
                let drag = NoteDrag {
                    tab: Tab::Note(id),
                    name: drag_name,
                    from_row: true,
                };
                line.tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |page, _, window, cx| {
                            window.prevent_default();
                            if !page.right_click_picks(pick, window, cx) {
                                page.open_row_menu(id, window, cx)
                            }
                        }),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.plain_click(pick, cx);
                        page.open_note(id, window, cx)
                    }))
                    .on_drag(drag, move |drag, _, _, cx| {
                        crate::tabs::start_drag(&workspace, drag, cx)
                    })
            }
        };
        self.pick_keys(pick, picks_on_press, div(), cx)
            .relative()
            .px(px(6.))
            .py(px(1.))
            .child(line)
            .children(pick_popup)
            .into_any_element()
    }
}

/// Whether notice `incoming` waits behind the one that shows: anything
/// waits behind an Undo notice of the user's own, and a line without Undo
/// (the shared notes' cleanup) behind an AI app's Undo notice too, which it
/// would take away. A newer AI app's notice takes the place of an older
/// one's: Recent AI changes keeps each.
fn waits(showing: Option<&Notice>, incoming: &Notice) -> bool {
    match showing {
        Some(Notice::Undo {
            undo: TreeUndo::AiChanges(_),
            ..
        }) => !matches!(incoming, Notice::Undo { .. }),
        Some(Notice::Undo { .. }) => true,
        _ => false,
    }
}

/// The notice that waited longest, taken from `queued`.
fn next_waiting(queued: &mut Vec<Notice>) -> Option<Notice> {
    (!queued.is_empty()).then(|| queued.remove(0))
}

#[cfg(test)]
mod notice_tests {
    use super::*;

    fn ai(id: u64) -> Notice {
        Notice::Undo {
            text: format!("Claude Code saved {id}"),
            undo: TreeUndo::AiChanges(vec![id]),
            token: 0,
        }
    }

    /// Arrives as the page's subscriptions bring it, to `showing` and
    /// `queued`, as `ai_notice` does.
    fn arrive(showing: &mut Option<Notice>, queued: &mut Vec<Notice>, notice: Notice) {
        match waits(showing.as_ref(), &notice) {
            true => queued.push(notice),
            false => *showing = Some(notice),
        }
    }

    /// The notice ends (time, Undo, Ctrl+Z, close), as `clear_notice` does.
    fn end(showing: &mut Option<Notice>, queued: &mut Vec<Notice>) {
        *showing = None;
        if let Some(next) = next_waiting(queued) {
            *showing = Some(next);
        }
    }

    #[test]
    fn ai_notices_wait_behind_the_users_undo_and_show_in_order() {
        let (mut showing, mut queued) = (None, Vec::new());
        let mine = Notice::Undo {
            text: "Moved the note.".into(),
            undo: TreeUndo::Restore {
                space: flumen_model::SpaceId::INBOX,
            },
            token: 1,
        };
        arrive(&mut showing, &mut queued, mine);
        arrive(&mut showing, &mut queued, ai(1));
        let cleaned = Notice::Brief("Removed 1 emoji or hidden character".into());
        arrive(&mut showing, &mut queued, cleaned);
        assert_eq!(queued.len(), 2, "both wait behind the user's Undo");
        // The user's Undo is clicked: the AI app's notice shows next.
        end(&mut showing, &mut queued);
        assert_eq!(
            showing.as_ref().map(Notice::text),
            Some("Claude Code saved 1")
        );
        // The cleanup line waits behind it rather than taking its Undo.
        arrive(&mut showing, &mut queued, Notice::Brief("Removed 2".into()));
        assert_eq!(
            showing.as_ref().map(Notice::text),
            Some("Claude Code saved 1")
        );
        // A newer AI change takes its place.
        arrive(&mut showing, &mut queued, ai(2));
        assert_eq!(
            showing.as_ref().map(Notice::text),
            Some("Claude Code saved 2")
        );
        // Dismissed, then each line in turn.
        end(&mut showing, &mut queued);
        assert_eq!(
            showing.as_ref().map(Notice::text),
            Some("Removed 1 emoji or hidden character")
        );
        end(&mut showing, &mut queued);
        assert_eq!(showing.as_ref().map(Notice::text), Some("Removed 2"));
        end(&mut showing, &mut queued);
        assert!(showing.is_none() && queued.is_empty());
    }

    /// Every way the notes page drops its notice, a menu or a filter too,
    /// goes through `clear_notice`, so the notice that waited shows.
    #[test]
    fn every_path_that_drops_a_notice_shows_the_next() {
        let needle = concat!("notice", " = None");
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![src.join("spaces.rs")];
        for entry in std::fs::read_dir(src.join("spaces")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let found = text
                .lines()
                .filter(|l| l.contains(needle) && !l.contains("client_"))
                .count();
            let allowed = usize::from(file.ends_with("bar_tree.rs"));
            assert_eq!(found, allowed, "{}", file.display());
        }
    }
}
