//! Tags in the notes bar: a row's tag picker, the filter panel with its
//! toggles and a chip per tag, and renaming, recolouring, and deleting a
//! tag from its chip.
//!
//! The bar's controls take the keys by `Tab` and `Shift+Tab` and act on
//! `Enter` or `Space`.

use std::collections::{BTreeSet, HashMap, HashSet};

use flumen_model::{
    FolderId, Layout, Renamed, Space, SpaceId, TAG_NAME_MAX, Tag, TagColor, TagId, TagMatch,
    TagName, TagNameError,
};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyBinding,
    MouseButton, Role, SharedString, Stateful, Subscription, Toggled, Window, actions, div,
    prelude::*, px,
};

use super::bar_pick::Pick;
use super::row_menu::NoteItem;
use super::{Notice, SpacesPage, TOGGLES, display_title};
use crate::picker::{Dismissed, Listed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{CAPTION_FONT, GLYPH_CLOSE, GLYPH_DOWN, GLYPH_MORE};
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

actions!(spaces, [Dismiss, RenameTag, DeleteTag, TagMenu, RowMenu]);

/// Around the open Space's header and the list, whose controls `Tab` walks.
pub(super) const CONTROLS: &str = "SpaceControls";
/// Around the open Space's editor, where only `Shift+Tab` leaves it.
pub(super) const BODY: &str = "SpaceBody";
/// A filter chip with the keys.
const CHIP: &str = "FilterChip";
/// A filter chip under the pointer, which lights its menu button.
const FILTER_CHIP: &str = "filter-chip";
/// A row's `...` with the keys.
pub(super) const ROW_MORE: &str = "SpaceRowMore";

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(CONTROLS)),
        // On the head row, as after its `×` took a tag off, `Ctrl+Z` puts
        // the tag back, as it does from the page.
        KeyBinding::new("ctrl-z", crate::editor::Undo, Some(CONTROLS)),
        KeyBinding::new("f2", RenameTag, Some(CHIP)),
        KeyBinding::new("delete", DeleteTag, Some(CHIP)),
        KeyBinding::new("shift-f10", TagMenu, Some(CHIP)),
        KeyBinding::new("menu", TagMenu, Some(CHIP)),
        KeyBinding::new("shift-f10", RowMenu, Some(ROW_MORE)),
        KeyBinding::new("menu", RowMenu, Some(ROW_MORE)),
    ]);
}

/// A control of the notes bar or the open note's header that takes the
/// keys.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Control {
    /// The bar's top row.
    Sort,
    Filter,
    Plus,
    /// The tree's New folder.
    NewFolder,
    /// An item of a folder's menu, by place.
    FolderItem(usize),
    /// The tree's Collapse.
    Collapse,
    /// Undo on the notice line.
    Undo,
    /// The `+ Tag` trigger below a note's heading.
    HeadingTagAdd,
    /// An item of the sort or `+` menu, by its place.
    MenuItem(usize),
    /// A toggle of the filter panel, by its place in `TOGGLES`.
    Toggle(usize),
    /// The open note's Study button.
    Study,
    /// The open note's `...`, and an item of its menu by its place.
    NoteMore,
    NoteMenuItem(usize),
    Chip(TagId),
    /// Study flashcards across all notes matching the picked `#tag` filter.
    StudyFiltered,
    Manage,
    MenuStudy,
    MenuRename,
    /// A colour of a tag's menu, by its place in `TagColor::ALL`, or past
    /// them the one its name gives.
    Swatch(usize),
    MenuDelete,
    ManageRename(TagId),
    ManageDelete(TagId),
    /// A tag's colour in Manage tags, which shows the colours to pick.
    ManageColor(TagId),
    /// A saved filter at the top of the bar, by its place.
    Saved(usize),
    /// The filter panel's Save filter.
    SaveFilter,
    KeepTag,
    ConfirmDelete,
    /// A row's `...`.
    RowMore(SpaceId),
    /// An item of the open row menu.
    RowItem(NoteItem),
    /// The close button of an export's notice.
    NoticeDismiss,
    /// The Trash toggle footer at the bottom of the notes bar.
    TrashToggle,
    /// Study due cards, above the Trash toggle.
    StudyDue,
    /// The Trash header's Empty Trash / confirm button.
    EmptyTrash,
    /// Cancels an armed Empty Trash confirmation.
    EmptyTrashCancel,
    /// The buttons of "Share ... with AI apps?", which a move into a
    /// shared folder asks.
    ShareCancel,
    ShareConfirm,
    /// An item of the menu for the picked rows, by place.
    PickItem(usize),
    /// A note's details line, and its panel's close, Linked from, and
    /// each other name's and detail's buttons, by place.
    DetailsLine,
    DetailsClose,
    DetailsLinkedFrom,
    DetailNameRemove(usize),
    DetailKey(usize),
    DetailEdit(usize),
    DetailRemove(usize),
}

impl Control {
    fn tag(self) -> Option<TagId> {
        match self {
            Control::Chip(tag)
            | Control::ManageRename(tag)
            | Control::ManageDelete(tag)
            | Control::ManageColor(tag) => Some(tag),
            _ => None,
        }
    }

    fn space(self) -> Option<SpaceId> {
        match self {
            Control::RowMore(space) => Some(space),
            _ => None,
        }
    }

    /// Whether it lives in a popover, so it can't keep the keys once that
    /// closes.
    fn in_popover(self) -> bool {
        matches!(
            self,
            Control::MenuStudy
                | Control::MenuRename
                | Control::MenuDelete
                | Control::MenuItem(_)
                | Control::NoteMenuItem(_)
                | Control::Swatch(_)
                | Control::ManageRename(_)
                | Control::ManageDelete(_)
                | Control::ManageColor(_)
                | Control::KeepTag
                | Control::ConfirmDelete
                | Control::RowItem(_)
                | Control::FolderItem(_)
                | Control::PickItem(_)
        )
    }

