use std::fmt;
use std::ops::RangeInclusive;

use crate::time::Timestamp;

/// The floating companion's one record. `enabled` turns off the icon, the
/// tray icon, the hotkey, and running in the tray, all together.
/// `icon_shown` is kept while the companion is off, so turning it back on
/// restores the icon as it was. Every combination is valid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Companion {
    enabled: bool,
    icon_shown: bool,
    hotkey: Hotkey,
}

impl Companion {
    /// On, icon shown, `Ctrl+Alt+N`. Migration 7 seeds the same row, and
    /// `Snapshot::default()` must equal what a migrated file loads.
    pub const DEFAULT: Companion = Companion {
        enabled: true,
        icon_shown: true,
        hotkey: Hotkey::DEFAULT,
    };

    pub fn new(enabled: bool, icon_shown: bool, hotkey: Hotkey) -> Companion {
        Companion {
            enabled,
            icon_shown,
            hotkey,
        }
    }

    /// `None` when `hotkey` is not canonical hotkey text.
    pub fn from_stored(enabled: bool, icon_shown: bool, hotkey: &str) -> Option<Companion> {
        Hotkey::parse(hotkey).map(|hotkey| Companion::new(enabled, icon_shown, hotkey))
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn icon_shown(&self) -> bool {
        self.icon_shown
    }

    pub fn hotkey(&self) -> Hotkey {
        self.hotkey
    }

    /// Whether the icon is on screen: `enabled && icon_shown`.
    pub fn shows_icon(&self) -> bool {
        self.enabled && self.icon_shown
    }

    pub fn with_enabled(self, enabled: bool) -> Companion {
        Companion { enabled, ..self }
    }

    pub fn with_icon_shown(self, icon_shown: bool) -> Companion {
        Companion { icon_shown, ..self }
    }

    pub fn with_hotkey(self, hotkey: Hotkey) -> Companion {
        Companion { hotkey, ..self }
    }
}

impl Default for Companion {
    fn default() -> Companion {
        Companion::DEFAULT
    }
}

/// Which modifiers a hotkey holds. Any combination is a valid `Mods`.
/// `Hotkey::new` decides which ones are enough.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// A system-wide shortcut. It always holds Ctrl, Alt, or Win, because a bare
/// key or Shift plus a key would take that typing from every app. The text
/// is canonical, `Ctrl+Alt+Shift+Win+<Key>` with the absent modifiers left
/// out, so the text and the value map one to one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    mods: Mods,
    key: HotkeyKey,
}

impl Hotkey {
    pub const DEFAULT: Hotkey = Hotkey {
        mods: Mods {
            ctrl: true,
            alt: true,
            shift: false,
            win: false,
        },
        key: HotkeyKey(KeyCode::Letter(b'N')),
    };

    /// `None` without Ctrl, Alt, or Win.
    pub fn new(mods: Mods, key: HotkeyKey) -> Option<Hotkey> {
        (mods.ctrl || mods.alt || mods.win).then_some(Hotkey { mods, key })
    }

    /// Only the canonical text `Display` writes, such as `Ctrl+Alt+N`,
    /// `Alt+F9`, or `Ctrl+Shift+Space`. The store loads through this.
    pub fn parse(text: &str) -> Option<Hotkey> {
        let mut rest = text;
        let mut take = |prefix: &str| match rest.strip_prefix(prefix) {
            Some(after) => {
                rest = after;
                true
            }
            None => false,
        };
        let mods = Mods {
            ctrl: take("Ctrl+"),
            alt: take("Alt+"),
            shift: take("Shift+"),
            win: take("Win+"),
        };
        let key = HotkeyKey::all().find(|key| key.to_string() == rest)?;
        Hotkey::new(mods, key)
    }

    pub fn mods(&self) -> Mods {
        self.mods
    }

    pub fn key(&self) -> HotkeyKey {
        self.key
    }
}

impl fmt::Display for Hotkey {
    /// The canonical text, which `parse` reads back to the same value.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Mods {
            ctrl,
            alt,
            shift,
            win,
        } = self.mods;
        for (held, name) in [
            (ctrl, "Ctrl+"),
            (alt, "Alt+"),
            (shift, "Shift+"),
            (win, "Win+"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        write!(f, "{}", self.key)
    }
}

/// A key a hotkey can end in. Every one of them has a Windows virtual key,
/// so registering can fail only because another app owns the combination.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HotkeyKey(KeyCode);

/// Private, so the ranges cannot be broken from outside.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum KeyCode {
    /// `b'A'..=b'Z'`
    Letter(u8),
    /// `0..=9`
    Digit(u8),
    /// `1..=24`
    F(u8),
    Space,
}

/// What a `HotkeyKey` holds, for the platform's mapping to a virtual key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    /// `'A'..='Z'`
    Letter(char),
    /// `0..=9`
    Digit(u8),
    /// `1..=24`
    F(u8),
    Space,
}

impl HotkeyKey {
    /// `a` to `z`, `0` to `9`, `f1` to `f24`, and `space`, in any case.
    /// These are the names GPUI's `Keystroke::key` uses, so the settings
    /// recorder passes it straight through.
    pub fn named(name: &str) -> Option<HotkeyKey> {
        HotkeyKey::all().find(|key| key.to_string().eq_ignore_ascii_case(name))
    }

