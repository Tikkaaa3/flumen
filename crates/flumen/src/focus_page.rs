//! The Focus page: the timer's time, its mode, its buttons, what the
//! session works on, the settings behind the gear, and the history of
//! sessions by day.

use crate::i18n::{tr, trc, tx};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::Instant;

use flumen_model::{
    Day, Ending, FocusSession, Mode, Page, Phase, Prefs, SessionId, SpaceId, TaskId, Timestamp,
};
use gpui::{
    Action, Anchor, AnyElement, App, Bounds, Context, Entity, FocusHandle, Focusable, Pixels, Role,
    ScrollHandle, SharedString, Stateful, Toggled, Window, canvas, div, prelude::*, px,
};

use crate::clock::Clock;
use crate::editor::icons;
use crate::keys;
use crate::looks::{self, Look};
use crate::motion::{self, Tween};
use crate::picker::{self, Dismissed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{self, KeyBinding, LocalTime};
use crate::replay::{self, probe};
use crate::report::{
    FaceSnapshot, FocusLayout, FocusReport, HistoryDayLine, HistoryRowLine, HistorySnapshot,
};
use crate::shell::AppLibrary;
use crate::tasks::{Chip, Dismiss, chip_frame, dates, space_chip, space_chip_in};
use crate::theme::Theme;
use crate::ticker::{Face, FaceState, Ticker, mode_key, state_key, task_titles, timer_verb};
use crate::ui;

const CONTEXT: &str = "Focus";

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some(CONTEXT))]);
}

/// Chip probes are numbered ten per history row.
const CHIPS_PER_ROW: usize = 10;
/// How far the buttons beside a countdown move its time.
const COUNTDOWN_STEP_MS: i64 = 60_000;
/// How many sessions the history draws before **Show older sessions**.
const HISTORY_PAGE: usize = 100;

/// The History line at the foot of the page, under the card.
const HISTORY_LINE_H: f32 = 44.;

/// A note's icon in a picker, by its kind.
fn note_glyph(layout: flumen_model::Layout) -> icons::Glyph {
    use crate::editor::icons::menu;
    match layout {
        flumen_model::Layout::Canvas => menu::CANVAS,
        flumen_model::Layout::Pdf => menu::FILE,
        flumen_model::Layout::Pages => menu::NOTE,
    }
}

enum Popup {
    Task(Entity<Picker>),
    Spaces(Entity<Picker>),
    /// Every Space chip of a history session.
    Chips(SessionId),
}

/// Where a frame put the card and the History line, in the window.
#[derive(Clone, Copy, Default)]
struct Placed {
    card: Option<Bounds<Pixels>>,
    line: Option<Bounds<Pixels>>,
}

/// An element that notes its parent's bounds as it lays out, for the
/// report of the page's layout.
fn note_bounds(
    placed: &Rc<Cell<Placed>>,
    set: fn(&mut Placed, Bounds<Pixels>),
) -> impl IntoElement {
    let placed = placed.clone();
    canvas(
        move |bounds, _, _| {
            let mut now = placed.get();
            set(&mut now, bounds);
            placed.set(now);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Filter for the Focus History timeline.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum HistoryFilter {
    #[default]
    All,
    Mode(Mode),
}

impl HistoryFilter {
    const ALL: [HistoryFilter; 4] = [
        HistoryFilter::All,
        HistoryFilter::Mode(Mode::Pomodoro),
        HistoryFilter::Mode(Mode::Stopwatch),
        HistoryFilter::Mode(Mode::Countdown),
    ];

    fn label(self) -> &'static str {
        match self {
            HistoryFilter::All => tr("All"),
            HistoryFilter::Mode(mode) => mode_label(mode),
        }
    }

    fn key(self) -> &'static str {
        match self {
            HistoryFilter::All => "history-filter-all",
            HistoryFilter::Mode(Mode::Pomodoro) => "history-filter-pomodoro",
            HistoryFilter::Mode(Mode::Stopwatch) => "history-filter-stopwatch",
            HistoryFilter::Mode(Mode::Countdown) => "history-filter-countdown",
        }
    }

    fn matches(self, mode: Mode) -> bool {
        match self {
            HistoryFilter::All => true,
            HistoryFilter::Mode(wanted) => wanted == mode,
        }
    }
}

/// One finished session shown inside a day card in Focus History.
struct HistorySession {
    /// Its index among all sessions, for its probes.
    nth: usize,
    id: SessionId,
    time: String,
    range: String,
    /// Its day, such as "Dec 14".
    date: String,
    focused: String,
    /// How long it ran, such as "1 sec" or "25 min".
    length: String,
    mode: Mode,
    task: Option<SharedString>,
    chips: Vec<Chip>,
}

/// One local day's grouped sessions in Focus History.
struct HistoryDay {
    sessions: Vec<HistorySession>,
}

/// At-a-glance summary stats across the full Focus History.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct HistoryStats {
    total_sessions: usize,
    today_ms: i64,
    today_sessions: usize,
    week_ms: i64,
    week_sessions: usize,
    streak_days: usize,
    best_streak: usize,
    /// Last 7 local calendar days (oldest -> today): (day, focused_ms, count).
    last_7_days: Vec<(Day, i64, usize)>,
}

pub struct FocusPage {
    pub(crate) quiet_view: bool,
    library: Entity<AppLibrary>,
    focus: FocusHandle,
    /// Around the settings menu, which takes the keys as it opens, so
    /// `Tab` and the arrows go on to its first item.
    popup_keys: FocusHandle,
    popup: Option<Popup>,
    /// The history days as the last render read them, grouped by local day.
    history: Vec<HistoryDay>,
    /// At-a-glance metrics computed across the full unfiltered history.
    history_stats: HistoryStats,
    /// Active mode filter for the history list.
    history_filter: HistoryFilter,
    /// Today's line at the foot of the card, such as "Today: 1 h 20 min
    /// in 3 sessions".
    today_line: String,
    /// How many sessions the history draws, a page more each time **Show
    /// older sessions** is pressed.
    history_shown: usize,
    /// Whether the history holds more sessions than it draws.
    history_more: bool,
    /// The history page, which the History line opens in place of the timer.
    history_open: bool,
    /// The history page's scroll.
    scroll: ScrollHandle,
    /// Where the last frame put the card and the History line, for
    /// `--report-focus`.
    placed: Rc<Cell<Placed>>,
    /// Whether the window showed this page when the library last changed.
    shown: bool,
    /// One handle per session, around its chips, so the list can scroll
    /// to the one the keys reach.
    session_keys: HashMap<SessionId, FocusHandle>,
    /// What had the keys when the last frame was built, so the history
    /// scrolls to a session only as the keys move into it.
    focused: Option<FocusHandle>,
    /// Smoothly tweens the timer progress fill across ticks and state changes.
    progress_tween: Tween,
    /// Smoothly blends the timer status highlight between idle/paused (`0.0`)
    /// and running/waiting (`1.0`).
    active_tween: Tween,
    /// Set on mount and when returning to `Page::Focus` so the initial frame
    /// snaps to the live timer state instead of sweeping from an old value.
    snap_tweens: bool,
}

/// One setting the gear's menu steps through.
#[derive(Clone, Copy)]
enum Setting {
    Focus,
    ShortBreak,
    LongBreak,
    LongEvery,
    Countdown,
}

impl Setting {
    const ALL: [Setting; 5] = [
        Setting::Focus,
        Setting::ShortBreak,
        Setting::LongBreak,
        Setting::LongEvery,
        Setting::Countdown,
    ];

    fn label(self) -> &'static str {
        match self {
            Setting::Focus => tr("Focus"),
            Setting::ShortBreak => tr("Short break"),
            Setting::LongBreak => tr("Long break"),
            Setting::LongEvery => tr("Long break every"),
            Setting::Countdown => tr("Countdown"),
        }
    }

    /// The probes of its minus and plus buttons.
    fn probes(self) -> (&'static str, &'static str) {
        match self {
            Setting::Focus => ("pref-focus-less", "pref-focus-more"),
            Setting::ShortBreak => ("pref-short-less", "pref-short-more"),
            Setting::LongBreak => ("pref-long-less", "pref-long-more"),
            Setting::LongEvery => ("pref-every-less", "pref-every-more"),
            Setting::Countdown => ("pref-countdown-less", "pref-countdown-more"),
        }
    }

    fn value(self, prefs: &Prefs) -> u16 {
        match self {
            Setting::Focus => prefs.focus_min(),
            Setting::ShortBreak => prefs.short_break_min(),
            Setting::LongBreak => prefs.long_break_min(),
            Setting::LongEvery => u16::from(prefs.long_every()),
            Setting::Countdown => prefs.countdown_min(),
        }
    }

    fn unit(self, value: u16) -> String {
        match self {
            Setting::LongEvery => trn!("{count} interval", "{count} intervals", value),
            _ => trf!("{minutes} min", minutes = value),
        }
    }

    /// The value one step up or down: a minute at a time to 10, then
    /// five, and one interval at a time, within the setting's range.
    fn step(self, value: u16, up: bool) -> u16 {
        let (range, by_five): (RangeInclusive<u16>, bool) = match self {
            Setting::LongEvery => (
                u16::from(*Prefs::LONG_EVERY.start())..=u16::from(*Prefs::LONG_EVERY.end()),
                false,
            ),
            Setting::Countdown => (Prefs::COUNTDOWN_MINUTES, true),
            _ => (Prefs::INTERVAL_MINUTES, true),
        };
        let next = if up {
            if by_five && value >= 10 {
                (value / 5 + 1) * 5
            } else {
                value + 1
            }
        } else if by_five && value > 10 {
            (value - 1) / 5 * 5
        } else {
            value.saturating_sub(1)
        };
        next.clamp(*range.start(), *range.end())
    }

    /// `prefs` with this setting at `value`.
    fn set(self, prefs: &Prefs, value: u16) -> Option<Prefs> {
        let mut values = [
            prefs.focus_min(),
            prefs.short_break_min(),
            prefs.long_break_min(),
            u16::from(prefs.long_every()),
            prefs.countdown_min(),
        ];
        values[self as usize] = value;
        prefs.with_lengths(
            values[0],
            values[1],
            values[2],
            u8::try_from(values[3]).ok()?,
            values[4],
        )
    }
}

/// Focused time as a person reads it: `25 min`, `1 h 5 min`, or `<1 min`.
pub fn minutes(ms: i64) -> String {
    if ms < 30_000 {
        return tr("<1 min").into();
    }
    let total = (ms + 30_000) / 60_000;
    match (total / 60, total % 60) {
        (0, m) => trf!("{minutes} min", minutes = m),
        (h, 0) => trf!("{hours} h", hours = h),
        (h, m) => trf!("{hours} h {minutes} min", hours = h, minutes = m),
    }
}

/// How long a session or a day ran, as the history page says it: "0 min",
/// "12 sec" under a minute, else as `minutes` does.
fn span(ms: i64) -> String {
    match ms {
        ..=0 => tr("0 min").into(),
        1..60_000 => trf!("{seconds} sec", seconds = (ms / 1000).max(1)),
        _ => minutes(ms),
    }
}

/// A day's line in the history: its focused time and how many sessions,
/// such as `1 h 20 min in 3 sessions`.
fn day_total(ms: i64, sessions: usize) -> String {
    trn!(
        "{time} in {count} session",
        "{time} in {count} sessions",
        sessions,
        time = minutes(ms)
    )
}

