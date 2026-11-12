//! The floating companion's controller.
//!
//! Every input becomes a [`FloatEvent`] on one channel: what Windows sends,
//! what the companion's own windows send, and what a replay's `os` steps
//! stand in for. One task takes each event, lets [`Float::handle`] change
//! GPUI state, and applies the window effects it returned once the `App` is
//! no longer borrowed. That task holds the app's only call of
//! `platform::apply`.

mod icon;
mod place;
mod popup;

use std::cell::Cell;
use std::rc::Rc;

use focus_model::{Companion, Hotkey, MonitorKey};
use focus_store::Writer;
use gpui::{
    App, AppContext, Bounds, Context, Entity, Render, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px, size,
};

use crate::capture;
use crate::clock::Clock;
use crate::platform::{
    self, Applied, Effect, Effects, FirstInstance, Foreground, Hotkeys, Hwnd, Monitor, OsEvent,
    OsEvents, OsSender, PhysRect, Refusal, SeatKind, Tray, TrayItem,
};
use crate::replay::{self, OsOutcome};
use crate::report::{FloatReport, FloatSnapshot, IconSnapshot};
use crate::shell::AppLibrary;
use crate::ticker::Ticker;

/// Everything the companion reacts to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FloatEvent {
    Hotkey,
    TrayClick,
    TrayMenu(TrayItem),
    /// Focus was launched again on the same data folder.
    SecondLaunch,
    /// The user's move loop on this window ended.
    DragEnded(Hwnd),
    IconClicked,
    /// The main window's close button, with the companion on.
    MainCloseAsked,
    Dismiss(Dismiss),
    /// The popup's "Open Focus".
    OpenMain,
    DisplaysChanged,
    /// The stored `Companion` record changed.
    CompanionChanged,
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
            FloatEvent::Dismiss(Dismiss::Enter) => "dismiss-enter",
            FloatEvent::Dismiss(Dismiss::Escape) => "dismiss-escape",
            FloatEvent::Dismiss(Dismiss::Away) => "dismiss-away",
            FloatEvent::Dismiss(Dismiss::Toggle) => "dismiss-toggle",
            FloatEvent::Dismiss(Dismiss::OpenMain) => "dismiss-open-main",
            FloatEvent::Dismiss(Dismiss::Off) => "dismiss-off",
            FloatEvent::OpenMain => "open-main",
            FloatEvent::DisplaysChanged => "displays-changed",
            FloatEvent::CompanionChanged => "companion-changed",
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
        }
    }
}

/// How the popup closes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dismiss {
    Enter,
    Escape,
    /// The user went to another window, so the foreground stays there.
    Away,
    /// The icon was clicked while the popup was open.
    Toggle,
    /// Leaving for the main window, which takes the foreground.
    OpenMain,
    /// The companion was turned off.
    Off,
}

/// What the popup shows while it is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupView {
    Capture,
    Timer,
}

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
    /// check never takes the hotkey from the user's own Focus.
    pub system_wide: bool,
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
    /// Registered: pressing it reaches Focus.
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
}

struct PopupWindow {
    handle: WindowHandle<popup::Popup>,
    view: Rc<Cell<PopupView>>,
    /// The window to give the foreground back to, `None` when this run may
    /// not take the foreground.
    prev: Option<Hwnd>,
}

