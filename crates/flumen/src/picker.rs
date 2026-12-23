//! A popup list filtered by what is typed in its field: the Space picker of
//! the Tasks and Focus pages, and the Focus page's task picker. The arrows
//! move the pick, `Enter` or a click picks a row, and `Escape` dismisses
//! it. The page that opens it frames it and decides what a pick does.

use flumen_model::{CodeLang, Day, Space, SpaceId, TagId, TaskId};
use gpui::{
    Anchor, AnyElement, App, Context, Entity, EventEmitter, Focusable, Role, SharedString, Toggled,
    Window, actions, anchored, deferred, div, prelude::*, px,
};

use crate::clock::Clock;
use crate::keys;
use crate::motion;
use crate::platform::{self, KeyBinding};
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::spaces::{display_title, layout_label};
use crate::tasks::dates;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

actions!(picker, [PickUp, PickDown]);

const CONTEXT: &str = "Picker";
/// The most rows a picker lists at once.
const ROWS: usize = 8;
/// The most rows a picker in a dialog lists at once.
const DIALOG_ROWS: usize = 10;

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("up", PickUp, Some(CONTEXT)),
        KeyBinding::new("down", PickDown, Some(CONTEXT)),
        // `Tab` stays in the field too, so the popup never stays open
        // without the keys.
        KeyBinding::new("tab", PickDown, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PickUp, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickKey {
    Space(SpaceId),
    Task(TaskId),
    Tag(TagId),
    /// Make a tag of the text in the field.
    NewTag,
    Lang(CodeLang),
    /// Make a task named after the note the picker links.
    NewTask,
    /// The row at this place in a list of the caller's own.
    Command(usize),
}

pub struct PickRow {
    pub key: PickKey,
    pub title: SharedString,
    /// What tells apart rows with the same title.
    pub detail: Option<String>,
    pub checked: bool,
}

/// A row was picked, with whether it showed checked.
pub struct Picked {
    pub key: PickKey,
    pub checked: bool,
}

pub struct Dismissed;

/// What a picker lists for the text in its field.
pub struct Listed {
    pub rows: Vec<PickRow>,
    /// How many more match than `rows` holds.
    pub more: usize,
}

impl From<Vec<PickRow>> for Listed {
    fn from(rows: Vec<PickRow>) -> Listed {
        Listed { rows, more: 0 }
    }
}

type Rows = Box<dyn Fn(&str, &App) -> Listed>;
/// The icon a dialog's row shows for its key, when the caller knows one.
type Icons = Box<dyn Fn(PickKey, &App) -> Option<crate::editor::icons::Glyph>>;

pub struct Picker {
    field: Entity<TextField>,
    pick: usize,
    rows: Rows,
    empty: &'static str,
    /// The probes of the field and of each row.
    probes: (&'static str, &'static str),
    width: f32,
    /// In a centred dialog: the field framed with an Add button, and rows
    /// as the design's dialogs list them, each with its icon.
    dialog: Option<&'static str>,
    icons: Option<Icons>,
}

impl EventEmitter<Picked> for Picker {}
impl EventEmitter<Dismissed> for Picker {}

impl Picker {
    /// A picker with its field focused.
    pub fn new<L: Into<Listed>>(
        placeholder: &'static str,
        empty: &'static str,
        probes: (&'static str, &'static str),
        rows: impl Fn(&str, &App) -> L + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Picker {
        let field = cx.new(|cx| TextField::new(placeholder, cx).compact());
        cx.subscribe_in(
            &field,
            window,
            |picker, field, _: &Submitted, window, cx| {
                picker.pick_highlighted(cx);
                window.focus(&field.focus_handle(cx), cx);
            },
        )
        .detach();
        cx.subscribe(&field, |_, _, _: &Cancelled, cx| cx.emit(Dismissed))
            .detach();
        cx.observe(&field, |picker, _, cx| {
            picker.pick = 0;
            cx.notify();
        })
        .detach();
        window.focus(&field.focus_handle(cx), cx);
        Picker {
            field,
            pick: 0,
            rows: Box::new(move |query, cx| rows(query, cx).into()),
            empty,
            probes,
            width: 280.,
            dialog: None,
            icons: None,
        }
    }

    /// Each dialog row's icon from `icons`, such as a note's kind.
    pub fn with_icons(
        mut self,
        icons: impl Fn(PickKey, &App) -> Option<crate::editor::icons::Glyph> + 'static,
    ) -> Picker {
        self.icons = Some(Box::new(icons));
        self
    }

    /// The same picker for a centred dialog: its field framed with a
    /// primary button that says `add` and picks as `Enter` does, or alone
    /// when `add` is empty, and its rows 39 px tall, each with its icon, a
    /// tag's name after its `#`.
    pub fn in_dialog(mut self, add: &'static str, cx: &mut Context<Self>) -> Picker {
        self.dialog = Some(add);
        self.field
            .update(cx, |field, cx| field.set_in_bar(13., 20., cx));
        self
    }

    /// What is typed in the field.
    pub fn query<'a>(&self, cx: &'a App) -> &'a str {
        self.field.read(cx).text()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.set_text("", cx));
    }

    /// Whether the picker's field has the keys.
    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    /// The rows shown, `ROWS` at most, and how many more match.
    pub fn listed(&self, cx: &App) -> Listed {
        let mut listed = (self.rows)(self.field.read(cx).text(), cx);
        let most = if self.dialog.is_some() {
            DIALOG_ROWS
        } else {
            ROWS
        };
        listed.more += listed.rows.len().saturating_sub(most);
        listed.rows.truncate(most);
        listed
    }

    fn pick_highlighted(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.listed(cx).rows.get(self.pick) {
            cx.emit(Picked {
                key: row.key,
                checked: row.checked,
            });
        }
    }

    fn move_pick(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.listed(cx).rows.len();
        self.pick = (self.pick as isize + by).clamp(0, count.saturating_sub(1) as isize) as usize;
        cx.notify();
    }
}

