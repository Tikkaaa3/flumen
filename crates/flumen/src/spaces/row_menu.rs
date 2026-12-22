//! The one note menu. A row of the notes bar opens it by its `...` (a
//! click, `Enter`, or `Shift+F10`) or a right-click, and the `...` in a
//! note's corner (a PDF's too) opens the same items in the same order, as
//! the design has one menu for both: `note_menu_lines` lists them and
//! `note_menu` draws them, each with its icon. A tab's menu and the
//! palette act on a note through `NoteMenu`.

use crate::i18n::tr;
use flumen_model::{FolderId, Layout, Review, Space, SpaceId};
use gpui::{
    Action, Anchor, AnyElement, App, ClickEvent, Context, Role, SharedString, Window, div,
    prelude::*, px,
};

use super::SpacesPage;
use super::tags::{Control, PickerFrom, Popover, ROW_MORE, RowMenu, menu_item_icon, typed_probe};
use crate::editor::icons::{Glyph, menu as icon};
use crate::picker::{Dismissed, PickKey, PickRow, Picked, Picker, popup_frame_keyed};
use crate::replay::probe;
use crate::theme::Theme;

/// The group each row of the list is, so its `...` shows on its hover.
pub(super) const ROW_GROUP: &str = "space-row";

/// The note menu's width, which holds its longest item with its icon.
const NOTE_MENU_WIDTH: f32 = 236.;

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
    /// A note space's **Fit all**, which shows everything on it.
    FitAll,
    /// A note space's **Hide dot grid** or **Show dot grid**, for every
    /// note space, kept for the next launch as Settings' switch is.
    DotGrid,
    /// **Move to folder...**: a picker of the top level and every folder.
    MoveToFolder,
    /// **Note options** in a tab's menu: the note's own menu, at its
    /// corner.
    Options,
    /// A note page's **Add cover...**, a picker for the image above its
    /// title, and with a cover **Change cover...**, **Reposition** and
    /// **Remove cover**.
    AddCover,
    ChangeCover,
    RepositionCover,
    RemoveCover,
}

