//! A note's details: a faint line, "Created 2026-11-27 · Edited 2026-11-28
//! · Also called Rust Flashcards · Linked from 1 note · 1 detail", and the
//! panel it opens, which floats under it as the Linked panels do and pushes
//! nothing. The panel lists when the note was made and edited, its other
//! names (**Also called**), the notes that link to it, and its own details,
//! each a key and a value, with **Add a detail**. A press on a key or a
//! value changes it.
//!
//! On a note page the line has a row of its own under the tags at the head
//! of the first sheet; on a note space it sits in the title chip's row,
//! after the tags, or under the chip while it is folded. Like tags, a change here is no undo step and doesn't
//! move the note's edited time.

use flumen_model::{Day, Space, SpaceId, Timestamp};
use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, Entity, Focusable, KeyBinding, Role,
    SharedString, Stateful, Window, actions, div, point, prelude::*, px,
};

use super::SpacesPage;
use super::tags::{Control, Dismiss};

use crate::platform::{self, CAPTION_FONT, GLYPH_CLOSE};
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

actions!(spaces, [ShowDetails]);

/// The details line with the keys, where `Shift+F10` opens its panel as
/// `Enter` does.
const LINE: &str = "NoteDetailsLine";
/// The line and its panel, where `Esc` closes the panel however it was
/// opened.
const DETAILS: &str = "NoteDetails";
/// The panel's width, as the Linked panel's.
const PANEL_WIDTH: f32 = 300.;
/// The width of the panel's labels, so the values line up.
const LABEL_WIDTH: f32 = 92.;
/// The tallest the panel gets, and the least it shrinks to in a short
/// window, where it scrolls.
const PANEL_MOST: f32 = 420.;
const PANEL_LEAST: f32 = 96.;
/// Room the panel leaves at the window's foot, for the note's foot strip.
const FOOT_ROOM: f32 = 40.;

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("shift-f10", ShowDetails, Some(LINE)),
        KeyBinding::new("menu", ShowDetails, Some(LINE)),
        KeyBinding::new("escape", Dismiss, Some(DETAILS)),
    ]);
}

/// The panel's state: which note it is open for, and its fields.
pub(super) struct Details {
    /// The note whose panel is open.
    pub(super) open: Option<SpaceId>,
    /// **Add a name**.
    name: Entity<TextField>,
    /// **Add a detail**, as `status: draft`.
    add: Entity<TextField>,
    /// A detail's value while it is changed.
    edit: Entity<TextField>,
    /// The detail `edit` changes, by place.
    editing: Option<usize>,
    /// A detail's key while it is renamed.
    key: Entity<TextField>,
    /// The detail `key` renames, by place.
    renaming: Option<usize>,
    /// How many notes link to the note the pane draws, as it counted them
    /// this frame, for the line.
    pub(super) linked: usize,
    /// The room under the line down to the window's foot, as the last
    /// frame measured it, which the panel keeps within.
    room: std::rc::Rc<std::cell::Cell<f32>>,
}

