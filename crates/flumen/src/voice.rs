//! Which voice speaks a reminder. A voice reads only the letters it knows
//! and is silent for the rest, with no error, so the letters of the
//! reminder's title pick the voice first and Flumen's language second. A
//! reminder no voice can read gets the chime instead.

use std::collections::HashSet;
use std::sync::Mutex;

use crate::i18n::Lang;

/// One voice the system can speak with.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Voice {
    /// What the system calls it, which the setting is saved as.
    pub id: String,
    /// Its name for people, such as "Microsoft Tolga".
    pub name: String,
    /// The language it speaks, as a tag such as `tr-TR`.
    pub tag: String,
    /// That language in its own words, such as "Türkçe (Türkiye)".
    pub language: String,
    /// Whether the system's own setting picks it.
    pub default: bool,
}

impl Voice {
    /// The language alone: `tr` of `tr-TR`.
    fn primary(&self) -> &str {
        self.tag.split(['-', '_']).next().unwrap_or_default()
    }

    fn speaks(&self, language: &str) -> bool {
        self.primary().eq_ignore_ascii_case(language)
    }

    /// Whether it says text in `script` at all. Every voice reads Latin
    /// letters, those of another language with an accent.
    fn reads(&self, script: Script) -> bool {
        let languages: &[&str] = match script {
            Script::Latin => return true,
            Script::Cyrillic => &["ru", "uk", "be", "bg", "kk", "mk", "sr"],
            Script::Arabic => &["ar", "fa", "ur"],
            Script::Devanagari => &["hi", "mr", "ne"],
            Script::Hangul => &["ko"],
            Script::Kana => &["ja"],
            Script::Han => &["zh", "ja"],
            Script::Greek => &["el"],
            Script::Hebrew => &["he"],
            Script::Thai => &["th"],
            Script::Other => &[],
        };
        languages.iter().any(|each| self.speaks(each))
    }
}

/// The letters a title is written in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Script {
    Latin,
    Cyrillic,
    Arabic,
    Devanagari,
    Hangul,
    Kana,
    Han,
    Greek,
    Hebrew,
    Thai,
    Other,
}

impl Script {
    /// The script of one letter, `None` for a digit, a sign or a space.
    fn of(c: char) -> Option<Script> {
        Some(match c {
            'a'..='z' | 'A'..='Z' => Script::Latin,
            // The multiplication and division signs sit among the letters.
            '\u{d7}' | '\u{f7}' => return None,
            '\u{c0}'..='\u{24f}' | '\u{1e00}'..='\u{1eff}' => Script::Latin,
            '\u{370}'..='\u{3ff}' | '\u{1f00}'..='\u{1fff}' => Script::Greek,
            '\u{400}'..='\u{52f}' => Script::Cyrillic,
            '\u{590}'..='\u{5ff}' => Script::Hebrew,
            '\u{600}'..='\u{6ff}'
            | '\u{750}'..='\u{77f}'
            | '\u{fb50}'..='\u{fdff}'
            | '\u{fe70}'..='\u{feff}' => Script::Arabic,
            '\u{900}'..='\u{97f}' => Script::Devanagari,
            '\u{e00}'..='\u{e7f}' => Script::Thai,
            '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}' => {
                Script::Hangul
            }
            '\u{3041}'..='\u{30ff}' | '\u{ff66}'..='\u{ff9f}' => Script::Kana,
            '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{323af}' => Script::Han,
            c if c.is_alphabetic() => Script::Other,
            _ => return None,
        })
    }

    /// The script that decides who can read `title`. A voice for another
    /// script reads Latin letters too, so one word in it decides, as in
    /// "Позвонить John". A lone Greek letter among Latin ones is a sign, as
    /// in "Δ of the pool", and doesn't.
    fn of_title(title: &str) -> Option<Script> {
        let mut latin = false;
        let mut other = None;
        let mut han = false;
        for script in title.chars().filter_map(Script::of) {
            match script {
                Script::Latin => latin = true,
                // Kana among Han makes it Japanese.
                Script::Han => han = true,
                script => other = other.or(Some(script)),
            }
        }
        match other {
            Some(Script::Greek | Script::Other) if latin || han => {}
            Some(script) => return Some(script),
            None => {}
        }
        match (han, latin) {
            (true, _) => Some(Script::Han),
            (false, true) => Some(Script::Latin),
            (false, false) => None,
        }
    }
}

