//! The floating companion's controller.
//!
//! Every input becomes a [`FloatEvent`] on one channel: what Windows sends,
//! what the companion's own windows send, and what a replay's `os` steps
//! stand in for. One task takes each event, lets [`Float::handle`] change
//! GPUI state, and applies the window effects it returned once the `App` is
//! no longer borrowed. That task holds the app's only call of
//! `platform::apply`.

mod bar;
mod glass;
mod icon;
mod place;
mod prefs;
mod quick;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flumen_model::{Companion, Hotkey, MonitorKey};
use gpui::{
    App, AppContext, Bounds, Context, Entity, Render, Task, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px, size,
};

pub use glass::paint_app_mark;
pub use prefs::load as load_bar_prefs;
pub use quick::Kept;

use crate::clock::Clock;
use crate::platform::{
    self, Applied, Effect, Effects, FirstInstance, Foreground, Hotkeys, Hwnd, Monitor, OsEvent,
    OsEvents, OsSender, Outline, PhysRect, Refusal, RoundRect, SeatKind, Tray, TrayItem,
};
use crate::replay::{self, OsOutcome};
use crate::report::{FloatReport, FloatSnapshot, IconSnapshot};
use crate::shell::AppLibrary;
use crate::theme::Theme;
use crate::ticker::Ticker;
use crate::ticker::{Face, FaceState};

/// Everything the companion reacts to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FloatEvent {
    Hotkey,
    TrayClick,
    TrayMenu(TrayItem),
    /// Flumen was launched again on the same data folder.
    SecondLaunch,
    /// The user's move loop on this window ended.
    DragEnded(Hwnd),
    IconClicked,
    /// The main window's close button, when it only hides the window: with
    /// the companion on, or on a Mac.
    MainCloseAsked,
    Dismiss(Dismiss),
    /// The popup's "Open Flumen".
    OpenMain,
    DisplaysChanged,
    /// The stored `Companion` record changed.
    CompanionChanged,
    /// The icon's view wants its window this many logical pixels wide: the
    /// disc, the pill, and the hover label beside them.
    IconWidth(u16),
    /// A press on the disc moved past the drag threshold: the system's move
    /// loop has the window until `DragEnded`.
    DragStarted,
    /// `WM_CLOSE` reached the disc from outside, as `taskkill` without `/F`
    /// or an installer's Restart Manager sends it to every window: the app
    /// quits, saving as Quit does.
    IconCloseAsked,
    /// The system was told to wait with a session end or a Mac's quit from
    /// outside the app, while saves fail or a field holds text.
    SessionEndRefused,
}

impl FloatEvent {
    /// The name a `float-event` report line prints.
    pub fn kind(self) -> &'static str {
        match self {
            FloatEvent::Hotkey => "hotkey",
            FloatEvent::TrayClick => "tray-click",
            FloatEvent::TrayMenu(TrayItem::Toggle) => "tray-menu-toggle",
            FloatEvent::TrayMenu(TrayItem::Capture) => "tray-menu-capture",
            FloatEvent::TrayMenu(TrayItem::Open) => "tray-menu-open",
            FloatEvent::TrayMenu(TrayItem::Quit) => "tray-menu-quit",
            FloatEvent::SecondLaunch => "second-launch",
            FloatEvent::DragEnded(_) => "drag-ended",
            FloatEvent::IconClicked => "icon-click",
            FloatEvent::MainCloseAsked => "close-main",
            FloatEvent::Dismiss(Dismiss::Escape) => "dismiss-escape",
            FloatEvent::Dismiss(Dismiss::Away) => "dismiss-away",
            FloatEvent::Dismiss(Dismiss::Toggle) => "dismiss-toggle",
            FloatEvent::Dismiss(Dismiss::OpenMain) => "dismiss-open-main",
            FloatEvent::Dismiss(Dismiss::Off) => "dismiss-off",
            FloatEvent::Dismiss(Dismiss::Saved) => "dismiss-saved",
            FloatEvent::Dismiss(Dismiss::Done) => "dismiss-done",
            FloatEvent::IconWidth(_) => "icon-width",
            FloatEvent::DragStarted => "drag-started",
            FloatEvent::IconCloseAsked => "close-icon",
            FloatEvent::OpenMain => "open-main",
            FloatEvent::DisplaysChanged => "displays-changed",
            FloatEvent::CompanionChanged => "companion-changed",
            FloatEvent::SessionEndRefused => "session-end-refused",
        }
    }
}

impl From<OsEvent> for FloatEvent {
    fn from(event: OsEvent) -> FloatEvent {
        match event {
            OsEvent::Hotkey => FloatEvent::Hotkey,
            OsEvent::TrayClick => FloatEvent::TrayClick,
            OsEvent::TrayMenu(item) => FloatEvent::TrayMenu(item),
            OsEvent::SecondLaunch => FloatEvent::SecondLaunch,
            OsEvent::DragEnded(hwnd) => FloatEvent::DragEnded(hwnd),
            OsEvent::WorkAreaChanged => FloatEvent::DisplaysChanged,
            OsEvent::SessionEndRefused => FloatEvent::SessionEndRefused,
        }
    }
}

/// How the bar closes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dismiss {
    Escape,
    /// The user went to another window, so the foreground stays there.
    Away,
    /// The icon was clicked while the bar was open.
    Toggle,
    /// Leaving for the main window, which takes the foreground.
    OpenMain,
    /// The companion was turned off.
    Off,
    /// `Enter` in the bar saved, and the bar shows the confirmation.
    Saved,
    /// The confirmation's time is up.
    Done,
}

/// What the bar shows while it is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupView {
    Capture,
    Timer,
    /// The short confirmation after a save, for under two seconds.
    Confirm,
}

/// How long the confirmation shows.
const CONFIRM_FOR: Duration = Duration::from_millis(1600);

/// What this run may do, decided once in `main` from the arguments.
pub struct Launch {
    pub first: FirstInstance,
    /// False under `--no-companion`: the run behaves as if the stored record
    /// had the companion off, and writes nothing.
    pub companion: bool,
    /// False under `--no-activate`: no window takes the foreground.
    pub take_foreground: bool,
    /// False under `--replay` and `--exit-after-first-frame`: the tray icon
    /// and the hotkey are recorded, never registered with Windows, so a
    /// check never takes the hotkey from the user's own Flumen.
    pub system_wide: bool,
    /// True under `--tray`: Flumen started silently in the system tray with the
    /// main window hidden, so a tray icon is kept alive even if the companion
    /// is disabled until the user opens Flumen or quits.
    pub start_in_tray: bool,
    /// `--hotkey-taken`: the hotkeys a pretended registrar refuses.
    pub taken: Vec<Hotkey>,
}

/// What the stored record and the launch ask for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Wanted {
    /// No icon window, no tray icon, no hotkey, and closing the main window
    /// quits.
    Off,
    On {
        icon_shown: bool,
        hotkey: Hotkey,
    },
}

