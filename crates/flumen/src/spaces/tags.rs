//! Tags in the notes bar: a row's tag picker, the filter panel with its
//! toggles and a chip per tag, and renaming, recolouring, and deleting a
//! tag from its chip.
//!
//! The bar's controls take the keys by `Tab` and `Shift+Tab` and act on
//! `Enter` or `Space`.

use crate::i18n::{tr, tx};
use std::collections::{BTreeSet, HashMap, HashSet};

use flumen_model::{
    FolderId, Layout, Renamed, Space, SpaceId, TAG_NAME_MAX, Tag, TagColor, TagId, TagMatch,
    TagName, TagNameError,
};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, MouseButton,
    Role, SharedString, Stateful, Subscription, Toggled, Window, actions, div, prelude::*, px,
};

use super::bar_pick::{PICK_KEYS, Pick};
use super::row_menu::NoteItem;
use super::{Notice, SpacesPage, TOGGLES, display_title};
use crate::keys;
use crate::picker::{Dismissed, Listed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{self, KeyBinding};
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Submitted, TextField, on_left};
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
        // On a row of the tree, a folder's or a note's.
        KeyBinding::new("shift-f10", RowMenu, Some(PICK_KEYS)),
        KeyBinding::new("menu", RowMenu, Some(PICK_KEYS)),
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
    /// A folder row's `...`.
    FolderMore(FolderId),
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
    /// A note's details line, and its dialog's Add name and Add detail
    /// and each other name's and detail's buttons, by place.
    DetailsLine,
    DetailsAddName,
    DetailsAddDetail,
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
            Control::FolderMore(id) => format!("folder-more:{:?}", library.folder_path(id)),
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
            Control::DetailsAddName => "details-add-name".into(),
            Control::DetailsAddDetail => "details-add-detail".into(),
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
    /// A row's menu, so closing the Tags dialog gives the keys to the
    /// row's `...`.
    Row,
    /// The tag strip below a note page's or note space's title, or the
    /// note's own menu.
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
    /// The bar's sort menu.
    Sort,
    /// The bar's `+` menu.
    Plus,
    /// A note's task picker, from its menu's Link to a task, or its folder
    /// picker (`folders`), from Move to folder, at its row (`row`) or at
    /// its corner, and whether closing it by a key gives the keys back to
    /// the `...`, not to where they live, the editor or a review.
    Link {
        picker: Entity<Picker>,
        space: SpaceId,
        by_key: bool,
        folders: bool,
        row: bool,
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
    /// A note's name in its tree row, turned into a field by `F2` or the
    /// row's Rename.
    NoteRename {
        space: SpaceId,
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
            | Popover::Picker {
                space,
                from: PickerFrom::Row,
                ..
            }
            | Popover::Link {
                space, row: true, ..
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
            | Popover::NoteRename { field, .. }
            | Popover::SaveFilter { field, .. } => Some(field),
            _ => None,
        }
    }

    /// The picker that stands at a row, while it is open: the task or
    /// folder picker. The tags' is the Tags dialog.
    pub(super) fn row_picker(&self) -> Option<&Entity<Picker>> {
        match self {
            Popover::Link {
                picker, row: true, ..
            } => Some(picker),
            _ => None,
        }
    }

    /// The Tags dialog's picker for `space`, while it is open.
    pub(super) fn heading_picker(&self, space: SpaceId) -> Option<&Entity<Picker>> {
        match self {
            Popover::Picker {
                picker, space: at, ..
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
            Popover::Link {
                space,
                folders: false,
                ..
            } => format!("link:{}", space_name(library, *space)),
            Popover::Link { space, .. } => format!("move:{}", space_name(library, *space)),
            Popover::NoteMenu(space) => format!("note-menu:{}", space_name(library, *space)),
            Popover::Menu(tag) => format!("menu:{}", name(*tag)),
            Popover::FolderMenu(folder) => {
                format!("folder-menu:{:?}", library.folder_path(*folder))
            }
            Popover::FolderRename { folder, .. } => {
                format!("folder-rename:{:?}", library.folder_path(*folder))
            }
            Popover::NoteRename { space, .. } => {
                format!("row-rename:{}", space_name(library, *space))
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
    trcf!("quoted name", "\u{201c}{name}\u{201d}", name = name)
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
        title: trf!("Create tag {name}", name = quoted(typed.as_str())).into(),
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
    menu_item_icon(id, label, None, handle, theme)
}

/// `menu_item` with the design's 16 px icon before its words, as every
/// menu of the design draws its items: the shared menu row, red under
/// the pointer when it deletes or throws away.
pub(crate) fn menu_item_icon(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: Option<crate::editor::icons::Glyph>,
    handle: &FocusHandle,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    use crate::context_menu::{is_danger, menu_lead, menu_line};
    let label: SharedString = label.into();
    let danger = is_danger(&label);
    let press = theme.press;
    let line = div()
        .id(id.into())
        .role(Role::MenuItem)
        .cursor_pointer()
        .aria_label(label.clone())
        .track_focus(handle);
    menu_line(line, true, danger, theme)
        .focus_visible(move |s| s.bg(press))
        .children(icon.map(|glyph| menu_lead(glyph, true, danger, theme)))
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
                tr("Find or create a tag"),
                tr("No tag matches."),
                ("tag-picker-field", "tag-picker-item"),
                move |query, cx| tag_rows(library.read(cx), space, query),
                window,
                cx,
            )
            .in_dialog(tr("Add"), cx)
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
        // In the tags dialog a tag's field and its question stand in its
        // row, so they go back to the list.
        if by_key
            && !self.filter_open
            && let Popover::Rename { tag, .. } | Popover::Delete(tag) = &popover
        {
            let from = match &popover {
                Popover::Rename { .. } => Control::ManageRename(*tag),
                _ => Control::ManageDelete(*tag),
            };
            self.popover = Some(Popover::Manage);
            self.controls.focus(from, window, cx);
            return;
        }
        let back = match &popover {
            Popover::Sort => Some(Control::Sort),
            Popover::Plus => Some(Control::Plus),
            Popover::Link {
                space, row: true, ..
            } => Some(Control::RowMore(*space)),
            Popover::Link { by_key: true, .. } => Some(Control::NoteMore),
            Popover::Link { by_key: false, .. } => None,
            Popover::NoteMenu(_) => Some(Control::NoteMore),
            Popover::Picker {
                space,
                from: PickerFrom::Row,
                ..
            }
            | Popover::RowMenu(space)
            | Popover::NoteRename { space, .. } => Some(Control::RowMore(*space)),
            Popover::Picker {
                from: PickerFrom::Heading,
                ..
            } => None,
            Popover::Manage => self.filter_open.then_some(Control::Manage),
            Popover::FolderMenu(folder) | Popover::FolderRename { folder, .. } => {
                Some(Control::FolderMore(*folder))
            }
            Popover::PickMenu(_) | Popover::PickPicker { .. } => None,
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
            self.shut_filter(window, cx);
        } else if let Some(home) = self.keys_home(cx) {
            window.focus(&home, cx);
        }
    }

    /// Closes the filter card. The keys go back to its button, and after a
    /// press to the list, whose rows the arrows walk.
    fn shut_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_open = false;
        self.popover = None;
        match window.last_input_was_keyboard() {
            true => self.controls.focus(Control::Filter, window, cx),
            false => window.focus(&self.list_focus, cx),
        }
        cx.notify();
    }

    /// Gives the filter card's button the keys, so `Tab` goes into the card.
    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controls.focus(Control::Filter, window, cx);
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
        let hover = theme.hover;
        let has_filter = self.filter.kind.is_some()
            || !self.filter.tags.is_empty()
            || self.filter.favorites
            || self.filter.scratch
            || self.filter.trash;

        let divider = || div().flex_none().h(px(1.)).bg(theme.line);
        let ring = theme.focus_ring();
        let ink = theme.ink;
        // The design's choices: outlined round chips, 24 px, that fill
        // with the selected tint, in the accent's ink, while on.
        let option = |id: SharedString, label: &'static str, on: bool| {
            let ring = ring.clone();
            keys::tab_stop(div().id(id), Role::CheckBox, label, theme)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .h(px(crate::ui::H_SM))
                .px(px(9.))
                .rounded(px(crate::ui::R_FULL))
                .border_1()
                .text_size(px(crate::ui::TEXT_SM))
                .map(|b| match on {
                    true => b
                        .bg(theme.accent_soft)
                        .border_color(theme.ring)
                        .text_color(theme.accent_ink)
                        .font_weight(crate::ui::SEMIBOLD),
                    false => b
                        .border_color(theme.line_2)
                        .text_color(theme.ink_2)
                        .hover(move |s| s.bg(hover).text_color(ink)),
                })
                .focus_visible(move |s| s.shadow(ring.clone()))
                .cursor_pointer()
                .child(label)
        };

        // 1. The header: the design's title, Clear while anything narrows,
        // and close.
        let clear = has_filter.then(|| {
            let clear = div().id("fp-clear-all");
            keys::tab_stop(clear, Role::Button, tr("Clear all filters"), theme)
                .relative()
                .child(probe("filter-clear", 0))
                .flex()
                .flex_none()
                .items_center()
                .h(px(crate::ui::H_SM))
                .px(px(7.))
                .rounded(px(crate::ui::R2))
                .text_size(px(crate::ui::TEXT_SM))
                .font_weight(crate::ui::MEDIUM)
                .text_color(theme.accent_ink)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(tr("Clear"))
                .on_click(cx.listener(|page, _, _, cx| {
                    page.clear_filters();
                    cx.notify();
                }))
        });
        let close = crate::ui::icon_frame(
            keys::tab_stop(
                div().id("fp-done"),
                Role::Button,
                tr("Close the filter"),
                theme,
            ),
            crate::ui::H_SM,
            crate::ui::Lit::Off,
            theme,
        )
        .child(crate::ui::glyph(
            crate::editor::icons::menu::CLOSE,
            crate::ui::ICON_SM,
        ))
        .on_click(cx.listener(|page, _, window, cx| {
            page.shut_filter(window, cx);
        }));
        let header = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(crate::ui::TEXT))
                    .font_weight(crate::ui::SEMIBOLD)
                    .text_color(theme.ink)
                    .child(tr("Filter & saved filters")),
            )
            .children(clear)
            .child(close);

        // 2. The design's one row of options: All, the kinds (toggles 0,
        // 1 and 5), Scratch (3), Trash (4) and Changed by AI (6). A kind
        // is one of its kinds; the others each add to it. Favorites
        // (toggle 2) is the Starred row at the top of the tree.
        let none = self.filter.kind.is_none()
            && !self.filter.scratch
            && !self.filter.trash
            && self.changed_by_ai.is_none();
        let all = option("fp-kind-All".into(), tr("All"), none).on_click(cx.listener(
            |page, _, _, cx| {
                page.filter.kind = None;
                if matches!(
                    page.places.on,
                    Some(super::Quick::Scratch | super::Quick::Trash)
                ) {
                    page.set_place(None);
                }
                page.set_changed_by_ai(false, cx);
                page.clear_notice(cx);
                page.popover = None;
                cx.notify();
            },
        ));
        let kinds: [(Layout, &'static str, usize); 3] = [
            (Layout::Pages, tr("Pages"), 0),
            (Layout::Canvas, tr("Spaces"), 1),
            (Layout::Pdf, tr("PDFs"), 5),
        ];
        let kind_buttons: Vec<AnyElement> = kinds
            .into_iter()
            .map(|(kind, label, k)| {
                let handle = self.controls.handle(Control::Toggle(k), cx);
                option(
                    format!("fp-kind-{label}").into(),
                    label,
                    self.filter.kind == Some(kind),
                )
                .track_focus(&handle)
                .child(probe("filter-toggle", k))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.filter.kind = (page.filter.kind != Some(kind)).then_some(kind);
                    page.clear_notice(cx);
                    page.popover = None;
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect();
        let flag_items: [(usize, &'static str, bool); 3] = [
            (3, tr("Scratch"), self.filter.scratch),
            (4, tr("Trash"), self.filter.trash),
            (6, tr("Changed by AI"), self.changed_by_ai.is_some()),
        ];
        let flag_buttons: Vec<AnyElement> = flag_items
            .into_iter()
            .filter(|(k, ..)| platform::HAS_AI_APPS || *k != 6)
            .map(|(k, label, picked)| {
                let handle = self.controls.handle(Control::Toggle(k), cx);
                option(format!("filter-{}", TOGGLES[k].1).into(), label, picked)
                    .aria_label(tr(TOGGLES[k].0))
                    .track_focus(&handle)
                    .child(probe("filter-toggle", k))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        match k {
                            3 => page.set_place((!picked).then_some(super::Quick::Scratch)),
                            6 => page.set_changed_by_ai(!picked, cx),
                            _ => page.set_place((!picked).then_some(super::Quick::Trash)),
                        }
                        page.clear_notice(cx);
                        page.popover = None;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let options_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .mt(px(-2.))
            .child(all)
            .children(kind_buttons)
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
        // The design's Manage tags is a centred dialog.
        let manage_popup = manage_open.then(|| {
            let body = self.manage_menu(carried, theme, cx);
            crate::context_menu::dialog(
                "manage-tags-dialog",
                "manage-tags",
                tr("Manage tags"),
                body,
                theme,
                window,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            )
        });
        let more = div()
            .relative()
            .flex_none()
            .child(
                div()
                    .id("filter-manage")
                    .track_focus(&manage)
                    .role(Role::Button)
                    .aria_label(tr("Manage tags"))
                    .aria_expanded(manage_open)
                    .relative()
                    .flex()
                    .items_center()
                    .h(px(22.))
                    .px(px(6.))
                    .rounded(px(crate::ui::R2))
                    .text_size(px(crate::ui::TEXT_SM))
                    .font_weight(crate::ui::MEDIUM)
                    .text_color(theme.ink_2)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover).text_color(ink))
                    .when(manage_open, |more| more.bg(theme.press).text_color(ink))
                    .focus_visible({
                        let ring = ring.clone();
                        move |s| s.shadow(ring.clone())
                    })
                    .child(tr("Manage"))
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

        // The design shows Match all and Match any always.
        // Match all or any: the design's segmented control.
        let match_row = {
            let pick = |id: &'static str, label: &'static str, mode: TagMatch| {
                let on = self.filter.tag_match == mode;
                crate::ui::segment(
                    keys::tab_stop(div().id(id), Role::RadioButton, label, theme).aria_selected(on),
                    on,
                    true,
                    theme,
                )
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.filter.tag_match = mode;
                    cx.notify();
                }))
            };
            div().flex().min_w_0().child(
                crate::ui::segments("fp-logic-toggle", tr("Match"), theme)
                    .child(pick("fp-match-all", tr("Match all"), TagMatch::All))
                    .child(pick("fp-match-any", tr("Match any"), TagMatch::Any)),
            )
        };
        let tags_head = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .flex_1()
                    .text_size(px(crate::ui::TEXT_XS))
                    .font_weight(crate::ui::SEMIBOLD)
                    .text_color(theme.ink_3)
                    .child(tr("Tags")),
            )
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
                    .gap(px(4.))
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
                        .unwrap_or_else(|| tr("Tag").to_owned())
                } else {
                    trn!("{count} tag", "{count} tags", picked_tags.len())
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
            let label = trf!("Study {title}", title = title);
            let ring = ring.clone();
            crate::ui::button_frame(
                div()
                    .id("filter-study-tags")
                    .track_focus(&handle)
                    .role(Role::Button)
                    .aria_label(label.clone()),
                crate::ui::Kind::Default,
                crate::ui::Size::Small,
                true,
                theme,
            )
            .flex_shrink(1.)
            .min_w_0()
            .focus_visible(move |s| s.shadow(ring.clone()))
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
        let saved = self.workspace.read(cx).saved_filters();
        let saved_count = saved.iter().filter(|saved| saved.is_here()).count();
        let saved_list = self.saved_rows(theme, window, cx);

        // The design's last line: Show N notes closes the card; the list
        // follows every pick as it is made.
        let shown = self.listed(self.library.read(cx)).len();
        let show = crate::ui::button_frame(
            keys::tab_stop(
                div().id("filter-show"),
                Role::Button,
                trn!("Show {count} note", "Show {count} notes", shown),
                theme,
            ),
            crate::ui::Kind::Primary,
            crate::ui::Size::Medium,
            true,
            theme,
        )
        .child(trn!("Show {count} note", "Show {count} notes", shown))
        .child(probe("filter-show", 0))
        .on_click(cx.listener(|page, _, window, cx| {
            page.shut_filter(window, cx);
        }));

        let card = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .child(header)
            .child(options_row)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(tags_head)
                    .child(match_row)
                    .when(has_tags, |tags| tags.child(tag_list)),
            )
            .child(divider())
            .when(saved_list.is_some(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .pb(px(2.))
                                .text_size(px(crate::ui::TEXT_XS))
                                .font_weight(crate::ui::SEMIBOLD)
                                .text_color(theme.ink_3)
                                .child(tr("Saved filters"))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(crate::ui::REGULAR)
                                        .child(saved_count.to_string()),
                                ),
                        )
                        .children(saved_list),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .children(save)
                    .children(study_filtered)
                    .child(div().flex_1())
                    // On a line of its own when the bar is narrow, still at
                    // the right, as the design's last line.
                    .child(show.ml_auto()),
            );
        div()
            .id("notes-filter-card")
            .flex_none()
            // It scrolls in a window too short for it, which starts it
            // under the title row and the search field.
            .max_h(crate::context_menu::menu_room() - px(80.))
            .overflow_y_scroll()
            .mx(px(8.))
            .mb(px(8.))
            .rounded(px(crate::ui::R_POP))
            .bg(theme.raised)
            .shadow(theme.shadow(3))
            .child(card)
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
        let ring = theme.focus_ring();
        let (line, ink) = (theme.line, theme.ink);
        let dim = self.filter.tag_match == TagMatch::All
            && !self.filter.tags.is_empty()
            && !picked
            && live_count == 0;
        let menu_open = matches!(
            &self.popover,
            Some(Popover::Menu(at) | Popover::Delete(at)) if *at == tag
        );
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
                    // The design's tag chip: 22 px on the well, its `#` alone
                    // in the tag's colour; the selected tint while picked.
                    .gap(px(1.))
                    .h(px(22.))
                    .pl(px(7.))
                    .pr(px(8.))
                    .rounded(px(11.))
                    .border_color(gpui::transparent_black())
                    .text_size(px(crate::ui::TEXT_SM))
                    .map(|chip| match picked {
                        true => chip
                            .bg(theme.accent_soft)
                            .border_color(theme.ring)
                            .text_color(theme.accent_ink)
                            .font_weight(crate::ui::SEMIBOLD),
                        false => chip
                            .bg(theme.well)
                            .text_color(theme.ink_2)
                            .hover(move |s| s.bg(line).text_color(ink)),
                    })
                    .when(dim, |chip| chip.opacity(0.4))
                    .when(menu_open, |chip| chip.bg(theme.line).text_color(ink))
                    .focus_visible(move |s| s.shadow(ring.clone()))
                    .cursor_pointer()
                    .child(probe("filter-tag", k))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(crate::ui::BOLD)
                            .text_color(theme.tag_dot(color))
                            .child("#"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(160.))
                            .truncate()
                            .child(name.clone()),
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
            .child(
                menu_item("tag-menu-study", tr("Study cards"), &study, theme)
                    .child(probe("tag-menu-study", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.popover = None;
                        let (title, spaces) = {
                            let library = page.library.read(cx);
                            let title = library
                                .tag(tag)
                                .map(|t| format!("#{}", t.name().as_str()))
                                .unwrap_or_else(|| tr("Tag").to_owned());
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
            .child(crate::context_menu::menu_rule(theme))
            .child(
                menu_item("tag-menu-rename", tr("Rename"), &rename, theme)
                    .child(probe("tag-menu-rename", 0))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.start_rename(tag, window, cx)),
                    ),
            )
            .child(
                menu_item("tag-menu-delete", tr("Delete\u{2026}"), &delete, theme)
                    .child(probe("tag-menu-delete", 0))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.ask_delete(tag, window, cx)),
                    ),
            )
            .child(crate::context_menu::menu_rule(theme))
            .child(crate::context_menu::menu_caption(tr("Colour"), theme))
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
                    Some(color) => tr(color.label()),
                    None => tr("From its name"),
                };
                div()
                    .id(SharedString::from(format!("tag-swatch-{k}")))
                    .track_focus(&handle)
                    .role(Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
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
            .aria_label(tr("Colour"))
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .px(px(8.))
            .py(px(6.))
            .children(swatches)
            .into_any_element()
    }

    pub(super) fn manage_menu(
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
                    carried.all(tag.id()),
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
                // With the filter card closed there is no chip to stand
                // at, so the tag's field and its question show here.
                let field = match &self.popover {
                    Some(Popover::Rename { tag: at, field, .. }) if *at == tag => {
                        Some(field.clone())
                    }
                    _ => None,
                };
                let asks = matches!(&self.popover, Some(Popover::Delete(at)) if *at == tag);
                let question = asks.then(|| {
                    let body = self.delete_confirm(tag, count, theme, cx);
                    div().flex().justify_end().child(body)
                });
                let renames = field.is_some();
                let (fill, text) = theme.tag(color);
                let accent = theme.accent;
                let dot = div()
                    .id(SharedString::from(format!("manage-colour-{tag}")))
                    .track_focus(&colour)
                    .role(Role::Button)
                    .aria_label(SharedString::from(trf!(
                        "Colour of {name}: {colour}",
                        name = name,
                        colour = tr(color.label())
                    )))
                    .aria_expanded(open)
                    .relative()
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(10.))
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
                let button = |id: String, label: SharedString, handle: &FocusHandle| {
                    let hover = theme.hover;
                    div()
                        .id(SharedString::from(id))
                        .track_focus(handle)
                        .role(Role::Button)
                        .aria_label(label)
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .h(px(32.))
                        .rounded(px(crate::ui::R2))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .text_size(px(14.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .hover(move |s| s.bg(hover))
                        .focus_visible(move |s| s.border_color(accent))
                };
                // The design's row: the colour well, #name, Rename, and a
                // bin that asks before it deletes.
                let line = div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(44.))
                    .child(dot)
                    .child(match field {
                        Some(field) => div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .child(field)
                            .child(probe("tag-rename-field", 0)),
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("#{name}")),
                    })
                    .when(!renames, |line| {
                        line.child(
                            button(format!("manage-rename-{tag}"), tr("Rename").into(), &rename)
                                .px(px(10.))
                                .child(tr("Rename"))
                                .child(probe("manage-rename", k))
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _, window, cx| {
                                    page.start_rename(tag, window, cx)
                                })),
                        )
                    })
                    .child(
                        button(
                            format!("manage-delete-{tag}"),
                            trf!("Delete #{name}", name = name).into(),
                            &delete,
                        )
                        .w(px(32.))
                        .child(crate::context_menu::menu_icon(
                            crate::editor::icons::menu::TRASH,
                            theme.muted,
                        ))
                        .child(probe("manage-delete", k))
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |page, _, window, cx| {
                                page.ask_delete(tag, window, cx)
                            }),
                        ),
                    );
                div()
                    .flex()
                    .flex_col()
                    .child(line)
                    .children(swatches)
                    .children(question)
                    .into_any_element()
            })
            .collect();
        div()
            .id("manage-tags")
            .flex()
            .flex_col()
            .max_h(px(420.))
            .overflow_y_scroll()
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
        let carried = trn!(
            "{count} note carries it. It keeps everything else.",
            "{count} notes carry it. They keep everything else.",
            count
        );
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
                    .child(trf!("Delete the tag {name}?", name = quoted(&name))),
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
                        popover_button("delete-keep", tr("Cancel"), &keep, theme)
                            .child(probe("delete-keep", 0))
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.close_popover(true, window, cx)
                            })),
                    )
                    .child(
                        popover_button("delete-confirm", tr("Delete"), &delete, theme)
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
            .then(|| Notice::Brief(trf!("Deleted the tag {name}.", name = quoted(name))));
        // After the tags dialog the keys go back to the open note, as the
        // bar may be folded.
        let home = self.keys_home(cx).filter(|_| !self.filter_open);
        window.focus(home.as_ref().unwrap_or(&self.list_focus), cx);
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
            let mut field = TextField::new(tx("Tag name"), cx).compact();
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
        let _blur = on_left(&field, window, cx, |page, window, cx| {
            if matches!(page.popover, Some(Popover::Rename { .. })) {
                page.popover = (!page.filter_open).then_some(Popover::Manage);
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
            Err(TagNameError::Blank) => Err(tr("A tag needs a name.").to_owned()),
            Err(TagNameError::TooLong) => Err(trf!(
                "A tag name holds at most {max} characters.",
                max = TAG_NAME_MAX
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
        let scope = super::ai_share::bar_scope(&self.library, cx);
        let shares =
            super::ai_share::tag_rename_shares(self.library.read(cx), tag, name.as_str(), &scope);
        if shares > 0 {
            self.ask_share(
                Self::share_question(name.as_str(), shares),
                super::ai_share::ShareMove::RenameTag { tag, name },
                window,
                cx,
            );
            return;
        }
        self.rename_tag_now(tag, name, window, cx);
    }

    /// The title and the text of the question asked before AI apps see `count`
    /// notes by `tag`, the sharing tag.
    pub(crate) fn share_question(tag: &str, count: usize) -> (String, String) {
        (
            trn!(
                "Share {count} note with AI apps?",
                "Share {count} notes with AI apps?",
                count
            ),
            trn!(
                "#{tag} is the tag that shares notes with AI apps, so connected AI apps will see the {count} note this tag is on.",
                "#{tag} is the tag that shares notes with AI apps, so connected AI apps will see the {count} notes this tag is on.",
                count,
                tag = tag
            ),
        )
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
                        let text = trf!(
                            "Renamed {old} to {new}.",
                            old = quoted(before.as_str()),
                            new = quoted(name.as_str())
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
                self.notice = Some(Notice::Brief(trf!(
                    "Merged {old} into {new}.",
                    old = quoted(old.as_deref().unwrap_or_default()),
                    new = quoted(name.as_str())
                )));
                into
            }
        };
        match self.keys_fallback(cx).filter(|_| !self.filter_open) {
            Some(keys) => window.focus(&keys, cx),
            None => self.controls.focus(Control::Chip(survivor), window, cx),
        }
        cx.notify();
    }
}