impl Details {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SpacesPage>) -> Details {
        let name = cx.new(|cx| {
            TextField::new("Add a name\u{2026}", cx)
                .named("Add a name")
                .compact()
                .placeholder_size(12.5)
        });
        let add = cx.new(|cx| {
            TextField::new("Add a detail, as status: draft", cx)
                .named("Add a detail")
                .compact()
                .placeholder_size(12.5)
        });
        let edit = cx.new(|cx| TextField::new("Value", cx).named("Value").compact());
        let key = cx.new(|cx| TextField::new("Key", cx).named("Key").compact());
        // `Enter` renames the key; a blank or a reserved one keeps it.
        cx.subscribe_in(&key, window, |page, field, _: &Submitted, window, cx| {
            let text = field.read(cx).text().trim().to_owned();
            if let (Some(id), Some(place)) = (page.details.open, page.details.renaming.take()) {
                page.edit(cx, |library, _| {
                    let _ = library.rename_space_detail(id, place, &text);
                });
                page.controls.focus(Control::DetailKey(place), window, cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&key, window, |page, _, _: &Cancelled, window, cx| {
            if let Some(place) = page.details.renaming.take() {
                page.controls.focus(Control::DetailKey(place), window, cx);
            }
            cx.notify();
        })
        .detach();
        // `Enter` adds what is typed, and the field keeps the keys for the
        // next one.
        cx.subscribe_in(&name, window, |page, field, _: &Submitted, window, cx| {
            let text = field.read(cx).text().trim().to_owned();
            if let Some(id) = page.details.open
                && !text.is_empty()
            {
                page.edit(cx, |library, _| {
                    let _ = library.add_space_name(id, &text);
                });
                field.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&field.focus_handle(cx), cx);
            }
        })
        .detach();
        cx.subscribe_in(&add, window, |page, field, _: &Submitted, window, cx| {
            let text = field.read(cx).text().trim().to_owned();
            let (key, value) = text.split_once(':').unwrap_or((&text, ""));
            let (key, value) = (key.trim().to_owned(), value.trim().to_owned());
            if let Some(id) = page.details.open
                && !key.is_empty()
            {
                page.edit(cx, |library, _| {
                    let _ = library.add_space_detail(id, &key, &value);
                });
                field.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&field.focus_handle(cx), cx);
            }
        })
        .detach();
        cx.subscribe_in(&edit, window, |page, field, _: &Submitted, window, cx| {
            let value = field.read(cx).text().trim().to_owned();
            if let (Some(id), Some(place)) = (page.details.open, page.details.editing.take()) {
                page.edit(cx, |library, _| {
                    let _ = library.set_space_detail_value(id, place, &value);
                });
                page.controls.focus(Control::DetailEdit(place), window, cx);
            }
            cx.notify();
        })
        .detach();
        for field in [&name, &add] {
            cx.subscribe_in(field, window, |page, field, _: &Cancelled, window, cx| {
                // `Esc` clears what is typed, and in an empty field closes
                // the panel.
                match field.read(cx).text().is_empty() {
                    true => page.close_details(true, window, cx),
                    false => {
                        field.update(cx, |field, cx| field.set_text("", cx));
                        window.focus(&field.focus_handle(cx), cx);
                    }
                }
            })
            .detach();
        }
        cx.subscribe_in(&edit, window, |page, _, _: &Cancelled, window, cx| {
            if let Some(place) = page.details.editing.take() {
                page.controls.focus(Control::DetailEdit(place), window, cx);
            }
            cx.notify();
        })
        .detach();
        Details {
            open: None,
            name,
            add,
            edit,
            editing: None,
            key,
            renaming: None,
            linked: 0,
            room: std::rc::Rc::new(std::cell::Cell::new(PANEL_MOST)),
        }
    }
}

/// How tall the panel may be with `room` under its line: no more than
/// `PANEL_MOST`, and no less than `PANEL_LEAST`, where it scrolls.
fn panel_height(room: f32) -> f32 {
    (room - 4.).clamp(PANEL_LEAST, PANEL_MOST)
}

/// A day as the line writes it, `2026-11-27`.
fn day_text(day: Day) -> String {
    let (y, m, d) = day.civil();
    format!("{y:04}-{m:02}-{d:02}")
}

/// A moment as the panel writes it, `2026-11-27 14:05`.
fn moment_text(at: Timestamp) -> String {
    let local = platform::local_time(at);
    format!(
        "{} {:02}:{:02}",
        day_text(local.day),
        local.hour,
        local.minute
    )
}

fn notes_count(n: usize) -> String {
    match n {
        1 => "1 note".to_owned(),
        n => format!("{n} notes"),
    }
}

/// The most characters the line gives a note's other names before it
/// shortens them with an ellipsis.
const NAMES_SHOWN: usize = 48;

/// The parts of a note's details text: when it was made, when it was last
/// edited if that was another day, its other names, how many notes link to
/// it, and how many details of its own it has, each only when it applies.
pub(super) fn line_parts(
    created: Day,
    edited: Day,
    names: &[&str],
    linked: usize,
    details: usize,
) -> Vec<String> {
    let mut parts = vec![format!("Created {}", day_text(created))];
    if edited != created {
        parts.push(format!("Edited {}", day_text(edited)));
    }
    if !names.is_empty() {
        let all = names.join(", ");
        let shown = match all.char_indices().nth(NAMES_SHOWN) {
            Some((at, _)) => format!("{}\u{2026}", all[..at].trim_end().trim_end_matches(',')),
            None => all,
        };
        parts.push(format!("Also called {shown}"));
    }
    if linked > 0 {
        parts.push(format!("Linked from {}", notes_count(linked)));
    }
    match details {
        0 => {}
        1 => parts.push("1 detail".to_owned()),
        n => parts.push(format!("{n} details")),
    }
    parts
}