fn wanted(record: Companion, allowed: bool) -> Wanted {
    if record.enabled() && allowed {
        Wanted::On {
            icon_shown: record.icon_shown(),
            hotkey: record.hotkey(),
        }
    } else {
        Wanted::Off
    }
}

/// Whether Close on the main window destroys it, which quits the app,
/// rather than hiding it. It hides only while something on screen can
/// bring it back: the tray icon, or the companion's icon shown.
fn main_closes(wanted: Wanted, tray: bool, icon_open: bool) -> bool {
    match wanted {
        Wanted::Off => true,
        Wanted::On { icon_shown, .. } => !(tray || (icon_shown && icon_open)),
    }
}

/// The window the popup gives the foreground back to when it closes:
/// another app's window, or the main window while it shows. Any other
/// window of ours would take the keyboard and show nothing. tray-icon puts
/// its own hidden window in the foreground before it shows its menu, so
/// after the menu's Quick capture that window holds it.
fn return_to(foreground: Foreground, main: Hwnd, main_shown: bool) -> Option<Hwnd> {
    match foreground {
        Foreground::Other(hwnd) => Some(hwnd),
        Foreground::Ours(hwnd) if hwnd == main && main_shown => Some(hwnd),
        Foreground::Ours(_) | Foreground::Nobody => None,
    }
}

/// How the hotkey the record names stands with Windows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HotkeyStatus {
    /// The companion is off.
    Off,
    /// Registered: pressing it reaches Flumen.
    Active,
    /// Recorded only, in a replay or a check.
    Pretend,
    /// Not registered, and why. Nothing is registered in its place.
    Refused(Refusal),
}

impl HotkeyStatus {
    fn name(&self) -> &'static str {
        match self {
            HotkeyStatus::Off => "off",
            HotkeyStatus::Active => "active",
            HotkeyStatus::Pretend => "pretend",
            HotkeyStatus::Refused(Refusal::Taken) => "taken",
            HotkeyStatus::Refused(Refusal::Failed(_)) => "failed",
        }
    }
}

/// What travels on the channel.
enum Message {
    Event(FloatEvent),
    /// Effects to apply as they are, for a move that must reach Windows
    /// before the event after it is handled.
    Apply(Effects),
}

impl From<OsEvent> for Message {
    fn from(event: OsEvent) -> Message {
        Message::Event(event.into())
    }
}

/// Sends events to the controller. Cheap to clone.
#[derive(Clone)]
pub struct FloatSender(async_channel::Sender<Message>);

impl FloatSender {
    pub fn send(&self, event: FloatEvent) {
        let _ = self.0.try_send(Message::Event(event));
    }
}

struct IconWindow {
    handle: WindowHandle<icon::IconView>,
    hwnd: Hwnd,
    /// The monitor the app or the user last put it on.
    monitor: MonitorKey,
    /// Where the disc is, in physical pixels. The window is the disc, or
    /// wider by the pill and the label, growing away from the edge.
    disc: PhysRect,
    /// The window's width in logical pixels, as the view last asked.
    width: u16,
    shared: icon::Shared,
}

struct PopupWindow {
    handle: WindowHandle<bar::Bar>,
    hwnd: Hwnd,
    view: Rc<Cell<PopupView>>,
    /// The window to give the foreground back to, `None` when this run may
    /// not take the foreground.
    prev: Option<Hwnd>,
    /// Closes the confirmation once its time is up.
    closing: Option<Task<()>>,
}

/// The window around a disc at `disc`, `width` logical pixels wide on a
/// monitor at `dpi`, growing to the left of the disc or to its right.
fn icon_rect(disc: PhysRect, width: u16, dpi: u32, toward_left: bool) -> PhysRect {
    let w = (f32::from(width) * dpi as f32 / 96.).round() as i32;
    let w = w.max(disc.w);
    PhysRect {
        x: if toward_left {
            disc.x + disc.w - w
        } else {
            disc.x
        },
        w,
        ..disc
    }
}

/// The disc inside a window at `rect`, which grew to the left of it or to
/// its right. The disc is as wide as the window is tall.
fn disc_of(rect: PhysRect, toward_left: bool) -> PhysRect {
    PhysRect {
        x: if toward_left {
            rect.x + rect.w - rect.h
        } else {
            rect.x
        },
        w: rect.h,
        ..rect
    }
}

/// Whether a disc on `work` grows to its left: it rests on the right half.
fn grows_left(disc: PhysRect, work: PhysRect) -> bool {
    disc.x + disc.w / 2 >= work.x + work.w / 2
}

pub struct Float {
    library: Entity<AppLibrary>,
    ticker: Entity<Ticker>,
    /// The main window, which lives as long as the process while the
    /// companion is on.
    main: Hwnd,
    companion_allowed: bool,
    take_foreground: bool,
    system_wide: bool,
    /// True while Flumen is staying silently in the tray from `--tray` before
    /// the user has opened the main window.
    launched_hidden: bool,
    events: FloatSender,
    os: OsSender,
    os_events: OsEvents,
    /// The record as the controller last heard of it.
    seen: Companion,
    tray: Option<Tray>,
    hotkeys: Hotkeys,
    hotkey: HotkeyStatus,
    /// Settings is recording a new hotkey, so none is registered: the
    /// registered one would take its own combination before the recorder
    /// heard it, and it could never be recorded as itself.
    hotkey_held: bool,
    /// Open exactly while the companion is on.
    icon: Option<IconWindow>,
    /// Open exactly while the popup shows.
    popup: Option<PopupWindow>,
    /// The effects being applied give the foreground back as the popup
    /// closes, and the report waits to hear whether Windows agreed.
    returning: bool,
}

