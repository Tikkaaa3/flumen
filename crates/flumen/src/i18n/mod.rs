//! The interface's texts in the person's language.
//!
//! Every text a person sees or hears goes through this module, with its
//! English as the key: `tr("Close tab")` gives the text in the language now
//! in use, `trc("mode", "Draw")` the same with a context where one English
//! text needs two translations, `trf!("{title}. Click to rename", title =
//! name)` fills a whole-sentence pattern's named places, and
//! `trn!("{count} note", "{count} notes", n)` picks the plural form the
//! language needs for `n`. A const table marks its texts with `tx("Hand")`
//! (or `txc`) and translates them where they are shown, with `tr(label)`.
//!
//! The catalogs are gettext PO files in `crates/flumen/locales`, compiled
//! into the app: `flumen.pot` is the English template and every language
//! has its `<code>.po`. A language's catalog is read once, the first time
//! it is used, and lives for the process, so a look-up hands out
//! `&'static str` and costs one hash look-up. A text a catalog leaves
//! empty shows in English. `check.rs`'s tests keep the code, the template
//! and the catalogs in step; `locales/README.md` says how to add a text or
//! a language.

mod model;
mod plural;
mod po;
mod pseudo;
mod system;

#[cfg(test)]
pub(crate) mod check;

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{App, FontFallbacks, Global, SharedString};

/// A catalog this filled, or more, puts its language in Settings' list.
/// Until then a person could pick a language that still shows mostly
/// English.
pub const LISTED_FROM: f32 = 0.95;

/// An interface language. `Pseudo` is for development only: `--language
/// pseudo` turns every text into a longer, accented one, so a text the
/// code still shows without the catalog stands out, as does a control
/// too narrow for a longer word.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum Lang {
    En,
    Es,
    Tr,
    Ko,
    ZhHans,
    ZhHant,
    Ja,
    PtBr,
    De,
    Fr,
    Pl,
    Ru,
    Uk,
    Ar,
    It,
    Nl,
    Hi,
    Id,
    Vi,
    Pseudo,
}

impl Lang {
    /// The languages a person can choose, in the picker's order.
    pub const LISTED: [Lang; 19] = [
        Lang::En,
        Lang::Es,
        Lang::Tr,
        Lang::Ko,
        Lang::ZhHans,
        Lang::ZhHant,
        Lang::Ja,
        Lang::PtBr,
        Lang::De,
        Lang::Fr,
        Lang::Pl,
        Lang::Ru,
        Lang::Uk,
        Lang::Ar,
        Lang::It,
        Lang::Nl,
        Lang::Hi,
        Lang::Id,
        Lang::Vi,
    ];

    const ALL: [Lang; 20] = [
        Lang::En,
        Lang::Es,
        Lang::Tr,
        Lang::Ko,
        Lang::ZhHans,
        Lang::ZhHant,
        Lang::Ja,
        Lang::PtBr,
        Lang::De,
        Lang::Fr,
        Lang::Pl,
        Lang::Ru,
        Lang::Uk,
        Lang::Ar,
        Lang::It,
        Lang::Nl,
        Lang::Hi,
        Lang::Id,
        Lang::Vi,
        Lang::Pseudo,
    ];