/// Local time range of a finished session (`14:05 – 14:30`, or `14:05` when
/// it ended in the same minute or has no end timestamp).
fn session_time_range(start: LocalTime, end: Option<LocalTime>) -> String {
    let start_str = format!("{:02}:{:02}", start.hour, start.minute);
    match end {
        Some(end) if end.hour != start.hour || end.minute != start.minute => {
            format!("{start_str} \u{2013} {:02}:{:02}", end.hour, end.minute)
        }
        _ => start_str,
    }
}

/// Computes at-a-glance Focus History stats (today, last 7 days, current and
/// best consecutive-day streaks, and 7-day chart buckets) from day totals.
/// `day_totals` is expected newest-first (as `by_day` produces).
fn compute_stats(day_totals: &[(Day, i64, usize)], today: Day) -> HistoryStats {
    let mut by_calendar_day: HashMap<Day, (i64, usize)> = HashMap::new();
    let mut total_sessions = 0usize;
    for &(day, ms, count) in day_totals {
        if count > 0 {
            let entry = by_calendar_day.entry(day).or_insert((0, 0));
            entry.0 += ms;
            entry.1 += count;
            total_sessions += count;
        }
    }
    let (today_ms, today_sessions) = by_calendar_day.get(&today).copied().unwrap_or((0, 0));
    let mut last_7_days = Vec::with_capacity(7);
    let mut week_ms = 0i64;
    let mut week_sessions = 0usize;
    for offset in -6..=0 {
        let day = today.plus(offset);
        let (ms, count) = by_calendar_day.get(&day).copied().unwrap_or((0, 0));
        week_ms += ms;
        week_sessions += count;
        last_7_days.push((day, ms, count));
    }

    // Current streak: consecutive active days ending today, or yesterday if
    // the user hasn't finished a session yet today.
    let anchor = if by_calendar_day.contains_key(&today) {
        Some(today)
    } else if by_calendar_day.contains_key(&today.plus(-1)) {
        Some(today.plus(-1))
    } else {
        None
    };
    let mut streak_days = 0usize;
    if let Some(mut cursor) = anchor {
        while by_calendar_day.contains_key(&cursor) {
            streak_days += 1;
            cursor = cursor.plus(-1);
        }
    }

    // Best streak across all recorded days.
    let mut active_days: Vec<Day> = by_calendar_day.keys().copied().collect();
    active_days.sort();
    let mut best_streak = 0usize;
    let mut run = 0usize;
    let mut prev: Option<Day> = None;
    for day in active_days {
        if prev.is_some_and(|p| p.plus(1) == day) {
            run += 1;
        } else {
            run = 1;
        }
        best_streak = best_streak.max(run);
        prev = Some(day);
    }

    HistoryStats {
        total_sessions,
        today_ms,
        today_sessions,
        week_ms,
        week_sessions,
        streak_days,
        best_streak,
        last_7_days,
    }
}

/// The History line at the foot of the Focus page, from today's focused
/// time and sessions, if any.
fn today_summary(today: Option<(i64, usize)>) -> String {
    match today {
        Some((ms, sessions)) if sessions > 0 => {
            trf!("Today: {total}", total = day_total(ms, sessions))
        }
        _ => tr("Today: no sessions yet").into(),
    }
}

/// Today at a glance on the History line, such as `Today 1 h 20 min · 3
/// sessions`.
fn today_glance(stats: &HistoryStats) -> String {
    trn!(
        "Today \u{b7} {time} \u{b7} {count} session",
        "Today \u{b7} {time} \u{b7} {count} sessions",
        stats.today_sessions,
        time = span(stats.today_ms)
    )
}

pub fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Pomodoro => tr("Pomodoro"),
        Mode::Stopwatch => tr("Stopwatch"),
        Mode::Countdown => tr("Countdown"),
    }
}

/// A timer button's action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verb {
    Start,
    Pause,
    Resume,
    StartNext,
    Stop,
    Reset,
}

impl Verb {
    /// Runs the verb on the timer at the clock's time.
    pub fn run(self, library: &Entity<AppLibrary>, cx: &mut App) {
        match self {
            Verb::Start => timer_verb(library, "start", cx, |l, now| l.start_timer(now)),
            Verb::Pause => timer_verb(library, "pause", cx, |l, now| l.pause_timer(now)),
            Verb::Resume => timer_verb(library, "resume", cx, |l, now| l.resume_timer(now)),
            Verb::StartNext => timer_verb(library, "next", cx, |l, now| l.start_next(now)),
            Verb::Stop => timer_verb(library, "stop", cx, |l, now| l.stop_timer(now)),
            Verb::Reset => timer_verb(library, "reset", cx, |l, now| l.reset_timer(now)),
        }
    }

    fn probe(self) -> &'static str {
        match self {
            Verb::Start => "focus-start",
            Verb::Pause => "focus-pause",
            Verb::Resume => "focus-resume",
            Verb::StartNext => "focus-next",
            Verb::Stop => "focus-stop",
            Verb::Reset => "focus-reset",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Control {
    pub verb: Verb,
    pub label: &'static str,
    /// Drawn as the filled button rather than the outlined one.
    pub primary: bool,
}

const fn control(verb: Verb, label: &'static str, primary: bool) -> Control {
    Control {
        verb,
        label,
        primary,
    }
}

const STOP: Control = control(Verb::Stop, tx("End session"), false);
const RESET: Control = control(Verb::Reset, tx("Reset"), false);
const IDLE: [Control; 1] = [control(Verb::Start, tx("Start"), true)];
const FINISHED: [Control; 1] = [control(Verb::Stop, tx("End session"), true)];
const RUNNING: [Control; 3] = [control(Verb::Pause, tx("Pause"), false), STOP, RESET];
const PAUSED: [Control; 3] = [control(Verb::Resume, tx("Resume"), true), STOP, RESET];
const WAITING_FOCUS: [Control; 3] = [
    control(Verb::StartNext, tx("Start focus"), true),
    STOP,
    RESET,
];
const WAITING_BREAK: [Control; 3] = [
    control(Verb::StartNext, tx("Start break"), true),
    STOP,
    RESET,
];

/// The timer's buttons for a face, in order.
pub fn timer_controls(face: &Face) -> &'static [Control] {
    match (face.state, face.phase) {
        (FaceState::Idle, _) => &IDLE,
        (FaceState::Running, _) => &RUNNING,
        (FaceState::Paused, _) => &PAUSED,
        (FaceState::Waiting, Some(Phase::Focus)) => &WAITING_FOCUS,
        (FaceState::Waiting, _) => &WAITING_BREAK,
        (FaceState::Finished, _) => &FINISHED,
    }
}

/// A day's sessions with the local time each started.
type DaySessions<'a> = (Day, Vec<(LocalTime, &'a FocusSession)>);

/// Ended sessions, newest first, under the local day each started on.
fn by_day(
    sessions: Vec<&FocusSession>,
    local: impl Fn(Timestamp) -> LocalTime,
) -> Vec<DaySessions<'_>> {
    let mut days: Vec<DaySessions> = vec![];
    for session in sessions {
        let at = local(session.started_at());
        match days.last_mut() {
            Some((day, list)) if *day == at.day => list.push((at, session)),
            _ => days.push((at.day, vec![(at, session)])),
        }
    }
    days
}

