//! How the Tasks page names days, and the date menu's month.

use focus_model::{Day, Weekday};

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

fn weekday_name(day: Day) -> &'static str {
    match day.weekday() {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

pub fn month_name(month: u32) -> &'static str {
    MONTHS[month as usize - 1]
}

/// A due date as its chip shows it: near days by name, the rest as a short
/// date, with the year only when it isn't this year's.
pub fn chip(due: Day, today: Day) -> String {
    let (year, month, day) = due.civil();
    match due.days() - today.days() {
        -1 => "Yesterday".into(),
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        2..=6 => weekday_name(due).into(),
        _ if year == today.civil().0 => format!("{day} {}", &month_name(month)[..3]),
        _ => format!("{day} {} {year}", &month_name(month)[..3]),
    }
}

/// A day as its weekday, date, and month, such as "Mon 9 Nov".
pub fn short(day: Day) -> String {
    let (_, month, date) = day.civil();
    format!(
        "{} {date} {}",
        &weekday_name(day)[..3],
        &month_name(month)[..3]
    )
}

/// Upcoming's heading over a day's tasks.
pub fn heading(day: Day, today: Day) -> String {
    let (year, month, date) = day.civil();
    if day == today.plus(1) {
        return "Tomorrow".into();
    }
    let named = format!("{} {date} {}", weekday_name(day), month_name(month));
    if year == today.civil().0 {
        named
    } else {
        format!("{named} {year}")
    }
}

/// The Focus history's heading over a day's sessions.
pub fn past_heading(day: Day, today: Day) -> String {
    match day.days() - today.days() {
        0 => "Today".into(),
        -1 => "Yesterday".into(),
        _ => heading(day, today),
    }
}

/// A past moment as the Linked panel and the capture menu say it: its day
/// and its time on the 24-hour clock, such as "Today 14:05".
pub fn moment(day: Day, hour: u16, minute: u16, today: Day) -> String {
    format!("{} {hour:02}:{minute:02}", past_heading(day, today))
}

/// The Monday after `today`, a week on when today is a Monday.
pub fn next_monday(today: Day) -> Day {
    let after = (1..=7)
        .map(|n| today.plus(n))
        .find(|day| day.weekday() == Weekday::Monday);
    after.unwrap_or(today.plus(7))
}

/// The weeks of a month, Monday first, with `None` for the days of the
/// months either side.
pub fn month_weeks(year: i32, month: u32) -> Vec<[Option<Day>; 7]> {
    let Some(first) = Day::from_civil(year, month, 1) else {
        return vec![];
    };
    let lead = (0..7)
        .find(|n| first.plus(-n).weekday() == Weekday::Monday)
        .unwrap_or(0);
    let mut weeks = vec![];
    let mut start = first.plus(-lead);
    while start.civil().1 == month || start < first {
        let mut week = [None; 7];
        for (n, slot) in week.iter_mut().enumerate() {
            let day = start.plus(n as i32);
            *slot = (day.civil().1 == month).then_some(day);
        }
        weeks.push(week);
        start = start.plus(7);
    }
    weeks
}

/// The month before or after, as a year and a month.
pub fn step_month((year, month): (i32, u32), by: i32) -> (i32, u32) {
    let index = year * 12 + month as i32 - 1 + by;
    (index.div_euclid(12), index.rem_euclid(12) as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::from_civil(y, m, d).unwrap()
    }

    #[test]
    fn chips_name_near_days_and_date_the_rest() {
        let today = day(2026, 11, 9);
        let chips: Vec<String> = [
            day(2026, 11, 8),
            today,
            day(2026, 11, 10),
            day(2026, 11, 11),
            day(2026, 11, 15),
            day(2026, 11, 16),
            day(2026, 10, 30),
            day(2027, 1, 4),
        ]
        .into_iter()
        .map(|due| chip(due, today))
        .collect();
        assert_eq!(
            chips,
            vec![
                "Yesterday",
                "Today",
                "Tomorrow",
                "Wednesday",
                "Sunday",
                "16 Nov",
                "30 Oct",
                "4 Jan 2027"
            ]
        );
        assert_eq!(short(day(2026, 11, 9)), "Mon 9 Nov");
    }

    #[test]
    fn headings_say_tomorrow_then_the_weekday_and_date() {
        let today = day(2026, 11, 9);
        let headings: Vec<String> = [day(2026, 11, 10), day(2026, 11, 12), day(2027, 2, 1)]
            .into_iter()
            .map(|d| heading(d, today))
            .collect();
        assert_eq!(
            headings,
            vec!["Tomorrow", "Thursday 12 November", "Monday 1 February 2027"]
        );
    }

    #[test]
    fn past_headings_say_today_and_yesterday_then_the_weekday_and_date() {
        let today = day(2026, 11, 9);
        let headings: Vec<String> = [
            day(2026, 11, 9),
            day(2026, 11, 8),
            day(2026, 11, 4),
            day(2025, 12, 31),
        ]
        .into_iter()
        .map(|d| past_heading(d, today))
        .collect();
        assert_eq!(
            headings,
            vec![
                "Today",
                "Yesterday",
                "Wednesday 4 November",
                "Wednesday 31 December 2025"
            ]
        );
    }

    #[test]
    fn next_monday_is_never_today() {
        let mondays: Vec<(i32, u32, u32)> =
            [day(2026, 11, 9), day(2026, 11, 10), day(2026, 11, 15)]
                .into_iter()
                .map(|d| next_monday(d).civil())
                .collect();
        assert_eq!(
            mondays,
            vec![(2026, 11, 16), (2026, 11, 16), (2026, 11, 16)]
        );
    }

    #[test]
    fn a_month_fills_its_weeks_from_monday() {
        let days = |weeks: Vec<[Option<Day>; 7]>| -> Vec<Vec<u32>> {
            weeks
                .iter()
                .map(|w| w.iter().map(|d| d.map_or(0, |d| d.civil().2)).collect())
                .collect()
        };
        assert_eq!(
            days(month_weeks(2026, 11)),
            vec![
                vec![0, 0, 0, 0, 0, 0, 1],
                vec![2, 3, 4, 5, 6, 7, 8],
                vec![9, 10, 11, 12, 13, 14, 15],
                vec![16, 17, 18, 19, 20, 21, 22],
                vec![23, 24, 25, 26, 27, 28, 29],
                vec![30, 0, 0, 0, 0, 0, 0],
            ]
        );
        assert_eq!(
            days(month_weeks(2021, 2)),
            vec![
                vec![1, 2, 3, 4, 5, 6, 7],
                vec![8, 9, 10, 11, 12, 13, 14],
                vec![15, 16, 17, 18, 19, 20, 21],
                vec![22, 23, 24, 25, 26, 27, 28],
            ]
        );
        assert_eq!(step_month((2026, 12), 1), (2027, 1));
        assert_eq!(step_month((2026, 1), -1), (2025, 12));
        assert_eq!(step_month((2026, 11), -1), (2026, 10));
    }
}
