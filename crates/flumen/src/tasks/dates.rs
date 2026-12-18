//! How the Tasks page names days, and the date menu's month.

use flumen_model::{Day, MonthDay, Repeat, RepeatFrom, Unit, Weekday, Weekdays};

use crate::i18n::{tr, trc, txc};

/// The months' names, in English; `month_name` shows them in the language
/// in use.
const MONTHS: [&str; 12] = [
    txc("month", "January"),
    txc("month", "February"),
    txc("month", "March"),
    txc("month", "April"),
    txc("month", "May"),
    txc("month", "June"),
    txc("month", "July"),
    txc("month", "August"),
    txc("month", "September"),
    txc("month", "October"),
    txc("month", "November"),
    txc("month", "December"),
];

/// The months' names standing alone, as the date menu heads its month:
/// some languages write a month another way inside a date.
const MONTHS_ALONE: [&str; 12] = [
    txc("month alone", "January"),
    txc("month alone", "February"),
    txc("month alone", "March"),
    txc("month alone", "April"),
    txc("month alone", "May"),
    txc("month alone", "June"),
    txc("month alone", "July"),
    txc("month alone", "August"),
    txc("month alone", "September"),
    txc("month alone", "October"),
    txc("month alone", "November"),
    txc("month alone", "December"),
];

/// The months' short names, as a due chip shows them.
const SHORT_MONTHS: [&str; 12] = [
    txc("short month", "Jan"),
    txc("short month", "Feb"),
    txc("short month", "Mar"),
    txc("short month", "Apr"),
    txc("short month", "May"),
    txc("short month", "Jun"),
    txc("short month", "Jul"),
    txc("short month", "Aug"),
    txc("short month", "Sep"),
    txc("short month", "Oct"),
    txc("short month", "Nov"),
    txc("short month", "Dec"),
];

fn weekday_name(day: Day) -> &'static str {
    weekday_label(day.weekday())
}

pub fn weekday_label(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => trc("weekday", "Monday"),
        Weekday::Tuesday => trc("weekday", "Tuesday"),
        Weekday::Wednesday => trc("weekday", "Wednesday"),
        Weekday::Thursday => trc("weekday", "Thursday"),
        Weekday::Friday => trc("weekday", "Friday"),
        Weekday::Saturday => trc("weekday", "Saturday"),
        Weekday::Sunday => trc("weekday", "Sunday"),
    }
}

/// A weekday's full name where it fills a place inside a sentence, as
/// "Every week on Monday": many languages write it in lower case there.
pub fn weekday_in_sentence(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => trc("weekday inside a sentence", "Monday"),
        Weekday::Tuesday => trc("weekday inside a sentence", "Tuesday"),
        Weekday::Wednesday => trc("weekday inside a sentence", "Wednesday"),
        Weekday::Thursday => trc("weekday inside a sentence", "Thursday"),
        Weekday::Friday => trc("weekday inside a sentence", "Friday"),
        Weekday::Saturday => trc("weekday inside a sentence", "Saturday"),
        Weekday::Sunday => trc("weekday inside a sentence", "Sunday"),
    }
}

/// A weekday's short name, as "Mon".
pub fn weekday_short(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => trc("short weekday", "Mon"),
        Weekday::Tuesday => trc("short weekday", "Tue"),
        Weekday::Wednesday => trc("short weekday", "Wed"),
        Weekday::Thursday => trc("short weekday", "Thu"),
        Weekday::Friday => trc("short weekday", "Fri"),
        Weekday::Saturday => trc("short weekday", "Sat"),
        Weekday::Sunday => trc("short weekday", "Sun"),
    }
}

/// The weekdays' two-letter names, Monday first, as the date menu's
/// month and the repeat's days head their columns.
pub const WEEKDAY_INITIALS: [&str; 7] = [
    txc("weekday initial", "Mo"),
    txc("weekday initial", "Tu"),
    txc("weekday initial", "We"),
    txc("weekday initial", "Th"),
    txc("weekday initial", "Fr"),
    txc("weekday initial", "Sa"),
    txc("weekday initial", "Su"),
];

