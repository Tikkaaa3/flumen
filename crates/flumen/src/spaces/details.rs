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

use crate::i18n::{tr, trc, tx};
use flumen_model::{Day, Space, SpaceId};
use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, Entity, Focusable, KeyBinding, Role,
    SharedString, Stateful, Window, actions, div, point, prelude::*, px,
};

use super::SpacesPage;
use super::tags::{Control, Dismiss};

use crate::platform;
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
/// The width of the panel's labels, so the values line up.
const LABEL_WIDTH: f32 = 92.;
/// The tallest the panel gets, and the least it shrinks to in a short
/// window, where it scrolls.
const PANEL_MOST: f32 = 420.;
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
    /// Whether Add name and Add detail show their fields.
    pub(super) adding_name: bool,
    pub(super) adding_detail: bool,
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
            TextField::new(tx("Add a name\u{2026}"), cx)
                .named(tx("Add a name"))
                .compact()
                .placeholder_size(12.5)
        });
        let add = cx.new(|cx| {
            TextField::new(tx("Add a detail, as status: draft"), cx)
                .named(tx("Add a detail"))
                .compact()
                .placeholder_size(12.5)
        });
        let edit = cx.new(|cx| TextField::new(tx("Value"), cx).named(tx("Value")).compact());
        let key = cx.new(|cx| TextField::new(tx("Key"), cx).named(tx("Key")).compact());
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
            adding_name: false,
            adding_detail: false,
            linked: 0,
            room: std::rc::Rc::new(std::cell::Cell::new(PANEL_MOST)),
        }
    }
}

