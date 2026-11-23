//! The tray icon, the global hotkey, and the events Windows sends the app.
//!
//! Each event source calls its handler inside a window procedure on the
//! main thread, during GPUI's message loop. The handlers only send on a
//! channel and never touch the GPUI `App`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use focus_model::{Hotkey, KeyKind};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::desk::{FirstInstance, Hwnd};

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
const ROWS: [(TrayItem, &str, &str); 4] = [
    (TrayItem::Toggle, "toggle", "Hide companion"),
    (TrayItem::Capture, "capture", "Quick capture"),
    (TrayItem::Open, "open", "Open Focus"),
    (TrayItem::Quit, "quit", "Quit Focus"),
];

/// The toggle row's label while the icon is hidden.
const SHOW_COMPANION: &str = "Show companion";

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
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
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

/// The tray icon and its menu. A left click sends `TrayClick`, and a right
/// click opens the menu. Main thread only. Dropping it removes the icon.
pub struct Tray(Option<RealTray>);

struct RealTray {
    icon: TrayIcon,
    toggle: Option<MenuItem>,
}

impl Tray {
    pub fn new(_: &OsEvents, icon_shown: bool, dark: bool) -> Result<Tray, String> {
        let items: Vec<MenuItem> = ROWS
            .iter()
            .map(|(_, name, label)| MenuItem::with_id(*name, *label, true, None))
            .collect();
        let rows: Vec<&dyn tray_icon::menu::IsMenuItem> = items
            .iter()
            .map(|item| item as &dyn tray_icon::menu::IsMenuItem)
            .collect();
        let menu = Menu::with_items(&rows).map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Focus")
            .with_icon(tray_image(dark)?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| error.to_string())?;
        let tray = Tray(Some(RealTray {
            icon,
            toggle: items.into_iter().next(),
        }));
        tray.set_icon_shown(icon_shown);
        Ok(tray)
    }

    /// Minimal tray icon for silent `--tray` mode when the floating companion
    /// is disabled: shows only **Open Focus** and **Quit Focus**.
    pub fn new_minimal(_: &OsEvents, dark: bool) -> Result<Tray, String> {
        let items: Vec<MenuItem> = ROWS
            .iter()
            .filter(|(item, _, _)| matches!(item, TrayItem::Open | TrayItem::Quit))
            .map(|(_, name, label)| MenuItem::with_id(*name, *label, true, None))
            .collect();
        let rows: Vec<&dyn tray_icon::menu::IsMenuItem> = items
            .iter()
            .map(|item| item as &dyn tray_icon::menu::IsMenuItem)
            .collect();
        let menu = Menu::with_items(&rows).map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Focus (Local AI)")
            .with_icon(tray_image(dark)?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Tray(Some(RealTray { icon, toggle: None })))
    }

    /// True if this tray icon was created with the minimal (companion-off) menu.
    pub fn is_minimal(&self) -> bool {
        self.0.as_ref().is_some_and(|tray| tray.toggle.is_none())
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
            toggle.set_text(if shown { ROWS[0].2 } else { SHOW_COMPANION });
        }
    }

    /// Updates the tray icon to match the selected Light/Dark theme.
    pub fn set_dark(&self, dark: bool) {
        if let Some(tray) = &self.0
            && let Ok(icon) = tray_image(dark)
        {
            let _ = tray.icon.set_icon(Some(icon));
        }
    }
}

/// The companion's tray icon: Focus's Editorial Slash tile rendered in the
/// selected Light or Dark palette so it follows Settings → Appearance while
/// staying legible on both light and dark Windows taskbars.
fn tray_image(dark: bool) -> Result<Icon, String> {
    let n = 32u32;
    let scale = 64. / n as f32;
    let aa = scale * 0.7;
    let (bg_top, bg_bot, border_rgb, slash_top, slash_bot, dot_rgb) = if dark {
        (
            [40., 40., 48.],
            [22., 22., 27.],
            [86., 86., 102.],
            [255., 107., 107.],
            [223., 61., 61.],
            [236., 236., 240.],
        )
    } else {
        (
            [255., 255., 255.],
            [235., 235., 240.],
            [196., 196., 208.],
            [227., 59., 59.],
            [192., 34., 34.],
            [28., 28., 34.],
        )
    };
    let lerp3 = |a: [f32; 3], b: [f32; 3], t: f32| {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    };
    let over = |dst: [f32; 3], dst_a: f32, src: [f32; 3], src_a: f32| {
        let out_a = src_a + dst_a * (1. - src_a);
        if out_a <= 1e-6 {
            ([0.; 3], 0.)
        } else {
            let mix = |d: f32, s: f32| (s * src_a + d * dst_a * (1. - src_a)) / out_a;
            (
                [mix(dst[0], src[0]), mix(dst[1], src[1]), mix(dst[2], src[2])],
                out_a,
            )
        }
    };
    let (ax, ay) = (39.5f32, 14.0f32);
    let (bx, by) = (22.5f32, 50.0f32);
    let (bax, bay) = (bx - ax, by - ay);
    let ba_len2 = bax * bax + bay * bay;
    let border_w = 2.4f32;
    let slash_r = 4.25f32;
    let dot_r = 6.0f32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let px = (x as f32 + 0.5) * scale;
            let py = (y as f32 + 0.5) * scale;
            let qx = (px - 32.).abs() - 30. + 15.;
            let qy = (py - 32.).abs() - 30. + 15.;
            let d_box = qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - 15.;
            let tile_a = (0.5 - d_box / aa).clamp(0., 1.);
            if tile_a <= 0. {
                continue;
            }
            let (mut rgb, mut a) = (lerp3(bg_top, bg_bot, ((py - 2.) / 60.).clamp(0., 1.)), tile_a);
            let d_border = (d_box + border_w * 0.5).abs() - border_w * 0.5;
            let border_a = (0.5 - d_border / aa).clamp(0., 1.) * tile_a;
            if border_a > 0. {
                (rgb, a) = over(rgb, a, border_rgb, border_a);
            }
            let h = (((px - ax) * bax + (py - ay) * bay) / ba_len2).clamp(0., 1.);
            let d_slash = (px - ax - bax * h).hypot(py - ay - bay * h);
            let slash_a = (0.5 - (d_slash - slash_r) / aa).clamp(0., 1.);
            if slash_a > 0. {
                (rgb, a) = over(rgb, a, lerp3(slash_top, slash_bot, h), slash_a);
            }
            let d_dot = (px - 43.5).hypot(py - 45.5) - dot_r;
            let dot_a = (0.5 - d_dot / aa).clamp(0., 1.);
            if dot_a > 0. {
                (rgb, a) = over(rgb, a, dot_rgb, dot_a);
            }
            let i = ((y * n + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[
                rgb[0].round().clamp(0., 255.) as u8,
                rgb[1].round().clamp(0., 255.) as u8,
                rgb[2].round().clamp(0., 255.) as u8,
                (a * 255.).round().clamp(0., 255.) as u8,
            ]);
        }
    }
    Icon::from_rgba(rgba, n, n).map_err(|error| error.to_string())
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
        }
    }

    fn unregister(&mut self, hotkey: Hotkey) {
        match self {
            Registrar::Os(manager) => {
                let _ = manager.unregister(to_os(hotkey));
            }
            Registrar::Pretend { held, .. } => held.retain(|kept| *kept != hotkey),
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

    use focus_model::HotkeyKey;

    use super::*;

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
    fn tray_images_build_for_light_and_dark_themes() {
        assert!(tray_image(false).is_ok());
        assert!(tray_image(true).is_ok());
    }
}
