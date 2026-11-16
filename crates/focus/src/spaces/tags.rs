//! Tags and the star on the Spaces page: the open Space's star and tag row
//! with its picker, the list's filter row, and renaming and deleting a tag
//! from that row.
//!
//! The page's controls take the keys by `Tab` and `Shift+Tab` and act on
//! `Enter` or `Space`. A press of the mouse on a control of the open Space
//! leaves the keys where they were, so a click on the star never takes
//! them from the editor.

use std::collections::{BTreeSet, HashMap};

use focus_model::{
    Renamed, Space, SpaceId, SpacesView, TAG_NAME_MAX, Tag, TagId, TagName, TagNameError,
};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyBinding,
    MouseButton, Role, SharedString, Stateful, Subscription, Toggled, Window, actions, div,
    prelude::*, px,
};

use super::row_menu::RowItem;
use super::{Notice, SpacesPage, display_title};
use crate::picker::{Dismissed, Listed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{
    CAPTION_FONT, GLYPH_ADD, GLYPH_CLOSE, GLYPH_MORE, GLYPH_STAR, GLYPH_STAR_FILLED,
};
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
/// A row's `...` with the keys.
pub(super) const ROW_MORE: &str = "SpaceRowMore";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(CONTROLS)),
        KeyBinding::new("f2", RenameTag, Some(CHIP)),
        KeyBinding::new("delete", DeleteTag, Some(CHIP)),
        KeyBinding::new("shift-f10", TagMenu, Some(CHIP)),
        KeyBinding::new("menu", TagMenu, Some(CHIP)),
        KeyBinding::new("shift-f10", RowMenu, Some(ROW_MORE)),
        KeyBinding::new("menu", RowMenu, Some(ROW_MORE)),
    ]);
}

/// The tabs of the filter row, with their labels and report keys.
pub(super) const TABS: [(SpacesView, &str, &str); 3] = [
    (SpacesView::All, "All", "all"),
    (SpacesView::Recent, "Recent", "recent"),
    (SpacesView::Favorites, "Favorites", "favorites"),
];

pub(super) fn tab_key(view: SpacesView) -> &'static str {
    TABS.iter()
        .find(|(each, ..)| *each == view)
        .map_or("all", |(.., key)| key)
}

/// A control of the Spaces page that takes the keys.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Control {
    /// A tab, by its place in `TABS`.
    Tab(usize),
    Filter(TagId),
    Manage,
    Star,
    Untag(TagId),
    AddTag,
    MenuRename,
    MenuDelete,
    ManageRename(TagId),
    ManageDelete(TagId),
    KeepTag,
    ConfirmDelete,
    /// A row's `...`.
    RowMore(SpaceId),
    /// An item of the open row menu.
    RowItem(RowItem),
    /// The close button of an export's notice.
    NoticeDismiss,
}

