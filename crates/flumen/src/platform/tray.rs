//! The tray icon, the global hotkey, and the events Windows sends the app.
//!
//! Each event source calls its handler inside a window procedure on the
//! main thread, during GPUI's message loop. The handlers only send on a
//! channel and never touch the GPUI `App`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flumen_model::{Hotkey, KeyKind};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{FirstInstance, Hwnd};
use crate::i18n::{tr, tx};

/// What Windows tells the app.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OsEvent {
    Hotkey,
    /// The left button went up on the tray icon.
    TrayClick,
    TrayMenu(TrayItem),
    SecondLaunch,
    /// The user's move loop on this window ended.
    DragEnded(Hwnd),
    /// The work area changed, as when the taskbar moves or hides.
    WorkAreaChanged,
    /// The main window refused a Windows shutdown, restart or sign-out, or
    /// a Mac's quit from outside the app was told to wait, because saves are
    /// failing or a field holds text.
    SessionEndRefused,
}

/// A row of the tray menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrayItem {
    /// Shows or hides the companion icon.
    Toggle,
    Capture,
    Open,
    Quit,
}

/// The menu, top to bottom: each row's item, its name, and its label. The
/// name is the row's menu id, and replay steps and report lines use it too.
/// The labels are English; the menu shows them in the language in use.
const ROWS: [(TrayItem, &str, &str); 4] = [
    (TrayItem::Toggle, "toggle", tx("Hide companion")),
    (TrayItem::Capture, "capture", tx("Quick capture")),
    (TrayItem::Open, "open", tx("Open Flumen")),
    (TrayItem::Quit, "quit", tx("Quit Flumen")),
];

/// The toggle row's label while the icon is hidden.
const SHOW_COMPANION: &str = tx("Show companion");

impl TrayItem {
    #[cfg(test)]
    pub fn all() -> impl Iterator<Item = TrayItem> {
        ROWS.into_iter().map(|(item, _, _)| item)
    }

    #[cfg(test)]
    pub fn name(self) -> &'static str {
        ROWS.iter()
            .find(|(item, _, _)| *item == self)
            .map(|(_, name, _)| *name)
            .expect("every item has a row")
    }

    pub fn named(name: &str) -> Option<TrayItem> {
        ROWS.iter()
            .find(|(_, row, _)| *row == name)
            .map(|(item, _, _)| *item)
    }
}

/// Where OS events go: a clone of the app's own channel sender, so OS
/// events and the app's own events arrive on one channel. Cheap to clone.
#[derive(Clone)]
pub struct OsSender(Arc<dyn Fn(OsEvent) + Send + Sync>);

impl OsSender {
    pub fn new<E: From<OsEvent> + Send + 'static>(events: async_channel::Sender<E>) -> OsSender {
        OsSender(Arc::new(move |event| {
            let _ = events.try_send(E::from(event));
        }))
    }

    pub(super) fn send(&self, event: OsEvent) {
        (self.0)(event);
    }
}

/// Proof that the event handlers are set. A real `Tray` and real `Hotkeys`
/// need it, so no event can arrive before a handler exists.
pub struct OsEvents(());

static INSTALLED: AtomicBool = AtomicBool::new(false);

impl OsEvents {
    /// Sets the hotkey, tray, and menu handlers, and starts the thread that
    /// hears a second launch. Call it once, on the main thread, inside
    /// GPUI's `run`. Each crate keeps only the first handler it is given, so
    /// a second call panics rather than lose its handlers silently.
    pub fn install(events: OsSender, first: FirstInstance) -> OsEvents {
        assert!(
            !INSTALLED.swap(true, Ordering::SeqCst),
            "OsEvents::install runs once per process"
        );
        let hotkey = events.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                hotkey.send(OsEvent::Hotkey);
            }
        }));
        let tray = events.clone();
        let after_double = AtomicBool::new(false);
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let press = match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => TrayPress::Up,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => TrayPress::Double,
                _ => return,
            };
            if tray_click(&after_double, press) {
                tray.send(OsEvent::TrayClick);
            }
        }));
        let menu = events.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some(item) = TrayItem::named(event.id.as_ref()) {
                menu.send(OsEvent::TrayMenu(item));
            }
        }));
        first.listen(events);
        OsEvents(())
    }
}

/// A left-button event on the tray icon.
#[derive(Clone, Copy)]
enum TrayPress {
    Up,
    Double,
}

/// Whether a left-button tray event is a click to act on. Windows sends a
/// double click as up, double, up: the second up belongs to the double
/// click, so it is not a second click, which would hide what the first
/// showed.
fn tray_click(after_double: &AtomicBool, press: TrayPress) -> bool {
    match press {
        TrayPress::Double => {
            after_double.store(true, Ordering::SeqCst);
            false
        }
        TrayPress::Up => !after_double.swap(false, Ordering::SeqCst),
    }
}