    /// The code saved in `appearance.json`, `--language`'s value and the
    /// catalog's file name.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::Tr => "tr",
            Lang::Ko => "ko",
            Lang::ZhHans => "zh-Hans",
            Lang::ZhHant => "zh-Hant",
            Lang::Ja => "ja",
            Lang::PtBr => "pt-BR",
            Lang::De => "de",
            Lang::Fr => "fr",
            Lang::Pl => "pl",
            Lang::Ru => "ru",
            Lang::Uk => "uk",
            Lang::Ar => "ar",
            Lang::It => "it",
            Lang::Nl => "nl",
            Lang::Hi => "hi",
            Lang::Id => "id",
            Lang::Vi => "vi",
            Lang::Pseudo => "pseudo",
        }
    }

    /// The language's name in English, as AI apps are told it: notes are
    /// written in it unless the user says otherwise.
    pub fn english_name(self) -> &'static str {
        match self {
            Lang::En | Lang::Pseudo => "English",
            Lang::Es => "Spanish",
            Lang::Tr => "Turkish",
            Lang::Ko => "Korean",
            Lang::ZhHans => "Simplified Chinese",
            Lang::ZhHant => "Traditional Chinese",
            Lang::Ja => "Japanese",
            Lang::PtBr => "Brazilian Portuguese",
            Lang::De => "German",
            Lang::Fr => "French",
            Lang::Pl => "Polish",
            Lang::Ru => "Russian",
            Lang::Uk => "Ukrainian",
            Lang::Ar => "Arabic",
            Lang::It => "Italian",
            Lang::Nl => "Dutch",
            Lang::Hi => "Hindi",
            Lang::Id => "Indonesian",
            Lang::Vi => "Vietnamese",
        }
    }

    /// The language's name in itself, as the picker shows it.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
            Lang::Tr => "Türkçe",
            Lang::Ko => "한국어",
            Lang::ZhHans => "简体中文",
            Lang::ZhHant => "繁體中文",
            Lang::Ja => "日本語",
            Lang::PtBr => "Português (Brasil)",
            Lang::De => "Deutsch",
            Lang::Fr => "Français",
            Lang::Pl => "Polski",
            Lang::Ru => "Русский",
            Lang::Uk => "Українська",
            Lang::Ar => "العربية",
            Lang::It => "Italiano",
            Lang::Nl => "Nederlands",
            Lang::Hi => "हिन्दी",
            Lang::Id => "Bahasa Indonesia",
            Lang::Vi => "Tiếng Việt",
            Lang::Pseudo => "Pseudo",
        }
    }

    /// Whether the app draws this language well enough to offer it. A
    /// language that is not ready is never listed in Settings and never
    /// picked for System, however full its catalog; `--language` still
    /// forces it, for testing. Every language is ready: Arabic waited for
    /// right-to-left text, which the framework draws since Flumen's patch
    /// to it (see `vendor/` in docs/architecture.md).
    pub fn ready(self) -> bool {
        true
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL
            .into_iter()
            .find(|each| each.code().eq_ignore_ascii_case(code))
    }

    /// The catalog's text, compiled in. English has none: its texts are
    /// the keys, and the pseudo-language is made from the template.
    fn source(self) -> Option<&'static str> {
        Some(match self {
            Lang::En | Lang::Pseudo => return None,
            Lang::Es => include_str!("../../locales/es.po"),
            Lang::Tr => include_str!("../../locales/tr.po"),
            Lang::Ko => include_str!("../../locales/ko.po"),
            Lang::ZhHans => include_str!("../../locales/zh-Hans.po"),
            Lang::ZhHant => include_str!("../../locales/zh-Hant.po"),
            Lang::Ja => include_str!("../../locales/ja.po"),
            Lang::PtBr => include_str!("../../locales/pt-BR.po"),
            Lang::De => include_str!("../../locales/de.po"),
            Lang::Fr => include_str!("../../locales/fr.po"),
            Lang::Pl => include_str!("../../locales/pl.po"),
            Lang::Ru => include_str!("../../locales/ru.po"),
            Lang::Uk => include_str!("../../locales/uk.po"),
            Lang::Ar => include_str!("../../locales/ar.po"),
            Lang::It => include_str!("../../locales/it.po"),
            Lang::Nl => include_str!("../../locales/nl.po"),
            Lang::Hi => include_str!("../../locales/hi.po"),
            Lang::Id => include_str!("../../locales/id.po"),
            Lang::Vi => include_str!("../../locales/vi.po"),
        })
    }

    /// The fonts Windows should take this language's letters from before
    /// its own choice, so Chinese never draws with Japanese letterforms or
    /// the reverse, whatever the Windows display language is.
    fn fallback_fonts(self) -> &'static [&'static str] {
        match self {
            Lang::ZhHans => &["Microsoft YaHei UI"],
            Lang::ZhHant => &["Microsoft JhengHei UI"],
            Lang::Ja => &["Yu Gothic UI"],
            Lang::Ko => &["Malgun Gothic"],
            Lang::Hi => &["Nirmala UI"],
            _ => &[],
        }
    }
}

/// Settings' Language: follow Windows, or always one language.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Choice {
    #[default]
    System,
    Lang(Lang),
}