impl FocusPage {
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: &Entity<Ticker>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(ticker, |_, _, cx| cx.notify()).detach();
        if let Some(calendars) = crate::calendars::get(cx) {
            cx.observe(&calendars, |_, _, cx| cx.notify()).detach();
        }
        cx.observe(&library, |page, library, cx| {
            let shown = library.read(cx).ui().page() == Page::Focus;
            if !shown {
                page.popup = None;
            } else if !page.shown {
                // Back on the page, the card shows again, not the history
                // page, and timer tweens snap to live state.
                page.history_open = false;
                page.scroll.set_offset(gpui::point(px(0.), px(0.)));
                page.snap_tweens = true;
            }
            page.shown = shown;
            cx.notify()
        })
        .detach();
        let shown = library.read(cx).ui().page() == Page::Focus;
        FocusPage {
            library,
            focus: cx.focus_handle(),
            quiet_view: false,
            popup_keys: cx.focus_handle(),
            popup: None,
            history: vec![],
            history_stats: HistoryStats::default(),
            history_filter: HistoryFilter::All,
            today_line: String::new(),
            history_shown: HISTORY_PAGE,
            history_more: false,
            history_open: false,
            scroll: ScrollHandle::new(),
            placed: Rc::default(),
            shown,
            session_keys: HashMap::new(),
            focused: None,
            progress_tween: Tween::still(0.),
            active_tween: Tween::still(0.),
            snap_tweens: true,
        }
    }

    fn verb(
        &mut self,
        verb: &'static str,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut AppLibrary, Timestamp) -> flumen_model::Chime,
    ) {
        timer_verb(&self.library, verb, cx, act);
    }

    /// A session that restricts its notes starts on the first of them.
    fn show_session_note(&mut self, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            let timer = library.timer();
            let first = timer.run().filter(|run| run.restricted()).and_then(|_| {
                timer
                    .picks()
                    .spaces()
                    .iter()
                    .copied()
                    .find(|id| library.space(*id).is_some_and(|space| space.is_active()))
            });
            if let Some(note) = first {
                library.open_space(note, now);
                cx.notify();
            }
        });
    }

    fn set_spaces(&mut self, spaces: BTreeSet<SpaceId>, cx: &mut Context<Self>) {
        self.verb("pick", cx, |library, now| {
            let tasks = library.timer().picks().tasks().clone();
            library.set_picks(tasks, spaces, now)
        });
    }

    fn unpick_space(&mut self, space: SpaceId, cx: &mut Context<Self>) {
        self.verb("pick", cx, |library, now| library.unpick_space(space, now));
    }

    fn pick_task(&mut self, task: TaskId, picked: bool, cx: &mut Context<Self>) {
        self.verb("pick", cx, |library, now| match picked {
            true => library.unpick_task(task, now),
            false => library.pick_task(task, now),
        });
    }

    /// Choose a task's pick: the session works on that one task, and the
    /// notes picked stay as they were, so its linked note is no second chip.
    fn choose_task(&mut self, task: TaskId, cx: &mut Context<Self>) {
        self.verb("pick", cx, |library, now| {
            let spaces = library.timer().picks().spaces().clone();
            library.set_picks(BTreeSet::from([task]), spaces, now)
        });
    }

    fn open_task_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                tr("Find a task"),
                tr("No open task matches."),
                ("task-picker-field", "task-picker-item"),
                move |query, cx| {
                    let library = library.read(cx);
                    let picked = library.timer().picks().tasks();
                    // The list's tasks and the board's cards, each card
                    // named with its column.
                    library
                        .pick_tasks(query)
                        .into_iter()
                        .map(|task| PickRow {
                            key: PickKey::Task(task.id()),
                            title: task.display_title().trim().to_owned().into(),
                            detail: crate::tasks::card_detail(task, library),
                            checked: picked.contains(&task.id()),
                        })
                        .collect::<Vec<_>>()
                },
                window,
                cx,
            )
            .in_dialog("", cx)
        });
        cx.subscribe_in(&picker, window, |page, _, picked: &Picked, window, cx| {
            if let PickKey::Task(task) = picked.key {
                match picked.checked {
                    true => page.pick_task(task, true, cx),
                    false => page.choose_task(task, cx),
                }
                page.close_popup(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
            page.close_popup(window, cx);
        })
        .detach();
        self.popup = Some(Popup::Task(picker));
        cx.notify();
    }

    fn open_space_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.clone();
        let kinds = self.library.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                tr("Find a note"),
                tr("No note matches."),
                ("picker-field", "picker-item"),
                move |query, cx| {
                    let library = library.read(cx);
                    let picked = library.timer().picks().spaces();
                    picker::space_rows(library, query, |space| picked.contains(&space), cx)
                },
                window,
                cx,
            )
            .in_dialog("", cx)
            .with_icons(move |key, cx| match key {
                PickKey::Space(id) => kinds
                    .read(cx)
                    .space(id)
                    .map(|space| note_glyph(space.layout())),
                _ => None,
            })
        });
        cx.subscribe_in(&picker, window, |page, _, picked: &Picked, window, cx| {
            if let PickKey::Space(space) = picked.key {
                let mut spaces = page.library.read(cx).timer().picks().spaces().clone();
                if picked.checked {
                    spaces.remove(&space);
                } else {
                    spaces.insert(space);
                }
                page.set_spaces(spaces, cx);
                page.close_popup(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
            page.close_popup(window, cx);
        })
        .detach();
        self.popup = Some(Popup::Spaces(picker));
        cx.notify();
    }

    fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The open dialog, centred over the page as the design opens Timer
    /// settings, Choose a task and Choose a note.
    fn dialog(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, probe_name, title, body) = match &self.popup {
            Some(Popup::Task(picker)) => (
                "task-picker-dialog",
                "task-picker",
                tr("Choose a task"),
                picker.clone().into_any_element(),
            ),
            Some(Popup::Spaces(picker)) => (
                "space-picker-dialog",
                "space-picker",
                tr("Choose a note"),
                picker.clone().into_any_element(),
            ),
            _ => return None,
        };
        Some(crate::context_menu::dialog(
            id,
            probe_name,
            title,
            body,
            theme,
            window,
            cx,
            |page, window, cx| page.close_popup(window, cx),
        ))
    }

    /// The card's top: the mode switch, centred, with the gear and its
    /// panel and the Quiet view button in the top-right corner. The gear
    /// comes first, so `Tab` reaches it before the modes, as it did when it
    /// sat in the page's header. Quiet view keeps only its own button.
    fn card_top(
        &self,
        mode: Option<Mode>,
        idle: bool,
        quiet: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The timer's settings are one set, in Settings under Focus timer,
        // where they have room: the gear opens them there.
        let gear = (!quiet).then(|| {
            div().relative().child(
                ui::icon_button(
                    "focus-gear",
                    icons::GEAR,
                    tr("Timer settings"),
                    ui::H,
                    ui::Lit::Off,
                    theme,
                )
                .tooltip(crate::key_sheet::tooltip(tr("Timer settings"), &[]))
                .child(probe("focus-gear", 0))
                .on_click(cx.listener(|page, _, window, cx| {
                    page.popup = None;
                    window.dispatch_action(Box::new(crate::palette::OpenTimerSettings), cx);
                    cx.notify();
                })),
            )
        });
        // Its own element in each view, so the tooltip shown as it is
        // clicked goes, and the next hover reads Exit quiet view.
        let (expand_id, name) = match quiet {
            true => ("quiet-focus-exit", tr("Exit quiet view")),
            false => ("quiet-focus-enter", tr("Quiet view")),
        };
        let expand = ui::icon_button(expand_id, icons::EXPAND, name, ui::H, ui::Lit::Off, theme)
            .tooltip(crate::key_sheet::tooltip(name, &[]))
            .child(probe("quiet-focus", 0))
            .on_click(cx.listener(|page, _, window, cx| {
                page.quiet_view = !page.quiet_view;
                page.scroll.set_offset(gpui::point(px(0.), px(0.)));
                page.close_popup(window, cx);
            }));
        let corner = div()
            .absolute()
            .top(px(0.))
            .right(px(12.))
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .children(gear)
            .child(expand);
        // The modes as the design's segments; they change only while the
        // timer is idle.
        let modes: Vec<_> = Mode::ALL
            .into_iter()
            .enumerate()
            .map(|(k, each)| {
                let selected = Some(each) == mode;
                ui::segment(
                    keys::tab_stop(
                        div().id(SharedString::from(format!("mode-{}", mode_key(each)))),
                        Role::Tab,
                        mode_label(each),
                        theme,
                    )
                    .aria_selected(selected),
                    selected,
                    idle,
                    theme,
                )
                .child(probe("focus-mode", k))
                .child(mode_label(each))
                .when(idle, |tab| {
                    // The picked mode's tab takes it back, so no mode is picked.
                    tab.cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.verb("mode", cx, |library, now| match selected {
                                true => library.clear_timer_mode(now),
                                false => library.set_timer_mode(each, now),
                            })
                        }))
                })
            })
            .collect();
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(60.))
            .child(corner)
            .when(!quiet, |top| {
                top.child(ui::segments("focus-modes", tr("Timer mode"), theme).children(modes))
            })
            .into_any_element()
    }

    /// The status line, the time with its `âˆ’1` and `+1` buttons, the
    /// progress bar, and the controls. `digits` is the time's size, which
    /// shrinks in a short window so the card still fits.
    #[allow(clippy::too_many_arguments)]
    fn face(
        &self,
        face: Face,
        mode: Option<Mode>,
        progress: Option<f32>,
        active_blend: f32,
        digits: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let status = {
            let library = self.library.read(cx);
            status_text(
                face,
                library.timer().mode(),
                library.timer().done_in_cycle(),
                library.prefs().long_every(),
            )
        };
        let idle = face.state == FaceState::Idle;
        // Less and more: 32 px round outlined buttons in the third ink.
        let stepper = |id: &'static str, glyph: icons::Glyph, by_ms: i64, name: &'static str| {
            round_button(id, glyph, name, ui::H_LG, theme)
                .tooltip(crate::key_sheet::tooltip(name, &[]))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.library.update(cx, |library, cx| {
                        if library.timer().mode() == Mode::Pomodoro {
                            let prefs = library.prefs();
                            let value =
                                (i64::from(prefs.focus_min()) + by_ms.signum()).max(1) as u16;
                            if let Some(next) = Setting::Focus.set(prefs, value) {
                                library.set_prefs(next);
                            }
                        } else {
                            library.change_countdown(by_ms);
                        }
                        cx.notify();
                    });
                }))
        };
        // Beside the time, as a countdown's time can still change before Start.
        let steppers = (idle && !self.quiet_view && mode != Some(Mode::Stopwatch)).then(|| {
            (
                stepper(
                    "focus-time-less",
                    icons::menu::MINUS,
                    -COUNTDOWN_STEP_MS,
                    tr("One minute less"),
                ),
                stepper(
                    "focus-time-more",
                    icons::menu::PLUS,
                    COUNTDOWN_STEP_MS,
                    tr("One minute more"),
                ),
            )
        });
        let (less, more) = steppers.unzip();
        // The state's main action is the large primary button with its
        // icon; End session and Reset are 40 px round outlined icon buttons,
        // End session before it and Reset after it, each named in its
        // tooltip.
        let mut before: Vec<AnyElement> = vec![];
        let mut after: Vec<AnyElement> = vec![];
        for (k, control) in timer_controls(&face).iter().enumerate() {
            let verb = control.verb;
            let main = k == 0;
            let glyph = match verb {
                Verb::Start | Verb::Resume | Verb::StartNext => icons::PLAY,
                Verb::Pause => icons::PAUSE,
                Verb::Stop => icons::STOP,
                Verb::Reset => icons::RESTART,
            };
            let button = match main {
                true => ui::button_frame(
                    keys::tab_stop(div().id(verb.probe()), Role::Button, control.label, theme),
                    ui::Kind::Primary,
                    ui::Size::Large,
                    true,
                    theme,
                )
                .min_w(px(116.))
                .child(probe(verb.probe(), 0))
                .child(ui::glyph(glyph, ui::ICON))
                .child(tr(control.label)),
                false => {
                    let name = match verb {
                        Verb::Reset => tr("Reset interval"),
                        _ => tr(control.label),
                    };
                    round_button(verb.probe(), glyph, name, 40., theme)
                        .tooltip(crate::key_sheet::tooltip(name, &[]))
                }
            };
            let button = button
                .on_click(cx.listener(move |page, _, _, cx| {
                    // Only notes picked here take you to them: a task's
                    // linked note joins the session, and the page stays.
                    let picked_notes = !page.library.read(cx).timer().picks().spaces().is_empty();
                    verb.run(&page.library, cx);
                    if verb == Verb::Start && picked_notes {
                        page.show_session_note(cx);
                    }
                }))
                .into_any_element();
            match (main, verb) {
                (false, Verb::Stop) => before.push(button),
                _ => after.push(button),
            }
        }
        let buttons: Vec<AnyElement> = before.into_iter().chain(after).collect();
        // The state in ink after its dot, grey while ready, green with a
        // soft halo while running, amber while paused or waiting, then a
        // hairline and the interval in the second ink.
        let (state, interval) = status;
        let dot = match face.state {
            FaceState::Running => theme.ok,
            FaceState::Paused | FaceState::Waiting => theme.warn,
            FaceState::Idle | FaceState::Finished => theme.ink_4,
        };
        let halo = motion::lerp_hsla(
            gpui::transparent_black(),
            theme.ok.opacity(0.22),
            active_blend,
        );
        let mut parts = vec![
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(ui::TEXT))
                .text_color(theme.ink_2)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .text_color(theme.ink)
                        .font_weight(ui::SEMIBOLD)
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .size(px(7.))
                                .when(face.state == FaceState::Running, |at| {
                                    at.child(
                                        div()
                                            .absolute()
                                            .top(px(-4.))
                                            .left(px(-4.))
                                            .size(px(15.))
                                            .rounded_full()
                                            .bg(halo),
                                    )
                                })
                                .child(div().absolute().size_full().rounded_full().bg(dot)),
                        )
                        .child(state),
                )
                .when_some(interval, |line, interval| {
                    line.child(div().w(px(1.)).h(px(14.)).bg(theme.line))
                        .child(interval)
                })
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(px(22.))
                .mt(px(6.))
                .mb(px(4.))
                .children(less)
                .child(clock(face.time(), digits, theme))
                .children(more)
                .into_any_element(),
        ];
        // A stopwatch has no length, so its line stays empty.
        let line = progress.or((mode == Some(Mode::Stopwatch)).then_some(0.));
        if let Some(done) = line {
            parts.push(progress_line(done, looks::current(), theme).into_any_element());
        }
        // The caption under the line: when the time ends, what a paused
        // timer waits for, or what a stopwatch does.
        let caption = match (face.state, mode) {
            (FaceState::Paused, _) => Some(tr("Resume to continue").to_owned()),
            (_, Some(Mode::Stopwatch)) => Some(tr("Count up from zero").to_owned()),
            (FaceState::Idle | FaceState::Running, _) => {
                let at = Clock::now(cx)
                    .as_millis()
                    .saturating_add(face.seconds.saturating_mul(1000));
                let end = platform::local_time(Timestamp::from_millis(at));
                let time = format!("{:02}:{:02}", end.hour, end.minute);
                Some(match idle {
                    true => trf!("Finish at {time}", time = time),
                    false => trf!("Ends at {time}", time = time),
                })
            }
            _ => None,
        };
        if let Some(caption) = caption {
            parts.push(
                div()
                    .mt(px(12.))
                    .text_size(px(ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(caption)
                    .into_any_element(),
            );
        }
        parts.push(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .mt(px(22.))
                .children(buttons)
                .into_any_element(),
        );
        parts
    }

    /// A picked task's name, with a button that takes it off the session.
    fn task_chip(
        &self,
        ix: usize,
        (id, title, live): (TaskId, SharedString, bool),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent_ink = theme.accent_ink;
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(ui::H_LG))
            .pl(px(10.))
            .pr(px(4.))
            .rounded(px(ui::R3))
            .bg(theme.accent_soft)
            .text_color(theme.accent_ink)
            .text_size(px(ui::TEXT))
            .font_weight(ui::MEDIUM)
            .child(probe("focus-task-chip", ix))
            .child(icons::icon(
                icons::menu::TASKS,
                ui::ICON_SM,
                theme.accent_ink,
            ))
            .child(
                div()
                    .max_w(px(260.))
                    .truncate()
                    .when(!live, |title| title.line_through().text_color(theme.ink_3))
                    .child(title.clone()),
            )
            .when(!live, |chip| {
                chip.child(
                    div()
                        .text_size(px(ui::TEXT_XS))
                        .text_color(theme.ink_3)
                        .child(tr("Deleted")),
                )
            })
            .child(
                ui::icon_frame(
                    keys::tab_stop(
                        div().id(SharedString::from(format!("focus-task-clear-{id}"))),
                        Role::Button,
                        trf!("Take {title} off the session", title = title),
                        theme,
                    ),
                    ui::H_SM,
                    ui::Lit::Off,
                    theme,
                )
                .text_color(accent_ink)
                .tooltip(crate::key_sheet::tooltip(tr("Remove task"), &[]))
                .child(ui::glyph(icons::menu::CLOSE, ui::ICON_SM))
                .child(probe("focus-task-clear", ix))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.pick_task(id, true, cx);
                })),
            )
            .into_any_element()
    }

    /// A picked note or PDF chip with a remove button and Delete/Backspace
    /// keyboard removal, matching `task_chip`.
    fn space_pick_chip(
        &self,
        ix: usize,
        chip: &Chip,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = chip.space;
        let title = chip.title.clone();
        let accent_ink = theme.accent_ink;
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(2.))
            .h(px(ui::H_LG))
            .pl(px(4.))
            .pr(px(4.))
            .rounded(px(ui::R3))
            .bg(theme.accent_soft)
            .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                let mods = event.keystroke.modifiers;
                if !mods.control
                    && !mods.alt
                    && !mods.platform
                    && matches!(event.keystroke.key.as_str(), "delete" | "backspace")
                {
                    cx.stop_propagation();
                    page.unpick_space(id, cx);
                }
            }))
            .child(space_chip_in(
                &self.library,
                "picks".into(),
                chip,
                ("focus-space-chip", "focus-space-restore", ix),
                false,
                theme,
            ))
            .child(
                ui::icon_frame(
                    keys::tab_stop(
                        div().id(SharedString::from(format!("focus-space-clear-{id}"))),
                        Role::Button,
                        trf!("Take {title} off the session", title = title),
                        theme,
                    ),
                    ui::H_SM,
                    ui::Lit::Off,
                    theme,
                )
                .text_color(accent_ink)
                .tooltip(crate::key_sheet::tooltip(tr("Remove note"), &[]))
                .child(ui::glyph(icons::menu::CLOSE, ui::ICON_SM))
                .child(probe("focus-space-clear", ix))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.unpick_space(id, cx);
                })),
            )
            .into_any_element()
    }

    /// What the session works on, under the controls: its tasks, which the
    /// picker here chooses, its notes, and the next calendar event.
    fn working_on(
        &self,
        next: Option<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let library = self.library.read(cx);
        let picks = library.timer().picks();
        let tasks: Vec<(TaskId, SharedString, bool)> = picks
            .tasks()
            .iter()
            .filter_map(|id| library.task(*id))
            .map(|task| {
                (
                    task.id(),
                    SharedString::from(task.display_title().trim().to_owned()),
                    task.is_live(),
                )
            })
            .collect();
        let chips_data: Vec<Chip> = picks
            .spaces()
            .iter()
            .filter_map(|id| library.space(*id))
            .map(Chip::of)
            .collect();
        let study_spaces: Vec<SpaceId> = picks
            .spaces()
            .iter()
            .copied()
            .filter(|id| {
                library
                    .space(*id)
                    .is_some_and(|s| s.is_active() && s.layout() != flumen_model::Layout::Pdf)
            })
            .collect();
        let label = match tasks.is_empty() {
            true => tr("Choose task"),
            false => tr("Change task"),
        };
        let (hover, ink_2) = (theme.hover, theme.ink_2);
        // A small default button with its icon, as Choose task and Add note
        // are under the timer's controls.
        let outlined =
            |id: &'static str, glyph: icons::Glyph, word: &'static str, name: &'static str| {
                ui::button_frame(
                    keys::tab_stop(div().id(id), Role::Button, name, theme),
                    ui::Kind::Default,
                    ui::Size::Small,
                    true,
                    theme,
                )
                .child(ui::glyph(glyph, ui::ICON_SM))
                .child(word)
                .child(probe(id, 0))
            };
        let task_button = outlined("focus-task", icons::TASK, label, label)
            .on_click(cx.listener(|page, _, window, cx| page.open_task_picker(window, cx)));
        let task_chips: Vec<AnyElement> = tasks
            .into_iter()
            .enumerate()
            .map(|(ix, task)| self.task_chip(ix, task, theme, cx))
            .collect();
        let chips: Vec<AnyElement> = chips_data
            .iter()
            .enumerate()
            .map(|(k, chip)| self.space_pick_chip(k, chip, theme, cx))
            .collect();
        // A quiet link with its icon on the line under the buttons.
        let small_link = |id: &'static str, name: &'static str| {
            keys::tab_stop(div().id(id), Role::Button, name, theme)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(ui::H))
                .px(px(8.))
                .rounded(px(ui::R2))
                .text_size(px(ui::TEXT))
                .text_color(theme.ink_3)
                .hover(move |s| s.bg(hover).text_color(ink_2))
                .child(probe(id, 0))
                .cursor_pointer()
        };
        let study_button = (!study_spaces.is_empty()).then(|| {
            let spaces = study_spaces;
            small_link("focus-study-cards", tr("Study cards in linked notes"))
                .child(ui::glyph(icons::STUDY, ui::ICON_SM))
                .child(tr("Study cards"))
                .on_click(move |_, window, cx| {
                    window.dispatch_action(
                        crate::shell::StudySpaces {
                            title: tr("Focus session").to_owned(),
                            spaces: spaces.clone(),
                        }
                        .boxed_clone(),
                        cx,
                    );
                })
        });
        // Only for someone who has flashcards: without any there is nothing
        // to study, so the link stays away.
        let has_cards = self.library.read(cx).has_cards();
        let due_button = has_cards.then(|| {
            small_link("focus-study-due", tr("Study due cards"))
                .child(ui::glyph(icons::STUDY, ui::ICON_SM))
                .child(tr("Study due cards"))
                .on_click(|_, window, cx| {
                    window.dispatch_action(crate::shell::StudyDue.boxed_clone(), cx);
                })
        });
        let spaces_open = matches!(self.popup, Some(Popup::Spaces(_)));
        let note_button = outlined(
            "focus-spaces",
            icons::NOTE_PAGE,
            tr("Add note"),
            tr("Add a note"),
        )
        .aria_expanded(spaces_open)
        .when(spaces_open, |button| button.bg(theme.press))
        .on_click(cx.listener(|page, _, window, cx| page.open_space_picker(window, cx)));
        // Over a look's picture the links' small words have a ground of their
        // own, as they can reach down to its hills and trees.
        let links = study_button.is_some() || due_button.is_some() || next.is_some();
        let grounded = links && looks::current() != Look::Plain;
        // The picked tasks in the soft tint, then Choose task, then the
        // picked notes, then Add note.
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .mt(px(28.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .items_center()
                    .gap(px(8.))
                    .max_w(px(720.))
                    .children(task_chips)
                    .child(task_button)
                    .children(chips)
                    .child(note_button),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(ui::TEXT))
                    .text_color(theme.ink_3)
                    .when(grounded, |row| row.rounded(px(ui::R2)).bg(theme.well))
                    .children(study_button)
                    .children(due_button)
                    .children(next),
            )
    }

    /// Reads the history out of the library into day cards + stats, and reports it.
    fn read_history(&mut self, cx: &mut Context<Self>) {
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let days = by_day(library.history(), platform::local_time);
        let mut day_totals = Vec::with_capacity(days.len());
        let mut grouped = vec![];
        let mut report = vec![];
        let mut nth = 0usize;
        let mut shown_count = 0usize;
        let mut has_more = false;
        let mut today_line = today_summary(None);
        let filter = self.history_filter;

        for (day, sessions) in days {
            let total_ms: i64 = sessions.iter().map(|(_, s)| s.worked_ms()).sum();
            let heading = dates::past_heading(day, today);
            let (_, month, date) = day.civil();
            let date = trcf!(
                "date: short month and day",
                "{month} {day}",
                month = dates::short_month(month),
                day = date
            );
            day_totals.push((day, total_ms, sessions.len()));
            if day == today {
                today_line = today_summary(Some((total_ms, sessions.len())));
            }
            let mut rows = vec![];
            let mut day_sessions = vec![];
            for (at, session) in sessions {
                let time = format!("{:02}:{:02}", at.hour, at.minute);
                let end_local = session.ended_at().map(platform::local_time);
                let range = session_time_range(at, end_local);
                let task = task_titles(library, session.tasks());
                let chips: Vec<Chip> = library
                    .session_spaces(session.id())
                    .into_iter()
                    .filter_map(|id| library.space(id))
                    .map(Chip::of)
                    .collect();
                rows.push(HistoryRowLine {
                    time: time.clone(),
                    focused: minutes(session.worked_ms()),
                    worked_ms: session.worked_ms(),
                    mode: mode_key(session.mode()),
                    ending: match session.ending() {
                        Some(Ending::Completed) => "completed",
                        Some(Ending::Stopped) => "stopped",
                        None => "open",
                    },
                    task: task.clone(),
                    spaces: chips
                        .iter()
                        .map(|chip| (chip.title.to_string(), chip.trashed))
                        .collect(),
                });
                if filter.matches(session.mode()) {
                    if shown_count < self.history_shown {
                        day_sessions.push(HistorySession {
                            nth,
                            id: session.id(),
                            time,
                            range,
                            date: date.clone(),
                            focused: minutes(session.worked_ms()),
                            length: span(session.worked_ms()),
                            mode: session.mode(),
                            task: task.map(SharedString::from),
                            chips,
                        });
                        shown_count += 1;
                    } else {
                        has_more = true;
                    }
                }
                nth += 1;
            }
            if !day_sessions.is_empty() {
                grouped.push(HistoryDay {
                    sessions: day_sessions,
                });
            }
            report.push(HistoryDayLine {
                heading,
                total: minutes(total_ms),
                total_ms,
                rows,
            });
        }
        self.history = grouped;
        self.history_stats = compute_stats(&day_totals, today);
        self.today_line = today_line;
        self.history_more = has_more;
        FocusReport::observe_history(cx, HistorySnapshot { days: report });
    }

    /// The `+n` chip after a session's first chips, which opens a popup of
    /// all of them, each with its link and Restore.
    fn more_chips(
        &self,
        (nth, id): (usize, SessionId),
        chips: &[Chip],
        hidden: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = matches!(self.popup, Some(Popup::Chips(shown)) if shown == id);
        let popup = open.then(|| {
            // The window is at least 420 px tall, so this list always fits
            // inside it and scrolls when a session has more Spaces.
            let body = div()
                .id(format!("history-more-list-{id}"))
                .role(Role::List)
                .aria_label(tr("Notes in this session"))
                .track_focus(&self.popup_keys)
                .max_h(px(260.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .children(chips.iter().enumerate().map(|(k, chip)| {
                    space_chip(
                        &self.library,
                        format!("more-{id}"),
                        chip,
                        (
                            "history-more-chip",
                            "history-more-restore",
                            nth * CHIPS_PER_ROW + k,
                        ),
                        theme,
                    )
                }))
                .into_any_element();
            let frame = popup_frame(body, Anchor::TopRight, theme, cx, |page, _, cx| {
                page.popup = None;
                cx.notify();
            });
            div().absolute().top_full().right_0().child(frame)
        });
        div()
            .relative()
            .child(
                chip_frame(
                    format!("more-{id}"),
                    Role::Button,
                    trn!("{count} more note", "{count} more notes", hidden),
                    theme,
                )
                .aria_expanded(open)
                .when(open, |chip| chip.bg(theme.selected))
                .text_color(theme.muted)
                .child(probe("history-more", nth))
                .child(format!("+{hidden}"))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.popup = match page.popup {
                        Some(Popup::Chips(shown)) if shown == id => None,
                        _ => Some(Popup::Chips(id)),
                    };
                    // So Escape closes it, and Tab reaches its chips.
                    window.focus(&page.popup_keys, cx);
                    cx.notify();
                })),
            )
            .children(popup)
            .into_any_element()
    }

    /// Scrolls the history to the day card whose session chip the keys moved to.
    fn reveal_keys(&mut self, window: &Window, cx: &App) {
        let focused = window.focused(cx);
        if focused == self.focused {
            return;
        }
        self.focused = focused;
        let keys_in = self
            .session_keys
            .iter()
            .find(|(_, keys)| keys.contains_focused(window, cx))
            .map(|(id, _)| *id);
        let row = self
            .history
            .iter()
            .flat_map(|day| day.sessions.iter())
            .position(|session| Some(session.id) == keys_in);
        // The page's column: 0 = the heading, tabs and totals, then a
        // child per session.
        if let Some(row) = row {
            self.scroll.scroll_to_item(row + 1);
        }
    }

    /// The Focus history page, as the History line opens it: a back
    /// button and the heading, the mode tabs, the totals, the bars of the
    /// last 7 days, then the sessions, newest first.
    fn history_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let back = ui::icon_button(
            "history-back",
            icons::menu::BACK,
            tr("Back to timer"),
            ui::H_LG,
            ui::Lit::Off,
            theme,
        )
        .text_color(theme.ink_2)
        .tooltip(crate::key_sheet::tooltip(tr("Back to timer"), &[]))
        .child(probe("history-back", 0))
        .on_click(cx.listener(|page, _, _, cx| {
            page.history_open = false;
            cx.notify();
        }));
        let heading = div().flex().items_center().gap(px(6.)).child(back).child(
            div()
                .font_family(ui::display_face())
                .text_size(px(crate::tasks::PAGE_TITLE))
                .font_weight(ui::BOLD)
                .text_color(theme.ink)
                .child(tr("Focus history")),
        );
        let tabs = HistoryFilter::ALL
            .into_iter()
            .enumerate()
            .map(|(k, filter)| {
                let active = self.history_filter == filter;
                ui::segment(
                    keys::tab_stop(div().id(filter.key()), Role::Tab, filter.label(), theme)
                        .aria_selected(active),
                    active,
                    true,
                    theme,
                )
                .child(probe("history-filter", k))
                .child(filter.label())
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.history_filter = filter;
                    page.history_shown = HISTORY_PAGE;
                    cx.notify();
                }))
            });
        let stats = &self.history_stats;
        let streak = trn!("{count} day", "{count} days", stats.streak_days);
        let stat = |label: &'static str, value: String, first: bool| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .px(px(20.))
                .when(!first, |col| col.border_l_1().border_color(theme.line))
                .child(
                    div()
                        .text_size(px(ui::TEXT_SM))
                        .font_weight(ui::MEDIUM)
                        .text_color(theme.ink_3)
                        .child(label),
                )
                .child(
                    div()
                        .font_family(ui::display_face())
                        .text_size(px(ui::TEXT_TITLE))
                        .font_weight(ui::SEMIBOLD)
                        .text_color(theme.ink)
                        .child(value),
                )
        };
        let totals = div()
            .flex()
            .w_full()
            .mt(px(20.))
            .py(px(16.))
            .rounded(px(ui::R4))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            .child(stat(tr("Today"), span(stats.today_ms), true))
            .child(stat(tr("Last 7 days"), span(stats.week_ms), false))
            .child(stat(tr("Streak"), streak, false));
        let peak = stats
            .last_7_days
            .iter()
            .map(|(_, ms, _)| *ms)
            .max()
            .unwrap_or(0);
        let today = Clock::today(cx);
        let last = stats.last_7_days.len().saturating_sub(1);
        let bars = stats
            .last_7_days
            .iter()
            .enumerate()
            .map(|(k, &(day, ms, count))| {
                let height = match peak > 0 && ms > 0 {
                    true => (74. * ms as f32 / peak as f32).max(4.),
                    false => 2.,
                };
                let heading = dates::past_heading(day, today);
                let tip: SharedString = match count {
                    0 => trf!("{day}: no sessions", day = heading),
                    n => trf!("{day}: {total}", day = heading, total = day_total(ms, n)),
                }
                .into();
                div()
                    .id(("focus-history-day", k))
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .gap(px(6.))
                    .child(probe("focus-history-day", k))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .w_full()
                            .items_end()
                            .justify_center()
                            .child(div().w(px(32.)).h(px(height)).rounded(px(ui::R1)).bg(
                                match k == last {
                                    true => theme.accent,
                                    false => Theme::mix(theme.raised, theme.accent, 0.35),
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(ui::TEXT_SM))
                            .text_color(if k == last { theme.ink } else { theme.ink_3 })
                            .child(dates::weekday_short(day.weekday())),
                    )
                    .tooltip(move |_, cx| cx.new(|_| FocusTip(tip.clone())).into())
            });
        let week = div()
            .flex()
            .flex_col()
            .w_full()
            .mt(px(12.))
            .px(px(20.))
            .py(px(16.))
            .rounded(px(ui::R4))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            .child(
                div()
                    .text_size(px(ui::TEXT_SM))
                    .font_weight(ui::MEDIUM)
                    .text_color(theme.ink_3)
                    .child(tr("Daily focus time")),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .h(px(100.))
                    .mt(px(12.))
                    .children(bars),
            );
        let head =
            div()
                .flex()
                .flex_col()
                .w_full()
                .child(heading)
                .child(div().flex().mt(px(20.)).child(
                    ui::segments("history-filters", tr("Sessions shown"), theme).children(tabs),
                ))
                .child(totals)
                .child(week)
                .child(
                    div()
                        .mt(px(28.))
                        .mb(px(4.))
                        .text_size(px(ui::TEXT_SM))
                        .font_weight(ui::SEMIBOLD)
                        .text_color(theme.ink_3)
                        .child(tr("Sessions")),
                );
        let mut rows: Vec<AnyElement> = vec![];
        for day_ix in 0..self.history.len() {
            for row_ix in 0..self.history[day_ix].sessions.len() {
                rows.push(self.history_session_row(day_ix, row_ix, theme, cx));
            }
        }
        if rows.is_empty() {
            let empty = match self.history_stats.total_sessions {
                0 => tr("No sessions yet. Finish one to see it here.").to_owned(),
                _ => match self.history_filter {
                    HistoryFilter::Mode(Mode::Stopwatch) => tr("No Stopwatch sessions yet."),
                    HistoryFilter::Mode(Mode::Countdown) => tr("No Countdown sessions yet."),
                    _ => tr("No Pomodoro sessions yet."),
                }
                .to_owned(),
            };
            rows.push(
                div()
                    .py(px(13.))
                    .text_size(px(ui::TEXT))
                    .text_color(theme.ink_3)
                    .child(empty)
                    .into_any_element(),
            );
        }
        if self.history_more {
            rows.push(
                div()
                    .flex()
                    .justify_center()
                    .pt(px(16.))
                    .child(
                        ui::button_frame(
                            keys::tab_stop(
                                div().id("history-older"),
                                Role::Button,
                                tr("Show older sessions"),
                                theme,
                            ),
                            ui::Kind::Default,
                            ui::Size::Small,
                            true,
                            theme,
                        )
                        .child(tr("Show older sessions"))
                        .child(probe("history-older", 0))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.history_shown += HISTORY_PAGE;
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            );
        }
        // The page is 800 px wide at most, centred, and each session is a
        // child of the scroll of its own, so the keys can scroll to it.
        let column = || {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .max_w(px(800.))
                .mx_auto()
                .px(px(60.))
        };
        div()
            .id("focus-history-page")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(column().pt(px(60.)).child(head))
            .children(rows.into_iter().map(|row| column().child(row)))
            .child(div().flex_none().h(px(60.)))
            .into_any_element()
    }

    fn history_session_row(
        &mut self,
        day_ix: usize,
        row_ix: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = &self.history[day_ix].sessions[row_ix];
        let nth = session.nth;
        let id = session.id;
        let time = session.time.clone();
        let range = session.range.clone();
        let focused = session.focused.clone();
        let length = session.length.clone();
        let mode = session.mode;
        let task = session.task.clone();
        let meta = format!(
            "{} \u{b7} {} \u{b7} {range}",
            match mode {
                Mode::Pomodoro => tr("Focus"),
                other => mode_label(other),
            },
            session.date
        );
        let shown = inline_chips(&session.chips);
        let chips_len = session.chips.len();
        let inline: Vec<AnyElement> = session.chips[..shown]
            .iter()
            .enumerate()
            .map(|(k, chip)| {
                space_chip(
                    &self.library,
                    format!("{id}"),
                    chip,
                    ("history-chip", "history-restore", nth * CHIPS_PER_ROW + k),
                    theme,
                )
            })
            .collect();
        let more = (shown < chips_len).then(|| {
            self.more_chips(
                (nth, id),
                &self.history[day_ix].sessions[row_ix].chips,
                chips_len - shown,
                theme,
                cx,
            )
        });
        let title = task.clone().unwrap_or_else(|| mode_label(mode).into());
        div()
            .id(SharedString::from(format!("session-{id}")))
            .track_focus(
                self.session_keys
                    .entry(id)
                    .or_insert_with(|| cx.focus_handle()),
            )
            .role(Role::ListItem)
            .aria_label(trf!(
                "{time}, {focused}, {mode}, {task}",
                time = time,
                focused = focused,
                mode = mode_label(mode),
                task = task.as_deref().unwrap_or(tr("Free focus"))
            ))
            .relative()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(11.))
            .border_b_1()
            .border_color(theme.line)
            .child(probe("history-row", nth))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(ui::TEXT))
                            .font_weight(ui::MEDIUM)
                            .text_color(theme.ink)
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(ui::TEXT_SM))
                            .text_color(theme.ink_3)
                            .child(meta),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .children(inline)
                    .children(more),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(ui::TEXT))
                    .font_weight(ui::MEDIUM)
                    .text_color(theme.ink_2)
                    .child(length),
            )
            .into_any_element()
    }
}