/// A weekday's two-letter name, Monday's at 0.
pub fn weekday_initial(index: usize) -> &'static str {
    trc("weekday initial", WEEKDAY_INITIALS[index % 7])
}

/// A month's full name inside a date, as in "3 March".
pub fn month_name(month: u32) -> &'static str {
    trc("month", MONTHS[month as usize - 1])
}

/// A month's full name standing alone or heading something, as "March"
/// over the date menu's month.
pub fn month_alone(month: u32) -> &'static str {
    trc("month alone", MONTHS_ALONE[month as usize - 1])
}

/// A month's short name, as "Nov".
pub fn short_month(month: u32) -> &'static str {
    trc("short month", SHORT_MONTHS[month as usize - 1])
}

/// A day of the month as it is said, such as "1st" or "22nd". The first
/// has its own entry, as some languages write it apart from the 21st and
/// the 31st.
pub fn ordinal(date: u32) -> String {
    match (date % 10, date % 100) {
        _ if date == 1 => trcf!("ordinal day: the first", "{day}st", day = date),
        (_, 11..=13) => trcf!("ordinal day", "{day}th", day = date),
        (1, _) => trcf!("ordinal day", "{day}st", day = date),
        (2, _) => trcf!("ordinal day", "{day}nd", day = date),
        (3, _) => trcf!("ordinal day", "{day}rd", day = date),
        _ => trcf!("ordinal day", "{day}th", day = date),
    }
}

/// A day and a month, as "29 February".
pub fn day_month(day: u32, month: u32) -> String {
    trcf!(
        "date: day and month",
        "{day} {month}",
        day = day,
        month = month_name(month)
    )
}

/// A month and its year, as the date menu heads its month: "November
/// 2026".
pub fn month_year(month: u32, year: i32) -> String {
    trcf!(
        "date: month and year",
        "{month} {year}",
        month = month_alone(month),
        year = year
    )
}

/// The weekdays a weekly repeat is on: one in full, more by their short
/// names in a list.
fn weekday_list(days: Weekdays) -> String {
    let all: Vec<Weekday> = days.iter().collect();
    match all[..] {
        [one] => weekday_in_sentence(one).to_owned(),
        _ => all
            .into_iter()
            .map(weekday_short)
            .collect::<Vec<_>>()
            .join(trc("list separator", ", ")),
    }
}

/// How a task repeats, in words.
pub fn repeat_summary(repeat: Repeat) -> String {
    let rule = repeat.rule();
    let n = rule.every();
    let once = n == 1;
    let text = match rule.unit() {
        Unit::Days if once => tr("Every day").to_owned(),
        Unit::Days => trn!("Every {count} day", "Every {count} days", n),
        Unit::Weeks(Weekdays::WORK) if once => tr("Every weekday").to_owned(),
        Unit::Weeks(days) if once => trf!("Every week on {days}", days = weekday_list(days)),
        Unit::Weeks(days) => trn!(
            "Every {count} week on {days}",
            "Every {count} weeks on {days}",
            n,
            days = weekday_list(days)
        ),
        Unit::Months(MonthDay::On(date)) if once => {
            trf!("Every month on the {day}", day = ordinal(u32::from(date)))
        }
        Unit::Months(MonthDay::On(date)) => trn!(
            "Every {count} month on the {day}",
            "Every {count} months on the {day}",
            n,
            day = ordinal(u32::from(date))
        ),
        Unit::Months(MonthDay::Last) if once => tr("Every month on the last day").to_owned(),
        Unit::Months(MonthDay::Last) => trn!(
            "Every {count} month on the last day",
            "Every {count} months on the last day",
            n
        ),
        Unit::Years { month, day } if once => trf!(
            "Every year on {date}",
            date = day_month(u32::from(day), u32::from(month))
        ),
        Unit::Years { month, day } => trn!(
            "Every {count} year on {date}",
            "Every {count} years on {date}",
            n,
            date = day_month(u32::from(day), u32::from(month))
        ),
    };
    match repeat.from() {
        RepeatFrom::Due => text,
        RepeatFrom::Finish => trf!("{repeat}, from when you finish", repeat = text),
    }
}