impl Float {
    /// Built once, by the shell, in the main window. It starts the task
    /// that takes the events, and sends the first one as the main window
    /// draws its first frame, so the companion never delays launch.
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: Entity<Ticker>,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Float>,
    ) -> Float {
        let (tx, inbox) = async_channel::unbounded::<Message>();
        let events = FloatSender(tx.clone());
        let os = OsSender::new(tx);
        let os_events = OsEvents::install(os.clone(), launch.first);

        cx.spawn(async move |float, cx| {
            while let Ok(message) = inbox.recv().await {
                let effects = match message {
                    Message::Event(event) => {
                        match float.update(cx, |float, cx| float.handle(event, cx)) {
                            Ok(effects) => effects,
                            Err(_) => break,
                        }
                    }
                    Message::Apply(effects) => effects,
                };
                // Between the two updates no `App` is borrowed, which is
                // what `apply` needs.
                let applied = platform::apply(effects);
                if float
                    .update(cx, |float, cx| float.report(applied, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        cx.observe(&library, |float, library, cx| {
            let record = library.read(cx).companion();
            if float.seen != record {
                float.seen = record;
                float.events.send(FloatEvent::CompanionChanged);
            }
        })
        .detach();
        cx.observe_global::<Theme>(|float, _| {
            if let Some(tray) = &float.tray {
                tray.redraw();
            }
        })
        .detach();
        cx.observe_global::<crate::i18n::LanguageChanged>(|float, _| {
            if let Some(tray) = &float.tray {
                tray.relabel();
            }
        })
        .detach();
        let displays = events.clone();
        cx.observe_displays(move |_, _| displays.send(FloatEvent::DisplaysChanged))
            .detach();
        let first = events.clone();
        if launch.start_in_tray {
            // A hidden main window does not paint a frame until shown, so
            // reconcile via `defer` rather than waiting for `on_next_frame`.
            cx.defer(move |_| first.send(FloatEvent::CompanionChanged));
        } else {
            window.on_next_frame(move |_, _| first.send(FloatEvent::CompanionChanged));
        }

        let replayed = cx.weak_entity();
        replay::on_os_step(
            move |event, cx| match replayed.upgrade() {
                Some(float) => float.update(cx, |float, cx| float.replayed(event, cx)),
                None => OsOutcome::Ignored("the main window is gone".into()),
            },
            cx,
        );

        let hotkeys = if launch.system_wide {
            Hotkeys::new(&os_events).unwrap_or_else(|error| {
                eprintln!("flumen: no global hotkey: {error}");
                // Each hotkey is then refused with the reason, so Settings
                // says it failed rather than that it is only pretend.
                Hotkeys::broken(error)
            })
        } else {
            Hotkeys::pretend(launch.taken)
        };
        Float {
            seen: library.read(cx).companion(),
            library,
            ticker,
            main: Hwnd::of(window),
            companion_allowed: launch.companion,
            take_foreground: launch.take_foreground,
            system_wide: launch.system_wide,
            launched_hidden: launch.start_in_tray,
            events,
            os,
            os_events,
            tray: None,
            hotkeys,
            hotkey: HotkeyStatus::Off,
            hotkey_held: false,
            icon: None,
            popup: None,
            returning: false,
        }
    }

    /// For the main window's close handler, the one place that decides
    /// whether Close hides or closes. With the companion on, and always on a
    /// Mac, it asks the controller to hide the window and returns false.
    /// Otherwise it returns true, the window is destroyed, and the app
    /// quits.
    ///
    /// It also returns true when nothing on screen could bring the window
    /// back: the tray icon failed to appear and the icon is hidden. Hiding
    /// then would leave Flumen running with no way to reach it.
    pub fn main_may_close(&self, cx: &App) -> bool {
        let closes = self.closes(cx);
        if !closes {
            self.events.send(FloatEvent::MainCloseAsked);
        }
        closes
    }

    /// Whether Close would destroy the main window now. Where the app stays
    /// in the Dock it never does, since the Dock can always bring it back.
    fn closes(&self, cx: &App) -> bool {
        !platform::STAYS_IN_DOCK
            && main_closes(self.wanted(cx), self.tray.is_some(), self.icon.is_some())
    }

    /// Brings the main window back, as the tray's **Open Flumen** does.
    pub fn open_main(&self) {
        self.events.send(FloatEvent::OpenMain);
    }

    /// For the settings popover's status line.
    pub fn hotkey_status(&self) -> &HotkeyStatus {
        &self.hotkey
    }

    /// Settings' **Preview**: the capture bar, as the hotkey opens it.
    pub fn preview_capture(&self) {
        self.events.send(FloatEvent::Hotkey);
    }

    /// Called from the quit hook, before the writer flushes. It lets go of
    /// the tray icon and the hotkey, and changes no window.
    pub fn before_quit(&mut self, cx: &mut Context<Float>) {
        self.quit_popup(cx);
        self.tray = None;
        let _ = self.hotkeys.set(None);
    }

    /// The one entry point. It changes GPUI state here, and returns the
    /// changes to Windows' windows for the caller to apply once the `App`
    /// is released. An event `ignores` names does nothing.
    pub fn handle(&mut self, event: FloatEvent, cx: &mut Context<Float>) -> Effects {
        let mut out = Effects::default();
        if let Some(why) = self.ignores(event, cx) {
            FloatReport::ignored(cx, event.kind(), why);
            return out;
        }
        // The icon asks for its width on every hover, which says nothing
        // about what the companion did.
        if !matches!(event, FloatEvent::IconWidth(_)) {
            FloatReport::event(cx, event.kind());
        }
        // The settings popover shows the hotkey's status, which only
        // changes in here.
        cx.notify();
        match event {
            FloatEvent::CompanionChanged => self.reconcile(&mut out, cx),
            FloatEvent::Hotkey | FloatEvent::TrayMenu(TrayItem::Capture) => {
                self.open_popup(PopupView::Capture, &mut out, cx)
            }
            FloatEvent::IconClicked => self.icon_clicked(&mut out, cx),
            FloatEvent::IconWidth(width) => {
                FloatReport::icon_width(cx, width);
                self.icon_width(width, &mut out)
            }
            // The move loop moves the window; the drop settles it. A bar
            // left open while the disc was pressed closes as a click away
            // would have closed it.
            FloatEvent::DragStarted => {
                if let Some(icon) = &self.icon {
                    icon.shared.away_held.set(false);
                }
                if matches!(self.popup(), Some(PopupView::Capture | PopupView::Timer)) {
                    self.close_popup(Dismiss::Away, &mut out, cx)
                }
            }
            FloatEvent::Dismiss(how) => self.close_popup(how, &mut out, cx),
            FloatEvent::TrayClick => {
                if self.wanted(cx) == Wanted::Off {
                    self.show_main(&mut out, cx);
                } else {
                    self.library.update(cx, |library, cx| {
                        let record = library.companion();
                        library.set_companion(record.with_icon_shown(!record.icon_shown()));
                        cx.notify();
                    });
                }
            }
            FloatEvent::TrayMenu(TrayItem::Toggle) => {
                self.library.update(cx, |library, cx| {
                    let record = library.companion();
                    library.set_companion(record.with_icon_shown(!record.icon_shown()));
                    cx.notify();
                });
            }
            FloatEvent::SecondLaunch => {
                crate::pdf::open_requested(self.library.clone(), cx);
                self.show_main(&mut out, cx)
            }
            FloatEvent::TrayMenu(TrayItem::Open) | FloatEvent::OpenMain => {
                self.show_main(&mut out, cx)
            }

            // While saves fail, quitting would lose the unsaved changes:
            // the main window comes up with the question instead.
            // The last save keeps the companion bar's text, which updates
            // this controller, so it runs once this event is handled.
            FloatEvent::TrayMenu(TrayItem::Quit) | FloatEvent::IconCloseAsked => {
                let events = self.events.clone();
                cx.defer(move |cx| {
                    if crate::quit_ask::asks(crate::quit_ask::QuitWay::Quit, cx) {
                        events.send(FloatEvent::OpenMain);
                    } else {
                        cx.quit();
                    }
                });
            }
            // The system was told to wait. What the fields hold is kept and
            // saved; if that save fails or doesn't finish, the main window
            // comes up with the question, as a Quit while saves fail does,
            // and otherwise the session may end.
            FloatEvent::SessionEndRefused => {
                let events = self.events.clone();
                cx.defer(move |cx| {
                    if crate::quit_ask::last_save_fails(cx) {
                        platform::session_end_answered(false);
                        crate::quit_ask::show_ask(crate::quit_ask::QuitWay::Quit, cx);
                        events.send(FloatEvent::OpenMain);
                    } else {
                        platform::session_end_answered(true);
                    }
                });
            }
            // The companion may have turned off, or its tray icon gone,
            // since Close was asked: then the window closes after all, by
            // its own close handler, rather than ignore the click.
            FloatEvent::MainCloseAsked if self.closes(cx) => {
                let _ = platform::request_close(self.main);
            }
            FloatEvent::MainCloseAsked => out.push(Effect::Hide(self.main)),
            FloatEvent::DragEnded(hwnd) => self.icon_dropped(hwnd, &mut out, cx),
            FloatEvent::DisplaysChanged => self.displays_changed(&mut out, cx),
        }
        out
    }

    /// Why `event` would do nothing now, if it would. `handle` asks first,
    /// and so does a replay's `os` step before it sends, so a step the app
    /// ignores fails instead of passing by doing nothing.
    pub fn ignores(&self, event: FloatEvent, cx: &App) -> Option<&'static str> {
        let off = self.wanted(cx) == Wanted::Off;
        match event {
            FloatEvent::CompanionChanged
            | FloatEvent::SecondLaunch
            | FloatEvent::OpenMain
            | FloatEvent::MainCloseAsked
            | FloatEvent::IconCloseAsked
            | FloatEvent::SessionEndRefused => None,
            FloatEvent::TrayClick | FloatEvent::TrayMenu(TrayItem::Open | TrayItem::Quit)
                if self.tray.is_some() =>
            {
                None
            }
            _ if off => Some("the companion is off"),
            FloatEvent::TrayClick
            | FloatEvent::TrayMenu(TrayItem::Toggle | TrayItem::Open | TrayItem::Quit)
            | FloatEvent::DragEnded(_) => None,
            FloatEvent::IconWidth(_) | FloatEvent::DragStarted => {
                self.icon.is_none().then_some("the icon is not open")
            }
            FloatEvent::Hotkey
            | FloatEvent::TrayMenu(TrayItem::Capture)
            | FloatEvent::IconClicked
            | FloatEvent::Dismiss(_) => self.popup_ignores(event),
            FloatEvent::DisplaysChanged => self.places_ignore(),
        }
    }

    fn wanted(&self, cx: &App) -> Wanted {
        wanted(self.library.read(cx).companion(), self.companion_allowed)
    }

    /// Makes what exists match the stored record and the launch. Running it
    /// again changes nothing.
    fn reconcile(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        match self.wanted(cx) {
            Wanted::Off => {
                if self.popup().is_some() {
                    self.close_popup(Dismiss::Off, out, cx);
                }
                if let Some(icon) = self.icon.take() {
                    let _ = icon
                        .handle
                        .update(cx, |_, window, _| window.remove_window());
                }
                let _ = self.hotkeys.set(None);
                self.hotkey = HotkeyStatus::Off;
                if platform::STAYS_IN_DOCK {
                    // The Dock brings a hidden main window back.
                    self.tray = None;
                } else if self.launched_hidden && platform::is_hidden(self.main) {
                    // Flumen was launched silently in the tray (e.g. for MCP):
                    // keep a minimal tray icon (Open Flumen / Quit Flumen) so the
                    // user can reach or quit Flumen without popping the window.
                    if self.tray.is_none() {
                        self.tray = self.new_minimal_tray();
                    }
                } else {
                    self.tray = None;
                    // A hidden main window with no tray icon could never come
                    // back.
                    if platform::is_hidden(self.main) {
                        out.push(Effect::BringBack(self.main));
                    }
                }
            }
            Wanted::On { icon_shown, hotkey } => {
                if self.tray.as_ref().is_none_or(Tray::is_minimal) {
                    self.tray = self.new_tray(icon_shown);
                }
                if let Some(tray) = &self.tray {
                    tray.set_icon_shown(icon_shown);
                }
                self.register_hotkey(hotkey);
                if self.icon.is_none() {
                    self.open_icon(out, cx);
                }
                if let Some(icon) = &self.icon {
                    out.push(if icon_shown {
                        Effect::Show(icon.hwnd)
                    } else {
                        Effect::Hide(icon.hwnd)
                    });
                }
            }
        }
    }

    /// While Settings records a new hotkey, none is registered; once it
    /// stops, the record's is again.
    pub fn hold_hotkey(&mut self, held: bool, cx: &mut Context<Float>) {
        if self.hotkey_held == held {
            return;
        }
        self.hotkey_held = held;
        if held {
            let _ = self.hotkeys.set(None);
        } else if let Wanted::On { hotkey, .. } = self.wanted(cx) {
            self.register_hotkey(hotkey);
        }
        cx.notify();
    }

    /// Registers `hotkey`, unless Settings holds it, and keeps its status.
    fn register_hotkey(&mut self, hotkey: Hotkey) {
        if self.hotkey_held {
            let _ = self.hotkeys.set(None);
            return;
        }
        self.hotkey = match self.hotkeys.set(Some(hotkey)) {
            Ok(()) if self.hotkeys.is_pretend() => HotkeyStatus::Pretend,
            Ok(()) => HotkeyStatus::Active,
            Err(refusal) => {
                // `set` kept the one before. The record no longer
                // names it, so it must not go on working.
                let _ = self.hotkeys.set(None);
                HotkeyStatus::Refused(refusal)
            }
        };
    }

    fn new_tray(&self, icon_shown: bool) -> Option<Tray> {
        if !self.system_wide {
            return Some(Tray::pretend());
        }
        Tray::new(&self.os_events, icon_shown)
            .inspect_err(|error| eprintln!("flumen: no tray icon: {error}"))
            .ok()
    }

    fn new_minimal_tray(&self) -> Option<Tray> {
        if !self.system_wide {
            return Some(Tray::pretend());
        }
        Tray::new_minimal(&self.os_events)
            .inspect_err(|error| eprintln!("flumen: no tray icon: {error}"))
            .ok()
    }

    fn open_icon(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        let Some((monitor, rect)) = self.start_place(&platform::monitors(), cx) else {
            eprintln!("flumen: no monitor to put the icon on");
            return;
        };
        let shared = icon::Shared::default();
        shared.toward_left.set(grows_left(rect, monitor.work));
        let (library, ticker, events, view_shared) = (
            self.library.clone(),
            self.ticker.clone(),
            self.events.clone(),
            shared.clone(),
        );
        let disc = Outline::of(&[RoundRect {
            x: 0,
            y: 0,
            w: rect.w,
            h: rect.h,
            radius: rect.h / 2,
        }]);
        let opened = open_companion_window(
            &monitor,
            rect,
            SeatKind::Icon,
            Some(disc),
            out,
            cx,
            |window, cx| {
                cx.new(|cx| icon::IconView::new(library, &ticker, events, view_shared, window, cx))
            },
        );
        match opened {
            Ok((handle, hwnd)) => {
                platform::watch_drag_end(hwnd, &self.os);
                self.icon = Some(IconWindow {
                    handle,
                    hwnd,
                    monitor: monitor.key,
                    disc: rect,
                    width: icon::DISC as u16,
                    shared,
                });
            }
            Err(error) => eprintln!("flumen: the icon window did not open: {error}"),
        }
    }

    /// Shows the main window, restored if it was minimized, and gives it
    /// the foreground when this run may take it.
    /// Where Windows events for the companion go.
    pub fn os_sender(&self) -> OsSender {
        self.os.clone()
    }

    fn show_main(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        self.launched_hidden = false;
        if self.popup().is_some() {
            self.close_popup(Dismiss::OpenMain, out, cx);
        }
        out.push(Effect::BringBack(self.main));
        if self.take_foreground {
            out.push(Effect::Foreground(self.main));
        }
        if self.wanted(cx) == Wanted::Off {
            self.tray = None;
        }
    }

    /// Records, for `--report-float`, what Windows says after the effects
    /// ran: a field here could disagree with the screen.
    fn report(&mut self, applied: Applied, cx: &mut Context<Float>) {
        self.popup_applied(applied, cx);
        if let Some(icon) = &self.icon {
            let open = self.popup.is_some();
            icon.shared.bar_capturing.set(matches!(
                self.popup(),
                Some(PopupView::Capture | PopupView::Timer)
            ));
            if icon.shared.bar_open.replace(open) != open {
                let _ = icon.handle.update(cx, |_, _, cx| cx.notify());
            }
        }
        if !cx.has_global::<FloatReport>() {
            return;
        }
        let on = self.wanted(cx) != Wanted::Off;
        let snapshot = FloatSnapshot {
            main: shown_or_hidden(self.main),
            icon: self
                .icon
                .as_ref()
                .map_or("off", |i| shown_or_hidden(i.hwnd)),
            popup: match self.popup() {
                None => "closed",
                Some(PopupView::Capture) => "capture",
                Some(PopupView::Timer) => "timer",
                Some(PopupView::Confirm) => "confirm",
            },
            tray: match &self.tray {
                None => "off",
                Some(tray) if tray.is_pretend() => "pretend",
                Some(_) => "on",
            },
            hotkey: on.then(|| self.seen.hotkey().to_string()),
            hotkey_status: self.hotkey.name(),
        };
        FloatReport::observe(cx, snapshot);
        let icon = self.icon.as_ref().and_then(|icon| {
            let window = platform::window_rect(icon.hwnd)?;
            let rect = disc_of(window, icon.shared.toward_left.get());
            let monitor = platform::monitor_of(icon.hwnd)?;
            let offset = place::offset_of(rect, &monitor);
            Some(IconSnapshot {
                monitor: monitor.key.as_str().to_owned(),
                rect: (rect.x, rect.y, rect.w, rect.h),
                dpi: platform::dpi_of(icon.hwnd)?,
                offset: (offset.x(), offset.y()),
            })
        });
        if let Some(icon) = icon {
            FloatReport::observe_icon(cx, icon);
        }
    }

    /// A replay's `os` step: the same event the Windows adapter sends for
    /// it, unless the controller would ignore it now.
    fn replayed(&mut self, event: replay::OsEvent, cx: &mut Context<Float>) -> OsOutcome {
        let event = match event {
            replay::OsEvent::Hotkey => FloatEvent::Hotkey,
            replay::OsEvent::TrayClick => FloatEvent::TrayClick,
            replay::OsEvent::TrayMenu(item) => FloatEvent::TrayMenu(item),
            replay::OsEvent::ClickAway => FloatEvent::Dismiss(Dismiss::Away),
            replay::OsEvent::DisplaysChanged => FloatEvent::DisplaysChanged,
            replay::OsEvent::DragIcon { dx, dy } => {
                return match self.drag_icon(dx, dy) {
                    Ok(()) => OsOutcome::Handled,
                    Err(why) => OsOutcome::Ignored(why.into()),
                };
            }
        };
        match self.ignores(event, cx) {
            Some(why) => OsOutcome::Ignored(why.into()),
            None => {
                self.events.send(event);
                OsOutcome::Handled
            }
        }
    }

    /// Why a popup event would do nothing now: `Hotkey`,
    /// `TrayMenu(Capture)`, `IconClicked`, or `Dismiss(..)`, with the
    /// companion on.
    fn popup_ignores(&self, event: FloatEvent) -> Option<&'static str> {
        match event {
            FloatEvent::Dismiss(_) if self.popup.is_none() => Some("the popup is closed"),
            FloatEvent::Dismiss(Dismiss::Done) if self.popup() != Some(PopupView::Confirm) => {
                Some("the confirmation is not showing")
            }
            FloatEvent::Dismiss(Dismiss::Away) if self.disc_pressed() => {
                if let Some(icon) = &self.icon {
                    icon.shared.away_held.set(true);
                }
                Some("the disc is pressed, and its click decides")
            }
            _ => None,
        }
    }

    /// Whether the bar lost the foreground to a press on the disc, whose
    /// click then decides what happens to the bar: the disc's own press
    /// heard, or, when Windows told the bar before GPUI told the disc, the
    /// real button down with the real pointer over the disc.
    fn disc_pressed(&self) -> bool {
        self.icon.as_ref().is_some_and(|icon| {
            icon.shared.pressed.get()
                || (self.system_wide
                    && platform::primary_button_down()
                    && platform::pointer_over(icon.hwnd))
        })
    }

    /// A click on the disc: with the bar open it closes the bar as a click
    /// away does, keeping what was typed; during the confirmation it opens
    /// a fresh bar; with nothing open it opens the bar, or the timer while
    /// a session runs. What was open is read as the press came, so a bar
    /// that closed between the press and the release stays closed.
    fn icon_clicked(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        if let Some(icon) = &self.icon {
            icon.shared.away_held.set(false);
        }
        let open_at_press = self
            .icon
            .as_ref()
            .is_some_and(|icon| icon.shared.open_at_press.replace(false));
        match self.popup() {
            Some(PopupView::Capture | PopupView::Timer) => {
                self.close_popup(Dismiss::Toggle, out, cx)
            }
            Some(PopupView::Confirm) if open_at_press => {}
            None if open_at_press => {}
            Some(PopupView::Confirm) | None => {
                let view = self.click_view(cx);
                self.open_popup(view, out, cx)
            }
        }
    }

    /// What the popup shows, `None` while it is closed. The report prints
    /// it, and a click on the icon closes an open popup.
    fn popup(&self) -> Option<PopupView> {
        self.popup.as_ref().map(|popup| popup.view.get())
    }

    /// What a click on the icon opens: the timer while a session runs or
    /// waits, the capture otherwise.
    fn click_view(&self, cx: &App) -> PopupView {
        let face = Face::of_library(self.library.read(cx), Clock::now(cx));
        match face.state {
            FaceState::Idle => PopupView::Capture,
            _ => PopupView::Timer,
        }
    }

    /// `Hotkey`, `TrayMenu(Capture)`, and a click on the icon with the bar
    /// closed or confirming. With the bar already open it shows `view`; a
    /// confirmation gives way to a fresh capture, which takes the
    /// foreground again. It never replaces an open bar's window.
    fn open_popup(&mut self, view: PopupView, out: &mut Effects, cx: &mut Context<Float>) {
        if view == PopupView::Timer {
            self.looked_at_timer(cx);
        }
        if let Some(popup) = &mut self.popup {
            if popup.view.get() == PopupView::Confirm {
                popup.closing = None;
                if self.take_foreground {
                    popup.prev = return_to(
                        platform::foreground(),
                        self.main,
                        !platform::is_hidden(self.main),
                    )
                    .or(popup.prev);
                    out.push(Effect::Foreground(popup.hwnd));
                }
                let _ = popup
                    .handle
                    .update(cx, |bar, window, cx| bar.reopen(view, window, cx));
            } else {
                let _ = popup
                    .handle
                    .update(cx, |bar, window, cx| bar.show(view, window, cx));
            }
            return;
        }
        // Read before the bar exists, which would then be the foreground.
        let back = return_to(
            platform::foreground(),
            self.main,
            !platform::is_hidden(self.main),
        );
        let prev = back.filter(|_| self.take_foreground);
        // The monitor the icon is on, or else the user's window, or else
        // the pointer, which has just been on the tray when the menu asked.
        let monitor = self
            .icon
            .as_ref()
            .filter(|icon| !platform::is_hidden(icon.hwnd))
            .and_then(|icon| platform::monitor_of(icon.hwnd))
            .or_else(|| back.and_then(platform::monitor_holding))
            .or_else(platform::pointer_monitor)
            .or_else(|| platform::monitors().into_iter().find(|m| m.primary));
        let Some(monitor) = monitor else {
            eprintln!("flumen: no monitor to put the bar on");
            return;
        };
        let rect = bar::place(monitor.work, monitor.dpi);
        let view_cell = Rc::new(Cell::new(view));
        let (library, ticker, events, shown) = (
            self.library.clone(),
            self.ticker.clone(),
            self.events.clone(),
            view_cell.clone(),
        );
        // The bar's own ways of closing are handled as soon as the key or
        // the activation change that asked has been dispatched, not a turn
        // later through the channel, so a crash right after a click away
        // still finds the text saved. Deferred, because the bar's window
        // is borrowed while it dispatches. The effects still go to the task that
        // applies them.
        let float = cx.weak_entity();
        let dismiss: bar::Dismisser = Rc::new(move |how, cx: &mut App| {
            let float = float.clone();
            cx.defer(move |cx| {
                let _ = float.update(cx, |float, cx| {
                    let effects = float.handle(FloatEvent::Dismiss(how), cx);
                    let _ = float.events.0.try_send(Message::Apply(effects));
                });
            });
        });
        let first = bar::first_outline(monitor.dpi, !prefs::hints_seen(cx));
        let opened = open_companion_window(
            &monitor,
            rect,
            SeatKind::Popup,
            Some(first),
            out,
            cx,
            |window, cx| {
                cx.new(|cx| {
                    bar::Bar::new(library, ticker, events, dismiss, shown, view, window, cx)
                })
            },
        );
        match opened {
            Ok((handle, hwnd)) => {
                if self.take_foreground {
                    out.push(Effect::Foreground(hwnd));
                }
                self.popup = Some(PopupWindow {
                    handle,
                    hwnd,
                    view: view_cell,
                    prev,
                    closing: None,
                });
            }
            Err(error) => eprintln!("flumen: the bar did not open: {error}"),
        }
    }

    /// The time's-up pill stops pulsing once the timer is opened.
    fn looked_at_timer(&mut self, cx: &mut Context<Float>) {
        if let Some(icon) = &self.icon {
            icon.shared.looked.set(true);
            let _ = icon.handle.update(cx, |_, _, cx| cx.notify());
        }
    }

    /// Every way the bar closes: `Dismiss(..)` from its own keys or a click
    /// elsewhere, a click on the icon (`Toggle`), opening the main window
    /// (`OpenMain`), and the companion turning off (`Off`). `Esc` throws
    /// away what the bar holds, but a card run's saved cards stay and
    /// are confirmed; every other close saves it. A save the
    /// person made shows the confirmation for under two seconds while the
    /// foreground goes back, and an empty bar closes at once.
    fn close_popup(&mut self, how: Dismiss, out: &mut Effects, cx: &mut Context<Float>) {
        let Some(view) = self.popup() else {
            return;
        };
        match how {
            Dismiss::Done => self.remove_popup(cx),
            Dismiss::OpenMain | Dismiss::Off => {
                self.finish_quietly(cx);
                self.remove_popup(cx);
                FloatReport::foreground(cx, "left", None);
            }
            Dismiss::Saved => {
                self.give_back(how, out, cx);
                self.confirm_then_close(cx);
            }
            Dismiss::Escape | Dismiss::Toggle | Dismiss::Away if view == PopupView::Confirm => {
                self.remove_popup(cx)
            }
            Dismiss::Escape => {
                let confirm = self
                    .popup
                    .as_ref()
                    .and_then(|popup| {
                        popup
                            .handle
                            .update(cx, |bar, window, cx| bar.discard(window, cx))
                            .ok()
                    })
                    .unwrap_or(false);
                self.give_back(how, out, cx);
                if confirm {
                    self.confirm_then_close(cx);
                } else {
                    self.remove_popup(cx);
                }
            }
            Dismiss::Toggle | Dismiss::Away => {
                let kept = self
                    .popup
                    .as_ref()
                    .and_then(|popup| {
                        popup
                            .handle
                            .update(cx, |bar, window, cx| {
                                bar.finish(true, quick::Save::Close, window, cx)
                            })
                            .ok()
                    })
                    .unwrap_or(false);
                if kept {
                    self.give_back(how, out, cx);
                    self.confirm_then_close(cx);
                } else {
                    self.give_back(how, out, cx);
                    self.remove_popup(cx);
                }
            }
        }
    }

    /// Gives the foreground back to the window it came from, after Esc,
    /// Enter, or a click on the icon. A click elsewhere leaves it there.
    fn give_back(&mut self, how: Dismiss, out: &mut Effects, cx: &mut Context<Float>) {
        if how == Dismiss::Away {
            return FloatReport::foreground(cx, "left", None);
        }
        match self.popup.as_mut().and_then(|popup| popup.prev.take()) {
            Some(prev) => {
                out.push(Effect::Foreground(prev));
                self.returning = true;
            }
            None => FloatReport::foreground(cx, "none", None),
        }
    }

    fn confirm_then_close(&mut self, cx: &mut Context<Float>) {
        let Some(popup) = &mut self.popup else {
            return;
        };
        popup.closing = Some(cx.spawn(async move |float, cx| {
            cx.background_executor().timer(CONFIRM_FOR).await;
            let _ = float.update(cx, |float, cx| {
                let effects = float.handle(FloatEvent::Dismiss(Dismiss::Done), cx);
                let _ = float.events.0.try_send(Message::Apply(effects));
            });
        }));
    }

    /// Keeps what the companion bar holds, as a quit does, and leaves the
    /// bar open: the last save before a quit runs this, and the quit may
    /// still wait for an answer.
    pub fn keep_popup_text(&mut self, cx: &mut Context<Float>) {
        self.finish_quietly(cx);
    }

    fn finish_quietly(&mut self, cx: &mut Context<Float>) {
        if let Some(popup) = &self.popup {
            let _ = popup.handle.update(cx, |bar, _, cx| bar.finish_quietly(cx));
        }
    }

    fn remove_popup(&mut self, cx: &mut Context<Float>) {
        if let Some(popup) = self.popup.take() {
            let _ = popup
                .handle
                .update(cx, |_, window, _| window.remove_window());
        }
    }

    /// Runs after each event's effects were applied, with what they
    /// achieved, such as whether a `Foreground` effect got the foreground.
    fn popup_applied(&mut self, applied: Applied, cx: &mut Context<Float>) {
        if std::mem::take(&mut self.returning) {
            FloatReport::foreground(cx, "returned", applied.foreground);
        }
    }

    /// The app is quitting, and the writer flushes right after: keep what
    /// the bar holds.
    fn quit_popup(&mut self, cx: &mut Context<Float>) {
        self.finish_quietly(cx);
        self.popup = None;
    }

    /// The icon's view asked for a window of another width.
    /// The disc is where its window is now, never where it was before a
    /// move the user made, and nothing resizes the window during a drag.
    fn icon_width(&mut self, width: u16, out: &mut Effects) {
        let Some(icon) = self.icon.as_mut() else {
            return;
        };
        icon.width = width;
        if icon.shared.dragging.get() {
            return;
        }
        let Some(dpi) = platform::dpi_of(icon.hwnd) else {
            return;
        };
        let left = icon.shared.toward_left.get();
        if let Some(now) = platform::window_rect(icon.hwnd) {
            icon.disc = disc_of(now, left);
        }
        let rect = icon_rect(icon.disc, width, dpi, left);
        if platform::window_rect(icon.hwnd) != Some(rect) {
            out.push(Effect::Move {
                hwnd: icon.hwnd,
                rect,
            });
        }
    }

    /// Why `DisplaysChanged` would do nothing now, with the companion on.
    fn places_ignore(&self) -> Option<&'static str> {
        self.icon.is_none().then_some("the icon is not open")
    }

    /// The monitor the icon opens on and its rectangle there: the latest
    /// place the user dragged it to among the monitors plugged in, or the
    /// default place on the primary.
    fn start_place(&self, monitors: &[Monitor], cx: &App) -> Option<(Monitor, PhysRect)> {
        let (monitor, rect) = place::start(self.library.read(cx).icon_places(), monitors)?;
        Some((monitor.clone(), rect))
    }

    /// The user's drag of the icon ended, or a replay's `drag-icon` moved
    /// it. The only place that may remember where the icon is: the app's
    /// own placements never come here.
    fn icon_dropped(&mut self, hwnd: Hwnd, out: &mut Effects, cx: &mut Context<Float>) {
        let Some(icon) = self.icon.as_mut().filter(|icon| icon.hwnd == hwnd) else {
            return;
        };
        // The drag is over whatever the lookups below find: a stuck flag
        // would freeze the window's width and hide the label until the
        // pointer next crossed the icon.
        icon.shared.dragging.set(false);
        let monitors = platform::monitors();
        let looked = platform::window_rect(hwnd).and_then(|rect| {
            let disc = disc_of(rect, icon.shared.toward_left.get());
            place::dropped(disc, &monitors).map(|found| (rect, found))
        });
        let Some((rect, (monitor, offset, settled))) = looked else {
            // No window rectangle or no monitor (one unplugged at the drop,
            // a lock): keep the old place, but let the view take its size
            // and shape again.
            let _ = icon.handle.update(cx, |view, _, cx| view.reshape(cx));
            return;
        };
        icon.disc = settled;
        icon.shared
            .toward_left
            .set(grows_left(settled, monitor.work));
        let window = icon_rect(
            settled,
            icon.width,
            monitor.dpi,
            icon.shared.toward_left.get(),
        );
        if window != rect {
            out.push(Effect::Move { hwnd, rect: window });
        }
        let _ = icon.handle.update(cx, |view, _, cx| view.reshape(cx));
        icon.monitor = monitor.key.clone();
        let (key, now) = (monitor.key.clone(), Clock::now(cx));
        self.library
            .update(cx, |library, _| library.place_icon(key, offset, now));
    }

    /// A display was plugged, unplugged, or rearranged, or its scale or
    /// taskbar changed. The icon goes back inside its monitor's work area,
    /// or to where it would start when its monitor is gone. Nothing is
    /// remembered.
    fn displays_changed(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        let monitors = platform::monitors();
        let start = self.start_place(&monitors, cx);
        let Some(icon) = self.icon.as_mut() else {
            return;
        };
        let Some(rect) = platform::window_rect(icon.hwnd) else {
            return;
        };
        let disc = disc_of(rect, icon.shared.toward_left.get());
        let (monitor, seat) = match monitors.iter().find(|m| m.key == icon.monitor) {
            Some(monitor) => {
                let side = place::side(monitor.dpi);
                let sized = PhysRect {
                    w: side,
                    h: side,
                    ..disc
                };
                (monitor.clone(), place::settle(sized, monitor.work))
            }
            None => match start {
                Some((monitor, seat)) => (monitor, seat),
                None => return,
            },
        };
        icon.monitor = monitor.key.clone();
        icon.disc = seat;
        icon.shared.toward_left.set(grows_left(seat, monitor.work));
        let window = icon_rect(seat, icon.width, monitor.dpi, icon.shared.toward_left.get());
        if window != rect {
            out.push(Effect::Move {
                hwnd: icon.hwnd,
                rect: window,
            });
        }
        let _ = icon.handle.update(cx, |view, _, cx| view.reshape(cx));
    }

    /// A replay's `drag-icon`: moves the icon by physical pixels, at the
    /// size of the monitor it lands on, then sends the `DragEnded` the
    /// user's own drag ends with. The move is applied before that event is
    /// handled.
    fn drag_icon(&mut self, dx: i32, dy: i32) -> Result<(), &'static str> {
        let icon = self.icon.as_ref().ok_or("the icon is not open")?;
        if platform::is_hidden(icon.hwnd) {
            return Err("the icon is hidden");
        }
        let from = platform::window_rect(icon.hwnd).ok_or("the icon is not open")?;
        let moved = PhysRect {
            x: from.x + dx,
            y: from.y + dy,
            ..from
        };
        let monitor = place::holder(moved, &platform::monitors()).cloned();
        let side = monitor
            .as_ref()
            .map_or(from.h, |monitor| place::side(monitor.dpi));
        let dpi = monitor.map_or(96, |monitor| monitor.dpi);
        let left = icon.shared.toward_left.get();
        let disc = PhysRect {
            w: side,
            h: side,
            ..disc_of(moved, left)
        };
        let mut effects = Effects::default();
        effects.push(Effect::Move {
            hwnd: icon.hwnd,
            rect: icon_rect(disc, icon.width, dpi, left),
        });
        let _ = self.events.0.try_send(Message::Apply(effects));
        self.events.send(FloatEvent::DragEnded(icon.hwnd));
        Ok(())
    }
}