    /// How the report names it.
    fn name(self, library: &AppLibrary) -> String {
        let tag = |tag: TagId| {
            library
                .tag(tag)
                .map_or("?".to_owned(), |tag| format!("{:?}", tag.name().as_str()))
        };
        match self {
            Control::Sort => "sort".into(),
            Control::Filter => "filter".into(),
            Control::NewFolder => "new-folder".into(),
            Control::FolderItem(k) => format!("folder-item:{k}"),
            Control::Collapse => "collapse".into(),
            Control::Undo => "undo".into(),
            Control::Plus => "new".into(),
            Control::HeadingTagAdd => "heading-tag-add".into(),
            Control::MenuItem(k) => format!("menu-item:{k}"),
            Control::Toggle(k) => format!("toggle:{}", TOGGLES[k].1),
            Control::Study => "study".into(),
            Control::NoteMore => "note-more".into(),
            Control::NoteMenuItem(k) => format!("note-item:{k}"),
            Control::Chip(id) => format!("tag:{}", tag(id)),
            Control::StudyFiltered => "study-filtered".into(),
            Control::Manage => "manage".into(),
            Control::MenuStudy => "menu-study".into(),
            Control::MenuRename => "menu-rename".into(),
            Control::Swatch(k) => format!(
                "swatch:{}",
                TagColor::ALL.get(k).map_or("auto", |color| color.key())
            ),
            Control::MenuDelete => "menu-delete".into(),
            Control::ManageRename(id) => format!("manage-rename:{}", tag(id)),
            Control::ManageDelete(id) => format!("manage-delete:{}", tag(id)),
            Control::ManageColor(id) => format!("manage-colour:{}", tag(id)),
            Control::Saved(k) => format!("saved-filter:{k}"),
            Control::SaveFilter => "save-filter".into(),
            Control::KeepTag => "confirm-keep".into(),
            Control::ConfirmDelete => "confirm-delete".into(),
            Control::RowMore(id) => format!("row-more:{}", space_name(library, id)),
            Control::RowItem(item) => format!("row-item:{}", item.key(false)),
            Control::NoticeDismiss => "notice-dismiss".into(),
            Control::TrashToggle => "trash-toggle".into(),
            Control::StudyDue => "study-due".into(),
            Control::EmptyTrash => "empty-trash".into(),
            Control::EmptyTrashCancel => "empty-trash-cancel".into(),
            Control::ShareCancel => "share-cancel".into(),
            Control::ShareConfirm => "share-confirm".into(),
            Control::PickItem(k) => format!("pick-item:{k}"),
            Control::DetailsLine => "details".into(),
            Control::DetailsClose => "details-close".into(),
            Control::DetailsLinkedFrom => "details-linked-from".into(),
            Control::DetailNameRemove(k) => format!("details-name-remove:{k}"),
            Control::DetailKey(k) => format!("details-key:{k}"),
            Control::DetailEdit(k) => format!("details-edit:{k}"),
            Control::DetailRemove(k) => format!("details-remove:{k}"),
        }
    }
}

/// One focus handle per control for as long as the page lives, so a
/// control keeps the keys across frames and the report can say which one
/// has them.
#[derive(Default)]
pub(super) struct Controls(HashMap<Control, FocusHandle>);

impl Controls {
    pub(super) fn handle(&mut self, control: Control, cx: &mut App) -> FocusHandle {
        self.0
            .entry(control)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    pub(super) fn focus(&mut self, control: Control, window: &mut Window, cx: &mut App) {
        let handle = self.handle(control, cx);
        window.focus(&handle, cx);
    }

    pub(super) fn focused(&self, window: &Window) -> Option<Control> {
        self.0
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(control, _)| *control)
    }

    /// Lets go of the handles of tags that are gone and of rows that left
    /// the list of active Spaces.
    pub(super) fn forget_gone(&mut self, library: &AppLibrary) {
        self.0.retain(|control, _| {
            control.tag().is_none_or(|tag| library.tag(tag).is_some())
                && control
                    .space()
                    .is_none_or(|id| library.space(id).is_some_and(Space::is_active))
        });
    }

    pub(super) fn focus_name(&self, window: &Window, library: &AppLibrary) -> Option<String> {
        self.focused(window).map(|control| control.name(library))
    }
}

/// How the report names a Space.
fn space_name(library: &AppLibrary, id: SpaceId) -> String {
    library.space(id).map_or("?".to_owned(), |space| {
        format!("{:?}", display_title(space))
    })
}

/// Where a tag picker opened from, which is where the keys go back to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PickerFrom {
    /// A row's menu, so the picker stands at the row and closing it gives
    /// the keys to the row's `...`.
    Row,
    /// The tag strip below a note page's or note space's title.
    Heading,
}

/// What floats over the page, or stands in for a filter chip or a row's
/// title.
pub(super) enum Popover {
    /// A tag picker acting on `space`.
    Picker {
        picker: Entity<Picker>,
        space: SpaceId,
        from: PickerFrom,
    },
    /// A filter chip's menu.
    Menu(TagId),
    /// Every tag with its Rename and Delete, from `...`.
    Manage,
    /// A field in place of the chip.
    Rename {
        tag: TagId,
        field: Entity<TextField>,
        _blur: Subscription,
    },
    /// Asks before taking the tag off every Space.
    Delete(TagId),
    /// A row's menu.
    RowMenu(SpaceId),
    /// A field in place of a row's title.
    RowRename {
        space: SpaceId,
        field: Entity<TextField>,
        _blur: Subscription,
    },
    /// The bar's sort menu.
    Sort,
    /// The bar's `+` menu.
    Plus,
    /// The open note's task picker, from its menu's Link to a task, and
    /// whether closing it by a key gives the keys back to the `...`, not
    /// to where they live, the editor or a review.
    Link {
        picker: Entity<Picker>,
        space: SpaceId,
        by_key: bool,
    },
    /// The open note's menu, from its `...`.
    NoteMenu(SpaceId),
    /// The name field of a new saved filter, `at: None`, or of the saved
    /// filter at `at`, which stands in for its row.
    SaveFilter {
        at: Option<usize>,
        field: Entity<TextField>,
        _blur: Subscription,
    },
    /// A tree folder's menu.
    FolderMenu(FolderId),
    /// A field in place of a tree folder's name.
    FolderRename {
        folder: FolderId,
        field: Entity<TextField>,
        _blur: Subscription,
    },
    /// The menu for every picked row, at the picked row it opened on.
    PickMenu(Pick),
    /// The tag or folder picker that menu opened, acting on every pick.
    PickPicker {
        picker: Entity<Picker>,
        at: Pick,
        tags: bool,
    },
}

impl Popover {
    /// The filter chip it belongs to.
    pub(super) fn chip(&self) -> Option<TagId> {
        match self {
            Popover::Menu(tag) | Popover::Rename { tag, .. } | Popover::Delete(tag) => Some(*tag),
            _ => None,
        }
    }

    /// The row of the list it stands at.
    pub(super) fn row(&self) -> Option<SpaceId> {
        match self {
            Popover::RowMenu(space)
            | Popover::RowRename { space, .. }
            | Popover::Picker {
                space,
                from: PickerFrom::Row,
                ..
            } => Some(*space),
            _ => None,
        }
    }

    /// Its text field, which keeps the keys when a press beside it takes
    /// none.
    pub(super) fn field(&self) -> Option<&Entity<TextField>> {
        match self {
            Popover::Rename { field, .. }
            | Popover::FolderRename { field, .. }
            | Popover::RowRename { field, .. }
            | Popover::SaveFilter { field, .. } => Some(field),
            _ => None,
        }
    }

    /// The row picker, while it is open.
    pub(super) fn row_picker(&self) -> Option<&Entity<Picker>> {
        match self {
            Popover::Picker {
                picker,
                from: PickerFrom::Row,
                ..
            } => Some(picker),
            _ => None,
        }
    }

    /// The heading tag picker for `space`, while it is open.
    pub(super) fn heading_picker(&self, space: SpaceId) -> Option<&Entity<Picker>> {
        match self {
            Popover::Picker {
                picker,
                space: at,
                from: PickerFrom::Heading,
            } if *at == space => Some(picker),
            _ => None,
        }
    }

