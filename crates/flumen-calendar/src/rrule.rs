//! RFC 5545 repeat rules as other calendars write them: the dates a rule
//! lands on, from its first date. Times of day stay with the event, so a
//! rule here only picks days.

use flumen_model::{Day, Weekday};

/// How often a rule's periods come.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// When a rule stops, as the rule says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Until {
    /// A date, for an all-day event.
    Date(Day),
    /// A UTC time in milliseconds.
    Utc(i64),
    /// A local time with no zone, in the event's own zone: day and second.
    Local(Day, u32),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RRule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<Until>,
    /// Days of the week, each with its place in the month or year: 0 for
    /// every one, 1 for the first, -1 for the last.
    pub by_day: Vec<(i8, Weekday)>,
    pub by_month_day: Vec<i8>,
    pub by_month: Vec<u8>,
    pub by_year_day: Vec<i16>,
    pub by_set_pos: Vec<i32>,
    pub week_start: Weekday,
}

/// More periods than this with no date means the rule picks none.
const MOST_EMPTY_PERIODS: u32 = 2000;
/// The most periods one call looks at, so a hostile rule can't hold up
/// the thread that shows it.
const MOST_PERIODS: u32 = 50_000;
/// The largest `INTERVAL` read. A rule with a larger one is refused, and
/// its event shows once.
pub const MOST_INTERVAL: u32 = 10_000;
/// The furthest year a rule reaches, either way, well inside the days an
/// `i32` holds.
const MOST_YEAR: i64 = 1_000_000;

/// The day `days` after 1970-01-01, if a `Day` holds it.
fn day_at(days: i64) -> Option<Day> {
    i32::try_from(days).ok().map(Day::from_days)
}

