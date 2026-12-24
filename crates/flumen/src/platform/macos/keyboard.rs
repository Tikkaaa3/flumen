//! Shortcuts on keyboards other than a US one. The app names a shortcut by
//! the sign a US keyboard has on the key. Many keyboards write `[` or `\`
//! only with Option, which makes it another shortcut, so a Mac moves such a
//! shortcut to a key the keyboard has, and its menus show that key. GPUI has
//! Apple's list of these moves, and the app's shortcuts follow it here.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

use gpui::{App, Keystroke};

/// The signs with a shortcut on Command, in the order they get their keys:
/// the app's, and last the system's for its next window.
const SIGNS: &str = "\\[]'{}/=+-01234`";
/// What Shift+1 and Shift+2 type, which the app has with no Command.
const TYPED: &str = "!@";

/// A sign and the one on the key it has here, for those that move.
type Moves = BTreeMap<char, char>;

thread_local! {
    /// The moves of the keyboard in use. Only the main thread asks.
    static MOVED: RefCell<Moves> = const { RefCell::new(Moves::new()) };
    /// Texts of shortcuts, which a keymap takes only when they are never
    /// freed. Each is kept once, however often the keyboard changes.
    static KEPT: RefCell<HashSet<&'static str>> = RefCell::default();
}

/// Has the shortcuts follow the keyboard from now on. `changed` runs each
/// time they moved while the app runs.
pub fn follow(cx: &mut App, changed: fn(&mut App)) {
    cx.on_keyboard_layout_change(move |cx| {
        if take_over(cx) {
            changed(cx);
        }
    })
    .detach();
    take_over(cx);
}

/// Binds every shortcut again if the keyboard in use has them elsewhere.
fn take_over(cx: &mut App) -> bool {
    let mapper = cx.keyboard_mapper().clone();
    let list = mapper.get_key_equivalents();
    let moves = moves(|sign| list?.get(&sign).copied());
    if MOVED.with_borrow(|now| *now == moves) {
        return false;
    }
    MOVED.set(moves);
    cx.clear_key_bindings();
    crate::keys::bind_all(cx);
    true
}

/// The app's moves from `list`, Apple's, with what the app has its own way.
fn moves(list: impl Fn(char) -> Option<char>) -> Moves {
    let mut moves = Moves::new();
    for sign in SIGNS.chars() {
        let key = match list(sign) {
            // Command+. cancels in every Mac app.
            None | Some('.') => continue,
            // Command+, is the settings in every Mac app. What Apple has
            // there gets the key the settings would have.
            Some(',') => match list(',') {
                Some(key) => key,
                None => continue,
            },
            Some(key) => key,
        };
        // The Spanish and the Icelandic keyboard have two signs on one key.
        let taken = moves.values().any(|taken| *taken == key);
        moves.insert(sign, if taken { ':' } else { key });
    }
    moves.extend(
        TYPED
            .chars()
            .filter_map(|sign| list(sign).map(|key| (sign, key))),
    );
    moves
}

fn moved(sign: char) -> Option<char> {
    MOVED.with_borrow(|moves| moves.get(&sign).copied())
}

/// The sign whose shortcut moved to `key`.
fn moved_here(key: char, signs: &str) -> Option<char> {
    MOVED.with_borrow(|moves| {
        let mut moves = moves.iter();
        moves
            .find(|(sign, to)| **to == key && signs.contains(**sign))
            .map(|(sign, _)| *sign)
    })
}

/// The bracket on the key of the brace `sign`, if Shift makes one letter of
/// the other here, as `ä` and `Ä` on a German keyboard.
fn letter_below(sign: char) -> Option<char> {
    let bracket = match sign {
        '{' => '[',
        '}' => ']',
        _ => return None,
    };
    let (small, large) = (moved(bracket)?, moved(sign)?);
    (small != large && small.to_uppercase().eq([large])).then_some(small)
}