impl Choice {
    /// The value saved in `appearance.json`.
    pub fn key(self) -> &'static str {
        match self {
            Choice::System => "system",
            Choice::Lang(lang) => lang.code(),
        }
    }

    pub fn from_key(key: &str) -> Option<Choice> {
        match key {
            "system" => Some(Choice::System),
            key => Lang::from_code(key).map(Choice::Lang),
        }
    }

    /// The name the picker shows: "System", or the language in itself.
    pub fn label(self) -> &'static str {
        match self {
            Choice::System => trc("language", "System"),
            Choice::Lang(lang) => lang.native_name(),
        }
    }

    /// The setting `appearance.json`'s text holds, System when it holds
    /// none, an unknown code, or the file is unreadable.
    pub fn read(text: Option<&[u8]>) -> Choice {
        text.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .and_then(|value| {
                value
                    .get("language")
                    .and_then(|v| v.as_str())
                    .and_then(Choice::from_key)
            })
            .unwrap_or_default()
    }
}

const SYSTEM_CHOSEN: u8 = u8::MAX;
/// The Language setting: `SYSTEM_CHOSEN`, or a `Lang`.
static CHOSEN: AtomicU8 = AtomicU8::new(SYSTEM_CHOSEN);
/// The language in use now. English until `load` says otherwise, so a
/// unit test is always in English whatever Windows is set to.
static CURRENT: AtomicU8 = AtomicU8::new(Lang::En as u8);
/// Each language's catalog, read the first time it is used.
static CATALOGS: [OnceLock<Catalog>; 20] = [const { OnceLock::new() }; 20];