    pub(super) fn line(&self, library: &AppLibrary, carried: &Carried) -> String {
        let name = |tag: TagId| {
            library
                .tag(tag)
                .map_or("?".to_owned(), |tag| format!("{:?}", tag.name().as_str()))
        };
        match self {
            Popover::Picker { space, .. } => format!("row-tags:{}", space_name(library, *space)),
            Popover::Sort => "sort".into(),
            Popover::Plus => "new".into(),
            Popover::Link { space, .. } => format!("link:{}", space_name(library, *space)),
            Popover::NoteMenu(space) => format!("note-menu:{}", space_name(library, *space)),
            Popover::Menu(tag) => format!("menu:{}", name(*tag)),
            Popover::FolderMenu(folder) => {
                format!("folder-menu:{:?}", library.folder_path(*folder))
            }
            Popover::FolderRename { folder, .. } => {
                format!("folder-rename:{:?}", library.folder_path(*folder))
            }
            Popover::Manage => "manage".into(),
            Popover::Rename { tag, .. } => format!("rename:{}", name(*tag)),
            Popover::Delete(tag) => format!("delete:{}:{}", name(*tag), carried.all(*tag)),
            Popover::RowMenu(space) => {
                let starred = library.space(*space).is_some_and(Space::is_favorite);
                let items: Vec<&str> = NoteItem::ROW.iter().map(|item| item.key(starred)).collect();
                format!(
                    "row-menu:{}:{}",
                    space_name(library, *space),
                    items.join(",")
                )
            }
            Popover::RowRename { space, .. } => {
                format!("row-rename:{}", space_name(library, *space))
            }
            Popover::SaveFilter { at: None, .. } => "save-filter".into(),
            Popover::SaveFilter { at: Some(k), .. } => format!("saved-filter-name:{k}"),
            Popover::PickMenu(_) => "pick-menu".into(),
            Popover::PickPicker { tags: true, .. } => "pick-tags".into(),
            Popover::PickPicker { tags: false, .. } => "pick-move".into(),
        }
    }
}

/// How many notes carry each tag: the active ones, and every one with the
/// Trash's too.
#[derive(Default)]
pub(super) struct Carried(HashMap<TagId, (usize, usize)>);

impl Carried {
    pub(super) fn count(library: &AppLibrary) -> Carried {
        let mut carried = Carried::default();
        for space in library.active().chain(library.trashed()) {
            for tag in space.tags() {
                let (active, all) = carried.0.entry(*tag).or_default();
                *active += usize::from(space.is_active());
                *all += 1;
            }
        }
        carried
    }

    /// Whether an active Space carries the tag, so that picking it lists
    /// one.
    pub(super) fn on_active(&self, tag: TagId) -> bool {
        self.0.get(&tag).is_some_and(|(active, _)| *active > 0)
    }

    /// Whether a note the bar can list carries the tag: an active one, or
    /// in the Trash a trashed one.
    pub(super) fn on(&self, tag: TagId, trash: bool) -> bool {
        match trash {
            false => self.on_active(tag),
            true => self.0.get(&tag).is_some_and(|(active, all)| all > active),
        }
    }

    /// How many active notes carry the tag.
    pub(super) fn active(&self, tag: TagId) -> usize {
        self.0.get(&tag).map_or(0, |(active, _)| *active)
    }

    pub(super) fn all(&self, tag: TagId) -> usize {
        self.0.get(&tag).map_or(0, |(_, all)| *all)
    }
}

/// The names of a Space's tags, the ones in `first` before the rest and
/// each group by key.
pub(super) fn tag_names(
    library: &AppLibrary,
    space: &Space,
    first: &BTreeSet<TagId>,
) -> Vec<(TagId, SharedString)> {
    let mut tags: Vec<&Tag> = space
        .tags()
        .iter()
        .filter_map(|id| library.tag(*id))
        .collect();
    tags.sort_by_cached_key(|tag| (!first.contains(&tag.id()), tag.key()));
    tags.into_iter()
        .map(|tag| (tag.id(), tag.name().as_str().to_owned().into()))
        .collect()
}

/// So a replay can wait for the frame that lists what it typed.
pub(super) fn typed_probe(picker: &Entity<Picker>, cx: &App) -> AnyElement {
    probe(
        "tag-picker-typed",
        picker.read(cx).query(cx).chars().count(),
    )
    .into_any_element()
}

fn quoted(name: &str) -> String {
    format!("\u{201c}{name}\u{201d}")
}

/// What the tag picker lists for `query`, whose first row `Enter` picks.
/// With nothing typed that is every tag by name. Else the tags whose name
/// holds the text and the Space doesn't carry come first, the one the
/// text names before the others, then the ones it carries, checked, then
/// a row that makes a tag of the text when no tag has that name. That row
/// comes first instead when there is no tag left to add.
fn tag_rows(library: &AppLibrary, space: SpaceId, query: &str) -> Listed {
    let Some(on) = library.space(space).map(Space::tags) else {
        return vec![].into();
    };
    // A tag that only notes in the Trash carry stays out of the list, as
    // it is out of the bar, unless this note carries it or its name is
    // typed in full.
    let in_use: HashSet<TagId> = library
        .active()
        .flat_map(|space| space.tags().iter().copied())
        .collect();
    let listed = |tag: &&Tag| in_use.contains(&tag.id()) || on.contains(&tag.id());
    let row = |tag: &Tag| PickRow {
        key: PickKey::Tag(tag.id()),
        title: tag.name().as_str().to_owned().into(),
        detail: None,
        checked: on.contains(&tag.id()),
    };
    let Ok(typed) = TagName::parse(query) else {
        return library
            .tags()
            .filter(listed)
            .map(row)
            .collect::<Vec<_>>()
            .into();
    };
    let (key, needle) = (typed.key(), query.trim().to_lowercase());
    let named = |tag: &Tag| tag.key() == key;
    let (mut to_add, carried): (Vec<&Tag>, Vec<&Tag>) = library
        .tags()
        .filter(|tag| {
            named(tag) || (listed(tag) && tag.name().as_str().to_lowercase().contains(&needle))
        })
        .partition(|tag| !on.contains(&tag.id()));
    to_add.sort_by_key(|tag| !named(tag));
    let create = (!library.tags().any(named)).then(|| PickRow {
        key: PickKey::NewTag,
        title: format!("Create tag {}", quoted(typed.as_str())).into(),
        detail: None,
        checked: false,
    });
    let (before, after) = match to_add.is_empty() {
        true => (create, None),
        false => (None, create),
    };
    before
        .into_iter()
        .chain(to_add.into_iter().chain(carried).map(row))
        .chain(after)
        .collect::<Vec<_>>()
        .into()
}

/// A pill holding a tag's name.
fn pill(id: impl Into<SharedString>, theme: &Theme) -> Stateful<gpui::Div> {
    div()
        .id(id.into())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .px(px(10.))
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.))
}

/// A row of a popover menu.
pub(super) fn menu_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    handle: &FocusHandle,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let (hover, selected) = (theme.hover, theme.selected);
    div()
        .id(id.into())
        .role(Role::MenuItem)
        .cursor_pointer()
        .aria_label(label.clone())
        .track_focus(handle)
        .relative()
        .flex()
        .items_center()
        .h(px(28.))
        .px(px(8.))
        .rounded(px(6.))
        .hover(move |s| s.bg(hover))
        .focus(move |s| s.bg(selected))
        .child(label)
}

