//! The system's display language, for Settings' "System" choice.

use super::Lang;

/// The person's preferred display languages that the app has a catalog for,
/// most preferred first.
pub fn preferred() -> Vec<Lang> {
    tags().iter().filter_map(|tag| matching(tag)).collect()
}

/// The person's preferred display languages as BCP 47 tags, such as
/// `de-DE` or `zh-Hant-TW`, most preferred first.
#[cfg(windows)]
fn tags() -> Vec<String> {
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    use windows::core::PWSTR;
    let mut count = 0u32;
    let mut len = 0u32;
    // SAFETY: the first call only measures; the second writes `len` units
    // into a buffer of that size.
    unsafe {
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut len).is_err() {
            return vec![];
        }
        let mut buffer = vec![0u16; len as usize];
        if GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut len,
        )
        .is_err()
        {
            return vec![];
        }
        buffer
            .split(|unit| *unit == 0)
            .filter(|tag| !tag.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }
}

/// The list in System Settings, with the language picked there for Flumen
/// alone, if any, at its top.
#[cfg(target_os = "macos")]
fn tags() -> Vec<String> {
    objc2_foundation::NSLocale::preferredLanguages()
        .iter()
        .map(|tag| tag.to_string())
        .collect()
}

/// The app's language for a BCP 47 tag, regional variants mapped to the
/// one the app has: Traditional Chinese for Taiwan, Hong Kong and Macao,
/// Simplified for other Chinese, Brazilian Portuguese for any Portuguese.
pub fn matching(tag: &str) -> Option<Lang> {
    let tag = tag.replace('_', "-").to_ascii_lowercase();
    let mut parts = tag.split('-');
    let language = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    Some(match language {
        "en" => Lang::En,
        "es" => Lang::Es,
        "tr" => Lang::Tr,
        "ko" => Lang::Ko,
        "zh" => {
            let traditional = rest
                .iter()
                .any(|part| matches!(*part, "hant" | "tw" | "hk" | "mo"))
                && !rest.contains(&"hans");
            if traditional {
                Lang::ZhHant
            } else {
                Lang::ZhHans
            }
        }
        "ja" => Lang::Ja,
        "pt" => Lang::PtBr,
        "de" => Lang::De,
        "fr" => Lang::Fr,
        "pl" => Lang::Pl,
        "ru" => Lang::Ru,
        "uk" => Lang::Uk,
        "ar" => Lang::Ar,
        "it" => Lang::It,
        "nl" => Lang::Nl,
        "hi" => Lang::Hi,
        "id" | "in" => Lang::Id,
        "vi" => Lang::Vi,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regional_variants_map_to_the_apps_languages() {
        let cases = [
            ("en-US", Some(Lang::En)),
            ("en-GB", Some(Lang::En)),
            ("es-MX", Some(Lang::Es)),
            ("es-419", Some(Lang::Es)),
            ("pt-PT", Some(Lang::PtBr)),
            ("pt-BR", Some(Lang::PtBr)),
            ("zh-CN", Some(Lang::ZhHans)),
            ("zh-SG", Some(Lang::ZhHans)),
            ("zh-Hans-HK", Some(Lang::ZhHans)),
            ("zh-TW", Some(Lang::ZhHant)),
            ("zh-HK", Some(Lang::ZhHant)),
            ("zh-MO", Some(Lang::ZhHant)),
            ("zh-Hant-TW", Some(Lang::ZhHant)),
            ("zh_TW", Some(Lang::ZhHant)),
            ("de-AT", Some(Lang::De)),
            ("fr-CA", Some(Lang::Fr)),
            ("nl-BE", Some(Lang::Nl)),
            ("ar-SA", Some(Lang::Ar)),
            ("hi-IN", Some(Lang::Hi)),
            ("id-ID", Some(Lang::Id)),
            ("uk-UA", Some(Lang::Uk)),
            ("sv-SE", None),
            ("", None),
        ];
        for (tag, lang) in cases {
            assert_eq!(matching(tag), lang, "{tag}");
        }
    }
}
