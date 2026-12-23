//! The keys as Windows has them, which is how the app names them.

use gpui::{Keystroke, Modifiers};

pub use gpui::KeyBinding;

use crate::i18n::tx;

/// The modifiers as a shortcut writes them, in its order.
pub const MODIFIER_KEYS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Win"];

/// What goes between the keys of one shortcut.
pub const KEY_JOINT: &str = "+";

/// What the list of shortcuts says over them.
pub const KEYS_HINT: &str = tx("Windows bindings. Type a name or keys to find one.");

/// What the keymap takes for a shortcut of the app.
pub fn bindings(binding: KeyBinding) -> impl Iterator<Item = gpui::KeyBinding> {
    std::iter::once(binding)
}

/// Shortcuts only another system has.
pub fn bind_own_keys(_: &mut impl crate::keys::Bind) {}

/// Whether a shortcut is a second form Windows may report the same keys as,
/// which is bound beside the plain one and would only repeat it: `!` for
/// `Shift+1`, `Ctrl+}` for `Ctrl+Shift+]`, the Menu key for `Shift+F10`,
/// `Ctrl++` for `Ctrl+=`.
pub fn repeats(keystroke: &Keystroke) -> bool {
    matches!(keystroke.key.as_str(), "!" | "@" | "{" | "}" | "+" | "menu")
}

/// The sign of a key, where one is written instead of its name.
pub fn key_sign(_: &str) -> Option<&'static str> {
    None
}

/// The keys the app reads itself, not through an action.
pub fn read_keys(keys: &'static str) -> &'static str {
    keys
}

/// Shortcuts written with words, for a search that types them so.
pub fn spelled(keys: &str) -> String {
    keys.to_owned()
}

/// `text` with the shortcuts in it as this system writes them.
pub fn keys_in(text: &str) -> String {
    text.to_owned()
}

/// Whether `text`, the keys of a tooltip, is a shortcut and not words.
pub fn is_shortcut(text: &str) -> bool {
    text.contains('+')
}

/// Whether the key of the app's shortcuts is held, `Ctrl`.
pub fn command_held(held: &Modifiers) -> bool {
    held.control
}

/// Whether what is typed with `held` is text. `AltGr` is `Ctrl` and `Alt`
/// together.
pub fn types_text(held: &Modifiers) -> bool {
    held.control == held.alt
}

/// `keystroke` as the same shortcut on Windows, for what decides by a
/// shortcut's keys rather than by its action.
pub fn windows_keys(keystroke: &Keystroke) -> Keystroke {
    keystroke.clone()
}