/// A button of a popover, such as the delete confirm's.
pub(super) fn popover_button(
    id: impl Into<SharedString>,
    label: &'static str,
    handle: &FocusHandle,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let (hover, accent) = (theme.hover, theme.accent);
    div()
        .id(id.into())
        .role(Role::Button)
        .cursor_pointer()
        .aria_label(label)
        .track_focus(handle)
        .relative()
        .px(px(12.))
        .py(px(5.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(13.))
        .hover(move |s| s.bg(hover))
        .focus_visible(move |s| s.border_color(accent))
        .child(label)
}

impl SpacesPage {
    pub(super) fn open_tag_picker(
        &mut self,
        space: SpaceId,
        from: PickerFrom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.popover, Some(Popover::Picker { .. })) {
            self.close_popover(true, window, cx);
            return;
        }
        let library = self.library.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                "Find or create a tag",
                "No tag matches.",
                ("tag-picker-field", "tag-picker-item"),
                move |query, cx| tag_rows(library.read(cx), space, query),
                window,
                cx,
            )
        });
        cx.subscribe(&picker, move |page, picker, picked: &Picked, cx| {
            let name = match picked.key {
                PickKey::Tag(tag) if picked.checked => {
                    page.edit(cx, |library, _| {
                        let _ = library.untag_space(space, tag);
                    });
                    None
                }
                PickKey::Tag(tag) => page.library.read(cx).tag(tag).map(|tag| tag.name().clone()),
                PickKey::NewTag => TagName::parse(picker.read(cx).query(cx)).ok(),
                PickKey::Space(_)
                | PickKey::Task(_)
                | PickKey::Lang(_)
                | PickKey::NewTask
                | PickKey::Command(_) => None,
            };
            if let Some(name) = name {
                page.edit(cx, |library, now| {
                    let _ = library.tag_space(space, &name, now);
                });
            }
            picker.update(cx, |picker, cx| picker.clear(cx));
        })
        .detach();
        cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        self.popover = Some(Popover::Picker {
            picker,
            space,
            from,
        });
        cx.notify();
    }

    /// Closes what is open over the page. By a key, the keys go back to
    /// the control it came from, or for a picker opened by the mouse to
    /// the editor, or to the list when it came from a row that no longer
    /// shows. By a press elsewhere, they stay with what was pressed, or go
    /// to the editor when nothing took them.
    pub(super) fn close_popover(
        &mut self,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(popover) = self.popover.take() else {
            return;
        };
        cx.notify();
        let back = match &popover {
            Popover::Sort => Some(Control::Sort),
            Popover::Plus => Some(Control::Plus),
            Popover::Link { by_key: true, .. } => Some(Control::NoteMore),
            Popover::Link { by_key: false, .. } => None,
            Popover::NoteMenu(_) => Some(Control::NoteMore),
            Popover::Picker {
                space,
                from: PickerFrom::Row,
                ..
            }
            | Popover::RowMenu(space)
            | Popover::RowRename { space, .. } => Some(Control::RowMore(*space)),
            Popover::Picker {
                from: PickerFrom::Heading,
                ..
            } => None,
            Popover::Manage => Some(Control::Manage),
            Popover::FolderMenu(_)
            | Popover::FolderRename { .. }
            | Popover::PickMenu(_)
            | Popover::PickPicker { .. } => None,
            Popover::SaveFilter { at: None, .. } => Some(Control::SaveFilter),
            Popover::SaveFilter { at: Some(k), .. } => Some(Control::Saved(*k)),
            Popover::Menu(tag) | Popover::Rename { tag, .. } | Popover::Delete(tag) => {
                Some(Control::Chip(*tag))
            }
        };
        // The picks' menu and pickers hand the keys back to the bar, where
        // the picks are, so a `Delete` after `Esc` trashes them and never
        // reaches the open note.
        if by_key && matches!(popover, Popover::PickMenu(_) | Popover::PickPicker { .. }) {
            window.focus(&self.list_focus, cx);
            return;
        }
        let home = self.keys_home(cx);
        if by_key {
            match (back, home) {
                (Some(Control::RowMore(space)), _) if !self.row_shows(space, cx) => {
                    window.focus(&self.list_focus, cx)
                }
                (Some(control), _) => self.controls.focus(control, window, cx),
                (None, Some(home)) => window.focus(&home, cx),
                (None, None) => {}
            }
            return;
        }
        let list = self.list_focus.clone();
        // A press on `+ Tag`, or beside a row's field, takes no keys, so
        // the closed picker's or field's would keep them.
        let field = popover.field().map(|field| field.focus_handle(cx));
        let picker = match popover {
            Popover::Picker { picker, .. }
            | Popover::Link { picker, .. }
            | Popover::PickPicker { picker, .. } => Some(picker),
            _ => None,
        };
        cx.defer_in(window, move |page, window, cx| {
            let lost = window.focused(cx).is_none()
                || picker.is_some_and(|picker| picker.read(cx).is_focused(window, cx))
                || field.is_some_and(|field| field.is_focused(window))
                || page
                    .controls
                    .focused(window)
                    .is_some_and(Control::in_popover);
            // The same press may have opened another, which took the keys.
            if lost && page.popover.is_none() {
                window.focus(home.as_ref().unwrap_or(&list), cx);
            }
        });
    }

    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.share_ask.is_some() {
            self.answer_share(false, window, cx);
        } else if self.details.open.is_some() {
            self.close_details(true, window, cx);
        } else if self.popover.is_some() {
            self.close_popover(true, window, cx);
        } else if self.filter_open {
            self.filter_open = false;
            cx.notify();
            window.focus(&self.list_focus, cx);
        } else if let Some(home) = self.keys_home(cx) {
            window.focus(&home, cx);
        }
    }

    /// The tags the filter panel has a chip for: the ones a note the bar
    /// can list carries, the picked ones, so a filter always has a chip to
    /// clear it by, and the one being renamed or deleted from the tag list,
    /// whose field or confirm stands at its chip.
    pub(super) fn chip_tags<'a>(
        &self,
        library: &'a AppLibrary,
        carried: &'a Carried,
    ) -> impl Iterator<Item = &'a Tag> {
        let open = self.popover.as_ref().and_then(Popover::chip);
        let trash = self.filter.trash;
        let picked = self.filter.tags.clone();
        library.tags().filter(move |tag| {
            carried.on(tag.id(), trash) || open == Some(tag.id()) || picked.contains(&tag.id())
        })
    }

    /// The Filter card under the bar's top row: a header with Clear and
    /// close, the kind of note, what else to show, the tags with live
    /// counts, saving and studying the filter, and the saved filters.
    pub(super) fn filter_panel(
        &mut self,
        carried: &Carried,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (tags, live_counts) = {
            let library = self.library.read(cx);
            let mut tags: Vec<(TagId, SharedString, TagColor)> = self
                .chip_tags(library, carried)
                .map(|tag| (tag.id(), tag.name().as_str().to_owned().into(), tag.color()))
                .collect();
            // The most used first. Picking one doesn't move any, so a chip
            // stays under the pointer.
            tags.sort_by_key(|(id, _, _)| std::cmp::Reverse(carried.active(*id)));
            let (_, counts) = super::filter_strip::live_tag_counts(
                library,
                &self.filter,
                self.changed_by_ai.as_ref(),
            );
            (tags, counts)
        };
        let (hover, accent) = (theme.hover, theme.accent);
        let has_filter = self.filter.kind.is_some()
            || !self.filter.tags.is_empty()
            || self.filter.favorites
            || self.filter.scratch
            || self.filter.trash;

        // A section's name on the left of its line, which gives way to
        // what stands on the right.
        let section = |title: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.muted)
                .child(title)
        };
        let divider = || div().flex_none().h(px(1.)).mx(px(-10.)).bg(theme.edge);

        // 1. The header: its name, Clear while anything narrows, and close.
        let clear = has_filter.then(|| {
            div()
                .id("fp-clear-all")
                .role(Role::Button)
                .aria_label("Clear all filters")
                .flex()
                .flex_none()
                .items_center()
                .h(px(22.))
                .px(px(7.))
                .rounded(px(5.))
                .text_size(px(11.))
                .text_color(accent)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child("Clear")
                .on_click(cx.listener(|page, _, _, cx| {
                    page.clear_filters();
                    cx.notify();
                }))
        });
        let close = div()
            .id("fp-done")
            .role(Role::Button)
            .aria_label("Close the filter")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(22.))
            .rounded(px(5.))
            .font_family(CAPTION_FONT)
            .text_size(px(9.))
            .text_color(theme.muted)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(GLYPH_CLOSE)
            .on_click(cx.listener(|page, _, window, cx| {
                page.filter_open = false;
                page.popover = None;
                window.focus(&page.list_focus, cx);
                cx.notify();
            }));
        let header = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Filter"),
            )
            .children(clear)
            .child(close);

        // 2. The kind of note: All | Pages (toggle 0) | Spaces (toggle 1) |
        // PDFs (toggle 5).
        let seg_items: [(Option<Layout>, &'static str, Option<usize>); 4] = [
            (None, "All", None),
            (Some(Layout::Pages), "Pages", Some(0)),
            (Some(Layout::Canvas), "Spaces", Some(1)),
            (Some(Layout::Pdf), "PDFs", Some(5)),
        ];
        let seg_buttons: Vec<AnyElement> = seg_items
            .into_iter()
            .map(|(kind, label, toggle_ix)| {
                let active = self.filter.kind == kind;
                let mut btn = div()
                    .id(SharedString::from(format!("fp-kind-{label}")))
                    .role(Role::CheckBox)
                    .aria_label(label)
                    .aria_toggled(if active {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .h(px(24.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .text_size(px(11.))
                    .font_weight(if active {
                        gpui::FontWeight::SEMIBOLD
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_color(if active { theme.text } else { theme.muted })
                    .cursor_pointer()
                    .when(active, |b| b.bg(theme.surface).shadow_xs())
                    .when(!active, |b| b.hover(move |s| s.text_color(theme.text)))
                    .child(label);
                if let Some(k) = toggle_ix {
                    let handle = self.controls.handle(Control::Toggle(k), cx);
                    btn = btn
                        .track_focus(&handle)
                        .focus_visible(move |s| s.border_color(accent))
                        .child(probe("filter-toggle", k));
                }
                btn.on_click(cx.listener(move |page, _, _, cx| {
                    page.filter.kind = match kind {
                        None => None,
                        Some(k) => (page.filter.kind != Some(k)).then_some(k),
                    };
                    page.clear_notice(cx);
                    page.popover = None;
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect();
        let type_seg = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(theme.selected)
            .children(seg_buttons);

        // 3. What else to show: Scratch (toggle 3), Trash (toggle 4), and
        // Changed by AI (toggle 6). Favorites (toggle 2) is the Starred row
        // at the top of the tree.
        let flag_items: [(usize, &'static str, bool); 3] = [
            (3, "Scratch", self.filter.scratch),
            (4, "Trash", self.filter.trash),
            (6, "Changed by AI", self.changed_by_ai.is_some()),
        ];
        let flag_buttons: Vec<AnyElement> = flag_items
            .into_iter()
            .map(|(k, label, picked)| {
                let handle = self.controls.handle(Control::Toggle(k), cx);
                div()
                    .id(SharedString::from(format!("filter-{}", TOGGLES[k].1)))
                    .track_focus(&handle)
                    .role(Role::CheckBox)
                    .aria_label(TOGGLES[k].0)
                    .aria_toggled(if picked {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .relative()
                    .flex()
                    // Changed by AI keeps its whole name; the short ones share
                    // what is left.
                    .map(|b| if k == 6 { b.flex_none() } else { b.flex_1() })
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .h(px(24.))
                    .px(px(if k == 6 { 9. } else { 6. }))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if picked { accent } else { theme.border })
                    .when(picked, |b| b.bg(theme.accent_soft))
                    .text_size(px(11.))
                    .text_color(if picked { accent } else { theme.muted })
                    .cursor_pointer()
                    .when(!picked, |b| {
                        b.hover(move |s| s.bg(hover).text_color(theme.text))
                    })
                    .focus_visible(move |s| s.border_color(accent))
                    .child(probe("filter-toggle", k))
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        match k {
                            3 => page.filter.scratch = !page.filter.scratch,
                            6 => page.set_changed_by_ai(!picked, cx),
                            _ => page.filter.trash = !page.filter.trash,
                        }
                        page.clear_notice(cx);
                        page.popover = None;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let flags_row = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .children(flag_buttons);

        // 4. The tags, each a chip with how many listed notes carry it.
        let chips: Vec<AnyElement> = tags
            .into_iter()
            .enumerate()
            .map(|(k, (tag, name, color))| {
                let count = live_counts.get(&tag).copied().unwrap_or(0);
                self.filter_chip(k, tag, name, color, count, carried, theme, cx)
            })
            .collect();
        let has_tags = !chips.is_empty();
        let manage = self.controls.handle(Control::Manage, cx);
        let manage_open = matches!(self.popover, Some(Popover::Manage));
        let manage_popup = manage_open.then(|| {
            div().absolute().top_full().right_0().child(popup_frame(
                self.manage_menu(carried, theme, cx),
                Anchor::TopRight,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        let more = div()
            .relative()
            .flex_none()
            .child(
                div()
                    .id("filter-manage")
                    .track_focus(&manage)
                    .role(Role::Button)
                    .aria_label("Manage tags")
                    .aria_expanded(manage_open)
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(22.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .when(manage_open, |more| more.bg(theme.selected))
                    .focus_visible(move |s| s.border_color(accent))
                    .child(GLYPH_MORE)
                    .child(probe("filter-manage", 0))
                    .capture_any_mouse_down(cx.listener(|page, _, _, _| {
                        page.pressed_open = matches!(page.popover, Some(Popover::Manage));
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, event: &ClickEvent, window, cx| {
                        if matches!(page.popover, Some(Popover::Manage)) {
                            page.close_popover(true, window, cx);
                            return;
                        }
                        if page.pressed_open && !matches!(event, ClickEvent::Keyboard(_)) {
                            return;
                        }
                        page.popover = Some(Popover::Manage);
                        page.manage_color = None;
                        page.clear_notice(cx);
                        let first = page.library.read(cx).tags().next().map(|tag| tag.id());
                        if let Some(first) = first {
                            page.controls
                                .focus(Control::ManageRename(first), window, cx);
                        }
                        cx.notify();
                    })),
            )
            .children(manage_popup);

        // All or any of the picked tags: it only means something once two
        // are picked.
        let match_toggle = (self.filter.tags.len() >= 2).then(|| {
            let option = |id: &'static str, label: &'static str, mode: TagMatch| {
                let on = self.filter.tag_match == mode;
                div()
                    .id(id)
                    .role(Role::RadioButton)
                    .aria_label(format!("Match {label} picked tags"))
                    .aria_selected(on)
                    .flex()
                    .items_center()
                    .h(px(18.))
                    .px(px(6.))
                    .rounded(px(4.))
                    .text_size(px(10.5))
                    .text_color(if on { theme.text } else { theme.muted })
                    .cursor_pointer()
                    .when(on, |b| b.bg(theme.surface).shadow_xs())
                    .child(label)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.filter.tag_match = mode;
                        cx.notify();
                    }))
            };
            div()
                .id("fp-logic-toggle")
                .role(Role::RadioGroup)
                .aria_label("Match")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(1.))
                .p(px(2.))
                .rounded(px(6.))
                .bg(theme.selected)
                .child(option("fp-match-all", "all", TagMatch::All))
                .child(option("fp-match-any", "any", TagMatch::Any))
        });
        let tags_head = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(section("Tags"))
            .children(match_toggle)
            .child(more);
        // Many tags scroll up and down inside the card, so the tree stays
        // in sight under it.
        let tag_list = div()
            .id("filter-tag-list")
            .relative()
            .max_h(px(160.))
            .overflow_y_scroll()
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.))
                    .child(probe("filter-chips", chips.len()))
                    .children(chips),
            );

        let save = self.save_filter_button(theme, cx);
        let study_filtered = (!self.filter.tags.is_empty() && !self.filter.trash).then(|| {
            let picked_tags: Vec<TagId> = self.filter.tags.iter().copied().collect();
            let (title, spaces): (String, Vec<SpaceId>) = {
                let library = self.library.read(cx);
                let title = if picked_tags.len() == 1 {
                    library
                        .tag(picked_tags[0])
                        .map(|t| format!("#{}", t.name().as_str()))
                        .unwrap_or_else(|| "Tag".to_owned())
                } else {
                    format!("{} tags", picked_tags.len())
                };
                let spaces = library
                    .notes(&self.filter)
                    .into_iter()
                    .filter(|s| s.is_active() && s.layout() != Layout::Pdf)
                    .map(Space::id)
                    .collect();
                (title, spaces)
            };
            let handle = self.controls.handle(Control::StudyFiltered, cx);
            let label = format!("Study {title}");
            div()
                .id("filter-study-tags")
                .track_focus(&handle)
                .role(Role::Button)
                .aria_label(label.clone())
                .relative()
                .flex()
                .min_w_0()
                .items_center()
                .justify_center()
                .h(px(26.))
                .px(px(10.))
                .rounded(px(7.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_size(px(11.5))
                .text_color(theme.text)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .focus_visible(move |s| s.border_color(accent))
                .child(div().min_w_0().truncate().child(label))
                .child(probe("filter-study-tags", 0))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.start_multi_review(
                        title.clone(),
                        spaces.clone(),
                        super::review::ReviewMode::Due,
                        window,
                        cx,
                    );
                }))
                .into_any_element()
        });

        // 5. The saved filters.
        let saved_count = self.workspace.read(cx).saved_filters().len();
        let saved_list = self.saved_rows(theme, window, cx);

        div()
            .id("notes-filter-card")
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(10.))
            .mx(px(8.))
            .mb(px(8.))
            .px(px(10.))
            .pt(px(8.))
            .pb(px(10.))
            .rounded(px(10.))
            .bg(theme.raised)
            .border_1()
            .border_color(theme.border)
            .shadow_sm()
            .child(header)
            .child(type_seg)
            .child(flags_row)
            .when(has_tags, |panel| {
                panel.child(divider()).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .child(tags_head)
                        .child(tag_list),
                )
            })
            .when(study_filtered.is_some() || save.is_some(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .children(save)
                        .children(study_filtered),
                )
            })
            .when(saved_list.is_some(), |panel| {
                panel.child(divider()).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(section("Saved filters"))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(10.5))
                                        .text_color(theme.faint)
                                        .child(saved_count.to_string()),
                                ),
                        )
                        .children(saved_list),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn filter_chip(
        &mut self,
        k: usize,
        tag: TagId,
        name: SharedString,
        color: TagColor,
        live_count: usize,
        carried: &Carried,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(Popover::Rename {
            tag: renaming,
            field,
            ..
        }) = &self.popover
            && *renaming == tag
        {
            return div()
                .relative()
                .w(px(160.))
                .child(field.clone())
                .child(probe("tag-rename-field", 0))
                .into_any_element();
        }
        let handle = self.controls.handle(Control::Chip(tag), cx);
        let picked = self.filter.tags.contains(&tag);
        let accent = theme.accent;
        let dot = theme.tag_dot(color);
        let dim = self.filter.tag_match == TagMatch::All
            && !self.filter.tags.is_empty()
            && !picked
            && live_count == 0;
        let menu_open = matches!(
            &self.popover,
            Some(Popover::Menu(at) | Popover::Delete(at)) if *at == tag
        );
        let hover = theme.hover;
        let popup = match &self.popover {
            Some(Popover::Menu(at)) if *at == tag => Some(self.chip_menu(theme, cx)),
            Some(Popover::Delete(at)) if *at == tag => {
                Some(self.delete_confirm(tag, carried.all(tag), theme, cx))
            }
            _ => None,
        }
        .map(|body| {
            div().absolute().top_full().left_0().child(popup_frame(
                body,
                Anchor::TopLeft,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        div()
            .relative()
            .child(
                pill(format!("filter-tag-{tag}"), theme)
                    .track_focus(&handle)
                    .role(Role::CheckBox)
                    .aria_label(name.clone())
                    .aria_toggled(if picked {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .key_context(CHIP)
                    .group(FILTER_CHIP)
                    .h(px(24.))
                    .pl(px(7.))
                    .pr(px(3.))
                    .gap(px(5.))
                    .rounded(px(6.))
                    .border_color(gpui::transparent_black())
                    .text_size(px(11.5))
                    .when(picked, |chip| {
                        chip.bg(theme.selected)
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .when(!picked, |chip| {
                        chip.text_color(theme.muted)
                            .hover(move |s| s.bg(hover).text_color(theme.text))
                    })
                    .when(dim, |chip| chip.opacity(0.4))
                    .focus_visible(move |s| s.border_color(accent))
                    .cursor_pointer()
                    .child(div().flex_none().size(px(6.)).rounded(px(3.)).bg(dot))
                    .child(probe("filter-tag", k))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(132.))
                            .truncate()
                            .child(format!("#{name}")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .font_weight(gpui::FontWeight::NORMAL)
                            .text_color(theme.faint)
                            .child(live_count.to_string()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("filter-tag-menu-{tag}")))
                            .relative()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.))
                            .rounded(px(9.))
                            .font_family(CAPTION_FONT)
                            .text_size(px(7.))
                            .opacity(if menu_open { 0.9 } else { 0.3 })
                            .group_hover(FILTER_CHIP, |s| s.opacity(0.75))
                            .hover(|s| s.opacity(1.).bg(gpui::black().opacity(0.08)))
                            .child(GLYPH_DOWN)
                            .child(probe("filter-tag-menu", k))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                // Or the press would focus the chip after the
                                // menu took the keys.
                                window.prevent_default();
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                cx.stop_propagation();
                                if matches!(page.popover, Some(Popover::Menu(at)) if at == tag) {
                                    page.close_popover(true, window, cx);
                                } else {
                                    page.open_menu(tag, window, cx);
                                }
                            })),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if !page.filter.tags.remove(&tag) {
                            page.filter.tags.insert(tag);
                        }
                        page.clear_notice(cx);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |page, _, window, cx| {
                            // Or the press would focus the chip after the
                            // menu took the keys.
                            window.prevent_default();
                            page.open_menu(tag, window, cx)
                        }),
                    )
                    .on_action(cx.listener(move |page, _: &TagMenu, window, cx| {
                        page.open_menu(tag, window, cx)
                    }))
                    .on_action(cx.listener(move |page, _: &RenameTag, window, cx| {
                        page.start_rename(tag, window, cx)
                    }))
                    .on_action(cx.listener(move |page, _: &DeleteTag, window, cx| {
                        page.ask_delete(tag, window, cx)
                    })),
            )
            .children(popup)
            .into_any_element()
    }

    pub(super) fn open_menu(&mut self, tag: TagId, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = Some(Popover::Menu(tag));
        self.clear_notice(cx);
        self.controls.focus(Control::MenuRename, window, cx);
        cx.notify();
    }

    fn chip_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(tag) = self.popover.as_ref().and_then(Popover::chip) else {
            return div().into_any_element();
        };
        let (picked, auto) = self
            .library
            .read(cx)
            .tag(tag)
            .map_or((None, TagColor::Blue), |tag| {
                (tag.picked_color(), TagColor::from_name(&tag.key()))
            });
        let study = self.controls.handle(Control::MenuStudy, cx);
        let rename = self.controls.handle(Control::MenuRename, cx);
        let delete = self.controls.handle(Control::MenuDelete, cx);
        let swatches = self.swatches(tag, picked, auto, theme, cx);
        div()
            .flex()
            .flex_col()
            .w(px(200.))
            .gap(px(2.))
            .child(
                menu_item("tag-menu-study", "Study cards", &study, theme)
                    .child(probe("tag-menu-study", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.popover = None;
                        let (title, spaces) = {
                            let library = page.library.read(cx);
                            let title = library
                                .tag(tag)
                                .map(|t| format!("#{}", t.name().as_str()))
                                .unwrap_or_else(|| "Tag".to_owned());
                            let spaces: Vec<SpaceId> = library
                                .active()
                                .filter(|s| s.layout() != Layout::Pdf && s.tags().contains(&tag))
                                .map(Space::id)
                                .collect();
                            (title, spaces)
                        };
                        page.start_multi_review(
                            title,
                            spaces,
                            super::review::ReviewMode::Due,
                            window,
                            cx,
                        );
                    })),
            )
            .child(
                menu_item("tag-menu-rename", "Rename", &rename, theme)
                    .child(probe("tag-menu-rename", 0))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.start_rename(tag, window, cx)),
                    ),
            )
            .child(
                menu_item("tag-menu-delete", "Delete\u{2026}", &delete, theme)
                    .child(probe("tag-menu-delete", 0))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.ask_delete(tag, window, cx)),
                    ),
            )
            .child(
                div()
                    .px(px(8.))
                    .pt(px(6.))
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child("Colour"),
            )
            .child(swatches)
            .into_any_element()
    }

    /// A swatch per colour and one for the colour its name gives, which
    /// recolour `tag`. `picked` is its picked colour, and `auto` its name's.
    fn swatches(
        &mut self,
        tag: TagId,
        picked: Option<TagColor>,
        auto: TagColor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let swatches: Vec<AnyElement> = TagColor::ALL
            .into_iter()
            .map(Some)
            .chain([None])
            .enumerate()
            .map(|(k, color)| {
                let handle = self.controls.handle(Control::Swatch(k), cx);
                let shown = color.unwrap_or(auto);
                let (fill, text) = theme.tag(shown);
                let on = picked == color;
                let label = match color {
                    Some(color) => color.label(),
                    None => "From its name",
                };
                div()
                    .id(SharedString::from(format!("tag-swatch-{k}")))
                    .track_focus(&handle)
                    .role(Role::RadioButton)
                    .aria_label(label)
                    .aria_selected(on)
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(20.))
                    .rounded(px(10.))
                    .bg(fill)
                    .border_2()
                    .border_color(if on { text } else { fill })
                    .focus_visible(move |s| s.border_color(accent))
                    .text_size(px(9.))
                    .text_color(text)
                    .when(color.is_none(), |swatch| swatch.child("A"))
                    .child(probe("tag-swatch", k))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit(cx, |library, _| {
                            let _ = library.set_tag_color(tag, color);
                        });
                    }))
                    .into_any_element()
            })
            .collect();
        div()
            .id("tag-swatches")
            .role(Role::RadioGroup)
            .aria_label("Colour")
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .px(px(8.))
            .py(px(6.))
            .children(swatches)
            .into_any_element()
    }

    fn manage_menu(
        &mut self,
        carried: &Carried,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        type Row = (
            TagId,
            SharedString,
            usize,
            TagColor,
            Option<TagColor>,
            TagColor,
        );
        let tags: Vec<Row> = self
            .library
            .read(cx)
            .tags()
            .map(|tag| {
                (
                    tag.id(),
                    tag.name().as_str().to_owned().into(),
                    carried.active(tag.id()),
                    tag.color(),
                    tag.picked_color(),
                    TagColor::from_name(&tag.key()),
                )
            })
            .collect();
        if self
            .manage_color
            .is_some_and(|open| !tags.iter().any(|row| row.0 == open))
        {
            self.manage_color = None;
        }
        let rows: Vec<AnyElement> = tags
            .into_iter()
            .enumerate()
            .map(|(k, (tag, name, count, color, picked, auto))| {
                let rename = self.controls.handle(Control::ManageRename(tag), cx);
                let delete = self.controls.handle(Control::ManageDelete(tag), cx);
                let colour = self.controls.handle(Control::ManageColor(tag), cx);
                let open = self.manage_color == Some(tag);
                let swatches = open.then(|| {
                    let swatches = self.swatches(tag, picked, auto, theme, cx);
                    div().pl(px(22.)).child(swatches)
                });
                let (fill, text) = theme.tag(color);
                let accent = theme.accent;
                let dot = div()
                    .id(SharedString::from(format!("manage-colour-{tag}")))
                    .track_focus(&colour)
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!(
                        "Colour of {name}: {}",
                        color.label()
                    )))
                    .aria_expanded(open)
                    .relative()
                    .flex_none()
                    .size(px(16.))
                    .rounded(px(8.))
                    .bg(fill)
                    .border_2()
                    .border_color(if open { text } else { fill })
                    .focus_visible(move |s| s.border_color(accent))
                    .cursor_pointer()
                    .child(probe("manage-colour", k))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.manage_color = (page.manage_color != Some(tag)).then_some(tag);
                        cx.notify();
                    }));
                let link = |id: String, label, handle: &FocusHandle| {
                    let (hover, accent) = (theme.hover, theme.accent);
                    div()
                        .id(SharedString::from(id))
                        .track_focus(handle)
                        .role(Role::Button)
                        .aria_label(label)
                        .relative()
                        .flex_none()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .hover(move |s| s.bg(hover))
                        .focus_visible(move |s| s.border_color(accent))
                        .child(label)
                };
                let line = div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(30.))
                    .pl(px(8.))
                    .child(dot)
                    .child(div().flex_1().min_w_0().pl(px(4.)).truncate().child(name))
                    .child(
                        div()
                            .flex_none()
                            .pr(px(6.))
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child(match count {
                                0 => "In the Trash".to_owned(),
                                1 => "1 note".to_owned(),
                                n => format!("{n} notes"),
                            }),
                    )
                    .child(
                        link(format!("manage-rename-{tag}"), "Rename", &rename)
                            .child(probe("manage-rename", k))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.start_rename(tag, window, cx)
                            })),
                    )
                    .child(
                        link(format!("manage-delete-{tag}"), "Delete", &delete)
                            .child(probe("manage-delete", k))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.ask_delete(tag, window, cx)
                            })),
                    );
                div()
                    .flex()
                    .flex_col()
                    .child(line)
                    .children(swatches)
                    .into_any_element()
            })
            .collect();
        div()
            .id("manage-tags")
            .flex()
            .flex_col()
            .w(px(320.))
            .max_h(px(360.))
            .overflow_y_scroll()
            .child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child("Tags"),
            )
            .children(rows)
            .into_any_element()
    }

    fn delete_confirm(
        &mut self,
        tag: TagId,
        count: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self
            .library
            .read(cx)
            .tag(tag)
            .map_or(String::new(), |tag| tag.name().as_str().to_owned());
        let carried = match count {
            1 => "1 note carries it. It keeps everything else.".to_owned(),
            n => format!("{n} notes carry it. They keep everything else."),
        };
        let keep = self.controls.handle(Control::KeepTag, cx);
        let delete = self.controls.handle(Control::ConfirmDelete, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .w(px(260.))
            .p(px(6.))
            .child(
                div()
                    .text_size(px(14.))
                    .child(format!("Delete the tag {}?", quoted(&name))),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(carried),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        popover_button("delete-keep", "Cancel", &keep, theme)
                            .child(probe("delete-keep", 0))
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.close_popover(true, window, cx)
                            })),
                    )
                    .child(
                        popover_button("delete-confirm", "Delete", &delete, theme)
                            .text_color(theme.ink_red)
                            .child(probe("delete-confirm", 0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.delete_tag(tag, &name, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn ask_delete(&mut self, tag: TagId, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = Some(Popover::Delete(tag));
        self.clear_notice(cx);
        // So a stray Enter keeps the tag.
        self.controls.focus(Control::KeepTag, window, cx);
        cx.notify();
    }

    fn delete_tag(&mut self, tag: TagId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = None;
        self.filter.tags.remove(&tag);
        let mut deleted = Err(flumen_model::Refused);
        self.edit(cx, |library, _| deleted = library.delete_tag(tag));
        if deleted.is_ok() {
            self.saved_tag_gone(tag, None, cx);
        }
        self.notice = deleted
            .is_ok()
            .then(|| Notice::Brief(format!("Deleted the tag {}.", quoted(name))));
        window.focus(&self.list_focus, cx);
    }

    fn start_rename(&mut self, tag: TagId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self
            .library
            .read(cx)
            .tag(tag)
            .map(|tag| tag.name().as_str().to_owned())
        else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new("Tag name", cx).compact();
            field.set_text(&name, cx);
            field
        });
        cx.subscribe_in(
            &field,
            window,
            move |page, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                page.apply_rename(tag, &text, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.clear_notice(cx);
            page.close_popover(true, window, cx);
        })
        .detach();
        // A rename can merge two tags, so only Enter applies it.
        let _blur = cx.on_blur(&field.focus_handle(cx), window, |page, window, cx| {
            if matches!(page.popover, Some(Popover::Rename { .. })) {
                page.popover = None;
                page.clear_notice(cx);
                cx.notify();
                if window.focused(cx).is_none() {
                    window.focus(&page.list_focus, cx);
                }
            }
        });
        window.focus(&field.focus_handle(cx), cx);
        self.clear_notice(cx);
        self.popover = Some(Popover::Rename { tag, field, _blur });
        cx.notify();
    }

    fn apply_rename(
        &mut self,
        tag: TagId,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let refused = match TagName::parse(text) {
            Ok(name) => Ok(name),
            Err(TagNameError::Blank) => Err("A tag needs a name.".to_owned()),
            Err(TagNameError::TooLong) => Err(format!(
                "A tag name holds at most {TAG_NAME_MAX} characters."
            )),
        };
        let name = match refused {
            Ok(name) => name,
            Err(why) => {
                self.notice = Some(Notice::Brief(why));
                // Enter blurred the field, which stays open for a fix.
                if let Some(Popover::Rename { field, .. }) = &self.popover {
                    window.focus(&field.focus_handle(cx), cx);
                }
                cx.notify();
                return;
            }
        };
        self.popover = None;
        // Renaming a tag to the AI tag's name shares its notes with AI
        // apps, so it asks first, as a move into a shared folder does.
        let scope = super::ai_share::bar_scope(cx);
        let shares =
            super::ai_share::tag_rename_shares(self.library.read(cx), tag, name.as_str(), &scope);
        if shares > 0 {
            let notes = match shares {
                1 => "1 note".to_owned(),
                n => format!("{n} notes"),
            };
            let question = (
                format!("Share {notes} with AI apps?"),
                format!(
                    "#{} is the tag that shares notes with AI apps, so connected AI apps will see the {notes} this tag is on.",
                    name.as_str()
                ),
            );
            self.ask_share(
                question,
                super::ai_share::ShareMove::RenameTag { tag, name },
                window,
                cx,
            );
            return;
        }
        self.rename_tag_now(tag, name, window, cx);
    }

    /// Renames `tag` to `name`, merging it into a tag of that name.
    pub(super) fn rename_tag_now(
        &mut self,
        tag: TagId,
        name: TagName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self
            .library
            .read(cx)
            .tag(tag)
            .map(|tag| tag.name().as_str().to_owned());
        let mut renamed = Err(flumen_model::Refused);
        self.edit(cx, |library, _| renamed = library.rename_tag(tag, &name));
        let survivor = match renamed {
            // Note history keeps the names a note's tags had, not a tag's
            // own renames, so the notice is where one is taken back.
            Ok(Renamed::InPlace) => {
                match old.as_deref().map(TagName::from_stored) {
                    Some(Ok(before)) if before.as_str() != name.as_str() => {
                        let text = format!(
                            "Renamed {} to {}.",
                            quoted(before.as_str()),
                            quoted(name.as_str())
                        );
                        self.offer_undo(
                            text,
                            super::bar_tree::TreeUndo::TagRename { tag, before },
                            cx,
                        );
                    }
                    _ => self.clear_notice(cx),
                }
                tag
            }
            Err(_) => {
                self.clear_notice(cx);
                tag
            }
            Ok(Renamed::Merged { into }) => {
                if self.filter.tags.remove(&tag) {
                    self.filter.tags.insert(into);
                }
                self.saved_tag_gone(tag, Some(into), cx);
                self.notice = Some(Notice::Brief(format!(
                    "Merged {} into {}.",
                    quoted(old.as_deref().unwrap_or_default()),
                    quoted(name.as_str())
                )));
                into
            }
        };
        self.controls.focus(Control::Chip(survivor), window, cx);
        cx.notify();
    }
}