/// How many of a session's chips its history line shows before a `+n`
/// chip. A chip is at most 180 px wide, and a trashed one with its Restore
/// about 290, so two plain chips or one of any kind fit beside the time,
/// the minutes, the mode, and the task.
fn inline_chips(chips: &[Chip]) -> usize {
    match chips {
        [_, _] if chips.iter().all(|chip| !chip.trashed) => 2,
        _ => chips.len().min(1),
    }
}

/// The next event of the shown calendars, such as "Meeting in 25 min",
/// on the line under Working on, after the study links.
fn next_event(now: Timestamp, theme: &Theme, cx: &mut App) -> Option<AnyElement> {
    let calendars = crate::calendars::get(cx)?;
    let today = Clock::today(cx);
    let text = {
        let calendars = calendars.read(cx);
        calendars
            .next_event(now, cx)
            .map(|next| crate::calendars::strip::next_text(calendars, &next, now, today))
    };
    FocusReport::observe_calendars(
        cx,
        crate::report::CalendarSnapshot {
            place: "focus",
            lines: text.iter().map(|t| format!("next={t:?}")).collect(),
        },
    );
    let text = text?;
    Some(
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(ui::H))
            .px(px(8.))
            .text_size(px(ui::TEXT))
            .text_color(theme.ink_3)
            .child(probe("focus-next-event", 0))
            .child(icons::icon(icons::CALENDAR, ui::ICON_SM, theme.ink_3))
            .child(text)
            .into_any_element(),
    )
}

