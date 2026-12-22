//! A card's own parts in the task panel: its labels, its colour, what it
//! says it is about, and its checklist. A list task has none of them.

use crate::i18n::{tr, tx};
use flumen_model::{LabelId, TagColor, clean_description};
use gpui::{Div, MouseButton, MouseDownEvent, Pixels, Point};

use super::*;
use crate::context_menu::{MenuRow, Swatch, menu};

/// The palette with each swatch's probe, for a label's colour.
const LABEL_SWATCHES: [(&str, TagColor); 8] = [
    ("label-color-red", TagColor::Red),
    ("label-color-orange", TagColor::Orange),
    ("label-color-yellow", TagColor::Yellow),
    ("label-color-green", TagColor::Green),
    ("label-color-teal", TagColor::Teal),
    ("label-color-blue", TagColor::Blue),
    ("label-color-purple", TagColor::Purple),
    ("label-color-pink", TagColor::Pink),
];

/// The palette with each swatch's probe, for a card's left edge.
pub(super) const COVER_SWATCHES: [(&str, TagColor); 8] = [
    ("card-cover-red", TagColor::Red),
    ("card-cover-orange", TagColor::Orange),
    ("card-cover-yellow", TagColor::Yellow),
    ("card-cover-green", TagColor::Green),
    ("card-cover-teal", TagColor::Teal),
    ("card-cover-blue", TagColor::Blue),
    ("card-cover-purple", TagColor::Purple),
    ("card-cover-pink", TagColor::Pink),
];

/// A field the card's panel opens for a moment, with what it listens to.
struct Open<K> {
    of: K,
    field: Entity<TextField>,
    _subs: [Subscription; 3],
}

/// The fields and pickers of the card the panel shows.
pub(super) struct CardDetail {
    pub(super) task: TaskId,
    description: Entity<TextField>,
    /// The description as last saved or loaded, so a save that changes
    /// nothing saves nothing.
    synced: String,
    /// Whether the description field has the keys, for its hint.
    describing: bool,
    /// Adds a step at the end of the checklist.
    step: Entity<TextField>,
    /// The step being reworded, by its place.
    editing_step: Option<Open<usize>>,
    /// Whether the list of the board's labels is open.
    labels_open: bool,
    /// Its button, which the keys come back to as the list closes.
    labels_keys: FocusHandle,
    /// Makes a label and puts it on the card.
    new_label: Entity<TextField>,
    renaming_label: Option<Open<LabelId>>,
    /// The label whose menu is open, and where.
    label_menu: Option<(LabelId, Point<Pixels>)>,
    _subs: [Subscription; 8],
}

