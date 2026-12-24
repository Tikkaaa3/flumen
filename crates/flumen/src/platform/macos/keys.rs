//! The keys a Mac app uses, and how a Mac writes them. The app names each
//! shortcut once, as Windows has it, and this file gives it the keys a Mac
//! user expects: Command for `Ctrl`, Option for steps by a word, and a few
//! others where a Mac keeps the plain change for something else.

use gpui::{Action, Keystroke, Modifiers};
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{ffi, msg_send, sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_foundation::{NSPoint, ns_string};

use super::keyboard::{is_second_form, kept, keys_here, us_key};
use crate::i18n::tx;
use crate::keys::Bind;

/// The modifiers as a Mac writes them, in its order: Control, Option,
/// Shift, Command.
pub const MODIFIER_KEYS: [&str; 4] = ["\u{2303}", "\u{2325}", "\u{21e7}", "\u{2318}"];

/// What a Mac writes between the keys of one shortcut: nothing.
pub const KEY_JOINT: &str = "";

/// What the list of shortcuts says over them.
pub const KEYS_HINT: &str = tx("Type a name or keys to find one.");

/// A shortcut of the app with the keys a Mac has for it on the keyboard in
/// use, the ones the menus and the tooltips show last. A few have none here.
pub struct KeyBinding(Vec<gpui::KeyBinding>);

impl KeyBinding {
    /// `keys` as Windows has them.
    pub fn new<A: Action + Clone>(keys: &'static str, action: A, context: Option<&str>) -> Self {
        let own = own_keys(action.name(), keys);
        KeyBinding(
            own.into_iter()
                .flat_map(keys_here)
                .map(|keys| gpui::KeyBinding::new(keys, action.clone(), context))
                .collect(),
        )
    }
}

/// What the keymap takes for a shortcut of the app.
pub fn bindings(binding: KeyBinding) -> impl Iterator<Item = gpui::KeyBinding> {
    binding.0.into_iter()
}

/// Shortcuts of every Mac app or Mac text field that Windows has no keys
/// for, or that the app has only in a note there.
pub fn bind_own_keys(cx: &mut impl Bind) {
    use crate::editor as e;
    let field = Some(crate::text_field::CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-o", crate::palette::OpenAFile, None),
        KeyBinding::new("cmd-backspace", e::DeleteToLineStart, Some(e::TYPING)),
        KeyBinding::new("cmd-backspace", e::DeleteToLineStart, field),
        KeyBinding::new("ctrl-left", e::WordLeft, field),
        KeyBinding::new("ctrl-right", e::WordRight, field),
        KeyBinding::new("ctrl-shift-left", e::SelectWordLeft, field),
        KeyBinding::new("ctrl-shift-right", e::SelectWordRight, field),
        KeyBinding::new("shift-home", e::SelectHome, field),
        KeyBinding::new("shift-end", e::SelectEnd, field),
        KeyBinding::new("ctrl-backspace", e::DeleteWordBack, field),
        KeyBinding::new("ctrl-delete", e::DeleteWordForward, field),
    ]);
}