/// The timer's settings, the one set, as Settings shows them under Focus
/// timer (the Focus page's gear opens them there): under the head Lengths,
/// a row per length with its number box and unit, and under When an
/// interval ends, a switch for the sound and one for the notification,
/// each group's rows in the page's bordered box, then the Focus page's look.
pub(crate) fn timer_settings_rows(
    library: &Entity<AppLibrary>,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    let prefs = *library.read(cx).prefs();
    let row = |label: &'static str| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .min_h(px(52.))
            .px(px(16.))
            .py(px(9.))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(13.5))
                    .font_weight(ui::MEDIUM)
                    .text_color(theme.ink)
                    .child(label),
            )
    };
    let mut lengths = vec![];
    for setting in Setting::ALL {
        let value = setting.value(&prefs);
        let unit: SharedString = match setting {
            Setting::LongEvery => {
                trnc!("unit after a number", "interval", "intervals", value).into()
            }
            _ => trc("unit after a number", "min").into(),
        };
        // Other languages' units run longer; every row keeps one width, so
        // the number boxes stay in a column.
        let unit_w = if crate::i18n::current() == crate::i18n::Lang::En {
            52.
        } else {
            96.
        };
        // The first row carries the probe the timer's settings had as a
        // dialog, so a check still finds them by it.
        let first = lengths.is_empty();
        lengths.push(
            row(setting.label())
                .when(first, |row| {
                    row.relative().child(probe("timer-settings", 0))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(ui::TEXT))
                        .text_color(theme.ink_3)
                        .child(number_box(library, setting, value, theme))
                        .child(div().w(px(unit_w)).child(unit)),
                )
                .into_any_element(),
        );
    }
    let mut ends = vec![
        rows_switch(
            library,
            "pref-sound",
            tr("Sound when an interval ends"),
            prefs.sound(),
            true,
            theme,
            row,
        ),
        rows_switch(
            library,
            "pref-notify",
            tr("Notification when an interval ends"),
            prefs.notify(),
            false,
            theme,
            row,
        ),
    ];
    if prefs.notify() && platform::notices_off() {
        ends.push(crate::settings::notices_off_row(theme));
    }
    let mut rows = crate::settings::group(tr("Lengths"), lengths, false, theme);
    rows.extend(crate::settings::group(
        tr("When an interval ends"),
        ends,
        false,
        theme,
    ));
    let look = looks::setting(theme);
    rows.extend(crate::settings::group(
        tr("Look of the Focus page"),
        [look],
        true,
        theme,
    ));
    rows
}