impl TasksPage {
    /// Keeps the card panel's fields on the card the panel shows: made when
    /// it opens on a card, dropped when it closes or shows a list task, and
    /// following the library while no one types.
    pub(super) fn sync_card_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let card = self
            .inspector
            .as_ref()
            .map(|i| i.task)
            .and_then(|id| library.task(id))
            .filter(|t| t.is_live() && t.card().is_some())
            .map(|t| (t.id(), t.description().to_owned()));
        let Some((id, description)) = card else {
            self.retire_card_detail(cx);
            return;
        };
        if let Some(detail) = &mut self.board.detail
            && detail.task == id
        {
            let focused = detail.description.focus_handle(cx).is_focused(window);
            detail.describing = focused;
            if !focused && detail.synced != description {
                detail.synced = description.clone();
                let field = detail.description.clone();
                field.update(cx, |f, cx| f.set_text(&description, cx));
            }
            return;
        }
        self.retire_card_detail(cx);
        let field = cx.new(|cx| {
            let mut field = TextField::new(tx("Add a description"), cx)
                .compact()
                .bare()
                .multiline(12);
            field.set_text(&description, cx);
            field
        });
        let saved = cx.subscribe_in(&field, window, |page, _, _: &Submitted, window, cx| {
            page.save_description(cx);
            window.focus(&page.focus, cx);
        });
        let undone = cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            if let Some(detail) = &page.board.detail {
                let (field, synced) = (detail.description.clone(), detail.synced.clone());
                field.update(cx, |f, cx| f.set_text(&synced, cx));
            }
            window.focus(&page.focus, cx);
        });
        let left = cx.on_blur(&field.focus_handle(cx), window, |page, _, cx| {
            page.save_description(cx);
        });
        let step = cx.new(|cx| TextField::new(tx("Add a step"), cx).compact().bare());
        let step_added =
            cx.subscribe_in(&step, window, |page, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                page.add_step(&text, cx);
                field.update(cx, |f, cx| f.set_text("", cx));
                // Enter took the keys away; the field keeps them for the next.
                window.focus(&field.focus_handle(cx), cx);
            });
        let step_closed =
            cx.subscribe_in(&step, window, |page, field, _: &Cancelled, window, cx| {
                field.update(cx, |f, cx| f.set_text("", cx));
                window.focus(&page.focus, cx);
            });
        // A step typed and left is kept, as the board's fields keep theirs.
        let step_left = cx.on_blur(&step.focus_handle(cx), window, |page, _, cx| {
            let Some(field) = page.board.detail.as_ref().map(|d| d.step.clone()) else {
                return;
            };
            let text = field.read(cx).text().to_owned();
            if !text.trim().is_empty() {
                page.add_step(&text, cx);
                field.update(cx, |f, cx| f.set_text("", cx));
            }
        });
        let new_label = cx.new(|cx| TextField::new(tx("New label"), cx).compact().bare());
        let label_added = cx.subscribe_in(
            &new_label,
            window,
            |page, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                page.add_label_to_card(&text, cx);
                field.update(cx, |f, cx| f.set_text("", cx));
                window.focus(&field.focus_handle(cx), cx);
            },
        );
        let label_closed = cx.subscribe_in(
            &new_label,
            window,
            |page, field, _: &Cancelled, window, cx| {
                field.update(cx, |f, cx| f.set_text("", cx));
                if let Some(detail) = &mut page.board.detail {
                    detail.labels_open = false;
                    window.focus(&detail.labels_keys, cx);
                }
            },
        );
        self.board.detail = Some(CardDetail {
            task: id,
            description: field,
            synced: description,
            describing: false,
            step,
            editing_step: None,
            labels_open: false,
            labels_keys: cx.focus_handle().tab_stop(true),
            new_label,
            renaming_label: None,
            label_menu: None,
            _subs: [
                saved,
                undone,
                left,
                step_added,
                step_closed,
                step_left,
                label_added,
                label_closed,
            ],
        });
    }

    /// Lets go of the card panel's fields, keeping what they hold: the
    /// panel can close or show another card before a field hears it lost
    /// the keys.
    fn retire_card_detail(&mut self, cx: &mut Context<Self>) {
        if self.board.detail.is_none() {
            return;
        }
        self.save_description(cx);
        self.end_step_edit(true, cx);
        self.end_label_rename(true, cx);
        let Some(detail) = self.board.detail.take() else {
            return;
        };
        let text = detail.step.read(cx).text().to_owned();
        let id = detail.task;
        if !text.trim().is_empty() {
            self.change(cx, |library, now| {
                library.add_card_step(id, &text, now);
            });
        }
    }

    fn save_description(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.board.detail else {
            return;
        };
        let typed = detail.description.read(cx).text().to_owned();
        let clean = clean_description(&typed);
        if clean == detail.synced {
            return;
        }
        detail.synced = clean;
        let id = detail.task;
        self.change(cx, |library, now| {
            library.set_card_description(id, &typed, now)
        });
    }

    fn add_step(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(id) = self.board.detail.as_ref().map(|d| d.task) else {
            return;
        };
        self.change(cx, |library, now| {
            library.add_card_step(id, text, now);
        });
    }

    fn edit_step(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.end_step_edit(true, cx);
        let Some(detail) = &self.board.detail else {
            return;
        };
        let text = self
            .library
            .read(cx)
            .task(detail.task)
            .and_then(|t| t.steps().get(index))
            .map(|s| s.text().to_owned())
            .unwrap_or_default();
        let field = cx.new(|cx| {
            let mut field = TextField::new(tx("Step"), cx).compact().bare();
            field.set_text(&text, cx);
            field
        });
        let done = cx.subscribe_in(&field, window, |page, _, _: &Submitted, window, cx| {
            page.end_step_edit(true, cx);
            page.focus_new_step(window, cx);
        });
        let gone = cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.end_step_edit(false, cx);
            page.focus_new_step(window, cx);
        });
        let left = cx.on_blur(&field.focus_handle(cx), window, |page, _, cx| {
            page.end_step_edit(true, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        if let Some(detail) = &mut self.board.detail {
            detail.editing_step = Some(Open {
                of: index,
                field,
                _subs: [done, gone, left],
            });
        }
        cx.notify();
    }

    /// Gives the keys to the field below the steps, once what had them left
    /// with its step.
    fn focus_new_step(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.board.detail {
            Some(detail) => window.focus(&detail.step.focus_handle(cx), cx),
            None => window.focus(&self.focus, cx),
        }
    }

    fn end_step_edit(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.board.detail else {
            return;
        };
        let Some(open) = detail.editing_step.take() else {
            return;
        };
        let id = detail.task;
        if keep {
            let text = open.field.read(cx).text().to_owned();
            self.change(cx, |library, now| {
                library.rename_card_step(id, open.of, &text, now);
            });
        }
        cx.notify();
    }

    /// Makes a label from typed text and puts it on the card. A name the
    /// board already has puts that label on instead.
    fn add_label_to_card(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(id) = self.board.detail.as_ref().map(|d| d.task) else {
            return;
        };
        let typed = text.trim().to_lowercase();
        if typed.is_empty() {
            return;
        }
        let existing = self
            .library
            .read(cx)
            .board_labels()
            .iter()
            .find(|l| l.title().to_lowercase() == typed)
            .map(|l| l.id());
        self.change(cx, |library, now| {
            let label = existing.or_else(|| library.add_label(text, None, now));
            if let Some(label) = label
                && !library
                    .task(id)
                    .is_some_and(|t| t.labels().contains(&label))
            {
                library.toggle_card_label(id, label, now);
            }
        });
    }

    fn rename_label(&mut self, label: LabelId, window: &mut Window, cx: &mut Context<Self>) {
        self.end_label_rename(true, cx);
        let text = self
            .library
            .read(cx)
            .label(label)
            .map(|l| l.title().to_owned())
            .unwrap_or_default();
        let field = cx.new(|cx| {
            let mut field = TextField::new(tx("Label name"), cx).compact().bare();
            field.set_text(&text, cx);
            field.select_whole(cx);
            field
        });
        let done = cx.subscribe_in(&field, window, |page, _, _: &Submitted, window, cx| {
            page.end_label_rename(true, cx);
            window.focus(&page.focus, cx);
        });
        let gone = cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.end_label_rename(false, cx);
            window.focus(&page.focus, cx);
        });
        let left = cx.on_blur(&field.focus_handle(cx), window, |page, _, cx| {
            page.end_label_rename(true, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        if let Some(detail) = &mut self.board.detail {
            detail.labels_open = true;
            detail.renaming_label = Some(Open {
                of: label,
                field,
                _subs: [done, gone, left],
            });
        }
        cx.notify();
    }

    fn end_label_rename(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(open) = self
            .board
            .detail
            .as_mut()
            .and_then(|d| d.renaming_label.take())
        else {
            return;
        };
        if keep {
            let text = open.field.read(cx).text().to_owned();
            self.change(cx, |library, now| library.rename_label(open.of, &text, now));
        }
        cx.notify();
    }

    /// The card's parts in the task panel, under its title. `None` for a
    /// list task.
    pub(super) fn card_sections(
        &self,
        task: &Task,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let detail = self.board.detail.as_ref().filter(|d| d.task == task.id())?;
        let id = task.id();
        let library = self.library.read(cx);
        let on: Vec<(LabelId, SharedString, TagColor)> = library
            .card_labels(id)
            .iter()
            .map(|l| (l.id(), l.title().to_owned().into(), l.color()))
            .collect();
        let all: Vec<(LabelId, SharedString, TagColor)> = library
            .board_labels()
            .iter()
            .map(|l| (l.id(), l.title().to_owned().into(), l.color()))
            .collect();
        let hover = theme.hover;

        // Labels: those on the card, and the board's list to pick from.
        let pills = on
            .iter()
            .map(|(_, name, color)| label_pill(name.clone(), *color, theme));
        let pick = keys::tab_stop(
            div()
                .id("card-labels-pick")
                .track_focus(&detail.labels_keys),
            Role::Button,
            tr("Choose labels"),
            theme,
        )
        .aria_expanded(detail.labels_open)
        .relative()
        .flex()
        .items_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(9.))
        .rounded(px(ui::R3))
        .border_1()
        .border_color(if detail.labels_open {
            theme.accent
        } else {
            theme.line_2
        })
        .text_size(px(ui::TEXT_SM))
        .text_color(theme.ink_3)
        .hover(move |s| s.bg(hover))
        .child(probe("card-labels-pick", 0))
        .child(ui::glyph(icons::menu::PLUS, 12.))
        .child(if on.is_empty() {
            tr("Add label")
        } else {
            tr("Labels")
        })
        .cursor_pointer()
        .on_click(cx.listener(|page, _, window, cx| {
            cx.stop_propagation();
            let Some(detail) = &mut page.board.detail else {
                return;
            };
            detail.labels_open = !detail.labels_open;
            detail.label_menu = None;
            if detail.labels_open {
                let handle = detail.new_label.focus_handle(cx);
                window.focus(&handle, cx);
            }
            cx.notify();
        }));
        let picker = detail.labels_open.then(|| {
            let rows = all.iter().enumerate().map(|(k, (label, name, color))| {
                let label = *label;
                let checked = on.iter().any(|(l, _, _)| *l == label);
                let renaming = detail
                    .renaming_label
                    .as_ref()
                    .filter(|r| r.of == label)
                    .map(|r| r.field.clone());
                let name_part: AnyElement = match renaming {
                    Some(field) => div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .px(px(6.))
                        .rounded(px(ui::R1))
                        .bg(theme.raised)
                        .child(field)
                        .child(probe("card-label-rename", 0))
                        .into_any_element(),
                    None => div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .child(label_pill(name.clone(), *color, theme))
                        .into_any_element(),
                };
                div()
                    .id(SharedString::from(format!("card-label-row-{label}")))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(30.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .hover(move |s| s.bg(hover))
                    .child(probe("card-label", k))
                    .child(
                        check_box(
                            format!("card-label-check-{label}"),
                            name.clone(),
                            checked,
                            theme,
                        )
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.change(cx, |library, now| {
                                library.toggle_card_label(id, label, now);
                            });
                        })),
                    )
                    .child(name_part)
                    .child(
                        ui::icon_button(
                            SharedString::from(format!("card-label-more-{label}")),
                            icons::menu::MORE,
                            tr("Label actions"),
                            ui::H_SM,
                            ui::Lit::Off,
                            theme,
                        )
                        .size(px(22.))
                        .child(probe("card-label-more", k))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |page, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(detail) = &mut page.board.detail {
                                    detail.label_menu = match detail.label_menu {
                                        Some((open, _)) if open == label => None,
                                        _ => Some((label, event.position)),
                                    };
                                }
                                cx.notify();
                            }),
                        )
                        .cursor_pointer()
                        .on_click(|_, _, cx| cx.stop_propagation()),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.change(cx, |library, now| {
                            library.toggle_card_label(id, label, now);
                        });
                    }))
            });
            div()
                .id("card-label-picker")
                .flex()
                .flex_col()
                .gap(px(2.))
                .mt(px(2.))
                .p(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.line_2)
                .bg(theme.sheet)
                .cursor_pointer()
                .on_click(|_, _, cx| cx.stop_propagation())
                .children(rows)
                .child(
                    div()
                        .relative()
                        .mt(px(2.))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.line_2)
                        .bg(theme.raised)
                        .child(detail.new_label.clone())
                        .child(probe("card-label-new", 0)),
                )
                .child(hint(
                    if all.is_empty() {
                        tr("Type a name and press Enter to make the board\u{2019}s first label.")
                    } else {
                        tr("Enter makes a label and puts it on this card.")
                    },
                    theme,
                ))
        });
        let label_menu = detail
            .label_menu
            .filter(|(label, _)| all.iter().any(|(l, _, _)| l == label))
            .map(|(label, at)| self.label_menu(label, at, theme, cx));
        let labels = inline_section(
            tr("Labels"),
            icons::menu::TAG,
            theme,
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(10.))
                        .gap_y(px(4.))
                        .children(pills)
                        .child(pick),
                )
                .children(picker),
        )
        .children(label_menu);

        // Colour: the strip down the card's left edge.
        let now_cover = task.cover();
        let dot = |key: String, name: &'static str, color: Option<TagColor>, k: usize| {
            let on = now_cover == color;
            let fill = color.map(|c| theme.tag_dot(c));
            keys::tab_stop(
                div().id(SharedString::from(key)),
                Role::RadioButton,
                name,
                theme,
            )
            // A radio button's state is what it is toggled to.
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .p(px(2.))
            .rounded_full()
            .border_1()
            .border_color(if on {
                theme.ink
            } else {
                gpui::transparent_black()
            })
            .child(probe("card-cover", k))
            .child(
                div()
                    .size(px(14.))
                    .rounded_full()
                    .border_1()
                    .border_color(fill.unwrap_or(theme.ink_3))
                    .when_some(fill, |d, fill| d.bg(fill)),
            )
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| {
                cx.stop_propagation();
                page.change(cx, |library, now| library.set_card_cover(id, color, now));
            }))
        };
        let mut dots =
            vec![dot("card-cover-none".into(), tr("No colour"), None, 0).into_any_element()];
        dots.extend(COVER_SWATCHES.iter().enumerate().map(|(k, (key, color))| {
            dot((*key).to_owned(), tr(color.label()), Some(*color), k + 1).into_any_element()
        }));
        let colour = inline_section(
            tr("Colour"),
            icons::menu::IMAGE,
            theme,
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(2.))
                .children(dots),
        );

        // Description: plain text, saved on Enter or when the field lets go.
        let description = section(tr("Description"), icons::menu::PILCROW, theme)
            .child(
                div()
                    .id("card-description")
                    .relative()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(ui::R3))
                    .border_1()
                    .border_color(if detail.describing {
                        theme.accent
                    } else {
                        theme.line_2
                    })
                    .bg(theme.sheet)
                    .text_size(px(ui::TEXT))
                    .cursor_pointer()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(detail.description.clone())
                    .child(probe("card-description", 0)),
            )
            .when(detail.describing, |s| {
                s.child(hint(
                    tr("Enter saves \u{b7} Shift+Enter starts a new line"),
                    theme,
                ))
            });

        // Checklist: its steps, a bar for how far along, and a field for
        // the next.
        let (checked, steps_count) = task.steps_done();
        let editing = detail
            .editing_step
            .as_ref()
            .map(|e| (e.of, e.field.clone()));
        let rows = task.steps().iter().enumerate().map(|(k, step)| {
            let text: SharedString = step.text().to_owned().into();
            let done = step.is_done();
            let body: AnyElement = match &editing {
                Some((at, field)) if *at == k => div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .px(px(6.))
                    .rounded(px(ui::R1))
                    .bg(theme.raised)
                    .child(field.clone())
                    .child(probe("card-step-field", 0))
                    .into_any_element(),
                _ => keys::tab_stop(
                    div().id(SharedString::from(format!("card-step-text-{k}"))),
                    Role::Button,
                    text.clone(),
                    theme,
                )
                .rounded(px(ui::R1))
                .flex_1()
                .min_w_0()
                .text_size(px(ui::TEXT))
                .when(done, |t| t.line_through().text_color(theme.ink_3))
                .child(text.clone())
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    cx.stop_propagation();
                    page.edit_step(k, window, cx);
                }))
                .into_any_element(),
            };
            let group: SharedString = format!("card-step-{k}").into();
            div()
                .id(SharedString::from(format!("card-step-{k}")))
                .group(group.clone())
                .relative()
                .flex()
                .items_start()
                .gap(px(8.))
                .py(px(4.))
                .px(px(4.))
                .rounded(px(6.))
                .hover(move |s| s.bg(hover))
                .child(probe("card-step", k))
                .child(
                    check_box(format!("card-step-check-{k}"), text, done, theme)
                        .mt(px(1.))
                        .child(probe("card-step-check", k))
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.change(cx, |library, now| {
                                library.set_card_step_done(id, k, !done, now);
                            });
                        })),
                )
                .child(body)
                .child(
                    ui::on_hover(
                        ui::icon_button(
                            SharedString::from(format!("card-step-remove-{k}")),
                            icons::menu::CLOSE,
                            tr("Remove step"),
                            ui::H_SM,
                            ui::Lit::Off,
                            theme,
                        ),
                        group,
                        theme,
                    )
                    .size(px(20.))
                    .child(probe("card-step-remove", k))
                    .cursor_pointer()
                    .on_click(cx.listener(
                        move |page, event: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            page.change(cx, |library, now| library.remove_card_step(id, k, now));
                            // The step takes its x with it.
                            if let ClickEvent::Keyboard(_) = event {
                                page.focus_new_step(window, cx);
                            }
                        },
                    )),
                )
        });
        let progress = (steps_count > 0).then(|| {
            let share = checked as f32 / steps_count as f32;
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .w(px(34.))
                        .text_size(px(ui::TEXT_SM))
                        .text_color(theme.ink_3)
                        .child(format!("{}%", (share * 100.).round() as u32)),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .h(px(6.))
                        .rounded(px(3.))
                        .bg(theme.hover)
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .h_full()
                                .w(gpui::relative(share))
                                .rounded(px(3.))
                                .bg(theme.accent),
                        ),
                )
        });
        let checklist = section(tr("Checklist"), icons::menu::CHECKLIST, theme)
            .children(progress)
            .child(div().flex().flex_col().children(rows))
            .child(
                div()
                    .id("card-step-add")
                    .relative()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(ui::R3))
                    .border_1()
                    .border_color(theme.line_2)
                    .bg(theme.sheet)
                    .text_size(px(ui::TEXT))
                    .cursor_pointer()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(detail.step.clone())
                    .child(probe("card-step-add", 0)),
            );

        Some(
            div()
                .flex()
                .flex_col()
                .child(labels)
                .child(colour)
                .child(description)
                .child(checklist)
                .into_any_element(),
        )
    }

    /// A label's menu: its colour, a new name, or deleting it.
    fn label_menu(
        &self,
        label: LabelId,
        at: Point<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = self.library.read(cx).label(label).map(|l| l.color());
        let swatches = LABEL_SWATCHES
            .into_iter()
            .map(|(key, color)| {
                Swatch::new(
                    key,
                    color.label(),
                    Some(theme.tag_dot(color)),
                    now == Some(color),
                    move |page: &mut Self, _, cx| {
                        page.change(cx, |library, now| {
                            library.set_label_color(label, color, now)
                        });
                    },
                )
            })
            .collect();
        let rows = vec![
            MenuRow::swatches("label-menu-color", tr("Colour"), swatches),
            MenuRow::new(
                "label-menu-rename",
                tr("Rename"),
                move |page: &mut Self, window, cx| {
                    page.rename_label(label, window, cx);
                },
            )
            .icon(crate::editor::icons::menu::PEN)
            .rule(),
            MenuRow::new(
                "label-menu-delete",
                tr("Delete label"),
                move |page: &mut Self, _, cx| {
                    page.change(cx, |library, now| library.delete_label(label, now));
                },
            )
            .icon(crate::editor::icons::menu::TRASH),
        ];
        menu(
            "label-menu",
            tr("Label actions"),
            at,
            rows,
            theme,
            |page: &mut Self, cx| {
                if let Some(detail) = &mut page.board.detail {
                    detail.label_menu = None;
                }
                cx.notify();
            },
            cx,
        )
    }

    /// Closes the card panel's open label list or menu. False when none was
    /// open.
    pub(super) fn card_detail_dismiss(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(detail) = &mut self.board.detail else {
            return false;
        };
        if detail.label_menu.take().is_some() {
            cx.notify();
            return true;
        }
        if std::mem::take(&mut detail.labels_open) {
            window.focus(&detail.labels_keys, cx);
            cx.notify();
            return true;
        }
        false
    }
}

