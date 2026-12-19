//! Note text uses the saved writing language, independently of GPUI's current language.
//! notes.tsv columns follow Labels, then 12 full and 12 short month names.
use super::{Call, Host};
use crate::i18n::Lang;
use std::sync::LazyLock;
pub(super) struct Labels {
    pub code: &'static str,
    pub plan: [&'static str; 3],
    pub research: [&'static str; 3],
    pub decision: [&'static str; 4],
    pub status: &'static str,
    pub accepted: &'static str,
    pub preferences: &'static str,
    pub kinds: [&'static str; 5],
    pub update: &'static str,
    pub share: &'static str,
    pub rules: [&'static str; 4],
    pub home: &'static str,
    pub language: &'static str,
    pub date: &'static str,
    pub months: [&'static str; 24],
}
static TABLE: LazyLock<Vec<Labels>> = LazyLock::new(|| {
    include_str!("notes.tsv")
        .lines()
        .map(|line| {
            let mut fields = line.split('\t');
            let mut next = || fields.next().expect("notes.tsv column");
            Labels {
                code: next(),
                plan: std::array::from_fn(|_| next()),
                research: std::array::from_fn(|_| next()),
                decision: std::array::from_fn(|_| next()),
                status: next(),
                accepted: next(),
                preferences: next(),
                kinds: std::array::from_fn(|_| next()),
                update: next(),
                share: next(),
                rules: std::array::from_fn(|_| next()),
                home: next(),
                language: next(),
                date: next(),
                months: std::array::from_fn(|_| next()),
            }
        })
        .collect()
});

pub(super) fn tag(value: &str) -> String {
    let value = value.trim();
    let lower = value.to_lowercase().replace('_', "-");
    match lower.as_str() {
        "português (brasil)" | "portuguese (brazil)" | "português brasileiro" => "pt-BR".into(),
        "português (portugal)" | "portuguese (portugal)" | "european portuguese" => "pt-PT".into(),
        "portuguese" | "português" => "pt".into(),
        "english (uk)" | "british english" => "en-GB".into(),
        "english (us)" | "american english" => "en-US".into(),
        "chinese" | "中文" => "zh".into(),
        _ => Lang::LISTED
            .into_iter()
            .find(|l| {
                [l.english_name(), l.code(), l.native_name()]
                    .iter()
                    .any(|name| name.to_lowercase() == lower)
            })
            .map(|l| l.code().to_owned())
            .unwrap_or_else(|| value.to_owned()),
    }
}
pub(super) fn labels(value: &str) -> &'static Labels {
    let tag = tag(value).to_ascii_lowercase();
    let base = tag.split('-').next().unwrap_or("");
    let key = match base {
        "zh" if ["hant", "tw", "hk", "mo"]
            .iter()
            .any(|part| tag.split('-').any(|s| s == *part)) =>
        {
            "zh-Hant"
        }
        "zh" => "zh-Hans",
        "pt" if tag == "pt-pt" => "pt-PT",
        "pt" => "pt-BR",
        _ => base,
    };
    TABLE
        .iter()
        .find(|row| row.code == key)
        .unwrap_or(&TABLE[0])
}
pub(super) fn status_heading(text: &str) -> bool {
    TABLE
        .iter()
        .any(|row| row.status.to_lowercase() == text.trim().to_lowercase())
}
pub(super) fn preferences_heading(text: &str) -> bool {
    TABLE
        .iter()
        .any(|row| row.preferences.to_lowercase() == text.trim().to_lowercase())
}
pub(super) fn field<'a>(lines: &'a [String], key: &str) -> Option<&'a str> {
    lines.iter().find_map(|line| {
        line.trim()
            .strip_prefix(key)?
            .strip_prefix('=')?
            .split(" · ")
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}
pub(super) fn language(lines: &[String]) -> &str {
    field(lines, "notes_language")
        .or_else(|| {
            lines
                .iter()
                .find_map(|line| line.strip_prefix("Write notes in ")?.split('.').next())
        })
        .unwrap_or("en")
}
pub(super) fn current(host: &mut impl Host, call: &Call) -> &'static Labels {
    if let Some(language) = call.language("default", "") {
        return labels(language);
    }
    host.lib(|lib| labels(language(&call.ai_context(lib).always)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_is_complete() {
        assert_eq!(TABLE.len(), Lang::LISTED.len() + 1);
        for lang in Lang::LISTED {
            assert_eq!(labels(lang.english_name()).code, lang.code());
            assert_eq!(labels(lang.native_name()).code, lang.code());
        }
        for row in include_str!("notes.tsv").lines() {
            assert_eq!(row.split('\t').count(), 52);
            assert!(row.split('\t').all(|cell| !cell.trim().is_empty()));
        }
        assert_eq!(tag("Português (Brasil)"), "pt-BR");
        assert_eq!(tag("Português (Portugal)"), "pt-PT");
        assert_eq!(labels("zh-TW").code, "zh-Hant");
    }
}