/// A due date as its chip shows it: near days by name, the rest as a short
/// date, with the year only when it isn't this year's.
pub fn chip(due: Day, today: Day) -> String {
    let (year, month, day) = due.civil();
    match due.days() - today.days() {
        -1 => tr("Yesterday").into(),
        0 => tr("Today").into(),
        1 => tr("Tomorrow").into(),
        2..=6 => weekday_name(due).into(),
        _ if year == today.civil().0 => trcf!(
            "date: day and short month",
            "{day} {month}",
            day = day,
            month = short_month(month)
        ),
        _ => trcf!(
            "date: day, short month and year",
            "{day} {month} {year}",
            day = day,
            month = short_month(month),
            year = year
        ),
    }
}

/// `chip`'s day where it fills a place inside a sentence, as in "Due
/// today": the near days and the weekdays take their sentence entries,
/// which many languages write in lower case. English reads as `chip`.
pub fn chip_in_sentence(due: Day, today: Day) -> String {
    match due.days() - today.days() {
        -1 => trc("inside a sentence", "Yesterday").into(),
        0 => trc("inside a sentence", "Today").into(),
        1 => trc("inside a sentence", "Tomorrow").into(),
        2..=6 => weekday_in_sentence(due.weekday()).into(),
        _ => chip(due, today),
    }
}

/// A day as its weekday, date, and month, such as "Mon 9 Nov".
pub fn short(day: Day) -> String {
    let (_, month, date) = day.civil();
    trcf!(
        "date: short weekday, day and short month",
        "{weekday} {day} {month}",
        weekday = weekday_short(day.weekday()),
        day = date,
        month = short_month(month)
    )
}

/// Upcoming's heading over a day's tasks.
pub fn heading(day: Day, today: Day) -> String {
    let (year, month, date) = day.civil();
    if day == today.plus(1) {
        return tr("Tomorrow").into();
    }
    if year == today.civil().0 {
        trcf!(
            "date: weekday, day and month",
            "{weekday} {day} {month}",
            weekday = weekday_name(day),
            day = date,
            month = month_name(month)
        )
    } else {
        trcf!(
            "date: weekday, day, month and year",
            "{weekday} {day} {month} {year}",
            weekday = weekday_name(day),
            day = date,
            month = month_name(month),
            year = year
        )
    }
}

/// The Focus history's heading over a day's sessions.
pub fn past_heading(day: Day, today: Day) -> String {
    match day.days() - today.days() {
        0 => tr("Today").into(),
        -1 => tr("Yesterday").into(),
        _ => heading(day, today),
    }
}

/// A past moment as the Linked panel and the capture menu say it: its day
/// and its time on the 24-hour clock, such as "Today 14:05".
pub fn moment(day: Day, hour: u16, minute: u16, today: Day) -> String {
    trcf!(
        "date: day and time",
        "{day} {time}",
        day = past_heading(day, today),
        time = format!("{hour:02}:{minute:02}")
    )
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

/// The time worked beside a task's estimate: "25 of 40 min", or "1h 5m of
/// 2h" once the estimate reaches an hour.
pub fn estimate_progress(estimate: flumen_model::Estimate, worked_ms: i64) -> String {
    let worked = u32::try_from(worked_ms.max(0) / 60_000).unwrap_or(u32::MAX);
    if estimate.minutes() < 60 {
        trf!(
            "{worked} of {total} min",
            worked = worked,
            total = estimate.minutes()
        )
    } else {
        trf!(
            "{worked} of {total}",
            worked = hours_and_minutes(worked),
            total = hours_and_minutes(estimate.minutes())
        )
    }
}

/// A length of time in short units: 45m, 2h, 1h 15m.
fn hours_and_minutes(total: u32) -> String {
    match (total / 60, total % 60) {
        (0, minutes) => trf!("{minutes}m", minutes = minutes),
        (hours, 0) => trf!("{hours}h", hours = hours),
        (hours, minutes) => trf!("{hours}h {minutes}m", hours = hours, minutes = minutes),
    }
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
