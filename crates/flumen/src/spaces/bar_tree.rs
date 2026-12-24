//! The notes bar's tree: the folders people make with the notes in them.
//! A note or a folder drags onto a folder to move into it, or onto the
//! line over the tree to move to the top level. A folder's menu makes notes and folders in it,
//! renames it, shares it with AI apps, and deletes it, which moves what it holds up a level.
//! A move that would let AI apps see a private note asks first.

use crate::i18n::{tr, tx};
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
use super::hover_card::{self, HoverCard};
use super::tags::{self, Control, Popover};
use super::text_hits::HitRow;
use super::tree::{self, Row};
use super::{BarHit, Notice, SpacesPage, layout_label};
use crate::picker::popup_frame;
use crate::platform;
use crate::replay::probe;
use crate::tabs::{NoteDrag, Tab};
use crate::text_field::{Cancelled, Submitted, TextField, on_left};
use crate::theme::Theme;

/// A row of the tree: a folder or a note, 30 px with a 6 px corner.
pub(super) const TREE_ROW: f32 = 30.;
/// How far each level steps in: past the open folder's guide line.
const INDENT: f32 = 22.;
/// Where an open folder's guide line runs, from its row's left edge.
const GUIDE_AT: f32 = 15.;
/// The row's frame inside the list, either side.
const ROW_INSET: f32 = 6.;
/// The group a folder row's count and `...` read the pointer by.
const FOLDER_GROUP: &str = "tree-folder-row";

/// The guide lines beside a row `depth` levels in: one 1 px `line` per
/// open folder above it, which meet across the rows into one line down
/// each open folder's children.
fn guides(depth: usize, theme: &Theme) -> impl Iterator<Item = gpui::Div> + use<> {
    let line = theme.line;
    (0..depth).map(move |level| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(ROW_INSET + GUIDE_AT + level as f32 * INDENT))
            .w(px(1.))
            .bg(line)
    })
}

/// A row of the notes bar: `TREE_ROW` tall with a 6 px corner, 8 px
/// between its icon and its words, the words in `ink` at 13 px, the hover
/// fill under the pointer; `on`, the selected tint and semibold words.
pub(super) fn bar_row(
    row: gpui::Stateful<gpui::Div>,
    on: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    row.relative()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(TREE_ROW))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(crate::ui::R2))
        .text_size(px(crate::ui::TEXT))
        .text_color(theme.ink)
        .cursor_pointer()
        .map(|row| match on {
            true => row.bg(theme.accent_soft).font_weight(crate::ui::SEMIBOLD),
            false => row.hover(move |s| s.bg(hover)),
        })
}

/// A bar row's icon: 16 px in `ink_3`, the accent's ink on the row in use.
pub(super) fn row_icon(glyph: crate::editor::icons::Glyph, on: bool, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .text_color(if on { theme.accent_ink } else { theme.ink_3 })
        .child(crate::ui::glyph(glyph, crate::ui::ICON))
}

/// A bar row's count: 12 px in `ink_3`, at regular weight.
pub(super) fn row_count(count: usize, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .pr(px(6.))
        .text_size(px(crate::ui::TEXT_SM))
        .font_weight(crate::ui::REGULAR)
        .text_color(theme.ink_3)
        .child(count.to_string())
}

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

/// The name an icon button shows under the pointer.
pub(super) struct IconTip(pub(super) &'static str);

impl Render for IconTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        crate::ui::tip(self.0, None, theme)
    }
}

/// A small icon button, `H_SM` square, named in its tooltip, whose keys
/// are `handle`.
fn icon_button(
    id: &'static str,
    glyph: crate::editor::icons::Glyph,
    name: &'static str,
    handle: &gpui::FocusHandle,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let ring = theme.focus_ring();
    crate::ui::icon_frame(
        div()
            .id(id)
            .track_focus(handle)
            .role(Role::Button)
            .aria_label(name),
        crate::ui::H_SM,
        crate::ui::Lit::Off,
        theme,
    )
    .focus_visible(move |s| s.shadow(ring.clone()))
    .tooltip(move |_, cx| cx.new(|_| IconTip(name)).into())
    .child(crate::ui::glyph(glyph, crate::ui::ICON_SM))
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
            .gap(px(8.))
            .h(px(TREE_ROW))
            .px(px(10.))
            .rounded(px(crate::ui::R2))
            .bg(theme.raised)
            .shadow(theme.shadow(2))
            .text_size(px(crate::ui::TEXT))
            .font_weight(crate::ui::MEDIUM)
            .text_color(theme.ink)
            .child(div().text_color(theme.ink_3).child(crate::ui::glyph(
                crate::editor::icons::menu::FOLDER,
                crate::ui::ICON_SM,
            )))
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
    /// ids in Recent AI changes, which the AI apps bridge undoes.
    AiChanges(Vec<u64>),
    /// AI apps' notes moved from the top level into the AI folder.
    HomeMove(flumen_model::HomeMove),
}

/// Where a drop lands: in a folder, or at the top level.
type Target = Option<FolderId>;