/// A switch row of the gear's dialog, its probe `name`.
fn rows_switch(
    library: &Entity<AppLibrary>,
    name: &'static str,
    label: &'static str,
    on: bool,
    sound: bool,
    theme: &Theme,
    row: impl Fn(&'static str) -> gpui::Div,
) -> AnyElement {
    let library = library.clone();
    // A tab stop, so the keys reach it past the lengths' number boxes.
    keys::tab_stop(row(label).id(name), Role::Switch, label, theme)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .child(probe(name, 0))
        .child(switch(on, theme))
        .cursor_pointer()
        .on_click(move |_, _, cx| set_end_pref(&library, sound, !on, cx))
        .into_any_element()
}

/// Turns the sound (`sound`) or the notification at an interval's end to
/// `on`.
fn set_end_pref(library: &Entity<AppLibrary>, sound: bool, on: bool, cx: &mut App) {
    library.update(cx, |library, cx| {
        let prefs = *library.prefs();
        let (sound, notify) = if sound {
            (on, prefs.notify())
        } else {
            (prefs.sound(), on)
        };
        if let Some(changed) = Prefs::new(
            prefs.focus_min(),
            prefs.short_break_min(),
            prefs.long_break_min(),
            prefs.long_every(),
            prefs.countdown_min(),
            sound,
            notify,
        )
        .map(|next| {
            next.with_reminder_mode(prefs.reminder_mode())
                .with_hold_reminders_in_focus(prefs.hold_reminders_in_focus())
                .with_move_every_min(prefs.move_every_min())
                .with_move_sound(prefs.move_sound())
        }) {
            library.set_prefs(changed);
            cx.notify();
        }
    });
    if !sound && on && !replay::probing(cx) {
        platform::register_toasts();
    }
}

/// A length's number box, as the design's number input: the value, and the
/// up and down arrows at its right that step it, with the `pref-*-more`
/// and `pref-*-less` probes. Up and Down step it while it has the keys.
fn number_box(
    library: &Entity<AppLibrary>,
    setting: Setting,
    value: u16,
    theme: &Theme,
) -> impl IntoElement {
    let (less, more) = setting.probes();
    let (hover, ink) = (theme.hover, theme.ink);
    let step = move |library: &Entity<AppLibrary>, up: bool, cx: &mut App| {
        library.update(cx, |library, cx| {
            // Step from the value now, not the one drawn, so two clicks
            // before the next frame count as two.
            let next = setting.step(setting.value(library.prefs()), up);
            if let Some(changed) = setting.set(library.prefs(), next) {
                library.set_prefs(changed);
                cx.notify();
            }
        });
    };
    let arrow = |name: &'static str, glyph: icons::Glyph, up: bool| {
        let library = library.clone();
        div()
            .id(name)
            .role(Role::Button)
            .aria_label(match up {
                true => trf!("Increase {setting}", setting = setting.label()),
                false => trf!("Decrease {setting}", setting = setting.label()),
            })
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w(px(16.))
            .h(px(13.))
            .rounded(px(3.))
            .text_color(theme.ink_3)
            .hover(move |s| s.bg(hover).text_color(ink))
            .child(ui::glyph(glyph, 12.))
            .child(probe(name, 0))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                step(&library, up, cx);
            })
    };
    let keys_library = library.clone();
    let accent = theme.accent;
    let line_3 = theme.ink_4;
    keys::tab_stop(
        div().id(SharedString::from(format!("pref-box-{less}"))),
        Role::SpinButton,
        setting.label(),
        theme,
    )
    .key_context(keys::SPIN)
    .aria_description(setting.unit(value))
    .flex()
    .flex_none()
    .items_center()
    .justify_between()
    .w(px(72.))
    .h(px(ui::H_LG))
    .pl(px(10.))
    .pr(px(4.))
    .rounded(px(ui::R2))
    .border_1()
    .border_color(theme.line_2)
    .bg(theme.sheet)
    .text_size(px(ui::TEXT))
    .text_color(theme.ink)
    .hover(move |s| s.border_color(line_3))
    .focus_visible(move |s| s.border_color(accent))
    .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
        let up = match event.keystroke.key.as_str() {
            "up" => true,
            "down" => false,
            _ => return,
        };
        cx.stop_propagation();
        step(&keys_library, up, cx);
    })
    .child(value.to_string())
    .child(
        div()
            .flex()
            .flex_col()
            .child(arrow(more, icons::CHEVRON_UP, true))
            .child(arrow(less, icons::CHEVRON_DOWN, false)),
    )
}

/// A switch's track and knob, showing `on`: the shared switch.
pub fn switch(on: bool, theme: &Theme) -> impl IntoElement {
    crate::ui::switch(on, theme)
}

/// The last seven days' focus as small bars, oldest first, today's in the
/// accent, each as tall as its share of the week's best day.
fn week_bars(days: &[(Day, i64, usize)], theme: &Theme) -> gpui::Div {
    const TALL: f32 = 16.;
    let best = days.iter().map(|(_, ms, _)| *ms).max().unwrap_or(0).max(1) as f32;
    let last = days.len().saturating_sub(1);
    div()
        .flex()
        .items_end()
        .gap(px(3.))
        .h(px(TALL))
        .mr(px(6.))
        .children(days.iter().enumerate().map(|(k, (_, ms, _))| {
            let tall = (*ms as f32 / best * TALL).max(2.);
            div()
                .flex_none()
                .w(px(4.))
                .h(px(tall))
                .rounded(px(1.))
                .bg(if k == last {
                    theme.accent
                } else {
                    theme.line_2
                })
        }))
}

/// A round outlined icon button, `size` px across, for the timer's End
/// session and Reset and the time's less and more, with a probe named `id`.
fn round_button(
    id: &'static str,
    glyph: icons::Glyph,
    name: &'static str,
    size: f32,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let (hover, ink) = (theme.hover, theme.ink);
    keys::tab_stop(div().id(id), Role::Button, name, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .border_1()
        .border_color(theme.line_2)
        .bg(theme.raised)
        .text_color(theme.ink_2)
        .hover(move |s| s.bg(hover).text_color(ink))
        .cursor_pointer()
        .child(probe(id, 0))
        .child(ui::glyph(
            glyph,
            if size < 36. { ui::ICON } else { ui::ICON_LG },
        ))
}

/// The progress line's length.
const LINE_W: f32 = 420.;

/// The session's progress: a 4 px line on the well, filled with the
/// logo's spectrum, each colour fixed by its place on the line, so the
/// fill shows more of the spectrum as the time runs. A look other than
/// Plain has its own two colours in place of the well and the spectrum.
fn progress_line(done: f32, look: Look, theme: &Theme) -> gpui::Div {
    let plain = look == Look::Plain;
    const STEPS: usize = 6;
    let step = LINE_W / STEPS as f32;
    let spectrum = div()
        .flex()
        .w(px(LINE_W))
        .h_full()
        .children((0..STEPS).map(|k| {
            let (from, to) = (
                theme.spectrum(k as f32 / STEPS as f32),
                theme.spectrum((k + 1) as f32 / STEPS as f32),
            );
            div()
                .flex_none()
                .w(px(step))
                .h_full()
                .bg(gpui::linear_gradient(
                    90.,
                    gpui::linear_color_stop(from, 0.),
                    gpui::linear_color_stop(to, 1.),
                ))
        }));
    div()
        .w(px(LINE_W))
        .max_w_full()
        .h(px(4.))
        .rounded(px(2.))
        .bg(if plain { theme.well } else { theme.line })
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(done.clamp(0., 1.)))
                .rounded(px(2.))
                .overflow_hidden()
                .map(|fill| match plain {
                    true => fill.child(spectrum),
                    false => fill.bg(theme.accent),
                }),
        )
}