/// Where a note's menu opens: at a row of the notes bar, by its `...` or a
/// right-click, or at the `...` in the note's corner, a PDF's too. Both
/// show the same items in the same order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuFrom {
    Row,
    Corner,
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
    /// The note menu's items for a note page, in the design's order, as
    /// the report names them.
    pub(super) const ROW: [NoteItem; 14] = [
        NoteItem::Star,
        NoteItem::Rename,
        NoteItem::Tags,
        NoteItem::MoveToFolder,
        NoteItem::Link,
        NoteItem::Details,
        NoteItem::History,
        NoteItem::Outline,
        NoteItem::Study,
        NoteItem::Beside,
        NoteItem::ShowInBar,
        NoteItem::Export,
        NoteItem::Keys,
        NoteItem::Trash,
    ];

    /// The design's icon for the item.
    pub fn icon(self) -> Option<Glyph> {
        Some(match self {
            NoteItem::FitAll => icon::EXPAND,
            NoteItem::DotGrid => icon::DOTS,
            NoteItem::Star => icon::STAR,
            NoteItem::Rename => icon::PEN,
            NoteItem::Tags => icon::TAG,
            NoteItem::MoveToFolder => icon::FOLDER,
            NoteItem::Link => icon::TASKS,
            NoteItem::Details => icon::NOTE,
            NoteItem::History => icon::UNDO,
            NoteItem::KeepCopy | NoteItem::Save | NoteItem::SaveCopy | NoteItem::Export => {
                icon::FILE
            }
            NoteItem::Locate | NoteItem::OpenWith => icon::FOLDER,
            NoteItem::Outline => icon::LAYERS,
            NoteItem::Study | NoteItem::StudyAll => icon::STUDY,
            NoteItem::MakeCards => icon::FLASH,
            NoteItem::Beside => icon::SPLIT,
            NoteItem::ClosePane => icon::CLOSE,
            NoteItem::ShowInBar => icon::PANEL,
            NoteItem::Trash => icon::TRASH,
            NoteItem::Options => icon::MORE,
            NoteItem::AddCover | NoteItem::ChangeCover => icon::IMAGE,
            NoteItem::RepositionCover => icon::HAND,
            NoteItem::RemoveCover => icon::CLOSE,
            NoteItem::Keys => icon::KEYBOARD,
        })
    }

    pub fn label(self, starred: bool) -> &'static str {
        match self {
            NoteItem::Rename => tr("Rename"),
            NoteItem::Star if starred => tr("Unstar"),
            NoteItem::Star => tr("Star"),
            NoteItem::Tags => tr("Tags\u{2026}"),
            NoteItem::Export => tr("Export\u{2026}"),
            NoteItem::Outline => tr("Outline"),
            NoteItem::History => tr("History\u{2026}"),
            NoteItem::Trash => tr("Move to Trash"),
            NoteItem::Beside => tr("Open beside"),
            NoteItem::ClosePane => tr("Close this pane"),
            NoteItem::Study => tr("Study cards"),
            NoteItem::StudyAll => tr("Study all cards"),
            NoteItem::KeepCopy => tr("Keep a copy in Flumen"),
            NoteItem::Link => tr("Link to a task\u{2026}"),
            NoteItem::Save => tr("Save to file"),
            NoteItem::SaveCopy => tr("Save a copy\u{2026}"),
            NoteItem::Locate => tr("Locate"),
            NoteItem::OpenWith => tr("Open with\u{2026}"),
            NoteItem::ShowInBar => tr("Show in notes bar"),
            NoteItem::Details => tr("Note details"),
            NoteItem::MakeCards => tr("Make cards from callouts"),
            NoteItem::Keys => tr("Keyboard shortcuts"),
            NoteItem::FitAll => tr("Fit all"),
            NoteItem::DotGrid => tr("Dot grid"),
            NoteItem::MoveToFolder => tr("Move to folder\u{2026}"),
            NoteItem::Options => tr("Note options"),
            NoteItem::AddCover => tr("Add cover\u{2026}"),
            NoteItem::ChangeCover => tr("Change cover\u{2026}"),
            NoteItem::RepositionCover => tr("Reposition"),
            NoteItem::RemoveCover => tr("Remove cover"),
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
            NoteItem::FitAll => "fit-all",
            NoteItem::DotGrid => "dot-grid",
            NoteItem::MoveToFolder => "move",
            NoteItem::Options => "options",
            NoteItem::AddCover => "cover-add",
            NoteItem::ChangeCover => "cover-change",
            NoteItem::RepositionCover => "cover-reposition",
            NoteItem::RemoveCover => "cover-remove",
        }
    }

    /// The item's probe in the menu `from` opens: `row-menu-...` at a row,
    /// `note-menu-...` at the corner.
    pub(super) fn probe(self, from: MenuFrom) -> &'static str {
        let [row, corner] = match self {
            NoteItem::Rename => ["row-menu-rename", "note-menu-rename"],
            NoteItem::Star => ["row-menu-star", "note-menu-star"],
            NoteItem::Tags => ["row-menu-tags", "note-menu-tags"],
            NoteItem::Export => ["row-menu-export", "note-menu-export"],
            NoteItem::Outline => ["row-menu-outline", "note-menu-outline"],
            NoteItem::History => ["row-menu-history", "note-menu-history"],
            NoteItem::Trash => ["row-menu-trash", "note-menu-trash"],
            NoteItem::Beside => ["row-menu-beside", "note-menu-beside"],
            NoteItem::ClosePane => ["row-menu-close-pane", "note-menu-close-pane"],
            NoteItem::Study => ["row-menu-study", "note-menu-study"],
            NoteItem::StudyAll => ["row-menu-study-all", "note-menu-study-all"],
            NoteItem::KeepCopy => ["row-menu-keep-copy", "note-menu-keep-copy"],
            NoteItem::Link => ["row-menu-link", "note-menu-link"],
            NoteItem::Save => ["row-menu-save", "note-menu-save"],
            NoteItem::SaveCopy => ["row-menu-save-copy", "note-menu-save-copy"],
            NoteItem::Locate => ["row-menu-locate", "note-menu-locate"],
            NoteItem::OpenWith => ["row-menu-open-with", "note-menu-open-with"],
            NoteItem::ShowInBar => ["row-menu-show-in-bar", "note-menu-show-in-bar"],
            NoteItem::Details => ["row-menu-details", "note-menu-details"],
            NoteItem::MakeCards => ["row-menu-make-cards", "note-menu-make-cards"],
            NoteItem::Keys => ["row-menu-keys", "note-menu-keys"],
            NoteItem::FitAll => ["row-menu-fit-all", "note-menu-fit-all"],
            NoteItem::DotGrid => ["row-menu-dot-grid", "note-menu-dot-grid"],
            NoteItem::MoveToFolder => ["row-menu-move", "note-menu-move"],
            NoteItem::Options => ["row-menu-options", "note-menu-options"],
            NoteItem::AddCover => ["row-menu-cover-add", "note-menu-cover-add"],
            NoteItem::ChangeCover => ["row-menu-cover-change", "note-menu-cover-change"],
            NoteItem::RepositionCover => {
                ["row-menu-cover-reposition", "note-menu-cover-reposition"]
            }
            NoteItem::RemoveCover => ["row-menu-cover-remove", "note-menu-cover-remove"],
        };
        match from {
            MenuFrom::Row => row,
            MenuFrom::Corner => corner,
        }
    }
}