/// The Mac's keys for `action`, which Windows has on `keys`.
fn own_keys(action: &str, keys: &'static str) -> Vec<&'static str> {
    let action = action.rsplit("::").next().unwrap_or(action);
    match (action, keys) {
        // Second keys a Mac doesn't have.
        ("Redo", "ctrl-y") | (_, "f1" | "menu") => vec![],

        // Text. The Control keys are the ones every Mac text field has.
        ("Left", "left") => vec!["ctrl-b", "left"],
        ("Right", "right") => vec!["ctrl-f", "right"],
        ("Up", "up") => vec!["ctrl-p", "up"],
        ("Down", "down") => vec!["ctrl-n", "down"],
        ("Home", _) => vec!["ctrl-a", "home", "cmd-left"],
        ("End", _) => vec!["ctrl-e", "end", "cmd-right"],
        ("SelectHome", _) => vec!["shift-home", "cmd-shift-left"],
        ("SelectEnd", _) => vec!["shift-end", "cmd-shift-right"],
        ("WordLeft", _) => vec!["alt-left"],
        ("WordRight", _) => vec!["alt-right"],
        ("SelectWordLeft", _) => vec!["alt-shift-left"],
        ("SelectWordRight", _) => vec!["alt-shift-right"],
        ("DocumentStart" | "PdfTop", "ctrl-home") => vec!["cmd-up"],
        ("DocumentEnd" | "PdfBottom", "ctrl-end") => vec!["cmd-down"],
        ("SelectDocumentStart", _) => vec!["cmd-shift-up"],
        ("SelectDocumentEnd", _) => vec!["cmd-shift-down"],
        ("Backspace", "backspace") => vec!["ctrl-h", "shift-backspace", "backspace"],
        ("Delete", "delete") => vec!["ctrl-d", "delete"],
        ("DeleteWordBack", _) => vec!["alt-backspace"],
        ("DeleteWordForward", _) => vec!["alt-delete"],

        // Command+G finds the next match everywhere on a Mac, so grouping
        // takes Option too.
        ("FindNext" | "PdfNextMatch", "f3") => vec!["cmd-g"],
        ("FindPrev" | "PdfPrevMatch", "shift-f3") => vec!["cmd-shift-g"],
        ("GroupPick", _) => vec!["cmd-alt-g"],
        ("UngroupPick", _) => vec!["cmd-alt-shift-g"],
        // Command+` goes to the app's next window.
        ("InlineCode", _) => vec!["cmd-e"],
        // Command+Space opens Spotlight, and Control+Space the next input
        // source.
        ("TogglePick", _) => vec!["shift-space"],
        // The system's own shortcut for a menu of what has the keys.
        (_, "shift-f10") => vec!["ctrl-enter"],

        // The key a Mac calls Delete is `backspace`, and small keyboards
        // have no other.
        (_, "delete") => vec!["delete", "backspace"],
        // Shift and a bracket is a brace to the keymap. The menus show the
        // keys a person presses.
        (_, "ctrl-}") => vec!["cmd-}", "cmd-shift-]"],
        (_, "ctrl-{") => vec!["cmd-{", "cmd-shift-["],
        // The key of the plus sign, with Shift or without.
        (_, "ctrl-=") => vec!["cmd-=", "cmd-+"],
        // Command+Tab goes to the next app, and Control+Tab to the next tab.
        (
            _,
            "ctrl-tab"
            | "ctrl-shift-tab"
            | "ctrl-pageup"
            | "ctrl-pagedown"
            | "ctrl-shift-pageup"
            | "ctrl-shift-pagedown",
        ) => vec![keys],
        _ => match keys.contains("ctrl-") {
            true => vec![kept(keys.replace("ctrl-", "cmd-"))],
            false => vec![keys],
        },
    }
}

/// Has the windows hear the key for a menu of what has the keys. From macOS
/// 15 on the system tells a view about that one apart from other keys, and
/// GPUI's view doesn't listen for it. Once, before the first window.
pub fn hear_context_menu_key() {
    let Some(view) = AnyClass::get(c"GPUIView") else {
        return;
    };
    // SAFETY: the function has the signature the types say, that of
    // `contextMenuKeyDown:`, which takes the event and gives nothing back.
    unsafe {
        let hear = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &NSEvent), Imp>(
            context_menu_key_down,
        );
        ffi::class_addMethod(
            std::ptr::from_ref(view).cast_mut(),
            sel!(contextMenuKeyDown:),
            hear,
            c"v@:@".as_ptr(),
        );
    }
}

/// Hands the key on as the one the app has for such a menu, Control+Return,
/// also when the person picked another in System Settings.
extern "C-unwind" fn context_menu_key_down(view: &AnyObject, _: Sel, event: &NSEvent) {
    const RETURN: u16 = 36;
    let key = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        NSPoint::ZERO,
        NSEventModifierFlags::Control,
        event.timestamp(),
        event.windowNumber(),
        None,
        ns_string!("\r"),
        ns_string!("\r"),
        false,
        RETURN,
    );
    if let Some(key) = key {
        // SAFETY: every view takes a key event with this.
        let _: () = unsafe { msg_send![view, keyDown: &*key] };
    }
}

/// Whether a shortcut need not be named beside the others of its action: a
/// second form of the same keys, as `!` for `Shift+1`, or one of the Control
/// keys every Mac text field has.
pub fn repeats(keystroke: &Keystroke) -> bool {
    let held = keystroke.modifiers;
    let control_letter = held.control
        && !held.platform
        && keystroke.key.len() == 1
        && keystroke.key.as_bytes()[0].is_ascii_lowercase();
    let us = us_key(keystroke);
    let brace = matches!(us.as_str(), "{" | "}") && us == keystroke.key;
    control_letter
        || brace
        || is_second_form(keystroke)
        || matches!(us.as_str(), "!" | "@" | "=")
        || (keystroke.key == "backspace" && held.shift)
}

/// One key as a Mac writes it, or `None` for one written as its letter or
/// its name.
pub fn key_sign(key: &str) -> Option<&'static str> {
    Some(match key {
        "enter" => "\u{21a9}",
        "backspace" => "\u{232b}",
        "delete" => "\u{2326}",
        "tab" => "\u{21e5}",
        "left" => "\u{2190}",
        "right" => "\u{2192}",
        "up" => "\u{2191}",
        "down" => "\u{2193}",
        "pageup" => "\u{21de}",
        "pagedown" => "\u{21df}",
        "home" => "\u{2196}",
        "end" => "\u{2198}",
        // Letters with no capital of their own: `ß` would be "SS", and the
        // Turkish `ı` the `I` of another key.
        "\u{df}" => "\u{df}",
        "\u{131}" => "\u{131}",
        _ => return None,
    })
}