/// A card's label as its face and the panel show it: a dot of its colour
/// and its name in quiet type.
pub(super) fn label_pill(name: SharedString, color: TagColor, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .max_w(px(180.))
        .h(px(18.))
        .text_color(theme.ink_3)
        .text_size(px(ui::TEXT_SM))
        .child(
            div()
                .flex_none()
                .size(px(6.))
                .rounded_full()
                .bg(theme.tag_dot(color)),
        )
        .child(div().truncate().child(name))
}

/// A part of the card's panel: its name with a glyph, then what it holds
/// under it.
fn section(name: &'static str, glyph: icons::Glyph, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(4.))
        .pt(px(12.))
        .pb(px(12.))
        .border_b_1()
        .border_color(theme.line)
        .child(super::plan::prop_key(glyph, name, theme))
}

/// A short part of the card's panel: its name in the panel's column of
/// names and what it holds beside it, as the other properties show.
fn inline_section(name: &'static str, glyph: icons::Glyph, theme: &Theme, value: Div) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .px(px(4.))
        .py(px(8.))
        .min_h(px(40.))
        .border_b_1()
        .border_color(theme.line)
        .child(super::plan::prop_key(glyph, name, theme).h(px(24.)))
        .child(div().flex_1().min_w_0().pt(px(2.)).child(value))
}

/// A quiet line that says what a field's keys do.
fn hint(text: &'static str, theme: &Theme) -> Div {
    div()
        .px(px(2.))
        .text_size(px(ui::TEXT_SM))
        .text_color(theme.ink_3)
        .child(text)
}