/// A line of a note's menu: an item, a line of text it shows, or a rule
/// between two groups.
pub(super) enum MenuLine {
    Item(NoteItem),
    Text(String, &'static str),
    Rule,
}

/// A line of muted text in a menu, such as a note's word count, which does
/// nothing when pressed.
pub(super) fn menu_text(text: String, probe_name: &'static str, theme: &Theme) -> AnyElement {
    crate::context_menu::menu_caption(text, theme)
        .child(probe(probe_name, 0))
        .into_any_element()
}

/// The thin rule between two groups of a menu.
pub(super) fn menu_rule(theme: &Theme) -> AnyElement {
    crate::context_menu::menu_rule(theme).into_any_element()
}

impl SpacesPage {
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
                Some((1usize, self.note_menu(id, MenuFrom::Row, theme, cx)))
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
        let (hover, ink, ink_3) = (theme.hover, theme.ink, theme.ink_3);
        // The `...` shows under the pointer, with the keys and while its
        // menu is open; at rest the row shows only its icon and name.
        let rest = if open || keys {
            ink_3
        } else {
            gpui::transparent_black()
        };
        let ring = theme.focus_ring();
        let more =
            div()
                .id(SharedString::from(format!("row-more-{id}")))
                .track_focus(&handle)
                .role(Role::Button)
                .aria_label(tr("More"))
                .aria_expanded(open)
                .key_context(ROW_MORE)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(crate::ui::H_SM))
                .rounded(px(crate::ui::R2))
                .text_color(rest)
                .group_hover(ROW_GROUP, move |s| s.text_color(ink_3))
                .hover(move |s| s.bg(hover).text_color(ink))
                .focus_visible(move |s| s.shadow(ring.clone()).text_color(ink_3))
                .when(open, |more| more.bg(theme.press).text_color(ink))
                .child(crate::ui::glyph(
                    crate::editor::icons::menu::MORE,
                    crate::ui::ICON,
                ))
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
                    // On one of several picks, the menu for them all.
                    if page.right_click_picks(super::bar_pick::Pick::Note(id), window, cx) {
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
        let first = self
            .note_menu_lines(id, MenuFrom::Row, cx)
            .into_iter()
            .find_map(|line| match line {
                MenuLine::Item(item) => Some(item),
                _ => None,
            });
        if let Some(first) = first {
            self.controls.focus(Control::RowItem(first), window, cx);
        }
        cx.notify();
    }