/// `keys`, a shortcut on a US keyboard, as the keyboard in use has it. The
/// first is the one to show. A sign that can still be typed keeps its
/// shortcut too, as `/` on Shift+7 of a German keyboard.
pub fn keys_here(keys: &'static str) -> Vec<&'static str> {
    let (held, sign) = keys.split_at(keys.len().saturating_sub(1));
    let signs = match held {
        "" => TYPED,
        _ if held.contains("cmd-") && held.ends_with('-') => SIGNS,
        _ => return vec![keys],
    };
    let Some(sign) = sign.chars().next().filter(|sign| signs.contains(*sign)) else {
        return vec![keys];
    };
    if held.contains("shift-") {
        // Beside each of these the app has one on the brace itself.
        let brace = match sign {
            '[' => '{',
            ']' => '}',
            _ => return vec![keys],
        };
        return match (moved(brace), letter_below(brace)) {
            (None, _) => vec![keys],
            (_, Some(small)) => vec![kept(format!("{held}{small}"))],
            _ => vec![],
        };
    }
    let Some(key) = moved(sign) else {
        return vec![keys];
    };
    let mut here = vec![match key.is_ascii_uppercase() {
        // A capital alone would be read as Shift and the small letter.
        true => kept(format!("{held}{key}->{key}")),
        false => kept(format!("{held}{key}")),
    }];
    // The Brazilian keyboard types another tilde than Apple's list has.
    if key == '~' {
        here.push(kept(format!("{held}\u{2dc}")));
    }
    // What Shift+1 types is about the key, not the sign.
    if signs == SIGNS && moved_here(sign, signs).is_none() {
        here.push(keys);
    }
    here
}

/// The text of a shortcut, for as long as the app runs.
pub fn kept(keys: String) -> &'static str {
    KEPT.with_borrow_mut(|kept| match kept.get(keys.as_str()) {
        Some(keys) => keys,
        None => {
            let keys: &'static str = keys.leak();
            kept.insert(keys);
            keys
        }
    })
}

/// The key of `keystroke` on a US keyboard.
pub fn us_key(keystroke: &Keystroke) -> String {
    let mut key = keystroke.key.chars();
    let sign = match (key.next(), key.next()) {
        (Some(key), None) => moved_here(key, signs_with(keystroke)),
        _ => None,
    };
    sign.map_or_else(|| keystroke.key.clone(), String::from)
}

/// Whether `keystroke` is another way to a shortcut that is shown on the key
/// it moved to, or with Shift and that key's letter.
pub fn is_second_form(keystroke: &Keystroke) -> bool {
    let mut key = keystroke.key.chars();
    let (Some(key), None) = (key.next(), key.next()) else {
        return false;
    };
    let signs = signs_with(keystroke);
    match moved_here(key, signs) {
        Some(sign) => letter_below(sign).is_some(),
        None => key == '\u{2dc}' || signs.contains(key) && moved(key).is_some(),
    }
}