/// The tray icon and its menu. A left click sends `TrayClick`, and a right
/// click opens the menu. Main thread only. Dropping it removes the icon.
pub struct Tray(Option<RealTray>);

struct RealTray {
    icon: TrayIcon,
    toggle: Option<MenuItem>,
    /// Every row, top to bottom, to write again when the language changes.
    rows: Vec<MenuItem>,
    /// Whether the toggle row says "Hide companion".
    shown: std::cell::Cell<bool>,
    /// Only Open and Quit, for the silent `--tray` launch.
    minimal: bool,
}

impl Tray {
    pub fn new(_: &OsEvents, icon_shown: bool) -> Result<Tray, String> {
        let items: Vec<MenuItem> = ROWS
            .iter()
            .map(|(_, name, label)| MenuItem::with_id(*name, tr(label), true, None))
            .collect();
        let rows: Vec<&dyn tray_icon::menu::IsMenuItem> = items
            .iter()
            .map(|item| item as &dyn tray_icon::menu::IsMenuItem)
            .collect();
        let menu = Menu::with_items(&rows).map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Flumen")
            .with_icon(tray_image()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| error.to_string())?;
        let tray = Tray(Some(RealTray {
            icon,
            toggle: items.first().cloned(),
            rows: items,
            shown: std::cell::Cell::new(icon_shown),
            minimal: false,
        }));
        tray.set_icon_shown(icon_shown);
        Ok(tray)
    }

    /// Minimal tray icon for silent `--tray` mode when the floating companion
    /// is disabled: shows only **Open Flumen** and **Quit Flumen**.
    pub fn new_minimal(_: &OsEvents) -> Result<Tray, String> {
        let items: Vec<MenuItem> = ROWS
            .iter()
            .filter(|(item, _, _)| matches!(item, TrayItem::Open | TrayItem::Quit))
            .map(|(_, name, label)| MenuItem::with_id(*name, tr(label), true, None))
            .collect();
        let rows: Vec<&dyn tray_icon::menu::IsMenuItem> = items
            .iter()
            .map(|item| item as &dyn tray_icon::menu::IsMenuItem)
            .collect();
        let menu = Menu::with_items(&rows).map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_tooltip(tr("Flumen (AI apps)"))
            .with_icon(tray_image()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Tray(Some(RealTray {
            icon,
            toggle: None,
            rows: items,
            shown: std::cell::Cell::new(false),
            minimal: true,
        })))
    }

    /// True if this tray icon was created with the minimal (companion-off) menu.
    pub fn is_minimal(&self) -> bool {
        self.0.as_ref().is_some_and(|tray| tray.minimal)
    }

    /// Adds nothing to the tray, for replays and checks.
    pub fn pretend() -> Tray {
        Tray(None)
    }

    pub fn is_pretend(&self) -> bool {
        self.0.is_none()
    }

    /// The toggle row reads "Hide companion" or "Show companion".
    pub fn set_icon_shown(&self, shown: bool) {
        if let Some(tray) = &self.0
            && let Some(toggle) = &tray.toggle
        {
            tray.shown.set(shown);
            toggle.set_text(tr(if shown { ROWS[0].2 } else { SHOW_COMPANION }));
        }
    }

    /// Writes every row again in the language in use, after it changed.
    pub fn relabel(&self) {
        let Some(tray) = &self.0 else { return };
        let labels = ROWS.iter().filter(|(item, _, _)| {
            !tray.minimal || matches!(item, TrayItem::Open | TrayItem::Quit)
        });
        for (row, (item, _, label)) in tray.rows.iter().zip(labels) {
            let label = match item {
                TrayItem::Toggle if !tray.shown.get() => SHOW_COMPANION,
                _ => *label,
            };
            row.set_text(tr(label));
        }
        if tray.minimal {
            let _ = tray.icon.set_tooltip(Some(tr("Flumen (AI apps)")));
        }
    }

    /// Draws the tray icon again for the taskbar's theme as it is now. Called
    /// when the app's theme changes, which is when Windows' own often has.
    pub fn redraw(&self) {
        if let Some(tray) = &self.0
            && let Ok(icon) = tray_image()
        {
            let _ = tray.icon.set_icon(Some(icon));
        }
    }
}

/// The companion's tray icon: the logo's f alone, with no tile, drawn at
/// the very size the tray shows it so Windows never shrinks it. The stem is
/// white on a dark taskbar and ink on a light one, by the taskbar's own
/// theme and not the app's, and the wave keeps the logo's colours.
fn tray_image() -> Result<Icon, String> {
    let n = super::small_icon_px().clamp(16, 64);
    let dark = super::windows_dark();
    let ink = if dark { [255.; 3] } else { [27., 31., 46.] };
    Icon::from_rgba(super::art::glyph_rgba(ink, !dark, n), n, n).map_err(|error| error.to_string())
}