    /// The note menu's lines for note `id`, in the design's order, the same
    /// at a row and at the note's corner: Fit all on a note space, Star,
    /// Rename, Tags..., Move to folder..., Link to a task..., Note details,
    /// History..., then a page's Outline and Export... or a PDF's file
    /// items, Study cards while it has cards, Open beside, Close this pane
    /// while it shows in one of two, Show in notes bar, Keyboard shortcuts,
    /// a note page's counts, and Move to Trash.
    pub(super) fn note_menu_lines(&self, id: SpaceId, from: MenuFrom, cx: &App) -> Vec<MenuLine> {
        let library = self.library.read(cx);
        let Some(space) = library.space(id) else {
            return vec![];
        };
        let layout = space.layout();
        let (total_cards, due_cards) = self.note_card_counts(id, cx);
        let linked_file = library.pdf(id).is_some_and(|file| !file.is_kept());
        let behind = library.pdf_behind(id);
        let workspace = self.workspace.read(cx);
        let in_pane = workspace.tabs().is_split()
            && workspace
                .panes()
                .iter()
                .any(|(_, shows)| shows.tab().and_then(|tab| tab.note()) == Some(id));
        let callout_cards = layout == Layout::Pages
            && library
                .document(id)
                .is_some_and(|doc| !flumen_model::callout_cards_of(doc).is_empty());
        // The items in groups, a rule between each two: the view's own
        // (a space's), the note's, what it holds, its file or cover, its
        // cards, where it shows, then the keys.
        let mut groups: Vec<Vec<NoteItem>> = vec![];
        if layout == Layout::Canvas {
            groups.push(vec![NoteItem::FitAll, NoteItem::DotGrid]);
        }
        groups.push(vec![
            NoteItem::Star,
            NoteItem::Rename,
            NoteItem::Tags,
            NoteItem::MoveToFolder,
            NoteItem::Link,
        ]);
        let mut about = vec![NoteItem::Details, NoteItem::History];
        let mut file = vec![];
        match layout {
            // A PDF's file items stand where a page has Outline and its cover.
            Layout::Pdf => {
                if linked_file {
                    file.push(NoteItem::KeepCopy);
                }
                if behind {
                    file.push(NoteItem::Save);
                }
                file.push(NoteItem::SaveCopy);
                if linked_file {
                    file.extend([NoteItem::Locate, NoteItem::OpenWith]);
                }
            }
            Layout::Pages => {
                about.push(NoteItem::Outline);
                match space.cover() {
                    Some(_) => file.extend([
                        NoteItem::ChangeCover,
                        NoteItem::RepositionCover,
                        NoteItem::RemoveCover,
                    ]),
                    None => file.push(NoteItem::AddCover),
                }
            }
            Layout::Canvas => {}
        }
        groups.push(about);
        groups.push(file);
        let mut cards = vec![];
        if total_cards > 0 {
            cards.push(NoteItem::Study);
        }
        if due_cards > 0 && due_cards < total_cards {
            cards.push(NoteItem::StudyAll);
        }
        if callout_cards {
            cards.push(NoteItem::MakeCards);
        }
        groups.push(cards);
        let mut shows = vec![NoteItem::Beside];
        if in_pane {
            shows.push(NoteItem::ClosePane);
        }
        shows.push(NoteItem::ShowInBar);
        if layout != Layout::Pdf {
            shows.push(NoteItem::Export);
        }
        groups.push(shows);
        groups.push(vec![NoteItem::Keys]);
        let mut lines: Vec<MenuLine> = vec![];
        for group in groups.into_iter().filter(|group| !group.is_empty()) {
            if !lines.is_empty() {
                lines.push(MenuLine::Rule);
            }
            lines.extend(group.into_iter().map(MenuLine::Item));
        }
        // A note page's counts, and the selection's while there is one,
        // stand apart before Move to Trash.
        if layout == Layout::Pages
            && let Some(doc) = library.document(id)
        {
            let all = doc
                .iter()
                .map(|(block, _)| block.text())
                .collect::<Vec<_>>()
                .join("\n");
            lines.push(MenuLine::Rule);
            lines.push(MenuLine::Text(
                super::count_line(&all),
                match from {
                    MenuFrom::Row => "row-menu-count",
                    MenuFrom::Corner => "note-menu-count",
                },
            ));
            let selected = (from == MenuFrom::Corner)
                .then(|| workspace.editor(id))
                .flatten()
                .and_then(|editor| editor.read(cx).selected_text(cx));
            if let Some(selected) = selected {
                let line = trf!("Selected: {counts}", counts = super::count_line(&selected));
                lines.push(MenuLine::Text(line, "note-menu-count-selected"));
            }
        }
        lines.push(MenuLine::Rule);
        lines.push(MenuLine::Item(NoteItem::Trash));
        lines
    }