/// The time, in the design's tight, heavy digits: Segoe UI Variable's
/// display cut, each figure drawn a little into the one before, as the
/// sketch's `-0.062em` tracking sets them. The figures are drawn in
/// greyscale, as ClearType's coloured edges show on glyphs this large.
fn clock(time: String, size: f32, theme: &Theme) -> impl IntoElement {
    let track = size * 0.062;
    let grey = canvas(
        |_, _, _| (),
        |_, _, _, cx| {
            let was = cx.text_rendering_mode();
            CLOCK_MODE.with(|mode| mode.set(Some(was)));
            cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        },
    )
    .absolute()
    .size_0();
    let back = canvas(
        |_, _, _| (),
        |_, _, _, cx| {
            if let Some(was) = CLOCK_MODE.with(|mode| mode.take()) {
                cx.set_text_rendering_mode(was);
            }
        },
    )
    .absolute()
    .size_0();
    div()
        .relative()
        .flex()
        .items_center()
        .pr(px(track))
        .font_family(ui::display_face())
        .text_size(px(size))
        .line_height(px(size * 1.04))
        .font_weight(ui::SEMIBOLD)
        .text_color(theme.ink)
        .child(grey)
        .children(time.chars().enumerate().map(|(k, figure)| {
            div()
                .flex_none()
                .when(k > 0, |figure| figure.ml(px(-track)))
                .child(figure.to_string())
        }))
        .child(back)
}

thread_local! {
    /// The text mode the clock found, which it puts back after its digits.
    static CLOCK_MODE: Cell<Option<gpui::TextRenderingMode>> = const { Cell::new(None) };
}

/// A tooltip on the Focus page: a line of detail.
struct FocusTip(SharedString);

impl Render for FocusTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        crate::ui::tip(self.0.clone(), None, theme)
    }
}

/// The card's status line over the time: the state, such as `Ready` or
/// `Focus`, and in a Pomodoro's focus interval which one it is, such as
/// `Interval 2 of 4`. `done` focus intervals of the Pomodoro cycle have
/// finished, and a long break comes after `every`.
fn status_text(face: Face, mode: Mode, done: u8, every: u8) -> (String, Option<String>) {
    let text = match (face.state, face.phase) {
        (FaceState::Idle, _) => tr("Ready"),
        (FaceState::Finished, _) => tr("Time’s up"),
        (FaceState::Paused, _) => tr("Paused"),
        (FaceState::Waiting, Some(Phase::Focus)) => tr("Back to focus"),
        (FaceState::Waiting, _) => tr("Break time"),
        (FaceState::Running, Some(Phase::ShortBreak)) => tr("Short break"),
        (FaceState::Running, Some(Phase::LongBreak)) => tr("Long break"),
        (FaceState::Running, _) if mode == Mode::Pomodoro => tr("Focus"),
        (FaceState::Running, _) => mode_label(mode),
    };
    let in_focus = matches!(face.phase, None | Some(Phase::Focus));
    let interval = (mode == Mode::Pomodoro
        && in_focus
        && matches!(
            face.state,
            FaceState::Idle | FaceState::Running | FaceState::Paused
        ))
    .then(|| {
        let nth = done.saturating_add(1).min(every.max(1));
        trf!("Interval {nth} of {every}", nth = nth, every = every)
    });
    (text.to_owned(), interval)
}

/// How much of the interval has gone, from 0 to 1, for the bar under the
/// time. A stopwatch has no length, so it has no bar.
fn progress(mode: Mode, state: FaceState, elapsed: Option<i64>, left: Option<i64>) -> Option<f32> {
    if mode == Mode::Stopwatch {
        return None;
    }
    Some(match (elapsed, left, state) {
        (Some(elapsed), Some(left), _) if elapsed + left > 0 => {
            (elapsed as f32 / (elapsed + left) as f32).clamp(0., 1.)
        }
        (_, _, FaceState::Finished) => 1.,
        _ => 0.,
    })
}

/// The default button of a page's other actions, with a probe named `id`.
pub fn secondary(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    ui::button_frame(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        ui::Kind::Default,
        ui::Size::Medium,
        true,
        theme,
    )
    .min_w(px(96.))
    .child(probe(id, 0))
    .child(label)
}

