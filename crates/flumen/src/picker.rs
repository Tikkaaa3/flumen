//! A popup list filtered by what is typed in its field: the Space picker of
//! the Tasks and Focus pages, the Focus page's task picker, and the command
//! palette. The arrows
//! move the pick, `Enter` or a click picks a row, and `Escape` dismisses
//! it. The page that opens it frames it and decides what a pick does.

use flumen_model::{CodeLang, Day, Space, SpaceId, TagId, TaskId};
use gpui::{
    Anchor, AnyElement, App, Context, Entity, EventEmitter, Focusable, KeyBinding, Role,
    SharedString, Toggled, Window, actions, anchored, deferred, div, prelude::*, px,
};

use crate::clock::Clock;
use crate::keys;
use crate::motion;
use crate::platform::{self, CAPTION_FONT, GLYPH_CHECK};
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

pub fn bind_keys(cx: &mut App) {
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
    /// The command palette's action at this place in its list.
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

pub struct Picker {
    field: Entity<TextField>,
    pick: usize,
    rows: Rows,
    empty: &'static str,
    /// The probes of the field and of each row.
    probes: (&'static str, &'static str),
    width: f32,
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
        }
    }

    /// The same picker `width` pixels wide.
    pub fn wide(mut self, width: f32) -> Picker {
        self.width = width;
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
        listed.more += listed.rows.len().saturating_sub(ROWS);
        listed.rows.truncate(ROWS);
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

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .hover(move |s| s.bg(hover))
                .when(k == self.pick, |item| item.bg(theme.selected))
                .child(probe(item_probe, k))
                .child(
                    div()
                        .w(px(14.))
                        .font_family(CAPTION_FONT)
                        .text_size(px(11.))
                        .text_color(theme.accent)
                        .when(checked, |mark| mark.child(GLYPH_CHECK)),
                )
                .child(div().flex_1().min_w_0().truncate().child(row.title))
                .children(row.detail.map(|detail| {
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(theme.muted)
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
            .child(div().h(px(1.)).my(px(4.)).bg(theme.border))
            .children(rows)
            .when(empty, |list| {
                list.child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_color(theme.muted)
                        .child(self.empty),
                )
            })
            .when(more > 0, |list| {
                list.child(
                    div()
                        .relative()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(probe("picker-more", 0))
                        .child(format!("{more} more. Type to find one.")),
                )
            })
    }
}

/// A popup's frame, anchored at its `anchor` corner to the element it
/// opens from and kept 8 px inside the window. A top corner opens it
/// downward and a bottom corner upward, 4 px clear of that element. It
/// takes the mouse, and a press outside it calls `close`.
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
pub fn popup_frame_keyed<V: 'static>(
    key: impl Into<gpui::ElementId>,
    body: AnyElement,
    anchor: Anchor,
    theme: &Theme,
    cx: &mut Context<V>,
    close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    let menu = div()
        .key_context(keys::ITEMS)
        .occlude()
        .map(|menu| match anchor.is_bottom() {
            true => menu.mb(px(4.)),
            false => menu.mt(px(4.)),
        })
        .p(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .shadow_md()
        .text_size(px(13.))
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