/// The language every text is in now.
pub fn current() -> Lang {
    Lang::ALL
        .get(usize::from(CURRENT.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or(Lang::En)
}

/// The Language setting now.
pub fn choice() -> Choice {
    match CHOSEN.load(Ordering::Relaxed) {
        SYSTEM_CHOSEN => Choice::System,
        n => Lang::ALL
            .get(usize::from(n))
            .copied()
            .map_or(Choice::System, Choice::Lang),
    }
}

/// The language `choice` means: System's is the Windows display language
/// when the picker lists it, and English otherwise.
fn resolve(choice: Choice) -> Lang {
    match choice {
        Choice::Lang(lang) => lang,
        Choice::System => system_pick(system::preferred()),
    }
}

/// System's language: the first of Windows' display languages, in its
/// order, that the picker lists, and English when none is.
fn system_pick(preferred: impl IntoIterator<Item = Lang>) -> Lang {
    preferred
        .into_iter()
        .find(|lang| listed(*lang))
        .unwrap_or(Lang::En)
}

/// Sets the language at launch, before any window opens: the saved
/// setting, unless `forced` (`--language`, or English for a replay) says
/// otherwise for this launch.
pub fn load(text: Option<&[u8]>, forced: Option<Choice>) {
    let saved = Choice::read(text);
    let choice = forced.unwrap_or(saved);
    CHOSEN.store(
        match saved {
            Choice::System => SYSTEM_CHOSEN,
            Choice::Lang(lang) => lang as u8,
        },
        Ordering::Relaxed,
    );
    CURRENT.store(resolve(choice) as u8, Ordering::Relaxed);
}

/// Told when the language changes, for what keeps texts outside a
/// window's frame: the tray's menu, window titles. Its number counts the
/// changes.
#[derive(Default)]
pub struct LanguageChanged(pub u32);

impl Global for LanguageChanged {}

/// Saves the Language setting and redraws every window in it, at once.
pub fn set_choice(choice: Choice, cx: &mut App) {
    CHOSEN.store(
        match choice {
            Choice::System => SYSTEM_CHOSEN,
            Choice::Lang(lang) => lang as u8,
        },
        Ordering::Relaxed,
    );
    crate::theme::save_setting("language", choice.key());
    let lang = resolve(choice);
    if lang != current() {
        CURRENT.store(lang as u8, Ordering::Relaxed);
        let count = cx.try_global::<LanguageChanged>().map_or(0, |c| c.0);
        cx.set_global(LanguageChanged(count + 1));
    }
    cx.refresh_windows();
}

/// The choices Settings lists: System, then each language whose catalog
/// is filled enough, and the language in use when it is not (it was
/// chosen with `--language` or before a catalog lost entries).
pub fn choices() -> Vec<Choice> {
    let chosen = choice();
    let mut list = vec![Choice::System];
    for lang in Lang::LISTED {
        if listed(lang) || chosen == Choice::Lang(lang) {
            list.push(Choice::Lang(lang));
        }
    }
    list
}

/// Whether Settings lists `lang`: a ready language whose catalog is filled
/// enough.
pub fn listed(lang: Lang) -> bool {
    lang == Lang::En || (lang != Lang::Pseudo && lang.ready() && listed_at(catalog(lang).filled()))
}

/// Whether a catalog `filled` this much is listed.
pub fn listed_at(filled: f32) -> bool {
    filled >= LISTED_FROM
}

/// The fallback fonts for the language in use, for each window's root.
pub fn font_fallbacks() -> Option<FontFallbacks> {
    let fonts = current().fallback_fonts();
    (!fonts.is_empty())
        .then(|| FontFallbacks::from_fonts(fonts.iter().map(|each| (*each).to_owned()).collect()))
}

// ---------------------------------------------------------------- look-up

/// One translated entry.
#[derive(Clone, Debug)]
enum Msg {
    One(&'static str),
    /// One form per plural category of the language, in `plural::forms`'
    /// order.
    Plural(&'static [&'static str]),
}

/// A language's texts, by context ("" for none) and English text.
#[derive(Default)]
struct Catalog {
    entries: HashMap<&'static str, HashMap<&'static str, Msg>>,
    /// How many entries the catalog holds, filled or not.
    total: usize,
    /// How many of them are filled.
    done: usize,
}

impl Catalog {
    fn get(&self, ctx: &str, en: &str) -> Option<&Msg> {
        self.entries.get(ctx)?.get(en)
    }

    fn filled(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        self.done as f32 / self.total as f32
    }

    /// The catalog a PO file's text holds; an entry left empty, or a
    /// plural entry with an empty form, is left out, so it shows in English.
    fn parse(lang: Lang, text: &str) -> Catalog {
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let mut catalog = Catalog::default();
        let forms = plural::forms(lang).len();
        let Ok(file) = po::parse(text) else {
            return catalog;
        };
        for entry in file.entries {
            catalog.total += 1;
            let msg = match entry.plural {
                None => match entry.strs.first() {
                    Some(text) if !text.is_empty() => Msg::One(leak(text.clone())),
                    _ => continue,
                },
                Some(_) => {
                    if entry.strs.len() != forms || entry.strs.iter().any(String::is_empty) {
                        continue;
                    }
                    let list: Vec<&'static str> = entry.strs.into_iter().map(leak).collect();
                    Msg::Plural(Box::leak(list.into_boxed_slice()))
                }
            };
            catalog.done += 1;
            catalog
                .entries
                .entry(leak(entry.ctx.unwrap_or_default()))
                .or_default()
                .insert(leak(entry.id), msg);
        }
        catalog
    }

    /// The pseudo-language: every entry of the template made longer and
    /// accented, its named places kept.
    fn pseudo() -> Catalog {
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let mut catalog = Catalog::default();
        let Ok(file) = po::parse(TEMPLATE) else {
            return catalog;
        };
        for entry in file.entries {
            catalog.total += 1;
            catalog.done += 1;
            let msg = match &entry.plural {
                None => Msg::One(leak(pseudo::stretch(&entry.id))),
                Some(other) => Msg::Plural(Box::leak(Box::new([
                    leak(pseudo::stretch(&entry.id)),
                    leak(pseudo::stretch(other)),
                ]))),
            };
            catalog
                .entries
                .entry(leak(entry.ctx.unwrap_or_default()))
                .or_default()
                .insert(leak(entry.id), msg);
        }
        catalog
    }
}

/// The English template, which the pseudo-language and the tests read.
const TEMPLATE: &str = include_str!("../../locales/flumen.pot");

fn catalog(lang: Lang) -> &'static Catalog {
    CATALOGS[lang as usize].get_or_init(|| match lang {
        Lang::Pseudo => Catalog::pseudo(),
        lang => lang
            .source()
            .map(|text| Catalog::parse(lang, text))
            .unwrap_or_default(),
    })
}

/// `en` in the language in use: its translation, or `en` itself when the
/// language is English, the catalog has none, or `en` is not a text of the
/// template (a name the person gave, say). Cheap enough for every frame.
pub fn tr(en: &str) -> &str {
    trc("", en)
}

/// `tr` for a text whose English needs a context to tell two meanings
/// apart, as gettext's `msgctxt`.
pub fn trc<'a>(ctx: &str, en: &'a str) -> &'a str {
    let lang = current();
    if lang == Lang::En {
        return en;
    }
    match catalog(lang).get(ctx, en) {
        Some(Msg::One(text)) => text,
        _ => en,
    }
}

