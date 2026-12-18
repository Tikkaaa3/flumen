//! A folder in the Trash: one quiet row for it and all it holds, over the
//! Trash's notes, with **Restore**, which brings the whole folder back where
//! it was, and **Delete for good**, which asks once on the row and then
//! deletes its notes together.

use crate::i18n::tr;
use flumen_model::FolderId;
use gpui::{AnyElement, Context, Role, SharedString, Window, div, prelude::*, px};

use super::bar_pick::count_words;
use super::bar_tree::IconTip;
use super::{Notice, SpacesPage, TRASH_ROW, TRASH_ROW_HEIGHT, TrashTip, days_left};
use crate::clock::Clock;
use crate::editor::icons::{Glyph, menu as glyphs};
use crate::keys;
use crate::platform;
use crate::replay::probe;
use crate::theme::Theme;

impl SpacesPage {
    /// The Trash's folder rows, or none when it holds no folder.
    pub(super) fn trash_folder_rows(
        &mut self,
        folders: &[FolderId],
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if folders.is_empty() {
            self.trash_folder_armed = None;
            return None;
        }
        if self
            .trash_folder_armed
            .is_some_and(|armed| !folders.contains(&armed))
        {
            self.trash_folder_armed = None;
        }
        let rows: Vec<AnyElement> = folders
            .iter()
            .enumerate()
            .map(|(ix, id)| self.trash_folder_row(ix, *id, theme, window, cx))
            .collect();
        Some(div().flex_none().children(rows).into_any_element())
    }

