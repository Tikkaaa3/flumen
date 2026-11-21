//! A task's row menu, and the estimate and repeat popovers it opens.

use focus_model::{
    Estimate, MOST_EVERY, MonthDay, NoRepeat, Repeat, RepeatFrom, Rule, Unit, Weekday, Weekdays,
};
use gpui::{Div, Toggled};

use super::*;

/// The largest day a monthly repeat can pick.
const LAST_DATE: u8 = 31;

/// The unit the repeat popover's custom part counts in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DraftUnit {
    Days,
    Weeks,
    Months,
    Years,
}

impl DraftUnit {
    const ALL: [DraftUnit; 4] = [
        DraftUnit::Days,
        DraftUnit::Weeks,
        DraftUnit::Months,
        DraftUnit::Years,
    ];

    fn label(self) -> &'static str {
        match self {
            DraftUnit::Days => "Days",
            DraftUnit::Weeks => "Weeks",
            DraftUnit::Months => "Months",
            DraftUnit::Years => "Years",
        }
    }
}

/// What the repeat popover's custom part holds until it is saved.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Draft {
    every: u16,
    unit: DraftUnit,
    weekdays: Weekdays,
    month_day: MonthDay,
    /// A yearly repeat on Feb 29, shown while its due date stands in on
    /// Feb 28 of a year without one.
    leap_day: bool,
    from: RepeatFrom,
}

impl Draft {
    /// The task's repeat, or a weekly one on the due date's own day.
    fn of(repeat: Option<Repeat>, due: Day) -> Draft {
        let mut draft = Draft {
            every: 1,
            unit: DraftUnit::Weeks,
            weekdays: Weekdays::of(due.weekday()),
            month_day: MonthDay::On(due.civil().2 as u8),
            leap_day: false,
            from: RepeatFrom::Due,
        };
        let Some(repeat) = repeat else {
            return draft;
        };
        draft.every = repeat.rule().every();
        draft.from = repeat.from();
        match repeat.rule().unit() {
            Unit::Days => draft.unit = DraftUnit::Days,
            Unit::Weeks(days) => {
                draft.unit = DraftUnit::Weeks;
                draft.weekdays = days;
            }
            Unit::Months(on) => {
                draft.unit = DraftUnit::Months;
                draft.month_day = on;
            }
            Unit::Years { month, day } => {
                draft.unit = DraftUnit::Years;
                draft.leap_day = (month, day) == (2, 29) && stands_in_for_leap_day(due);
            }
        }
        draft
    }

    /// The rule the draft says. A yearly one falls on the due date, or
    /// stays on the Feb 29 that date stands in for.
    fn rule(self, due: Day) -> Option<Rule> {
        let unit = match self.unit {
            DraftUnit::Days => Unit::Days,
            DraftUnit::Weeks => Unit::Weeks(self.weekdays),
            DraftUnit::Months => Unit::Months(self.month_day),
            DraftUnit::Years if self.leap_day => Unit::Years { month: 2, day: 29 },
            DraftUnit::Years => yearly_on(due),
        };
        Rule::new(self.every, unit)
    }
}

/// Whether `due` is the Feb 28 of a year that has no Feb 29.
fn stands_in_for_leap_day(due: Day) -> bool {
    let (year, month, day) = due.civil();
    (month, day) == (2, 28) && Day::from_civil(year, 2, 29).is_none()
}

fn yearly_on(due: Day) -> Unit {
    let (_, month, day) = due.civil();
    Unit::Years {
        month: month as u8,
        day: day as u8,
    }
}

/// The ready-made repeats for a task due on `due`.
fn presets(due: Day) -> [(String, Option<Rule>); 5] {
    let (_, month, date) = due.civil();
    [
        ("Every day".into(), Rule::new(1, Unit::Days)),
        (
            "Every weekday".into(),
            Rule::new(1, Unit::Weeks(Weekdays::WORK)),
        ),
        (
            format!("Every week on {}", dates::weekday_label(due.weekday())),
            Rule::new(1, Unit::Weeks(Weekdays::of(due.weekday()))),
        ),
        (
            format!("Every month on the {}", dates::ordinal(date)),
            Rule::new(1, Unit::Months(MonthDay::On(date as u8))),
        ),
        (
            format!("Every year on {date} {}", dates::month_name(month)),
            Rule::new(1, yearly_on(due)),
        ),
    ]
}