fn shown_or_hidden(hwnd: Hwnd) -> &'static str {
    if platform::is_hidden(hwnd) {
        "hidden"
    } else {
        "shown"
    }
}

/// Opens a companion window on `monitor` and pushes the `Seat` that gives
/// it its style and its exact rectangle. GPUI gets explicit bounds on that
/// display: without them it copies the active window's, and bounds whose
/// centre is off the display become a large centred window. The sizes are
/// fixed, so nothing calls `Window::resize` afterwards.
fn open_companion_window<V: 'static + Render>(
    monitor: &Monitor,
    rect: PhysRect,
    kind: SeatKind,
    outline: Option<Outline>,
    out: &mut Effects,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> Result<(WindowHandle<V>, Hwnd), String> {
    let logical = |physical: i32| px(physical as f32 / monitor.scale());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(logical(rect.x), logical(rect.y)),
            size(logical(rect.w), logical(rect.h)),
        ))),
        titlebar: None,
        focus: false,
        // The icon opens hidden, so an icon the setting hides never flashes
        // for a frame. The `Show` after its `Seat` shows it.
        show: kind != SeatKind::Icon,
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        // The view draws the glass. Only its region shows, so a click
        // beside the shape goes to the window under it.
        window_background: WindowBackgroundAppearance::Transparent,
        display_id: Some(monitor.display_id()),
        ..Default::default()
    };
    let handle = cx
        .open_window(options, build)
        .map_err(|error| error.to_string())?;
    let hwnd = handle
        .update(cx, |_, window, _| Hwnd::of(window))
        .map_err(|error| error.to_string())?;
    crate::platform::adopt_cursors(hwnd);
    out.push(Effect::Seat { hwnd, rect, kind });
    if let Some(outline) = outline {
        out.push(Effect::Shape { hwnd, outline });
    }
    Ok((handle, hwnd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_and_the_launch_decide_what_is_wanted() {
        let alt_f9 = Hotkey::parse("Alt+F9").unwrap();
        assert_eq!(
            wanted(Companion::DEFAULT, true),
            Wanted::On {
                icon_shown: true,
                hotkey: Hotkey::DEFAULT
            }
        );
        assert_eq!(
            wanted(Companion::new(true, false, alt_f9), true),
            Wanted::On {
                icon_shown: false,
                hotkey: alt_f9
            }
        );
        assert_eq!(
            wanted(Companion::new(false, true, alt_f9), true),
            Wanted::Off
        );
        for record in [Companion::DEFAULT, Companion::new(false, false, alt_f9)] {
            assert_eq!(wanted(record, false), Wanted::Off, "{record:?}");
        }
    }

    #[test]
    fn close_hides_the_main_window_only_while_something_can_bring_it_back() {
        let on = |icon_shown| Wanted::On {
            icon_shown,
            hotkey: Hotkey::DEFAULT,
        };
        // (icon shown by the setting, tray icon up, icon window open, closes)
        let cases = [
            (true, true, true, false),
            (true, true, false, false),
            (true, false, true, false),
            (true, false, false, true),
            (false, true, true, false),
            (false, true, false, false),
            (false, false, true, true),
            (false, false, false, true),
        ];
        for (icon_shown, tray, icon_open, closes) in cases {
            assert_eq!(
                main_closes(on(icon_shown), tray, icon_open),
                closes,
                "icon_shown={icon_shown} tray={tray} icon_open={icon_open}"
            );
        }
        for tray in [true, false] {
            for icon_open in [true, false] {
                assert!(main_closes(Wanted::Off, tray, icon_open), "off");
            }
        }
    }

    #[test]
    fn the_popup_gives_the_foreground_back_only_to_a_window_the_user_sees() {
        let (main, tray, icon, other) =
            (Hwnd::fake(1), Hwnd::fake(2), Hwnd::fake(3), Hwnd::fake(4));
        for shown in [true, false] {
            assert_eq!(
                return_to(Foreground::Other(other), main, shown),
                Some(other)
            );
            assert_eq!(return_to(Foreground::Ours(tray), main, shown), None);
            assert_eq!(return_to(Foreground::Ours(icon), main, shown), None);
            assert_eq!(return_to(Foreground::Nobody, main, shown), None);
        }
        assert_eq!(return_to(Foreground::Ours(main), main, true), Some(main));
        assert_eq!(return_to(Foreground::Ours(main), main, false), None);
    }

    #[test]
    fn every_event_has_its_own_report_name() {
        let dismissals = [
            Dismiss::Escape,
            Dismiss::Away,
            Dismiss::Toggle,
            Dismiss::OpenMain,
            Dismiss::Off,
            Dismiss::Saved,
            Dismiss::Done,
        ];
        let events = [
            FloatEvent::Hotkey,
            FloatEvent::TrayClick,
            FloatEvent::SecondLaunch,
            FloatEvent::IconClicked,
            FloatEvent::MainCloseAsked,
            FloatEvent::OpenMain,
            FloatEvent::DisplaysChanged,
            FloatEvent::CompanionChanged,
            FloatEvent::IconWidth(40),
            FloatEvent::DragStarted,
            FloatEvent::IconCloseAsked,
        ]
        .into_iter()
        .chain(TrayItem::all().map(FloatEvent::TrayMenu))
        .chain(dismissals.map(FloatEvent::Dismiss));
        let mut names = std::collections::HashSet::new();
        for event in events {
            assert!(names.insert(event.kind()), "{event:?} shares a name");
        }
        assert_eq!(
            FloatEvent::from(OsEvent::SecondLaunch).kind(),
            "second-launch"
        );
        for item in TrayItem::all() {
            assert_eq!(
                FloatEvent::TrayMenu(item).kind(),
                format!("tray-menu-{}", item.name())
            );
        }
    }
}
