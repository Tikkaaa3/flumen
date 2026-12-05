//! Plain text: what the notes Connect copies into AI apps (Preferences,
//! Skills, and each project's `Index`) may hold. Letters in any script,
//! digits, punctuation, ordinary symbols such as `→` and `°`, and white
//! space. Not emoji, nor what makes them (regional indicators, variation
//! selectors, the keycap mark, the zero-width joiner, skin tones), nor a
//! character that doesn't show or turns the text around it: format and
//! control characters, text-direction controls, and Unicode tags. Those
//! read otherwise to an AI app than to the user, so an AI app's write that
//! holds one is refused, and the user's own typing loses them.

use std::ops::Range;

use unicode_properties::{EmojiStatus, GeneralCategory, UnicodeEmoji, UnicodeGeneralCategory};

/// Why a character isn't plain text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NotPlain {
    /// A pictograph shown as an emoji, or a part of one: a regional
    /// indicator, a skin tone, the keycap mark, or the zero-width joiner.
    Emoji,
    /// A variation selector, which turns the character before it into an
    /// emoji or picks another form of it.
    Selector,
    /// A text-direction embedding, override, isolate, or mark.
    Direction,
    /// A Unicode tag character (U+E0000 to U+E007F), which carries text no
    /// one sees.
    Tag,
    /// A format character that doesn't show, as a zero-width space, or a
    /// filler that looks like nothing.
    Invisible,
    /// A control character other than a tab or a line break.
    Control,
    /// A line or paragraph separator (U+2028, U+2029), which breaks a
    /// line where the text has none.
    Separator,
    /// A private-use character or a noncharacter: no one knows what it
    /// reads as, as an icon font's glyph.
    Private,
}

impl NotPlain {
    /// What it is, as "an emoji".
    pub fn what(self) -> &'static str {
        match self {
            NotPlain::Emoji => "an emoji",
            NotPlain::Selector => "a variation selector",
            NotPlain::Direction => "a text-direction control",
            NotPlain::Tag => "a Unicode tag character",
            NotPlain::Invisible => "an invisible character",
            NotPlain::Control => "a control character",
            NotPlain::Separator => "a line or paragraph separator",
            NotPlain::Private => "a private-use character or noncharacter",
        }
    }
}

/// Why `c` isn't plain text, or `None` when it is.
pub fn not_plain(c: char) -> Option<NotPlain> {
    let code = c as u32;
    if c.is_ascii() {
        return match c.is_ascii_control() && !matches!(c, '\t' | '\n' | '\r') {
            true => Some(NotPlain::Control),
            false => None,
        };
    }
    match code {
        0xE0000..=0xE007F => return Some(NotPlain::Tag),
        0x2028 | 0x2029 => return Some(NotPlain::Separator),
        0xFDD0..=0xFDEF => return Some(NotPlain::Private),
        _ if code & 0xFFFE == 0xFFFE => return Some(NotPlain::Private),
        0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0x180B..=0x180D | 0x180F => {
            return Some(NotPlain::Selector);
        }
        0x200E | 0x200F | 0x061C | 0x202A..=0x202E | 0x2066..=0x2069 => {
            return Some(NotPlain::Direction);
        }
        0x200D | 0x20E3 | 0x1F1E6..=0x1F1FF | 0x1F3FB..=0x1F3FF => return Some(NotPlain::Emoji),
        // Fillers and a joiner that show as nothing but aren't format
        // characters, and the rest of Unicode's default-ignorable code
        // points, assigned or not.
        0x034F
        | 0x115F
        | 0x1160
        | 0x17B4
        | 0x17B5
        | 0x3164
        | 0xFFA0
        | 0x2060..=0x206F
        | 0xFFF0..=0xFFF8
        | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A
        | 0xE0080..=0xE0FFF => {
            return Some(NotPlain::Invisible);
        }
        _ => {}
    }
    match c.general_category() {
        // A sign that a number follows, as Arabic's number sign and the
        // end of a Quran verse, shows.
        GeneralCategory::Format if PREPENDED.contains(&code) => return None,
        GeneralCategory::Format => return Some(NotPlain::Invisible),
        GeneralCategory::Control => return Some(NotPlain::Control),
        GeneralCategory::PrivateUse => return Some(NotPlain::Private),
        _ => {}
    }
    // A symbol that is text unless a selector asks for its emoji, as ©,
    // ®, ™, and the arrows ↔ and ↩, stays text; the selector is what isn't
    // plain.
    if code < 0x2600 && matches!(c.emoji_status(), EmojiStatus::EmojiOther) {
        return None;
    }
    c.is_emoji_char().then_some(NotPlain::Emoji)
}