impl Picker {
    /// The picker as a dialog's body: the framed field with its button,
    /// then the rows, the highlighted one lit only once something is typed
    /// or the arrows moved it.
    fn render_dialog(
        &mut self,
        add: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::context_menu::{dialog_field, dialog_item, dialog_primary};
        use crate::editor::icons::menu as glyphs;
        let theme = *cx.global::<Theme>();
        let Listed { rows, more } = self.listed(cx);
        let (field_probe, item_probe) = self.probes;
        let lit = self.pick > 0 || !self.field.read(cx).text().is_empty();
        let selected = theme.accent_soft;
        let rows = rows.into_iter().enumerate().map(|(k, row)| {
            let key = row.key;
            let checked = row.checked;
            let (icon, title): (_, SharedString) = match key {
                PickKey::Tag(_) => (
                    if checked { glyphs::CHECK } else { glyphs::TAG },
                    format!("#{}", row.title).into(),
                ),
                PickKey::NewTag | PickKey::NewTask => (glyphs::PLUS, row.title.clone()),
                PickKey::Task(_) => (glyphs::TASKS, row.title.clone()),
                _ if checked => (glyphs::CHECK, row.title.clone()),
                _ => (
                    self.icons
                        .as_ref()
                        .and_then(|icons| icons(key, cx))
                        .unwrap_or(glyphs::NOTE),
                    row.title.clone(),
                ),
            };
            dialog_item(
                SharedString::from(format!("pick-{key:?}")),
                title,
                Some(icon),
                &theme,
            )
            .role(Role::ListBoxOption)
            // The arrows move through the rows from the field.
            .tab_stop(false)
            .aria_selected(k == self.pick)
            .when(checked, |item| item.aria_toggled(Toggled::True))
            .when(lit && k == self.pick, |item| item.bg(selected))
            .child(probe(item_probe, k))
            .on_click(cx.listener(move |picker, _, window, cx| {
                cx.emit(Picked { key, checked });
                window.focus(&picker.field.focus_handle(cx), cx);
            }))
        });
        let button = dialog_primary("picker-add", add, &theme)
            .child(probe("picker-add", 0))
            .on_click(cx.listener(|picker, _, window, cx| {
                picker.pick_highlighted(cx);
                window.focus(&picker.field.focus_handle(cx), cx);
            }));
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|picker, _: &PickUp, _, cx| picker.move_pick(-1, cx)))
            .on_action(cx.listener(|picker, _: &PickDown, _, cx| picker.move_pick(1, cx)))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .mb(px(12.))
                    .child(dialog_field(&self.field, field_probe, &theme, window, cx))
                    .when(!add.is_empty(), |row| row.child(button)),
            )
            .children(rows)
            .when(more > 0, |list| {
                list.child(
                    div()
                        .relative()
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(crate::ui::TEXT_XS))
                        .text_color(theme.ink_3)
                        .child(probe("picker-more", 0))
                        .child(trn!(
                            "{count} more. Type to find one.",
                            "{count} more. Type to find one.",
                            more
                        )),
                )
            })
            .into_any_element()
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(add) = self.dialog {
            return self.render_dialog(add, window, cx);
        }
        let theme = *cx.global::<Theme>();
        let Listed { rows, more } = self.listed(cx);
        let empty = rows.is_empty();
        let (field_probe, item_probe) = self.probes;
        let rows = rows.into_iter().enumerate().map(|(k, row)| {
            let hover = theme.hover;
            let key = row.key;
            let checked = row.checked;
            div()
                .id(SharedString::from(format!("pick-{key:?}")))
                .role(Role::ListBoxOption)
                .aria_label(row.title.clone())
                .aria_selected(k == self.pick)
                .when(checked, |item| item.aria_toggled(Toggled::True))
                .relative()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(crate::ui::H))
                .px(px(8.))
                .rounded(px(crate::ui::R2))
                .text_size(px(crate::ui::TEXT))
                .text_color(theme.ink)
                .hover(move |s| s.bg(hover))
                .when(k == self.pick, |item| item.bg(theme.accent_soft))
                .child(probe(item_probe, k))
                .child(
                    div()
                        .flex_none()
                        .w(px(crate::ui::ICON_SM))
                        .text_color(theme.accent_ink)
                        .when(checked, |mark| {
                            mark.child(crate::ui::glyph(
                                crate::editor::icons::menu::CHECK,
                                crate::ui::ICON_SM,
                            ))
                        }),
                )
                .child(div().flex_1().min_w_0().truncate().child(row.title))
                .children(row.detail.map(|detail| {
                    div()
                        .flex_none()
                        .text_size(px(crate::ui::TEXT_XS))
                        .text_color(theme.ink_3)
                        .child(detail)
                }))
                .cursor_pointer()
                .on_click(cx.listener(move |picker, _, window, cx| {
                    cx.emit(Picked { key, checked });
                    window.focus(&picker.field.focus_handle(cx), cx);
                }))
        });
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|picker, _: &PickUp, _, cx| picker.move_pick(-1, cx)))
            .on_action(cx.listener(|picker, _: &PickDown, _, cx| picker.move_pick(1, cx)))
            .w(px(self.width))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .relative()
                    .child(self.field.clone())
                    .child(probe(field_probe, 0)),
            )
            .child(div().h(px(1.)).my(px(4.)).bg(theme.line))
            .children(rows)
            .when(empty, |list| {
                list.child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_color(theme.ink_3)
                        .child(self.empty),
                )
            })
            .when(more > 0, |list| {
                list.child(
                    div()
                        .relative()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(crate::ui::TEXT_XS))
                        .text_color(theme.ink_3)
                        .child(probe("picker-more", 0))
                        .child(trn!(
                            "{count} more. Type to find one.",
                            "{count} more. Type to find one.",
                            more
                        )),
                )
            })
            .into_any_element()
    }
}

