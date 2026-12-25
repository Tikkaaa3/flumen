//! The right-hand Task Inspector: direct title editing, spacious accordion
//! sections for Due date (full calendar), Reminder (due-anchored & custom),
//! Repeat (presets & full custom rule), Estimate (presets & freeform), and
//! Linked notes (inline picker & one-click unlink).

use crate::i18n::{tr, trc, tx};
use flumen_model::{
    Estimate, MOST_EVERY, MonthDay, NoRepeat, Reminder, Repeat, RepeatFrom, Rule, Space, Task,
    Unit, Weekday, Weekdays,
};
use gpui::{Div, Toggled};

use super::*;
use crate::focus_page::minutes;

/// The largest day a monthly repeat can pick.
const LAST_DATE: u8 = 31;
/// The most rows the task panel's Title field grows to before it scrolls.
const TITLE_ROWS: usize = 8;

/// Which property section is currently expanded inside the inspector.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum InspectorProp {
    Due,
    Reminder,
    Repeat,
    Estimate,
    Notes,
}

/// Live UI state for the currently inspected task in the right-hand panel.
pub(super) struct InspectorState {
    pub task: TaskId,
    pub open: Option<InspectorProp>,
    /// The control of each fact, in InspectorProp's order, which the keys
    /// come back to as its editor closes.
    prop_keys: [FocusHandle; 5],
    /// What had the keys as the sheet opened, such as the row's Plan or a
    /// card, which has them again once Escape or Save closes it.
    opener: Option<FocusHandle>,
    pub title: Entity<TextField>,
    pub title_synced: String,
    pub _title_subs: [Subscription; 3],
    /// Calendar month shown inside the Due date editor.
    pub month: (i32, u32),
    /// Draft state for the Reminder editor.
    pub rem_day: Day,
    pub rem_offset: i16,
    pub rem_time: Entity<TextField>,
    pub rem_refused: bool,
    pub _rem_subs: [Subscription; 2],
    /// Draft state for the Repeat editor.
    pub repeat_draft: Draft,
    pub repeat_custom: bool,
    /// Draft state for the Estimate editor.
    pub estimate_field: Entity<TextField>,
    pub estimate_refused: bool,
    pub _estimate_subs: [Subscription; 2],
    /// Inline searchable note picker while linking notes.
    pub note_picker: Option<Entity<Picker>>,
    /// Opened by a row menu's **Link a note...**: closing the picker
    /// closes the whole panel too.
    pub from_menu: bool,
    /// The task as the sheet found it, which × and Escape put back. A sheet
    /// opened on one fact, from a chip or a row menu, keeps its edits.
    pub snapshot: Option<Snapshot>,
}

/// What the task details sheet can change, as it was when the sheet opened.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Snapshot {
    due: Option<Day>,
    reminder: Option<Reminder>,
    repeat: Option<Repeat>,
    estimate: Option<Estimate>,
    links: Vec<SpaceId>,
}

impl Snapshot {
    fn of(task: &Task, library: &AppLibrary) -> Snapshot {
        Snapshot {
            due: task.due(),
            reminder: task.reminder(),
            repeat: task.repeat(),
            estimate: task.estimate(),
            links: library.task_spaces(task.id()),
        }
    }
}

/// The unit the repeat editor's custom part counts in.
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

    /// The unit's name as it stands after the number `every` in the
    /// custom repeat editor: "Day" after 1, "Days" after 2.
    fn label(self, every: u16) -> String {
        match self {
            DraftUnit::Days => trnc!("repeat unit", "Day", "Days", every),
            DraftUnit::Weeks => trnc!("repeat unit", "Week", "Weeks", every),
            DraftUnit::Months => trnc!("repeat unit", "Month", "Months", every),
            DraftUnit::Years => trnc!("repeat unit", "Year", "Years", every),
        }
    }
}

/// What the repeat editor's custom part holds until it is saved.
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
    pub(super) fn of(repeat: Option<Repeat>, due: Day) -> Draft {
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
        (tr("Every day").into(), Rule::new(1, Unit::Days)),
        (
            tr("Every weekday").into(),
            Rule::new(1, Unit::Weeks(Weekdays::WORK)),
        ),
        (
            trf!(
                "Every week on {days}",
                days = dates::weekday_in_sentence(due.weekday())
            ),
            Rule::new(1, Unit::Weeks(Weekdays::of(due.weekday()))),
        ),
        (
            trf!("Every month on the {day}", day = dates::ordinal(date)),
            Rule::new(1, Unit::Months(MonthDay::On(date as u8))),
        ),
        (
            trf!("Every year on {date}", date = dates::day_month(date, month)),
            Rule::new(1, yearly_on(due)),
        ),
    ]
}

/// Why a task can't repeat, in plain words.
pub(super) fn refusal_text(refused: NoRepeat) -> &'static str {
    match refused {
        NoRepeat::NoDate => tr("Set a due date first."),
        NoRepeat::OnLine => tr("Its checklist line would uncheck itself every time."),
        NoRepeat::Done => tr("Reopen the task first."),
    }
}

/// A picked or unpicked choice among a few, such as the unit of a repeat:
/// a small default button, the accent while picked.
fn choice(
    id: SharedString,
    label: impl Into<SharedString>,
    on: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let raised_hover = Theme::mix(theme.raised, theme.ink, 0.08);
    keys::tab_stop(div().id(id), Role::RadioButton, label.clone(), theme)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .h(px(ui::H))
        .px(px(9.))
        .rounded(px(ui::R2))
        .text_size(px(ui::TEXT_SM))
        .font_weight(ui::MEDIUM)
        .when(on, |choice| {
            choice
                .bg(theme.accent)
                .text_color(theme.on_accent)
                .font_weight(ui::SEMIBOLD)
        })
        .when(!on, |choice| {
            choice
                .bg(theme.raised)
                .shadow(theme.shadow(1))
                .text_color(theme.ink)
                .hover(move |s| s.bg(raised_hover))
        })
        .child(label)
}

/// A quick choice in a row of them, as the date's Today, Tomorrow and
/// Next Mon: a small default button that shares the row, in the soft
/// accent with a ring while it is what the task has.
fn quick_pill(
    id: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let raised_hover = Theme::mix(theme.raised, theme.ink, 0.08);
    keys::tab_stop(div().id(id), Role::Button, label.clone(), theme)
        .relative()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .h(px(ui::H))
        .px(px(6.))
        .rounded(px(ui::R2))
        .text_size(px(ui::TEXT_SM))
        .font_weight(ui::MEDIUM)
        .when(on, |btn| {
            btn.bg(theme.accent_soft)
                .text_color(theme.accent_ink)
                .shadow(vec![gpui::BoxShadow {
                    color: theme.ring,
                    offset: gpui::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: false,
                }])
        })
        .when(!on, |btn| {
            btn.bg(theme.raised)
                .shadow(theme.shadow(1))
                .text_color(theme.ink)
                .hover(move |s| s.bg(raised_hover))
        })
        .child(probe(id, 0))
        .child(label)
}

/// A small square button of a number's stepper: the design's outlined
/// 28 px step, its sign in the second ink.
fn step_button(
    name: &'static str,
    glyph: &'static str,
    label: &str,
    theme: &Theme,
) -> Stateful<Div> {
    let (hover, ink) = (theme.hover, theme.ink);
    keys::tab_stop(div().id(name), Role::Button, label.to_owned(), theme)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .size(px(ui::H))
        .rounded(px(ui::R2))
        .border_1()
        .border_color(theme.line_2)
        .text_color(theme.ink_2)
        .hover(move |s| s.bg(hover).text_color(ink))
        .child(probe(name, 0))
        .child(glyph)
}

/// An editor's Save: a small primary button.
fn save_pill(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<Div> {
    ui::button_frame(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        ui::Kind::Primary,
        ui::Size::Small,
        true,
        theme,
    )
    .child(probe(id, 0))
    .child(label)
}

/// A quiet small button, as an editor's Clear: the second ink, or the
/// accent's ink when `accent`.
fn subtle_link(
    id: &'static str,
    label: &'static str,
    accent: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (hover, ink) = (theme.hover, theme.ink);
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(ui::H_SM))
        .px(px(7.))
        .rounded(px(ui::R2))
        .text_size(px(ui::TEXT_SM))
        .font_weight(ui::MEDIUM)
        .text_color(if accent {
            theme.accent_ink
        } else {
            theme.ink_2
        })
        .hover(move |s| s.bg(hover).text_color(ink))
        .child(probe(id, 0))
        .child(label)
}

/// Under a reminder that won't show, because the system keeps Flumen's
/// notifications back: what to do about it.
fn notices_off_note(theme: &Theme) -> Div {
    let said = crate::settings::notices_off_text();
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(4.))
        .pb(px(10.))
        .child(
            ui::says(div().id("reminder-notices-off"), said)
                .relative()
                .px(px(7.))
                .text_size(px(ui::TEXT_SM))
                .line_height(gpui::relative(1.4))
                .text_color(theme.ink_2)
                .child(probe("reminder-notices-off", 0))
                .child(said),
        )
        .child(
            subtle_link(
                "reminder-notices-open",
                tr("Open System Settings"),
                true,
                theme,
            )
            .cursor_pointer()
            .on_click(|_, _, _| crate::platform::open_notice_settings()),
        )
}