/// The focus ring a control shows while the keys reach it, as
/// `keys::tab_stop` draws one.
fn ring(theme: &Theme) -> impl Fn(gpui::StyleRefinement) -> gpui::StyleRefinement + 'static {
    let accent = theme.accent;
    move |s| {
        s.shadow(vec![BoxShadow {
            color: accent,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: true,
        }])
    }
}

impl SpacesPage {
    /// A control of the details line or its panel, which takes the keys by
    /// its own handle, as the tag controls do, and acts on `Enter`.
    fn details_control(
        &mut self,
        control: Control,
        id: impl Into<gpui::ElementId>,
        role: Role,
        label: impl Into<SharedString>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let handle = self.controls.handle(control, cx);
        div()
            .id(id)
            .track_focus(&handle)
            .role(role)
            .aria_label(label)
            .cursor_pointer()
            .focus_visible(ring(theme))
    }

    /// A note's faint details line, at `scale`: a small chevron, then the
    /// details text. On a note page it has a line of its own under the tags;
    /// on a note space it follows the tags in the title chip. A press,
    /// `Enter`, or `Shift+F10` opens the panel under it, and the chevron
    /// turns down while the panel is open.
    pub(super) fn details_line(
        &mut self,
        space: &Space,
        scale: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = space.id();
        // The pane counted the notes that link here as it drew this frame.
        let linked = self.details.linked;
        let names: Vec<&str> = space.names().iter().map(|name| name.as_str()).collect();
        let parts = line_parts(
            platform::local_day(space.created_at()),
            platform::local_day(space.updated_at()),
            &names,
            linked,
            space.details().len(),
        );
        let text = parts.join(" \u{b7} ");
        let passive = self.passive;
        let open = !passive && self.details.open == Some(id);
        let (faint, muted, hover) = (theme.faint, theme.muted, theme.hover);
        let chevron = div()
            .flex_none()
            .w(px(12. * scale))
            .font_family(CAPTION_FONT)
            .text_size(px(8. * scale))
            .child(if open {
                platform::GLYPH_DOWN
            } else {
                platform::GLYPH_RIGHT
            });
        let line = self
            .details_control(
                Control::DetailsLine,
                "note-details",
                Role::Button,
                format!("Note details: {}", parts.join(", ")),
                theme,
                cx,
            )
            .key_context(LINE)
            .aria_expanded(open)
            .relative()
            .flex()
            .items_center()
            .gap(px(4. * scale))
            .min_w_0()
            .max_w_full()
            .h(px(20. * scale))
            .px(px(4. * scale))
            .rounded(px(5. * scale))
            .text_size(px(12. * scale))
            .text_color(if open { muted } else { faint })
            .when(!passive, |line| {
                line.hover(move |s| s.text_color(muted).bg(hover))
            })
            .tooltip(crate::key_sheet::tooltip(
                "Note details",
                &[
                    crate::key_sheet::PRESS,
                    crate::key_sheet::Way::Bound(
                        crate::key_sheet::boxed::<ShowDetails>,
                        crate::key_sheet::DETAILS_LINE,
                    ),
                ],
            ))
            .child(chevron)
            .child(div().min_w_0().truncate().child(text))
            .child(probe("note-details", self.nth()))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .on_action(cx.listener(move |page, _: &ShowDetails, window, cx| {
                page.open_details(id, true, window, cx);
            }))
            .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                if page.passive {
                    return;
                }
                if page.details.open == Some(id) {
                    page.close_details(false, window, cx);
                } else {
                    let by_key = matches!(event, ClickEvent::Keyboard(_));
                    page.open_details(id, by_key, window, cx);
                    // Opened by a press, the line takes the keys, so `Esc`
                    // closes the panel as it does after `Enter`.
                    if !by_key {
                        page.controls.focus(Control::DetailsLine, window, cx);
                    }
                }
            }));
        let panel = open.then(|| self.details_panel(space, linked, theme, cx));
        // How far the window goes on under the line, so the panel stops
        // short of the pane's foot in a short window and scrolls.
        let room = self.details.room.clone();
        let measure = open.then(|| {
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let below =
                        f32::from(window.viewport_size().height - bounds.bottom()) - FOOT_ROOM;
                    if (room.get() - below).abs() > 0.5 {
                        room.set(below);
                        window.refresh();
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        div()
            .key_context(DETAILS)
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| {
                if page.details.open.is_some() {
                    page.close_details(true, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .relative()
            .flex()
            .flex_shrink(1.)
            .max_w_full()
            .min_w_0()
            .children(measure)
            .child(line)
            .children(
                panel.map(|panel| div().absolute().top_full().left_0().pt(px(4.)).child(panel)),
            )
            .into_any_element()
    }

    /// Opens the panel for `id`, and with `focus` gives its first field the
    /// keys. The Linked panels close, so one panel floats at a time.
    pub(super) fn open_details(
        &mut self,
        id: SpaceId,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.details.open = Some(id);
        self.details.editing = None;
        self.linked_open.remove(&id);
        self.linked_from_open.remove(&id);
        if focus {
            let field = self.details.name.focus_handle(cx);
            window.focus(&field, cx);
        }
        cx.notify();
    }

    /// Which of the panel's fields has the keys, as the report names it.
    pub(super) fn details_focus(&self, window: &Window, cx: &App) -> Option<&'static str> {
        [
            (&self.details.name, "details-name"),
            (&self.details.add, "details-add"),
            (&self.details.edit, "details-value"),
            (&self.details.key, "details-key-field"),
        ]
        .into_iter()
        .find(|(field, _)| field.focus_handle(cx).is_focused(window))
        .map(|(_, name)| name)
    }

    /// Closes the panel, and with `refocus` gives the line the keys.
    pub(super) fn close_details(
        &mut self,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.details.open.take().is_none() {
            return;
        }
        self.details.editing = None;
        self.details.renaming = None;
        if refocus {
            self.controls.focus(Control::DetailsLine, window, cx);
        }
        cx.notify();
    }

    /// The rows under the line: Created, Edited, Linked from, Also called
    /// with **Add a name**, and the note's own details with **Add a detail**.
    fn details_panel(
        &mut self,
        space: &Space,
        linked: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = space.id();
        let hover = theme.hover;
        let label = |text: &'static str| {
            div()
                .flex_none()
                .w(px(LABEL_WIDTH))
                .text_color(theme.muted)
                .child(text)
        };
        let row = || {
            div()
                .flex()
                .items_center()
                .min_h(px(26.))
                .px(px(8.))
                .gap(px(6.))
                .text_size(px(12.5))
        };
        // A small `x` that takes one thing off, faint until its row is
        // under the pointer or it has the keys.
        let remove_button = |page: &mut SpacesPage,
                             control: Control,
                             element: SharedString,
                             what: String,
                             group: SharedString,
                             cx: &mut Context<SpacesPage>| {
            page.details_control(
                control,
                element,
                Role::Button,
                format!("Remove {what}"),
                theme,
                cx,
            )
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded(px(5.))
            .font_family(CAPTION_FONT)
            .text_size(px(8.))
            .text_color(theme.faint)
            .group_hover(group, |s| s.text_color(theme.muted))
            .hover(move |s| s.bg(hover))
            .child(GLYPH_CLOSE)
        };
        let close = self
            .details_control(
                Control::DetailsClose,
                "note-details-close",
                Role::Button,
                "Close note details",
                theme,
                cx,
            )
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(24.))
            .rounded(px(6.))
            .font_family(CAPTION_FONT)
            .text_size(px(10.))
            .text_color(theme.muted)
            .hover(move |s| s.bg(hover))
            .child(GLYPH_CLOSE)
            .child(probe("note-details-close", 0))
            .on_click(cx.listener(|page, _, window, cx| page.close_details(true, window, cx)));
        let mut rows: Vec<AnyElement> = vec![
            row()
                .child(label("Created"))
                .child(moment_text(space.created_at()))
                .into_any_element(),
            row()
                .child(label("Edited"))
                .child(moment_text(space.updated_at()))
                .into_any_element(),
        ];
        if linked > 0 {
            let link = self
                .details_control(
                    Control::DetailsLinkedFrom,
                    "note-details-linked-from",
                    Role::Link,
                    format!("Linked from {}. Show them", notes_count(linked)),
                    theme,
                    cx,
                )
                .relative()
                .px(px(2.))
                .rounded(px(4.))
                .text_color(theme.link)
                .hover(|s| s.underline())
                .child(notes_count(linked))
                .child(probe("note-details-linked-from", 0))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.close_details(false, window, cx);
                    page.linked_from_open.insert(id);
                    page.linked_open.remove(&id);
                    cx.notify();
                }));
            rows.push(
                row()
                    .child(label("Linked from"))
                    .child(link)
                    .into_any_element(),
            );
        }
        rows.push(rule(theme));
        // Also called: each name with its `x`, then the field that adds one.
        let names: Vec<String> = space
            .names()
            .iter()
            .map(|n| n.as_str().to_owned())
            .collect();
        let mut name_rows: Vec<AnyElement> = vec![];
        for (k, name) in names.iter().enumerate() {
            let group: SharedString = format!("details-name-{k}").into();
            let remove = remove_button(
                self,
                Control::DetailNameRemove(k),
                format!("note-details-name-remove-{k}").into(),
                format!("the name {name}"),
                group.clone(),
                cx,
            )
            .child(probe("note-details-name-remove", k))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.edit(cx, |library, _| {
                    let _ = library.remove_space_name(id, k);
                });
                page.controls.focus(Control::DetailsClose, window, cx);
            }));
            name_rows.push(
                row()
                    .id(SharedString::from(format!("note-details-name-{k}")))
                    .group(group)
                    .child(label(if k == 0 { "Also called" } else { "" }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(2.))
                            .truncate()
                            .child(name.clone()),
                    )
                    .child(remove)
                    .into_any_element(),
            );
        }
        name_rows.push(
            row()
                .child(label(if names.is_empty() { "Also called" } else { "" }))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .child(self.details.name.clone())
                        .child(probe("note-details-name-field", 0)),
                )
                .into_any_element(),
        );
        rows.extend(name_rows);
        rows.push(rule(theme));
        // The note's own details: each key and value, the value changed by
        // its press, and a field that adds one.
        let editing = self.details.editing;
        let renaming = self.details.renaming;
        for (k, detail) in space.details().iter().enumerate() {
            let group: SharedString = format!("details-row-{k}").into();
            let key = detail.key().to_owned();
            let value = detail.value().to_owned();
            let shown: AnyElement = match editing == Some(k) {
                true => div()
                    .flex_1()
                    .min_w_0()
                    .child(self.details.edit.clone())
                    .into_any_element(),
                false => {
                    let shown_value = value.clone();
                    self.details_control(
                        Control::DetailEdit(k),
                        SharedString::from(format!("note-details-edit-{k}")),
                        Role::Button,
                        format!("{key}: {value}. Change it"),
                        theme,
                        cx,
                    )
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .px(px(2.))
                    .rounded(px(4.))
                    .hover(move |s| s.bg(hover))
                    .child(div().truncate().child(if shown_value.is_empty() {
                        SharedString::from("\u{2014}")
                    } else {
                        shown_value.into()
                    }))
                    .child(probe("note-details-edit", k))
                    .on_click(cx.listener(move |page, _, window, cx| {
                        let value = value.clone();
                        page.details.renaming = None;
                        page.details.editing = Some(k);
                        page.details.edit.update(cx, |field, cx| {
                            field.set_text(&value, cx);
                            field.select_whole(cx);
                        });
                        let field = page.details.edit.focus_handle(cx);
                        window.focus(&field, cx);
                        cx.notify();
                    }))
                    .into_any_element()
                }
            };
            let remove = remove_button(
                self,
                Control::DetailRemove(k),
                format!("note-details-remove-{k}").into(),
                format!("the detail {key}"),
                group.clone(),
                cx,
            )
            .child(probe("note-details-remove", k))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.details.editing = None;
                page.details.renaming = None;
                page.edit(cx, |library, _| {
                    let _ = library.remove_space_detail(id, k);
                });
                page.controls.focus(Control::DetailsClose, window, cx);
            }));
            let named: AnyElement = match renaming == Some(k) {
                true => div()
                    .flex_none()
                    .w(px(LABEL_WIDTH))
                    .child(self.details.key.clone())
                    .into_any_element(),
                false => {
                    let key_text = key.clone();
                    self.details_control(
                        Control::DetailKey(k),
                        SharedString::from(format!("note-details-key-{k}")),
                        Role::Button,
                        format!("{key}. Rename it"),
                        theme,
                        cx,
                    )
                    .relative()
                    .flex_none()
                    .w(px(LABEL_WIDTH))
                    .px(px(2.))
                    .rounded(px(4.))
                    .text_color(theme.muted)
                    .hover(move |s| s.bg(hover))
                    .child(div().truncate().child(key.clone()))
                    .child(probe("note-details-key", k))
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.details.editing = None;
                        page.details.renaming = Some(k);
                        page.details.key.update(cx, |field, cx| {
                            field.set_text(&key_text, cx);
                            field.select_whole(cx);
                        });
                        let field = page.details.key.focus_handle(cx);
                        window.focus(&field, cx);
                        cx.notify();
                    }))
                    .into_any_element()
                }
            };
            rows.push(
                row()
                    .id(SharedString::from(format!("note-details-row-{k}")))
                    .group(group)
                    .child(named)
                    .child(shown)
                    .child(remove)
                    .into_any_element(),
            );
        }
        rows.push(
            row()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .child(self.details.add.clone())
                        .child(probe("note-details-add-field", 0)),
                )
                .into_any_element(),
        );
        crate::motion::popover_enter(
            div()
                .id("note-details-panel")
                .occlude()
                .relative()
                .flex()
                .flex_col()
                .w(px(PANEL_WIDTH))
                .max_h(px(panel_height(self.details.room.get())))
                .overflow_y_scroll()
                .gap(px(1.))
                .p(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .shadow_lg()
                .text_color(theme.text)
                .child(probe("note-details-panel", 0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pl(px(8.))
                        .pb(px(2.))
                        .child(div().text_size(px(13.)).child("Note details"))
                        .child(close),
                )
                .children(rows),
            "note-details-enter",
            -4.,
        )
    }
}

