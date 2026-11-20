//! The Focus page: the timer's time, its mode, its buttons, what the
//! session works on, the settings behind the gear, and the history of
//! sessions by day.

use std::collections::{BTreeSet, HashMap};
use std::ops::RangeInclusive;

use focus_model::{
    Day, Ending, FocusSession, Mode, Page, Phase, Prefs, SessionId, SpaceId, State, TaskId,
    Timestamp,
};
use gpui::{
    Anchor, AnyElement, App, Context, Entity, FocusHandle, Focusable, KeyBinding, Role,
    ScrollStrategy, SharedString, Stateful, Toggled, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};

use crate::clock::Clock;
use crate::keys;
use crate::picker::{self, Dismissed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{self, CAPTION_FONT, GLYPH_ADD, GLYPH_CLOSE, GLYPH_LINK, LocalTime};
use crate::replay::{self, probe};
use crate::report::{FaceSnapshot, FocusReport, HistoryDayLine, HistoryRowLine, HistorySnapshot};
use crate::shell::AppLibrary;
use crate::tasks::{Chip, Dismiss, chip_frame, dates, space_chip};
use crate::theme::Theme;
use crate::ticker::{Face, FaceState, Ticker, mode_key, state_key, task_titles, timer_verb};

const CONTEXT: &str = "Focus";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some(CONTEXT))]);
}

/// The gear's glyph in Segoe Fluent Icons.
pub const GLYPH_SETTINGS: &str = "\u{E713}";
/// Each history line, a day's heading or a session, is this tall, so the
/// list draws only the lines in view.
const HISTORY_LINE: f32 = 36.;
/// Chip probes are numbered ten per history row.
const CHIPS_PER_ROW: usize = 10;
/// How far the buttons beside a countdown move its time.
const COUNTDOWN_STEP_MS: i64 = 60_000;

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

/// A line of the history: a day's heading with its total, or a session.
enum HistoryLine {
    Day {
        heading: String,
        total: String,
    },
    Session {
        /// Its index among the sessions, for its probes.
        nth: usize,
        id: SessionId,
        time: String,
        focused: String,
        mode: Mode,
        task: Option<SharedString>,
        chips: Vec<Chip>,
    },
}