/// A property's name in the task panel: its icon in the third ink and its
/// word in the second, in a column of their own (92 px, and 100 px on a
/// Mac, whose letters are a little wider), so the values line up beside
/// them. A longer word, in another language, ends in an ellipsis, with the
/// whole word in a tooltip.
pub(super) fn prop_key(
    glyph: icons::Glyph,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    div()
        .id(label)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        // Other languages' names run longer, so their column takes more of
        // the panel's room; one too long still ends in "…" with a tooltip.
        .w(px(match crate::i18n::current() {
            crate::i18n::Lang::En if cfg!(target_os = "macos") => 100.,
            crate::i18n::Lang::En => 92.,
            _ => 150.,
        }))
        .text_size(px(ui::TEXT))
        .text_color(theme.ink_2)
        .when(crate::i18n::current() != crate::i18n::Lang::En, |key| {
            key.tooltip(crate::key_sheet::tooltip(label, &[]))
        })
        .child(icons::icon(glyph, ui::ICON, theme.ink_3))
        .child(div().min_w_0().truncate().child(label))
}

/// The soft accent ring around a control whose editor is open.
fn ring(theme: &Theme) -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: theme.accent_soft,
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(3.),
        inset: false,
    }]
}

/// A quiet line of words in an editor.
fn caption(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .text_size(px(ui::TEXT_SM))
        .text_color(theme.ink_3)
        .child(text.into())
}

fn initial_reminder_draft(task: &Task, now: Timestamp, today: Day) -> (Day, i16, u16, u16) {
    match task.reminder() {
        Some(Reminder::OnDue {
            offset_days,
            hour,
            minute,
        }) => (
            task.due().unwrap_or(today),
            offset_days,
            u16::from(hour),
            u16::from(minute),
        ),
        Some(Reminder::At(ts)) => {
            let lt = crate::platform::local_time(ts);
            (lt.day, 0, lt.hour, lt.minute)
        }
        None => {
            if let Some(due) = task.due() {
                return (due, 0, 9, 0);
            }
            let next_half = Timestamp::from_millis(now.as_millis() + 30 * 60_000);
            let lt = crate::platform::local_time(next_half);
            let minute = if lt.minute < 30 { 0 } else { 30 };
            (lt.day, 0, lt.hour, minute)
        }
    }
}

pub(super) fn reminder_summary(reminder: Option<Reminder>, due: Option<Day>, today: Day) -> String {
    match reminder {
        None => trc("no reminder", "None").into(),
        Some(Reminder::OnDue {
            offset_days,
            hour,
            minute,
        }) => {
            let _ = due;
            format!("{} \u{b7} {hour:02}:{minute:02}", offset_label(offset_days))
        }
        Some(Reminder::At(ts)) => {
            let lt = crate::platform::local_time(ts);
            format!(
                "{} \u{b7} {:02}:{:02}",
                dates::chip(lt.day, today),
                lt.hour,
                lt.minute
            )
        }
    }
}

pub(super) fn offset_label(offset_days: i16) -> String {
    match offset_days {
        0 => tr("On due day").into(),
        n if n < 0 => trn!("{count} day before", "{count} days before", n),
        n => trn!("{count} day after", "{count} days after", n),
    }
}

/// Parses 24-hour time strings such as `"9:30"`, `"09:30"`, `"18:05"`, or `"14"`.
pub(super) fn parse_hhmm(text: &str) -> Option<(u16, u16)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (h_str, m_str) = match trimmed.split_once(':') {
        Some((h, m)) => (h.trim(), m.trim()),
        None => (trimmed, "0"),
    };
    if h_str.is_empty() || m_str.is_empty() || h_str.len() > 2 || m_str.len() > 2 {
        return None;
    }
    let hour: u16 = h_str.parse().ok()?;
    let minute: u16 = m_str.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

impl TasksPage {
    /// Opens or switches the right-hand inspector to `id`, optionally expanding
    /// a specific property editor immediately.
    pub(super) fn inspect_task(
        &mut self,
        id: TaskId,
        open: Option<InspectorProp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(id);
        if let Some(insp) = &mut self.inspector
            && insp.task == id
        {
            if let Some(prop) = open {
                insp.open = Some(prop);
                self.prepare_inspector_prop(prop, window, cx);
            }
            cx.notify();
            return;
        }
        // Another task's sheet closes first, as a click beside it would.
        if self.inspector.is_some() {
            self.dismiss_inspector(cx);
            self.selected = Some(id);
        }
        let now = Clock::now(cx);
        let today = Clock::today(cx);
        let Some(task) = self.library.read(cx).task(id).cloned() else {
            return;
        };
        let snapshot = open
            .is_none()
            .then(|| Snapshot::of(&task, self.library.read(cx)));
        let title_text = task.title().trim().to_owned();
        let title = cx.new(|cx| {
            // A long title wraps in the field, which grows to show it.
            let mut field = TextField::new(tx("Task title"), cx)
                .compact()
                .bare()
                .multiline(TITLE_ROWS);
            field.set_text(&title_text, cx);
            field
        });
        // Enter saves the sheet as its Save button does.
        let t_sub = cx.subscribe_in(&title, window, |page, _, _: &Submitted, window, cx| {
            let keys = page.inspector_opener();
            page.save_inspector(cx);
            window.focus(&keys, cx);
        });
        let t_cancel = cx.subscribe_in(&title, window, |page, _, _: &Cancelled, window, cx| {
            page.reset_inspector_title(cx);
            window.focus(&page.focus, cx);
        });
        // A sheet that keeps its edits keeps a typed title when the field
        // loses the keys; the details sheet waits for Save.
        let t_blur = cx.on_blur(&title.focus_handle(cx), window, |page, _, cx| {
            if page
                .inspector
                .as_ref()
                .is_some_and(|i| i.snapshot.is_none())
            {
                page.commit_inspector_title(cx);
            }
        });

        let (rem_day, rem_offset, rem_h, rem_m) = initial_reminder_draft(&task, now, today);
        let rem_text = format!("{rem_h:02}:{rem_m:02}");
        let rem_time = cx.new(|cx| {
            let mut field = TextField::new("09:00", cx)
                .named(tx("Time (24h)"))
                .compact();
            field.set_text(&rem_text, cx);
            field
        });
        let r_sub = cx.subscribe_in(&rem_time, window, |page, _, _: &Submitted, window, cx| {
            page.save_inspector_reminder(window, cx);
        });
        let r_cancel = cx.subscribe_in(&rem_time, window, |page, _, _: &Cancelled, window, cx| {
            page.shut_inspector_prop(window, cx);
        });

        let est_text = task.estimate().map(Estimate::typed).unwrap_or_default();
        let estimate_field = cx.new(|cx| {
            let mut field = TextField::new(tx("25m, 1h 15m, or 2h"), cx)
                .named(tx("Estimate"))
                .compact();
            field.set_text(&est_text, cx);
            field
        });
        let e_sub = cx.subscribe_in(
            &estimate_field,
            window,
            |page, _, _: &Submitted, window, cx| page.save_inspector_estimate(window, cx),
        );
        let e_cancel = cx.subscribe_in(
            &estimate_field,
            window,
            |page, _, _: &Cancelled, window, cx| {
                page.shut_inspector_prop(window, cx);
            },
        );

        let shown = task.due().unwrap_or(today);
        let (y, m, _) = shown.civil();
        let repeat = task.repeat();
        let repeat_custom = repeat.is_some_and(|r| {
            !presets(shown)
                .iter()
                .any(|(_, rule)| *rule == Some(r.rule()))
        });
        let opener = window
            .focused(cx)
            .filter(|_| window.last_input_was_keyboard())
            .filter(|keys| *keys != self.focus);
        self.inspector = Some(InspectorState {
            opener,
            prop_keys: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            from_menu: false,
            snapshot,
            task: id,
            open,
            title,
            title_synced: title_text,
            _title_subs: [t_sub, t_cancel, t_blur],
            month: (y, m),
            rem_day,
            rem_offset,
            rem_time,
            rem_refused: false,
            _rem_subs: [r_sub, r_cancel],
            repeat_draft: Draft::of(repeat, shown),
            repeat_custom,
            estimate_field,
            estimate_refused: false,
            _estimate_subs: [e_sub, e_cancel],
            note_picker: None,
        });
        if let Some(prop) = open {
            self.prepare_inspector_prop(prop, window, cx);
        }
        cx.notify();
    }