impl Control {
    fn tag(self) -> Option<TagId> {
        match self {
            Control::Filter(tag)
            | Control::Untag(tag)
            | Control::ManageRename(tag)
            | Control::ManageDelete(tag) => Some(tag),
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
            Control::MenuRename
                | Control::MenuDelete
                | Control::ManageRename(_)
                | Control::ManageDelete(_)
                | Control::KeepTag
                | Control::ConfirmDelete
                | Control::RowItem(_)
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
            Control::Tab(k) => format!("tab:{}", TABS[k].2),
            Control::Filter(id) => format!("tag:{}", tag(id)),
            Control::Manage => "manage".into(),
            Control::Star => "star".into(),
            Control::Untag(id) => format!("untag:{}", tag(id)),
            Control::AddTag => "add-tag".into(),
            Control::MenuRename => "menu-rename".into(),
            Control::MenuDelete => "menu-delete".into(),
            Control::ManageRename(id) => format!("manage-rename:{}", tag(id)),
            Control::ManageDelete(id) => format!("manage-delete:{}", tag(id)),
            Control::KeepTag => "confirm-keep".into(),
            Control::ConfirmDelete => "confirm-delete".into(),
            Control::RowMore(id) => format!("row-more:{}", space_name(library, id)),
            Control::RowItem(item) => format!("row-item:{}", item.key(false)),
            Control::NoticeDismiss => "notice-dismiss".into(),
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
pub(super) enum PickerFrom {
    /// The open Space's `+ Tag`, and whether a key opened it, so that
    /// closing it gives the keys back to `+ Tag` and not to the editor.
    AddTag { by_key: bool },
    /// A row's menu, so the picker stands at the row and closing it gives
    /// the keys to the row's `...`.
    Row,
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
            Popover::Rename { field, .. } | Popover::RowRename { field, .. } => Some(field),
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

    pub(super) fn line(&self, library: &AppLibrary, carried: &Carried) -> String {
        let name = |tag: TagId| {
            library
                .tag(tag)
                .map_or("?".to_owned(), |tag| format!("{:?}", tag.name().as_str()))
        };
        match self {
            Popover::Picker {
                space,
                from: PickerFrom::Row,
                ..
            } => format!("row-tags:{}", space_name(library, *space)),
            Popover::Picker { .. } => "picker".into(),
            Popover::Menu(tag) => format!("menu:{}", name(*tag)),
            Popover::Manage => "manage".into(),
            Popover::Rename { tag, .. } => format!("rename:{}", name(*tag)),
            Popover::Delete(tag) => format!("delete:{}:{}", name(*tag), carried.all(*tag)),
            Popover::RowMenu(space) => {
                let starred = library.space(*space).is_some_and(Space::is_favorite);
                let items: Vec<&str> = RowItem::ALL.iter().map(|item| item.key(starred)).collect();
                format!(
                    "row-menu:{}:{}",
                    space_name(library, *space),
                    items.join(",")
                )
            }
            Popover::RowRename { space, .. } => {
                format!("row-rename:{}", space_name(library, *space))
            }
        }
    }
}

/// How many Spaces carry each tag: the active ones, and every one with the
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
    let row = |tag: &Tag| PickRow {
        key: PickKey::Tag(tag.id()),
        title: tag.name().as_str().to_owned().into(),
        detail: None,
        checked: on.contains(&tag.id()),
    };
    let Ok(typed) = TagName::parse(query) else {
        return library.tags().map(row).collect::<Vec<_>>().into();
    };
    let (key, needle) = (typed.key(), query.trim().to_lowercase());
    let named = |tag: &Tag| tag.key() == key;
    let (mut to_add, carried): (Vec<&Tag>, Vec<&Tag>) = library
        .tags()
        .filter(|tag| named(tag) || tag.name().as_str().to_lowercase().contains(&needle))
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

/// A round control of the open Space, which a mouse press leaves the keys
/// alone for.
fn icon_control(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    handle: &FocusHandle,
    size: f32,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let (hover, accent) = (theme.hover, theme.accent);
    div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(name)
        .track_focus(handle)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size / 2.))
        .border_1()
        .border_color(gpui::transparent_black())
        .font_family(CAPTION_FONT)
        .hover(move |s| s.bg(hover))
        .focus_visible(move |s| s.border_color(accent))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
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
    label: &'static str,
    handle: &FocusHandle,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let (hover, selected) = (theme.hover, theme.selected);
    div()
        .id(id.into())
        .role(Role::MenuItem)
        .aria_label(label)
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
fn popover_button(
    id: impl Into<SharedString>,
    label: &'static str,
    handle: &FocusHandle,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let (hover, accent) = (theme.hover, theme.accent);
    div()
        .id(id.into())
        .role(Role::Button)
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
    /// The open Space's star: filled when it is a favorite.
    pub(super) fn star(
        &mut self,
        space: &Space,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = space.id();
        let on = space.is_favorite();
        let handle = self.controls.handle(Control::Star, cx);
        icon_control("space-star", "Favorite", &handle, 32., theme)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .text_size(px(16.))
            .text_color(if on { theme.accent } else { theme.muted })
            .child(if on { GLYPH_STAR_FILLED } else { GLYPH_STAR })
            .child(probe("space-star", 0))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.edit(cx, |library, _| {
                    let _ = library.set_favorite(id, !on);
                })
            }))
            .into_any_element()
    }

    /// The chips of the open Space's tags, each with an x, and `+ Tag`
    /// with the picker under it while it is open.
    pub(super) fn tag_row(
        &mut self,
        space: &Space,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = space.id();
        let tags = tag_names(self.library.read(cx), space, &BTreeSet::new());
        let hover = theme.hover;
        let chips: Vec<AnyElement> = tags
            .into_iter()
            .enumerate()
            .map(|(k, (tag, name))| {
                let untag = self.controls.handle(Control::Untag(tag), cx);
                pill(format!("space-tag-{tag}"), theme)
                    .pr(px(3.))
                    .child(probe("space-tag", k))
                    .child(div().max_w(px(220.)).truncate().child(name.clone()))
                    .child(
                        icon_control(
                            format!("untag-{tag}"),
                            format!("Remove the tag {name}"),
                            &untag,
                            18.,
                            theme,
                        )
                        .text_size(px(8.))
                        .text_color(theme.muted)
                        .child(GLYPH_CLOSE)
                        .child(probe("space-untag", k))
                        .on_click(cx.listener(
                            move |page, event: &ClickEvent, window, cx| {
                                page.edit(cx, |library, _| {
                                    let _ = library.untag_space(id, tag);
                                });
                                if matches!(event, ClickEvent::Keyboard(_)) {
                                    page.controls.focus(Control::AddTag, window, cx);
                                }
                            },
                        )),
                    )
                    .into_any_element()
            })
            .collect();
        let add = self.controls.handle(Control::AddTag, cx);
        let accent = theme.accent;
        let picker = match &self.popover {
            Some(Popover::Picker {
                picker,
                from: PickerFrom::AddTag { .. },
                ..
            }) => Some(picker.clone()),
            _ => None,
        };
        let typed = picker.as_ref().map(|picker| typed_probe(picker, cx));
        let add_button = pill("space-add-tag", theme)
            .track_focus(&add)
            .role(Role::Button)
            .aria_label("Add a tag")
            .aria_expanded(picker.is_some())
            .gap(px(6.))
            .px(px(9.))
            .text_color(theme.muted)
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.border_color(accent))
            .when(picker.is_some(), |button| button.bg(theme.selected))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .capture_any_mouse_down(cx.listener(|page, _, _, _| {
                page.pressed_open = matches!(page.popover, Some(Popover::Picker { .. }));
            }))
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(10.))
                    .child(GLYPH_ADD),
            )
            .child("Tag")
            .child(probe("space-add-tag", 0))
            .children(typed)
            .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                let by_key = matches!(event, ClickEvent::Keyboard(_));
                if by_key || !page.pressed_open {
                    page.open_tag_picker(id, PickerFrom::AddTag { by_key }, window, cx);
                }
            }));
        let popup = picker.map(|picker| {
            div().absolute().top_full().left_0().child(popup_frame(
                picker.into_any_element(),
                Anchor::TopLeft,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .children(chips)
            .child(div().relative().child(add_button).children(popup))
            .into_any_element()
    }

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
                PickKey::Space(_) | PickKey::Task(_) | PickKey::Lang(_) => None,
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
            Popover::Picker {
                from: PickerFrom::AddTag { by_key: true },
                ..
            } => Some(Control::AddTag),
            Popover::Picker {
                from: PickerFrom::AddTag { by_key: false },
                ..
            } => None,
            Popover::Picker {
                space,
                from: PickerFrom::Row,
                ..
            }
            | Popover::RowMenu(space)
            | Popover::RowRename { space, .. } => Some(Control::RowMore(*space)),
            Popover::Manage => Some(Control::Manage),
            Popover::Menu(tag) | Popover::Rename { tag, .. } | Popover::Delete(tag) => {
                Some(Control::Filter(*tag))
            }
        };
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
            Popover::Picker { picker, .. } => Some(picker),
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
        if self.popover.is_some() {
            self.close_popover(true, window, cx);
        } else if let Some(home) = self.keys_home(cx) {
            window.focus(&home, cx);
        }
    }

    /// The tags the filter row has a chip for: the ones an active Space
    /// carries, and the one being renamed or deleted from the tag list,
    /// whose field or confirm stands at its chip.
    pub(super) fn chip_tags<'a>(
        &self,
        library: &'a AppLibrary,
        carried: &'a Carried,
    ) -> impl Iterator<Item = &'a Tag> {
        let open = self.popover.as_ref().and_then(Popover::chip);
        library
            .tags()
            .filter(move |tag| carried.on_active(tag.id()) || open == Some(tag.id()))
    }

    /// The tabs, a chip per tag, and `...`, with what a rename or a delete
    /// said under them.
    pub(super) fn filter_row(
        &mut self,
        carried: &Carried,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tags: Vec<(TagId, SharedString)> = self
            .chip_tags(self.library.read(cx), carried)
            .map(|tag| (tag.id(), tag.name().as_str().to_owned().into()))
            .collect();
        let (hover, accent) = (theme.hover, theme.accent);
        let view = self.filter.view;
        let tabs: Vec<AnyElement> = TABS
            .into_iter()
            .enumerate()
            .map(|(k, (each, label, key))| {
                let handle = self.controls.handle(Control::Tab(k), cx);
                let selected = each == view;
                div()
                    .id(SharedString::from(format!("spaces-tab-{key}")))
                    .track_focus(&handle)
                    .role(Role::Tab)
                    .aria_label(label)
                    .aria_selected(selected)
                    .relative()
                    .px(px(14.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .when(selected, |tab| {
                        tab.bg(theme.surface).border_color(theme.border)
                    })
                    .when(!selected, |tab| {
                        tab.text_color(theme.muted).hover(move |s| s.bg(hover))
                    })
                    .focus_visible(move |s| s.border_color(accent))
                    .child(probe("spaces-tab", k))
                    .when(selected, |tab| tab.child(probe("spaces-tab-selected", k)))
                    .child(label)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.filter.view = each;
                        page.notice = None;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let chips: Vec<AnyElement> = tags
            .into_iter()
            .enumerate()
            .map(|(k, (tag, name))| self.filter_chip(k, tag, name, carried, theme, cx))
            .collect();
        // A tag only the Trash carries has no chip, but `...` still lists it.
        let has_tags = self.library.read(cx).tags().next().is_some();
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
                    .size(px(26.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .font_family(CAPTION_FONT)
                    .text_size(px(14.))
                    .text_color(theme.muted)
                    .hover(move |s| s.bg(hover))
                    .when(manage_open, |more| more.bg(theme.selected))
                    .focus_visible(move |s| s.border_color(accent))
                    .child(GLYPH_MORE)
                    .child(probe("filter-manage", 0))
                    .capture_any_mouse_down(cx.listener(|page, _, _, _| {
                        page.pressed_open = matches!(page.popover, Some(Popover::Manage));
                    }))
                    .on_click(cx.listener(|page, event: &ClickEvent, window, cx| {
                        if matches!(page.popover, Some(Popover::Manage)) {
                            page.close_popover(true, window, cx);
                            return;
                        }
                        if page.pressed_open && !matches!(event, ClickEvent::Keyboard(_)) {
                            return;
                        }
                        page.popover = Some(Popover::Manage);
                        page.notice = None;
                        let first = page.library.read(cx).tags().next().map(|tag| tag.id());
                        if let Some(first) = first {
                            page.controls
                                .focus(Control::ManageRename(first), window, cx);
                        }
                        cx.notify();
                    })),
            )
            .children(manage_popup);
        let dismiss = self.controls.handle(Control::NoticeDismiss, cx);
        let notice = self.notice.as_ref().map(|notice| {
            let lasts = matches!(notice, Notice::Export(_));
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(probe("filter-notice", 0))
                .child(notice.text().to_owned())
                .when(lasts, |line| {
                    line.child(
                        div()
                            .id("notice-dismiss")
                            .track_focus(&dismiss)
                            .role(Role::Button)
                            .aria_label("Dismiss the export notice")
                            .relative()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(20.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .font_family(CAPTION_FONT)
                            .text_size(px(9.))
                            .hover(move |s| s.bg(hover))
                            .focus_visible(move |s| s.border_color(accent))
                            .child(GLYPH_CLOSE)
                            .child(probe("notice-dismiss", 0))
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.notice = None;
                                if page.controls.focused(window) == Some(Control::NoticeDismiss) {
                                    window.focus(&page.list_focus, cx);
                                }
                                cx.notify();
                            })),
                    )
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(2.))
                            .p(px(2.))
                            .rounded(px(8.))
                            .bg(theme.chrome)
                            .border_1()
                            .border_color(theme.border)
                            .children(tabs),
                    )
                    .when(has_tags, |row| {
                        row.child(
                            div()
                                .relative()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .child(probe("filter-chips", chips.len()))
                                .children(chips),
                        )
                        .child(more)
                    }),
            )
            .children(notice)
            .into_any_element()
    }

    fn filter_chip(
        &mut self,
        k: usize,
        tag: TagId,
        name: SharedString,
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
        let handle = self.controls.handle(Control::Filter(tag), cx);
        let picked = self.filter.tags.contains(&tag);
        let (hover, accent, selection) = (theme.hover, theme.accent, theme.selection);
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
                    .when(picked, |chip| {
                        chip.bg(selection).border_color(accent).text_color(accent)
                    })
                    .when(!picked, |chip| chip.hover(move |s| s.bg(hover)))
                    .focus_visible(move |s| s.border_color(accent))
                    .child(probe("filter-tag", k))
                    .child(div().max_w(px(160.)).truncate().child(name))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if !page.filter.tags.remove(&tag) {
                            page.filter.tags.insert(tag);
                        }
                        page.notice = None;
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

    fn open_menu(&mut self, tag: TagId, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = Some(Popover::Menu(tag));
        self.notice = None;
        self.controls.focus(Control::MenuRename, window, cx);
        cx.notify();
    }

    fn chip_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(tag) = self.popover.as_ref().and_then(Popover::chip) else {
            return div().into_any_element();
        };
        let rename = self.controls.handle(Control::MenuRename, cx);
        let delete = self.controls.handle(Control::MenuDelete, cx);
        div()
            .flex()
            .flex_col()
            .w(px(160.))
            .gap(px(2.))
            .child(
                menu_item("tag-menu-rename", "Rename", &rename, theme)
                    .child(probe("tag-menu-rename", 0))
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.start_rename(tag, window, cx)),
                    ),
            )
            .child(
                menu_item("tag-menu-delete", "Delete\u{2026}", &delete, theme)
                    .child(probe("tag-menu-delete", 0))
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.ask_delete(tag, window, cx)),
                    ),
            )
            .into_any_element()
    }

    fn manage_menu(
        &mut self,
        carried: &Carried,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tags: Vec<(TagId, SharedString, usize)> = self
            .library
            .read(cx)
            .tags()
            .map(|tag| {
                (
                    tag.id(),
                    tag.name().as_str().to_owned().into(),
                    carried.all(tag.id()),
                )
            })
            .collect();
        let rows: Vec<AnyElement> = tags
            .into_iter()
            .enumerate()
            .map(|(k, (tag, name, count))| {
                let rename = self.controls.handle(Control::ManageRename(tag), cx);
                let delete = self.controls.handle(Control::ManageDelete(tag), cx);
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
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(30.))
                    .pl(px(8.))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(
                        div()
                            .flex_none()
                            .pr(px(6.))
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child(match count {
                                1 => "1 Space".to_owned(),
                                n => format!("{n} Spaces"),
                            }),
                    )
                    .child(
                        link(format!("manage-rename-{tag}"), "Rename", &rename)
                            .child(probe("manage-rename", k))
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.start_rename(tag, window, cx)
                            })),
                    )
                    .child(
                        link(format!("manage-delete-{tag}"), "Delete", &delete)
                            .child(probe("manage-delete", k))
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.ask_delete(tag, window, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .id("manage-tags")
            .flex()
            .flex_col()
            .w(px(300.))
            .max_h(px(320.))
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
            1 => "1 Space carries it. It keeps everything else.".to_owned(),
            n => format!("{n} Spaces carry it. They keep everything else."),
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
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.close_popover(true, window, cx)
                            })),
                    )
                    .child(
                        popover_button("delete-confirm", "Delete", &delete, theme)
                            .text_color(theme.ink_red)
                            .child(probe("delete-confirm", 0))
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.delete_tag(tag, &name, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn ask_delete(&mut self, tag: TagId, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = Some(Popover::Delete(tag));
        self.notice = None;
        // So a stray Enter keeps the tag.
        self.controls.focus(Control::KeepTag, window, cx);
        cx.notify();
    }

    fn delete_tag(&mut self, tag: TagId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = None;
        self.filter.tags.remove(&tag);
        let mut deleted = Err(focus_model::Refused);
        self.edit(cx, |library, _| deleted = library.delete_tag(tag));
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
            page.notice = None;
            page.close_popover(true, window, cx);
        })
        .detach();
        // A rename can merge two tags, so only Enter applies it.
        let _blur = cx.on_blur(&field.focus_handle(cx), window, |page, window, cx| {
            if matches!(page.popover, Some(Popover::Rename { .. })) {
                page.popover = None;
                page.notice = None;
                cx.notify();
                if window.focused(cx).is_none() {
                    window.focus(&page.list_focus, cx);
                }
            }
        });
        window.focus(&field.focus_handle(cx), cx);
        self.notice = None;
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
        let old = self
            .library
            .read(cx)
            .tag(tag)
            .map(|tag| tag.name().as_str().to_owned());
        self.popover = None;
        let mut renamed = Err(focus_model::Refused);
        self.edit(cx, |library, _| renamed = library.rename_tag(tag, &name));
        let survivor = match renamed {
            Ok(Renamed::InPlace) | Err(_) => {
                self.notice = None;
                tag
            }
            Ok(Renamed::Merged { into }) => {
                if self.filter.tags.remove(&tag) {
                    self.filter.tags.insert(into);
                }
                self.notice = Some(Notice::Brief(format!(
                    "Merged {} into {}.",
                    quoted(old.as_deref().unwrap_or_default()),
                    quoted(name.as_str())
                )));
                into
            }
        };
        self.controls.focus(Control::Filter(survivor), window, cx);
        cx.notify();
    }
}
