//! The user's date format, as a Log line or an Always line shows it, so
//! the tools write today's date the way the user does: `2026-11-27`,
//! `27 Nov 2026`, `Nov 27, 2026`, `27.11.2026`, or `27/11/2026`.

use flumen_model::Day;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// How a date is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum DateForm {
    /// `2026-11-27`.
    #[default]
    Iso,
    /// `27 Nov 2026`, or `27 November 2026` when `long`.
    DayMonth { long: bool },
    /// `Nov 27, 2026`, or `November 27, 2026` when `long`.
    MonthDay { long: bool },
    /// `27.11.2026`.
    Dotted,
    /// `27/11/2026`.
    Slashed,
    /// `11/27/2026`.
    SlashedMonthFirst,
}

impl DateForm {
    /// `day` written this way.
    pub fn write(self, day: Day) -> String {
        let (y, m, d) = day.civil();
        let month = MONTHS[(m as usize).clamp(1, 12) - 1];
        let short = &month[..3];
        match self {
            DateForm::Iso => format!("{y:04}-{m:02}-{d:02}"),
            DateForm::DayMonth { long } => format!("{d} {} {y}", if long { month } else { short }),
            DateForm::MonthDay { long } => format!("{} {d}, {y}", if long { month } else { short }),
            DateForm::Dotted => format!("{d:02}.{m:02}.{y}"),
            DateForm::Slashed => format!("{d:02}/{m:02}/{y}"),
            DateForm::SlashedMonthFirst => format!("{m:02}/{d:02}/{y}"),
        }
    }
}

/// The date `text` starts with, as its form and how many bytes it takes.
/// `None` when it starts with no date in a form Flumen knows, and when it
/// starts with a slashed date whose day and month could swap, as
/// `11/05/2026`: its form then comes from other dates, so a Log looks at
/// its older lines, then at the Always line.
pub(super) fn leading_date(text: &str) -> Option<(DateForm, usize)> {
    let (form, used, unsure) = read_date(text)?;
    (!unsure).then_some((form, used))
}

/// The date `text` starts with, its form, how many bytes it takes, and
/// whether it is a slashed date that reads both ways, day first and month
/// first, in which case the form says day first.
fn read_date(text: &str) -> Option<(DateForm, usize, bool)> {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let first = digits(text);
    // 2026-11-27
    if first == 4 && text[4..].starts_with('-') {
        let rest = &text[5..];
        let m = digits(rest);
        if (1..=2).contains(&m) && rest[m..].starts_with('-') {
            let d = digits(&rest[m + 1..]);
            if (1..=2).contains(&d) {
                return Some((DateForm::Iso, 5 + m + 1 + d, false));
            }
        }
        return None;
    }
    // 27.11.2026, 27/11/2026, 11/27/2026, 27 Nov 2026
    if (1..=2).contains(&first) {
        let sep = text[first..].chars().next()?;
        if sep == '.' || sep == '/' {
            let rest = &text[first + 1..];
            let m = digits(rest);
            if (1..=2).contains(&m) && rest[m..].starts_with(sep) && digits(&rest[m + 1..]) == 4 {
                let a: u32 = text[..first].parse().ok()?;
                let b: u32 = rest[..m].parse().ok()?;
                let form = match (sep, a <= 12 && b > 12) {
                    ('.', _) => DateForm::Dotted,
                    (_, true) => DateForm::SlashedMonthFirst,
                    _ => DateForm::Slashed,
                };
                let unsure = sep == '/' && a <= 12 && b <= 12;
                return Some((form, first + 1 + m + 1 + 4, unsure));
            }
            return None;
        }
        if sep == ' ' {
            let rest = &text[first + 1..];
            let (long, word) = month_word(rest)?;
            let after = &rest[word..];
            if after.starts_with(' ') && digits(&after[1..]) == 4 {
                return Some((DateForm::DayMonth { long }, first + 1 + word + 5, false));
            }
        }
        return None;
    }
    // Nov 27, 2026
    let (long, word) = month_word(text)?;
    let rest = text[word..].strip_prefix(' ')?;
    let d = digits(rest);
    if (1..=2).contains(&d) {
        let after = rest[d..]
            .strip_prefix(", ")
            .or_else(|| rest[d..].strip_prefix(' '))?;
        if digits(after) == 4 {
            let used = text.len() - after.len() + 4;
            return Some((DateForm::MonthDay { long }, used, false));
        }
    }
    None
}

/// The month name `text` starts with, ignoring case: whether it is the
/// whole name, and how many bytes it takes. Three letters, or the whole
/// name; `Sept` counts as short.
fn month_word(text: &str) -> Option<(bool, usize)> {
    let word: String = text.chars().take_while(char::is_ascii_alphabetic).collect();
    let lower = word.to_ascii_lowercase();
    let month = MONTHS
        .iter()
        .find(|m| lower.len() >= 3 && m.to_ascii_lowercase().starts_with(&lower))?;
    let long = lower.len() == month.len() && lower.len() > 3;
    let fits = long || lower.len() == 3 || lower == "sept";
    fits.then_some((long, word.len()))
}