/// The keys the app reads itself, not through an action, as a Mac has them.
pub fn read_keys(keys: &'static str) -> &'static str {
    match keys {
        "shift-f10" => "ctrl-enter",
        "delete" => "backspace",
        keys => keys,
    }
}

/// Shortcuts written with words, for a search that types them so.
pub fn spelled(keys: &str) -> String {
    let words = [
        ("\u{2303}", "control+"),
        ("\u{2325}", "option+"),
        ("\u{21e7}", "shift+"),
        ("\u{2318}", "cmd+"),
        ("\u{21a9}", "return"),
        ("\u{232b}", "delete"),
        ("\u{21e5}", "tab"),
    ];
    (words.iter()).fold(keys.to_owned(), |text, (sign, word)| {
        text.replace(sign, word)
    })
}

/// `text` with the Windows shortcuts in it as a Mac has them: "Ctrl+Alt+Up"
/// is "⌥⌘↑", and "Ctrl+click" is "⌘-click".
pub fn keys_in(text: &str) -> String {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '+';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(part) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
        out.push_str(&shortcut_in(&rest[..end]));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// One word of a text, or the shortcut it is.
fn shortcut_in(word: &str) -> String {
    let [_, option, shift, command] = MODIFIER_KEYS;
    // In a Mac's order, whatever the text's.
    let held = [("Alt", option), ("Shift", shift), ("Ctrl", command)];
    let (names, last) = match word.rsplit_once('+') {
        Some((names, last)) => (Some(names), last),
        None => (None, word),
    };
    if word == "Shift+F10" {
        return "\u{2303}\u{21a9}".to_owned();
    }
    let sign = match last {
        "Del" | "Delete" | "Backspace" => "\u{232b}",
        "Enter" => "\u{21a9}",
        "Tab" => "\u{21e5}",
        "Up" => "\u{2191}",
        "Down" => "\u{2193}",
        "Left" => "\u{2190}",
        "Right" => "\u{2192}",
        other => other,
    };
    let Some(names) = names else {
        let alone = held.iter().find(|(name, _)| *name == word);
        return alone.map_or(sign, |(_, sign)| sign).to_owned();
    };
    if !(names.split('+')).all(|name| held.iter().any(|(held, _)| *held == name)) {
        return word.to_owned();
    }
    let signs = held
        .iter()
        .filter(|(held, _)| names.split('+').any(|name| name == *held));
    let mut out: String = signs.map(|(_, sign)| *sign).collect();
    // What a hand does, as "click", isn't a key. In another alphabet the
    // word starts after these letters.
    let key = sign != last || !last.is_empty() && !last.contains(|c: char| c.is_ascii_lowercase());
    if !key {
        out.push('-');
    }
    out + sign
}

/// Whether `text`, the keys of a tooltip, is a shortcut and not words.
pub fn is_shortcut(text: &str) -> bool {
    MODIFIER_KEYS.iter().any(|sign| text.contains(sign))
}

/// Whether the key of the app's shortcuts is held, Command.
pub fn command_held(held: &Modifiers) -> bool {
    held.platform
}

/// Whether what is typed with `held` is text. Option writes a letter's other
/// characters, as `AltGr` does on Windows.
pub fn types_text(held: &Modifiers) -> bool {
    !held.control && !held.platform
}

/// `keystroke` as the same shortcut on Windows, for what decides by a
/// shortcut's keys rather than by its action.
pub fn windows_keys(keystroke: &Keystroke) -> Keystroke {
    let mut keys = keystroke.clone();
    keys.key = us_key(keystroke);
    let held = &mut keys.modifiers;
    std::mem::swap(&mut held.control, &mut held.platform);
    match keys.key.as_str() {
        "g" if held.control => held.alt = !held.alt,
        "+" if held.control => keys.key = "=".to_owned(),
        _ => {}
    }
    keys
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};

    use super::*;

    /// Every shortcut of the app, as a Mac binds them.
    fn keymap() -> gpui::Keymap {
        let mut keymap = gpui::Keymap::default();
        crate::keys::bind_all(&mut keymap);
        keymap
    }

    /// Shortcuts macOS keeps, or that every Mac app uses for one thing.
    const SYSTEM: &[&str] = &[
        "cmd-space",
        "ctrl-space",
        "ctrl-alt-space",
        "cmd-alt-space",
        "ctrl-cmd-space",
        "cmd-tab",
        "cmd-shift-tab",
        "cmd-`",
        "cmd-~",
        "cmd-shift-`",
        "ctrl-left",
        "ctrl-right",
        "ctrl-up",
        "ctrl-down",
        "cmd-shift-3",
        "cmd-shift-4",
        "cmd-shift-5",
        "cmd-#",
        "cmd-$",
        "cmd-%",
        "cmd-alt-d",
        "cmd-alt-escape",
        "cmd-shift-q",
        "ctrl-cmd-q",
        "cmd-shift-/",
        "cmd-?",
        "ctrl-f1",
        "ctrl-f2",
        "ctrl-f3",
        "f11",
        "f12",
    ];

    #[test]
    fn no_shortcut_is_one_the_system_keeps() {
        let keymap = keymap();
        let kept: Vec<Keystroke> = SYSTEM
            .iter()
            .map(|keys| Keystroke::parse(keys).expect("a key"))
            .collect();
        for binding in keymap.bindings() {
            for keys in binding.keystrokes() {
                let keys = keys.inner();
                assert!(
                    !kept
                        .iter()
                        .any(|kept| kept.key == keys.key && kept.modifiers == keys.modifiers),
                    "{:?} is on {keys:?}, which macOS keeps",
                    binding.action().name()
                );
            }
        }
    }

    /// Two shortcuts that are apart on Windows stay apart on a Mac.
    #[test]
    fn no_two_shortcuts_of_one_place_share_their_keys() {
        // Resizing passes the keys on when nothing is picked, and then they
        // step by a word.
        const PASSED_ON: &[&str] = &["Resize", "MoveImage"];
        let keymap = keymap();
        let mut taken: BTreeMap<(String, String), HashSet<&'static str>> = BTreeMap::new();
        for binding in keymap.bindings() {
            let name = binding.action().name().rsplit("::").next().unwrap_or("");
            if PASSED_ON.contains(&name) {
                continue;
            }
            let place = format!("{:?}", binding.predicate());
            let keys = format!("{:?}", binding.keystrokes());
            taken.entry((place, keys)).or_default().insert(name);
        }
        // The same two actions share these on Windows.
        for ((place, keys), names) in taken {
            assert_eq!(names.len(), 1, "{names:?} are all on {keys} in {place}");
        }
    }

    #[test]
    fn a_shortcut_is_written_as_a_mac_writes_it() {
        for (windows, mac) in [
            ("Ctrl+Alt+Up", "\u{2325}\u{2318}\u{2191}"),
            ("Ctrl+B", "\u{2318}B"),
            ("Del", "\u{232b}"),
            ("Enter", "\u{21a9}"),
            ("Ctrl+click to open", "\u{2318}-click to open"),
            (
                "In the Trash. Ctrl+click to restore it",
                "In the Trash. \u{2318}-click to restore it",
            ),
            ("Ctrl+t\u{131}kla", "\u{2318}-t\u{131}kla"),
            (
                "Ctrl+\u{30af}\u{30ea}\u{30c3}\u{30af}",
                "\u{2318}-\u{30af}\u{30ea}\u{30c3}\u{30af}",
            ),
            (
                "Shift+F10\u{c73c}\u{b85c}",
                "\u{2303}\u{21a9}\u{c73c}\u{b85c}",
            ),
            ("\u{627} Ctrl \u{648}", "\u{627} \u{2318} \u{648}"),
            (
                "Row 2. Delete removes it; Shift+F10 opens its menu.",
                "Row 2. \u{232b} removes it; \u{2303}\u{21a9} opens its menu.",
            ),
            ("\u{2713}", "\u{2713}"),
            ("1 + 2, a+b", "1 + 2, a+b"),
        ] {
            assert_eq!(keys_in(windows), mac);
        }
    }

    #[test]
    fn a_pick_keeps_or_drops_with_the_same_shortcuts_as_on_windows() {
        for (mac, windows) in [
            ("cmd-c", "ctrl-c"),
            ("cmd-alt-g", "ctrl-g"),
            ("cmd-alt-shift-g", "ctrl-shift-g"),
            ("cmd-+", "ctrl-="),
            ("cmd-alt-shift-left", "ctrl-alt-shift-left"),
            ("alt-left", "alt-left"),
            ("backspace", "backspace"),
        ] {
            let mac = windows_keys(&Keystroke::parse(mac).unwrap());
            let windows = Keystroke::parse(windows).unwrap();
            assert_eq!(
                (mac.key, mac.modifiers),
                (windows.key, windows.modifiers),
                "a Mac's keys read as the Windows ones"
            );
        }
        // Command+G finds, so it is no key of a pick.
        let find = windows_keys(&Keystroke::parse("cmd-g").unwrap());
        assert!(find.modifiers.alt);
    }
}