/// `value` with `places` digits after the language's decimal mark, as
/// "12.8" in English and "12,8" where the catalog's mark is a comma.
pub fn decimal(value: f64, places: usize) -> String {
    let text = format!("{value:.places$}");
    match trc("decimal mark", ".") {
        "." => text,
        mark => text.replacen('.', mark, 1),
    }
}

/// `tr` for a text a shared control is handed, which may be English, a
/// translation already, or a name the person gave: the translation when
/// the catalog has one, and the text itself otherwise, without copying it.
pub fn tr_shared(text: SharedString) -> SharedString {
    let lang = current();
    if lang == Lang::En {
        return text;
    }
    match catalog(lang).get("", &text) {
        Some(Msg::One(found)) => SharedString::new_static(found),
        _ => text,
    }
}

/// Marks a text in a const table for the catalog: it gives `en` back, and
/// the code translates it where it is shown, with `tr`.
pub const fn tx(en: &'static str) -> &'static str {
    en
}

/// `tx` with a context; shown with `trc(ctx, ..)`.
pub const fn txc(_ctx: &'static str, en: &'static str) -> &'static str {
    en
}

/// The plural pattern for `n`: `one` and `other` are the English forms,
/// and a language with other categories gets each from its catalog.
pub fn plural_pattern(ctx: &str, one: &'static str, other: &'static str, n: u64) -> &'static str {
    let lang = current();
    let english = || if n == 1 { one } else { other };
    if lang == Lang::En {
        return english();
    }
    match catalog(lang).get(ctx, one) {
        Some(Msg::Plural(forms)) => {
            let rule = if lang == Lang::Pseudo { Lang::En } else { lang };
            forms
                .get(plural::index(rule, n))
                .copied()
                .unwrap_or_else(english)
        }
        _ => english(),
    }
}

/// A count as `trn!` takes it: any whole number, its size only.
pub trait Count {
    fn count(self) -> u64;
}

macro_rules! count_unsigned {
    ($($t:ty),*) => {$(impl Count for $t { fn count(self) -> u64 { self as u64 } })*};
}
macro_rules! count_signed {
    ($($t:ty),*) => {$(impl Count for $t { fn count(self) -> u64 { self.unsigned_abs() as u64 } })*};
}
count_unsigned!(u8, u16, u32, u64, usize);
count_signed!(i8, i16, i32, i64, isize);

/// `pattern` with each `{name}` it holds replaced by the value given for
/// `name`. A place with no value, or braces around anything else, stays
/// as it is.
pub fn fill(pattern: &str, values: &[(&str, &dyn Display)]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_end = after.find('}');
        let value = name_end.and_then(|end| {
            let name = &after[..end];
            values
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (end, v))
        });
        match value {
            Some((end, value)) => {
                let _ = write!(out, "{value}");
                rest = &after[end + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The named places `{name}` a text holds, in order.
#[cfg(test)]
pub fn places(text: &str) -> Vec<&str> {
    let mut found = vec![];
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(end)
                if end > 0
                    && after[..end]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_') =>
            {
                found.push(&after[..end]);
                rest = &after[end + 1..];
            }
            _ => rest = after,
        }
    }
    found
}

/// A whole-sentence pattern in the language in use, with its named
/// places filled: `trf!("{title}. Click to rename", title = name)`.
macro_rules! trf {
    ($pattern:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::tr($pattern),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*],
        )
    };
}

/// `trf!` with a context: `trcf!("ctx", "pattern", name = value)`.
macro_rules! trcf {
    ($ctx:literal, $pattern:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::trc($ctx, $pattern),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*],
        )
    };
}

/// A pattern that depends on a count, in the plural form the language
/// needs: `trn!("{count} note", "{count} notes", n)`. `{count}` is the
/// number; other places are named after it, and a `count = ..` among them
/// writes the number another way, such as with its thousands marked.
macro_rules! trn {
    ($one:literal, $other:literal, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let count = $crate::i18n::Count::count($n);
        $crate::i18n::fill(
            $crate::i18n::plural_pattern("", $one, $other, count),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display),)*
                ("count", &count as &dyn ::std::fmt::Display)],
        )
    }};
}