/// Why a hotkey was not registered.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// Another app holds the combination.
    Taken,
    /// Windows refused it for another reason, such as a combination it
    /// keeps for itself.
    Failed(String),
}

/// The one registered hotkey. Main thread only.
pub struct Hotkeys {
    registrar: Registrar,
    current: Option<Hotkey>,
}

enum Registrar {
    Os(GlobalHotKeyManager),
    /// Registers nothing with Windows. `refuse` lists the hotkeys another
    /// app pretends to hold.
    Pretend {
        refuse: Vec<Hotkey>,
        held: Vec<Hotkey>,
    },
    /// Windows' hotkey manager could not start, for this reason.
    Broken(String),
}

impl Registrar {
    fn register(&mut self, hotkey: Hotkey) -> Result<(), Refusal> {
        match self {
            Registrar::Os(manager) => {
                manager
                    .register(to_os(hotkey))
                    .map_err(|error| match error {
                        global_hotkey::Error::AlreadyRegistered(_) => Refusal::Taken,
                        other => Refusal::Failed(other.to_string()),
                    })
            }
            Registrar::Pretend { refuse, .. } if refuse.contains(&hotkey) => Err(Refusal::Taken),
            Registrar::Pretend { held, .. } => {
                held.push(hotkey);
                Ok(())
            }
            Registrar::Broken(reason) => Err(Refusal::Failed(reason.clone())),
        }
    }

    fn unregister(&mut self, hotkey: Hotkey) {
        match self {
            Registrar::Os(manager) => {
                let _ = manager.unregister(to_os(hotkey));
            }
            Registrar::Pretend { held, .. } => held.retain(|kept| *kept != hotkey),
            Registrar::Broken(_) => {}
        }
    }
}

impl Hotkeys {
    pub fn new(_: &OsEvents) -> Result<Hotkeys, String> {
        Ok(Hotkeys {
            registrar: Registrar::Os(GlobalHotKeyManager::new().map_err(|e| e.to_string())?),
            current: None,
        })
    }

    /// Registers nothing, and refuses every hotkey with `reason`: Windows'
    /// hotkey manager could not start.
    pub fn broken(reason: String) -> Hotkeys {
        Hotkeys {
            registrar: Registrar::Broken(reason),
            current: None,
        }
    }

    /// Registers nothing with Windows, and refuses each hotkey in `refuse`
    /// as taken, so a replay can run the taken path.
    pub fn pretend(refuse: Vec<Hotkey>) -> Hotkeys {
        Hotkeys {
            registrar: Registrar::Pretend {
                refuse,
                held: Vec::new(),
            },
            current: None,
        }
    }

    pub fn is_pretend(&self) -> bool {
        matches!(self.registrar, Registrar::Pretend { .. })
    }

    /// The hotkey that is registered now.
    #[cfg(test)]
    pub fn current(&self) -> Option<Hotkey> {
        self.current
    }

    /// Makes `hotkey` the registered one. The new one is registered before
    /// the old one is let go, so a refusal leaves the old one working and
    /// `current` unchanged. Setting the current one again changes nothing.
    pub fn set(&mut self, hotkey: Option<Hotkey>) -> Result<(), Refusal> {
        if hotkey == self.current {
            return Ok(());
        }
        if let Some(new) = hotkey {
            self.registrar.register(new)?;
        }
        if let Some(old) = self.current {
            self.registrar.unregister(old);
        }
        self.current = hotkey;
        Ok(())
    }
}

const LETTERS: [Code; 26] = [
    Code::KeyA,
    Code::KeyB,
    Code::KeyC,
    Code::KeyD,
    Code::KeyE,
    Code::KeyF,
    Code::KeyG,
    Code::KeyH,
    Code::KeyI,
    Code::KeyJ,
    Code::KeyK,
    Code::KeyL,
    Code::KeyM,
    Code::KeyN,
    Code::KeyO,
    Code::KeyP,
    Code::KeyQ,
    Code::KeyR,
    Code::KeyS,
    Code::KeyT,
    Code::KeyU,
    Code::KeyV,
    Code::KeyW,
    Code::KeyX,
    Code::KeyY,
    Code::KeyZ,
];

const DIGITS: [Code; 10] = [
    Code::Digit0,
    Code::Digit1,
    Code::Digit2,
    Code::Digit3,
    Code::Digit4,
    Code::Digit5,
    Code::Digit6,
    Code::Digit7,
    Code::Digit8,
    Code::Digit9,
];