impl Focusable for FocusPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FocusPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let now = Clock::now(cx);
        let library = self.library.read(cx);
        let timer = library.timer();
        let face = Face::of_library(library, now);
        let mode = timer.picked_mode();
        let progress = progress(
            timer.mode(),
            face.state,
            timer.elapsed_ms(now),
            timer.left_ms(now),
        );
        let now_inst = Instant::now();
        let lit = matches!(face.state, FaceState::Running | FaceState::Waiting);
        let snap = std::mem::take(&mut self.snap_tweens);
        let active_target = if lit { 1. } else { 0. };
        if snap {
            self.active_tween.snap(active_target);
        } else {
            self.active_tween
                .retarget(active_target, motion::TIMER_STATE, now_inst);
        }
        let shown_progress = match progress {
            Some(target) => {
                if snap {
                    self.progress_tween.snap(target);
                } else {
                    self.progress_tween
                        .follow(target, motion::TIMER_STATE, now_inst);
                }
                Some(self.progress_tween.value(now_inst).clamp(0., 1.))
            }
            None => {
                self.progress_tween.snap(0.);
                None
            }
        };
        let active_blend = self.active_tween.value(now_inst).clamp(0., 1.);
        if motion::enabled()
            && (self.progress_tween.moving(now_inst) || self.active_tween.moving(now_inst))
        {
            window.request_animation_frame();
        }
        FocusReport::observe_face(
            cx,
            FaceSnapshot {
                state: state_key(face.state),
                shown: face.time(),
            },
        );
        self.read_history(cx);
        self.reveal_keys(window, cx);
        // The time is as large as the window lets it be: the sketch's size
        // in a 1280 Ã— 800 window, and smaller in a short one so the card's
        // controls still fit above the History line.
        let tall = f32::from(window.viewport_size().height);
        let quiet = self.quiet_view;
        let wide = f32::from(window.viewport_size().width);
        let digits = if quiet {
            ((tall - 300.) * 0.52).clamp(52., 210.)
        } else {
            ((tall - 464.) * 0.52).clamp(52., 132.)
        }
        .min(((wide - 220.) / face.time().len() as f32 * 1.6).max(44.));
        let idle = face.state == FaceState::Idle;
        // The timer and the History line are in the look's colours; the
        // history itself and what pops up keep the app's.
        let look = looks::current();
        let drawn = look.theme(&theme);
        let next = next_event(now, &drawn, cx);
        let reporting = cx.has_global::<FocusReport>();
        let card = div()
            .id("focus-card")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .mx(px(16.))
            .mt(px(12.))
            // No frame and no fill: the timer sits on the page. The clear
            // 1 px border keeps the card's measure as it was.
            .border_1()
            .border_color(gpui::transparent_black())
            .when(reporting, |card| {
                card.child(note_bounds(&self.placed, |placed, at| {
                    placed.card = Some(at)
                }))
            })
            .child(probe("focus-card", 0))
            .child(self.card_top(mode, idle, quiet, &drawn, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px(px(24.))
                    .pt(px(if tall < 640. { 4. } else { 20. }))
                    .pb(px(if tall < 640. { 8. } else { 40. }))
                    .children(self.face(
                        face,
                        mode,
                        shown_progress,
                        active_blend,
                        digits,
                        &drawn,
                        cx,
                    ))
                    .when(!quiet, |card| card.child(self.working_on(next, &drawn, cx))),
            );
        let hover = drawn.hover;
        let history_line = keys::tab_stop(
            div().id("focus-history"),
            Role::Button,
            trf!("History. {today}", today = self.today_line),
            &drawn,
        )
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .h(px(HISTORY_LINE_H))
        .px(px(24.))
        .border_t_1()
        .border_color(drawn.line)
        .text_size(px(ui::TEXT))
        .text_color(drawn.ink_3)
        .hover(move |s| s.bg(hover))
        .when(reporting, |line| {
            line.child(note_bounds(&self.placed, |placed, at| {
                placed.line = Some(at)
            }))
        })
        .child(probe("focus-history", 0))
        .child(icons::icon(icons::menu::HISTORY, ui::ICON, drawn.ink_3))
        .child(
            div()
                .font_weight(ui::SEMIBOLD)
                .text_color(drawn.ink)
                .child(trc("focus sessions", "History")),
        )
        .child(div().child(today_glance(&self.history_stats)))
        .child(div().flex_1())
        .child(week_bars(&self.history_stats.last_7_days, &drawn))
        .child(icons::icon(icons::menu::RIGHT, ui::ICON, drawn.ink_3))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| {
            page.history_open = true;
            page.scroll.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        }));
        let history_open = self.history_open && !quiet;
        let body = match history_open {
            true => self.history_page(&theme, cx),
            false => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                // Behind the timer, down to the History line, which stays
                // plain so its words read. The sheet's corner is square in
                // Quiet view.
                .children(
                    look.picture(theme.dark, if quiet { 0. } else { ui::R_POP })
                        .map(|picture| {
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .bottom(px(if quiet { 0. } else { HISTORY_LINE_H }))
                                .child(picture)
                        }),
                )
                .child(card)
                .when(!quiet, |el| {
                    let foot = (look != Look::Plain).then_some(drawn.well);
                    el.child(
                        div()
                            .flex_none()
                            .when_some(foot, |el, foot| el.bg(foot))
                            .child(history_line),
                    )
                })
                .into_any_element(),
        };
        let dialog = self.dialog(&theme, window, cx);
        div()
            .key_context(CONTEXT)
            .id("focus-page")
            .role(Role::Main)
            .aria_label(tr("Focus"))
            .track_focus(&self.focus)
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| {
                if page.popup.is_none() {
                    page.quiet_view = false;
                    page.history_open = false;
                    page.scroll.set_offset(gpui::point(px(0.), px(0.)));
                }
                page.close_popup(window, cx)
            }))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(body)
            .children(dialog)
            .when(reporting && !history_open, |page| {
                // Last, so the card and the line have noted where they are.
                let placed = self.placed.clone();
                page.child(
                    canvas(
                        move |bounds, window, cx| {
                            let Placed {
                                card: Some(card),
                                line: Some(line),
                            } = placed.get()
                            else {
                                return;
                            };
                            let at = |v: Pixels| f32::from(v);
                            let top = bounds.origin.y;
                            FocusReport::observe_focus_layout(
                                cx,
                                FocusLayout {
                                    page: (at(bounds.size.width), at(bounds.size.height)),
                                    card: (at(card.size.width), at(card.size.height)),
                                    line_top: at(line.origin.y - top),
                                    line_bottom: at(line.origin.y + line.size.height - top),
                                    scale: window.scale_factor(),
                                },
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_timer_state_shows_its_buttons_in_order() {
        let face = |state, phase| Face {
            state,
            phase,
            seconds: 0,
        };
        let shown: Vec<Vec<(Verb, &str, bool)>> = [
            face(FaceState::Idle, None),
            face(FaceState::Running, Some(Phase::Focus)),
            face(FaceState::Running, Some(Phase::ShortBreak)),
            face(FaceState::Paused, Some(Phase::Focus)),
            face(FaceState::Paused, None),
            face(FaceState::Waiting, Some(Phase::Focus)),
            face(FaceState::Waiting, Some(Phase::ShortBreak)),
            face(FaceState::Waiting, Some(Phase::LongBreak)),
            face(FaceState::Finished, None),
        ]
        .iter()
        .map(|face| {
            timer_controls(face)
                .iter()
                .map(|c| (c.verb, c.label, c.primary))
                .collect()
        })
        .collect();
        let stop = (Verb::Stop, "End session", false);
        let reset = (Verb::Reset, "Reset", false);
        assert_eq!(
            shown,
            vec![
                vec![(Verb::Start, "Start", true)],
                vec![(Verb::Pause, "Pause", false), stop, reset],
                vec![(Verb::Pause, "Pause", false), stop, reset],
                vec![(Verb::Resume, "Resume", true), stop, reset],
                vec![(Verb::Resume, "Resume", true), stop, reset],
                vec![(Verb::StartNext, "Start focus", true), stop, reset],
                vec![(Verb::StartNext, "Start break", true), stop, reset],
                vec![(Verb::StartNext, "Start break", true), stop, reset],
                vec![(Verb::Stop, "End session", true)],
            ]
        );
    }

    #[test]
    fn the_status_line_names_the_interval_of_the_cycle() {
        let face = |state, phase| Face {
            state,
            phase,
            seconds: 0,
        };
        let running = face(FaceState::Running, Some(Phase::Focus));
        let line =
            |state: &str, interval: Option<&str>| (state.to_owned(), interval.map(str::to_owned));
        assert_eq!(
            status_text(face(FaceState::Idle, None), Mode::Pomodoro, 0, 4),
            line("Ready", Some("Interval 1 of 4"))
        );
        assert_eq!(
            status_text(face(FaceState::Idle, None), Mode::Countdown, 0, 4),
            line("Ready", None)
        );
        assert_eq!(
            status_text(running, Mode::Pomodoro, 1, 4),
            line("Focus", Some("Interval 2 of 4"))
        );
        assert_eq!(
            status_text(running, Mode::Pomodoro, 5, 4),
            line("Focus", Some("Interval 4 of 4")),
            "a cycle shortened since never reads past its end"
        );
        assert_eq!(
            status_text(running, Mode::Countdown, 0, 4),
            line("Countdown", None)
        );
        assert_eq!(
            status_text(
                face(FaceState::Running, Some(Phase::ShortBreak)),
                Mode::Pomodoro,
                1,
                4
            ),
            line("Short break", None)
        );
    }

    #[test]
    fn the_bar_fills_with_the_interval_and_a_stopwatch_has_none() {
        let running = FaceState::Running;
        assert_eq!(
            progress(Mode::Pomodoro, running, Some(300_000), Some(1_200_000)),
            Some(0.2)
        );
        assert_eq!(
            progress(Mode::Pomodoro, FaceState::Idle, None, None),
            Some(0.)
        );
        assert_eq!(
            progress(Mode::Countdown, FaceState::Finished, None, None),
            Some(1.)
        );
        assert_eq!(progress(Mode::Stopwatch, running, Some(5_000), None), None);
    }

    #[test]
    fn history_is_one_line_with_today_and_a_total_for_each_day() {
        assert_eq!(
            today_summary(Some((4_800_000, 3))),
            "Today: 1 h 20 min in 3 sessions"
        );
        assert_eq!(
            today_summary(Some((1_500_000, 1))),
            "Today: 25 min in 1 session"
        );
        assert_eq!(today_summary(None), "Today: no sessions yet");
        assert_eq!(day_total(600_000, 2), "10 min in 2 sessions");
        let today = |today_ms, today_sessions| HistoryStats {
            today_ms,
            today_sessions,
            ..HistoryStats::default()
        };
        assert_eq!(
            today_glance(&today(4_800_000, 3)),
            "Today \u{b7} 1 h 20 min \u{b7} 3 sessions"
        );
        assert_eq!(
            today_glance(&today(1_500_000, 1)),
            "Today \u{b7} 25 min \u{b7} 1 session"
        );
        assert_eq!(
            today_glance(&today(0, 0)),
            "Today \u{b7} 0 min \u{b7} 0 sessions"
        );
        assert_eq!(span(1_000), "1 sec");
        assert_eq!(span(0), "0 min");
    }

    #[test]
    fn focused_time_reads_in_minutes_and_hours() {
        let read: Vec<String> = [0, 29_999, 30_000, 89_999, 1_500_000, 3_600_000, 3_930_000]
            .into_iter()
            .map(minutes)
            .collect();
        assert_eq!(
            read,
            vec![
                "<1 min",
                "<1 min",
                "1 min",
                "1 min",
                "25 min",
                "1 h",
                "1 h 6 min"
            ]
        );
    }

    #[test]
    fn a_setting_steps_by_one_to_ten_then_by_five_within_its_range() {
        let walk = |setting: Setting, from: u16, up: bool, steps: usize| {
            let mut value = from;
            let mut seen = vec![];
            for _ in 0..steps {
                value = setting.step(value, up);
                seen.push(value);
            }
            seen
        };
        assert_eq!(
            walk(Setting::Focus, 25, false, 6),
            vec![20, 15, 10, 9, 8, 7]
        );
        assert_eq!(walk(Setting::Focus, 8, true, 4), vec![9, 10, 15, 20]);
        assert_eq!(walk(Setting::Focus, 12, true, 1), vec![15]);
        assert_eq!(walk(Setting::Focus, 12, false, 1), vec![10]);
        assert_eq!(walk(Setting::Focus, 2, false, 3), vec![1, 1, 1]);
        assert_eq!(walk(Setting::Focus, 175, true, 3), vec![180, 180, 180]);
        assert_eq!(walk(Setting::Countdown, 595, true, 2), vec![600, 600]);
        assert_eq!(walk(Setting::LongEvery, 11, true, 3), vec![12, 12, 12]);
        assert_eq!(walk(Setting::LongEvery, 3, false, 2), vec![2, 2]);
        let prefs = Setting::LongEvery.set(&Prefs::DEFAULT, 2).unwrap();
        assert_eq!(
            (prefs.focus_min(), prefs.long_every(), prefs.sound()),
            (25, 2, true)
        );
    }

    #[test]
    fn a_history_line_shows_two_plain_chips_or_one_before_its_more_chip() {
        let chip = |n: u8, trashed: bool| Chip {
            space: SpaceId::from_bytes(&[n; 16]).unwrap(),
            title: format!("Space {n}").into(),
            trashed,
            line: None,
        };
        let shown: Vec<usize> = [
            vec![],
            vec![chip(1, true)],
            vec![chip(1, false), chip(2, false)],
            vec![chip(1, false), chip(2, true)],
            vec![chip(1, false), chip(2, false), chip(3, false)],
        ]
        .iter()
        .map(|chips| inline_chips(chips))
        .collect();
        assert_eq!(shown, vec![0, 1, 2, 1, 1]);
    }

    #[test]
    fn history_groups_sessions_by_the_local_day_they_started() {
        use flumen_model::{Change, Library, Page, Snapshot, UiState};
        let mut library: Library<Vec<Vec<Change>>> = Library::open(
            Snapshot {
                ui: UiState::new(Page::Focus, None),
                ..Snapshot::default()
            },
            vec![],
            Timestamp::from_millis(0),
        );
        let day = 86_400_000;
        let at = |ms: i64| Timestamp::from_millis(ms);
        for start in [day - 120_000, day + 3_600_000, day + 7_200_000] {
            let _ = library.start_timer(at(start));
            let _ = library.stop_timer(at(start + 60_000));
        }
        let utc = |at: Timestamp| LocalTime {
            day: Day::from_days(at.as_millis().div_euclid(day) as i32),
            hour: (at.as_millis().rem_euclid(day) / 3_600_000) as u16,
            minute: (at.as_millis().rem_euclid(3_600_000) / 60_000) as u16,
        };
        type Started = (u16, u16, i64);
        let days: Vec<(i32, Vec<Started>)> = by_day(library.history(), utc)
            .into_iter()
            .map(|(day, sessions)| {
                (
                    day.days(),
                    sessions
                        .into_iter()
                        .map(|(at, s)| (at.hour, at.minute, s.worked_ms()))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            days,
            vec![
                (1, vec![(2, 0, 60_000), (1, 0, 60_000)]),
                (0, vec![(23, 58, 60_000)]),
            ]
        );
    }

    #[test]
    fn history_stats_count_today_week_and_streaks() {
        let today = Day::from_civil(2026, 11, 22).unwrap();
        let totals = vec![
            (today, 3_000_000, 2),
            (today.plus(-1), 1_500_000, 1),
            (today.plus(-2), 1_800_000, 1),
            // gap on day -3
            (today.plus(-5), 600_000, 1),
            (today.plus(-6), 600_000, 1),
            (today.plus(-7), 600_000, 1),
            (today.plus(-8), 600_000, 1),
        ];
        let stats = compute_stats(&totals, today);
        assert_eq!(stats.today_ms, 3_000_000);
        assert_eq!(stats.today_sessions, 2);
        assert_eq!(stats.week_ms, 7_500_000);
        assert_eq!(stats.week_sessions, 6);
        assert_eq!(stats.streak_days, 3);
        assert_eq!(stats.best_streak, 4);
        assert_eq!(stats.last_7_days.len(), 7);
        assert_eq!(stats.last_7_days[6], (today, 3_000_000, 2));

        // Yesterday-only streak still counts as active until today ends.
        let yesterday_only = vec![(today.plus(-1), 1_500_000, 1), (today.plus(-2), 900_000, 1)];
        let stats = compute_stats(&yesterday_only, today);
        assert_eq!(stats.today_sessions, 0);
        assert_eq!(stats.streak_days, 2);
        assert_eq!(stats.best_streak, 2);
    }

    #[test]
    fn session_time_range_shows_end_time_only_when_it_advances() {
        let d = Day::from_civil(2026, 11, 22).unwrap();
        let t = |h, m| LocalTime {
            day: d,
            hour: h,
            minute: m,
        };
        assert_eq!(
            session_time_range(t(14, 5), Some(t(14, 30))),
            "14:05 \u{2013} 14:30"
        );
        assert_eq!(session_time_range(t(14, 5), Some(t(14, 5))), "14:05");
        assert_eq!(session_time_range(t(14, 5), None), "14:05");
    }
}