/// The language `title` is most likely in: Flumen's, unless its letters
/// belong to another.
fn language_of(title: &str, script: Script, app: Lang) -> &'static str {
    let has = |letters: &str| {
        title
            .chars()
            .any(|c| c.to_lowercase().any(|c| letters.contains(c)))
    };
    let own = primary(app);
    match script {
        Script::Cyrillic if has("іїєґ") => "uk",
        Script::Cyrillic if has("ыэъё") => "ru",
        Script::Cyrillic if app == Lang::Uk => "uk",
        Script::Cyrillic => "ru",
        Script::Arabic => "ar",
        Script::Devanagari => "hi",
        Script::Hangul => "ko",
        Script::Kana => "ja",
        Script::Han if app == Lang::Ja => "ja",
        Script::Han => "zh",
        Script::Greek => "el",
        Script::Hebrew => "he",
        Script::Thai => "th",
        Script::Other => "",
        // Letters only one of Flumen's languages writes with. Those a
        // language shares with others, such as ö or é, say nothing.
        Script::Latin if title.contains(['ı', 'İ']) || has("ğş") => "tr",
        Script::Latin if has("łąęśźżń") => "pl",
        Script::Latin if vietnamese(title) => "vi",
        Script::Latin if has("ß") => "de",
        Script::Latin if has("ñ¿¡") => "es",
        Script::Latin if app != Lang::Vi && has("ãõ") => "pt",
        Script::Latin => own,
    }
}

/// Whether `title` holds a letter only Vietnamese has: ơ, ư, đ, or one
/// with a second mark.
fn vietnamese(title: &str) -> bool {
    title.chars().any(|c| {
        matches!(
            c,
            'ơ' | 'Ơ' | 'ư' | 'Ư' | 'đ' | 'Đ' | '\u{1ea0}'..='\u{1ef9}'
        )
    })
}

/// The language of `lang`'s tag alone, which voices are matched by.
fn primary(lang: Lang) -> &'static str {
    let code = lang.code();
    match lang {
        Lang::Pseudo => "en",
        _ => code.split('-').next().unwrap_or(code),
    }
}

/// The regions of a language Flumen writes in one way only.
fn regions(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::PtBr => &["pt-BR"],
        Lang::ZhHans => &["zh-CN", "zh-SG"],
        Lang::ZhHant => &["zh-TW", "zh-HK", "zh-MO"],
        _ => &[],
    }
}

/// The voice for a reminder of the task `title`, with Flumen in `app`: the
/// `chosen` one when it can read the title, else one for the title's
/// language, else for Latin letters any. `None` when none can read it.
pub fn pick<'a>(
    voices: &'a [Voice],
    title: &str,
    app: Lang,
    chosen: Option<&str>,
) -> Option<&'a Voice> {
    // A title of digits and signs alone is read as Flumen's language is.
    let own = || Script::of_title(app.native_name()).unwrap_or(Script::Latin);
    let script = Script::of_title(title).unwrap_or_else(own);
    if let Some(voice) = chosen.and_then(|id| voices.iter().find(|each| each.id == id))
        && voice.reads(script)
    {
        return Some(voice);
    }
    let found = best(voices, language_of(title, script, app), app);
    match script {
        // Any voice reads it: with an accent, which beats the chime.
        Script::Latin => found
            .or_else(|| voices.iter().find(|each| each.default))
            .or(voices.first()),
        _ => found,
    }
}

/// The best voice for `language`: one of Flumen's region, then the
/// system's default, then the first.
fn best<'a>(voices: &'a [Voice], language: &str, app: Lang) -> Option<&'a Voice> {
    let score = |voice: &Voice| {
        let region = regions(app)
            .iter()
            .any(|each| each.eq_ignore_ascii_case(&voice.tag));
        (region, voice.default)
    };
    let mut found: Option<&Voice> = None;
    for voice in voices.iter().filter(|each| each.speaks(language)) {
        if found.is_none_or(|before| score(voice) > score(before)) {
            found = Some(voice);
        }
    }
    found
}

