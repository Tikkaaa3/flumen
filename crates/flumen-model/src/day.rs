/// A calendar date with no time zone, as days since 1970-01-01. The app
/// works out today's local date and passes it in, since the model never
/// reads a clock or a time zone.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Day(i32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ];

    /// Monday is 0 and Sunday is 6.
    pub const fn index(self) -> usize {
        self as usize
    }
}

impl Day {
    pub const fn from_days(days: i32) -> Day {
        Day(days)
    }

    pub const fn days(self) -> i32 {
        self.0
    }

    /// The proleptic Gregorian date. `None` for a month or day that doesn't
    /// exist, such as 30 February, or a date too far out for an `i32`.
    pub fn from_civil(year: i32, month: u32, day: u32) -> Option<Day> {
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return None;
        }
        // Howard Hinnant's days_from_civil, with March as the first month so
        // the leap day ends the year.
        let y = i64::from(year) - i64::from(month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (i64::from(month) + 9) % 12;
        let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        i32::try_from(era * 146_097 + doe - 719_468).ok().map(Day)
    }

    /// The year, month (1 to 12), and day of the month (1 to 31).
    pub fn civil(self) -> (i32, u32, u32) {
        let z = i64::from(self.0) + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = (mp + 2) % 12 + 1;
        let year = yoe + era * 400 + i64::from(month <= 2);
        (year as i32, month as u32, day as u32)
    }

    pub fn weekday(self) -> Weekday {
        // 1970-01-01 was a Thursday.
        Weekday::ALL[(i64::from(self.0) + 3).rem_euclid(7) as usize]
    }

    /// `days` later, or earlier when negative. Saturates at the ends of the
    /// range rather than wrapping.
    pub fn plus(self, days: i32) -> Day {
        Day(self.0.saturating_add(days))
    }
}

pub(crate) fn days_in_month(year: i32, month: u32) -> u32 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_round_trip_through_days() {
        let cases = [
            ((1970, 1, 1), 0),
            ((1969, 12, 31), -1),
            ((2000, 2, 29), 11_016),
            ((2000, 3, 1), 11_017),
            ((2026, 11, 9), 20_766),
            ((1900, 3, 1), -25_508),
            ((1600, 2, 29), -135_081),
        ];
        for ((y, m, d), days) in cases {
            assert_eq!(
                Day::from_civil(y, m, d),
                Some(Day::from_days(days)),
                "{y}-{m}-{d} is day {days}"
            );
            assert_eq!(Day::from_days(days).civil(), (y, m, d), "day {days}");
        }
    }

    #[test]
    fn every_day_of_four_centuries_round_trips_in_order() {
        let first = Day::from_civil(1800, 1, 1).unwrap();
        let mut previous = first.civil();
        for n in 1..146_097 {
            let day = first.plus(n);
            let (y, m, d) = day.civil();
            assert_eq!(Day::from_civil(y, m, d), Some(day), "{y}-{m}-{d}");
            assert!((y, m, d) > previous, "{y}-{m}-{d} follows {previous:?}");
            previous = (y, m, d);
        }
        assert_eq!(previous, (2199, 12, 31), "the last day of 2199");
    }

    #[test]
    fn days_that_dont_exist_are_refused() {
        for (y, m, d) in [
            (2026, 2, 29),
            (1900, 2, 29),
            (2026, 4, 31),
            (2026, 13, 1),
            (2026, 0, 1),
            (2026, 1, 0),
        ] {
            assert_eq!(Day::from_civil(y, m, d), None, "{y}-{m}-{d}");
        }
        assert_eq!(
            Day::from_civil(2024, 2, 29).map(Day::days),
            Some(19_782),
            "a real leap day"
        );
    }

    #[test]
    fn weekdays_follow_the_calendar() {
        assert_eq!(Day::from_days(0).weekday(), Weekday::Thursday);
        assert_eq!(Day::from_days(-1).weekday(), Weekday::Wednesday);
        assert_eq!(
            Day::from_civil(2026, 11, 9).unwrap().weekday(),
            Weekday::Monday
        );
        assert_eq!(
            Day::from_civil(2026, 11, 15).unwrap().weekday(),
            Weekday::Sunday
        );
    }
}
