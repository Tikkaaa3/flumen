//! How the Tasks page names days, and the date menu's month.

use flumen_model::{Day, MonthDay, Repeat, RepeatFrom, Unit, Weekday, Weekdays};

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
    weekday_label(day.weekday())
}

pub fn weekday_label(day: Weekday) -> &'static str {
    match day {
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

/// A day of the month as it is said, such as "1st" or "22nd".
pub fn ordinal(date: u32) -> String {
    let suffix = match (date % 10, date % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{date}{suffix}")
}

/// "Every week" or "Every 2 weeks".
fn every(n: u16, unit: &str) -> String {
    match n {
        1 => format!("Every {unit}"),
        n => format!("Every {n} {unit}s"),
    }
}

/// How a task repeats, in words.
pub fn repeat_summary(repeat: Repeat) -> String {
    let rule = repeat.rule();
    let n = rule.every();
    let text = match rule.unit() {
        Unit::Days => every(n, "day"),
        Unit::Weeks(Weekdays::WORK) if n == 1 => "Every weekday".into(),
        Unit::Weeks(days) => {
            let names: Vec<&str> = days.iter().map(|day| &weekday_label(day)[..3]).collect();
            let names = match names[..] {
                [_] => days.iter().map(weekday_label).collect::<Vec<_>>().join(""),
                _ => names.join(", "),
            };
            format!("{} on {names}", every(n, "week"))
        }
        Unit::Months(MonthDay::On(date)) => {
            format!("{} on the {}", every(n, "month"), ordinal(u32::from(date)))
        }
        Unit::Months(MonthDay::Last) => format!("{} on the last day", every(n, "month")),
        Unit::Years { month, day } => {
            format!(
                "{} on {day} {}",
                every(n, "year"),
                month_name(u32::from(month))
            )
        }
    };
    match repeat.from() {
        RepeatFrom::Due => text,
        RepeatFrom::Finish => format!("{text}, from when you finish"),
    }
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
    fn ordinals_end_as_they_are_said() {
        let said: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 30, 31]
            .into_iter()
            .map(ordinal)
            .collect();
        assert_eq!(
            said,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "23rd", "30th",
                "31st"
            ]
        );
    }

    #[test]
    fn a_repeat_is_summed_up_in_words() {
        use flumen_model::Rule;
        let say =
            |every, unit, from| repeat_summary(Repeat::new(Rule::new(every, unit).unwrap(), from));
        let due = RepeatFrom::Due;
        assert_eq!(say(1, Unit::Days, due), "Every day");
        assert_eq!(
            say(3, Unit::Days, RepeatFrom::Finish),
            "Every 3 days, from when you finish"
        );
        assert_eq!(say(1, Unit::Weeks(Weekdays::WORK), due), "Every weekday");
        assert_eq!(
            say(1, Unit::Weeks(Weekdays::of(Weekday::Monday)), due),
            "Every week on Monday"
        );
        let two = Weekdays::of(Weekday::Monday).with(Weekday::Friday);
        assert_eq!(say(2, Unit::Weeks(two), due), "Every 2 weeks on Mon, Fri");
        assert_eq!(
            say(1, Unit::Months(MonthDay::On(31)), due),
            "Every month on the 31st"
        );
        assert_eq!(
            say(2, Unit::Months(MonthDay::Last), due),
            "Every 2 months on the last day"
        );
        assert_eq!(
            say(1, Unit::Years { month: 2, day: 29 }, due),
            "Every year on 29 February"
        );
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
