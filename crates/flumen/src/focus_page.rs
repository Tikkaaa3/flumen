//! The Focus page: the timer's time, its mode, its buttons, what the
//! session works on, the settings behind the gear, and the history of
//! sessions by day.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::Instant;

use flumen_model::{
    Day, Ending, FocusSession, Mode, Page, Phase, Prefs, SessionId, SpaceId, TaskId, Timestamp,
    Weekday,
};
use gpui::{
    Action, Anchor, AnyElement, App, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding,
    Pixels, Role, ScrollHandle, SharedString, Stateful, Toggled, Window, canvas, div, prelude::*,
    px,
};

use crate::clock::Clock;
use crate::keys;
use crate::motion::{self, Tween};
use crate::picker::{self, Dismissed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{
    self, CAPTION_FONT, GLYPH_ADD, GLYPH_CLOCK, GLYPH_CLOSE, GLYPH_LINK, LocalTime,
};
use crate::replay::{self, probe};
use crate::report::{
    FaceSnapshot, FocusLayout, FocusReport, HistoryDayLine, HistoryRowLine, HistorySnapshot,
};
use crate::shell::AppLibrary;
use crate::tasks::{Chip, Dismiss, chip_frame, dates, space_chip};
use crate::theme::Theme;
use crate::ticker::{Face, FaceState, Ticker, mode_key, state_key, task_titles, timer_verb};

const CONTEXT: &str = "Focus";

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some(CONTEXT))]);
}

/// The gear's glyph in Segoe Fluent Icons.
pub const GLYPH_SETTINGS: &str = "\u{E713}";
/// Chip probes are numbered ten per history row.
const CHIPS_PER_ROW: usize = 10;
/// How far the buttons beside a countdown move its time.
const COUNTDOWN_STEP_MS: i64 = 60_000;
/// How many sessions the history draws before **Show older sessions**.
const HISTORY_PAGE: usize = 100;
/// The scroll's first day card, after the fold and the overview.
const HISTORY_FIRST_CHILD: usize = 2;

/// For a child of the scroll, its height when it was last laid out more
/// than a viewport away from what shows, or `None` when it is near or
/// has not been laid out yet.
fn far_children(scroll: &ScrollHandle) -> impl Fn(usize) -> Option<Pixels> + '_ {
    let view = scroll.bounds();
    let offset = scroll.offset().y;
    let margin = view.size.height;
    let top = view.top() - offset - margin;
    let bottom = view.bottom() - offset + margin;
    move |ix| {
        let child = scroll.bounds_for_item(ix)?;
        let far = margin > px(0.) && (child.bottom() < top || child.top() > bottom);
        far.then_some(child.size.height)
    }
}
/// The History line at the foot of the page, under the card.
const HISTORY_LINE_H: f32 = 52.;
/// A task's glyph in Segoe Fluent Icons, as the rail's Tasks has.
const GLYPH_TASK: &str = "\u{E9D5}";
/// Studying's glyph in Segoe Fluent Icons, as the notes list's Study has.
const GLYPH_STUDY: &str = "\u{E7BE}";

enum Popup {
    Settings,
    Task(Entity<Picker>),
    Spaces(Entity<Picker>),
    /// Every Space chip of a history session.
    Chips(SessionId),
}

/// Where a popup opens from.
#[derive(Clone, Copy)]
enum Place {
    Gear,
    Task,
    Spaces,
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
            HistoryFilter::All => "All",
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
    focused: String,
    mode: Mode,
    ending: Option<Ending>,
    task: Option<SharedString>,
    chips: Vec<Chip>,
}

/// One local day's grouped sessions in Focus History.
struct HistoryDay {
    heading: String,
    total_ms: i64,
    session_count: usize,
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
    /// The page, which scrolls from the card down into the history.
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
            Setting::Focus => "Focus",
            Setting::ShortBreak => "Short break",
            Setting::LongBreak => "Long break",
            Setting::LongEvery => "Long break every",
            Setting::Countdown => "Countdown",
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
            Setting::LongEvery => format!("{value} intervals"),
            _ => format!("{value} min"),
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
        Prefs::new(
            values[0],
            values[1],
            values[2],
            u8::try_from(values[3]).ok()?,
            values[4],
            prefs.sound(),
            prefs.notify(),
        )
        .map(|next| {
            next.with_reminder_mode(prefs.reminder_mode())
                .with_hold_reminders_in_focus(prefs.hold_reminders_in_focus())
                .with_move_every_min(prefs.move_every_min())
        })
    }
}

/// Focused time as a person reads it: `25 min`, `1 h 5 min`, or `<1 min`.
pub fn minutes(ms: i64) -> String {
    if ms < 30_000 {
        return "<1 min".into();
    }
    let total = (ms + 30_000) / 60_000;
    match (total / 60, total % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// A day's line in the history: its focused time and how many sessions,
/// such as `1 h 20 min in 3 sessions`.
fn day_total(ms: i64, sessions: usize) -> String {
    let noun = if sessions == 1 { "session" } else { "sessions" };
    format!("{} in {sessions} {noun}", minutes(ms))
}

/// Short 2-letter label for a weekday on the 7-day focus chart.
fn weekday_short(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "Mo",
        Weekday::Tuesday => "Tu",
        Weekday::Wednesday => "We",
        Weekday::Thursday => "Th",
        Weekday::Friday => "Fr",
        Weekday::Saturday => "Sa",
        Weekday::Sunday => "Su",
    }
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
        Some((ms, sessions)) if sessions > 0 => format!("Today: {}", day_total(ms, sessions)),
        _ => "Today: no sessions yet".into(),
    }
}