fn weekday_from(key: &str) -> Option<Weekday> {
    Some(match key {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn list<T: std::str::FromStr>(text: &str) -> Option<Vec<T>> {
    text.split(',')
        .map(|part| part.trim().parse().ok())
        .collect()
}

/// Reads a date or a date-time as an UNTIL value.
fn until_from(text: &str) -> Option<Until> {
    let date = |t: &str| -> Option<Day> {
        if t.len() != 8 || !t.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Day::from_civil(
            t[..4].parse().ok()?,
            t[4..6].parse().ok()?,
            t[6..8].parse().ok()?,
        )
    };
    match text.split_once('T') {
        None => date(text).map(Until::Date),
        Some((d, rest)) => {
            let day = date(d)?;
            let (clock, utc) = match rest.strip_suffix('Z') {
                Some(clock) => (clock, true),
                None => (rest, false),
            };
            if clock.len() < 6 || !clock[..6].bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let secs = clock[..2].parse::<u32>().ok()? * 3600
                + clock[2..4].parse::<u32>().ok()? * 60
                + clock[4..6].parse::<u32>().ok()?.min(59);
            Some(if utc {
                Until::Utc(i64::from(day.days()) * 86_400_000 + i64::from(secs) * 1000)
            } else {
                Until::Local(day, secs)
            })
        }
    }
}

impl RRule {
    /// Reads `FREQ=...;...`, with or without `RRULE:` in front. `None` for a
    /// rule that repeats more often than daily or can't be read, so the
    /// event shows once rather than on dates it doesn't fall on.
    pub fn parse(text: &str) -> Option<RRule> {
        let text = text.trim();
        let text = text
            .strip_prefix("RRULE:")
            .or_else(|| text.strip_prefix("rrule:"))
            .unwrap_or(text);
        let mut rule = RRule {
            freq: Freq::Daily,
            interval: 1,
            count: None,
            until: None,
            by_day: vec![],
            by_month_day: vec![],
            by_month: vec![],
            by_year_day: vec![],
            by_set_pos: vec![],
            week_start: Weekday::Monday,
        };
        let mut freq = None;
        for part in text.split(';').filter(|p| !p.is_empty()) {
            let (key, value) = part.split_once('=')?;
            let value = value.trim();
            match key.trim().to_ascii_uppercase().as_str() {
                "FREQ" => {
                    freq = Some(match value.to_ascii_uppercase().as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        _ => return None,
                    })
                }
                "INTERVAL" => {
                    rule.interval = value
                        .parse()
                        .ok()
                        .filter(|n| (1..=MOST_INTERVAL).contains(n))?
                }
                "COUNT" => rule.count = Some(value.parse().ok()?),
                "UNTIL" => rule.until = Some(until_from(value)?),
                "BYDAY" => {
                    for day in value.split(',') {
                        let day = day.trim().to_ascii_uppercase();
                        // The split below is by bytes, which only lands on
                        // a character in ASCII, and a valid BYDAY is ASCII.
                        if !day.is_ascii() {
                            return None;
                        }
                        let (place, name) = day.split_at(day.len().checked_sub(2)?);
                        let place: i8 = match place {
                            "" | "+" => 0,
                            _ => place.trim_start_matches('+').parse().ok()?,
                        };
                        rule.by_day.push((place, weekday_from(name)?));
                    }
                }
                "BYMONTHDAY" => rule.by_month_day = list(value)?,
                "BYMONTH" => rule.by_month = list(value)?,
                "BYYEARDAY" => rule.by_year_day = list(value)?,
                "BYSETPOS" => rule.by_set_pos = list(value)?,
                "WKST" => rule.week_start = weekday_from(&value.to_ascii_uppercase())?,
                // A rule that picks hours, minutes, or seconds repeats
                // within a day, which Flumen doesn't show.
                "BYHOUR" | "BYMINUTE" | "BYSECOND" => {}
                "BYWEEKNO" => return None,
                _ => {}
            }
        }
        rule.freq = freq?;
        Some(rule)
    }

    /// The days of the period `k` periods after the one holding `start`,
    /// in order, before `BYSETPOS`. `None` once the period is further out
    /// than a rule reaches.
    fn period(&self, start: Day, k: i64) -> Option<Vec<Day>> {
        let (sy, sm, sd) = start.civil();
        let step = k.checked_mul(i64::from(self.interval))?;
        let year_ok = |year: i64| (-MOST_YEAR..=MOST_YEAR).contains(&year);
        let mut days = match self.freq {
            Freq::Daily => {
                let day = day_at(i64::from(start.days()).checked_add(step)?)?;
                if !year_ok(i64::from(day.civil().0)) {
                    return None;
                }
                vec![day]
            }
            Freq::Weekly => {
                let offset = ((start.weekday().index() + 7 - self.week_start.index()) % 7) as i64;
                let week = (i64::from(start.days()) - offset).checked_add(step.checked_mul(7)?)?;
                let first = day_at(week)?;
                if !year_ok(i64::from(first.civil().0)) {
                    return None;
                }
                let mut days: Vec<Day> = if self.by_day.is_empty() {
                    vec![first.plus(offset as i32)]
                } else {
                    (0..7)
                        .map(|n| first.plus(n))
                        .filter(|d| self.by_day.iter().any(|(_, w)| *w == d.weekday()))
                        .collect()
                };
                days.sort();
                days
            }
            Freq::Monthly => {
                let months = (i64::from(sy) * 12 + i64::from(sm) - 1).checked_add(step)?;
                let year = months.div_euclid(12);
                if !year_ok(year) {
                    return None;
                }
                let month = (months.rem_euclid(12) + 1) as u32;
                self.month_days(year as i32, month, sd, true)
            }
            Freq::Yearly => {
                let year = i64::from(sy).checked_add(step)?;
                if !year_ok(year) {
                    return None;
                }
                self.year_days(year as i32, sm, sd)
            }
        };
        if !self.by_month.is_empty() && self.freq != Freq::Yearly {
            days.retain(|d| self.by_month.contains(&(d.civil().1 as u8)));
        }
        if self.freq == Freq::Daily {
            if !self.by_month_day.is_empty() {
                days.retain(|d| {
                    let (y, m, dd) = d.civil();
                    self.month_day_matches(y, m, dd)
                });
            }
            if !self.by_day.is_empty() {
                days.retain(|d| self.by_day.iter().any(|(_, w)| *w == d.weekday()));
            }
        }
        if self.freq == Freq::Weekly && !self.by_month_day.is_empty() {
            days.retain(|d| {
                let (y, m, dd) = d.civil();
                self.month_day_matches(y, m, dd)
            });
        }
        Some(self.set_pos(days))
    }

    fn month_day_matches(&self, year: i32, month: u32, day: u32) -> bool {
        let len = days_in_month(year, month) as i32;
        self.by_month_day.iter().any(|n| {
            let n = i32::from(*n);
            (n > 0 && n == day as i32) || (n < 0 && len + n + 1 == day as i32)
        })
    }

    /// The days a rule picks in one month. `own_day` is the first date's
    /// day of the month, which a rule that names no day keeps.
    fn month_days(&self, year: i32, month: u32, own_day: u32, use_by_day: bool) -> Vec<Day> {
        let len = days_in_month(year, month);
        let mut picked: Vec<u32> = vec![];
        let by_day = use_by_day && !self.by_day.is_empty();
        if !self.by_month_day.is_empty() {
            for n in &self.by_month_day {
                let n = i32::from(*n);
                let day = if n > 0 { n } else { len as i32 + n + 1 };
                if (1..=len as i32).contains(&day) {
                    picked.push(day as u32);
                }
            }
            if by_day {
                let weekdays = self.weekdays_in(year, month, 1, len);
                picked.retain(|d| weekdays.contains(d));
            }
        } else if by_day {
            picked = self.weekdays_in(year, month, 1, len);
        } else if own_day <= len {
            picked.push(own_day);
        }
        picked.sort_unstable();
        picked.dedup();
        picked
            .into_iter()
            .filter_map(|d| Day::from_civil(year, month, d))
            .collect()
    }

    /// The days of the month from `first` to `last` that `BYDAY` picks,
    /// counting each place within that span.
    fn weekdays_in(&self, year: i32, month: u32, first: u32, last: u32) -> Vec<u32> {
        let mut out = vec![];
        for (place, weekday) in &self.by_day {
            let all: Vec<u32> = (first..=last)
                .filter(|d| {
                    Day::from_civil(year, month, *d).is_some_and(|day| day.weekday() == *weekday)
                })
                .collect();
            match *place {
                0 => out.extend(all),
                n if n > 0 => out.extend(all.get(n as usize - 1)),
                n => out.extend(
                    all.len()
                        .checked_sub(n.unsigned_abs() as usize)
                        .map(|i| all[i]),
                ),
            }
        }
        out
    }

    fn year_days(&self, year: i32, own_month: u32, own_day: u32) -> Vec<Day> {
        let mut days = vec![];
        if !self.by_year_day.is_empty() {
            let first = Day::from_civil(year, 1, 1);
            let next = Day::from_civil(year + 1, 1, 1);
            if let (Some(first), Some(next)) = (first, next) {
                let len = next.days() - first.days();
                for n in &self.by_year_day {
                    let n = i32::from(*n);
                    let at = if n > 0 { n - 1 } else { len + n };
                    if (0..len).contains(&at) {
                        days.push(first.plus(at));
                    }
                }
            }
        } else if !self.by_month.is_empty() {
            for month in &self.by_month {
                let month = u32::from(*month);
                if (1..=12).contains(&month) {
                    days.extend(self.month_days(year, month, own_day, true));
                }
            }
        } else if !self.by_month_day.is_empty() {
            for month in 1..=12 {
                days.extend(self.month_days(year, month, own_day, true));
            }
        } else if !self.by_day.is_empty() {
            // Each place counts within the year.
            let (Some(first), Some(next)) =
                (Day::from_civil(year, 1, 1), Day::from_civil(year + 1, 1, 1))
            else {
                return days;
            };
            for (place, weekday) in &self.by_day {
                let all: Vec<Day> = (first.days()..next.days())
                    .map(Day::from_days)
                    .filter(|d| d.weekday() == *weekday)
                    .collect();
                match *place {
                    0 => days.extend(all),
                    n if n > 0 => days.extend(all.get(n as usize - 1)),
                    n => days.extend(
                        all.len()
                            .checked_sub(n.unsigned_abs() as usize)
                            .map(|i| all[i]),
                    ),
                }
            }
        } else if let Some(day) = Day::from_civil(year, own_month, own_day) {
            days.push(day);
        }
        days.sort();
        days.dedup();
        days
    }

    fn set_pos(&self, days: Vec<Day>) -> Vec<Day> {
        if self.by_set_pos.is_empty() || days.is_empty() {
            return days;
        }
        let len = days.len() as i32;
        let mut picked: Vec<Day> = self
            .by_set_pos
            .iter()
            .filter_map(|n| {
                let at = if *n > 0 { n - 1 } else { len + n };
                (0..len).contains(&at).then(|| days[at as usize])
            })
            .collect();
        picked.sort();
        picked.dedup();
        picked
    }

    /// How many periods to skip so the first one looked at ends shortly
    /// before `from`.
    fn skip_to(&self, start: Day, from: Day) -> i64 {
        if from <= start {
            return 0;
        }
        let gap = i64::from(from.days() - start.days());
        let interval = i64::from(self.interval);
        let periods = match self.freq {
            Freq::Daily => gap / interval,
            Freq::Weekly => gap / (7 * interval),
            Freq::Monthly => gap / (31 * interval),
            Freq::Yearly => gap / (366 * interval),
        };
        (periods - 1).max(0)
    }

    /// For a rule with a count: from the second period on, how many
    /// periods in a row always hold the same number of days, and that
    /// number. `None` when it varies, such as for the 31st of each month;
    /// such a rule is walked from its start.
    fn cycle(&self, start: Day) -> Option<(i64, u64)> {
        if !self.by_set_pos.is_empty() || !self.by_month.is_empty() {
            return None;
        }
        let weekdays = || {
            let mut named: Vec<usize> = self.by_day.iter().map(|(_, w)| w.index()).collect();
            named.sort_unstable();
            named.dedup();
            named.len() as u64
        };
        let every_place = self.by_day.iter().all(|(place, _)| *place == 0);
        let no_month_day = self.by_month_day.is_empty();
        let (_, month, day) = start.civil();
        match self.freq {
            Freq::Daily | Freq::Weekly if no_month_day && self.by_day.is_empty() => Some((1, 1)),
            // Seven days in a row hold each weekday once. An interval of
            // whole weeks always lands on the first date's weekday.
            Freq::Daily if no_month_day && every_place => {
                if self.interval.is_multiple_of(7) {
                    let own = self.by_day.iter().any(|(_, w)| *w == start.weekday());
                    Some((1, u64::from(own)))
                } else {
                    Some((7, weekdays()))
                }
            }
            Freq::Weekly if no_month_day => Some((1, weekdays())),
            Freq::Monthly if self.by_day.is_empty() && no_month_day && day <= 28 => Some((1, 1)),
            Freq::Yearly
                if self.by_day.is_empty()
                    && no_month_day
                    && self.by_year_day.is_empty()
                    && (month, day) != (2, 29) =>
            {
                Some((1, 1))
            }
            _ => None,
        }
    }

    /// The days from `start`, the first date, which is always the first,
    /// up to `to`, that the rule picks and `before_until` keeps. Days before
    /// `from` are left out but still count towards `COUNT`. It looks at
    /// most `MOST_PERIODS` periods, so a rule that would need more to reach
    /// `from` shows nothing there.
    pub fn days(
        &self,
        start: Day,
        from: Day,
        to: Day,
        before_until: impl Fn(Day) -> bool,
    ) -> Vec<Day> {
        self.days_within(start, from, to, before_until, MOST_PERIODS)
    }

    /// `days`, looking at no more than `most` periods.
    pub fn days_within(
        &self,
        start: Day,
        from: Day,
        to: Day,
        before_until: impl Fn(Day) -> bool,
        most: u32,
    ) -> Vec<Day> {
        let mut out = vec![];
        let mut emitted = 0u64;
        let full = |emitted: u64| self.count.is_some_and(|count| emitted >= u64::from(count));
        if start >= from && start <= to && before_until(start) {
            out.push(start);
        }
        emitted += 1;
        if full(emitted) || !before_until(start) {
            return out;
        }
        let mut empty = 0;
        let mut k = 0;
        let skip = self.skip_to(start, from);
        if self.count.is_none() {
            k = skip;
        } else if skip > 1
            && let Some((length, each)) = self.cycle(start)
        {
            // Count the skipped periods' days rather than walk them: the
            // first period's after the start, then whole runs of `length`.
            let Some(first) = self.period(start, 0) else {
                return out;
            };
            let runs = (skip - 1) / length;
            emitted += first.iter().filter(|d| **d > start).count() as u64;
            emitted = emitted.saturating_add((runs as u64).saturating_mul(each));
            if full(emitted) {
                return out;
            }
            k = 1 + runs * length;
        }
        for _ in 0..most {
            let Some(days) = self.period(start, k) else {
                return out;
            };
            k += 1;
            if days.is_empty() {
                empty += 1;
                if empty > MOST_EMPTY_PERIODS {
                    return out;
                }
                continue;
            }
            empty = 0;
            for day in days {
                if day <= start {
                    continue;
                }
                if day > to || !before_until(day) {
                    return out;
                }
                emitted += 1;
                if day >= from {
                    out.push(day);
                }
                if full(emitted) {
                    return out;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Day {
        Day::from_civil(y, m, day).unwrap()
    }

    fn days(rule: &str, start: Day, to: Day) -> Vec<(i32, u32, u32)> {
        RRule::parse(rule)
            .unwrap()
            .days(start, start, to, |_| true)
            .into_iter()
            .map(Day::civil)
            .collect()
    }

    #[test]
    fn weekly_rules_pick_their_days_in_each_week() {
        assert_eq!(
            days(
                "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=4",
                d(2026, 11, 16),
                d(2027, 1, 1)
            ),
            vec![
                (2026, 11, 16),
                (2026, 11, 18),
                (2026, 11, 23),
                (2026, 11, 25)
            ]
        );
        assert_eq!(
            days("FREQ=WEEKLY;INTERVAL=2", d(2026, 11, 20), d(2026, 12, 31)),
            vec![(2026, 11, 20), (2026, 12, 4), (2026, 12, 18)]
        );
    }

    #[test]
    fn monthly_rules_take_ordinals_negative_days_and_set_positions() {
        assert_eq!(
            days(
                "FREQ=MONTHLY;BYDAY=-1FR;COUNT=3",
                d(2026, 11, 27),
                d(2027, 6, 1)
            ),
            vec![(2026, 11, 27), (2026, 12, 25), (2027, 1, 29)]
        );
        assert_eq!(
            days(
                "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3",
                d(2027, 1, 31),
                d(2027, 6, 1)
            ),
            vec![(2027, 1, 31), (2027, 2, 28), (2027, 3, 31)]
        );
        // The last weekday of the month, as Outlook writes it.
        assert_eq!(
            days(
                "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=2",
                d(2026, 11, 30),
                d(2027, 6, 1)
            ),
            vec![(2026, 11, 30), (2026, 12, 31)]
        );
        // The 31st skips the months without one.
        assert_eq!(
            days("FREQ=MONTHLY;COUNT=3", d(2027, 1, 31), d(2028, 1, 1)),
            vec![(2027, 1, 31), (2027, 3, 31), (2027, 5, 31)]
        );
    }

    #[test]
    fn flumen_s_own_rules_land_where_flumen_puts_them() {
        use flumen_model::{MonthDay, Rule, Unit};
        let rule = Rule::new(1, Unit::Months(MonthDay::On(31))).unwrap();
        let text = rule.rrule();
        assert_eq!(
            days(&text, d(2027, 1, 31), d(2027, 4, 30)),
            vec![(2027, 1, 31), (2027, 2, 28), (2027, 3, 31), (2027, 4, 30)],
            "{text} falls back to the month's last day"
        );
    }

    #[test]
    fn yearly_rules_and_until_stop_where_they_say() {
        assert_eq!(
            days(
                "FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU",
                d(2026, 3, 29),
                d(2028, 12, 31)
            ),
            vec![(2026, 3, 29), (2027, 3, 28), (2028, 3, 26)]
        );
        let rule = RRule::parse("FREQ=DAILY;UNTIL=20261122").unwrap();
        assert_eq!(rule.until, Some(Until::Date(d(2026, 11, 22))));
        let until = |day: Day| day <= d(2026, 11, 22);
        assert_eq!(
            rule.days(d(2026, 11, 20), d(2026, 11, 20), d(2026, 12, 1), until)
                .len(),
            3
        );
        assert_eq!(RRule::parse("FREQ=HOURLY"), None, "more often than daily");
        assert_eq!(RRule::parse("FREQ=SOMETIMES"), None);
    }

    #[test]
    fn a_window_far_from_the_start_skips_ahead_and_counts_from_the_start() {
        let rule = RRule::parse("FREQ=DAILY").unwrap();
        let shown = rule.days(d(2000, 1, 1), d(2026, 11, 20), d(2026, 11, 22), |_| true);
        assert_eq!(
            shown.into_iter().map(Day::civil).collect::<Vec<_>>(),
            vec![(2026, 11, 20), (2026, 11, 21), (2026, 11, 22)]
        );
        let counted = RRule::parse("FREQ=DAILY;COUNT=5").unwrap();
        assert_eq!(
            counted.days(d(2026, 11, 1), d(2026, 11, 4), d(2026, 12, 1), |_| true),
            vec![d(2026, 11, 4), d(2026, 11, 5)]
        );
    }

    /// Runs `f`, failing if it takes longer than `most`, even in a debug
    /// build.
    fn quickly<T>(most: std::time::Duration, f: impl FnOnce() -> T) -> T {
        let started = std::time::Instant::now();
        let out = f();
        let took = started.elapsed();
        assert!(took < most, "took {took:?}");
        out
    }

    #[test]
    fn a_byday_that_isnt_ascii_is_refused_without_a_panic() {
        for text in [
            "FREQ=WEEKLY;BYDAY=\u{c9}A",
            "FREQ=WEEKLY;BYDAY=MO,\u{c9}",
            "FREQ=MONTHLY;BYDAY=1\u{2713}",
            "FREQ=MONTHLY;BYDAY=\u{1f600}",
        ] {
            assert_eq!(RRule::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_huge_interval_is_refused_and_cant_hang_the_expansion() {
        let second = std::time::Duration::from_secs(1);
        for freq in ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"] {
            for interval in ["4294967295", "2147483647", "10001"] {
                let text = format!("FREQ={freq};INTERVAL={interval}");
                assert_eq!(RRule::parse(&text), None, "{text}");
            }
            let mut rule = RRule::parse(&format!("FREQ={freq};INTERVAL=10000")).unwrap();
            assert_eq!(rule.interval, MOST_INTERVAL);
            // A rule made by hand with the largest interval, from either
            // end of the days, still ends at once.
            rule.interval = u32::MAX;
            for start in [d(2026, 11, 20), d(-5_000_000, 1, 1), d(5_000_000, 1, 1)] {
                let shown = quickly(second, || {
                    rule.days(start, d(2026, 11, 1), d(2026, 12, 31), |_| true)
                });
                assert!(shown.len() <= 1, "{freq} from {start:?}: {shown:?}");
            }
        }
        let mondays = RRule::parse("FREQ=WEEKLY;BYDAY=MO;COUNT=4000000000;INTERVAL=1").unwrap();
        let shown = quickly(second, || {
            mondays.days(d(1, 1, 1), d(2026, 11, 1), d(2026, 11, 30), |_| true)
        });
        assert_eq!(shown.len(), 5, "the Mondays of November 2026");
    }

    #[test]
    fn a_count_skipped_ahead_lands_where_walking_it_does() {
        let rules = [
            "FREQ=DAILY;COUNT=40",
            "FREQ=DAILY;INTERVAL=3;COUNT=40",
            "FREQ=DAILY;BYDAY=MO,WE,FR;COUNT=40",
            "FREQ=DAILY;INTERVAL=3;BYDAY=SA,SU;COUNT=25",
            "FREQ=DAILY;INTERVAL=14;BYDAY=TU;COUNT=9",
            "FREQ=DAILY;INTERVAL=7;BYDAY=SA;COUNT=9",
            "FREQ=WEEKLY;COUNT=40",
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,TH,TU;COUNT=40",
            "FREQ=MONTHLY;COUNT=40",
            "FREQ=MONTHLY;INTERVAL=5;COUNT=12",
            "FREQ=YEARLY;COUNT=5",
            "FREQ=MONTHLY;BYMONTHDAY=31;COUNT=10",
        ];
        let start = d(2026, 1, 13);
        for text in rules {
            let rule = RRule::parse(text).unwrap();
            let to = d(2032, 1, 1);
            let walked = rule.days(start, start, to, |_| true);
            for from in [d(2026, 2, 1), d(2026, 3, 20), d(2026, 7, 2), d(2027, 6, 1)] {
                let want: Vec<Day> = walked.iter().copied().filter(|day| *day >= from).collect();
                assert_eq!(
                    rule.days(start, from, to, |_| true),
                    want,
                    "{text} from {from:?}"
                );
            }
        }
    }
}