fn notes_word(count: usize) -> String {
    trn!("{count} note", "{count} notes", count)
}

impl SpacesPage {
    /// Whether the bar shows its tree now: everywhere but the Trash, which
    /// lists its notes flat.
    pub(super) fn shows_tree(&self) -> bool {
        !self.filter.trash
    }

    /// Whether the keys are in the tree row at `ix`, its `...` too.
    fn tree_row_has_keys(&self, ix: usize, window: &Window, cx: &App) -> bool {
        match self.tree_rows.get(ix) {
            Some(Row::Note { id, .. }) => self.row_has_keys(*id, window, cx),
            Some(Row::Folder { id, .. }) => self
                .folder_keys
                .get(id)
                .is_some_and(|keys| keys.contains_focused(window, cx)),
            None => false,
        }
    }

    /// Moves the keys along the tree. The tree draws only the rows in
    /// view, so a walk off the last drawn row, or the first, scrolls on to
    /// the row past it.
    pub(super) fn walk_tree(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let drawn = self.tree_drawn.clone();
        let edge = match forward {
            true => drawn.end.checked_sub(1),
            false => (!drawn.is_empty()).then_some(drawn.start),
        }
        .filter(|ix| self.popover.is_none() && self.tree_row_has_keys(*ix, window, cx));
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let Some(edge) = edge else {
            return;
        };
        if drawn
            .clone()
            .any(|ix| self.tree_row_has_keys(ix, window, cx))
        {
            return;
        }
        let ix = match forward {
            true => edge.checked_add(1),
            false => edge.checked_sub(1),
        };
        let Some(ix) = ix else {
            return;
        };
        let keys = match self.tree_rows.get(ix).copied() {
            // Back into a row is onto its last control, its `...`.
            Some(Row::Note { id, .. }) => match forward {
                true => self.row_keys(id, cx),
                false => self.controls.handle(Control::RowMore(id), cx),
            },
            Some(Row::Folder { id, .. }) => match forward {
                true => self
                    .folder_keys
                    .entry(id)
                    .or_insert_with(|| cx.focus_handle().tab_stop(true))
                    .clone(),
                false => self.controls.handle(Control::FolderMore(id), cx),
            },
            None => return,
        };
        self.tree_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        window.focus(&keys, cx);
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
            let library = self.library.read(cx);
            let ai = self.hidden_in_main(library.space_folder(id), library);
            self.set_place(ai.then_some(super::Quick::Ai));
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

    /// A folder's path as a message names it, or `None` for the top
    /// level, which each message says in its own words: a language may need
    /// another preposition or case for it than for a folder.
    pub(super) fn folder_place(&self, folder: Option<FolderId>, cx: &App) -> Option<String> {
        folder.map(|id| self.library.read(cx).folder_path(id).replace('/', " / "))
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
        let scope = ai_share::bar_scope(&self.library, cx);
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

    /// `move_note_to` once it may. A scratch note moved by hand leaves
    /// Scratch for the tree, even dropped where it already is.
    pub(super) fn move_note_now(&mut self, id: SpaceId, target: Target, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let before = library.space_folder(id);
        let scratch = library.is_scratch(id);
        if before == target && !scratch {
            return;
        }
        let Some(title) = library.space(id).map(super::display_title) else {
            return;
        };
        let mut steps = Vec::new();
        self.edit(cx, |library, _| {
            if before != target {
                match library.set_space_folder(id, target) {
                    Ok(()) => steps.push(TreeUndo::Note {
                        space: id,
                        before,
                        tagging: library.last_ai_tagging(),
                    }),
                    Err(_) => return,
                }
            }
            steps.extend(bar_pick::leave_scratch(library, id));
        });
        if steps.is_empty() {
            return;
        }
        self.open_down_to(target, cx);
        self.flash(Some(id), None, cx);
        let text = if before == target {
            trf!(
                "Moved \u{201c}{title}\u{201d} out of Scratch.",
                title = title
            )
        } else {
            match self.folder_place(target, cx) {
                Some(place) => trf!(
                    "Moved \u{201c}{title}\u{201d} to {place}.",
                    title = title,
                    place = place
                ),
                None => trf!(
                    "Moved \u{201c}{title}\u{201d} to the top level.",
                    title = title
                ),
            }
        };
        let undo = match steps.len() {
            1 => steps.remove(0),
            _ => TreeUndo::Many(steps),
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
        let scope = ai_share::bar_scope(&self.library, cx);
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
                    trf!(
                        "\u{201c}{name}\u{201d} can’t go into a folder inside it.",
                        name = name
                    )
                }
                _ => match self.folder_place(target, cx) {
                    Some(place) => trf!(
                        "{place} already has a folder named \u{201c}{name}\u{201d}.",
                        place = place,
                        name = name
                    ),
                    None => trf!(
                        "The top level already has a folder named \u{201c}{name}\u{201d}.",
                        name = name
                    ),
                },
            };
            self.notice = Some(Notice::Brief(why));
            cx.notify();
            return;
        };
        self.open_down_to(target, cx);
        self.flash(None, Some(id), cx);
        let text = match self.folder_place(target, cx) {
            Some(place) => trf!(
                "Moved the folder \u{201c}{name}\u{201d} to {place}.",
                name = name,
                place = place
            ),
            None => trf!(
                "Moved the folder \u{201c}{name}\u{201d} to the top level.",
                name = name
            ),
        };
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
        let text = match self.folder_place(place, cx) {
            Some(place) => trf!(
                "Restored \u{201c}{title}\u{201d} to {place}.",
                title = title,
                place = place
            ),
            None => trf!(
                "Restored \u{201c}{title}\u{201d} to the top level.",
                title = title
            ),
        };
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
        let scope = ai_share::bar_scope(&self.library, cx);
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
            TreeUndo::HomeMove(moved) => {
                if let Some(bridge) = crate::mcp::get(cx) {
                    crate::mcp::McpBridge::undo_home_move(&bridge, &moved, cx);
                }
            }
        }
        cx.notify();
    }

    /// The AI entry's **Move**: AI apps' notes go from the top level into
    /// the AI folder, as one step with Undo.
    pub(super) fn move_ai_home(&mut self, cx: &mut Context<Self>) {
        let Some(bridge) = crate::mcp::get(cx) else {
            return;
        };
        let task = crate::mcp::McpBridge::move_home(&bridge, cx);
        cx.spawn(async move |page, cx| {
            let moved = task.await;
            let _ = page.update(cx, |page, cx| match moved {
                Some(moved) => page.offer_undo(
                    tr("Moved your AI notes into the AI folder.").to_owned(),
                    TreeUndo::HomeMove(moved),
                    cx,
                ),
                None => cx.notify(),
            });
        })
        .detach();
    }

    /// The AI entry's one quiet row while AI apps' notes are still at the
    /// top level: what it is, and **Move**.
    fn move_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let button =
            crate::keys::tab_stop(div().id("notes-ai-move"), Role::Button, tr("Move"), theme)
                .flex_none()
                .px(px(8.))
                .h(px(22.))
                .flex()
                .items_center()
                .rounded(px(crate::ui::R2))
                .text_size(px(crate::ui::TEXT_SM))
                .text_color(theme.text)
                .hover(|s| s.bg(theme.hover))
                .cursor_pointer()
                .child(tr("Move"))
                .child(probe("notes-ai-move", 0))
                .on_click(cx.listener(|page, _, _, cx| page.move_ai_home(cx)));
        div()
            .id("notes-ai-at-top")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            // Two lines at the bar's default width: the words wrap, and
            // the button stays beside them.
            .min_h(px(TREE_ROW))
            .py(px(3.))
            .pl(px(8.))
            .pr(px(2.))
            .mx(px(ROW_INSET))
            .text_size(px(crate::ui::TEXT_SM))
            .text_color(theme.ink_3)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(tr("Your AI notes are at the top level.")),
            )
            .tooltip(|_, cx| {
                cx.new(|_| {
                    IconTip(tr(
                        "Your AI notes are at the top level of your notes. Move them into the AI folder.",
                    ))
                })
                .into()
            })
            .child(button)
            .into_any_element()
    }

    /// `head` with the AI entry's Move row under it, while it shows.
    fn with_move_row(
        &mut self,
        head: AnyElement,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !(self.ai_only() && self.ai_at_top) {
            return head;
        }
        let row = self.move_row(theme, cx);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(head)
            .child(row)
            .into_any_element()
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
        let parent = parent.or(self.bar_root());
        let mut made = None;
        self.edit(cx, |library, now| {
            let name = library.free_folder_name(parent, "New folder");
            made = library.create_folder(&name, parent, now).ok();
        });
        let Some(id) = made else {
            return;
        };
        self.leave_trash();
        self.open_down_to(parent, cx);
        self.start_folder_rename(id, window, cx);
    }

    /// Makes a note in `folder` and opens it, as `+` does.
    fn new_note_in(&mut self, layout: Layout, folder: FolderId, cx: &mut Context<Self>) {
        self.popover = None;
        self.leave_trash();
        self.edit(cx, |library, now| {
            if let Some(id) = library.new_note(layout, now) {
                let _ = library.set_space_folder(id, Some(folder));
                // Made in the folder: leaving it there is no touch.
                library.mark_made_new(id);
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
            let line = Notice::Brief(trf!(
                "Connected AI apps see the new note, as \u{201c}{name}\u{201d} is shared.",
                name = name
            ));
            if platform::HAS_AI_APPS {
                self.notice = Some(line);
            } else {
                // No mark on the note or its folder says so here. `sync`
                // clears a brief line as another note opens, so this one
                // comes after it.
                let page = cx.entity();
                cx.defer(move |cx| {
                    page.update(cx, |page, cx| {
                        page.notice = Some(line);
                        // A second note in the folder says the same words,
                        // which go by themselves again.
                        page.toast_seen = None;
                        cx.notify();
                    });
                });
            }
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
            let mut field = TextField::new(tx("Folder name"), cx)
                .named(tx("Folder name"))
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
                    page.notice = Some(Notice::Brief(trf!(
                        "A folder beside it is already named \u{201c}{name}\u{201d}.",
                        name = text.trim()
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
        let _blur = on_left(&field, window, cx, move |page, window, cx| {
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

    /// Turns note `id`'s name in its tree row into a field, its name
    /// selected to type over: `Enter` or a click away keeps what is typed,
    /// `Esc` keeps the old name. The keys then go back to the row's `...`.
    pub(super) fn start_row_rename(
        &mut self,
        id: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .library
            .read(cx)
            .space(id)
            .filter(|space| space.is_active())
            .map(|space| {
                space
                    .title()
                    .map_or(String::new(), |t| t.as_str().to_owned())
            })
        else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new(tx("Untitled"), cx)
                .named(tx("Note name"))
                .compact();
            field.set_text(&name, cx);
            field
        });
        field.update(cx, |field, cx| {
            let all = name.encode_utf16().count();
            field.set_selected_text_range(0..all, window, cx);
        });
        cx.subscribe_in(&field, window, move |page, _, _: &Submitted, window, cx| {
            page.end_row_rename(id, true, window, cx);
        })
        .detach();
        cx.subscribe_in(&field, window, move |page, _, _: &Cancelled, window, cx| {
            page.end_row_rename(id, false, window, cx);
        })
        .detach();
        // A click away keeps the name typed, as `Enter` does.
        let _blur = cx.on_blur(&field.focus_handle(cx), window, move |page, window, cx| {
            page.end_row_rename(id, true, window, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        self.popover = Some(Popover::NoteRename {
            space: id,
            field,
            _blur,
        });
        cx.notify();
    }

    /// Ends the row's rename, keeping what was typed when `keep`.
    fn end_row_rename(
        &mut self,
        id: SpaceId,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.row_rename_field(id) else {
            return;
        };
        let text = field.read(cx).text().to_owned();
        let had_keys = field.focus_handle(cx).is_focused(window);
        self.popover = None;
        if keep {
            self.edit(cx, |library, now| {
                library.rename_space_typed(id, &text, now)
            });
        }
        // From `Enter` or `Esc` the keys go back to the row's `...`; a
        // click away leaves them where it put them.
        if had_keys || window.focused(cx).is_none() {
            let back = self.controls.handle(Control::RowMore(id), cx);
            window.focus(&back, cx);
        }
        cx.notify();
    }

    /// Renames tree row `pick` in place: a note's name or a folder's.
    pub(super) fn rename_row(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::Note(id) => self.start_row_rename(id, window, cx),
            Pick::Folder(id) => self.start_folder_rename(id, window, cx),
        }
    }

    fn row_rename_field(&self, id: SpaceId) -> Option<Entity<TextField>> {
        match &self.popover {
            Some(Popover::NoteRename { space, field, .. }) if *space == id => Some(field.clone()),
            _ => None,
        }
    }

    fn open_folder_menu(&mut self, id: FolderId, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = Some(Popover::FolderMenu(id));
        self.controls.focus(Control::FolderItem(0), window, cx);
        cx.notify();
    }

    /// A folder's menu, as the design's: New note page, New note space,
    /// Share with AI and Rename folder, each with its icon, then the app's
    /// New folder inside and Delete folder.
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
        use crate::editor::icons::menu as icon;
        let item = |page: &mut Self,
                    k: usize,
                    key: &'static str,
                    label: String,
                    glyph: Option<crate::editor::icons::Glyph>,
                    cx: &mut Context<Self>| {
            let handle = page.controls.handle(Control::FolderItem(k), cx);
            tags::menu_item_icon(key, label, glyph, &handle, theme).child(probe(key, 0))
        };
        let page_item = item(
            self,
            0,
            "folder-new-page",
            tr("New note page").into(),
            Some(icon::NOTE),
            cx,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, _, cx| page.new_note_in(Layout::Pages, id, cx)));
        let space_item = item(
            self,
            1,
            "folder-new-space",
            tr("New note space").into(),
            Some(icon::CANVAS),
            cx,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, _, cx| page.new_note_in(Layout::Canvas, id, cx)));
        let folder_item = item(
            self,
            2,
            "folder-new-folder",
            tr("New folder inside").into(),
            Some(icon::FOLDER),
            cx,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, window, cx| page.new_folder(Some(id), window, cx)));
        let rename_item = item(
            self,
            3,
            "folder-rename",
            tr("Rename folder").into(),
            Some(icon::PEN),
            cx,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, window, cx| page.start_folder_rename(id, window, cx)));
        // Share with AI, or Stop sharing for a folder shared itself; a
        // folder shared by one it sits in says so instead.
        let mark = ai_share::folder_mark(self.library.read(cx), id);
        let share_item = platform::HAS_AI_APPS.then(|| match mark {
            Some(ai_share::Shared::Through(through)) => super::row_menu::menu_text(
                trf!(
                    "Shared with AI through \u{201c}{through}\u{201d}",
                    through = through
                ),
                "folder-shared-through",
                theme,
            ),
            mark => {
                let shared = mark.is_some();
                let (key, label) = if shared {
                    ("folder-unshare", tr("Stop sharing with AI"))
                } else {
                    ("folder-share", tr("Share with AI"))
                };
                item(self, 5, key, label.into(), Some(icon::AI), cx)
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                        let by_key = matches!(event, ClickEvent::Keyboard(_));
                        page.close_popover(by_key, window, cx);
                        page.set_shared(id, !shared, cx);
                    }))
                    .into_any_element()
            }
        });
        // Delete takes the folder and all it holds to the Trash, once the
        // question over the tree says how many notes go with it.
        let delete_item = item(
            self,
            4,
            "folder-delete",
            tr("Delete folder\u{2026}").to_owned(),
            Some(icon::TRASH),
            cx,
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
            let by_key = matches!(event, ClickEvent::Keyboard(_));
            page.close_popover(by_key, window, cx);
            page.delete_rows(vec![Pick::Folder(id)], window, cx);
        }));
        div()
            .id("folder-menu")
            .role(Role::Menu)
            .aria_label(trf!("{name} menu", name = name))
            .flex()
            .flex_col()
            .w(px(230.))
            .child(
                crate::context_menu::menu_caption(
                    trf!(
                        "{name} \u{b7} {count}",
                        name = name,
                        count = notes_word(count)
                    ),
                    theme,
                )
                .truncate(),
            )
            .child(page_item)
            .child(space_item)
            .child(folder_item)
            .child(super::row_menu::menu_rule(theme))
            .child(rename_item)
            .children(share_item)
            .child(super::row_menu::menu_rule(theme))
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
        // The design's count: the notes listed. The folders show as rows.
        let _ = folders;
        let summary = notes_word(notes);
        let any_open = !self.workspace.read(cx).tree().open.is_empty();
        let new_folder = {
            let handle = self.controls.handle(Control::NewFolder, cx);
            icon_button(
                "tree-new-folder",
                crate::editor::icons::menu::FOLDER_PLUS,
                tr("New folder"),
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
                crate::editor::icons::menu::COLLAPSE,
                tr("Collapse all folders"),
                &handle,
                theme,
            )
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
            .gap(px(2.))
            .h(px(28.))
            .pl(px(8.))
            .pr(px(2.))
            .mx(px(ROW_INSET))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(crate::ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(summary)
                    .child(probe("tree-head", 0)),
            )
            .child(new_folder)
            .children(collapse)
            .child(sort);
        div()
            .flex_none()
            .pt(px(6.))
            .pb(px(2.))
            .child(head)
            .into_any_element()
    }

    /// The Starred row at the top of the bar's list: how many listed notes
    /// are starred, and a click that shows only those, or all again. It is
    /// the filter's Starred toggle (toggle 2), moved out of the panel.
    pub(super) fn starred_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.places.on == Some(super::Quick::Starred);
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
        let ring = theme.focus_ring();
        let line = bar_row(
            div()
                .id("filter-favorites")
                .flex_1()
                .track_focus(&handle)
                .role(Role::CheckBox)
                .aria_label(tr("Starred"))
                .aria_toggled(if on { Toggled::True } else { Toggled::False }),
            on,
            theme,
        )
        .focus_visible(move |s| s.shadow(ring.clone()))
        .child(probe("filter-toggle", 2))
        .child(row_icon(crate::editor::icons::menu::STAR, on, theme))
        .child(div().flex_1().min_w_0().truncate().child(tr("Starred")))
        // The design shows no count; with no starred note it dims.
        .when(count == 0 && !on, |line| line.text_color(theme.ink_3))
        .on_click(cx.listener(|page, _, _, cx| {
            page.quick_view(super::Quick::Starred, cx);
            page.clear_notice(cx);
            page.popover = None;
            cx.notify();
        }));
        // Scratch, the place quick notes land, under Starred, with how many
        // it holds, so they keep out of the tree. It shows while it holds
        // any, or while it shows.
        let scratch = {
            let on = self.places.on == Some(super::Quick::Scratch);
            let count = self.scratch_count(self.library.read(cx));
            (count > 0 || on).then(|| {
                bar_row(
                    crate::keys::tab_stop(
                        div().id("notes-scratch"),
                        Role::CheckBox,
                        tr("Scratch"),
                        theme,
                    )
                    .aria_label(trf!("Scratch, {notes}", notes = notes_word(count)))
                    .aria_toggled(if on {
                        Toggled::True
                    } else {
                        Toggled::False
                    }),
                    on,
                    theme,
                )
                .child(row_icon(crate::editor::icons::menu::PEN, on, theme))
                .child(div().flex_1().min_w_0().truncate().child(tr("Scratch")))
                .child(row_count(count, theme))
                .child(probe("notes-scratch", 0))
                .tooltip(|_, cx| {
                    cx.new(|_| IconTip(tr("Quick notes not filed in a folder yet")))
                        .into()
                })
                .on_click(cx.listener(|page, _, _, cx| page.quick_view(super::Quick::Scratch, cx)))
            })
        };
        // AI, the folder AI apps keep their notes in, as a tree of its own.
        // A note or folder dropped on it moves into that folder.
        let ai = self.ai_tag.is_some().then(|| {
            let on = self.ai_only();
            let root = self.ai_root.filter(|_| !on);
            bar_row(
                crate::keys::tab_stop(div().id("managed-notes"), Role::CheckBox, "AI", theme)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .flex_1(),
                on,
                theme,
            )
            .child(row_icon(crate::editor::icons::menu::AI, on, theme))
            .child(div().flex_1().min_w_0().truncate().child("AI"))
            .child(probe("notes-ai", 0))
            .tooltip(|_, cx| {
                cx.new(|_| IconTip(tr("The AI folder. AI apps can see everything in it.")))
                    .into()
            })
            .when_some(root, |row, root| {
                row.on_drop(cx.listener(move |page, drag: &NoteDrag, window, cx| {
                    if let Tab::Note(id) = drag.tab {
                        page.drop_on(Pick::Note(id), Some(root), drag.from_row, window, cx);
                    }
                }))
                .on_drop(cx.listener(
                    move |page, drag: &FolderDrag, window, cx| {
                        page.drop_on(Pick::Folder(drag.id), Some(root), true, window, cx);
                    },
                ))
            })
            .on_click(cx.listener(|page, _, _, cx| page.quick_view(super::Quick::Ai, cx)))
        });
        let row = div()
            .flex_none()
            .px(px(ROW_INSET))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(line)
                    .children(ai),
            )
            .children(scratch);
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
                    page.drop_on(Pick::Note(id), page.bar_root(), true, window, cx);
                }
            }))
            .on_drop(cx.listener(|page, drag: &FolderDrag, window, cx| {
                page.drop_on(Pick::Folder(drag.id), page.bar_root(), true, window, cx);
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
            // The AI entry's tree starts inside the AI folder, whose own
            // folders show at its top; the main tree, while that folder is
            // AI apps' home, leaves it out.
            let (root, ai) = (self.bar_root(), self.ai_only());
            let mut folders: Vec<(FolderId, Option<FolderId>, String)> = library
                .folders()
                .filter(|f| match (ai, root) {
                    (true, Some(root)) => f.id() != root && library.folder_within(f.id(), root),
                    (true, None) => false,
                    (false, _) => !self.hidden_in_main(Some(f.id()), library),
                })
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
        let head = self.with_move_row(head, theme, cx);
        let hits = self.text_hits(ids, self.library.read(cx));
        if empty.is_some() && (filtered || folders.is_empty()) && hits.is_empty() {
            self.bar_results = Rc::from([]);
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
        self.bar_results = lines
            .iter()
            .enumerate()
            .filter_map(|(ix, line)| match line {
                Line::Tree(Row::Note { id, .. }) => Some((BarHit::Note(*id), ix)),
                Line::Hit(HitRow::Name(at)) => {
                    hits.get(*at).map(|hit| (BarHit::Text(hit.space), ix))
                }
                _ => None,
            })
            .collect();
        let list = uniform_list(
            "notes-tree",
            lines.len(),
            cx.processor(move |page, range: std::ops::Range<usize>, window, cx| {
                let theme = *cx.global::<Theme>();
                let first = range.start;
                page.tree_drawn = range.clone();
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
                        }) => {
                            page.folder_row(first + k, id, depth, open, count, &theme, window, cx)
                        }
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
        );
        let handle = self.tree_scroll.0.borrow().base_handle.clone();
        let list = crate::scrollbar::over(list, handle, self.list_bar.clone());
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
        window: &Window,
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
                .font_weight(crate::ui::MEDIUM)
                .text_color(theme.ink)
                .child(name.clone())
                .into_any_element(),
        };
        // The folder's `...`, which opens its menu as a right-click does. At
        // rest the folder shows its note count in its place; the `...`
        // shows under the pointer, with the keys and while its menu is open.
        let more_keys = keys.contains_focused(window, cx);
        let more = {
            let ink = theme.ink;
            let shown = menu_open || more_keys;
            let ring = theme.focus_ring();
            div()
                .id(SharedString::from(format!("folder-more-{id}")))
                .track_focus(&self.controls.handle(Control::FolderMore(id), cx))
                .role(Role::Button)
                .aria_label(trf!("{name} folder options", name = name))
                .focus_visible(move |s| s.shadow(ring.clone()))
                .aria_expanded(menu_open)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(crate::ui::H_SM))
                .rounded(px(crate::ui::R2))
                .text_color(if shown {
                    theme.ink_3
                } else {
                    gpui::transparent_black()
                })
                .group_hover(FOLDER_GROUP, |s| s.text_color(theme.ink_3))
                .hover(move |s| s.bg(hover).text_color(ink))
                .when(menu_open, |more| more.bg(theme.press).text_color(ink))
                .child(crate::ui::glyph(
                    crate::editor::icons::menu::MORE,
                    crate::ui::ICON,
                ))
                .child(probe("folder-more", ix))
                .capture_any_mouse_down(cx.listener(move |page, _, _, _| {
                    page.pressed_open =
                        matches!(page.popover, Some(Popover::FolderMenu(at)) if at == id);
                }))
                .cursor_pointer()
                .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let shut = !page.pressed_open || matches!(event, ClickEvent::Keyboard(_));
                    // On one of several picks, the menu for them all.
                    if shut && !page.right_click_picks(Pick::Folder(id), window, cx) {
                        page.open_folder_menu(id, window, cx);
                    }
                }))
        };
        let tally = (!(menu_open || more_keys)).then(|| {
            // An id, so GPUI keeps the state its group hover needs.
            div()
                .id("folder-count")
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(crate::ui::H_SM + 2.))
                .flex()
                .items_center()
                .text_size(px(crate::ui::TEXT_SM))
                .text_color(theme.ink_3)
                .group_hover(FOLDER_GROUP, |s| s.text_color(gpui::transparent_black()))
                .child(count.to_string())
        });
        // Inside the AI view everything is shared by being there, so the
        // mark would say nothing; the main tree and Find keep it.
        let shared = match self.ai_only() {
            true => None,
            false => ai_share::shown_folder_mark(self.library.read(cx), id),
        };
        // A closed folder that hides the open note says so by its glyph,
        // in the accent, and its tooltip.
        let holds_open = self.hidden_open == Some(id);
        let notes = notes_word(count);
        let label = match (&shared, holds_open) {
            (Some(_), false) => trf!(
                "{name}, {notes}, shared with AI apps",
                name = name,
                notes = notes
            ),
            (Some(_), true) => trf!(
                "{name}, {notes}, shared with AI apps, holds the open note",
                name = name,
                notes = notes
            ),
            (None, false) => trf!("{name}, {notes}", name = name, notes = notes),
            (None, true) => trf!(
                "{name}, {notes}, holds the open note",
                name = name,
                notes = notes
            ),
        };
        let pick = Pick::Folder(id);
        let picked = self.picks.contains(pick);
        let pressed = self.pressed_row == Some(pick);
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
        .group(FOLDER_GROUP)
        .relative()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(TREE_ROW))
        .pl(px(4. + depth as f32 * INDENT))
        .pr(px(4.))
        .rounded(px(crate::ui::R2))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(crate::ui::TEXT))
        .cursor_pointer()
        .when(menu_open || pressed, |line| line.bg(theme.press))
        .when(flash && !menu_open, |line| line.bg(accent_soft))
        .when(picked, |line| line.bg(theme.selection))
        // A lit row keeps its colour under the pointer, so a click that
        // picks or presses it shows at once, not once the pointer leaves.
        .when(!(menu_open || pressed || picked), |line| {
            line.hover(move |s| s.bg(hover))
        })
        // Its hover card: its path and how many notes it holds, and that
        // it holds the open note when it hides it.
        .when(renaming.is_none(), |line| {
            let path = self.library.read(cx).folder_path(id).replace('/', " / ");
            let mut card = HoverCard::new(name.clone(), trf!("Folder \u{b7} {path}", path = path));
            card.foot = Some(if holds_open {
                trf!("{notes}, with the open note", notes = notes_word(count))
            } else {
                notes_word(count)
            });
            card.on(line)
        })
        .child(probe("tree-folder", ix))
        .when(picked, |line| line.child(probe("tree-picked", ix)))
        .when(holds_open, |line| line.child(probe("tree-holds-open", ix)))
        // The design's folder: its chevron, its folder icon, its name and
        // its note count. A closed folder that hides the open note says so
        // by its chevron and icon, in the accent's ink.
        .child(
            div()
                .flex_none()
                .mr(px(-4.))
                .text_color(if holds_open {
                    theme.accent_ink
                } else {
                    theme.ink_3
                })
                .child(crate::ui::glyph(
                    if open {
                        crate::editor::icons::menu::DOWN
                    } else {
                        crate::editor::icons::menu::RIGHT
                    },
                    crate::ui::ICON_SM,
                )),
        )
        .child(row_icon(
            crate::editor::icons::menu::FOLDER,
            holds_open,
            theme,
        ))
        .child(title)
        .children(mark)
        .when(renaming.is_none(), |line| line.children(tally).child(more))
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
            .px(px(ROW_INSET))
            .children(guides(depth, theme))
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
                        } else {
                            page.press_row(pick, event, cx);
                        }
                    },
                ))
            })
            // The lit press goes with the release, wherever it comes.
            .when(self.pressed_row == Some(pick), |row| {
                row.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|page, _, _, cx| page.release_row(cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|page, _, _, cx| page.release_row(cx)),
                )
            })
            // With nothing picked, the row with the keys goes.
            .on_action(cx.listener(move |page, _: &TrashPicked, window, cx| {
                if page.popover.is_none() && page.share_ask.is_none() {
                    page.delete_picks(window, cx);
                }
            }))
            .on_action(cx.listener(move |page, _: &TogglePick, _, cx| {
                page.picks.toggle(pick);
                cx.notify();
            }))
            // `Shift+F10` opens the menu a right-click does.
            .on_action(cx.listener(move |page, _: &tags::RowMenu, window, cx| {
                if page.right_click_picks(pick, window, cx) {
                    return;
                }
                match pick {
                    Pick::Note(id) => page.open_row_menu(id, window, cx),
                    Pick::Folder(id) => page.open_folder_menu(id, window, cx),
                }
            }))
            // `F2` renames the row in place.
            .on_action(cx.listener(move |page, _: &super::RenameNote, window, cx| {
                page.rename_row(pick, window, cx);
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
        let scope = ai_share::bar_scope(&self.library, cx);
        let library = self.library.read(cx);
        let Some(space) = library.space(id) else {
            return div().h(px(TREE_ROW)).into_any_element();
        };
        let row = super::RowData::read(space, library, &self.filter.tags);
        let folder = library.space_folder(id);
        // What the row can't show, in its hover card.
        let card = {
            let kind = layout_label(row.layout);
            let place = match folder {
                Some(folder) => trf!(
                    "{kind} \u{b7} {path}",
                    kind = kind,
                    path = library.folder_path(folder).replace('/', " / ")
                ),
                None => kind.to_owned(),
            };
            let mut card = HoverCard::new(row.title.clone(), place);
            card.tags = row.tags.clone();
            card.preview = hover_card::preview(library.document(id), &row.title);
            card.foot = Some(hover_card::edited(
                space.updated_at(),
                crate::clock::Clock::now(cx),
            ));
            card
        };
        let open = (library.ui().open_space() == Some(id) && library.ui().page() == Page::Spaces)
            || self.pressed_row == Some(Pick::Note(id));
        let flash = self.flash.contains(&id);
        let kind = layout_label(row.layout);
        // The ✦ shows only while AI apps can reach the notes at all, and
        // not in the AI view, where every row is shared.
        let shared = (self.ai_tag.is_some() && !self.ai_only())
            .then(|| ai_share::note_mark(library, id, &scope))
            .flatten();
        let name = match shared {
            Some(_) => trf!(
                "{title}, {kind}, shared with AI apps",
                title = row.title,
                kind = kind
            ),
            None => trf!("{title}, {kind}", title = row.title, kind = kind),
        };
        let mark = shared
            .map(|shared| ai_share::mark(format!("tree-note-ai-{id}").into(), &shared, theme));
        let pick = Pick::Note(id);
        let picked = self.picks.contains(pick);
        let drag_name = self.drag_name(pick, row.title.clone());
        let pick_popup = self.pick_popup(pick, 24. + depth as f32 * INDENT, theme, cx);
        let keys = self.row_keys(id, cx);
        let renaming = self.row_rename_field(id);
        let title: AnyElement =
            match renaming.clone() {
                // The name in place, as a field; a press beside it keeps it.
                Some(field) => div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(field)
                    .child(probe("note-rename", 0))
                    .child(probe("row-rename-field", ix))
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(move |page, _, window, cx| {
                        page.end_row_rename(id, true, window, cx)
                    }))
                    .into_any_element(),
                None => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(row.title)
                    .into_any_element(),
            };
        let (hover, accent, accent_soft) = (theme.hover, theme.accent, theme.accent_soft);
        let searching = self.searching;
        let searched = self.lit_result() == Some(BarHit::Note(id));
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
            .gap(px(8.))
            .h(px(TREE_ROW))
            .pl(px(8. + depth as f32 * INDENT))
            .pr(px(4.))
            .rounded(px(crate::ui::R2))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(crate::ui::TEXT))
            .text_color(theme.ink)
            .when(open, |line| {
                line.bg(theme.accent_soft).font_weight(crate::ui::SEMIBOLD)
            })
            .when(flash && !open, |line| line.bg(accent_soft))
            .when(picked, |line| line.bg(theme.selection))
            // A lit row keeps its colour under the pointer, so a click that
            // picks or opens it shows at once, not once the pointer leaves.
            // While the search holds the keys, its lit result is the one
            // fill, which the pointer moves as it passes.
            .when(!(open || picked) && !searching, |line| {
                line.hover(move |s| s.bg(hover))
            })
            .when(searched && !(open || picked), |line| line.bg(hover))
            // On the open or a picked row, which keep their own fill, an
            // edge in the accent marks the lit result.
            .when(searched && (open || picked), |line| {
                line.border_color(accent)
            })
            .when(searching, |line| {
                line.on_mouse_move(
                    cx.listener(move |page, _, _, cx| page.point_at_result(BarHit::Note(id), cx)),
                )
            })
            .child(row_icon(super::layout_icon(row.layout), open, theme))
            .child(title)
            .children(mark)
            .when(renaming.is_none(), |line| {
                line.child(self.row_more(ix, id, theme, window, cx))
            })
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
        let line = if renaming.is_some() {
            line
        } else {
            {
                let line = card.on(line);
                let workspace = self.workspace.downgrade();
                let drag = NoteDrag {
                    tab: Tab::Note(id),
                    name: drag_name,
                    from_row: true,
                };
                line.on_mouse_down(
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
            .px(px(ROW_INSET))
            .children(guides(depth, theme))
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