/// Today at a glance on the History line, such as `Today 1 h 20 min · 3
/// sessions`.
fn today_glance(stats: &HistoryStats) -> String {
    match stats.today_sessions {
        0 => "Today \u{b7} no sessions yet".into(),
        1 => format!("Today {} \u{b7} 1 session", minutes(stats.today_ms)),
        n => format!("Today {} \u{b7} {n} sessions", minutes(stats.today_ms)),
    }
}

pub fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Pomodoro => "Pomodoro",
        Mode::Stopwatch => "Stopwatch",
        Mode::Countdown => "Countdown",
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

const STOP: Control = control(Verb::Stop, "End session", false);
const RESET: Control = control(Verb::Reset, "Reset", false);
const IDLE: [Control; 1] = [control(Verb::Start, "Start", true)];
const FINISHED: [Control; 1] = [control(Verb::Stop, "End session", true)];
const RUNNING: [Control; 3] = [control(Verb::Pause, "Pause", false), STOP, RESET];
const PAUSED: [Control; 3] = [control(Verb::Resume, "Resume", true), STOP, RESET];
const WAITING_FOCUS: [Control; 3] = [control(Verb::StartNext, "Start focus", true), STOP, RESET];
const WAITING_BREAK: [Control; 3] = [control(Verb::StartNext, "Start break", true), STOP, RESET];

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
                // it was scrolled to, and timer tweens snap to live state.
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
            popup_keys: cx.focus_handle(),
            popup: None,
            history: vec![],
            history_stats: HistoryStats::default(),
            history_filter: HistoryFilter::All,
            today_line: String::new(),
            history_shown: HISTORY_PAGE,
            history_more: false,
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

    fn open_task_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                "Find a task",
                "No open task matches.",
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
        });
        cx.subscribe(&picker, |page, _, picked: &Picked, cx| {
            if let PickKey::Task(task) = picked.key {
                page.pick_task(task, picked.checked, cx);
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
        let picker = cx.new(|cx| {
            Picker::new(
                "Find a note",
                "No note matches.",
                ("picker-field", "picker-item"),
                move |query, cx| {
                    let library = library.read(cx);
                    let picked = library.timer().picks().spaces();
                    picker::space_rows(library, query, |space| picked.contains(&space), cx)
                },
                window,
                cx,
            )
        });
        cx.subscribe(&picker, |page, _, picked: &Picked, cx| {
            if let PickKey::Space(space) = picked.key {
                let mut spaces = page.library.read(cx).timer().picks().spaces().clone();
                if picked.checked {
                    spaces.remove(&space);
                } else {
                    spaces.insert(space);
                }
                page.set_spaces(spaces, cx);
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

    /// The open popup's frame, when it opens from `place`.
    fn popup_from(
        &self,
        place: Place,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (body, anchor) = match (&self.popup, place) {
            (Some(Popup::Settings), Place::Gear) => (self.settings(theme, cx), Anchor::TopRight),
            (Some(Popup::Task(picker)), Place::Task) => {
                (picker.clone().into_any_element(), Anchor::TopLeft)
            }
            (Some(Popup::Spaces(picker)), Place::Spaces) => {
                (picker.clone().into_any_element(), Anchor::TopRight)
            }
            _ => return None,
        };
        let frame = popup_frame(body, anchor, theme, cx, |page, _, cx| {
            page.popup = None;
            cx.notify();
        });
        let at = div().absolute().top_full();
        Some(
            match anchor {
                Anchor::TopLeft => at.left_0(),
                _ => at.right_0(),
            }
            .child(frame)
            .into_any_element(),
        )
    }

    fn settings(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("timer-settings")
            .role(Role::Dialog)
            .aria_label("Timer settings")
            .track_focus(&self.popup_keys)
            .w(px(320.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child("Lengths apply from the next interval."),
            )
            .children(timer_settings(&self.library, false, theme, cx))
            .into_any_element()
    }

    /// The card's top: the mode switch, centred, with the gear and its
    /// panel in the top-right corner. The gear comes first, so `Tab` reaches
    /// it before the modes, as it did when it sat in the page's header.
    fn card_top(
        &self,
        mode: Option<Mode>,
        idle: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings_open = matches!(self.popup, Some(Popup::Settings));
        let gear = div()
            .absolute()
            .top(px(14.))
            .right(px(14.))
            .child(
                icon_button("focus-gear", GLYPH_SETTINGS, "Timer settings", theme)
                    .size(px(34.))
                    .rounded(px(9.))
                    .text_size(px(16.))
                    .aria_expanded(settings_open)
                    .when(settings_open, |gear| gear.bg(theme.selected))
                    .child(probe("focus-gear", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.popup = match page.popup {
                            Some(Popup::Settings) => None,
                            _ => Some(Popup::Settings),
                        };
                        // So Escape closes the menu, and Tab reaches its items.
                        window.focus(&page.popup_keys, cx);
                        cx.notify();
                    })),
            )
            .children(self.popup_from(Place::Gear, theme, cx));
        let modes: Vec<_> = Mode::ALL
            .into_iter()
            .enumerate()
            .map(|(k, each)| {
                let selected = Some(each) == mode;
                let hover = theme.hover;
                keys::tab_stop(
                    div().id(SharedString::from(format!("mode-{}", mode_key(each)))),
                    Role::Tab,
                    mode_label(each),
                    theme,
                )
                .aria_selected(selected)
                .relative()
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(16.))
                .rounded(px(7.))
                .text_size(px(13.))
                // The timer mode you're in is a raised segment of the
                // switch's soft track.
                .when(selected, |tab| {
                    tab.bg(theme.surface)
                        .text_color(theme.text)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .shadow(vec![gpui::BoxShadow {
                            color: gpui::black().opacity(0.08),
                            offset: gpui::point(px(0.), px(1.)),
                            blur_radius: px(2.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                })
                .when(!selected, |tab| tab.text_color(theme.muted))
                .when(!selected && idle, |tab| tab.hover(move |s| s.bg(hover)))
                .when(!idle, |tab| tab.opacity(0.6))
                .child(probe("focus-mode", k))
                .child(mode_label(each))
                .when(idle, |tab| {
                    // The picked mode's tab takes it back, so no mode is picked.
                    tab.on_click(cx.listener(move |page, _, _, cx| {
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
            .justify_center()
            .w_full()
            .pt(px(18.))
            .child(gear)
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .p(px(3.))
                    .rounded(px(10.))
                    .bg(theme.desk)
                    .children(modes),
            )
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
        let stepper = |id: &'static str, label: &'static str, by_ms: i64, name: &'static str| {
            let hover = theme.hover;
            keys::tab_stop(div().id(id), Role::Button, name, theme)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(px(40.))
                .min_w(px(68.))
                .px(px(12.))
                .rounded(px(20.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.5))
                .text_color(theme.muted)
                .hover(move |s| s.bg(hover))
                .child(probe(id, 0))
                .child(label)
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.library.update(cx, |library, cx| {
                        library.change_countdown(by_ms);
                        cx.notify();
                    });
                }))
        };
        // Beside the time, as a countdown's time can still change before Start.
        let steppers = (idle && mode == Some(Mode::Countdown)).then(|| {
            (
                stepper(
                    "focus-time-less",
                    "\u{2212}1 min",
                    -COUNTDOWN_STEP_MS,
                    "One minute less",
                ),
                stepper(
                    "focus-time-more",
                    "+1 min",
                    COUNTDOWN_STEP_MS,
                    "One minute more",
                ),
            )
        });
        let (less, more) = steppers.unzip();
        let buttons: Vec<AnyElement> = timer_controls(&face)
            .iter()
            .enumerate()
            .map(|(k, control)| {
                let verb = control.verb;
                // The first button is the state's main action (Start, Pause,
                // Resume, the next interval, or End session), filled in the
                // accent colour.
                let main = k == 0;
                let button = match (main, verb) {
                    (true, _) => filled(verb.probe(), control.label, theme),
                    (false, Verb::Reset) => quiet(verb.probe(), control.label, theme),
                    (false, _) => secondary(verb.probe(), control.label, theme),
                };
                button
                    .h(px(44.))
                    .items_center()
                    .px(px(22.))
                    .rounded(px(12.))
                    .text_size(px(14.5))
                    .when(main, |button| {
                        button
                            .min_w(px(140.))
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        verb.run(&page.library, cx);
                        if verb == Verb::Start {
                            page.show_session_note(cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        let status_color = motion::lerp_hsla(theme.faint, theme.accent, active_blend);
        // A running timer shows a small dot before its status.
        let dot = (face.state == FaceState::Running).then(|| {
            div()
                .flex_none()
                .size(px(7.))
                .rounded(px(3.5))
                .bg(theme.accent)
        });
        let mut parts = vec![
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(status_color)
                .children(dot)
                .child(status)
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(px(30.))
                .children(less)
                .child(
                    div()
                        .text_size(px(digits))
                        .line_height(px(digits))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(face.time()),
                )
                .children(more)
                .into_any_element(),
        ];
        if let Some(done) = progress {
            parts.push(
                div()
                    .w(px(440.))
                    .max_w_full()
                    .h(px(3.))
                    .rounded(px(2.))
                    .bg(theme.border)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(done))
                            .rounded(px(2.))
                            .bg(theme.accent),
                    )
                    .into_any_element(),
            );
        }
        parts.push(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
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
        let hover = theme.hover;
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(30.))
            .pl(px(11.))
            .pr(px(6.))
            .rounded(px(15.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(13.))
            .child(probe("focus-task-chip", ix))
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(GLYPH_TASK),
            )
            .child(
                div()
                    .max_w(px(260.))
                    .truncate()
                    .when(!live, |title| title.line_through().text_color(theme.muted))
                    .child(title.clone()),
            )
            .when(!live, |chip| {
                chip.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child("Deleted"),
                )
            })
            .child(
                keys::tab_stop(
                    div().id(SharedString::from(format!("focus-task-clear-{id}"))),
                    Role::Button,
                    format!("Take {title} off the session"),
                    theme,
                )
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded(px(9.))
                .font_family(CAPTION_FONT)
                .text_size(px(8.))
                .text_color(theme.muted)
                .hover(move |s| s.bg(hover))
                .child(GLYPH_CLOSE)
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
        let hover = theme.hover;
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(30.))
            .pl(px(8.))
            .pr(px(6.))
            .rounded(px(15.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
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
            .child(space_chip(
                &self.library,
                "picks".into(),
                chip,
                ("focus-space-chip", "focus-space-restore", ix),
                theme,
            ))
            .child(
                keys::tab_stop(
                    div().id(SharedString::from(format!("focus-space-clear-{id}"))),
                    Role::Button,
                    format!("Take {title} off the session"),
                    theme,
                )
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded(px(9.))
                .font_family(CAPTION_FONT)
                .text_size(px(8.))
                .text_color(theme.muted)
                .hover(move |s| s.bg(hover))
                .child(GLYPH_CLOSE)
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
            true => "Choose a task",
            false => "Add a task",
        };
        let hover = theme.hover;
        // A text action in the link blue, with a glyph before its word, as
        // `+ Task` and `Note` are on the Working on line.
        let glyph_action =
            |id: &'static str, glyph: &'static str, word: &'static str, name: &'static str| {
                keys::tab_stop(div().id(id), Role::Button, name, theme)
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .text_size(px(13.))
                    .text_color(theme.link)
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .font_family(CAPTION_FONT)
                            .text_size(px(11.))
                            .child(glyph),
                    )
                    .child(word)
                    .child(probe(id, 0))
                    .cursor_pointer()
            };
        let task_button = glyph_action("focus-task", GLYPH_ADD, "Task", label)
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
        // A quieter link on the line under the chips.
        let small_link = |id: &'static str, name: &'static str| {
            keys::tab_stop(div().id(id), Role::Button, name, theme)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px(px(4.))
                .rounded(px(6.))
                .text_size(px(12.5))
                .text_color(theme.link)
                .hover(move |s| s.bg(hover))
                .child(probe(id, 0))
                .cursor_pointer()
        };
        let study_button = (!study_spaces.is_empty()).then(|| {
            let spaces = study_spaces;
            small_link("focus-study-cards", "Study cards in linked notes")
                .child(
                    div()
                        .font_family(CAPTION_FONT)
                        .text_size(px(12.))
                        .child(GLYPH_STUDY),
                )
                .child("Study cards")
                .on_click(move |_, window, cx| {
                    window.dispatch_action(
                        crate::shell::StudySpaces {
                            title: "Focus session".to_owned(),
                            spaces: spaces.clone(),
                        }
                        .boxed_clone(),
                        cx,
                    );
                })
        });
        let due_button = small_link("focus-study-due", "Study due cards")
            .child("Study due cards")
            .on_click(|_, window, cx| {
                window.dispatch_action(crate::shell::StudyDue.boxed_clone(), cx);
            });
        let task_popup = self.popup_from(Place::Task, theme, cx);
        let spaces_open = matches!(self.popup, Some(Popup::Spaces(_)));
        let spaces_popup = self.popup_from(Place::Spaces, theme, cx);
        let note_button = glyph_action("focus-spaces", GLYPH_LINK, "Note", "Add a note")
            .aria_expanded(spaces_open)
            .when(spaces_open, |button| button.bg(theme.selected))
            .on_click(cx.listener(|page, _, window, cx| page.open_space_picker(window, cx)));
        // The chips, then `+ Task`. The button comes first in the tree, so
        // `Tab` reaches it before the chips, as it always has, and the row
        // runs in reverse to draw it after them.
        let picks = div()
            .flex()
            .flex_row_reverse()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .child(task_button)
                    .children(task_popup),
            )
            .when(!task_chips.is_empty() || !chips.is_empty(), |row| {
                row.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .items_center()
                        .gap(px(6.))
                        .children(task_chips)
                        .children(chips),
                )
            });
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .mt(px(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .items_center()
                    .gap(px(6.))
                    .max_w(px(640.))
                    .child(
                        div()
                            .mr(px(4.))
                            .text_size(px(12.5))
                            .text_color(theme.faint)
                            .child("Working on"),
                    )
                    .child(picks)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .child(note_button)
                            .children(spaces_popup),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .items_center()
                    .gap(px(14.))
                    .text_size(px(12.5))
                    .text_color(theme.faint)
                    .children(study_button)
                    .child(due_button)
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
            day_totals.push((day, total_ms, sessions.len()));
            if day == today {
                today_line = today_summary(Some((total_ms, sessions.len())));
            }
            let mut rows = vec![];
            let mut day_sessions = vec![];
            let mut filtered_day_ms = 0i64;
            let mut filtered_day_count = 0usize;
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
                    filtered_day_ms += session.worked_ms();
                    filtered_day_count += 1;
                    if shown_count < self.history_shown {
                        day_sessions.push(HistorySession {
                            nth,
                            id: session.id(),
                            time,
                            range,
                            focused: minutes(session.worked_ms()),
                            mode: session.mode(),
                            ending: session.ending(),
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
                    heading: heading.clone(),
                    total_ms: filtered_day_ms,
                    session_count: filtered_day_count,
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
                .aria_label("Spaces in this session")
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
                    format!("{hidden} more Spaces"),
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
        let day_ix = self.history.iter().position(|day| {
            day.sessions
                .iter()
                .any(|session| Some(session.id) == keys_in)
        });
        // Children of `#focus-scroll`: 0 = fold, 1 = history header/stats,
        // 2.. = day cards.
        if let Some(day_ix) = day_ix {
            self.scroll.scroll_to_item(day_ix + 2);
        }
    }

    /// The History line's small chart of the last 7 days' focused time,
    /// today last and in full colour, each day's total in its tooltip.
    fn week_bars(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stats = &self.history_stats;
        if stats.total_sessions == 0 {
            return None;
        }
        let today = Clock::today(cx);
        let peak = stats
            .last_7_days
            .iter()
            .map(|(_, ms, _)| *ms)
            .max()
            .unwrap_or(0);
        let bars = stats
            .last_7_days
            .iter()
            .enumerate()
            .map(|(k, &(day, ms, count))| {
                let height = match ms > 0 && peak > 0 {
                    true => 4. + 14. * (ms as f32 / peak as f32).clamp(0., 1.),
                    false => 3.,
                };
                let color = match (ms > 0, day == today) {
                    (false, _) => theme.border,
                    (true, true) => theme.accent,
                    (true, false) => theme.accent.opacity(0.42),
                };
                let heading = dates::past_heading(day, today);
                let tip: SharedString = match count {
                    0 => format!("{heading}: no sessions"),
                    n => format!("{heading}: {}", day_total(ms, n)),
                }
                .into();
                div()
                    .id(("focus-history-day", k))
                    .relative()
                    .flex()
                    .items_end()
                    .justify_center()
                    .w(px(8.))
                    .h(px(18.))
                    .child(probe("focus-history-day", k))
                    .child(div().w(px(5.)).h(px(height)).rounded(px(1.5)).bg(color))
                    .tooltip(move |_, cx| cx.new(|_| FocusTip(tip.clone())).into())
            });
        Some(
            div()
                .flex()
                .flex_none()
                .items_end()
                .h(px(18.))
                .children(bars)
                .into_any_element(),
        )
    }

    /// Top of the History section: title, mode filter tabs, and (when sessions
    /// exist) the KPI overview + 7-day chart.
    fn history_overview(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hover = theme.hover;
        let filter_tabs = HistoryFilter::ALL.into_iter().map(|filter| {
            let active = self.history_filter == filter;
            keys::tab_stop(div().id(filter.key()), Role::Tab, filter.label(), theme)
                .aria_selected(active)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(11.))
                .rounded(px(6.))
                .text_size(px(12.))
                .when(active, |tab| {
                    tab.bg(theme.selected)
                        .text_color(theme.text)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(!active, |tab| {
                    tab.text_color(theme.muted).hover(move |s| s.bg(hover))
                })
                .child(filter.label())
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.history_filter = filter;
                    page.history_shown = HISTORY_PAGE;
                    cx.notify();
                }))
        });

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Focus History"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.faint)
                            .child("Completed sessions and daily focus totals"),
                    ),
            )
            .when(self.history_stats.total_sessions > 0, |row| {
                row.child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .p(px(2.5))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface)
                        .children(filter_tabs),
                )
            });

        let stats = &self.history_stats;
        let summary = (stats.total_sessions > 0).then(|| {
            let today_value = if stats.today_sessions > 0 {
                minutes(stats.today_ms)
            } else {
                "0 min".to_owned()
            };
            let today_sub = match stats.today_sessions {
                0 => "Ready for a session".to_owned(),
                1 => "1 session".to_owned(),
                n => format!("{n} sessions"),
            };

            let week_value = if stats.week_sessions > 0 {
                minutes(stats.week_ms)
            } else {
                "0 min".to_owned()
            };
            let week_active_days = stats
                .last_7_days
                .iter()
                .filter(|(_, _, count)| *count > 0)
                .count();
            let week_sub = match (stats.week_sessions, week_active_days) {
                (0, _) => "No sessions this week".to_owned(),
                (1, _) => "1 session".to_owned(),
                (n, days) if days > 0 => {
                    format!(
                        "{n} sessions \u{00b7} {}/day",
                        minutes(stats.week_ms / days as i64)
                    )
                }
                (n, _) => format!("{n} sessions"),
            };

            let streak_value = match stats.streak_days {
                0 => "0 days".to_owned(),
                1 => "1 day".to_owned(),
                n => format!("{n} days"),
            };
            let streak_sub = if stats.streak_days == 0 {
                if stats.best_streak > 0 {
                    format!(
                        "Best: {} {}",
                        stats.best_streak,
                        if stats.best_streak == 1 {
                            "day"
                        } else {
                            "days"
                        }
                    )
                } else {
                    "Focus today to start".to_owned()
                }
            } else if stats.best_streak > stats.streak_days {
                format!("Best: {} days", stats.best_streak)
            } else {
                "Personal best".to_owned()
            };

            let stat_col = |label: &'static str, value: String, sub: String, accent: bool| {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.faint)
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if accent { theme.accent } else { theme.text })
                            .truncate()
                            .child(value),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .truncate()
                            .child(sub),
                    )
            };

            let kpi_card = div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_stretch()
                .gap(px(16.))
                .px(px(18.))
                .py(px(15.))
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .child(stat_col(
                    "TODAY",
                    today_value,
                    today_sub,
                    stats.today_sessions > 0,
                ))
                .child(div().w(px(1.)).bg(theme.edge))
                .child(stat_col("LAST 7 DAYS", week_value, week_sub, false))
                .child(div().w(px(1.)).bg(theme.edge))
                .child(stat_col(
                    "STREAK",
                    streak_value,
                    streak_sub,
                    stats.streak_days > 0,
                ));

            // Compact 7-day vertical bar chart.
            let peak_ms = stats
                .last_7_days
                .iter()
                .map(|(_, ms, _)| *ms)
                .max()
                .unwrap_or(0);
            let peak_label = if peak_ms > 0 {
                format!("Peak {}", minutes(peak_ms))
            } else {
                "No activity".to_owned()
            };
            let today = Clock::today(cx);
            let bar_cols = stats.last_7_days.iter().map(|&(day, ms, _)| {
                let is_today = day == today;
                let ratio = if peak_ms > 0 && ms > 0 {
                    (ms as f32 / peak_ms as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let bar_h = if ms > 0 { 6. + 36. * ratio } else { 3. };
                let bar_color = if ms == 0 {
                    theme.edge
                } else if is_today {
                    theme.accent
                } else {
                    theme.accent.opacity(0.42)
                };
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .justify_center()
                            .w_full()
                            .h(px(42.))
                            .child(div().w(px(18.)).h(px(bar_h)).rounded(px(4.)).bg(bar_color)),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .when(is_today, |l| {
                                l.text_color(theme.accent)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .when(!is_today, |l| l.text_color(theme.faint))
                            .child(weekday_short(day.weekday())),
                    )
            });

            let chart_card = div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(260.))
                .justify_between()
                .px(px(16.))
                .py(px(14.))
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.faint)
                                .child("7-DAY RHYTHM"),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted)
                                .child(peak_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(4.))
                        .pt(px(6.))
                        .children(bar_cols),
                );

            div()
                .flex()
                .gap(px(12.))
                .w_full()
                .child(kpi_card)
                .child(chart_card)
        });

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .w_full()
            .max_w(px(900.))
            .mx_auto()
            .px(px(28.))
            .pt(px(20.))
            .pb(px(6.))
            .child(header)
            .children(summary)
            .into_any_element()
    }

    /// One local day's heading (with total & proportion bar) and its grouped
    /// session card.
    fn history_day_card(
        &mut self,
        day_ix: usize,
        max_day_ms: i64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = self.history[day_ix].heading.clone();
        let total_ms = self.history[day_ix].total_ms;
        let session_count = self.history[day_ix].session_count;
        let session_len = self.history[day_ix].sessions.len();
        let noun = if session_count == 1 {
            "session"
        } else {
            "sessions"
        };
        let fill_ratio = if max_day_ms > 0 && total_ms > 0 {
            (total_ms as f32 / max_day_ms as f32).clamp(0.08, 1.0)
        } else {
            0.0
        };
        let rows: Vec<AnyElement> = (0..session_len)
            .map(|row_ix| {
                self.history_session_row(
                    day_ix,
                    row_ix,
                    row_ix == 0,
                    row_ix + 1 == session_len,
                    theme,
                    cx,
                )
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .max_w(px(900.))
            .mx_auto()
            .px(px(28.))
            .pt(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(heading),
                            )
                            .child(
                                div()
                                    .px(px(7.))
                                    .py(px(1.5))
                                    .rounded(px(999.))
                                    .bg(theme.desk)
                                    .text_size(px(11.5))
                                    .text_color(theme.faint)
                                    .child(format!("{session_count} {noun}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(minutes(total_ms)),
                            )
                            .child(
                                div()
                                    .w(px(54.))
                                    .h(px(5.))
                                    .rounded(px(3.))
                                    .bg(theme.edge)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(px(54. * fill_ratio))
                                            .rounded(px(3.))
                                            .bg(theme.accent),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .children(rows),
            )
            .into_any_element()
    }

    fn history_session_row(
        &mut self,
        day_ix: usize,
        row_ix: usize,
        first: bool,
        last: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = &self.history[day_ix].sessions[row_ix];
        let nth = session.nth;
        let id = session.id;
        let time = session.time.clone();
        let range = session.range.clone();
        let focused = session.focused.clone();
        let mode = session.mode;
        let ending = session.ending;
        let task = session.task.clone();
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
        let ended_early = mode != Mode::Stopwatch && ending == Some(Ending::Stopped);
        let status_dot = match (mode, ending) {
            (_, Some(Ending::Completed)) => div()
                .flex_none()
                .size(px(8.))
                .rounded(px(4.))
                .bg(theme.ink_green),
            (Mode::Stopwatch, _) => div()
                .flex_none()
                .size(px(8.))
                .rounded(px(4.))
                .bg(theme.accent),
            _ => div()
                .flex_none()
                .size(px(8.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme.muted),
        };
        let hover = theme.hover;
        div()
            .id(SharedString::from(format!("session-{id}")))
            .track_focus(
                self.session_keys
                    .entry(id)
                    .or_insert_with(|| cx.focus_handle()),
            )
            .role(Role::ListItem)
            .aria_label(format!(
                "{time}, {focused}, {}, {}",
                mode_label(mode),
                task.as_deref().unwrap_or("Free focus")
            ))
            .relative()
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(52.))
            .px(px(16.))
            .py(px(10.))
            .when(!first, |row| row.border_t_1().border_color(theme.edge))
            .when(first, |row| row.rounded_t(px(11.)))
            .when(last, |row| row.rounded_b(px(11.)))
            .hover(move |s| s.bg(hover))
            .child(probe("history-row", nth))
            .child(status_dot)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(108.))
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(focused),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.faint)
                            .child(range),
                    ),
            )
            .child(match task {
                Some(title) => div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex_none()
                            .font_family(CAPTION_FONT)
                            .text_size(px(11.))
                            .text_color(theme.faint)
                            .child(GLYPH_TASK),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(title),
                    )
                    .into_any_element(),
                None => div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .text_color(theme.faint)
                    .child("Free focus")
                    .into_any_element(),
            })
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
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .when(ended_early, |badges| {
                        badges.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.faint)
                                .child("Ended early"),
                        )
                    })
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .bg(theme.desk)
                            .border_1()
                            .border_color(theme.edge)
                            .text_size(px(11.5))
                            .text_color(theme.muted)
                            .child(mode_label(mode)),
                    ),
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
            .h(px(24.))
            .text_size(px(12.5))
            .text_color(theme.faint)
            .child(probe("focus-next-event", 0))
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(12.))
                    .child(crate::platform::GLYPH_CALENDAR),
            )
            .child(text)
            .into_any_element(),
    )
}

/// The timer's settings, as the Focus page's gear and Settings' Focus timer
/// section both show them: a stepper for each length and a switch each for
/// the sound and the notification. Both change the one `Prefs` record, with
/// the same probes, so a check drives either the same way. `wide` lays them
/// out as the Settings page's taller rows.
pub fn timer_settings(
    library: &Entity<AppLibrary>,
    wide: bool,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    let prefs = *library.read(cx).prefs();
    let row_h = if wide { 52. } else { 32. };
    let mut rows: Vec<AnyElement> = Setting::ALL
        .into_iter()
        .map(|setting| {
            let value = setting.value(&prefs);
            let (less, more) = setting.probes();
            let stepper = |name: &'static str, glyph: &'static str, up: bool| {
                let next = setting.step(value, up);
                let disabled = next == value;
                let verb = if up { "Increase" } else { "Decrease" };
                let library = library.clone();
                keys::disabled(text_button(name, glyph, theme), disabled)
                    .aria_label(format!("{verb} {}", setting.label()))
                    .aria_description(setting.unit(value))
                    .w(px(if wide { 30. } else { 26. }))
                    .when(wide, |button| {
                        button.h(px(30.)).border_1().border_color(theme.border)
                    })
                    .justify_center()
                    .when(disabled, |button| button.text_color(theme.border))
                    .child(probe(name, 0))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        library.update(cx, |library, cx| {
                            // Step from the value now, not the one drawn, so two
                            // clicks before the next frame count as two.
                            let next = setting.step(setting.value(library.prefs()), up);
                            if let Some(changed) = setting.set(library.prefs(), next) {
                                library.set_prefs(changed);
                                cx.notify();
                            }
                        });
                    })
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .h(px(row_h))
                .px(px(8.))
                .when(wide, |row| {
                    row.text_size(px(14.))
                        .border_b_1()
                        .border_color(theme.border)
                })
                .child(setting.label())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(stepper(less, "\u{2212}", false))
                        .child(
                            div()
                                .w(px(if wide { 96. } else { 84. }))
                                .text_center()
                                .child(setting.unit(value)),
                        )
                        .child(stepper(more, "+", true)),
                )
                .into_any_element()
        })
        .collect();
    let pref_row = |name: &'static str, label: &'static str, on: bool, sound: bool| {
        let library = library.clone();
        switch_row(name, label, on, theme)
            .h(px(row_h))
            .when(wide, |row| {
                row.text_size(px(14.))
                    .rounded_none()
                    .border_b_1()
                    .border_color(theme.border)
            })
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                library.update(cx, |library, cx| {
                    let prefs = *library.prefs();
                    let (sound, notify) = if sound {
                        (!on, prefs.notify())
                    } else {
                        (prefs.sound(), !on)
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
                    }) {
                        library.set_prefs(changed);
                        cx.notify();
                    }
                });
                if !sound && !on && !replay::probing(cx) {
                    platform::register_toasts();
                }
            })
            .into_any_element()
    };
    if !wide {
        rows.push(
            div()
                .h(px(1.))
                .my(px(4.))
                .bg(theme.border)
                .into_any_element(),
        );
    }
    rows.push(pref_row(
        "pref-sound",
        "Sound when an interval ends",
        prefs.sound(),
        true,
    ));
    rows.push(pref_row(
        "pref-notify",
        "Notification when an interval ends",
        prefs.notify(),
        false,
    ));
    rows
}