/// Whether one of `voices` speaks Flumen's language.
pub fn speaks_app(voices: &[Voice], app: Lang) -> bool {
    best(voices, primary(app), app).is_some()
}

/// The Voice setting: a voice's id, or `None` to pick one for each
/// reminder.
static CHOSEN: Mutex<Option<String>> = Mutex::new(None);

pub fn chosen() -> Option<String> {
    CHOSEN.lock().map(|id| id.clone()).unwrap_or_default()
}

/// Reads the setting from `appearance.json`'s text. It is saved there and
/// not with the notes, as another PC has other voices.
pub fn load(text: Option<&[u8]>) {
    let saved = text
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
        .and_then(|value| Some(value.get("voice")?.as_str()?.to_owned()))
        .filter(|id| !id.is_empty());
    if let Ok(mut chosen) = CHOSEN.lock() {
        *chosen = saved;
    }
}

pub fn choose(id: Option<String>) {
    crate::theme::save_setting("voice", id.as_deref().unwrap_or_default());
    if let Ok(mut chosen) = CHOSEN.lock() {
        *chosen = id;
    }
}

/// `text` for the life of the app, as a menu's rows hold theirs. Each
/// different text is kept once, and a PC has few voices.
pub fn kept(text: String) -> &'static str {
    static KEPT: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let Ok(mut kept) = KEPT.lock() else { return "" };
    let kept = kept.get_or_insert_default();
    match kept.get(text.as_str()) {
        Some(before) => before,
        None => {
            let text: &'static str = Box::leak(text.into_boxed_str());
            kept.insert(text);
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(name: &str, tag: &str) -> Voice {
        Voice {
            id: name.to_lowercase(),
            name: name.into(),
            tag: tag.into(),
            language: tag.into(),
            default: false,
        }
    }

    /// One voice for each language Windows has one for among Flumen's.
    fn all() -> Vec<Voice> {
        let mut voices: Vec<Voice> = [
            ("Zira", "en-US"),
            ("Helena", "es-ES"),
            ("Tolga", "tr-TR"),
            ("Heami", "ko-KR"),
            ("Huihui", "zh-CN"),
            ("Yating", "zh-TW"),
            ("Haruka", "ja-JP"),
            ("Helia", "pt-PT"),
            ("Maria", "pt-BR"),
            ("Hedda", "de-DE"),
            ("Julie", "fr-FR"),
            ("Paulina", "pl-PL"),
            ("Irina", "ru-RU"),
            ("Hoda", "ar-EG"),
            ("Elsa", "it-IT"),
            ("Frank", "nl-NL"),
            ("Kalpana", "hi-IN"),
            ("Andika", "id-ID"),
            ("An", "vi-VN"),
        ]
        .map(|(name, tag)| voice(name, tag))
        .into();
        voices[0].default = true;
        voices
    }

    fn picked(voices: &[Voice], title: &str, app: Lang) -> Option<String> {
        pick(voices, title, app, None).map(|voice| voice.name.clone())
    }

    #[test]
    fn every_language_gets_a_voice_of_its_own() {
        let voices = all();
        for (app, title, name) in [
            (Lang::En, "Call the bank", "Zira"),
            (Lang::Es, "Llamar al banco", "Helena"),
            (Lang::Tr, "Toplanti", "Tolga"),
            (Lang::Ko, "은행에 전화", "Heami"),
            (Lang::ZhHans, "给银行打电话", "Huihui"),
            (Lang::ZhHant, "打電話給銀行", "Yating"),
            (Lang::Ja, "銀行に電話", "Haruka"),
            (Lang::Ja, "会議", "Haruka"),
            (Lang::PtBr, "Ligar para o banco", "Maria"),
            (Lang::De, "Bank anrufen", "Hedda"),
            (Lang::Fr, "Appeler la banque", "Julie"),
            (Lang::Pl, "Zadzwoń do banku", "Paulina"),
            (Lang::Ru, "Позвонить в банк", "Irina"),
            (Lang::Ar, "اتصل بالبنك", "Hoda"),
            (Lang::It, "Chiamare la banca", "Elsa"),
            (Lang::Nl, "Bank bellen", "Frank"),
            (Lang::Hi, "बैंक को फ़ोन करें", "Kalpana"),
            (Lang::Id, "Telepon bank", "Andika"),
            (Lang::Vi, "Gọi ngân hàng", "An"),
        ] {
            assert_eq!(
                picked(&voices, title, app).as_deref(),
                Some(name),
                "{app:?}"
            );
        }
        // Windows has no Ukrainian voice, and a Russian one isn't put in
        // its place unasked.
        assert_eq!(picked(&voices, "Подзвонити в банк", Lang::Uk), None);
        assert_eq!(
            pick(&voices, "Подзвонити", Lang::Uk, Some("irina")).map(|v| v.name.as_str()),
            Some("Irina")
        );
    }

    #[test]
    fn a_titles_letters_come_before_flumens_language() {
        let voices = all();
        for (title, name) in [
            ("Bankayı ara", "Tolga"),
            ("ÇÖP GÜNÜ İÇİN HAZIRLAN", "Tolga"),
            ("Zapłać rachunek", "Paulina"),
            ("Straße fegen", "Hedda"),
            ("Mañana", "Helena"),
            ("Reunião", "Helia"),
            ("Đi chợ", "An"),
            ("Позвонить John", "Irina"),
            ("電話する", "Haruka"),
            ("买 milk", "Huihui"),
            ("Café", "Zira"),
            ("Δ of the pool", "Zira"),
            ("10:30", "Zira"),
            ("", "Zira"),
        ] {
            assert_eq!(
                picked(&voices, title, Lang::En).as_deref(),
                Some(name),
                "{title}"
            );
        }
        // Letters Flumen's own language has too leave it to that one.
        assert_eq!(
            picked(&voices, "sẽ làm tã", Lang::Vi).as_deref(),
            Some("An")
        );
        // A voice for other letters reads Latin ones too.
        assert_eq!(picked(&voices, "John", Lang::Ru).as_deref(), Some("Irina"));
        assert_eq!(picked(&voices, "10:30", Lang::Ru).as_deref(), Some("Irina"));
    }

    #[test]
    fn letters_no_voice_reads_get_none() {
        let voices = vec![voice("Zira", "en-US"), voice("Haruka", "ja-JP")];
        for title in [
            "Позвонить",
            "اتصل",
            "은행",
            "बैंक",
            "银行",
            "Τράπεζα",
            "ბანკი",
        ] {
            assert_eq!(picked(&voices, title, Lang::En), None, "{title}");
        }
        assert_eq!(picked(&voices, "10:30", Lang::Ru), None);
        assert_eq!(
            picked(&voices, "Bankayı ara", Lang::Tr).as_deref(),
            Some("Zira")
        );
        assert_eq!(picked(&[], "Call", Lang::En), None);
    }

    #[test]
    fn the_chosen_voice_speaks_unless_it_would_be_silent() {
        let voices = all();
        let name = |title, id| pick(&voices, title, Lang::En, Some(id)).map(|v| v.name.as_str());
        assert_eq!(name("Call the bank", "tolga"), Some("Tolga"));
        assert_eq!(name("Позвонить", "tolga"), Some("Irina"));
        // One that was removed from Windows.
        assert_eq!(name("Call the bank", "gone"), Some("Zira"));
    }

    #[test]
    fn the_systems_default_voice_wins_within_its_language() {
        let mut voices = vec![
            voice("Ayumi", "ja-JP"),
            voice("Haruka", "ja-JP"),
            voice("Yating", "zh-TW"),
            voice("Huihui", "zh-CN"),
        ];
        voices[1].default = true;
        assert_eq!(
            picked(&voices, "電話する", Lang::En).as_deref(),
            Some("Haruka")
        );
        voices[1].default = false;
        voices[2].default = true;
        assert_eq!(
            picked(&voices, "银行", Lang::ZhHans).as_deref(),
            Some("Huihui")
        );
        assert!(speaks_app(&voices, Lang::Ja) && !speaks_app(&voices, Lang::Tr));
    }

    #[test]
    fn a_text_is_kept_once() {
        let first = kept("settings-voice-0".into());
        assert!(std::ptr::eq(first, kept("settings-voice-0".into())));
    }
}