fn signs_with(keystroke: &Keystroke) -> &'static str {
    match keystroke.modifiers.platform {
        true => SIGNS,
        false => TYPED,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use gpui::{Keymap, Modifiers};

    use super::*;
    use crate::editor as e;
    use crate::key_sheet::{ActionFn, PAGE, bindings_in, boxed, keys_text};
    use crate::platform::windows_keys;

    /// The keyboards Apple's list has, each with the pairs of a sign and
    /// where it goes, for the signs the app or the system has shortcuts on.
    #[rustfmt::skip]
    const KEYBOARDS: &[(&str, &str)] = &[
        ("ABC AZERTY, Belgian, French, French Numerical", r##"\`[^]$'ù{¨}*/:0à1&2é3"4'!1@2`<~>#3$4%5"##),
        ("ABC QWERTZ, Austrian, German, German Standard", r##"\#[ö]ä'´{Ö}Ä/ß=*@"`<~>#§"##),
        ("Albanian", r##"\ë'@@"`<~>"##),
        ("Azeri", r##"[ö]ğ'ə{Ö}Ğ/.,ç?,"##),
        ("Brazilian, U.S. International PC", r##"~˜"##),
        ("Brazilian ABNT2", r##"\~'´/ç`'~"?Ç"##),
        ("British, Irish, Irish Extended, Welsh", r##"#£"##),
        ("Canadian CSA", r##"\à[^]ç'è{¨}Ç/é`ù~Ù?É"##),
        ("Croatian QWERTY, Serbian (Latin), Slovenian QWERTY", r##"\ž[š]đ'ć{Š}Đ=*@"`<~>"##),
        ("Croatian QWERTZ", r##"\ž[š]đ'ć{Š}Đ/'=*@"`<~>"##),
        ("Czech, Czech QWERTY", r##"[ú])'§{Ú}(/'+%0é1+2ě3š4č!1@2`¨~`#3$4%5?ˇ"##),
        ("Danish", r##"\'[æ]ø'¨{Æ}Ø/´=`@"`<~>$€"##),
        ("Faroese", r##"\'[å]ð'ø{Å}Ð/´=`@"`<~>$€"##),
        ("Finnish, Finnish Extended, Swedish Legacy, Swedish", r##"\'[ö]ä'¨{Ö}Ä/´=`@"`<~>$€"##),
        ("Finnish Sámi PC, Swedish Sámi PC", r##"\@[ö]ä'¨{Ö}Ä/´=`@"`<~>"##),
        ("French PC", r##"\*[^]$'ù{¨}£/:-)0à1&2é3"4'!1@2`<~>#3$4%5"##),
        ("Hawaiian", r##"'ʻ"##),
        ("Hungarian, Hungarian QWERTY", r##"\ű[ő]ú'á{Ő}Ú/ü=ó+Ó0ö!'@"`í~Í#+$!"##),
        ("Icelandic", r##"\þ[æ]´'ö{Æ}´/'=*@"`<~>"##),
        ("Italian", r##"\ù[ò]à'ì{ç}°/'=*@"`<~>#£"##),
        ("Italian QZERTY", r##"\§[ì]$'ù{^}*/,0é1&2"3'4(,;!1@2`<~>#3$4%5"##),
        ("Latin American", r##"\¿[{]}'´{[}]/'=*@"`<~>"##),
        ("Lithuanian QWERTY", r##"=ž+Ž1ą2č3ę4ė!Ą@Č#Ę$Ė%Į"##),
        ("Maltese", r##"[ġ]ħ{Ġ}Ħ`ż~Ż#£"##),
        ("North Sámi, Sámi PC", r##"\đ[ø]æ'ŋ{Ø}Æ/´=`@"`ž~Ž"##),
        ("Norwegian, Norwegian Sámi PC", r##"\@[ø]æ'¨{Ø}Æ/´=`@"`<~>"##),
        ("Norwegian Extended", r##"\@[ø]æ}Æ/´=`@"`<~>"##),
        ("Polish QWERTZ", r##"\;[ó]('ą{ź})/ż=[+],.!§@%`<~>#!$?%+?Ż"##),
        ("Portuguese", r##"[ç]~'´{Ç}^/'=*@"`<~>"##),
        ("Slovak, Slovak QWERTY", r##"[ú]ä'§{Ú}Ä/'+%0é1+2ľ3š4č!1@2`ň~Ň#3$4%5?ˇ"##),
        ("Spanish", r##"\'[ñ];'`{Ñ}`/.@"`<~>#·"##),
        ("Spanish Legacy", r##"\'[ñ];'`{Ñ}:/.!¡@!`<~>"##),
        ("Swiss French", r##"\$[é]à'^{ö}ä/'=¨+!!+@"`<~>#*$ç"##),
        ("Swiss German", r##"\$[ö]ä'^{é}à/'=¨+!!+@"`<~>#*$ç"##),
        ("Turkish F", r##"\ü[ğ]ı'ş{Ğ}I=*,.@"`ö~Ö#^"##),
        ("Turkish F Legacy", r##"\ü[ğ]ı',{Ğ}I/.-ş,ö@*`<~>#"$'%("##),
        ("Turkish Q", r##"\,[ğ]ü'ı{Ğ}Ü/*=.+:,ö@'`<~>#^$+"##),
        ("Turkmen", r##"\ş[ň]ö{Ň}Ö`ž~Ž"##),
    ];

    fn list(pairs: &str) -> impl Fn(char) -> Option<char> {
        move |sign| {
            let pairs: Vec<char> = pairs.chars().collect();
            let mut pairs = pairs.chunks(2);
            pairs.find(|pair| pair[0] == sign).map(|pair| pair[1])
        }
    }

    /// The app's keymap on the keyboard `name`, or on a US one.
    fn keymap_on(name: &str) -> Keymap {
        let pairs = KEYBOARDS.iter().find(|(names, _)| {
            let mut names = names.split(", ");
            names.any(|one| one == name)
        });
        assert!(name == "US" || pairs.is_some(), "{name} is in the list");
        keymap_with(pairs.map_or("", |(_, pairs)| pairs))
    }

    fn keymap_with(pairs: &str) -> Keymap {
        MOVED.set(moves(list(pairs)));
        let mut keymap = Keymap::default();
        crate::keys::bind_all(&mut keymap);
        keymap
    }

    /// Each keystroke with a sign, and what it does somewhere in the app.
    fn on_signs(keymap: &Keymap) -> BTreeMap<String, BTreeSet<&'static str>> {
        let mut out: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
        for binding in keymap.bindings() {
            let [keys] = binding.keystrokes() else {
                panic!("one keystroke each");
            };
            let mut key = keys.key().chars();
            let (Some(key), None) = (key.next(), key.next()) else {
                continue;
            };
            if !key.is_ascii_lowercase() {
                let held = keys.modifiers();
                let keys = format!("{} {} {} {key}", held.platform, held.alt, held.shift);
                out.entry(keys).or_default().insert(binding.action().name());
            }
        }
        out
    }

    #[test]
    fn shortcuts_stay_apart_on_every_keyboard() {
        let us: Vec<_> = on_signs(&keymap_on("US")).into_values().collect();
        for (name, pairs) in KEYBOARDS {
            for (keys, does) in on_signs(&keymap_with(pairs)) {
                assert!(
                    us.iter().any(|us| does.is_subset(us)),
                    "{does:?} are all on {keys} of {name}"
                );
            }
        }
    }

    #[test]
    fn no_shortcut_moves_onto_one_every_mac_app_has() {
        for (name, pairs) in KEYBOARDS {
            let list = list(pairs);
            let goes = |sign| list(sign).unwrap_or(sign);
            let next_window = goes('`');
            // An Azeri keyboard has the question mark's on the comma.
            let system: Vec<char> = "#$%?".chars().map(goes).filter(|key| *key != ',').collect();
            for binding in keymap_with(pairs).bindings() {
                let keys = &binding.keystrokes()[0];
                let mut key = keys.key().chars();
                let (Some(key), None, true) = (key.next(), key.next(), keys.modifiers().platform)
                else {
                    continue;
                };
                // A French keyboard has the digits on Shift, where the system
                // takes three of them first, and on its number pad.
                let stayed = moved(key).is_some() && moved_here(key, SIGNS).is_none();
                let action = binding.action().name();
                assert!(
                    key != '.' && key != next_window && (stayed || !system.contains(&key)),
                    "{action} is on Command+{key} of {name}"
                );
                assert_eq!(
                    key == ',',
                    action.ends_with("::ToggleSettings"),
                    "{action} is on Command+{key} of {name}"
                );
            }
        }
    }

    #[test]
    fn every_sign_the_app_has_on_command_can_move() {
        for binding in keymap_on("US").bindings() {
            let keys = &binding.keystrokes()[0];
            let named = keys.key().chars().count() > 1;
            let letter = keys.key().chars().all(|key| key.is_ascii_lowercase());
            let signs = signs_with(keys.inner());
            let shift_digit = keys.modifiers().shift && !keys.modifiers().platform;
            assert!(
                named || letter || shift_digit || keys.key() == "," || signs.contains(keys.key()),
                "{:?} is on {}, which SIGNS leaves out",
                binding.action().name(),
                keys.key()
            );
        }
    }

    /// As the menus, the tooltips and the list of shortcuts show them.
    #[test]
    fn a_moved_shortcut_shows_the_key_it_is_on() {
        let actions: [ActionFn; 14] = [
            boxed::<crate::tabs::SplitPane>,
            boxed::<e::BringForward>,
            boxed::<e::SendBack>,
            boxed::<e::BringToFront>,
            boxed::<e::SendToBack>,
            boxed::<e::ToggleGrid>,
            boxed::<crate::key_sheet::ToggleKeys>,
            boxed::<e::ZoomIn>,
            boxed::<e::ZoomReset>,
            boxed::<crate::shell::ShowNotes>,
            crate::key_sheet::go_focus,
            crate::key_sheet::go_tasks,
            boxed::<crate::shell::ToggleSettings>,
            boxed::<e::Italic>,
        ];
        for (name, keys) in [
            ("US", r"⌘\ ⌘] ⌘[ ⇧⌘] ⇧⌘[ ⌘' ⌘/ ⌘+ ⌘0 ⌘2 ⌘3 ⌘4 ⌘, ⌘I"),
            ("German", "⌘# ⌘Ä ⌘Ö ⇧⌘Ä ⇧⌘Ö ⌘´ ⌘ß ⌘+ ⌘0 ⌘2 ⌘3 ⌘4 ⌘, ⌘I"),
            ("Turkish Q", "⌘Ö ⌘Ü ⌘Ğ ⇧⌘Ü ⇧⌘Ğ ⌘ı ⌘* ⌘: ⌘0 ⌘2 ⌘3 ⌘4 ⌘, ⌘I"),
            ("French", "⌘` ⌘$ ⌘^ ⌘* ⌘¨ ⌘Ù ⌘: ⌘+ ⌘À ⌘É ⌘\" ⌘' ⌘, ⌘I"),
        ] {
            let keymap = keymap_on(name);
            let shown = actions.map(|action| {
                let all = bindings_in(&keymap, &*action(), PAGE);
                assert_eq!(all.len(), 1, "one shortcut of {:?} shows", action().name());
                keys_text(&all[0])
            });
            assert_eq!(shown.join(" "), keys, "on {name}");
        }
    }

    /// What GPUI hears for keys that can be pressed there, and the action.
    #[test]
    fn a_key_that_writes_the_sign_works_beside_the_one_it_moved_to() {
        let (command, alone) = (Modifiers::command(), Modifiers::none());
        for (name, held, key, action) in [
            ("German", command, "#", "SplitPane"),
            // Shift with that key arrives as the capital alone.
            ("German", command, "Ä", "BringToFront"),
            ("German", command, "ß", "ToggleKeys"),
            ("German", command, "/", "ToggleKeys"),
            ("German", command, "'", "ToggleGrid"),
            ("Turkish Q", command, "ö", "SplitPane"),
            ("Turkish Q", command, "/", "ToggleKeys"),
            ("Turkish F", command, "I", "BringToFront"),
            ("French", command, "à", "ZoomReset"),
            ("French", command, "0", "ZoomReset"),
            ("French", command, "2", "ShowNotes"),
            ("French", command, "ù", "ToggleGrid"),
            ("Brazilian ABNT2", command, "\u{2dc}", "SplitPane"),
            // Shift+1 of a French keyboard, and Shift+2 of a German one.
            ("French", alone, "1", "FitAll"),
            ("German", alone, "\"", "ZoomToPick"),
        ] {
            let keymap = keymap_on(name);
            let pressed = Keystroke {
                modifiers: held,
                key: key.to_owned(),
                key_char: None,
            };
            let does: BTreeSet<&str> = keymap
                .bindings()
                .filter(|binding| binding.match_keystrokes(&[&pressed]) == Some(false))
                .filter_map(|binding| binding.action().name().rsplit("::").next())
                .collect();
            assert!(does.contains(action), "{key} on {name}: {does:?}");
        }
    }

    #[test]
    fn a_moved_shortcut_reads_as_the_one_on_windows() {
        let command = Modifiers::command();
        for (name, held, key, windows) in [
            ("US", command, "]", "]"),
            ("German", command, "ä", "]"),
            ("German", command, "Ä", "}"),
            ("German", command, "*", "="),
            ("French", command, "à", "0"),
            ("French", command, "$", "]"),
            // Shift+1 of a French keyboard, and Shift+2 of a German one.
            ("French", Modifiers::none(), "1", "!"),
            ("German", Modifiers::none(), "\"", "@"),
            ("German", Modifiers::none(), "ä", "ä"),
        ] {
            keymap_on(name);
            let pressed = Keystroke {
                modifiers: held,
                key: key.to_owned(),
                key_char: None,
            };
            assert_eq!(windows_keys(&pressed).key, windows, "{key} on {name}");
        }
    }
}