    /// Closes the sheet without moving keyboard focus (for outside clicks,
    /// ×, Escape, or focus moving into another input such as "Add a task").
    /// The details sheet puts back what it changed; a sheet opened on one
    /// fact keeps it.
    pub(super) fn dismiss_inspector(&mut self, cx: &mut Context<Self>) {
        let Some(insp) = self.inspector.as_ref() else {
            return;
        };
        match insp.snapshot.clone() {
            Some(snapshot) => {
                let task = insp.task;
                self.revert_inspector(task, snapshot, cx);
            }
            None => self.commit_inspector_title(cx),
        }
        self.inspector = None;
        self.selected = None;
        cx.notify();
    }

    /// Keeps the sheet's edits, its typed title too, and closes it.
    pub(super) fn save_inspector(&mut self, cx: &mut Context<Self>) {
        self.commit_inspector_title(cx);
        self.inspector = None;
        self.selected = None;
        cx.notify();
    }

    /// Puts `task` back as `was` says, in one change.
    fn revert_inspector(&mut self, task: TaskId, was: Snapshot, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let Some(now) = library.task(task).filter(|t| t.is_live()) else {
            return;
        };
        let is = Snapshot::of(now, library);
        if is == was {
            return;
        }
        self.change(cx, |library, now| {
            if is.repeat != was.repeat {
                match was.repeat {
                    Some(repeat) => library.set_repeat(task, repeat, now),
                    None => library.end_repeat(task, now),
                }
            }
            if is.due != was.due {
                library.set_due(task, was.due, now);
            }
            if is.reminder != was.reminder {
                library.set_reminder(task, was.reminder, now);
            }
            if is.estimate != was.estimate {
                library.set_estimate(task, was.estimate, now);
            }
            for space in is.links.iter().filter(|s| !was.links.contains(s)) {
                library.unlink_task(task, *space);
            }
            for space in was.links.iter().filter(|s| !is.links.contains(s)) {
                library.link_task(task, *space);
            }
        });
    }