/// A settings row: its label, and a switch showing `on`, with a probe named
/// `name`. The caller says what a click does.
pub fn switch_row(
    name: &'static str,
    label: &'static str,
    on: bool,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(name), Role::Switch, label, theme)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex()
        .items_center()
        .justify_between()
        .h(px(32.))
        .px(px(8.))
        .rounded(px(6.))
        .hover(move |s| s.bg(hover))
        .child(probe(name, 0))
        .child(label)
        .child(switch(on, theme))
}

/// A switch's track and knob, showing `on`.
pub fn switch(on: bool, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(px(34.))
        .h(px(18.))
        .p(px(2.))
        .rounded(px(9.))
        .bg(if on { theme.accent } else { theme.muted })
        .when(on, |track| track.justify_end())
        .child(div().size(px(14.)).rounded(px(7.)).bg(theme.surface))
}

/// The timer's main button, filled in the accent colour, with a probe
/// named `id`.
fn filled(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .justify_center()
        .px(px(18.))
        .py(px(7.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.accent)
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .text_size(px(14.))
        .hover(|s| s.opacity(0.9))
        .child(probe(id, 0))
        .child(label)
}

/// A tooltip on the Focus page: a line of detail.
struct FocusTip(SharedString);

impl Render for FocusTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        div()
            .px(px(6.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .text_color(theme.text)
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

/// A button with no frame, for an action that undoes the others, such as
/// the timer's **Reset**.
fn quiet(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .justify_center()
        .px(px(18.))
        .py(px(7.))
        .rounded(px(6.))
        .text_color(theme.muted)
        .text_size(px(14.))
        .hover(move |s| s.bg(hover))
        .child(probe(id, 0))
        .child(label)
}

/// The card's status line over the time, such as `READY` or `FOCUS ·
/// INTERVAL 2 OF 4`. `done` focus intervals of the Pomodoro cycle have
/// finished, and a long break comes after `every`.
fn status_text(face: Face, mode: Mode, done: u8, every: u8) -> String {
    let text = match (face.state, face.phase) {
        (FaceState::Idle, _) => "Ready",
        (FaceState::Finished, _) => "Time's up",
        (FaceState::Paused, _) => "Paused",
        (FaceState::Waiting, Some(Phase::Focus)) => "Back to focus",
        (FaceState::Waiting, _) => "Break time",
        (FaceState::Running, Some(Phase::ShortBreak)) => "Short break",
        (FaceState::Running, Some(Phase::LongBreak)) => "Long break",
        (FaceState::Running, _) if mode == Mode::Pomodoro => {
            let nth = done.saturating_add(1).min(every.max(1));
            return format!("FOCUS \u{b7} INTERVAL {nth} OF {every}");
        }
        (FaceState::Running, _) => mode_label(mode),
    };
    text.to_uppercase()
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

/// The outlined button of a page's other actions, with a probe named `id`.
pub fn secondary(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .justify_center()
        .min_w(px(96.))
        .px(px(18.))
        .py(px(7.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(14.))
        .hover(move |s| s.bg(hover))
        .child(probe(id, 0))
        .child(label)
}

fn icon_button(
    id: &'static str,
    glyph: &'static str,
    name: &'static str,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Button, name, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(6.))
        .font_family(CAPTION_FONT)
        .text_size(px(13.))
        .text_color(theme.muted)
        .hover(move |s| s.bg(hover))
        .child(glyph)
}

fn text_button(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .items_center()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(6.))
        .text_size(px(13.))
        .hover(move |s| s.bg(hover))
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
                        .retarget(target, motion::TIMER_STATE, now_inst);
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
        let digits = ((tall - 440.) * 0.55).clamp(56., 176.);
        let idle = face.state == FaceState::Idle;
        let next = next_event(now, &theme, cx);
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
            .child(self.card_top(mode, idle, &theme, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap(px(if tall < 640. { 12. } else { 22. }))
                    .px(px(24.))
                    .pb(px(16.))
                    .children(self.face(
                        face,
                        mode,
                        shown_progress,
                        active_blend,
                        digits,
                        &theme,
                        cx,
                    ))
                    .child(self.working_on(next, &theme, cx)),
            );
        let hover = theme.hover;
        let history_line = keys::tab_stop(
            div().id("focus-history"),
            Role::Button,
            format!("History. {}", self.today_line),
            &theme,
        )
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(14.))
        .h(px(HISTORY_LINE_H))
        .px(px(28.))
        .border_t_1()
        .border_color(theme.edge)
        .text_color(theme.muted)
        .hover(move |s| s.bg(hover))
        .when(reporting, |line| {
            line.child(note_bounds(&self.placed, |placed, at| {
                placed.line = Some(at)
            }))
        })
        .child(probe("focus-history", 0))
        .child(
            div()
                .font_family(CAPTION_FONT)
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(GLYPH_CLOCK),
        )
        .child(
            div()
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child("History"),
        )
        .child(
            div()
                .text_size(px(12.5))
                .child(today_glance(&self.history_stats)),
        )
        .child(div().flex_1())
        .children(self.week_bars(&theme, cx))
        .child(
            div()
                .font_family(CAPTION_FONT)
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(platform::GLYPH_DOWN),
        )
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| {
            // Up to the history overview cleanly under the top of the viewport.
            let fold = page.scroll.bounds().size.height;
            page.scroll.set_offset(gpui::point(px(0.), -fold));
            cx.notify();
        }));
        // The card and the History line fill the page, and the history's
        // overview and day cards follow below them, out of sight until you
        // scroll or click the line.
        let fold = div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .h_full()
            .child(card)
            .child(history_line);
        let overview = self.history_overview(&theme, cx);
        let max_day_ms = self
            .history
            .iter()
            .map(|day| day.total_ms)
            .max()
            .unwrap_or(0);
        // Only the day cards near the viewport are built; one further away
        // keeps the height it had when last drawn, so a long history costs
        // a frame what a screenful does.
        let scroll = self.scroll.clone();
        let far = far_children(&scroll);
        let mut day_cards: Vec<AnyElement> = (0..self.history.len())
            .map(|ix| match far(ix + HISTORY_FIRST_CHILD) {
                Some(height) => div().flex_none().w_full().h(height).into_any_element(),
                None => self.history_day_card(ix, max_day_ms, &theme, cx),
            })
            .collect();
        if day_cards.is_empty() {
            let empty_card = if self.history_stats.total_sessions == 0 {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .px(px(24.))
                    .py(px(36.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(38.))
                            .rounded(px(19.))
                            .bg(theme.desk)
                            .font_family(CAPTION_FONT)
                            .text_size(px(16.))
                            .text_color(theme.muted)
                            .child(GLYPH_CLOCK),
                    )
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("No focus sessions yet"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme.muted)
                            .child("Finish a Pomodoro, Countdown, or Stopwatch session to see your daily timeline here."),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .py(px(18.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme.muted)
                            .child(format!(
                                "No {} sessions in your history yet.",
                                self.history_filter.label()
                            )),
                    )
                    .child(
                        text_button("history-filter-reset", "Show all modes", &theme)
                            .text_color(theme.link)
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.history_filter = HistoryFilter::All;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            };
            day_cards.push(
                div()
                    .w_full()
                    .max_w(px(900.))
                    .mx_auto()
                    .px(px(28.))
                    .pt(px(10.))
                    .child(empty_card)
                    .into_any_element(),
            );
        }
        if self.history_more {
            day_cards.push(
                div()
                    .flex()
                    .justify_center()
                    .w_full()
                    .max_w(px(900.))
                    .mx_auto()
                    .px(px(28.))
                    .pt(px(16.))
                    .child(
                        text_button("history-older", "Show older sessions", &theme)
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface)
                            .text_color(theme.text)
                            .child(probe("history-older", 0))
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.history_shown += HISTORY_PAGE;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        div()
            .key_context(CONTEXT)
            .id("focus-page")
            .role(Role::Main)
            .aria_label("Focus")
            .track_focus(&self.focus)
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| page.close_popup(window, cx)))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .id("focus-scroll")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(fold)
                    .child(overview)
                    .children(day_cards)
                    // Room under the last card. Padding on the page would
                    // shorten the fold, so the history would peek in.
                    .child(div().flex_none().h(px(32.))),
            )
            .when(reporting, |page| {
                // Last, so the card and the line have noted where they are.
                let placed = self.placed.clone();
                page.child(
                    canvas(
                        move |bounds, _, cx| {
                            let Placed {
                                card: Some(card),
                                line: Some(line),
                            } = placed.get()
                            else {
                                return;
                            };
                            let whole = |v: Pixels| f32::from(v).round() as i32;
                            let top = bounds.origin.y;
                            FocusReport::observe_focus_layout(
                                cx,
                                FocusLayout {
                                    page: (whole(bounds.size.width), whole(bounds.size.height)),
                                    card: (whole(card.size.width), whole(card.size.height)),
                                    line_top: whole(line.origin.y - top),
                                    line_bottom: whole(line.origin.y + line.size.height - top),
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
        assert_eq!(
            status_text(face(FaceState::Idle, None), Mode::Pomodoro, 0, 4),
            "READY"
        );
        assert_eq!(
            status_text(running, Mode::Pomodoro, 1, 4),
            "FOCUS \u{b7} INTERVAL 2 OF 4"
        );
        assert_eq!(
            status_text(running, Mode::Pomodoro, 5, 4),
            "FOCUS \u{b7} INTERVAL 4 OF 4",
            "a cycle shortened since never reads past its end"
        );
        assert_eq!(status_text(running, Mode::Countdown, 0, 4), "COUNTDOWN");
        assert_eq!(
            status_text(
                face(FaceState::Running, Some(Phase::ShortBreak)),
                Mode::Pomodoro,
                1,
                4
            ),
            "SHORT BREAK"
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
            "Today 1 h 20 min \u{b7} 3 sessions"
        );
        assert_eq!(
            today_glance(&today(1_500_000, 1)),
            "Today 25 min \u{b7} 1 session"
        );
        assert_eq!(today_glance(&today(0, 0)), "Today \u{b7} no sessions yet");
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