/// A popup's frame, anchored at its `anchor` corner to the element it
/// opens from and kept 8 px inside the window. A top corner opens it
/// downward and a bottom corner upward, 4 px clear of that element. It
/// takes the mouse, and a press outside it calls `close`.
#[track_caller]
pub fn popup_frame<V: 'static>(
    body: AnyElement,
    anchor: Anchor,
    theme: &Theme,
    cx: &mut Context<V>,
    close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    popup_frame_keyed(
        ("popup-enter", anchor.is_bottom() as usize),
        body,
        anchor,
        theme,
        cx,
        close,
    )
}

/// Like [`popup_frame`], with an explicit entrance animation key so swapping
/// directly between two different popovers at the same anchor replays the
/// 120 ms settle.
#[track_caller]
pub fn popup_frame_keyed<V: 'static>(
    key: impl Into<gpui::ElementId>,
    body: AnyElement,
    anchor: Anchor,
    theme: &Theme,
    cx: &mut Context<V>,
    close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    let place = gpui::ElementId::CodeLocation(*std::panic::Location::caller());
    let menu = keys::hold(div(), place, false, cx)
        .key_context(keys::ITEMS)
        .occlude()
        .map(|menu| match anchor.is_bottom() {
            true => menu.mb(px(4.)),
            false => menu.mt(px(4.)),
        })
        .map(|menu| crate::context_menu::menu_frame(menu, theme))
        .on_mouse_down_out(cx.listener(move |view, _, window, cx| close(view, window, cx)))
        .child(body);
    let settle = if anchor.is_bottom() { 4. } else { -4. };
    let menu = motion::popover_enter(menu, key, settle);
    deferred(
        anchored()
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.))
            .child(menu),
    )
    .into_any_element()
}

