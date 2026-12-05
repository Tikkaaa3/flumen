//! A row's menu in the notes bar, which renames, stars, tags, exports, or
//! trashes a note without opening it. A right-click on the row opens it,
//! and so do the row's `...`, by a click, `Enter`, or `Shift+F10`. The
//! `...` shows while the pointer is over the row and while it has the keys.
//! A tab's right-click menu acts on its note through `NoteMenu`.

use flumen_model::{Review, Space, SpaceId};
use gpui::{
    Action, Anchor, AnyElement, App, ClickEvent, Context, Entity, EntityInputHandler, Focusable,
    MouseButton, Role, SharedString, Window, div, prelude::*, px,
};

use super::SpacesPage;
use super::tags::{Control, PickerFrom, Popover, ROW_MORE, RowMenu, menu_item, typed_probe};
use crate::picker::popup_frame_keyed;
use crate::platform::{CAPTION_FONT, GLYPH_MORE};
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// The group each row of the list is, so its `...` shows on its hover.
pub(super) const ROW_GROUP: &str = "space-row";

/// An item of a note's menu, in the bar or on its tab.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum NoteItem {
    Rename,
    Star,
    Tags,
    /// **Export...**: the save dialog, with the note's formats in its list.
    Export,
    /// A note page's outline at its right edge, opened or closed.
    Outline,
    /// The note's earlier versions, beside it.
    History,
    Trash,
    /// Opens the note beside the one you work in.
    Beside,
    /// Closes the pane that shows the note, while split. Its tab stays.
    ClosePane,
    /// Reviews the note's due cards (or all if none are due).
    Study,
    /// Reviews all cards in the note regardless of FSRS due state.
    StudyAll,
    /// A linked PDF's **Keep a copy in Flumen**.
    KeepCopy,
    /// The task picker that links the note to a task.
    Link,
    /// A PDF's **Save to file**, which writes its marks into the file.
    Save,
    /// A PDF's **Save a copy**.
    SaveCopy,
    /// A PDF's file in Explorer, or a picker for where it went.
    Locate,
    /// Windows' **Open with** for a PDF's file.
    OpenWith,
    /// A tab's **Show in notes bar**, which opens the folders down to the
    /// note and picks its row.
    ShowInBar,
    /// The panel under the note's details line: when it was made and
    /// edited, its other names, and its own details.
    Details,
    /// Turns the note's folded question and answer callouts into
    /// flashcards, as one undo step.
    MakeCards,
    /// The keys sheet, as `Ctrl+/` and `F1` open it.
    Keys,
}

/// A tab's menu picked `item` for `space`. The shell hands it to the notes
/// bar, which owns what the items do.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct NoteMenu {
    pub space: SpaceId,
    pub item: NoteItem,
}

impl NoteItem {
    /// The row menu's items, in its order.
    pub(super) const ROW: [NoteItem; 7] = [
        NoteItem::Rename,
        NoteItem::Star,
        NoteItem::Tags,
        NoteItem::Export,
        NoteItem::KeepCopy,
        NoteItem::Beside,
        NoteItem::Trash,
    ];