pub struct FocusPage {
    library: Entity<AppLibrary>,
    focus: FocusHandle,
    /// Around the settings menu, which takes the keys as it opens, so
    /// `Tab` and the arrows go on to its first item.
    popup_keys: FocusHandle,
    popup: Option<Popup>,
    /// The history as the last render read it, for the list to draw from.
    history: Vec<HistoryLine>,
    history_scroll: UniformListScrollHandle,
    /// One handle per session, around its chips, so the list can scroll
    /// to the one the keys reach.
    session_keys: HashMap<SessionId, FocusHandle>,
    /// What had the keys when the last frame was built, so the history
    /// scrolls to a session only as the keys move into it.
    focused: Option<FocusHandle>,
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
            if library.read(cx).ui().page() != Page::Focus {
                page.popup = None;
            }
            cx.notify()
        })
        .detach();
        FocusPage {
            library,
            focus: cx.focus_handle(),
            popup_keys: cx.focus_handle(),
            popup: None,
            history: vec![],
            history_scroll: UniformListScrollHandle::new(),
            session_keys: HashMap::new(),
            focused: None,
        }
    }

    fn verb(
        &mut self,
        verb: &'static str,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut AppLibrary, Timestamp) -> focus_model::Chime,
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
                    let query = query.trim().to_lowercase();
                    library
                        .tasks_open()
                        .into_iter()
                        .filter(|task| task.display_title().to_lowercase().contains(&query))
                        .map(|task| PickRow {
                            key: PickKey::Task(task.id()),
                            title: task.display_title().trim().to_owned().into(),
                            detail: None,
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

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_open = matches!(self.popup, Some(Popup::Settings));
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .p(px(16.))
            .child(div().text_size(px(20.)).child("Focus"))
            .child(
                div()
                    .relative()
                    .child(
                        icon_button("focus-gear", GLYPH_SETTINGS, "Timer settings", theme)
                            .aria_expanded(settings_open)
                            .when(settings_open, |gear| gear.bg(theme.selected))
                            .child(probe("focus-gear", 0))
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
                    .children(self.popup_from(Place::Gear, theme, cx)),
            )
    }

    fn settings(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let prefs = *self.library.read(cx).prefs();
        let rows: Vec<_> = Setting::ALL
            .into_iter()
            .map(|setting| {
                let value = setting.value(&prefs);
                let (less, more) = setting.probes();
                let stepper = |name: &'static str, glyph: &'static str, up: bool| {
                    let next = setting.step(value, up);
                    let disabled = next == value;
                    let verb = if up { "Increase" } else { "Decrease" };
                    keys::disabled(text_button(name, glyph, theme), disabled)
                        .aria_label(format!("{verb} {}", setting.label()))
                        .aria_description(setting.unit(value))
                        .w(px(26.))
                        .justify_center()
                        .when(disabled, |button| button.text_color(theme.border))
                        .child(probe(name, 0))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            let library = page.library.clone();
                            library.update(cx, |library, cx| {
                                if let Some(changed) = setting.set(library.prefs(), next) {
                                    library.set_prefs(changed);
                                    cx.notify();
                                }
                            });
                        }))
                };
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .h(px(32.))
                    .px(px(8.))
                    .child(setting.label())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(stepper(less, "\u{2212}", false))
                            .child(div().w(px(84.)).text_center().child(setting.unit(value)))
                            .child(stepper(more, "+", true)),
                    )
            })
            .collect();
        let pref_row = |name: &'static str, label: &'static str, on: bool, sound: bool| {
            switch_row(name, label, on, theme).on_click(cx.listener(move |page, _, _, cx| {
                page.library.update(cx, |library, cx| {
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
                    ) {
                        library.set_prefs(changed);
                        cx.notify();
                    }
                });
                if !sound && !on && !replay::probing(cx) {
                    platform::register_toasts();
                }
            }))
        };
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
            .children(rows)
            .child(div().h(px(1.)).my(px(4.)).bg(theme.border))
            .child(pref_row(
                "pref-sound",
                "Sound when an interval ends",
                prefs.sound(),
                true,
            ))
            .child(pref_row(
                "pref-notify",
                "Notification when an interval ends",
                prefs.notify(),
                false,
            ))
            .into_any_element()
    }

    fn face(
        &self,
        face: Face,
        mode: Option<Mode>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let status = match (face.state, face.phase) {
            (FaceState::Idle, _) => "Ready",
            (FaceState::Finished, _) => "Time's up",
            (FaceState::Paused, _) => "Paused",
            (FaceState::Waiting, Some(Phase::Focus)) => "Back to focus",
            (FaceState::Waiting, _) => "Break time",
            (FaceState::Running, Some(Phase::ShortBreak)) => "Short break",
            (FaceState::Running, Some(Phase::LongBreak)) => "Long break",
            (FaceState::Running, _) => "Focus",
        };
        let idle = face.state == FaceState::Idle;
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
                .px(px(14.))
                .py(px(4.))
                .rounded(px(6.))
                .text_size(px(13.))
                .border_1()
                .border_color(gpui::transparent_black())
                // The timer mode you're in is in the accent colour, as your
                // page on the rail and the tab you work in are.
                .when(selected, |tab| {
                    tab.bg(theme.accent_soft)
                        .border_color(theme.accent)
                        .text_color(theme.accent)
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
        let stepper = |id: &'static str, glyph: &'static str, by_ms: i64, name: &'static str| {
            icon_button(id, glyph, name, theme)
                .child(probe(id, 0))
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
                    "\u{E738}",
                    -COUNTDOWN_STEP_MS,
                    "One minute less",
                ),
                stepper(
                    "focus-time-more",
                    GLYPH_ADD,
                    COUNTDOWN_STEP_MS,
                    "One minute more",
                ),
            )
        });
        let (less, more) = steppers.unzip();
        let buttons: Vec<AnyElement> = timer_controls(&face)
            .iter()
            .map(|control| {
                let verb = control.verb;
                let button = if control.primary {
                    primary(verb.probe(), control.label, theme)
                } else {
                    secondary(verb.probe(), control.label, theme)
                };
                button
                    .on_click(cx.listener(move |page, _, _, cx| {
                        verb.run(&page.library, cx);
                        if verb == Verb::Start {
                            page.show_session_note(cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(theme.chrome)
                    .border_1()
                    .border_color(theme.border)
                    .children(modes),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .children(less)
                            .child(
                                div()
                                    .text_size(px(76.))
                                    .line_height(px(88.))
                                    .font_weight(gpui::FontWeight::LIGHT)
                                    .child(face.time()),
                            )
                            .children(more),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(if face.state == FaceState::Waiting {
                                theme.accent
                            } else {
                                theme.muted
                            })
                            .child(status),
                    ),
            )
            .child(div().flex().gap(px(8.)).children(buttons))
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
            .gap(px(6.))
            .h(px(26.))
            .pl(px(10.))
            .pr(px(4.))
            .rounded(px(13.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(13.))
            .child(probe("focus-task-chip", ix))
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
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.pick_task(id, true, cx);
                })),
            )
            .into_any_element()
    }

    fn working_on(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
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
        let chips: Vec<Chip> = picks
            .spaces()
            .iter()
            .filter_map(|id| library.space(*id))
            .map(Chip::of)
            .collect();
        let label = match tasks.is_empty() {
            true => "Choose a task",
            false => "Add a task",
        };
        let task_button = text_button("focus-task", label, theme)
            .text_color(theme.accent)
            .child(probe("focus-task", 0))
            .on_click(cx.listener(|page, _, window, cx| page.open_task_picker(window, cx)));
        let task_chips: Vec<AnyElement> = tasks
            .into_iter()
            .enumerate()
            .map(|(ix, task)| self.task_chip(ix, task, theme, cx))
            .collect();
        let chips: Vec<AnyElement> = chips
            .iter()
            .enumerate()
            .map(|(k, chip)| {
                space_chip(
                    &self.library,
                    "picks".into(),
                    chip,
                    ("focus-space-chip", "focus-space-restore", k),
                    theme,
                )
            })
            .collect();
        let task_popup = self.popup_from(Place::Task, theme, cx);
        let spaces_open = matches!(self.popup, Some(Popup::Spaces(_)));
        let spaces_popup = self.popup_from(Place::Spaces, theme, cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child("Working on"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .items_center()
                    .gap(px(6.))
                    .max_w(px(560.))
                    .child(div().relative().child(task_button).children(task_popup))
                    .children(task_chips)
                    .children(chips)
                    .child(
                        div()
                            .relative()
                            .child(
                                icon_button("focus-spaces", GLYPH_LINK, "Add a note", theme)
                                    .aria_expanded(spaces_open)
                                    .when(spaces_open, |button| button.bg(theme.selected))
                                    .child(probe("focus-spaces", 0))
                                    .on_click(cx.listener(|page, _, window, cx| {
                                        page.open_space_picker(window, cx)
                                    })),
                            )
                            .children(spaces_popup),
                    ),
            )
    }

    /// Reads the history out of the library into lines, and reports it.
    fn read_history(&mut self, cx: &mut Context<Self>) {
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let days = by_day(library.history(), platform::local_time);
        let mut lines = vec![];
        let mut report = vec![];
        let mut nth = 0;
        for (day, sessions) in days {
            let total_ms: i64 = sessions.iter().map(|(_, s)| s.worked_ms()).sum();
            let heading = dates::past_heading(day, today);
            lines.push(HistoryLine::Day {
                heading: heading.clone(),
                total: minutes(total_ms),
            });
            let mut rows = vec![];
            for (at, session) in sessions {
                let time = format!("{:02}:{:02}", at.hour, at.minute);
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
                lines.push(HistoryLine::Session {
                    nth,
                    id: session.id(),
                    time,
                    focused: minutes(session.worked_ms()),
                    mode: session.mode(),
                    task: task.map(SharedString::from),
                    chips,
                });
                nth += 1;
            }
            report.push(HistoryDayLine {
                heading,
                total: minutes(total_ms),
                total_ms,
                rows,
            });
        }
        self.history = lines;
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

    /// Scrolls the history to the session whose chip the keys moved to,
    /// which can be a line cut by the list's edge.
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
        let ix = self.history.iter().position(
            |line| matches!(line, HistoryLine::Session { id, .. } if Some(*id) == keys_in),
        );
        if let Some(ix) = ix {
            self.history_scroll
                .scroll_to_item(ix, ScrollStrategy::Nearest);
        }
    }

    fn history_line(&mut self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let line = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .w_full()
            .h(px(HISTORY_LINE))
            .px(px(12.));
        match &self.history[ix] {
            HistoryLine::Day { heading, total } => line
                .justify_between()
                .pt(px(8.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(heading.clone())
                .child(total.clone())
                .into_any_element(),
            HistoryLine::Session {
                nth,
                id,
                time,
                focused,
                mode,
                task,
                chips,
            } => line
                .id(SharedString::from(format!("session-{id}")))
                .track_focus(
                    self.session_keys
                        .entry(*id)
                        .or_insert_with(|| cx.focus_handle()),
                )
                .role(Role::ListItem)
                .aria_label(format!(
                    "{time}, {focused}, {}, {}",
                    mode_label(*mode),
                    task.as_deref().unwrap_or("No task")
                ))
                .relative()
                .rounded(px(6.))
                .text_size(px(13.))
                .child(probe("history-row", *nth))
                .child(
                    div()
                        .w(px(44.))
                        .flex_none()
                        .text_color(theme.muted)
                        .child(time.clone()),
                )
                .child(div().w(px(56.)).flex_none().child(focused.clone()))
                .child(
                    div()
                        .w(px(76.))
                        .flex_none()
                        .text_color(theme.muted)
                        .child(mode_label(*mode)),
                )
                .child(match task {
                    Some(title) => div().flex_1().min_w_0().truncate().child(title.clone()),
                    None => div()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme.muted)
                        .child("No task"),
                })
                .child({
                    let shown = inline_chips(chips);
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(6.))
                        .children(chips[..shown].iter().enumerate().map(|(k, chip)| {
                            space_chip(
                                &self.library,
                                format!("{id}"),
                                chip,
                                ("history-chip", "history-restore", nth * CHIPS_PER_ROW + k),
                                theme,
                            )
                        }))
                        .when(shown < chips.len(), |row| {
                            row.child(self.more_chips(
                                (*nth, *id),
                                chips,
                                chips.len() - shown,
                                theme,
                                cx,
                            ))
                        })
                })
                .into_any_element(),
        }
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
/// under the timer's card.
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
            .mx(px(20.))
            .mt(px(10.))
            .text_size(px(13.))
            .text_color(theme.muted)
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

fn switch(on: bool, theme: &Theme) -> impl IntoElement {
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

/// The filled button of a page's main action, with a probe named `id`.
pub fn primary(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .justify_center()
        .min_w(px(96.))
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
        let face = Face::of_library(library, now);
        let mode = library.timer().picked_mode();
        let running = matches!(library.timer().state(), State::Running { .. });
        FocusReport::observe_face(
            cx,
            FaceSnapshot {
                state: state_key(face.state),
                shown: face.time(),
            },
        );
        self.read_history(cx);
        self.reveal_keys(window, cx);
        let count = self.history.len();
        let history: AnyElement = if count == 0 {
            div()
                .px(px(20.))
                .py(px(8.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child("Finished sessions show here.")
                .into_any_element()
        } else {
            uniform_list(
                "focus-history",
                count,
                cx.processor(move |page, range: std::ops::Range<usize>, _, cx| {
                    let theme = *cx.global::<Theme>();
                    range.map(|ix| page.history_line(ix, &theme, cx)).collect()
                }),
            )
            .track_scroll(&self.history_scroll)
            .flex_1()
            .px(px(8.))
            .into_any_element()
        };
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
            .child(self.header(&theme, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .gap(px(18.))
                    .mx(px(16.))
                    .py(px(20.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .when(running, |card| card.border_color(theme.accent))
                    .child(self.face(face, mode, &theme, cx))
                    .child(self.working_on(&theme, cx)),
            )
            .children(next_event(now, &theme, cx))
            .child(
                div()
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .text_size(px(14.))
                    .child("History"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .pb(px(8.))
                    .child(history),
            )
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
        use focus_model::{Change, Library, Page, Snapshot, UiState};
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
}