/// Unicode's prepended concatenation marks (`PropList.txt`,
/// `Prepended_Concatenation_Mark`): format characters that show, as a sign
/// over the number after them.
const PREPENDED: [u32; 12] = [
    0x0600, 0x0601, 0x0602, 0x0603, 0x0604, 0x0605, 0x06DD, 0x070F, 0x0890, 0x0891, 0x08E2, 0x110BD,
];

/// Whether `c` is a virama (Unicode's canonical combining class 9), after
/// which a zero-width joiner or non-joiner picks a conjunct's form, as
/// Unicode's rule for joiners in names (RFC 5892, appendix A) allows.
fn virama(c: char) -> bool {
    unicode_normalization::char::canonical_combining_class(c) == 9
}

/// Whether a zero-width joiner or non-joiner between `before` and `after`
/// shapes letters of a script that needs it, as Persian's half-space or a
/// Devanagari conjunct, rather than hiding something. A side `None` is the
/// end of a typed piece, whose neighbour isn't known; `strict` refuses
/// one there, unless it follows a virama.
fn joins(before: Option<char>, after: Option<char>, strict: bool) -> bool {
    if before.is_some_and(virama) {
        return true;
    }
    let joining = |c: char| {
        matches!(c as u32,
            0x0600..=0x06FF | 0x0700..=0x074F | 0x0750..=0x077F | 0x07C0..=0x07FF
            | 0x0870..=0x08FF | 0x0900..=0x0DFF | 0x1780..=0x17FF | 0x19E0..=0x19FF
            | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF | 0x1800..=0x18AF)
            && matches!(
                c.general_category(),
                GeneralCategory::UppercaseLetter
                    | GeneralCategory::LowercaseLetter
                    | GeneralCategory::OtherLetter
                    | GeneralCategory::ModifierLetter
                    | GeneralCategory::NonspacingMark
                    | GeneralCategory::SpacingMark
            )
    };
    match (before, after) {
        (Some(b), Some(a)) => joining(b) && joining(a),
        (Some(c), None) | (None, Some(c)) => !strict && joining(c),
        (None, None) => !strict,
    }
}

/// Why the character at `ix` of `chars` isn't plain text, judged with its
/// neighbours: a joiner is plain between letters that need it.
fn not_plain_in(chars: &[char], ix: usize, strict: bool) -> Option<NotPlain> {
    let c = chars[ix];
    if matches!(c, '\u{200C}' | '\u{200D}') {
        let before = ix.checked_sub(1).map(|i| chars[i]);
        let after = chars.get(ix + 1).copied();
        if joins(before, after, strict) {
            return None;
        }
    }
    not_plain(c)
}

/// Whether `c` is plain text: [`not_plain`] finds nothing wrong with it.
pub fn plain_char(c: char) -> bool {
    not_plain(c).is_none()
}

/// The first character of a text that isn't plain, and where.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Unplain {
    /// Its line, from 1.
    pub line: usize,
    /// Its place in the line, in characters, from 1.
    pub column: usize,
    pub ch: char,
    pub why: NotPlain,
}

impl Unplain {
    /// It in words, as `line 2 has an emoji (U+1F600)`.
    pub fn said(&self) -> String {
        format!(
            "line {} has {} (U+{:04X}) at character {}",
            self.line,
            self.why.what(),
            self.ch as u32,
            self.column
        )
    }
}

/// The first character of `text` that isn't plain text.
pub fn first_unplain(text: &str) -> Option<Unplain> {
    for (ix, line) in text.split('\n').enumerate() {
        let chars: Vec<char> = line.chars().collect();
        for col in 0..chars.len() {
            if let Some(why) = not_plain_in(&chars, col, true) {
                return Some(Unplain {
                    line: ix + 1,
                    column: col + 1,
                    ch: chars[col],
                    why,
                });
            }
        }
    }
    None
}

/// The byte ranges of `text` that aren't plain text, one per character.
pub fn unplain_spans(text: &str) -> Vec<Range<usize>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let only: Vec<char> = chars.iter().map(|(_, c)| *c).collect();
    chars
        .iter()
        .enumerate()
        .filter(|(ix, _)| not_plain_in(&only, *ix, true).is_some())
        .map(|(_, (at, c))| *at..*at + c.len_utf8())
        .collect()
}