pub struct Float {
    library: Entity<AppLibrary>,
    store: Writer,
    ticker: Entity<Ticker>,
    /// The main window, which lives as long as the process while the
    /// companion is on.
    main: Hwnd,
    companion_allowed: bool,
    take_foreground: bool,
    system_wide: bool,
    events: FloatSender,
    os: OsSender,
    os_events: OsEvents,
    /// The record as the controller last heard of it.
    seen: Companion,
    tray: Option<Tray>,
    hotkeys: Hotkeys,
    hotkey: HotkeyStatus,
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
        store: Writer,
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
        let displays = events.clone();
        cx.observe_displays(move |_, _| displays.send(FloatEvent::DisplaysChanged))
            .detach();
        let first = events.clone();
        window.on_next_frame(move |_, _| first.send(FloatEvent::CompanionChanged));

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
                eprintln!("focus: no global hotkey: {error}");
                Hotkeys::pretend(Vec::new())
            })
        } else {
            Hotkeys::pretend(launch.taken)
        };
        Float {
            seen: library.read(cx).companion(),
            library,
            store,
            ticker,
            main: Hwnd::of(window),
            companion_allowed: launch.companion,
            take_foreground: launch.take_foreground,
            system_wide: launch.system_wide,
            events,
            os,
            os_events,
            tray: None,
            hotkeys,
            hotkey: HotkeyStatus::Off,
            icon: None,
            popup: None,
            returning: false,
        }
    }

    /// For the main window's close handler, the one place that decides
    /// whether Close hides or closes. With the companion on it asks the
    /// controller to hide the window and returns false. With it off it
    /// returns true, the window is destroyed, and the app quits.
    ///
    /// It also returns true when nothing on screen could bring the window
    /// back: the tray icon failed to appear and the icon is hidden. Hiding
    /// then would leave Focus running with no way to reach it.
    pub fn main_may_close(&self, cx: &App) -> bool {
        let closes = main_closes(self.wanted(cx), self.tray.is_some(), self.icon.is_some());
        if !closes {
            self.events.send(FloatEvent::MainCloseAsked);
        }
        closes
    }

    /// For the settings popover's status line.
    pub fn hotkey_status(&self) -> &HotkeyStatus {
        &self.hotkey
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
        FloatReport::event(cx, event.kind());
        // The settings popover shows the hotkey's status, which only
        // changes in here.
        cx.notify();
        match event {
            FloatEvent::CompanionChanged => self.reconcile(&mut out, cx),
            FloatEvent::Hotkey | FloatEvent::TrayMenu(TrayItem::Capture) => {
                self.open_popup(&mut out, cx)
            }
            FloatEvent::IconClicked if self.popup().is_some() => {
                self.close_popup(Dismiss::Toggle, &mut out, cx)
            }
            FloatEvent::IconClicked => self.open_popup(&mut out, cx),
            FloatEvent::Dismiss(how) => self.close_popup(how, &mut out, cx),
            FloatEvent::TrayClick | FloatEvent::TrayMenu(TrayItem::Toggle) => {
                self.library.update(cx, |library, cx| {
                    let record = library.companion();
                    library.set_companion(record.with_icon_shown(!record.icon_shown()));
                    cx.notify();
                });
            }
            FloatEvent::TrayMenu(TrayItem::Open)
            | FloatEvent::SecondLaunch
            | FloatEvent::OpenMain => self.show_main(&mut out, cx),
            FloatEvent::TrayMenu(TrayItem::Quit) => cx.quit(),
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
            FloatEvent::CompanionChanged | FloatEvent::SecondLaunch | FloatEvent::OpenMain => None,
            _ if off => Some("the companion is off"),
            FloatEvent::TrayClick
            | FloatEvent::TrayMenu(TrayItem::Toggle | TrayItem::Open | TrayItem::Quit)
            | FloatEvent::MainCloseAsked
            | FloatEvent::DragEnded(_) => None,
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
                self.tray = None;
                let _ = self.hotkeys.set(None);
                self.hotkey = HotkeyStatus::Off;
                // A hidden main window with no tray icon could never come
                // back.
                if platform::is_hidden(self.main) {
                    out.push(Effect::BringBack(self.main));
                }
            }
            Wanted::On { icon_shown, hotkey } => {
                if self.tray.is_none() {
                    self.tray = self.new_tray(icon_shown);
                }
                if let Some(tray) = &self.tray {
                    tray.set_icon_shown(icon_shown);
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

    fn new_tray(&self, icon_shown: bool) -> Option<Tray> {
        if !self.system_wide {
            return Some(Tray::pretend());
        }
        Tray::new(&self.os_events, icon_shown)
            .inspect_err(|error| eprintln!("focus: no tray icon: {error}"))
            .ok()
    }

    fn open_icon(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        let Some((monitor, rect)) = self.start_place(&platform::monitors(), cx) else {
            eprintln!("focus: no monitor to put the icon on");
            return;
        };
        let (library, ticker, events) = (
            self.library.clone(),
            self.ticker.clone(),
            self.events.clone(),
        );
        let opened =
            open_companion_window(&monitor, rect, SeatKind::Icon, out, cx, |window, cx| {
                cx.new(|cx| icon::IconView::new(library, &ticker, events, window, cx))
            });
        match opened {
            Ok((handle, hwnd)) => {
                platform::watch_drag_end(hwnd, &self.os);
                self.icon = Some(IconWindow {
                    handle,
                    hwnd,
                    monitor: monitor.key,
                });
            }
            Err(error) => eprintln!("focus: the icon window did not open: {error}"),
        }
    }

    /// Shows the main window, restored if it was minimized, and gives it
    /// the foreground when this run may take it.
    fn show_main(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        if self.popup().is_some() {
            self.close_popup(Dismiss::OpenMain, out, cx);
        }
        out.push(Effect::BringBack(self.main));
        if self.take_foreground {
            out.push(Effect::Foreground(self.main));
        }
    }

    /// Records, for `--report-float`, what Windows says after the effects
    /// ran: a field here could disagree with the screen.
    fn report(&mut self, applied: Applied, cx: &mut Context<Float>) {
        self.popup_applied(applied, cx);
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
            let rect = platform::window_rect(icon.hwnd)?;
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
            _ => None,
        }
    }

    /// What the popup shows, `None` while it is closed. The report prints
    /// it, and a click on the icon closes an open popup.
    fn popup(&self) -> Option<PopupView> {
        self.popup.as_ref().map(|popup| popup.view.get())
    }

    /// `Hotkey`, `TrayMenu(Capture)`, and a click on the icon with the
    /// popup closed. With the popup already open it shows the capture
    /// view. It never replaces an open popup's window.
    fn open_popup(&mut self, out: &mut Effects, cx: &mut Context<Float>) {
        if let Some(popup) = &self.popup {
            let _ = popup.handle.update(cx, |popup, window, cx| {
                popup.show(PopupView::Capture, window, cx)
            });
            return;
        }
        // Read before the popup exists, which would then be the foreground.
        let back = return_to(
            platform::foreground(),
            self.main,
            !platform::is_hidden(self.main),
        );
        let prev = back.filter(|_| self.take_foreground);
        let icon = self
            .icon
            .as_ref()
            .filter(|icon| !platform::is_hidden(icon.hwnd))
            .and_then(|icon| {
                Some((
                    platform::monitor_of(icon.hwnd)?,
                    platform::window_rect(icon.hwnd)?,
                ))
            });
        let (monitor, icon_rect) = match icon {
            Some((monitor, rect)) => (monitor, Some(rect)),
            // The user's window, or else the pointer, which has just been on
            // the tray when the menu asked.
            None => {
                let Some(monitor) = back
                    .and_then(platform::monitor_holding)
                    .or_else(platform::pointer_monitor)
                    .or_else(|| platform::monitors().into_iter().find(|m| m.primary))
                else {
                    eprintln!("focus: no monitor to put the popup on");
                    return;
                };
                (monitor, None)
            }
        };
        let rect = popup::place(icon_rect, monitor.work, monitor.dpi);
        let view = Rc::new(Cell::new(PopupView::Capture));
        let (library, ticker, events, shown) = (
            self.library.clone(),
            self.ticker.clone(),
            self.events.clone(),
            view.clone(),
        );
        // The popup's own ways of closing are handled as soon as the key or
        // the activation change that asked has been dispatched, not a turn
        // later through the channel, so a crash right after Esc still finds
        // the text saved. Deferred, because the popup's window is borrowed
        // while it dispatches. The effects still go to the task that
        // applies them.
        let float = cx.weak_entity();
        let dismiss: popup::Dismisser = Rc::new(move |how, cx: &mut App| {
            let float = float.clone();
            cx.defer(move |cx| {
                let _ = float.update(cx, |float, cx| {
                    let effects = float.handle(FloatEvent::Dismiss(how), cx);
                    let _ = float.events.0.try_send(Message::Apply(effects));
                });
            });
        });
        let opened =
            open_companion_window(&monitor, rect, SeatKind::Popup, out, cx, |window, cx| {
                cx.new(|cx| popup::Popup::new(library, ticker, events, dismiss, shown, window, cx))
            });
        match opened {
            Ok((handle, hwnd)) => {
                if self.take_foreground {
                    out.push(Effect::Foreground(hwnd));
                }
                self.popup = Some(PopupWindow { handle, view, prev });
            }
            Err(error) => eprintln!("focus: the popup did not open: {error}"),
        }
    }

    /// Every way the popup closes: `Dismiss(..)` from its own keys or a
    /// click elsewhere, a click on the icon (`Toggle`), opening the main
    /// window (`OpenMain`), and the companion turning off (`Off`). The text
    /// is kept on every one, and the popup closes at once whatever keeping
    /// it takes.
    fn close_popup(&mut self, how: Dismiss, out: &mut Effects, cx: &mut Context<Float>) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let text = popup
            .handle
            .update(cx, |popup, window, cx| {
                let text = popup.text(cx);
                window.remove_window();
                text
            })
            .unwrap_or_default();
        capture::keep(text, &self.library, &self.store, cx);
        match how {
            Dismiss::Enter | Dismiss::Escape | Dismiss::Toggle => match popup.prev {
                Some(prev) => {
                    out.push(Effect::Foreground(prev));
                    self.returning = true;
                }
                None => FloatReport::foreground(cx, "none", None),
            },
            // The user picked another window, or the main window takes the
            // foreground, or nothing is left to have it.
            Dismiss::Away | Dismiss::OpenMain | Dismiss::Off => {
                FloatReport::foreground(cx, "left", None)
            }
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
    /// the popup holds.
    fn quit_popup(&mut self, cx: &mut Context<Float>) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        if let Ok(text) = popup.handle.read(cx).map(|popup| popup.text(cx)) {
            capture::keep_now(&text, &self.library, cx);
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
        let monitors = platform::monitors();
        let Some(rect) = platform::window_rect(hwnd) else {
            return;
        };
        let Some((monitor, offset, settled)) = place::dropped(rect, &monitors) else {
            return;
        };
        if settled != rect {
            out.push(Effect::Move {
                hwnd,
                rect: settled,
            });
        }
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
        let (monitor, seat) = match monitors.iter().find(|m| m.key == icon.monitor) {
            Some(monitor) => {
                let side = place::side(monitor.dpi);
                let sized = PhysRect {
                    w: side,
                    h: side,
                    ..rect
                };
                (monitor.key.clone(), place::settle(sized, monitor.work))
            }
            None => match start {
                Some((monitor, seat)) => (monitor.key, seat),
                None => return,
            },
        };
        icon.monitor = monitor;
        if seat != rect {
            out.push(Effect::Move {
                hwnd: icon.hwnd,
                rect: seat,
            });
        }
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
        let side = place::holder(moved, &platform::monitors())
            .map_or(from.w, |monitor| place::side(monitor.dpi));
        let mut effects = Effects::default();
        effects.push(Effect::Move {
            hwnd: icon.hwnd,
            rect: PhysRect {
                w: side,
                h: side,
                ..moved
            },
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
    out.push(Effect::Seat { hwnd, rect, kind });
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
            Dismiss::Enter,
            Dismiss::Escape,
            Dismiss::Away,
            Dismiss::Toggle,
            Dismiss::OpenMain,
            Dismiss::Off,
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