/// The form an Always line such as "Write dates like 27 Nov 2026." asks
/// for.
pub(super) fn form_in_preferences<'a>(
    lines: impl IntoIterator<Item = &'a str>,
) -> Option<DateForm> {
    lines.into_iter().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        let at = lower.find("dates like")?;
        let after = line[at + "dates like".len()..].trim_start();
        let after = after.trim_start_matches(['"', '\'', '`', '“']);
        if let Some(form) = pattern_form(after) {
            return Some(form);
        }
        let (form, _, unsure) = read_date(after)?;
        // `11/05/2026` reads both ways: month first only when the line
        // says so, as "US style" or "month first".
        Some(match unsure && says_month_first(&lower) {
            true => DateForm::SlashedMonthFirst,
            false => form,
        })
    })
}

/// The form a pattern such as `DD.MM.YYYY` or `MM/DD/YYYY` names.
fn pattern_form(text: &str) -> Option<DateForm> {
    let word: String = text
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || matches!(c, '-' | '.' | '/'))
        .collect();
    match word.trim_end_matches('.').to_ascii_lowercase().as_str() {
        "yyyy-mm-dd" => Some(DateForm::Iso),
        "dd.mm.yyyy" => Some(DateForm::Dotted),
        "dd/mm/yyyy" => Some(DateForm::Slashed),
        "mm/dd/yyyy" => Some(DateForm::SlashedMonthFirst),
        _ => None,
    }
}

/// Whether a line says its slashed dates put the month first.
fn says_month_first(lower: &str) -> bool {
    [
        "month first",
        "month-first",
        "mm/dd",
        "us style",
        "us-style",
        "(us)",
        "american",
    ]
    .iter()
    .any(|cue| lower.contains(cue))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_reads_back_and_writes_today() {
        let day = Day::from_civil(2026, 11, 7).unwrap();
        for (text, form, written) in [
            ("2026-11-27: Saved.", DateForm::Iso, "2026-11-07"),
            (
                "27 Nov 2026: Saved.",
                DateForm::DayMonth { long: false },
                "7 Nov 2026",
            ),
            (
                "27 November 2026 - Saved.",
                DateForm::DayMonth { long: true },
                "7 November 2026",
            ),
            (
                "Nov 27, 2026: Saved.",
                DateForm::MonthDay { long: false },
                "Nov 7, 2026",
            ),
            (
                "November 27, 2026: Saved.",
                DateForm::MonthDay { long: true },
                "November 7, 2026",
            ),
            ("27.11.2026: Saved.", DateForm::Dotted, "07.11.2026"),
            ("27/11/2026: Saved.", DateForm::Slashed, "07/11/2026"),
            (
                "11/27/2026: Saved.",
                DateForm::SlashedMonthFirst,
                "11/07/2026",
            ),
        ] {
            let (got, used) = leading_date(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(got, form, "{text}");
            assert!(
                text[used..].starts_with([':', ' ']),
                "{text}: {}",
                &text[used..]
            );
            assert_eq!(form.write(day), written, "{text}");
        }
        for text in [
            "Saved the plan",
            "2026 was good",
            "3D printing",
            "May I",
            "12 apples",
            "Q3 2026",
        ] {
            assert_eq!(leading_date(text), None, "{text}");
        }
    }

    #[test]
    fn an_always_line_gives_the_form() {
        let lines = [
            "Use PowerShell.",
            "Write dates like 27 Nov 2026. (2026-11-27, Flumen setup)",
        ];
        assert_eq!(
            form_in_preferences(lines),
            Some(DateForm::DayMonth { long: false })
        );
        assert_eq!(
            form_in_preferences(["Write dates like \"27.11.2026\"."]),
            Some(DateForm::Dotted)
        );
        assert_eq!(
            form_in_preferences(["Write dates like 2026-11-27."]),
            Some(DateForm::Iso)
        );
        assert_eq!(form_in_preferences(["Be brief."]), None);
    }

    #[test]
    fn a_slashed_date_that_reads_both_ways_decides_nothing_by_itself() {
        // Day 11 of May, or November 5: the Log's older lines decide.
        assert_eq!(leading_date("11/05/2026: Shipped."), None);
        assert_eq!(leading_date("05/05/2026: Shipped."), None);
        assert_eq!(
            leading_date("11/20/2026: Started.").map(|(form, _)| form),
            Some(DateForm::SlashedMonthFirst)
        );
        assert_eq!(
            leading_date("20/11/2026: Started.").map(|(form, _)| form),
            Some(DateForm::Slashed)
        );
        // Dots are day first wherever they are used.
        assert_eq!(
            leading_date("11.05.2026: Shipped.").map(|(form, _)| form),
            Some(DateForm::Dotted)
        );
        // An Always line decides: day first, unless it says month first.
        for (line, form) in [
            ("Write dates like 11/05/2026.", DateForm::Slashed),
            (
                "Write dates like 11/05/2026, US style.",
                DateForm::SlashedMonthFirst,
            ),
            (
                "Write dates like 05/11/2026 (month first).",
                DateForm::SlashedMonthFirst,
            ),
            ("Write dates like MM/DD/YYYY.", DateForm::SlashedMonthFirst),
            ("Write dates like DD/MM/YYYY.", DateForm::Slashed),
            ("Write dates like dd.mm.yyyy.", DateForm::Dotted),
            ("Write dates like YYYY-MM-DD.", DateForm::Iso),
            // A date that only reads one way wins over the words.
            (
                "Write dates like 27/11/2026, not US style.",
                DateForm::Slashed,
            ),
        ] {
            assert_eq!(form_in_preferences([line]), Some(form), "{line}");
        }
    }
}