    pub fn label(self, starred: bool) -> &'static str {
        match self {
            NoteItem::Rename => "Rename",
            NoteItem::Star if starred => "Unstar",
            NoteItem::Star => "Star",
            NoteItem::Tags => "Tags\u{2026}",
            NoteItem::Export => "Export\u{2026}",
            NoteItem::Outline => "Outline",
            NoteItem::History => "History\u{2026}",
            NoteItem::Trash => "Move to Trash",
            NoteItem::Beside => "Open beside",
            NoteItem::ClosePane => "Close this pane",
            NoteItem::Study => "Study cards",
            NoteItem::StudyAll => "Study all cards",
            NoteItem::KeepCopy => "Keep a copy in Flumen",
            NoteItem::Link => "Link to a task\u{2026}",
            NoteItem::Save => "Save to file",
            NoteItem::SaveCopy => "Save a copy\u{2026}",
            NoteItem::Locate => "Locate",
            NoteItem::OpenWith => "Open with\u{2026}",
            NoteItem::ShowInBar => "Show in notes bar",
            NoteItem::Details => "Note details",
            NoteItem::MakeCards => "Make cards from callouts",
            NoteItem::Keys => "Keyboard shortcuts",
        }
    }

    /// How the report names it.
    pub(super) fn key(self, starred: bool) -> &'static str {
        match self {
            NoteItem::Rename => "rename",
            NoteItem::Star if starred => "unstar",
            NoteItem::Star => "star",
            NoteItem::Tags => "tags",
            NoteItem::Export => "export",
            NoteItem::Outline => "outline",
            NoteItem::History => "history",
            NoteItem::Trash => "trash",
            NoteItem::Beside => "beside",
            NoteItem::ClosePane => "close-pane",
            NoteItem::Study => "study",
            NoteItem::StudyAll => "study-all",
            NoteItem::KeepCopy => "keep-copy",
            NoteItem::Link => "link",
            NoteItem::Save => "save",
            NoteItem::SaveCopy => "save-copy",
            NoteItem::Locate => "locate",
            NoteItem::OpenWith => "open-with",
            NoteItem::ShowInBar => "show-in-bar",
            NoteItem::Details => "details",
            NoteItem::MakeCards => "make-cards",
            NoteItem::Keys => "keys",
        }
    }

    fn probe(self) -> &'static str {
        match self {
            NoteItem::Rename => "row-menu-rename",
            NoteItem::Star => "row-menu-star",
            NoteItem::Tags => "row-menu-tags",
            NoteItem::Export => "row-menu-export",
            NoteItem::Outline => "row-menu-outline",
            NoteItem::History => "row-menu-history",
            NoteItem::Trash => "row-menu-trash",
            NoteItem::Beside => "row-menu-beside",
            NoteItem::ClosePane => "row-menu-close-pane",
            NoteItem::Study => "row-menu-study",
            NoteItem::StudyAll => "row-menu-study-all",
            NoteItem::KeepCopy => "row-menu-keep-copy",
            NoteItem::Link => "row-menu-link",
            NoteItem::Save => "row-menu-save",
            NoteItem::SaveCopy => "row-menu-save-copy",
            NoteItem::Locate => "row-menu-locate",
            NoteItem::OpenWith => "row-menu-open-with",
            NoteItem::ShowInBar => "row-menu-show-in-bar",
            NoteItem::Details => "row-menu-details",
            NoteItem::MakeCards => "row-menu-make-cards",
            NoteItem::Keys => "row-menu-keys",
        }
    }
}