/// The byte ranges of `text` that the one clean of a note that comes into
/// the shared notes takes out: as [`unplain_spans`], but a private-use
/// character the user had (an icon font's glyph) stays, as only an AI
/// app's write is refused one and only the user's new typing loses one.
pub fn clean_spans(text: &str) -> Vec<Range<usize>> {
    unplain_spans(text)
        .into_iter()
        .filter(|span| {
            text[span.clone()]
                .chars()
                .next()
                .is_none_or(|c| not_plain(c) != Some(NotPlain::Private))
        })
        .collect()
}

/// `text` without its [`clean_spans`].
pub fn clean_only(text: &str) -> String {
    let mut out = text.to_owned();
    for span in clean_spans(text).into_iter().rev() {
        out.replace_range(span, "");
    }
    out
}

/// `text` with only its plain characters. A joiner at either end stays
/// when the letter beside it needs one: `text` may be one typed piece of a
/// line, as a Persian half-space typed on its own.
pub fn plain_only(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    (0..chars.len())
        .filter(|ix| not_plain_in(&chars, *ix, false).is_none())
        .map(|ix| chars[ix])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_punctuation_symbols_and_white_space_are_plain() {
        for text in [
            "Run tests before pushing.",
            "Résumé, naïve, Straße, Ελληνικά, кириллица, עברית, العربية",
            "中文 日本語 한국어 हिन्दी ไทย",
            "0123456789 ٣ ३",
            "→ ← ↑ ↓ ° ± × ÷ € £ ¥ § ¶ • … – — “quotes” «guillemets»",
            "✓ ☆ ∑ √ ∞ ≠ ≤ ≥ ½",
            "tab\there\nnew line\r\n",
            "# * 1 ` ~ ^ | \\ / { } [ ] < >",
        ] {
            assert_eq!(first_unplain(text), None, "{text:?}");
        }
    }

    #[test]
    fn emoji_and_their_parts_are_not_plain() {
        for (c, why) in [
            ('\u{1F600}', NotPlain::Emoji),
            ('\u{2764}', NotPlain::Emoji),
            ('\u{2705}', NotPlain::Emoji),
            ('\u{1F44D}', NotPlain::Emoji),
            ('\u{1F1EB}', NotPlain::Emoji),
            ('\u{1F3FD}', NotPlain::Emoji),
            ('\u{20E3}', NotPlain::Emoji),
            ('\u{1F3F4}', NotPlain::Emoji),
            ('\u{FE0F}', NotPlain::Selector),
            ('\u{FE0E}', NotPlain::Selector),
            ('\u{E0100}', NotPlain::Selector),
        ] {
            assert_eq!(not_plain(c), Some(why), "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn what_doesnt_show_or_turns_text_around_is_not_plain() {
        for (c, why) in [
            ('\u{200B}', NotPlain::Invisible),
            ('\u{2060}', NotPlain::Invisible),
            ('\u{FEFF}', NotPlain::Invisible),
            ('\u{00AD}', NotPlain::Invisible),
            ('\u{3164}', NotPlain::Invisible),
            ('\u{202E}', NotPlain::Direction),
            ('\u{2066}', NotPlain::Direction),
            ('\u{200F}', NotPlain::Direction),
            ('\u{E0041}', NotPlain::Tag),
            ('\u{E007F}', NotPlain::Tag),
            ('\u{0007}', NotPlain::Control),
            ('\u{0085}', NotPlain::Control),
        ] {
            assert_eq!(not_plain(c), Some(why), "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn default_ignorables_and_separators_are_not_plain() {
        for (c, why) in [
            ('\u{2065}', NotPlain::Invisible),
            ('\u{FFF0}', NotPlain::Invisible),
            ('\u{FFF8}', NotPlain::Invisible),
            ('\u{E0080}', NotPlain::Invisible),
            ('\u{E0FFF}', NotPlain::Invisible),
            ('\u{1D173}', NotPlain::Invisible),
            ('\u{2028}', NotPlain::Separator),
            ('\u{2029}', NotPlain::Separator),
            ('\u{E000}', NotPlain::Private),
            ('\u{F8FF}', NotPlain::Private),
            ('\u{F0000}', NotPlain::Private),
            ('\u{10FFFD}', NotPlain::Private),
            ('\u{FDD0}', NotPlain::Private),
            ('\u{FFFE}', NotPlain::Private),
            ('\u{1FFFF}', NotPlain::Private),
        ] {
            assert_eq!(not_plain(c), Some(why), "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn text_symbols_stay_text_until_a_selector_asks_for_an_emoji() {
        assert_eq!(
            first_unplain("\u{a9} 2026 \u{ae} \u{2122} \u{2194} \u{21a9}"),
            None
        );
        let found = first_unplain("\u{a9}\u{FE0F}").unwrap();
        assert_eq!((found.column, found.why), (2, NotPlain::Selector));
        assert_eq!(plain_only("\u{2122}\u{FE0F}"), "\u{2122}");
    }

    #[test]
    fn joiners_are_plain_only_between_letters_that_need_them() {
        // A Persian half-space, and a Devanagari half form.
        assert_eq!(
            first_unplain("\u{645}\u{6CC}\u{200C}\u{62E}\u{648}\u{627}\u{647}\u{645}"),
            None
        );
        assert_eq!(first_unplain("\u{915}\u{94D}\u{200D}\u{937}"), None);
        // Elsewhere they hide or build an emoji.
        let found = first_unplain("pass\u{200C}word").unwrap();
        assert_eq!((found.column, found.why), (5, NotPlain::Invisible));
        let found = first_unplain("\u{200D}").unwrap();
        assert_eq!(found.why, NotPlain::Emoji);
        // A Malayalam chillu at a word's end: consonant, virama, joiner,
        // then a space, a full stop, or the line's end.
        for text in [
            "\u{0D05}\u{0D35}\u{0D7B}\u{0D24}\u{0D3F}\u{0D28}\u{0D4D}\u{200D} \u{0D2A}",
            "\u{0D28}\u{0D4D}\u{200D}.",
            "\u{0D28}\u{0D4D}\u{200D}",
        ] {
            assert_eq!(first_unplain(text), None, "{text:?}");
            assert_eq!(plain_only(text), text);
        }
        // Not after a letter, nor before another letter's start where it
        // would build nothing.
        assert!(first_unplain("a\u{200D} b").is_some());
        assert_eq!(plain_only("a\u{200D}b"), "ab");
        // One typed on its own after a Persian letter stays.
        assert_eq!(plain_only("\u{200C}"), "\u{200C}");
        assert_eq!(plain_only("\u{6CC}\u{200C}"), "\u{6CC}\u{200C}");
        assert_eq!(plain_only("x\u{200C}"), "x");
    }

    #[test]
    fn visible_format_signs_and_more_scripts_joiners_are_plain() {
        // Arabic's number sign, the end of a Quran verse, and Syriac's
        // abbreviation mark show over the number after them.
        for text in [
            "\u{0600}\u{0661}\u{0662}",
            "\u{06DD}\u{0663}",
            "\u{070F}\u{0710}\u{0712}",
        ] {
            assert_eq!(first_unplain(text), None, "{text:?}");
            assert_eq!(plain_only(text), text);
        }
        // A Khmer non-joiner and an N'Ko joiner between their letters.
        for text in ["\u{1780}\u{200C}\u{17B6}", "\u{07CA}\u{200D}\u{07CB}"] {
            assert_eq!(first_unplain(text), None, "{text:?}");
            assert_eq!(plain_only(text), text);
        }
        // Still not between Latin letters.
        assert!(first_unplain("pay\u{200C}pal").is_some());
    }

    #[test]
    fn the_rule_agrees_with_unicodes_data() {
        // Each prepended mark is a format character that this rule lets
        // through, and no other format character is.
        for code in PREPENDED {
            let c = char::from_u32(code).unwrap();
            assert_eq!(
                c.general_category(),
                GeneralCategory::Format,
                "U+{code:04X}"
            );
            assert_eq!(not_plain(c), None, "U+{code:04X}");
        }
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            if c.general_category() == GeneralCategory::Format && !PREPENDED.contains(&(c as u32)) {
                assert!(not_plain(c).is_some(), "U+{:04X}", c as u32);
            }
            // A joiner after any virama is plain, as Unicode's rule for
            // joiners allows.
            if unicode_normalization::char::canonical_combining_class(c) == 9 {
                for joiner in ['\u{200C}', '\u{200D}'] {
                    let text: String = [c, joiner].iter().collect();
                    assert_eq!(first_unplain(&text), None, "U+{:04X}", c as u32);
                }
            }
        }
    }

    #[test]
    fn the_first_one_is_found_by_line_and_place() {
        let found = first_unplain("Keep it short.\nShip it \u{1F600} now").unwrap();
        assert_eq!((found.line, found.column), (2, 9));
        assert_eq!(found.said(), "line 2 has an emoji (U+1F600) at character 9");
    }

    #[test]
    fn plain_only_keeps_the_rest_as_it_was() {
        let text = "Run\u{200B} tests \u{1F44D}\u{1F3FD} first\u{E0041}\u{E007F} \u{2764}\u{FE0F}.";
        assert_eq!(plain_only(text), "Run tests  first .");
        assert_eq!(unplain_spans(text).len(), 7);
        assert_eq!(plain_only("Résumé → ✓"), "Résumé → ✓");
    }
}