const FUNCTION_KEYS: [Code; 24] = [
    Code::F1,
    Code::F2,
    Code::F3,
    Code::F4,
    Code::F5,
    Code::F6,
    Code::F7,
    Code::F8,
    Code::F9,
    Code::F10,
    Code::F11,
    Code::F12,
    Code::F13,
    Code::F14,
    Code::F15,
    Code::F16,
    Code::F17,
    Code::F18,
    Code::F19,
    Code::F20,
    Code::F21,
    Code::F22,
    Code::F23,
    Code::F24,
];

fn to_os(hotkey: Hotkey) -> HotKey {
    let held = hotkey.mods();
    let mut mods = Modifiers::empty();
    for (on, modifier) in [
        (held.ctrl, Modifiers::CONTROL),
        (held.alt, Modifiers::ALT),
        (held.shift, Modifiers::SHIFT),
        (held.win, Modifiers::META),
    ] {
        if on {
            mods |= modifier;
        }
    }
    let code = match hotkey.key().kind() {
        KeyKind::Letter(letter) => LETTERS[usize::from(letter as u8 - b'A')],
        KeyKind::Digit(digit) => DIGITS[usize::from(digit)],
        KeyKind::F(n) => FUNCTION_KEYS[usize::from(n - 1)],
        KeyKind::Space => Code::Space,
    };
    HotKey::new(Some(mods), code)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use flumen_model::HotkeyKey;

    use super::*;

    #[test]
    fn a_double_click_on_the_tray_icon_is_one_click() {
        let after_double = AtomicBool::new(false);
        let clicks: Vec<bool> = [
            TrayPress::Up,
            TrayPress::Double,
            TrayPress::Up,
            TrayPress::Up,
        ]
        .into_iter()
        .map(|press| tray_click(&after_double, press))
        .collect();
        assert_eq!(clicks, [true, false, false, true]);
    }

    fn hotkey(text: &str) -> Hotkey {
        Hotkey::parse(text).unwrap()
    }

    #[test]
    fn every_hotkey_key_maps_to_its_own_key_code() {
        let mut codes = HashSet::new();
        for key in HotkeyKey::all() {
            let os = to_os(hotkey(&format!("Ctrl+{key}")));
            let want = match key.kind() {
                KeyKind::Letter(letter) => format!("Key{letter}"),
                KeyKind::Digit(digit) => format!("Digit{digit}"),
                KeyKind::F(n) => format!("F{n}"),
                KeyKind::Space => "Space".to_owned(),
            };
            assert_eq!(os.key.to_string(), want);
            assert!(codes.insert(os.key), "{key} shares a code");
        }
        assert_eq!(codes.len(), HotkeyKey::all().count());
    }

    #[test]
    fn modifiers_map_one_to_one() {
        let os: HotKey = "control+alt+shift+meta+KeyN".parse().unwrap();
        assert_eq!(to_os(hotkey("Ctrl+Alt+Shift+Win+N")), os);
        assert_eq!(
            to_os(Hotkey::DEFAULT),
            HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyN)
        );
    }

    #[test]
    fn a_taken_hotkey_is_refused_and_the_old_one_stays() {
        let mut hotkeys = Hotkeys::pretend(vec![hotkey("Ctrl+Shift+K")]);
        assert_eq!(hotkeys.set(Some(Hotkey::DEFAULT)), Ok(()));
        assert_eq!(
            hotkeys.set(Some(hotkey("Ctrl+Shift+K"))),
            Err(Refusal::Taken)
        );
        assert_eq!(hotkeys.current(), Some(Hotkey::DEFAULT));
        let Registrar::Pretend { held, .. } = &hotkeys.registrar else {
            unreachable!()
        };
        assert_eq!(held, &[Hotkey::DEFAULT]);
    }

    #[test]
    fn replacing_a_hotkey_lets_the_old_one_go() {
        let mut hotkeys = Hotkeys::pretend(Vec::new());
        assert_eq!(hotkeys.set(Some(Hotkey::DEFAULT)), Ok(()));
        assert_eq!(hotkeys.set(Some(hotkey("Alt+F9"))), Ok(()));
        assert_eq!(hotkeys.set(Some(hotkey("Alt+F9"))), Ok(()));
        assert_eq!(hotkeys.current(), Some(hotkey("Alt+F9")));
        let Registrar::Pretend { held, .. } = &hotkeys.registrar else {
            unreachable!()
        };
        assert_eq!(held, &[hotkey("Alt+F9")]);
        assert_eq!(hotkeys.set(None), Ok(()));
        assert_eq!(hotkeys.current(), None);
    }

    #[test]
    fn menu_names_round_trip() {
        for item in TrayItem::all() {
            assert_eq!(TrayItem::named(item.name()), Some(item));
        }
        assert_eq!(TrayItem::all().count(), 4);
    }

    #[test]
    fn the_tray_image_builds_at_the_tray_s_own_size() {
        assert!(tray_image().is_ok());
    }
}