/// A day as the line writes it, `2026-11-27`.
fn day_text(day: Day) -> String {
    let (y, m, d) = day.civil();
    format!("{y:04}-{m:02}-{d:02}")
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
    let mut parts = vec![trf!("Created {day}", day = day_text(created))];
    if edited != created {
        parts.push(trf!("Edited {day}", day = day_text(edited)));
    }
    if !names.is_empty() {
        let all = names.join(", ");
        let shown = match all.char_indices().nth(NAMES_SHOWN) {
            Some((at, _)) => format!("{}\u{2026}", all[..at].trim_end().trim_end_matches(',')),
            None => all,
        };
        parts.push(trf!("Also called {names}", names = shown));
    }
    if linked > 0 {
        parts.push(trn!(
            "Linked from {count} note",
            "Linked from {count} notes",
            linked
        ));
    }
    if details > 0 {
        parts.push(trn!("{count} detail", "{count} details", details));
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
        let chevron = div().flex_none().w(px(12. * scale)).child(crate::ui::glyph(
            if open {
                crate::editor::icons::CHEVRON_DOWN
            } else {
                crate::editor::icons::CHEVRON_RIGHT
            },
            12. * scale,
        ));
        let line = self
            .details_control(
                Control::DetailsLine,
                "note-details",
                Role::Button,
                trf!(
                    "Note details: {details}",
                    details = parts.join(trc("list separator", ", "))
                ),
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
                tr("Note details"),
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
        // The details open in the Note details dialog.
        let panel: Option<AnyElement> = None;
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
        self.details.adding_name = focus;
        self.details.adding_detail = false;
        self.linked_open.remove(&id);
        self.linked_from_open.remove(&id);
        if focus {
            let field = self.details.name.focus_handle(cx);
            window.focus(&field, cx);
        }
        cx.notify();
    }

    /// Gives the keys to Add detail (`detail`) or Add name: its field
    /// while it shows, else its button, as a removed `x` leaves the dialog.
    fn focus_adding(&mut self, detail: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (adding, field, control) = match detail {
            true => (
                self.details.adding_detail,
                &self.details.add,
                Control::DetailsAddDetail,
            ),
            false => (
                self.details.adding_name,
                &self.details.name,
                Control::DetailsAddName,
            ),
        };
        match adding {
            true => window.focus(&field.focus_handle(cx), cx),
            false => self.controls.focus(control, window, cx),
        }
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
        self.details.adding_name = false;
        self.details.adding_detail = false;
        if refocus {
            self.controls.focus(Control::DetailsLine, window, cx);
        }
        cx.notify();
    }

    /// The Note details dialog's rows, as the design lists them: Name,
    /// which renames; Also called, with each other name and **Add name**;
    /// Details, each a key and a value, with **Add detail**; Folder,
    /// Created, Words and Tags, which opens the Tags dialog; then the
    /// tasks that link here and the notes that link here, each opening.
    pub(super) fn details_dialog(
        &mut self,
        space: &Space,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::context_menu::{dialog_item, menu_icon};
        use crate::editor::icons::menu as glyphs;
        let id = space.id();
        let hover = theme.hover;
        // A row of the design's settings list: its label, then what it
        // holds at the right, over a hairline.
        let setting = |label: &'static str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .min_h(px(60.))
                .py(px(13.))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex_none()
                        .text_size(px(14.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(label),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .gap(px(4.))
                        .min_w_0()
                        .text_size(px(13.))
                        .child(value),
                )
                .into_any_element()
        };
        // A quiet button at a row's right, as the design's Name and Tags.
        let quiet =
            |id: SharedString, label: SharedString, icon: Option<crate::editor::icons::Glyph>| {
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .px(px(7.))
                    .py(px(7.))
                    .rounded(px(crate::ui::R2))
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .children(icon.map(|glyph| menu_icon(glyph, theme.text)))
                    .child(div().min_w_0().truncate().child(label))
            };
        // A small `x` that takes one thing off.
        let remove_button = |page: &mut SpacesPage,
                             control: Control,
                             element: SharedString,
                             label: String,
                             cx: &mut Context<SpacesPage>| {
            page.details_control(control, element, Role::Button, label, theme, cx)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded(px(crate::ui::R2))
                .text_color(theme.ink_3)
                .hover(move |s| s.bg(hover))
                .child(crate::ui::glyph(
                    crate::editor::icons::CLOSE,
                    crate::ui::ICON_SM,
                ))
        };
        let mut rows: Vec<AnyElement> = vec![];
        // Name: a press renames the note's title in place.
        let name = super::display_title(space);
        rows.push(setting(
            tr("Name"),
            quiet("note-details-name".into(), name, None)
                .child(probe("note-details-rename", 0))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.close_details(false, window, cx);
                    page.rename_from_heading(id, None, window, cx);
                }))
                .into_any_element(),
        ));
        // Also called: each name with its `x`, then Add name, which shows
        // the field that adds one.
        let names: Vec<String> = space
            .names()
            .iter()
            .map(|n| n.as_str().to_owned())
            .collect();
        let mut held: Vec<AnyElement> = vec![];
        for (k, name) in names.iter().enumerate() {
            let remove = remove_button(
                self,
                Control::DetailNameRemove(k),
                format!("note-details-name-remove-{k}").into(),
                trf!("Remove the name {name}", name = name),
                cx,
            )
            .child(probe("note-details-name-remove", k))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.edit(cx, |library, _| {
                    let _ = library.remove_space_name(id, k);
                });
                // The `x` is gone, so the keys go on to Add name.
                page.focus_adding(false, window, cx);
            }));
            held.push(
                div()
                    .id(SharedString::from(format!("note-details-name-{k}")))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .pl(px(8.))
                    .rounded(px(crate::ui::R2))
                    .bg(theme.raised)
                    .child(div().truncate().child(name.clone()))
                    .child(remove)
                    .into_any_element(),
            );
        }
        let adding_name = self.details.adding_name;
        held.push(match adding_name {
            true => crate::context_menu::dialog_field(
                &self.details.name,
                "note-details-name-field",
                theme,
                window,
                cx,
            )
            .w(px(220.))
            .flex_none()
            .h(px(34.))
            .into_any_element(),
            false => self
                .details_control(
                    Control::DetailsAddName,
                    "note-details-add-name",
                    Role::Button,
                    tr("Add name"),
                    theme,
                    cx,
                )
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(7.))
                .py(px(7.))
                .rounded(px(crate::ui::R2))
                .font_weight(gpui::FontWeight::MEDIUM)
                .hover(move |s| s.bg(hover))
                .child(menu_icon(glyphs::PLUS, theme.text))
                .child(tr("Add name"))
                .child(probe("note-details-add-name", 0))
                .on_click(cx.listener(|page, _, window, cx| {
                    page.details.adding_name = true;
                    let field = page.details.name.focus_handle(cx);
                    window.focus(&field, cx);
                    cx.notify();
                }))
                .into_any_element(),
        });
        rows.push(setting(
            tr("Also called"),
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .items_center()
                .gap(px(4.))
                .children(held)
                .into_any_element(),
        ));
        // Details: each key and value, the value and the key changed by a
        // press, then Add detail, as `status: draft`.
        let editing = self.details.editing;
        let renaming = self.details.renaming;
        let mut held: Vec<AnyElement> = vec![];
        for (k, detail) in space.details().iter().enumerate() {
            let key = detail.key().to_owned();
            let value = detail.value().to_owned();
            let shown: AnyElement = match editing == Some(k) {
                true => div()
                    .w(px(140.))
                    .child(self.details.edit.clone())
                    .into_any_element(),
                false => {
                    let shown_value = value.clone();
                    self.details_control(
                        Control::DetailEdit(k),
                        SharedString::from(format!("note-details-edit-{k}")),
                        Role::Button,
                        trf!("{key}: {value}. Change it", key = key, value = value),
                        theme,
                        cx,
                    )
                    .relative()
                    .min_w_0()
                    .px(px(4.))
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
                trf!("Remove the detail {key}", key = key),
                cx,
            )
            .child(probe("note-details-remove", k))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.details.editing = None;
                page.details.renaming = None;
                page.edit(cx, |library, _| {
                    let _ = library.remove_space_detail(id, k);
                });
                // The `x` is gone, so the keys go on to Add detail.
                page.focus_adding(true, window, cx);
            }));
            let named: AnyElement = match renaming == Some(k) {
                true => div()
                    .w(px(LABEL_WIDTH))
                    .child(self.details.key.clone())
                    .into_any_element(),
                false => {
                    let key_text = key.clone();
                    self.details_control(
                        Control::DetailKey(k),
                        SharedString::from(format!("note-details-key-{k}")),
                        Role::Button,
                        trf!("{key}. Rename it", key = key),
                        theme,
                        cx,
                    )
                    .relative()
                    .px(px(4.))
                    .rounded(px(4.))
                    .text_color(theme.muted)
                    .hover(move |s| s.bg(hover))
                    .child(div().truncate().child(format!("{key}:")))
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
            held.push(
                div()
                    .id(SharedString::from(format!("note-details-row-{k}")))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .pl(px(4.))
                    .rounded(px(crate::ui::R2))
                    .bg(theme.raised)
                    .child(named)
                    .child(shown)
                    .child(remove)
                    .into_any_element(),
            );
        }
        let adding_detail = self.details.adding_detail;
        held.push(match adding_detail {
            true => crate::context_menu::dialog_field(
                &self.details.add,
                "note-details-add-field",
                theme,
                window,
                cx,
            )
            .w(px(220.))
            .flex_none()
            .h(px(34.))
            .into_any_element(),
            false => self
                .details_control(
                    Control::DetailsAddDetail,
                    "note-details-add-detail",
                    Role::Button,
                    tr("Add detail"),
                    theme,
                    cx,
                )
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(7.))
                .py(px(7.))
                .rounded(px(crate::ui::R2))
                .font_weight(gpui::FontWeight::MEDIUM)
                .hover(move |s| s.bg(hover))
                .child(menu_icon(glyphs::PLUS, theme.text))
                .child(tr("Add detail"))
                .child(probe("note-details-add-detail", 0))
                .on_click(cx.listener(|page, _, window, cx| {
                    page.details.adding_detail = true;
                    let field = page.details.add.focus_handle(cx);
                    window.focus(&field, cx);
                    cx.notify();
                }))
                .into_any_element(),
        });
        rows.push(setting(
            tr("Details"),
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .items_center()
                .gap(px(4.))
                .children(held)
                .into_any_element(),
        ));
        // Folder, Created and Words, as text.
        let (folder, words, tags) = {
            let library = self.library.read(cx);
            let folder = library
                .space_folder(id)
                .map_or(trc("no folder", "None").to_owned(), |folder| {
                    library.folder_path(folder).replace('/', " / ")
                });
            let words = library.document(id).map(|doc| {
                use unicode_segmentation::UnicodeSegmentation;
                doc.iter()
                    .map(|(block, _)| block.text().unicode_words().count())
                    .sum::<usize>()
            });
            let tags = super::tags::tag_names(library, space, &std::collections::BTreeSet::new())
                .into_iter()
                .map(|(_, name)| format!("#{name}"))
                .collect::<Vec<_>>()
                .join(" ");
            (folder, words, tags)
        };
        rows.push(setting(
            tr("Folder"),
            div().child(folder).into_any_element(),
        ));
        let (y, m, d) = platform::local_day(space.created_at()).civil();
        rows.push(setting(
            tr("Created"),
            div()
                .child(trcf!(
                    "date: numeric",
                    "{month}/{day}/{year}",
                    month = m,
                    day = d,
                    year = y
                ))
                .into_any_element(),
        ));
        if let Some(words) = words {
            rows.push(setting(
                tr("Words"),
                div().child(super::thousands(words)).into_any_element(),
            ));
        }
        // Tags: a press opens the Tags dialog.
        let (label, icon): (SharedString, _) = match tags.is_empty() {
            true => (tr("Add tag").into(), Some(glyphs::PLUS)),
            false => (tags.into(), None),
        };
        rows.push(setting(
            tr("Tags"),
            quiet("note-details-tags".into(), label, icon)
                .child(probe("note-details-tags", 0))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.close_details(false, window, cx);
                    page.open_tag_picker(id, super::PickerFrom::Heading, window, cx);
                }))
                .into_any_element(),
        ));
        // The tasks that link here, then the notes that do.
        let group = |text: &'static str| {
            div()
                .mt(px(22.))
                .mb(px(5.))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.accent)
                .child(text)
                .into_any_element()
        };
        rows.push(group(tr("Linked tasks")));
        for (k, task) in self.linked_tasks(id, cx).into_iter().enumerate() {
            let task_id = task.id;
            rows.push(
                dialog_item(
                    SharedString::from(format!("note-details-task-{k}")),
                    task.title,
                    Some(glyphs::TASKS),
                    theme,
                )
                .child(probe("note-details-task", k))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.close_details(false, window, cx);
                    window.dispatch_action(Box::new(crate::shell::ShowTask(task_id)), cx);
                }))
                .into_any_element(),
            );
        }
        rows.push(group(tr("Linked from")));
        let from = self.library.read(cx).linked_from(id);
        for (k, from) in from.into_iter().enumerate() {
            let title: SharedString = self
                .library
                .read(cx)
                .space(from.space)
                .map_or(tr("Untitled").into(), super::display_title);
            let (note, block) = (from.space, from.block);
            rows.push(
                dialog_item(
                    SharedString::from(format!("note-details-from-{k}")),
                    title,
                    Some(glyphs::NOTE),
                    theme,
                )
                .child(probe("note-details-linked-from", k))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.close_details(false, window, cx);
                    page.open_at(note, super::Landing::LineEnd(block), cx);
                }))
                .into_any_element(),
            );
        }
        div()
            .id("note-details-panel")
            .key_context(DETAILS)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .mt(px(-6.))
            .child(probe("note-details-panel", 0))
            .children(rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