    pub(super) fn close_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = self.inspector_opener();
        self.dismiss_inspector(cx);
        window.focus(&keys, cx);
    }

    /// Where the keys go as the open sheet closes.
    fn inspector_opener(&self) -> FocusHandle {
        let opener = self.inspector.as_ref().and_then(|insp| insp.opener.clone());
        opener.unwrap_or_else(|| self.focus.clone())
    }

    fn close_note_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(insp) = &mut self.inspector else {
            return;
        };
        let had = insp.note_picker.take().is_some();
        if insp.open == Some(InspectorProp::Notes) {
            insp.open = None;
        }
        if had {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Closes the fact's editor that is open, and gives its control the
    /// keys. False when none was open.
    pub(super) fn shut_inspector_prop(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(insp) = &mut self.inspector else {
            return false;
        };
        let Some(prop) = insp.open.take() else {
            return false;
        };
        insp.note_picker = None;
        window.focus(&insp.prop_keys[prop as usize], cx);
        cx.notify();
        true
    }

    /// A saved fact's control takes the keys its field gave up on Enter.
    fn after_inspector_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.focused(cx).is_none()
            && let Some(insp) = &self.inspector
            && let Some(prop) = insp.open
        {
            window.focus(&insp.prop_keys[prop as usize], cx);
        }
    }

    fn toggle_inspector_prop(
        &mut self,
        prop: InspectorProp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(insp) = &mut self.inspector else {
            return;
        };
        if insp.open == Some(prop) {
            self.shut_inspector_prop(window, cx);
            return;
        }
        insp.open = Some(prop);
        self.prepare_inspector_prop(prop, window, cx);
        cx.notify();
    }

    fn prepare_inspector_prop(
        &mut self,
        prop: InspectorProp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task_id) = self.inspector.as_ref().map(|i| i.task) else {
            return;
        };
        let now = Clock::now(cx);
        let today = Clock::today(cx);
        let Some(task) = self.library.read(cx).task(task_id).cloned() else {
            return;
        };
        match prop {
            InspectorProp::Due => {
                if let Some(insp) = &mut self.inspector {
                    insp.note_picker = None;
                    let (y, m, _) = task.due().unwrap_or(today).civil();
                    insp.month = (y, m);
                }
            }
            InspectorProp::Reminder => {
                let (day, offset, h, m) = initial_reminder_draft(&task, now, today);
                let text = format!("{h:02}:{m:02}");
                if let Some(insp) = &mut self.inspector {
                    insp.note_picker = None;
                    insp.rem_day = day;
                    insp.rem_offset = offset;
                    insp.rem_refused = false;
                    insp.rem_time.update(cx, |f, cx| f.set_text(&text, cx));
                }
            }
            InspectorProp::Repeat => {
                let due = task.due().unwrap_or(today);
                let repeat = task.repeat();
                let custom = repeat
                    .is_some_and(|r| !presets(due).iter().any(|(_, rule)| *rule == Some(r.rule())));
                if let Some(insp) = &mut self.inspector {
                    insp.note_picker = None;
                    insp.repeat_draft = Draft::of(repeat, due);
                    insp.repeat_custom = custom;
                }
            }
            InspectorProp::Estimate => {
                let typed = task.estimate().map(Estimate::typed).unwrap_or_default();
                let handle = self.inspector.as_mut().map(|insp| {
                    insp.note_picker = None;
                    insp.estimate_refused = false;
                    insp.estimate_field
                        .update(cx, |f, cx| f.set_text(&typed, cx));
                    insp.estimate_field.focus_handle(cx)
                });
                if let Some(handle) = handle {
                    window.focus(&handle, cx);
                }
            }
            InspectorProp::Notes => {
                let library = self.library.clone();
                let picker = cx.new(|cx| {
                    Picker::new(
                        tr("Find a note"),
                        tr("No note matches."),
                        ("picker-field", "picker-item"),
                        move |query, cx| {
                            let library = library.read(cx);
                            let linked = library.task_spaces(task_id);
                            picker::space_rows(library, query, |space| linked.contains(&space), cx)
                        },
                        window,
                        cx,
                    )
                });
                cx.subscribe(&picker, move |page, _, picked: &Picked, cx| {
                    if let PickKey::Space(space) = picked.key {
                        page.toggle_link(task_id, space, picked.checked, cx);
                    }
                })
                .detach();
                cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
                    let shut = page.shut_inspector_prop(window, cx);
                    let from_menu = page.inspector.as_ref().is_some_and(|insp| insp.from_menu);
                    if from_menu {
                        page.dismiss_inspector(cx);
                    }
                    if from_menu || !shut {
                        window.focus(&page.focus, cx);
                    }
                    cx.notify();
                })
                .detach();
                if let Some(insp) = &mut self.inspector {
                    insp.note_picker = Some(picker);
                }
            }
        }
    }

    pub(super) fn commit_inspector_title(&mut self, cx: &mut Context<Self>) {
        let Some((task_id, typed, synced)) = self.inspector.as_ref().map(|insp| {
            (
                insp.task,
                insp.title.read(cx).text().trim().to_owned(),
                insp.title_synced.clone(),
            )
        }) else {
            return;
        };
        if typed == synced {
            return;
        }
        if typed.is_empty() {
            self.reset_inspector_title(cx);
            return;
        }
        if let Some(insp) = &mut self.inspector {
            insp.title_synced = typed.clone();
        }
        self.line_verb(LineVerb::Rename(task_id, typed), cx);
    }

    fn reset_inspector_title(&mut self, cx: &mut Context<Self>) {
        let Some(insp) = &self.inspector else {
            return;
        };
        let restored = self
            .library
            .read(cx)
            .task(insp.task)
            .map(|t| t.title().trim().to_owned())
            .unwrap_or_else(|| insp.title_synced.clone());
        let field = insp.title.clone();
        field.update(cx, |f, cx| f.set_text(&restored, cx));
        if let Some(insp) = &mut self.inspector {
            insp.title_synced = restored;
        }
    }

    pub(super) fn sync_inspector_from_library(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(insp) = &self.inspector else {
            return;
        };
        let task_id = insp.task;
        let Some(task) = self.library.read(cx).task(task_id).filter(|t| t.is_live()) else {
            self.inspector = None;
            return;
        };
        let current_title = task.title().trim().to_owned();
        let editing_title = insp.title.focus_handle(cx).is_focused(window);
        if !editing_title && current_title != insp.title_synced {
            let field = insp.title.clone();
            field.update(cx, |f, cx| f.set_text(&current_title, cx));
            if let Some(insp) = &mut self.inspector {
                insp.title_synced = current_title;
            }
        }
    }

    fn set_inspector_reminder(
        &mut self,
        task: TaskId,
        reminder: Option<Reminder>,
        cx: &mut Context<Self>,
    ) {
        self.change(cx, |library, now| library.set_reminder(task, reminder, now));
        if reminder.is_some() && !crate::replay::probing(cx) {
            crate::platform::register_toasts();
        }
        if let Some(insp) = &mut self.inspector {
            insp.rem_refused = false;
            if let Some(Reminder::OnDue {
                offset_days,
                hour,
                minute,
            }) = reminder
            {
                insp.rem_offset = offset_days;
                let text = format!("{hour:02}:{minute:02}");
                insp.rem_time.update(cx, |f, cx| f.set_text(&text, cx));
            } else if let Some(Reminder::At(ts)) = reminder {
                let lt = crate::platform::local_time(ts);
                insp.rem_day = lt.day;
                let text = format!("{:02}:{:02}", lt.hour, lt.minute);
                insp.rem_time.update(cx, |f, cx| f.set_text(&text, cx));
            }
        }
        cx.notify();
    }

    /// Saves the typed reminder. A time it can't read keeps the keys in the
    /// field, to be typed again.
    fn save_inspector_reminder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((task, day, offset, text)) = self.inspector.as_ref().map(|insp| {
            (
                insp.task,
                insp.rem_day,
                insp.rem_offset,
                insp.rem_time.read(cx).text().trim().to_owned(),
            )
        }) else {
            return;
        };
        if text.is_empty() {
            self.set_inspector_reminder(task, None, cx);
            self.after_inspector_save(window, cx);
            return;
        }
        let Some((hour, minute)) = parse_hhmm(&text) else {
            if let Some(insp) = &mut self.inspector {
                insp.rem_refused = true;
                window.focus(&insp.rem_time.focus_handle(cx), cx);
            }
            cx.notify();
            return;
        };
        let has_due = self
            .library
            .read(cx)
            .task(task)
            .is_some_and(|t| t.due().is_some());
        let reminder = if has_due {
            Reminder::on_due(offset, hour as u8, minute as u8)
        } else {
            Some(Reminder::at(crate::platform::local_to_timestamp(
                day, hour, minute,
            )))
        };
        self.set_inspector_reminder(task, reminder, cx);
        self.after_inspector_save(window, cx);
    }

    /// Saves the typed estimate. One it can't read keeps the keys in the
    /// field, to be typed again.
    fn save_inspector_estimate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((task, text)) = self.inspector.as_ref().map(|insp| {
            (
                insp.task,
                insp.estimate_field.read(cx).text().trim().to_owned(),
            )
        }) else {
            return;
        };
        let estimate = Estimate::parse(&text);
        if estimate.is_none() && !text.is_empty() {
            if let Some(insp) = &mut self.inspector {
                insp.estimate_refused = true;
                window.focus(&insp.estimate_field.focus_handle(cx), cx);
            }
            cx.notify();
            return;
        }
        if let Some(insp) = &mut self.inspector {
            insp.estimate_refused = false;
        }
        self.change(cx, |library, now| library.set_estimate(task, estimate, now));
        self.after_inspector_save(window, cx);
        cx.notify();
    }

    fn edit_inspector_repeat(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Draft)) {
        if let Some(insp) = &mut self.inspector {
            edit(&mut insp.repeat_draft);
        }
        cx.notify();
    }

    /// Sets `repeat` on `task` and aligns its due date to the first day on or
    /// after its current due date (or `today` when undated) that matches `rule`,
    /// so Due date and Repeat never contradict each other.
    fn set_inspector_repeat(
        &mut self,
        task: TaskId,
        rule: Rule,
        from: RepeatFrom,
        today: Day,
        cx: &mut Context<Self>,
    ) {
        let current_due = self.library.read(cx).task(task).and_then(Task::due);
        let anchor = current_due.unwrap_or(today);
        let aligned = first_matching_day(rule, anchor);
        self.change(cx, |library, now| {
            if current_due != Some(aligned) {
                library.set_due(task, Some(aligned), now);
            }
            library.set_repeat(task, Repeat::new(rule, from), now);
        });
        if let Some(insp) = &mut self.inspector {
            let (y, m, _) = aligned.civil();
            insp.month = (y, m);
        }
        cx.notify();
    }

    /// Renders the right-hand Task Inspector when a live task is selected.
    pub(super) fn inspector_panel(
        &self,
        today: Day,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let insp = self.inspector.as_ref()?;
        let ink = theme.ink;
        let library = self.library.read(cx);
        let task = library.task(insp.task).filter(|t| t.is_live())?.clone();
        let id = task.id();
        let line = task.joined_line();
        let read_only = line
            .map(|l| l.space())
            .is_some_and(|space| !library.space(space).is_some_and(Space::is_active));
        let due = task.due();
        let reminder = task.reminder();
        let repeat = task.repeat();
        let estimate = task.estimate();
        let worked_ms = library.time_worked_ms(id);
        let worked_text = if worked_ms > 0 {
            trf!("{time} focused", time = minutes(worked_ms))
        } else if line.is_some() {
            tr("Linked to checklist").into()
        } else {
            tr("0 min focused").into()
        };

        let mut spaces = library.task_spaces(id);
        if let Some(line) = line {
            spaces.retain(|s| *s != line.space());
            spaces.insert(0, line.space());
        }
        let linked_notes: Vec<(SpaceId, SharedString, bool, bool)> = spaces
            .into_iter()
            .filter_map(|sid| {
                let space = library.space(sid)?;
                let is_line = line.is_some_and(|l| l.space() == sid);
                Some((sid, display_title(space), !space.is_active(), is_line))
            })
            .collect();

        // The panel's head: the task's name, how long it was worked on
        // under it, and an x that puts back what the panel changed.
        let hover = theme.hover;
        let close_btn = ui::icon_button(
            "inspector-close",
            icons::menu::CLOSE,
            tr("Close task details"),
            ui::H,
            ui::Lit::Off,
            theme,
        )
        .child(probe("inspector-close", 0))
        .on_click(cx.listener(|page, _, window, cx| {
            cx.stop_propagation();
            page.close_inspector(window, cx)
        }));
        let head = div()
            .flex()
            .flex_none()
            .items_start()
            .gap(px(10.))
            .pl(px(18.))
            .pr(px(12.))
            .pt(px(16.))
            .pb(px(10.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .pt(px(3.))
                    // The whole title, over as many lines as it needs.
                    .child(
                        div()
                            .font_family(ui::display_face())
                            .text_size(px(17.))
                            .line_height(px(22.))
                            .font_weight(ui::SEMIBOLD)
                            .text_color(theme.ink)
                            .child(task.display_title().trim().to_owned()),
                    )
                    .child(
                        div()
                            .mt(px(3.))
                            .text_size(px(ui::TEXT_SM))
                            .text_color(theme.ink_3)
                            .child(worked_text),
                    ),
            )
            .child(close_btn);

        // A row of the panel: its icon and name in a column of their own,
        // its control beside them.
        let setting = |glyph: icons::Glyph, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .min_h(px(44.))
                .child(prop_key(glyph, label, theme))
        };
        let section = || div().flex().flex_col();

        let title_row =
            section().child(setting(icons::menu::PEN, tr("Title")).child(if read_only {
                div()
                    .flex_1()
                    .min_w_0()
                    .py(px(4.))
                    .text_size(px(ui::TEXT))
                    .text_color(theme.ink_3)
                    .child(task.display_title().trim().to_owned())
                    .into_any_element()
            } else {
                ui::field_frame(insp.title.focus_handle(cx).is_focused(window), theme)
                    // Grows with the title's lines.
                    .h_auto()
                    .min_h(px(ui::H_LG))
                    .py(px(9.))
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.ink)
                    .child(div().flex_1().min_w_0().child(insp.title.clone()))
                    .child(probe("inspector-title", 0))
                    .into_any_element()
            }));

        let due_value: SharedString = due
            // Near days read "Today, Thu 26 Nov"; the rest are already a date,
            // so the chip's "22 Nov" isn't repeated before "Sun 22 Nov".
            .map(|d| match d.days() - today.days() {
                -1..=6 => format!("{}, {}", dates::chip(d, today), dates::short(d)),
                _ if d.civil().0 == today.civil().0 => dates::short(d),
                _ => dates::chip(d, today),
            })
            .unwrap_or_else(|| tr("No date").into())
            .into();
        let rem_value: SharedString = reminder_summary(reminder, due, today).into();
        let repeat_value: SharedString = repeat
            .map(dates::repeat_summary)
            .unwrap_or_else(|| trc("no repeat", "None").into())
            .into();
        let est_value: SharedString = estimate
            .map(|e| dates::estimate_progress(e, worked_ms))
            .unwrap_or_else(|| trc("no estimate", "None").into())
            .into();

        // A fact's control, a select that shows it and opens its editor
        // under the row, framed in the accent while it is open.
        let control = |prop: InspectorProp,
                       row_id: &'static str,
                       label: &'static str,
                       value: SharedString,
                       has_value: bool,
                       cx: &mut Context<Self>| {
            let open = insp.open == Some(prop);
            ui::select_frame(
                keys::tab_stop(
                    div().id(row_id).track_focus(&insp.prop_keys[prop as usize]),
                    Role::Button,
                    trf!("{label}: {value}", label = label, value = value),
                    theme,
                )
                .aria_expanded(open),
                value,
                open,
                true,
                theme,
            )
            .flex_1()
            .min_w(px(0.))
            .when(!has_value, |select| select.text_color(theme.ink_2))
            .when(open, |select| select.shadow(ring(theme)))
            .cursor_pointer()
            .child(probe(row_id, 0))
            .on_click(cx.listener(move |page, _, window, cx| {
                cx.stop_propagation();
                page.toggle_inspector_prop(prop, window, cx);
            }))
        };

        let due_label = if repeat.is_some() {
            tr("Next due")
        } else {
            tr("Due date")
        };
        let due_section = section()
            .child(setting(icons::menu::CALENDAR, due_label).child(control(
                InspectorProp::Due,
                "inspector-prop-due",
                due_label,
                due_value,
                due.is_some(),
                cx,
            )))
            .when(insp.open == Some(InspectorProp::Due), |s| {
                s.child(self.inspector_due_editor(
                    id,
                    insp.month,
                    due,
                    repeat.is_some(),
                    today,
                    theme,
                    cx,
                ))
            });

        let reminder_section = section()
            .child(setting(icons::menu::BELL, tr("Reminder")).child(control(
                InspectorProp::Reminder,
                "inspector-prop-reminder",
                tr("Reminder"),
                rem_value,
                reminder.is_some(),
                cx,
            )))
            .when(
                crate::platform::notices_off()
                    && (reminder.is_some() || insp.open == Some(InspectorProp::Reminder)),
                |s| s.child(notices_off_note(theme)),
            )
            .when(insp.open == Some(InspectorProp::Reminder), |s| {
                s.child(self.inspector_reminder_editor(
                    id,
                    insp,
                    due,
                    repeat.is_some(),
                    today,
                    theme,
                    cx,
                ))
            });

        let repeat_section = section()
            .child(setting(icons::menu::REPEAT, tr("Repeat")).child(control(
                InspectorProp::Repeat,
                "inspector-prop-repeat",
                tr("Repeat"),
                repeat_value,
                repeat.is_some(),
                cx,
            )))
            .when(insp.open == Some(InspectorProp::Repeat), |s| {
                s.child(self.inspector_repeat_editor(id, insp, &task, today, theme, cx))
            });

        let estimate_section = section()
            .child(setting(icons::menu::CLOCK, tr("Estimate")).child(control(
                InspectorProp::Estimate,
                "inspector-prop-estimate",
                tr("Estimate"),
                est_value,
                estimate.is_some(),
                cx,
            )))
            .when(insp.open == Some(InspectorProp::Estimate), |s| {
                s.child(self.inspector_estimate_editor(
                    id,
                    insp,
                    estimate.is_some(),
                    worked_ms,
                    theme,
                    cx,
                ))
            });

        // The linked notes, each a link with an x to unlink it, then Link
        // note, which opens a picker under the row.
        let note_pills =
            linked_notes
                .into_iter()
                .enumerate()
                .map(|(ix, (sid, title, trashed, is_line))| {
                    let open_line = is_line.then(|| line.map(|l| l.block())).flatten();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .h(px(ui::H))
                        .pl(px(6.))
                        .pr(px(2.))
                        .rounded(px(ui::R2))
                        .text_size(px(ui::TEXT))
                        .hover(move |s| s.bg(hover))
                        .child(icons::icon(icons::menu::PAGE, ui::ICON_SM, theme.ink_3))
                        .child(
                            keys::tab_stop(
                                div().id(SharedString::from(format!("insp-note-open-{sid}"))),
                                Role::Link,
                                title.clone(),
                                theme,
                            )
                            .max_w(px(150.))
                            .ml(px(3.))
                            .truncate()
                            .text_color(if trashed {
                                theme.ink_3
                            } else {
                                theme.accent_ink
                            })
                            .when(trashed, |t| t.line_through())
                            .hover(|s| s.underline())
                            .child(title)
                            .child(probe("inspector-note", ix))
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |page, _, window, cx| {
                                    if let Some(block) = open_line {
                                        window.dispatch_action(
                                            OpenLine { space: sid, block }.boxed_clone(),
                                            cx,
                                        );
                                    } else {
                                        let now = Clock::now(cx);
                                        page.library.update(cx, |library, cx| {
                                            library.open_space(sid, now);
                                            cx.notify();
                                        });
                                    }
                                },
                            )),
                        )
                        .child(
                            keys::tab_stop(
                                div().id(SharedString::from(format!("insp-note-rm-{ix}"))),
                                Role::Button,
                                tr("Unlink note"),
                                theme,
                            )
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(ui::H_SM))
                            .rounded(px(ui::R2))
                            .text_color(theme.ink_3)
                            .hover(move |s| s.bg(hover).text_color(ink))
                            .child(ui::glyph(icons::menu::CLOSE, ui::ICON_SM))
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.toggle_link(id, sid, true, cx);
                                },
                            )),
                        )
                });

        let notes_open = insp.open == Some(InspectorProp::Notes);
        let add_note = ui::button_frame(
            keys::tab_stop(
                div()
                    .id("inspector-link-note")
                    .track_focus(&insp.prop_keys[InspectorProp::Notes as usize]),
                Role::Button,
                tr("Link a note"),
                theme,
            ),
            ui::Kind::Default,
            ui::Size::Small,
            true,
            theme,
        )
        .when(notes_open, |button| button.shadow(ring(theme)))
        .child(probe("inspector-link-note", 0))
        .child(ui::glyph(icons::menu::PLUS, ui::ICON_SM))
        .child(tr("Link note"))
        .on_click(cx.listener(|page, _, window, cx| {
            cx.stop_propagation();
            page.toggle_inspector_prop(InspectorProp::Notes, window, cx);
        }));

        let notes_section = section()
            .id("inspector-notes-section")
            .when(insp.note_picker.is_some(), |sec| {
                sec.on_mouse_down_out(cx.listener(|page, _, window, cx| {
                    page.close_note_picker(window, cx);
                }))
            })
            .child(
                setting(icons::menu::LINK, tr("Linked note")).child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .py(px(6.))
                        .gap(px(4.))
                        .children(note_pills)
                        .child(add_note),
                ),
            )
            .when_some(insp.note_picker.clone(), |sec, picker| {
                sec.child(
                    div()
                        .id("inspector-note-picker")
                        .mb(px(12.))
                        .p(px(6.))
                        .rounded(px(ui::R3))
                        .border_1()
                        .border_color(theme.line)
                        .bg(theme.well_2)
                        .cursor_pointer()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(picker),
                )
            });

        let card_sections = self.card_sections(&task, theme, cx);

        // Start Focus, Save and Delete along the panel's foot, as the
        // design ends it: Delete quiet at the far right, red under the
        // pointer. Each a tab stop, so the keys reach them past Link note.
        let start = (!task.is_done()).then(|| {
            ui::button_frame(
                keys::tab_stop(
                    div().id("inspector-focus"),
                    Role::Button,
                    tr("Start Focus"),
                    theme,
                ),
                ui::Kind::Primary,
                ui::Size::Medium,
                true,
                theme,
            )
            .child(probe("inspector-focus", 0))
            .child(probe("task-focus", 0))
            .child(ui::glyph(icons::menu::PLAY, ui::ICON_SM))
            .child(tr("Start Focus"))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.save_inspector(cx);
                page.focus_on(id, cx);
            }))
        });
        let save = ui::button_frame(
            keys::tab_stop(div().id("inspector-save"), Role::Button, tr("Save"), theme),
            ui::Kind::Default,
            ui::Size::Medium,
            true,
            theme,
        )
        .child(probe("inspector-save", 0))
        .child(tr("Save"))
        .on_click(cx.listener(|page, _, window, cx| {
            let keys = page.inspector_opener();
            page.save_inspector(cx);
            window.focus(&keys, cx);
        }));
        let (red, red_fill) = (theme.danger, theme.danger.opacity(0.10));
        let delete = ui::button_rest(
            keys::tab_stop(
                div().id("inspector-delete"),
                Role::Button,
                tr("Delete"),
                theme,
            ),
            ui::Kind::Quiet,
            ui::Size::Medium,
            theme,
        )
        .hover(move |s| s.bg(red_fill).text_color(red))
        .cursor_pointer()
        .tooltip(crate::key_sheet::tooltip(tr("Delete this task"), &[]))
        .child(probe("inspector-delete", 0))
        .child(ui::glyph(icons::menu::TRASH, ui::ICON))
        .child(tr("Delete"))
        .on_click(cx.listener(move |page, _, window, cx| {
            page.delete(id, cx);
            window.focus(&page.focus, cx);
        }));
        // A longer language wraps Delete under the others rather than push
        // it out of the panel.
        let buttons = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(18.))
            .py(px(12.))
            .border_t_1()
            .border_color(theme.line)
            .children(start)
            .child(save)
            .child(div().flex_1())
            .child(delete);

        // The panel floats at the page's right, 8 px in from its edges, on
        // the raised step with the strongest shadow. Nothing dims the list,
        // which narrows beside it; a press on the list closes the panel.
        Some(
            div()
                .id("task-inspector")
                .role(Role::Region)
                .aria_label(tr("Task details"))
                .occlude()
                .absolute()
                .top(px(SHEET_INSET))
                .right(px(SHEET_INSET))
                .bottom(px(SHEET_INSET))
                .flex()
                .flex_col()
                .w(px(SHEET_WIDTH))
                .rounded(px(ui::R4))
                .bg(theme.raised)
                .shadow(theme.shadow(3))
                .text_size(px(ui::TEXT))
                .text_color(theme.ink)
                // A press in the panel stays in it: only beside it closes it.
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(head)
                .child(
                    div()
                        .id("inspector-scroll")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(18.))
                        .pt(px(4.))
                        .pb(px(12.))
                        .children(card_sections)
                        .child(title_row)
                        .child(due_section)
                        .child(reminder_section)
                        .child(repeat_section)
                        .child(estimate_section)
                        .child(notes_section),
                )
                .child(buttons)
                .into_any_element(),
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "inspector due editor needs task state and theme"
    )]
    fn inspector_due_editor(
        &self,
        task: TaskId,
        (year, month): (i32, u32),
        due: Option<Day>,
        repeating: bool,
        today: Day,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tomorrow = today.plus(1);
        let monday = dates::next_monday(today);
        let quick = div()
            .flex()
            .gap(px(6.))
            .child(
                quick_pill("date-today", tr("Today"), due == Some(today), theme)
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |page, _, _, cx| page.set_due(task, Some(today), cx)),
                    ),
            )
            .child(
                quick_pill(
                    "date-tomorrow",
                    tr("Tomorrow"),
                    due == Some(tomorrow),
                    theme,
                )
                .cursor_pointer()
                .on_click(
                    cx.listener(move |page, _, _, cx| page.set_due(task, Some(tomorrow), cx)),
                ),
            )
            .child(
                quick_pill("date-monday", tr("Next Mon"), due == Some(monday), theme)
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |page, _, _, cx| page.set_due(task, Some(monday), cx)),
                    ),
            );
        let step = |name: &'static str, glyph: icons::Glyph, by: i32| {
            let label = if by < 0 {
                tr("Last month")
            } else {
                tr("Next month")
            };
            ui::icon_button(name, glyph, label, ui::H_SM, ui::Lit::Off, theme)
                .child(probe(name, 0))
                .on_click(cx.listener(move |page, _, _, cx| {
                    if let Some(insp) = &mut page.inspector {
                        insp.month = dates::step_month(insp.month, by);
                    }
                    cx.notify();
                }))
        };
        let weekdays = std::array::from_fn::<_, 7, _>(dates::weekday_initial).map(|name| {
            div()
                .flex_1()
                .py(px(4.))
                .text_center()
                .text_size(px(ui::TEXT_XS))
                .text_color(theme.ink_3)
                .child(name)
        });
        let weeks = dates::month_weeks(year, month).into_iter().map(|week| {
            div().flex().gap(px(1.)).children(week.map(|day| {
                let Some(day) = day else {
                    return div().flex_1().h(px(28.)).into_any_element();
                };
                let picked = due == Some(day);
                let date = day.civil().2;
                keys::tab_stop(
                    div().id(SharedString::from(format!("insp-day-{}", day.days()))),
                    Role::Button,
                    dates::day_month(date, month),
                    theme,
                )
                .aria_selected(picked)
                .relative()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h(px(ui::H))
                .rounded(px(ui::R2))
                .text_size(px(ui::TEXT_SM))
                .text_color(theme.ink)
                .when(day == today && !picked, |cell| {
                    cell.border(px(1.5)).border_color(theme.ring)
                })
                .when(picked, |cell| {
                    cell.bg(theme.accent)
                        .text_color(theme.on_accent)
                        .font_weight(ui::SEMIBOLD)
                })
                .when(!picked, |cell| cell.hover(|s| s.bg(theme.hover)))
                .child(probe("date-day", date as usize - 1))
                .child(date.to_string())
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| page.set_due(task, Some(day), cx)))
                .into_any_element()
            }))
        });
        // An inset under the row: the quick days, the month with its
        // steps, the days in seven columns, then what the date anchors and
        // Clear date.
        div()
            .id("date-menu")
            .flex()
            .flex_col()
            .mt(px(4.))
            .mb(px(12.))
            .p(px(10.))
            .rounded(px(ui::R3))
            .border_1()
            .border_color(theme.line)
            .bg(theme.well_2)
            .child(quick.mb(px(10.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(4.))
                    .child(step("date-prev", icons::menu::BACK, -1))
                    .child(
                        div()
                            .text_size(px(ui::TEXT))
                            .font_weight(ui::SEMIBOLD)
                            .child(dates::month_year(month, year)),
                    )
                    .child(step("date-next", icons::menu::RIGHT, 1)),
            )
            .child(div().flex().gap(px(1.)).children(weekdays))
            .child(div().flex().flex_col().gap(px(1.)).children(weeks))
            .when(due.is_some(), |ed| {
                ed.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .mt(px(6.))
                        .child(
                            div()
                                .text_size(px(ui::TEXT_SM))
                                .text_color(theme.ink_3)
                                .child(if repeating {
                                    tr("Moves this occurrence \u{00b7} Clear stops repeat")
                                } else {
                                    tr("Anchors reminder & repeat")
                                }),
                        )
                        .child(
                            subtle_link("date-clear", tr("Clear date"), false, theme)
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(move |page, _, _, cx| page.set_due(task, None, cx)),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "inspector editor needs task state and theme"
    )]
    fn inspector_reminder_editor(
        &self,
        task: TaskId,
        insp: &InspectorState,
        due: Option<Day>,
        repeating: bool,
        today: Day,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = Clock::now(cx);
        let round_min = |ts: Timestamp| {
            let ms = ts.as_millis();
            Timestamp::from_millis(((ms + 59_999) / 60_000) * 60_000)
        };
        let in_15m = round_min(Timestamp::from_millis(now.as_millis() + 15 * 60_000));
        let in_1h = round_min(Timestamp::from_millis(now.as_millis() + 60 * 60_000));
        let current = self.library.read(cx).task(task).and_then(Task::reminder);
        let has_reminder = current.is_some();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(if due.is_some() {
                        if repeating {
                            tr("Repeats with this task")
                        } else {
                            tr("Follows due date automatically")
                        }
                    } else {
                        tr("One-off reminder")
                    }),
            )
            .when(has_reminder, |h| {
                h.child(
                    subtle_link("reminder-clear", tr("Clear"), false, theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.set_inspector_reminder(task, None, cx)
                        })),
                )
            });

        let (quick, when_row, nudge_row): (AnyElement, AnyElement, Option<AnyElement>) = if due
            .is_some()
        {
            let due_9 = Reminder::on_due(0, 9, 0).expect("valid");
            let due_18 = Reminder::on_due(0, 18, 0).expect("valid");
            let prev_9 = Reminder::on_due(-1, 9, 0).expect("valid");
            let quick = div()
                .flex()
                .gap(px(6.))
                .child(
                    quick_pill(
                        "reminder-due-morning",
                        tr("Due · 09:00"),
                        current == Some(due_9),
                        theme,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.set_inspector_reminder(task, Some(due_9), cx);
                    })),
                )
                .child(
                    quick_pill(
                        "reminder-due-evening",
                        tr("Due · 18:00"),
                        current == Some(due_18),
                        theme,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.set_inspector_reminder(task, Some(due_18), cx);
                    })),
                )
                .child(
                    quick_pill(
                        "reminder-due-before",
                        tr("1d before"),
                        current == Some(prev_9),
                        theme,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.set_inspector_reminder(task, Some(prev_9), cx);
                    })),
                )
                .into_any_element();
            let when_row = div()
                .flex()
                .items_center()
                .justify_between()
                .child(caption(tr("When"), theme))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            step_button(
                                "reminder-offset-earlier",
                                "\u{2212}",
                                tr("Earlier day"),
                                theme,
                            )
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, _, cx| {
                                if let Some(insp) = &mut page.inspector {
                                    insp.rem_offset = (insp.rem_offset - 1).max(-30);
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            div()
                                .min_w(px(94.))
                                .text_center()
                                .text_size(px(ui::TEXT))
                                .child(offset_label(insp.rem_offset)),
                        )
                        .child(
                            step_button("reminder-offset-later", "+", tr("Later day"), theme)
                                .cursor_pointer()
                                .on_click(cx.listener(|page, _, _, cx| {
                                    if let Some(insp) = &mut page.inspector {
                                        insp.rem_offset = (insp.rem_offset + 1).min(0);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element();
            let nudges = div()
                .flex()
                .items_center()
                .justify_between()
                .pt(px(4.))
                .border_t_1()
                .border_color(theme.sheet_border)
                .child(
                    div()
                        .text_size(px(ui::TEXT_SM))
                        .text_color(theme.ink_3)
                        .child(tr("One-off reminder")),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            subtle_link("reminder-15m", tr("In 15m"), false, theme)
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.set_inspector_reminder(
                                        task,
                                        Some(Reminder::at(in_15m)),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            subtle_link("reminder-1h", tr("In 1h"), false, theme)
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.set_inspector_reminder(
                                        task,
                                        Some(Reminder::at(in_1h)),
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element();
            (quick, when_row, Some(nudges))
        } else {
            let tom_9 = crate::platform::local_to_timestamp(today.plus(1), 9, 0);
            let quick = div()
                .flex()
                .gap(px(6.))
                .child(
                    quick_pill("reminder-15m", tr("In 15 min"), false, theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.set_inspector_reminder(task, Some(Reminder::at(in_15m)), cx);
                        })),
                )
                .child(
                    quick_pill("reminder-1h", tr("In 1 hour"), false, theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.set_inspector_reminder(task, Some(Reminder::at(in_1h)), cx);
                        })),
                )
                .child(
                    quick_pill("reminder-tomorrow", tr("Tom 09:00"), false, theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.set_inspector_reminder(task, Some(Reminder::at(tom_9)), cx);
                        })),
                )
                .into_any_element();
            let when_row = div()
                .flex()
                .items_center()
                .justify_between()
                .child(caption(tr("Day"), theme))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            step_button("reminder-day-prev", "\u{2212}", tr("Previous day"), theme)
                                .cursor_pointer()
                                .on_click(cx.listener(|page, _, _, cx| {
                                    if let Some(insp) = &mut page.inspector {
                                        insp.rem_day = insp.rem_day.plus(-1);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .min_w(px(94.))
                                .text_center()
                                .text_size(px(ui::TEXT))
                                .child(dates::chip(insp.rem_day, today)),
                        )
                        .child(
                            step_button("reminder-day-next", "+", tr("Next day"), theme)
                                .cursor_pointer()
                                .on_click(cx.listener(|page, _, _, cx| {
                                    if let Some(insp) = &mut page.inspector {
                                        insp.rem_day = insp.rem_day.plus(1);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element();
            (quick, when_row, None)
        };

        let time_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(caption(tr("Time (24h)"), theme))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .relative()
                            .w(px(86.))
                            .child(insp.rem_time.clone())
                            .child(probe("reminder-time", 0)),
                    )
                    .child(
                        save_pill("reminder-save", tr("Save"), theme)
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.save_inspector_reminder(window, cx);
                            })),
                    ),
            );

        div()
            .id("reminder-menu")
            .flex()
            .flex_col()
            .gap(px(9.))
            .mt(px(4.))
            .mb(px(12.))
            .p(px(10.))
            .rounded(px(ui::R3))
            .border_1()
            .border_color(theme.line)
            .bg(theme.well_2)
            .child(header)
            .child(quick)
            .child(when_row)
            .child(time_row)
            .when(insp.rem_refused, |ed| {
                let said = tr("Use 24-hour time such as 09:30 or 18:00.");
                ed.child(
                    ui::says(div().id("reminder-refused"), said)
                        .text_size(px(ui::TEXT_SM))
                        .text_color(theme.accent)
                        .child(said),
                )
            })
            .children(nudge_row)
            .into_any_element()
    }

    fn inspector_repeat_editor(
        &self,
        task: TaskId,
        insp: &InspectorState,
        record: &Task,
        today: Day,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(refused) = record
            .repeat_refused()
            .filter(|r| !matches!(r, NoRepeat::NoDate))
        {
            let reason = refusal_text(refused);
            return div()
                .id("repeat-menu")
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .px(px(4.))
                .pb(px(12.))
                .child(
                    div()
                        .text_size(px(ui::TEXT_SM))
                        .text_color(theme.ink_3)
                        .child(probe("task-menu-repeat-off", 0))
                        .child(reason),
                )
                .into_any_element();
        }
        let undated = record.due().is_none();
        let due = record.due().unwrap_or(today);
        let repeat = record.repeat();
        let from = repeat.map_or(RepeatFrom::Due, Repeat::from);
        // The ready-made repeats as small pills, lined up with the values.
        let hover = theme.hover;
        let items = presets(due)
            .into_iter()
            .enumerate()
            .filter_map(|(k, (label, rule))| {
                let rule = rule?;
                let picked = repeat.is_some_and(|r| r.rule() == rule);
                let name = SharedString::from(format!("repeat-preset-{k}"));
                Some(
                    menu_item_id(name, label.clone(), theme)
                        .aria_selected(picked)
                        .flex_none()
                        .h(px(ui::H_SM))
                        .px(px(9.))
                        .rounded(px(ui::R4))
                        .text_size(px(ui::TEXT_SM))
                        .border_1()
                        .when(picked, |item| {
                            item.bg(theme.accent_soft)
                                .border_color(theme.ring)
                                .text_color(theme.accent_ink)
                                .font_weight(ui::SEMIBOLD)
                        })
                        .when(!picked, |item| {
                            item.border_color(theme.line_2).text_color(theme.ink_2)
                        })
                        // A long repeat, in another language, ends in an
                        // ellipsis inside the panel, whole in a tooltip.
                        .max_w_full()
                        .overflow_hidden()
                        .when(crate::i18n::current() != crate::i18n::Lang::En, |item| {
                            item.tooltip(crate::key_sheet::tooltip(label.clone(), &[]))
                        })
                        .child(probe("repeat-preset", k))
                        .child(div().min_w_0().truncate().child(label))
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.set_inspector_repeat(task, rule, from, today, cx);
                        })),
                )
            });
        let custom_on = insp.repeat_custom;
        let custom = keys::tab_stop(
            div().id("repeat-custom"),
            Role::Button,
            if custom_on {
                tr("Hide custom rule")
            } else {
                tr("Custom repeat\u{2026}")
            },
            theme,
        )
        .aria_expanded(custom_on)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(ui::H_SM))
        .px(px(9.))
        .rounded(px(ui::R4))
        .border_1()
        .border_color(if custom_on { theme.ring } else { theme.line_2 })
        .when(custom_on, |custom| custom.bg(theme.accent_soft))
        .text_size(px(ui::TEXT_SM))
        .text_color(if custom_on {
            theme.accent_ink
        } else {
            theme.ink_2
        })
        .hover(move |s| s.bg(hover))
        .child(probe("repeat-custom", 0))
        .child(tr("Custom\u{2026}"))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| {
            if let Some(insp) = &mut page.inspector {
                insp.repeat_custom = !insp.repeat_custom;
            }
            cx.notify();
        }));

        let controls = div()
            .flex()
            .items_center()
            .pl(px(102.))
            .when(repeat.is_some(), |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            subtle_link("task-menu-skip", tr("Skip next"), false, theme)
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.change(cx, |library, now| {
                                        library.skip_repeat(task, today, now)
                                    });
                                })),
                        )
                        .child(
                            subtle_link("task-menu-end", tr("End"), false, theme)
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.change(cx, |library, now| library.end_repeat(task, now));
                                })),
                        ),
                )
            });

        div()
            .id("repeat-menu")
            .flex()
            .flex_col()
            .gap(px(4.))
            .mt(px(4.))
            .mb(px(12.))
            .p(px(10.))
            .rounded(px(ui::R3))
            .border_1()
            .border_color(theme.line)
            .bg(theme.well_2)
            .when(undated, |ed| {
                ed.child(
                    div()
                        .pl(px(92.))
                        .pb(px(2.))
                        .text_size(px(ui::TEXT_SM))
                        .text_color(theme.ink_3)
                        .child(tr(
                            "Picking a schedule sets the first due date automatically.",
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .pl(px(102.))
                    .children(items)
                    .child(custom),
            )
            .child(controls)
            .when(insp.repeat_custom, |ed| {
                ed.child(self.custom_repeat(task, insp.repeat_draft, due, today, theme, cx))
            })
            .into_any_element()
    }

    fn custom_repeat(
        &self,
        task: TaskId,
        draft: Draft,
        due: Day,
        today: Day,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let every = div()
            .flex()
            .items_center()
            .justify_between()
            .child(caption(tr("Every"), theme))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        step_button("repeat-every-less", "\u{2212}", tr("Fewer"), theme)
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.edit_inspector_repeat(cx, |d| {
                                    d.every = d.every.saturating_sub(1).max(1)
                                });
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(28.))
                            .text_center()
                            .text_size(px(ui::TEXT))
                            .child(draft.every.to_string()),
                    )
                    .child(
                        step_button("repeat-every-more", "+", tr("More"), theme)
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.edit_inspector_repeat(cx, |d| {
                                    d.every = (d.every + 1).min(MOST_EVERY)
                                });
                            })),
                    ),
            );
        let units = div()
            .flex()
            .gap(px(4.))
            .children(DraftUnit::ALL.into_iter().enumerate().map(|(k, unit)| {
                let name = SharedString::from(format!("repeat-unit-{k}"));
                choice(name, unit.label(draft.every), draft.unit == unit, theme)
                    .flex_1()
                    .child(probe("repeat-unit", k))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_inspector_repeat(cx, |d| d.unit = unit);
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
                    caption(
                        trf!("On {date}", date = dates::day_month(date, month)),
                        theme,
                    )
                    .into_any_element(),
                )
            }
        };
        let from = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(caption(tr("Count from"), theme))
            .child(
                div().flex().gap(px(4.)).children(
                    [
                        (RepeatFrom::Due, tr("The due date")),
                        (RepeatFrom::Finish, tr("When I finish")),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(k, (from, label))| {
                        let name = SharedString::from(format!("repeat-from-{k}"));
                        choice(name, label, draft.from == from, theme)
                            .flex_1()
                            .child(probe("repeat-from", k))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.edit_inspector_repeat(cx, |d| d.from = from);
                            }))
                    }),
                ),
            );
        let save = save_pill("repeat-save", tr("Save repeat"), theme)
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| {
                if let Some(rule) = draft.rule(due) {
                    page.set_inspector_repeat(task, rule, draft.from, today, cx);
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(6.))
            .child(every)
            .child(units)
            .children(on)
            .child(from)
            .child(div().flex().justify_end().child(save))
            .into_any_element()
    }

    fn weekday_choices(&self, draft: Draft, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .gap(px(3.))
            .children(Weekday::ALL.into_iter().map(|day| {
                let k = day.index();
                let name = SharedString::from(format!("repeat-weekday-{k}"));
                choice(
                    name,
                    dates::weekday_initial(k),
                    draft.weekdays.has(day),
                    theme,
                )
                .flex_1()
                .px(px(0.))
                .child(probe("repeat-weekday", k))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.edit_inspector_repeat(cx, |d| {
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

    fn month_day_choices(&self, draft: Draft, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let date = match draft.month_day {
            MonthDay::On(date) => date,
            MonthDay::Last => LAST_DATE,
        };
        let last = draft.month_day == MonthDay::Last;
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .child(caption(tr("On day"), theme))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        step_button("repeat-day-less", "\u{2212}", tr("An earlier day"), theme)
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.edit_inspector_repeat(cx, |d| {
                                    d.month_day = MonthDay::On(date.saturating_sub(1).max(1));
                                });
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(24.))
                            .text_center()
                            .when(last, |text| text.text_color(theme.ink_3))
                            .child(date.to_string()),
                    )
                    .child(
                        step_button("repeat-day-more", "+", tr("A later day"), theme)
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.edit_inspector_repeat(cx, |d| {
                                    d.month_day = MonthDay::On((date + 1).min(LAST_DATE));
                                });
                            })),
                    )
                    .child(
                        choice("repeat-last-day".into(), tr("Last"), last, theme)
                            .child(probe("repeat-last-day", 0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.edit_inspector_repeat(cx, |d| {
                                    d.month_day = match last {
                                        true => MonthDay::On(date),
                                        false => MonthDay::Last,
                                    };
                                });
                            })),
                    ),
            )
            .into_any_element()
    }

    fn inspector_estimate_editor(
        &self,
        task: TaskId,
        insp: &InspectorState,
        has_estimate: bool,
        worked_ms: i64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.library.read(cx).task(task).and_then(Task::estimate);
        let quick_est = |id: &'static str, label: &'static str, mins: u32| {
            let est = Estimate::from_minutes(mins);
            quick_pill(id, label, current == est, theme)
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.change(cx, |library, now| library.set_estimate(task, est, now));
                    if let Some(insp) = &mut page.inspector {
                        insp.estimate_refused = false;
                        insp.estimate_field
                            .update(cx, |f, cx| f.set_text(label, cx));
                    }
                }))
        };
        let refused = insp
            .estimate_refused
            .then(|| tr("Type a time such as 30m, 1h 15m, or 2h."));
        let worked_note = if worked_ms > 0 {
            trf!("{time} worked on this task", time = minutes(worked_ms))
        } else {
            tr("Type e.g. 25m, 1h 15m, or 2h").into()
        };
        div()
            .id("estimate-menu")
            .flex()
            .flex_col()
            .gap(px(9.))
            .mt(px(4.))
            .mb(px(12.))
            .p(px(10.))
            .rounded(px(ui::R3))
            .border_1()
            .border_color(theme.line)
            .bg(theme.well_2)
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(quick_est("estimate-15m", "15m", 15))
                    .child(quick_est("estimate-30m", "30m", 30))
                    .child(quick_est("estimate-1h", "1h", 60)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .child(insp.estimate_field.clone())
                            .child(probe("estimate-field", 0)),
                    )
                    .child(
                        save_pill("estimate-save", tr("Save"), theme)
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.save_inspector_estimate(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(ui::TEXT_SM))
                            .text_color(match refused {
                                Some(_) => theme.accent,
                                None => theme.ink_3,
                            })
                            .child(probe("estimate-note", usize::from(refused.is_some())))
                            .child(match refused {
                                Some(said) => ui::says(div().id("estimate-refused"), said)
                                    .child(said)
                                    .into_any_element(),
                                None => worked_note.into_any_element(),
                            }),
                    )
                    .when(has_estimate, |row| {
                        row.child(
                            subtle_link("estimate-clear", tr("Clear"), false, theme)
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.change(cx, |library, now| {
                                        library.set_estimate(task, None, now)
                                    });
                                    if let Some(insp) = &mut page.inspector {
                                        insp.estimate_refused = false;
                                        insp.estimate_field.update(cx, |f, cx| f.set_text("", cx));
                                    }
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// The first day on or after `start` that satisfies `rule`, so choosing a
/// repeat rule aligns the task's due date instead of contradicting it.
fn first_matching_day(rule: Rule, start: Day) -> Day {
    match rule.unit() {
        Unit::Days => start,
        Unit::Weeks(days) => (0..7)
            .map(|offset| start.plus(offset))
            .find(|day| days.has(day.weekday()))
            .unwrap_or(start),
        Unit::Months(on) => {
            let (year, month, _) = start.civil();
            let pick = |y, m| {
                let last = (28..=31)
                    .rev()
                    .find(|&d| Day::from_civil(y, m, d).is_some())
                    .unwrap_or(28);
                let d = match on {
                    MonthDay::On(day) => u32::from(day).min(last),
                    MonthDay::Last => last,
                };
                Day::from_civil(y, m, d)
            };
            if let Some(candidate) = pick(year, month)
                && candidate >= start
            {
                return candidate;
            }
            let (ny, nm) = dates::step_month((year, month), 1);
            pick(ny, nm).unwrap_or(start)
        }
        Unit::Years { month, day } => {
            let year = start.civil().0;
            let pick = |y| {
                let last = (28..=31)
                    .rev()
                    .find(|&d| Day::from_civil(y, u32::from(month), d).is_some())
                    .unwrap_or(28);
                Day::from_civil(y, u32::from(month), u32::from(day).min(last))
            };
            if let Some(candidate) = pick(year)
                && candidate >= start
            {
                return candidate;
            }
            pick(year + 1).unwrap_or(start)
        }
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

    #[test]
    fn parse_hhmm_accepts_24h_times_and_refuses_bad_input() {
        assert_eq!(parse_hhmm("9:30"), Some((9, 30)));
        assert_eq!(parse_hhmm("09:05"), Some((9, 5)));
        assert_eq!(parse_hhmm("23:59"), Some((23, 59)));
        assert_eq!(parse_hhmm("0:00"), Some((0, 0)));
        assert_eq!(parse_hhmm("18"), Some((18, 0)));
        assert_eq!(parse_hhmm(""), None);
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:60"), None);
        assert_eq!(parse_hhmm("abc"), None);
    }

    #[test]
    fn first_matching_day_aligns_due_date_to_repeat_rule() {
        // 2026-11-22 is a Sunday.
        let sun = d(2026, 11, 22);
        let mon = d(2026, 11, 23);
        let tue = d(2026, 11, 24);
        assert_eq!(
            first_matching_day(Rule::new(1, Unit::Days).unwrap(), sun),
            sun
        );
        assert_eq!(
            first_matching_day(Rule::new(1, Unit::Weeks(Weekdays::WORK)).unwrap(), sun),
            mon
        );
        assert_eq!(
            first_matching_day(Rule::new(1, Unit::Weeks(Weekdays::WORK)).unwrap(), mon),
            mon
        );
        assert_eq!(
            first_matching_day(
                Rule::new(1, Unit::Weeks(Weekdays::of(Weekday::Tuesday))).unwrap(),
                sun
            ),
            tue
        );
        assert_eq!(
            first_matching_day(Rule::new(1, Unit::Months(MonthDay::On(15))).unwrap(), sun),
            d(2026, 12, 15)
        );
        assert_eq!(
            first_matching_day(Rule::new(1, Unit::Months(MonthDay::On(25))).unwrap(), sun),
            d(2026, 11, 25)
        );
        assert_eq!(
            first_matching_day(Rule::new(1, Unit::Months(MonthDay::Last)).unwrap(), sun),
            d(2026, 11, 30)
        );
    }
}