    /// The note menu of note `id`, drawn with the design's icons: its rows
    /// at a row of the bar or at the note's corner, by `from`.
    pub(super) fn note_menu(
        &mut self,
        id: SpaceId,
        from: MenuFrom,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let starred = self
            .library
            .read(cx)
            .space(id)
            .is_some_and(Space::is_favorite);
        let mut k = 0;
        let items: Vec<AnyElement> = self
            .note_menu_lines(id, from, cx)
            .into_iter()
            .map(|line| match line {
                MenuLine::Rule => menu_rule(theme),
                MenuLine::Text(text, probe_name) => menu_text(text, probe_name, theme),
                MenuLine::Item(item) => {
                    let control = match from {
                        MenuFrom::Row => Control::RowItem(item),
                        MenuFrom::Corner => Control::NoteMenuItem(k),
                    };
                    k += 1;
                    let handle = self.controls.handle(control, cx);
                    let probe_name = item.probe(from);
                    let label = match item {
                        NoteItem::DotGrid if crate::editor::dots_shown(cx) => tr("Hide dot grid"),
                        NoteItem::DotGrid => tr("Show dot grid"),
                        _ => item.label(starred),
                    };
                    menu_item_icon(probe_name, label, item.icon(), &handle, theme)
                        .child(probe(probe_name, 0))
                        .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                            let by_key = matches!(event, ClickEvent::Keyboard(_));
                            match from {
                                MenuFrom::Row => page.pick_row_item(id, item, by_key, window, cx),
                                // The keys go back to the `...`, unless the
                                // item sends them somewhere itself.
                                MenuFrom::Corner => {
                                    page.close_popover(true, window, cx);
                                    page.pick_note_item(id, item, window, cx);
                                }
                            }
                        }))
                        .into_any_element()
                }
            })
            .collect();
        div()
            .id(match from {
                MenuFrom::Row => "row-menu",
                MenuFrom::Corner => "note-menu",
            })
            .role(Role::Menu)
            .aria_label(tr("Note"))
            .flex()
            .flex_col()
            .w(px(NOTE_MENU_WIDTH))
            // Inside the popup's own 4 px.
            .max_h(crate::context_menu::menu_room() - px(8.))
            .overflow_y_scroll()
            .child(div().flex().flex_col().flex_none().children(items))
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
            // In the tree, the row's name turns into a field in place;
            // elsewhere the note opens with its title as the field.
            NoteItem::Rename
                if self.shows_tree()
                    && self.tree_rows.iter().any(|row| {
                        super::bar_pick::Pick::of(row) == super::bar_pick::Pick::Note(id)
                    }) =>
            {
                self.popover = None;
                self.start_row_rename(id, window, cx);
            }
            NoteItem::Rename => {
                self.popover = None;
                self.rename_from_heading(id, None, window, cx);
            }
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
            // The Tags dialog.
            NoteItem::Tags => {
                self.popover = None;
                self.open_tag_picker(id, PickerFrom::Row, window, cx);
            }
            NoteItem::MoveToFolder => {
                self.popover = None;
                self.open_move_picker(id, true, by_key, window, cx);
            }
            NoteItem::Link => {
                self.popover = None;
                self.open_link_picker_at(id, true, by_key, window, cx);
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
            NoteItem::History
            | NoteItem::Save
            | NoteItem::SaveCopy
            | NoteItem::Locate
            | NoteItem::OpenWith
            | NoteItem::ShowInBar
            | NoteItem::Details
            | NoteItem::MakeCards
            | NoteItem::Keys
            | NoteItem::FitAll
            | NoteItem::DotGrid
            | NoteItem::Options
            | NoteItem::AddCover
            | NoteItem::ChangeCover
            | NoteItem::RepositionCover
            | NoteItem::RemoveCover => {
                self.popover = None;
                self.pick_note_item(id, item, window, cx);
            }
        }
    }

    /// **Move to folder...**: a picker of the top level and every folder
    /// by its path, the note's own checked, at the row (`row`) or at the
    /// note's corner. A pick moves the note there, with Undo.
    pub(super) fn open_move_picker(
        &mut self,
        space: SpaceId,
        row: bool,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = self.library.read(cx);
        let now = library.space_folder(space);
        let mut folders: Vec<(Option<FolderId>, String)> = library
            .folders()
            .map(|f| {
                (
                    Some(f.id()),
                    library.folder_path(f.id()).replace('/', " / "),
                )
            })
            .collect();
        folders.sort_by_key(|(_, path)| path.to_lowercase());
        let targets: std::rc::Rc<[(Option<FolderId>, String)]> =
            std::iter::once((None, tr("Top level").to_owned()))
                .chain(folders)
                .collect();
        let listed = targets.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                tr("Move to a folder"),
                tr("No folder matches."),
                ("move-picker-field", "move-picker-item"),
                move |query, _| {
                    let needle = query.trim().to_lowercase();
                    listed
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, path))| {
                            needle.is_empty() || path.to_lowercase().contains(&needle)
                        })
                        .map(|(k, (target, path))| PickRow {
                            key: PickKey::Command(k),
                            title: path.clone().into(),
                            detail: None,
                            checked: *target == now,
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
                let Some(&(target, _)) = targets.get(k) else {
                    return;
                };
                page.close_popover(true, window, cx);
                page.move_note_to(space, target, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        self.popover = Some(Popover::Link {
            picker,
            space,
            by_key,
            folders: true,
            row,
        });
        cx.notify();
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
                trf!("Moved \u{201c}{title}\u{201d} to the Trash.", title = title),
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
                if window.last_input_was_keyboard()
                    && crate::editor::outline_open(id, cx)
                    && let Some(editor) = self.workspace.read(cx).editor(id)
                {
                    editor.update(cx, |editor, cx| editor.focus_outline(window, cx));
                }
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
            // The title turns into a field in place; Tags opens its dialog.
            NoteItem::Rename => self.rename_from_heading(id, None, window, cx),
            NoteItem::Tags => {
                self.popover = None;
                self.open_tag_picker(id, PickerFrom::Heading, window, cx);
            }
            NoteItem::Link => self.open_link_picker(id, false, window, cx),
            NoteItem::MoveToFolder => self.open_move_picker(id, false, false, window, cx),
            NoteItem::ShowInBar => self.show_in_bar(id, cx),
            // The note shows, and everything on its canvas fits the pane.
            NoteItem::FitAll => {
                if self.library.read(cx).ui().open_space() != Some(id) {
                    self.edit(cx, |library, now| library.open_space(id, now));
                }
                if let Some(editor) = self.workspace.read(cx).editor(id) {
                    editor.update(cx, |editor, cx| editor.fit_all(cx));
                }
            }
            // Every note space shows its dots, or none does.
            NoteItem::DotGrid => {
                crate::editor::set_dots(!crate::editor::dots_shown(cx), cx);
                window.refresh();
            }
            // The note shows, with its menu open at its corner.
            NoteItem::Options => {
                if self.library.read(cx).ui().open_space() != Some(id) {
                    self.edit(cx, |library, now| library.open_space(id, now));
                }
                self.popover = Some(Popover::NoteMenu(id));
                self.controls.focus(Control::NoteMenuItem(0), window, cx);
                cx.notify();
            }
            // The Note details dialog.
            NoteItem::Details => {
                self.popover = None;
                self.open_details(id, false, window, cx);
            }
            // The note shows, and the picker for its cover opens, or the
            // cover moves under the arrows.
            NoteItem::AddCover | NoteItem::ChangeCover | NoteItem::RepositionCover => {
                let act =
                    move |editor: &mut crate::editor::DocumentEditor,
                          window: &mut Window,
                          cx: &mut Context<crate::editor::DocumentEditor>| {
                        match item {
                            NoteItem::RepositionCover => editor.reposition_cover(window, cx),
                            _ => editor.pick_cover(window, cx),
                        }
                    };
                if self.library.read(cx).ui().open_space() != Some(id) {
                    self.edit(cx, |library, now| library.open_space(id, now));
                }
                match self.workspace.read(cx).editor(id) {
                    Some(editor) => editor.update(cx, |editor, cx| act(editor, window, cx)),
                    None => cx.defer_in(window, move |page, window, cx| {
                        if let Some(editor) = page.workspace.read(cx).editor(id) {
                            editor.update(cx, |editor, cx| act(editor, window, cx));
                        }
                    }),
                }
            }
            NoteItem::RemoveCover => self.edit(cx, |library, _| {
                let _ = library.set_cover(id, None);
            }),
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
}