/// The active notes, newest first, whose name holds `query`, ignoring
/// case, each checked when `checked` says so. An untitled note shows its
/// kind and the day it was made.
pub fn space_rows(
    library: &AppLibrary,
    query: &str,
    checked: impl Fn(SpaceId) -> bool,
    cx: &App,
) -> Vec<PickRow> {
    let today = Clock::today(cx);
    let query = query.trim().to_lowercase();
    library
        .active()
        .filter(|space| titled(space, &query))
        .take(ROWS)
        .map(|space: &Space| PickRow {
            key: PickKey::Space(space.id()),
            title: display_title(space),
            detail: space
                .title()
                .is_none()
                .then(|| untitled_detail(space, today)),
            checked: checked(space.id()),
        })
        .collect()
}

/// What tells one untitled Space from another: its layout and the day it
/// was made.
fn untitled_detail(space: &Space, today: Day) -> String {
    let created = platform::local_day(space.created_at());
    format!(
        "{} \u{b7} {}",
        layout_label(space.layout()),
        dates::chip(created, today)
    )
}

/// Where a capture can move: the active Spaces whose title holds `query`,
/// ignoring case, the one used last first, each with its layout, and an
/// untitled one with the day it was made too. The Inbox is never one of
/// them.
pub fn move_rows(library: &AppLibrary, query: &str, cx: &App) -> Listed {
    let today = Clock::today(cx);
    let query = query.trim().to_lowercase();
    let rows: Vec<PickRow> = library
        .recent_where(ROWS, |space| titled(space, &query))
        .into_iter()
        .map(|space| PickRow {
            key: PickKey::Space(space.id()),
            title: display_title(space),
            detail: Some(match space.title() {
                Some(_) => layout_label(space.layout()).to_owned(),
                None => untitled_detail(space, today),
            }),
            checked: false,
        })
        .collect();
    let matching = library
        .active()
        .filter(|space| titled(space, &query))
        .count();
    Listed {
        more: matching.saturating_sub(rows.len()),
        rows,
    }
}

/// Whether the title a Space shows holds `query`, which is in lower case.
fn titled(space: &Space, query: &str) -> bool {
    display_title(space).to_lowercase().contains(query)
}