    pub fn kind(self) -> KeyKind {
        match self.0 {
            KeyCode::Letter(letter) => KeyKind::Letter(char::from(letter)),
            KeyCode::Digit(digit) => KeyKind::Digit(digit),
            KeyCode::F(n) => KeyKind::F(n),
            KeyCode::Space => KeyKind::Space,
        }
    }

    /// Every key, letters, then digits, then F1 to F24, then Space.
    pub fn all() -> impl Iterator<Item = HotkeyKey> {
        let letters = (b'A'..=b'Z').map(KeyCode::Letter);
        let digits = (0..=9).map(KeyCode::Digit);
        let functions = (1..=24).map(KeyCode::F);
        letters
            .chain(digits)
            .chain(functions)
            .chain([KeyCode::Space])
            .map(HotkeyKey)
    }
}

impl fmt::Display for HotkeyKey {
    /// The key's part of the canonical hotkey text: `N`, `7`, `F9`, `Space`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            KeyCode::Letter(letter) => write!(f, "{}", char::from(letter)),
            KeyCode::Digit(digit) => write!(f, "{digit}"),
            KeyCode::F(n) => write!(f, "F{n}"),
            KeyCode::Space => f.write_str("Space"),
        }
    }
}

/// A monitor, as the platform module names it: on Windows, its GDI device
/// name, such as `\\.\DISPLAY1`. Opaque: 1 to 128 characters, no control
/// characters. The model never looks inside.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct MonitorKey(String);

impl MonitorKey {
    /// In characters, as SQLite's `length()` counts them.
    pub const LENGTH: RangeInclusive<usize> = 1..=128;