/// A thin line between the panel's groups.
fn rule(theme: &Theme) -> AnyElement {
    div()
        .mx(px(8.))
        .my(px(3.))
        .h(px(1.))
        .bg(theme.border)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_keeps_within_a_short_window() {
        assert_eq!(panel_height(1000.), PANEL_MOST);
        assert_eq!(panel_height(304.), 300.);
        assert_eq!(panel_height(20.), PANEL_LEAST);
    }

    #[test]
    fn the_line_says_only_what_applies() {
        let day = |d| Day::from_civil(2026, 11, d).unwrap();
        assert_eq!(
            line_parts(day(27), day(27), &[], 0, 0),
            ["Created 2026-11-27"],
            "an edit the same day says nothing more"
        );
        assert_eq!(
            line_parts(day(27), day(28), &["Rust Ownership Flashcards"], 1, 0),
            [
                "Created 2026-11-27",
                "Edited 2026-11-28",
                "Also called Rust Ownership Flashcards",
                "Linked from 1 note",
            ]
        );
        assert_eq!(
            line_parts(day(1), day(1), &["A", "B"], 3, 2)[1..],
            ["Also called A, B", "Linked from 3 notes", "2 details"]
        );
        assert_eq!(line_parts(day(1), day(1), &[], 0, 1)[1..], ["1 detail"]);
        // Many long names are cut short.
        let long = [
            "Ownership and borrowing in Rust",
            "Flashcards about Rust ownership",
        ];
        let names = &line_parts(day(1), day(1), &long, 0, 0)[1];
        assert!(names.starts_with("Also called Ownership and borrowing in Rust, Flash"));
        assert!(names.ends_with('\u{2026}'), "{names}");
        assert!(names.chars().count() < "Also called ".len() + NAMES_SHOWN + 2);
    }
}
