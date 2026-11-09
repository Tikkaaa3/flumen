//! A popup list filtered by what is typed in its field: the Space picker of
//! the Tasks and Focus pages, and the Focus page's task picker. The arrows
//! move the pick, `Enter` or a click picks a row, and `Escape` dismisses
//! it. The page that opens it frames it and decides what a pick does.

use focus_model::{Space, SpaceId, TaskId};
use gpui::{
    Anchor, AnyElement, App, Context, Entity, EventEmitter, Focusable, KeyBinding, SharedString,
    Window, actions, anchored, deferred, div, prelude::*, px,
};

use crate::clock::Clock;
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
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickKey {
    Space(SpaceId),
    Task(TaskId),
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

/// The rows a picker lists for the text in its field.
type Rows = Box<dyn Fn(&str, &App) -> Vec<PickRow>>;

pub struct Picker {
    field: Entity<TextField>,
    pick: usize,
    rows: Rows,
    empty: &'static str,
    /// The probes of the field and of each row.
    probes: (&'static str, &'static str),
}

impl EventEmitter<Picked> for Picker {}
impl EventEmitter<Dismissed> for Picker {}

impl Picker {
    /// A picker with its field focused.
    pub fn new(
        placeholder: &'static str,
        empty: &'static str,
        probes: (&'static str, &'static str),
        rows: impl Fn(&str, &App) -> Vec<PickRow> + 'static,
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
            rows: Box::new(rows),
            empty,
            probes,
        }
    }

    fn rows(&self, cx: &App) -> Vec<PickRow> {
        let mut rows = (self.rows)(self.field.read(cx).text(), cx);
        rows.truncate(ROWS);
        rows
    }

    fn pick_highlighted(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.rows(cx).get(self.pick) {
            cx.emit(Picked {
                key: row.key,
                checked: row.checked,
            });
        }
    }

    fn move_pick(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.rows(cx).len();
        self.pick = (self.pick as isize + by).clamp(0, count.saturating_sub(1) as isize) as usize;
        cx.notify();
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let rows = self.rows(cx);
        let empty = rows.is_empty();
        let (field_probe, item_probe) = self.probes;
        let rows = rows.into_iter().enumerate().map(|(k, row)| {
            let hover = theme.hover;
            let key = row.key;
            let checked = row.checked;
            div()
                .id(SharedString::from(format!("pick-{key:?}")))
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
                .on_click(cx.listener(move |picker, _, window, cx| {
                    cx.emit(Picked { key, checked });
                    window.focus(&picker.field.focus_handle(cx), cx);
                }))
        });
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|picker, _: &PickUp, _, cx| picker.move_pick(-1, cx)))
            .on_action(cx.listener(|picker, _: &PickDown, _, cx| picker.move_pick(1, cx)))
            .w(px(280.))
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
    }
}

/// A popup's frame, anchored at its `anchor` corner to the element it
/// opens from and kept 8 px inside the window. It takes the mouse, and a
/// press outside it calls `close`.
pub fn popup_frame<V: 'static>(
    body: AnyElement,
    anchor: Anchor,
    theme: &Theme,
    cx: &mut Context<V>,
    close: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> AnyElement {
    let menu = div()
        .occlude()
        .mt(px(4.))
        .p(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .shadow_md()
        .text_size(px(13.))
        .on_mouse_down_out(cx.listener(move |view, _, _, cx| close(view, cx)))
        .child(body);
    deferred(
        anchored()
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.))
            .child(menu),
    )
    .into_any_element()
}

/// The active Spaces whose title holds `query`, ignoring case, newest
/// first, each checked when `checked` says so. An untitled Space shows its
/// layout and the day it was made.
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
        .filter(|space| display_title(space).to_lowercase().contains(&query))
        .take(ROWS)
        .map(|space: &Space| PickRow {
            key: PickKey::Space(space.id()),
            title: display_title(space),
            detail: space.title().is_none().then(|| {
                let created = platform::local_day(space.created_at());
                format!(
                    "{} \u{b7} {}",
                    layout_label(space.layout()),
                    dates::chip(created, today)
                )
            }),
            checked: checked(space.id()),
        })
        .collect()
}