/// A line of a note's menu: an item, a line of text it shows, or a rule
/// between two groups.
pub(super) enum MenuLine {
    Item(NoteItem, &'static str),
    Text(String, &'static str),
    Rule,
}

/// A line of muted text in a menu, such as a note's word count, which does
/// nothing when pressed.
pub(super) fn menu_text(text: String, probe_name: &'static str, theme: &Theme) -> AnyElement {
    div()
        .relative()
        .px(px(8.))
        .py(px(4.))
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(probe(probe_name, 0))
        .child(text)
        .into_any_element()
}

/// The thin rule between two groups of a menu.
pub(super) fn menu_rule(theme: &Theme) -> AnyElement {
    div()
        .flex_none()
        .h(px(1.))
        .mx(px(6.))
        .my(px(3.))
        .bg(theme.border)
        .into_any_element()
}

impl SpacesPage {
    /// The field standing in for row `id`'s title while it is renamed.
    pub(super) fn row_rename_field(&self, id: SpaceId) -> Option<Entity<TextField>> {
        match &self.popover {
            Some(Popover::RowRename { space, field, .. }) if *space == id => Some(field.clone()),
            _ => None,
        }
    }

    /// Whether row `space` drew in the last frame and is still listed, so
    /// that its `...` can take the keys.
    pub(super) fn row_shows(&self, space: SpaceId, cx: &App) -> bool {
        let library = self.library.read(cx);
        self.drawn.contains(&space) && self.listed(library).contains(&space)
    }

    /// Hands the keys to the list when a row's popover or `...` holds
    /// them and the row didn't draw, as when it scrolled out of view or
    /// left the list.
    pub(super) fn leave_undrawn_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.popover.as_ref().and_then(Popover::row) {
            if !self.drawn.contains(&row) {
                self.close_popover(true, window, cx);
            }
        } else if let Some(Control::RowMore(row)) = self.controls.focused(window)
            && !self.drawn.contains(&row)
        {
            window.focus(&self.list_focus, cx);
        }
    }

    /// The `...` at the end of row `ix`, with the row's menu or tag picker
    /// under it while one is open.
    pub(super) fn row_more(
        &mut self,
        ix: usize,
        id: SpaceId,
        starred: bool,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = self.controls.handle(Control::RowMore(id), cx);
        let keys = handle.is_focused(window);
        let open = self.popover.as_ref().and_then(Popover::row) == Some(id);
        let picker = self
            .popover
            .as_ref()
            .and_then(Popover::row_picker)
            .filter(|_| open)
            .cloned();
        let typed = picker.as_ref().map(|picker| typed_probe(picker, cx));
        let body = match (&self.popover, picker) {
            (_, Some(picker)) => Some((0usize, picker.into_any_element())),
            (Some(Popover::RowMenu(at)), None) if *at == id => {
                Some((1usize, self.row_menu(id, starred, theme, cx)))
            }
            _ => None,
        };
        let popup = body.map(|(kind_key, body)| {
            div()
                .absolute()
                .top_full()
                .right_0()
                .child(popup_frame_keyed(
                    ("row-popup-enter", kind_key),
                    body,
                    Anchor::TopRight,
                    theme,
                    cx,
                    |page, window, cx| page.close_popover(false, window, cx),
                ))
        });
        let (hover, accent, muted) = (theme.hover, theme.accent, theme.muted);
        let more =
            div()
                .id(SharedString::from(format!("row-more-{id}")))
                .track_focus(&handle)
                .role(Role::Button)
                .aria_label("More")
                .aria_expanded(open)
                .key_context(ROW_MORE)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui::transparent_black())
                .font_family(CAPTION_FONT)
                .text_size(px(14.))
                .text_color(gpui::transparent_black())
                .hover(move |s| s.bg(hover))
                .group_hover(ROW_GROUP, move |s| s.text_color(muted))
                .focus_visible(move |s| s.border_color(accent).text_color(muted))
                .when(open, |more| more.bg(theme.selected).text_color(muted))
                .child(GLYPH_MORE)
                .child(probe("row-more", ix))
                .when(keys, |more| more.child(probe("row-more-keys", ix)))
                .capture_any_mouse_down(cx.listener(move |page, _, _, _| {
                    page.pressed_open = page.popover.as_ref().and_then(Popover::row) == Some(id);
                }))
                .cursor_pointer()
                .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if page.pressed_open && !matches!(event, ClickEvent::Keyboard(_)) {
                        return;
                    }
                    page.open_row_menu(id, window, cx);
                }))
                .on_action(cx.listener(move |page, _: &RowMenu, window, cx| {
                    page.open_row_menu(id, window, cx)
                }));
        div()
            .relative()
            .flex_none()
            .child(more)
            .children(typed)
            .children(popup)
            .into_any_element()
    }

    pub(super) fn open_row_menu(
        &mut self,
        id: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popover = Some(Popover::RowMenu(id));
        self.clear_notice(cx);
        self.controls
            .focus(Control::RowItem(NoteItem::Rename), window, cx);
        cx.notify();
    }

    fn row_menu(
        &mut self,
        id: SpaceId,
        starred: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let library = self.library.read(cx);
        // A PDF has no Export, and only a linked one can keep a copy.
        let pdf = library.pdf(id).map(|pdf| pdf.is_kept());
        // The note's own items, Export unless it is a PDF, and apart from
        // them the Trash.
        let item = |item: NoteItem| MenuLine::Item(item, item.probe());
        let mut rows: Vec<MenuLine> = [NoteItem::Rename, NoteItem::Star, NoteItem::Tags]
            .map(item)
            .into();
        if pdf.is_none() {
            rows.push(item(NoteItem::Export));
        }
        rows.push(item(NoteItem::History));
        if pdf == Some(false) {
            rows.push(item(NoteItem::KeepCopy));
        }
        rows.extend([
            item(NoteItem::Beside),
            MenuLine::Rule,
            item(NoteItem::Trash),
        ]);
        let items: Vec<AnyElement> = rows
            .into_iter()
            .map(|row| match row {
                MenuLine::Rule => menu_rule(theme),
                MenuLine::Text(text, probe_name) => menu_text(text, probe_name, theme),
                MenuLine::Item(item, probe_name) => {
                    let handle = self.controls.handle(Control::RowItem(item), cx);
                    let label = item.label(starred);
                    menu_item(probe_name, label, &handle, theme)
                        .child(probe(probe_name, 0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                            let by_key = matches!(event, ClickEvent::Keyboard(_));
                            page.pick_row_item(id, item, by_key, window, cx)
                        }))
                        .into_any_element()
                }
            })
            .collect();
        div()
            .id("row-menu")
            .role(Role::Menu)
            .aria_label("Note")
            .flex()
            .flex_col()
            .w(px(190.))
            .gap(px(2.))
            .children(items)
            .into_any_element()
    }

    fn pick_row_item(
        &mut self,
        id: SpaceId,
        item: NoteItem,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            NoteItem::Rename => self.start_row_rename(id, window, cx),
            NoteItem::Star => {
                let starred = self
                    .library
                    .read(cx)
                    .space(id)
                    .is_some_and(Space::is_favorite);
                self.edit(cx, |library, _| {
                    let _ = library.set_favorite(id, !starred);
                });
                self.close_popover(by_key, window, cx);
            }
            NoteItem::Tags => {
                self.popover = None;
                self.open_tag_picker(id, PickerFrom::Row, window, cx);
            }
            NoteItem::Export => {
                self.close_popover(by_key, window, cx);
                self.start_note_export(id, window, cx);
            }
            NoteItem::Outline => {
                self.close_popover(by_key, window, cx);
                self.pick_note_item(id, item, window, cx);
            }
            NoteItem::Trash => {
                self.trash_with_undo(id, cx);
                self.close_popover(by_key, window, cx);
            }
            NoteItem::Beside => {
                self.popover = None;
                self.workspace
                    .update(cx, |workspace, cx| workspace.open_beside(id, window, cx));
            }
            NoteItem::ClosePane => {
                self.popover = None;
                self.workspace
                    .update(cx, |workspace, cx| workspace.close_pane_of(id, window, cx));
            }
            NoteItem::Study => self.study(id, window, cx),
            NoteItem::StudyAll => self.study_all(id, window, cx),
            NoteItem::KeepCopy => {
                crate::pdf::keep_copy(id, self.library.clone(), cx);
                self.close_popover(by_key, window, cx);
            }
            NoteItem::Link
            | NoteItem::History
            | NoteItem::Save
            | NoteItem::SaveCopy
            | NoteItem::Locate
            | NoteItem::OpenWith
            | NoteItem::ShowInBar
            | NoteItem::Details
            | NoteItem::MakeCards
            | NoteItem::Keys => {
                self.popover = None;
                self.pick_note_item(id, item, window, cx);
            }
        }
    }

    /// Moves a note to the Trash with Undo on the notice line, since note
    /// history keeps a note's text, not where it is.
    fn trash_with_undo(&mut self, id: SpaceId, cx: &mut Context<Self>) {
        let title = self
            .library
            .read(cx)
            .space(id)
            .filter(|space| space.is_active())
            .map(|space| super::display_title(space).to_string());
        self.edit(cx, |library, now| library.trash_space(id, now));
        if let Some(title) = title {
            let trashed = super::bar_pick::Trashed {
                notes: vec![id],
                folders: vec![],
            };
            self.offer_undo(
                format!("Moved \u{201c}{title}\u{201d} to the Trash."),
                super::bar_tree::TreeUndo::Trash(trashed),
                cx,
            );
        }
    }

    /// What a tab's menu picked for its note. An export says where the file
    /// went in the bar, which opens for it.
    pub fn pick_note_item(
        &mut self,
        id: SpaceId,
        item: NoteItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            NoteItem::Star => {
                let starred = self
                    .library
                    .read(cx)
                    .space(id)
                    .is_some_and(Space::is_favorite);
                self.edit(cx, |library, _| {
                    let _ = library.set_favorite(id, !starred);
                });
            }
            NoteItem::Export => {
                self.workspace
                    .update(cx, |workspace, cx| workspace.set_bar_open(true, cx));
                self.start_note_export(id, window, cx);
            }
            // The outline shows on the note, so the note shows first.
            NoteItem::Outline => {
                if self.library.read(cx).ui().open_space() != Some(id) {
                    self.edit(cx, |library, now| library.open_space(id, now));
                }
                crate::editor::toggle_outline(id, cx);
            }
            NoteItem::Trash => self.trash_with_undo(id, cx),
            NoteItem::Beside => self
                .workspace
                .update(cx, |workspace, cx| workspace.open_beside(id, window, cx)),
            NoteItem::ClosePane => self
                .workspace
                .update(cx, |workspace, cx| workspace.close_pane_of(id, window, cx)),
            NoteItem::Study => self.study(id, window, cx),
            NoteItem::StudyAll => self.study_all(id, window, cx),
            NoteItem::KeepCopy => match self.workspace.read(cx).pdf_view(id) {
                Some(view) => view.update(cx, |view, cx| view.keep_copy(cx)),
                None => crate::pdf::keep_copy(id, self.library.clone(), cx),
            },
            // The note shows, and its name turns into the rename field.
            NoteItem::Rename => {
                if self.library.read(cx).ui().open_space() == Some(id) {
                    self.start_note_rename(window, cx);
                } else {
                    self.edit(cx, |library, now| library.open_space(id, now));
                    cx.defer_in(window, |page, window, cx| {
                        page.start_note_rename(window, cx)
                    });
                }
            }
            NoteItem::Tags => {
                self.workspace
                    .update(cx, |workspace, cx| workspace.set_bar_open(true, cx));
                self.pick_row_item(id, item, false, window, cx);
            }
            NoteItem::Link => self.open_link_picker(id, false, window, cx),
            NoteItem::ShowInBar => self.show_in_bar(id, cx),
            // The note shows, with its details panel open under the line and
            // the keys in its first field. A note space's title chip opens.
            NoteItem::Details => {
                if self.library.read(cx).ui().open_space() != Some(id) {
                    self.edit(cx, |library, now| library.open_space(id, now));
                }
                self.canvas_head_open = true;
                self.open_details(id, true, window, cx);
            }
            NoteItem::Keys => window.dispatch_action(Box::new(crate::key_sheet::ToggleKeys), cx),
            NoteItem::MakeCards => self.edit(cx, |library, now| {
                library.edit(
                    id,
                    flumen_model::Selected::Nothing,
                    flumen_model::Edit::CardsFromCallouts,
                    now,
                );
            }),
            // The note shows, with its versions beside it.
            NoteItem::History => {
                self.edit(cx, |library, now| library.open_space(id, now));
                self.workspace
                    .update(cx, |workspace, cx| workspace.open_history(id, window, cx));
            }
            NoteItem::Save | NoteItem::SaveCopy | NoteItem::Locate | NoteItem::OpenWith => {
                let Some(view) = self.workspace.read(cx).pdf_view(id) else {
                    return;
                };
                view.update(cx, |view, cx| match item {
                    NoteItem::Save => view.save(false, window, cx),
                    NoteItem::SaveCopy => view.save_copy(window, cx),
                    NoteItem::Locate => view.locate_file(window, cx),
                    _ => view.open_with(cx),
                });
            }
        }
    }

    /// Opens the note and reviews its due cards (or all if none are due), once
    /// its document is in memory.
    fn study(&mut self, id: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = None;
        self.edit(cx, |library, now| library.open_space(id, now));
        let library = self.library.read(cx);
        let cards = library
            .document(id)
            .is_some_and(|doc| Review::cards(doc).next().is_some());
        // A session that keeps this note closed says why instead.
        if cards && library.ui().open_space() == Some(id) {
            self.start_review(id, window, cx);
        }
    }

    /// Opens the note and reviews ALL of its cards regardless of FSRS due date.
    fn study_all(&mut self, id: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = None;
        self.edit(cx, |library, now| library.open_space(id, now));
        let library = self.library.read(cx);
        let cards = library
            .document(id)
            .is_some_and(|doc| Review::cards(doc).next().is_some());
        if cards && library.ui().open_space() == Some(id) {
            self.start_review_all(id, window, cx);
        }
    }

    /// Puts a field in place of the row's title, holding the title, all
    /// of it selected so typing replaces it.
    fn start_row_rename(&mut self, space: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.library.read(cx).space(space).map(|space| {
            space
                .title()
                .map_or(String::new(), |t| t.as_str().to_owned())
        }) else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new("Untitled", cx).named("Note name").compact();
            field.set_text(&title, cx);
            field
        });
        field.update(cx, |field, cx| {
            let all = title.encode_utf16().count();
            field.set_selected_text_range(0..all, window, cx);
        });
        cx.subscribe_in(
            &field,
            window,
            move |page, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                page.edit(cx, |library, now| {
                    library.rename_space_typed(space, &text, now)
                });
                page.close_popover(true, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        let _blur = cx.on_blur(&field.focus_handle(cx), window, move |page, window, cx| {
            if matches!(page.popover, Some(Popover::RowRename { space: at, .. }) if at == space) {
                page.popover = None;
                cx.notify();
                if window.focused(cx).is_none() {
                    window.focus(&page.list_focus, cx);
                }
            }
        });
        window.focus(&field.focus_handle(cx), cx);
        self.clear_notice(cx);
        self.popover = Some(Popover::RowRename {
            space,
            field,
            _blur,
        });
        cx.notify();
    }

    /// The rename field in a row's title column, which a press anywhere
    /// else cancels.
    pub(super) fn row_rename(
        &self,
        field: Entity<TextField>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .relative()
            .w_full()
            .max_w(px(360.))
            .child(field)
            .child(probe("row-rename-field", 0))
            // Or the row would open its menu over the typed title.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(
                cx.listener(|page, _, window, cx| page.close_popover(false, window, cx)),
            )
            .into_any_element()
    }
}