/// `trn!` with a context: `trnc!("repeat unit", "Day", "Days", n)`.
macro_rules! trnc {
    ($ctx:literal, $one:literal, $other:literal, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let count = $crate::i18n::Count::count($n);
        $crate::i18n::fill(
            $crate::i18n::plural_pattern($ctx, $one, $other, count),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display),)*
                ("count", &count as &dyn ::std::fmt::Display)],
        )
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_fills_its_named_places_in_any_order() {
        let filled = fill("{b} then {a}, {a}", &[("a", &1), ("b", &"two")]);
        assert_eq!(filled, "two then 1, 1");
        assert_eq!(fill("{nope} {x", &[("a", &1)]), "{nope} {x");
        assert_eq!(places("{count} notes in {space}"), ["count", "space"]);
        assert_eq!(places("{ not a place } {}"), Vec::<&str>::new());
    }

    #[test]
    fn english_is_the_language_of_a_test() {
        assert_eq!(current(), Lang::En);
        assert_eq!(tr("Close tab"), "Close tab");
        assert_eq!(trn!("{count} note", "{count} notes", 1usize), "1 note");
        assert_eq!(trn!("{count} note", "{count} notes", 28usize), "28 notes");
        assert_eq!(trn!("{count} note", "{count} notes", 0usize), "0 notes");
    }

    #[test]
    fn the_picker_lists_a_language_from_the_threshold() {
        assert!(!listed_at(0.94));
        assert!(listed_at(LISTED_FROM));
        assert!(listed_at(1.0));
        assert_eq!(LISTED_FROM, 0.95);
    }

    #[test]
    fn arabic_is_ready_listed_and_picked_for_system() {
        assert!(Lang::Ar.ready());
        assert!(catalog(Lang::Ar).filled() >= LISTED_FROM);
        assert!(listed(Lang::Ar));
        assert!(choices().contains(&Choice::Lang(Lang::Ar)));
        assert_eq!(system_pick([Lang::Ar]), Lang::Ar);
        assert_eq!(system_pick([Lang::Ar, Lang::Fr]), Lang::Ar);
        assert_eq!(resolve(Choice::Lang(Lang::Ar)), Lang::Ar);
        for lang in Lang::ALL {
            assert!(lang.ready(), "{lang:?}");
        }
        assert!(listed(Lang::De));
        assert_eq!(system_pick([Lang::De, Lang::Fr]), Lang::De);
    }

    #[test]
    fn a_choice_reads_back_from_its_key() {
        assert_eq!(Choice::from_key("system"), Some(Choice::System));
        assert_eq!(
            Choice::from_key("zh-Hant"),
            Some(Choice::Lang(Lang::ZhHant))
        );
        assert_eq!(Choice::from_key("pt-br"), Some(Choice::Lang(Lang::PtBr)));
        assert_eq!(Choice::from_key("xx"), None);
        assert_eq!(
            Choice::read(Some(br#"{"language":"de"}"#)),
            Choice::Lang(Lang::De)
        );
        assert_eq!(Choice::read(Some(br#"{"toolbar":"dock"}"#)), Choice::System);
        assert_eq!(Choice::read(None), Choice::System);
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), Some(lang));
        }
    }

    #[test]
    fn an_empty_entry_falls_back_to_english() {
        let text = "msgid \"\"\nmsgstr \"\"\n\"Plural-Forms: nplurals=3; plural=0;\\n\"\n\n\
                    msgid \"Close tab\"\nmsgstr \"\"\n\n\
                    msgid \"Open\"\nmsgstr \"Otwórz\"\n\n\
                    msgid \"{count} note\"\nmsgid_plural \"{count} notes\"\n\
                    msgstr[0] \"{count} notatka\"\nmsgstr[1] \"\"\nmsgstr[2] \"{count} notatek\"\n";
        let catalog = Catalog::parse(Lang::Pl, text);
        assert!(catalog.get("", "Close tab").is_none());
        assert!(matches!(catalog.get("", "Open"), Some(Msg::One("Otwórz"))));
        assert!(catalog.get("", "{count} note").is_none());
        assert_eq!((catalog.done, catalog.total), (1, 3));
    }
}