    fn trash_folder_row(
        &mut self,
        ix: usize,
        id: FolderId,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let library = self.library.read(cx);
        let held = library.trashed_folder(id);
        let folder = library.deleted_folder(id);
        let name: SharedString = folder
            .map(|f| f.name().to_owned())
            .unwrap_or_default()
            .into();
        let deleted = folder.and_then(|f| f.deleted_at());
        let place = folder
            .and_then(|f| f.parent())
            .filter(|parent| library.folder(*parent).is_some())
            .map(|parent| library.folder_path(parent).replace('/', " / "));
        let inner = held.folders.len() - 1;
        let what = match inner {
            0 => trf!(
                "Folder \u{b7} {things}",
                things = count_words(held.notes.len(), 0)
            ),
            _ => trf!(
                "Folder \u{b7} {things} in it",
                things = count_words(held.notes.len(), inner)
            ),
        };
        let today = Clock::today(cx);
        let left = deleted.map(|at| days_left(at, today));
        let tip = TrashTip {
            title: name.clone(),
            kind: what.clone().into(),
            place,
            deleted: deleted.map(platform::local_day),
            left,
        };
        let keys = self
            .folder_keys
            .entry(id)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let armed = self.trash_folder_armed == Some(id);
        let (hover, red, green) = (theme.hover, theme.danger, theme.ok);
        // The Trash rows' buttons: a stroke icon in the third ink, tinted
        // under the pointer, as a note's row in the Trash has them.
        let button = |key: SharedString, glyph: Glyph, label: &'static str, tint: gpui::Hsla| {
            keys::keep_keys_on_click(keys::tab_stop(div().id(key), Role::Button, label, theme))
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(crate::ui::H_SM))
                .rounded(px(crate::ui::R2))
                .text_color(theme.ink_3)
                .cursor_pointer()
                .hover(move |s| s.bg(tint.opacity(0.14)).text_color(tint))
                .tooltip(move |_, cx| cx.new(|_| IconTip(label)).into())
                .child(crate::ui::glyph(glyph, crate::ui::ICON_SM))
        };
        let restore = button(
            format!("trash-folder-restore-{id}").into(),
            glyphs::UNDO,
            tr("Restore"),
            green,
        )
        .child(probe("trash-folder-restore", ix))
        .on_click(cx.listener(move |page, _, _, cx| {
            cx.stop_propagation();
            page.restore_trash_folder(id, cx);
        }));
        let delete = button(
            format!("trash-folder-delete-{id}").into(),
            glyphs::TRASH,
            tr("Delete for good"),
            red,
        )
        .child(probe("trash-folder-delete", ix))
        .on_click(cx.listener(move |page, _, _, cx| {
            cx.stop_propagation();
            page.trash_folder_delete_click(id, cx);
        }));
        let shown = keys.contains_focused(window, cx) || armed;
        let line = self
            .row_stop(
                keys::tab_stop(
                    div().id(SharedString::from(format!("trash-folder-{id}"))),
                    Role::ListItem,
                    trf!("{name}, {what}", name = name, what = what),
                    theme,
                )
                .track_focus(&keys),
                cx,
            )
            .relative()
            .group(TRASH_ROW)
            .child(probe("trash-folder", ix))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(TRASH_ROW_HEIGHT))
            .w_full()
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(crate::ui::R2))
            .text_size(px(crate::ui::TEXT))
            .when(armed, |line| line.bg(red.opacity(0.1)))
            .when(!armed, |line| line.hover(move |s| s.bg(hover)))
            .child(super::bar_tree::row_icon(glyphs::FOLDER, false, theme))
            .child(
                div()
                    .id(SharedString::from(format!("trash-folder-title-{id}")))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if armed { red } else { theme.ink_2 })
                    .text_size(px(if armed {
                        crate::ui::TEXT_SM
                    } else {
                        crate::ui::TEXT
                    }))
                    .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                    .child(if armed {
                        SharedString::from(tr("Delete it and its notes for good?"))
                    } else {
                        name
                    }),
            )
            .child(
                div()
                    .absolute()
                    .right(px(4.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .opacity(if shown { 1. } else { 0. })
                    .group_hover(TRASH_ROW, |s| s.opacity(1.))
                    .child(
                        div().rounded(px(crate::ui::R2)).bg(theme.chrome).child(
                            div()
                                .flex()
                                .gap(px(2.))
                                .pl(px(6.))
                                .rounded(px(crate::ui::R2))
                                .bg(hover)
                                .child(restore)
                                .child(delete),
                        ),
                    ),
            );
        div().px(px(6.)).child(line).into_any_element()
    }

    /// Brings folder `id` back from the Trash with all it holds.
    fn restore_trash_folder(&mut self, id: FolderId, cx: &mut Context<Self>) {
        self.trash_folder_armed = None;
        let mut held = flumen_model::TrashedFolder::default();
        self.edit(cx, |library, now| {
            held = library.restore_trashed_folder(id, now)
        });
        let library = self.library.read(cx);
        let name = library
            .folder(id)
            .map(|f| f.name().to_owned())
            .unwrap_or_default();
        let things = count_words(held.notes.len(), 0);
        let text = match self.folder_place(library.folder(id).and_then(|f| f.parent()), cx) {
            Some(place) => trf!(
                "Restored \u{201c}{name}\u{201d} with {things} to {place}.",
                name = name,
                things = things,
                place = place
            ),
            None => trf!(
                "Restored \u{201c}{name}\u{201d} with {things} to the top level.",
                name = name,
                things = things
            ),
        };
        self.notice = Some(Notice::Brief(text));
        cx.notify();
    }

    /// A folder row's Delete for good: the first press asks on the row, the
    /// second deletes its notes for good.
    fn trash_folder_delete_click(&mut self, id: FolderId, cx: &mut Context<Self>) {
        if self.trash_folder_armed != Some(id) {
            self.trash_folder_armed = Some(id);
            self.delete_armed = None;
            self.empty_trash_armed = false;
            cx.notify();
            return;
        }
        self.trash_folder_armed = None;
        let now = Clock::now(cx);
        let purged = self.library.update(cx, |library, cx| {
            let purged = library.purge_trashed_folder(id, now);
            cx.notify();
            purged
        });
        for hash in purged.freed_pdfs {
            crate::pdf::remove_copy_file(hash, self.library.clone(), cx);
        }
        self.clean_unused_images(cx);
    }
}