/// Why the row menu can't offer a repeat, in the menu's words.
pub(super) fn refusal_text(refused: NoRepeat) -> &'static str {
    match refused {
        NoRepeat::NoDate => "Set a due date first.",
        NoRepeat::OnLine => "Its checklist line would uncheck itself every time.",
        NoRepeat::Done => "Reopen the task first.",
    }
}

/// A picked or unpicked choice among a few, such as the unit of a repeat.
fn choice(id: SharedString, label: &'static str, on: bool, theme: &Theme) -> Stateful<Div> {
    keys::tab_stop(div().id(id), Role::RadioButton, label, theme)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .text_size(px(12.))
        .border_1()
        .border_color(if on { theme.accent } else { theme.border })
        .when(on, |choice| {
            choice.bg(theme.accent).text_color(theme.on_accent)
        })
        .when(!on, |choice| choice.hover(|s| s.bg(theme.hover)))
        .child(label)
}

/// A small square button of a number's stepper.
fn step_button(
    name: &'static str,
    glyph: &'static str,
    label: &str,
    theme: &Theme,
) -> Stateful<Div> {
    keys::tab_stop(div().id(name), Role::Button, label.to_owned(), theme)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .hover(|s| s.bg(theme.hover))
        .child(probe(name, 0))
        .child(glyph)
}

fn caption(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(text.into())
}

impl TasksPage {
    pub(super) fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn open_menu(&mut self, id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = Some(Popup::Menu { task: id });
        window.focus(&self.popup_keys, cx);
        cx.notify();
    }