    /// `None` when `text` is empty, too long, or holds a control character.
    pub fn new(text: impl Into<String>) -> Option<MonitorKey> {
        let text = text.into();
        let fits = MonitorKey::LENGTH.contains(&text.chars().count())
            && !text.chars().any(char::is_control);
        fits.then_some(MonitorKey(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Logical pixels from a monitor's top-left corner to the icon's top-left
/// corner, already clamped inside that monitor's work area, so never
/// negative.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct IconOffset {
    x: u16,
    y: u16,
}

impl IconOffset {
    /// Each of `x` and `y`. The store's columns check the same range.
    pub const AXIS: RangeInclusive<i64> = 0..=32767;

    /// `None` when `x` or `y` is outside `AXIS`.
    pub fn new(x: i64, y: i64) -> Option<IconOffset> {
        let fits = IconOffset::AXIS.contains(&x) && IconOffset::AXIS.contains(&y);
        fits.then_some(IconOffset {
            x: x as u16,
            y: y as u16,
        })
    }

    pub fn x(&self) -> u16 {
        self.x
    }

    pub fn y(&self) -> u16 {
        self.y
    }
}

/// Where the icon sits on one monitor. The row with the latest `placed_at`
/// among connected monitors names where the icon starts. That is derived,
/// so no "last monitor" pointer can dangle.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct IconPlace {
    monitor: MonitorKey,
    offset: IconOffset,
    placed_at: Timestamp,
}

impl IconPlace {
    pub fn from_stored(monitor: MonitorKey, offset: IconOffset, placed_at: Timestamp) -> IconPlace {
        IconPlace {
            monitor,
            offset,
            placed_at,
        }
    }

    pub fn monitor(&self) -> &MonitorKey {
        &self.monitor
    }

    pub fn offset(&self) -> IconOffset {
        self.offset
    }

    pub fn placed_at(&self) -> Timestamp {
        self.placed_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, alt: bool, shift: bool, win: bool) -> Mods {
        Mods {
            ctrl,
            alt,
            shift,
            win,
        }
    }

    #[test]
    fn every_key_round_trips_through_its_text() {
        let sets = [
            (mods(true, false, false, false), "Ctrl+"),
            (mods(false, true, false, false), "Alt+"),
            (mods(false, false, false, true), "Win+"),
            (mods(true, true, false, false), "Ctrl+Alt+"),
            (mods(true, false, true, false), "Ctrl+Shift+"),
            (mods(false, false, true, true), "Shift+Win+"),
            (mods(true, true, true, true), "Ctrl+Alt+Shift+Win+"),
        ];
        assert_eq!(HotkeyKey::all().count(), 26 + 10 + 24 + 1);
        for key in HotkeyKey::all() {
            for (mods, prefix) in sets {
                let hotkey = Hotkey::new(mods, key).unwrap();
                let text = hotkey.to_string();
                assert_eq!(text, format!("{prefix}{key}"));
                assert_eq!(Hotkey::parse(&text), Some(hotkey), "{text} reads back");
                // The store's only CHECK on the text is that it isn't empty.
                assert!(!text.is_empty(), "{text} passes the store's CHECK");
            }
            assert_eq!(
                HotkeyKey::named(&key.to_string().to_lowercase()),
                Some(key),
                "GPUI's lowercase name finds {key}"
            );
        }
        // Text from elsewhere, such as a hand-edited record, may hold any
        // character: it reads as no hotkey, and nothing panics on a byte
        // inside a character.
        for text in [
            "Ctrl+\u{c9}",
            "Ctrl+\u{df}",
            "\u{c9}+A",
            "Ctrl+\u{1f600}",
            "\u{c4}lt+N",
            "Ctrl+Alt+",
        ] {
            assert_eq!(Hotkey::parse(text), None, "{text:?}");
            assert_eq!(HotkeyKey::named(text), None, "{text:?}");
        }
        for text in ["Ctrl+Alt+N", "Alt+F9", "Ctrl+Shift+Space", "Shift+Win+7"] {
            let canonical = Hotkey::parse(text).map(|hotkey| hotkey.to_string());
            assert_eq!(canonical.as_deref(), Some(text));
        }
        assert_eq!(
            Hotkey::parse("Shift+Win+7").unwrap().key().kind(),
            KeyKind::Digit(7)
        );
        assert_eq!(Hotkey::parse("Alt+F9").unwrap().key().kind(), KeyKind::F(9));
    }

    #[test]
    fn non_canonical_text_is_refused() {
        let bad = [
            "",
            "N",
            "Shift+N",
            "ctrl+alt+n",
            "Alt+Ctrl+N",
            "Win+Shift+7",
            "Ctrl+Alt+",
            "Ctrl+Alt+F25",
            "Ctrl+Alt+F0",
            "Ctrl+Alt+F09",
            "Ctrl+Ctrl+N",
            "Ctrl+Alt+n",
            "Ctrl+Alt+space",
            "Ctrl+Alt+N ",
            "Ctrl+Alt+NN",
            "Ctrl+Alt+10",
        ];
        for text in bad {
            assert_eq!(Hotkey::parse(text), None, "{text:?} is refused");
        }
        let n = HotkeyKey::named("n").unwrap();
        assert_eq!(Hotkey::new(Mods::default(), n), None, "a bare key");
        assert_eq!(
            Hotkey::new(mods(false, false, true, false), n),
            None,
            "Shift alone"
        );
        assert_eq!(HotkeyKey::named("f25"), None);
        assert_eq!(HotkeyKey::named("escape"), None);
    }

    #[test]
    fn the_default_companion_is_on_with_ctrl_alt_n() {
        let companion = Companion::default();
        assert_eq!(companion, Companion::DEFAULT);
        assert!(companion.enabled() && companion.icon_shown() && companion.shows_icon());
        assert_eq!(companion.hotkey().to_string(), "Ctrl+Alt+N");
        assert_eq!(Hotkey::parse("Ctrl+Alt+N"), Some(Hotkey::DEFAULT));

        let off = companion.with_enabled(false);
        assert!(
            off.icon_shown() && !off.shows_icon(),
            "off keeps icon_shown"
        );
        assert!(!companion.with_icon_shown(false).shows_icon());
        let alt_f9 = Hotkey::parse("Alt+F9").unwrap();
        assert_eq!(companion.with_hotkey(alt_f9).hotkey(), alt_f9);
    }

    #[test]
    fn from_stored_needs_a_canonical_hotkey() {
        assert_eq!(
            Companion::from_stored(false, true, "Ctrl+Shift+K"),
            Some(Companion::new(
                false,
                true,
                Hotkey::parse("Ctrl+Shift+K").unwrap()
            ))
        );
        for text in ["", "Shift+K", "ctrl+shift+k"] {
            assert_eq!(Companion::from_stored(true, true, text), None, "{text:?}");
        }
    }

    #[test]
    fn monitor_keys_hold_1_to_128_characters_and_no_control_characters() {
        assert_eq!(MonitorKey::new(""), None);
        assert_eq!(MonitorKey::new("a").unwrap().as_str(), "a");
        assert!(MonitorKey::new("a".repeat(128)).is_some());
        assert_eq!(MonitorKey::new("a".repeat(129)), None);
        assert_eq!(MonitorKey::new("DISPLAY\n1"), None);
        assert_eq!(MonitorKey::new("DISPLAY\u{7f}1"), None);
        let wide = "é".repeat(128);
        assert_eq!(wide.len(), 256);
        assert!(MonitorKey::new(wide).is_some(), "counted in characters");
        assert_eq!(MonitorKey::new("é".repeat(129)), None);
    }

    #[test]
    fn icon_offsets_stay_in_0_to_32767() {
        let edges = IconOffset::new(0, 32767).unwrap();
        assert_eq!((edges.x(), edges.y()), (0, 32767));
        for (x, y) in [
            (-1, 0),
            (0, -1),
            (32768, 0),
            (0, 32768),
            (i64::MIN, i64::MAX),
        ] {
            assert_eq!(IconOffset::new(x, y), None, "{x} {y}");
        }
        let monitor = MonitorKey::new("m").unwrap();
        let place = IconPlace::from_stored(monitor.clone(), edges, Timestamp::from_millis(5));
        assert_eq!(
            (place.monitor(), place.offset(), place.placed_at()),
            (&monitor, edges, Timestamp::from_millis(5))
        );
    }
}