    pub(super) fn open_estimate(
        &mut self,
        id: TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = self
            .library
            .read(cx)
            .task(id)
            .and_then(Task::estimate)
            .map(Estimate::typed)
            .unwrap_or_default();
        let field = cx.new(|cx| {
            let mut field = TextField::new("30m, 1h 15m, or 2h", cx).compact();
            field.set_text(&typed, cx);
            field
        });
        let submitted =
            cx.subscribe_in(&field, window, move |page, _, _: &Submitted, window, cx| {
                page.save_estimate(window, cx);
            });
        let cancelled = cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.close_popup(window, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        self.popup = Some(Popup::Estimate {
            task: id,
            field,
            refused: false,
            _events: [submitted, cancelled],
        });
        cx.notify();
    }

    /// Saves what the estimate field holds. Empty text clears the estimate,
    /// and text that isn't a time keeps the popover open and says so.
    fn save_estimate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Popup::Estimate { task, field, .. }) = &self.popup else {
            return;
        };
        let task = *task;
        let text = field.read(cx).text().trim().to_owned();
        let estimate = Estimate::parse(&text);
        if estimate.is_none() && !text.is_empty() {
            // Submitting took the keys from the field, and the text needs fixing.
            window.focus(&field.focus_handle(cx), cx);
            if let Some(Popup::Estimate { refused, .. }) = &mut self.popup {
                *refused = true;
            }
            cx.notify();
            return;
        }
        self.change(cx, |library, now| library.set_estimate(task, estimate, now));
        self.close_popup(window, cx);
    }

    fn open_repeat(&mut self, id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.library.read(cx).task(id) else {
            return;
        };
        let Some(due) = task.due() else {
            return;
        };
        let repeat = task.repeat();
        // A repeat no preset says opens on the custom part that does.
        let custom = repeat.is_some_and(|repeat| {
            !presets(due)
                .iter()
                .any(|(_, rule)| *rule == Some(repeat.rule()))
        });
        self.popup = Some(Popup::Repeat {
            task: id,
            draft: Draft::of(repeat, due),
            custom,
        });
        window.focus(&self.popup_keys, cx);
        cx.notify();
    }

    fn edit_draft(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Draft)) {
        if let Some(Popup::Repeat { draft, .. }) = &mut self.popup {
            edit(draft);
        }
        cx.notify();
    }

    fn save_repeat(
        &mut self,
        task: TaskId,
        repeat: Repeat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change(cx, |library, now| library.set_repeat(task, repeat, now));
        self.close_popup(window, cx);
    }

    /// The row menu: the estimate, the repeat or why there can't be one, and
    /// the two verbs of a repeating task.
    pub(super) fn row_menu(
        &self,
        task: TaskId,
        today: Day,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let library = self.library.read(cx);
        let Some(record) = library.task(task) else {
            return div().into_any_element();
        };
        let repeating = record.repeat().is_some();
        let refused = record.repeat_refused().map(refusal_text);
        // The row shows only Focus on this task and this menu, so the menu
        // holds what the row's other buttons did.
        let due = menu_item("task-menu-due", "Due date", theme)
            .child(probe("task-menu-due", 0))
            .child("Due date\u{2026}")
            .on_click(cx.listener(move |page, _, window, cx| {
                page.open_date_menu(task, window, cx);
            }));
        let link = menu_item("task-menu-link", "Link a note", theme)
            .child(probe("task-menu-link", 0))
            .child("Link a note\u{2026}")
            .on_click(cx.listener(move |page, _, window, cx| {
                page.open_picker(task, window, cx);
            }));
        let delete = menu_item("task-menu-delete", "Delete the task", theme)
            .child(probe("task-menu-delete", 0))
            .child("Delete")
            .on_click(cx.listener(move |page, _, window, cx| {
                page.delete(task, cx);
                window.focus(&page.focus, cx);
            }));
        let estimate = menu_item("task-menu-estimate", "Estimate", theme)
            .child(probe("task-menu-estimate", 0))
            .child("Estimate\u{2026}")
            .on_click(cx.listener(move |page, _, window, cx| {
                page.open_estimate(task, window, cx);
            }));
        let repeat: AnyElement = match refused {
            Some(reason) => keys::disabled(
                keys::tab_stop(
                    div().id("task-menu-repeat-off"),
                    Role::MenuItem,
                    format!("Repeat. {reason}"),
                    theme,
                ),
                true,
            )
            .relative()
            .flex()
            .flex_col()
            .max_w(px(240.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .text_color(theme.muted)
            .child(probe("task-menu-repeat-off", 0))
            .child("Repeat")
            .child(div().text_size(px(12.)).child(reason))
            .into_any_element(),
            None => menu_item("task-menu-repeat", "Repeat", theme)
                .child(probe("task-menu-repeat", 0))
                .child("Repeat\u{2026}")
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.open_repeat(task, window, cx);
                }))
                .into_any_element(),
        };
        let verbs = repeating.then(|| {
            [
                menu_item("task-menu-skip", "Skip next time", theme)
                    .child(probe("task-menu-skip", 0))
                    .child("Skip next time")
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.change(cx, |library, now| library.skip_repeat(task, today, now));
                        page.close_popup(window, cx);
                    })),
                menu_item("task-menu-end", "End repeat", theme)
                    .child(probe("task-menu-end", 0))
                    .child("End repeat")
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.change(cx, |library, now| library.end_repeat(task, now));
                        page.close_popup(window, cx);
                    })),
            ]
        });
        div()
            .id("task-menu")
            .role(Role::Menu)
            .aria_label("Task actions")
            .track_focus(&self.popup_keys)
            .min_w(px(180.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(due)
            .child(link)
            .child(estimate)
            .child(repeat)
            .children(verbs.into_iter().flatten())
            .child(super::separator(theme))
            .child(delete)
            .into_any_element()
    }

    pub(super) fn estimate_menu(
        &self,
        field: &Entity<TextField>,
        refused: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = if refused {
            "Type a time such as 30m, 1h 15m, or 2h."
        } else {
            "Leave it empty to clear the estimate."
        };
        div()
            .id("estimate-menu")
            .role(Role::Dialog)
            .aria_label("Estimate")
            .w(px(240.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(4.))
            .child(caption("How long will it take?", theme))
            .child(
                div()
                    .relative()
                    .child(field.clone())
                    .child(probe("estimate-field", 0)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if refused { theme.text } else { theme.muted })
                    .child(probe("estimate-note", usize::from(refused)))
                    .child(note),
            )
            .child(
                div().flex().justify_end().child(
                    text_button("estimate-save".to_owned(), "Save", theme)
                        .child(probe("estimate-save", 0))
                        .on_click(
                            cx.listener(|page, _, window, cx| page.save_estimate(window, cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    /// The repeat popover: the presets, and Custom for everything else.
    pub(super) fn repeat_menu(
        &self,
        task: TaskId,
        draft: Draft,
        custom: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let record = self.library.read(cx).task(task);
        let (Some(due), repeat) = (record.and_then(Task::due), record.and_then(Task::repeat))
        else {
            return div().into_any_element();
        };
        let from = repeat.map_or(RepeatFrom::Due, Repeat::from);
        let items = presets(due)
            .into_iter()
            .enumerate()
            .filter_map(|(k, preset)| {
                let (label, rule) = preset;
                let rule = rule?;
                let picked = repeat.is_some_and(|repeat| repeat.rule() == rule);
                let name = SharedString::from(format!("repeat-preset-{k}"));
                Some(
                    menu_item_id(name, label.clone(), theme)
                        .aria_selected(picked)
                        .justify_between()
                        .child(probe("repeat-preset", k))
                        .child(label)
                        .when(picked, |item| {
                            item.child(
                                div()
                                    .font_family(CAPTION_FONT)
                                    .text_size(px(11.))
                                    .text_color(theme.accent)
                                    .child(GLYPH_CHECK),
                            )
                        })
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.save_repeat(task, Repeat::new(rule, from), window, cx);
                        })),
                )
            });
        let more = menu_item("repeat-custom", "Custom", theme)
            .aria_expanded(custom)
            .child(probe("repeat-custom", 0))
            .child("Custom\u{2026}")
            .on_click(cx.listener(move |page, _, _, cx| {
                if let Some(Popup::Repeat { custom, .. }) = &mut page.popup {
                    *custom = !*custom;
                }
                cx.notify();
            }));
        div()
            .id("repeat-menu")
            .role(Role::Menu)
            .aria_label("Repeat")
            .track_focus(&self.popup_keys)
            .w(px(268.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(items)
            .child(separator(theme))
            .child(more)
            .when(custom, |menu| {
                menu.child(self.custom_repeat(task, draft, due, theme, cx))
            })
            .into_any_element()
    }

    fn custom_repeat(
        &self,
        task: TaskId,
        draft: Draft,
        due: Day,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let every = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(caption("Every", theme))
            .child(
                step_button("repeat-every-less", "\u{2212}", "Fewer", theme).on_click(cx.listener(
                    |page, _, _, cx| {
                        page.edit_draft(cx, |d| d.every = d.every.saturating_sub(1).max(1));
                    },
                )),
            )
            .child(
                div()
                    .min_w(px(28.))
                    .text_center()
                    .child(draft.every.to_string()),
            )
            .child(
                step_button("repeat-every-more", "+", "More", theme).on_click(cx.listener(
                    |page, _, _, cx| {
                        page.edit_draft(cx, |d| d.every = (d.every + 1).min(MOST_EVERY));
                    },
                )),
            );
        let units = div()
            .flex()
            .gap(px(4.))
            .children(DraftUnit::ALL.into_iter().enumerate().map(|(k, unit)| {
                let name = SharedString::from(format!("repeat-unit-{k}"));
                choice(name, unit.label(), draft.unit == unit, theme)
                    .flex_1()
                    .child(probe("repeat-unit", k))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_draft(cx, |d| d.unit = unit);
                    }))
            }));
        let on: Option<AnyElement> = match draft.unit {
            DraftUnit::Days => None,
            DraftUnit::Weeks => Some(self.weekday_choices(draft, theme, cx)),
            DraftUnit::Months => Some(self.month_day_choices(draft, theme, cx)),
            DraftUnit::Years => {
                let (_, month, date) = due.civil();
                let date = if draft.leap_day { 29 } else { date };
                Some(
                    caption(format!("On {date} {}", dates::month_name(month)), theme)
                        .into_any_element(),
                )
            }
        };
        let from = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(caption("Count from", theme))
            .child(
                div().flex().gap(px(4.)).children(
                    [
                        (RepeatFrom::Due, "The due date"),
                        (RepeatFrom::Finish, "When I finish"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(k, (from, label))| {
                        let name = SharedString::from(format!("repeat-from-{k}"));
                        choice(name, label, draft.from == from, theme)
                            .flex_1()
                            .child(probe("repeat-from", k))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.edit_draft(cx, |d| d.from = from);
                            }))
                    }),
                ),
            );
        let save = text_button("repeat-save".to_owned(), "Save", theme)
            .child(probe("repeat-save", 0))
            .on_click(cx.listener(move |page, _, window, cx| {
                if let Some(rule) = draft.rule(due) {
                    page.save_repeat(task, Repeat::new(rule, draft.from), window, cx);
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(6.))
            .child(every)
            .child(units)
            .children(on)
            .child(from)
            .child(div().flex().justify_end().child(save))
            .into_any_element()
    }

    /// The chosen days of the week. The last one left can't be turned off,
    /// since a weekly repeat needs a day.
    fn weekday_choices(&self, draft: Draft, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        const NAMES: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
        div()
            .flex()
            .gap(px(2.))
            .children(Weekday::ALL.into_iter().map(|day| {
                let k = day.index();
                let name = SharedString::from(format!("repeat-weekday-{k}"));
                choice(name, NAMES[k], draft.weekdays.has(day), theme)
                    .flex_1()
                    .px(px(0.))
                    .child(probe("repeat-weekday", k))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_draft(cx, |d| {
                            d.weekdays = match d.weekdays.has(day) {
                                true if d.weekdays.without(day).is_empty() => d.weekdays,
                                true => d.weekdays.without(day),
                                false => d.weekdays.with(day),
                            };
                        });
                    }))
            }))
            .into_any_element()
    }

    /// A day of the month, or the month's last day.
    fn month_day_choices(&self, draft: Draft, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let date = match draft.month_day {
            MonthDay::On(date) => date,
            MonthDay::Last => LAST_DATE,
        };
        let last = draft.month_day == MonthDay::Last;
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(caption("On day", theme))
            .child(
                step_button("repeat-day-less", "\u{2212}", "An earlier day", theme).on_click(
                    cx.listener(move |page, _, _, cx| {
                        page.edit_draft(cx, |d| {
                            d.month_day = MonthDay::On(date.saturating_sub(1).max(1));
                        });
                    }),
                ),
            )
            .child(
                div()
                    .min_w(px(28.))
                    .text_center()
                    .when(last, |text| text.text_color(theme.muted))
                    .child(date.to_string()),
            )
            .child(
                step_button("repeat-day-more", "+", "A later day", theme).on_click(cx.listener(
                    move |page, _, _, cx| {
                        page.edit_draft(cx, |d| {
                            d.month_day = MonthDay::On((date + 1).min(LAST_DATE));
                        });
                    },
                )),
            )
            .child(
                choice("repeat-last-day".into(), "Last day", last, theme)
                    .child(probe("repeat-last-day", 0))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_draft(cx, |d| {
                            d.month_day = match last {
                                true => MonthDay::On(date),
                                false => MonthDay::Last,
                            };
                        });
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Day {
        Day::from_civil(y, m, day).unwrap()
    }

    #[test]
    fn the_presets_read_from_the_due_date() {
        let labels: Vec<String> = presets(d(2026, 11, 9))
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(
            labels,
            [
                "Every day",
                "Every weekday",
                "Every week on Monday",
                "Every month on the 9th",
                "Every year on 9 November",
            ]
        );
    }

    #[test]
    fn a_draft_says_the_repeat_it_was_made_from() {
        let due = d(2026, 1, 31);
        for rule in [
            Rule::new(3, Unit::Days),
            Rule::new(2, Unit::Weeks(Weekdays::WORK)),
            Rule::new(1, Unit::Months(MonthDay::On(31))),
            Rule::new(4, Unit::Months(MonthDay::Last)),
            Rule::new(1, yearly_on(due)),
        ] {
            let rule = rule.unwrap();
            let repeat = Repeat::new(rule, RepeatFrom::Finish);
            let draft = Draft::of(Some(repeat), due);
            assert_eq!(draft.rule(due), Some(rule));
            assert_eq!(draft.from, RepeatFrom::Finish);
        }
    }

    #[test]
    fn a_leap_day_repeat_stays_on_the_29th_when_edited_in_a_year_without_one() {
        let due = d(2029, 2, 28);
        let leap = Rule::new(1, Unit::Years { month: 2, day: 29 }).unwrap();
        let draft = Draft::of(Some(Repeat::new(leap, RepeatFrom::Due)), due);
        assert_eq!(draft.rule(due), Some(leap));

        let plain = Rule::new(1, yearly_on(due)).unwrap();
        let draft = Draft::of(Some(Repeat::new(plain, RepeatFrom::Due)), due);
        assert_eq!(draft.rule(due), Some(plain));

        let leap_year = d(2028, 2, 28);
        let draft = Draft::of(Some(Repeat::new(leap, RepeatFrom::Due)), leap_year);
        assert_eq!(draft.rule(leap_year), Rule::new(1, yearly_on(leap_year)));
    }

    #[test]
    fn a_new_draft_repeats_weekly_on_the_due_dates_day() {
        let draft = Draft::of(None, d(2026, 11, 11));
        assert_eq!(
            draft.rule(d(2026, 11, 11)),
            Rule::new(1, Unit::Weeks(Weekdays::of(Weekday::Wednesday)))
        );
        assert_eq!(draft.from, RepeatFrom::Due);
    }
}
