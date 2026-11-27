//! When a repeating task comes back: the rule, its RRULE text, and the
//! dates it lands on. Everything here is a pure function of fixed dates.

use crate::day::{Day, Weekday, days_in_month};
use crate::id::{CompletionId, TaskId};
use crate::time::Timestamp;

/// The largest "every N" a rule holds.
pub const MOST_EVERY: u16 = 999;

/// A set of days of the week.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Weekdays(u8);

impl Weekdays {
    pub const NONE: Weekdays = Weekdays(0);
    /// Monday to Friday.
    pub const WORK: Weekdays = Weekdays(0b001_1111);

    pub const fn of(day: Weekday) -> Weekdays {
        Weekdays(1 << day.index())
    }

    pub const fn has(self, day: Weekday) -> bool {
        self.0 & (1 << day.index()) != 0
    }

    pub const fn with(self, day: Weekday) -> Weekdays {
        Weekdays(self.0 | (1 << day.index()))
    }

    pub const fn without(self, day: Weekday) -> Weekdays {
        Weekdays(self.0 & !(1 << day.index()))
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The days in the set, Monday first.
    pub fn iter(self) -> impl Iterator<Item = Weekday> {
        Weekday::ALL.into_iter().filter(move |day| self.has(*day))
    }
}

/// Which day of the month a monthly rule picks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MonthDay {
    /// The chosen day, 1 to 31, or the month's last day in a shorter month.
    On(u8),
    Last,
}

/// What a rule counts in, with the days it picks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Unit {
    Days,
    Weeks(Weekdays),
    Months(MonthDay),
    /// A month and day. 29 February is 28 February in other years.
    Years {
        month: u8,
        day: u8,
    },
}

/// Every N of a unit, as an iCalendar repeat rule can say it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Rule {
    every: u16,
    unit: Unit,
}

impl Rule {
    /// `None` for an N out of range, no weekdays, or a date no year has.
    pub fn new(every: u16, unit: Unit) -> Option<Rule> {
        let fits = match unit {
            Unit::Days => true,
            Unit::Weeks(days) => !days.is_empty(),
            Unit::Months(MonthDay::On(day)) => (1..=31).contains(&day),
            Unit::Months(MonthDay::Last) => true,
            // 2024 is a leap year, so 29 February is a date some year has.
            Unit::Years { month, day } => {
                (1..=12).contains(&month)
                    && day >= 1
                    && u32::from(day) <= days_in_month(2024, u32::from(month))
            }
        };
        ((1..=MOST_EVERY).contains(&every) && fits).then_some(Rule { every, unit })
    }

    pub fn every(self) -> u16 {
        self.every
    }

    pub fn unit(self) -> Unit {
        self.unit
    }

    /// The rule as RFC 5545 RRULE text. The day a shorter month falls back
    /// to is spelled out as a set with its last member picked, so another
    /// calendar lands on the same dates.
    pub fn rrule(self) -> String {
        let freq = match self.unit {
            Unit::Days => "DAILY",
            Unit::Weeks(_) => "WEEKLY",
            Unit::Months(_) => "MONTHLY",
            Unit::Years { .. } => "YEARLY",
        };
        let mut text = format!("FREQ={freq}");
        if self.every > 1 {
            text.push_str(&format!(";INTERVAL={}", self.every));
        }
        match self.unit {
            Unit::Days => {}
            Unit::Weeks(days) => {
                let names: Vec<&str> = days.iter().map(weekday_key).collect();
                text.push_str(&format!(";BYDAY={}", names.join(",")));
            }
            Unit::Months(MonthDay::Last) => text.push_str(";BYMONTHDAY=-1"),
            Unit::Months(MonthDay::On(day)) => text.push_str(&month_day_parts(day)),
            Unit::Years { month, day } => {
                text.push_str(&format!(";BYMONTH={month}"));
                match (month, day) {
                    (2, 29) => text.push_str(&month_day_parts(29)),
                    _ => text.push_str(&format!(";BYMONTHDAY={day}")),
                }
            }
        }
        text
    }

    /// Reads the RRULE text `rrule` writes. `None` for anything else, since
    /// a rule Flumen can't follow exactly must not move a date.
    pub fn parse(text: &str) -> Option<Rule> {
        let mut freq = None;
        let mut every = None;
        let mut by_day = None;
        let mut by_month = None;
        let mut by_month_day = None;
        let mut by_set_pos = None;
        for part in text.split(';') {
            let (key, value) = part.split_once('=')?;
            let slot = match key {
                "FREQ" => &mut freq,
                "INTERVAL" => &mut every,
                "BYDAY" => &mut by_day,
                "BYMONTH" => &mut by_month,
                "BYMONTHDAY" => &mut by_month_day,
                "BYSETPOS" => &mut by_set_pos,
                _ => return None,
            };
            if slot.replace(value).is_some() {
                return None;
            }
        }
        let every = match every {
            Some(value) => plain_number(value)?,
            None => 1,
        };
        let unit = match (freq?, by_day, by_month, by_month_day, by_set_pos) {
            ("DAILY", None, None, None, None) => Unit::Days,
            ("WEEKLY", Some(days), None, None, None) => Unit::Weeks(parse_weekdays(days)?),
            ("MONTHLY", None, None, Some(day), pos) => Unit::Months(parse_month_day(day, pos)?),
            ("YEARLY", None, Some(month), Some(day), pos) => {
                let month: u8 = plain_number(month)?;
                let day = match parse_month_day(day, pos)? {
                    // Only a date every year has is one number.
                    MonthDay::On(29) if month == 2 && pos.is_some() => 29,
                    MonthDay::On(day)
                        if pos.is_none()
                            && (1..=12).contains(&month)
                            && u32::from(day) <= days_in_month(2023, u32::from(month)) =>
                    {
                        day
                    }
                    _ => return None,
                };
                Unit::Years { month, day }
            }
            _ => return None,
        };
        Rule::new(every, unit)
    }

    /// The first date of the series through `anchor` that falls after
    /// `after`. `anchor` is in the series' first period, so every N counts
    /// from it. `None` past the end of the calendar.
    fn first_after(self, anchor: Day, after: Day) -> Option<Day> {
        let every = i64::from(self.every);
        match self.unit {
            Unit::Days => {
                let gone = i64::from(after.days()) - i64::from(anchor.days());
                let steps = gone.div_euclid(every).max(-1) + 1;
                day_at(i64::from(anchor.days()) + steps * every)
            }
            Unit::Weeks(days) => {
                let first = monday_of(anchor);
                let gone = monday_of(after) - first;
                let weeks = gone.div_euclid(7 * every).max(0);
                [weeks, weeks + 1].into_iter().find_map(|k| {
                    days.iter().find_map(|day| {
                        let date = day_at(first + k * 7 * every + day.index() as i64)?;
                        (date > after).then_some(date)
                    })
                })
            }
            Unit::Months(on) => {
                let first = month_number(anchor);
                let periods = (month_number(after) - first).div_euclid(every).max(0);
                [periods, periods + 1].into_iter().find_map(|k| {
                    let number = first + k * every;
                    let year = i32::try_from(number.div_euclid(12)).ok()?;
                    let month = number.rem_euclid(12) as u32 + 1;
                    let last = days_in_month(year, month);
                    let day = match on {
                        MonthDay::On(day) => u32::from(day).min(last),
                        MonthDay::Last => last,
                    };
                    Day::from_civil(year, month, day).filter(|date| *date > after)
                })
            }
            Unit::Years { month, day } => {
                let first = i64::from(anchor.civil().0);
                let periods = (i64::from(after.civil().0) - first)
                    .div_euclid(every)
                    .max(0);
                [periods, periods + 1].into_iter().find_map(|k| {
                    let year = i32::try_from(first + k * every).ok()?;
                    let month = u32::from(month);
                    let day = u32::from(day).min(days_in_month(year, month));
                    Day::from_civil(year, month, day).filter(|date| *date > after)
                })
            }
        }
    }
}

/// What the next date counts from. An RRULE can't say this, so it is
/// stored beside the rule.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RepeatFrom {
    /// The dates stay on the series, so a Monday report stays on Mondays.
    Due,
    /// The series starts again from the day the task was checked.
    Finish,
}

impl RepeatFrom {
    pub fn key(self) -> &'static str {
        match self {
            RepeatFrom::Due => "due",
            RepeatFrom::Finish => "finish",
        }
    }

    pub fn from_key(key: &str) -> Option<RepeatFrom> {
        match key {
            "due" => Some(RepeatFrom::Due),
            "finish" => Some(RepeatFrom::Finish),
            _ => None,
        }
    }
}

/// How a task comes back.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Repeat {
    rule: Rule,
    from: RepeatFrom,
}

impl Repeat {
    pub fn new(rule: Rule, from: RepeatFrom) -> Repeat {
        Repeat { rule, from }
    }

    /// Rebuilds a stored repeat. `None` when the rule can't be read, which
    /// ends the repeat and keeps the task.
    pub fn from_stored(rrule: &str, from: &str) -> Option<Repeat> {
        Some(Repeat::new(
            Rule::parse(rrule)?,
            RepeatFrom::from_key(from)?,
        ))
    }

    pub fn rule(self) -> Rule {
        self.rule
    }

    pub fn from(self) -> RepeatFrom {
        self.from
    }

    /// The due date after a check on `finished`. From the due date, it is
    /// the next date of the series after both the due date and `finished`,
    /// so missed dates are skipped. From when you finish, a count of days
    /// runs from `finished`, and a rule that picks dates takes its next one
    /// after `finished` that is also after the current due date, so
    /// checking early never leaves the task on the date just done.
    pub fn next_due(self, due: Day, finished: Day) -> Option<Day> {
        match (self.from, self.rule.unit) {
            (RepeatFrom::Due, _) => self.rule.first_after(due, due.max(finished)),
            (RepeatFrom::Finish, Unit::Days) => {
                day_at(i64::from(finished.days()) + i64::from(self.rule.every))
            }
            (RepeatFrom::Finish, _) => self.rule.first_after(finished, due.max(finished)),
        }
    }

    /// The due date after skipping the next time: the series' next date
    /// after both the due date and `today`, whichever way the task repeats.
    pub fn skip(self, due: Day, today: Day) -> Option<Day> {
        self.rule.first_after(due, due.max(today))
    }

    /// The `count` times after the current one, as they stand on `today`,
    /// taking the task to be checked on its due date, or today when late.
    pub fn next_times(self, due: Day, today: Day, count: usize) -> Vec<Day> {
        let mut times = Vec::with_capacity(count);
        let mut next = self.next_due(due, due.max(today));
        while let Some(day) = next.filter(|_| times.len() < count) {
            times.push(day);
            next = self.rule.first_after(day, day);
        }
        times
    }
}

/// One check of a repeating task. The task stays open, and this row keeps
/// the record.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Completion {
    id: CompletionId,
    task: TaskId,
    done_at: Timestamp,
    day: Day,
    due: Day,
}

impl Completion {
    pub fn from_stored(
        id: CompletionId,
        task: TaskId,
        done_at: Timestamp,
        day: Day,
        due: Day,
    ) -> Completion {
        Completion {
            id,
            task,
            done_at,
            day,
            due,
        }
    }

    pub(crate) fn record(task: TaskId, done_at: Timestamp, day: Day, due: Day) -> Completion {
        Completion::from_stored(CompletionId::generate(), task, done_at, day, due)
    }

    pub fn id(self) -> CompletionId {
        self.id
    }

    pub fn task(self) -> TaskId {
        self.task
    }

    pub fn done_at(self) -> Timestamp {
        self.done_at
    }

    /// The local day the task was checked.
    pub fn day(self) -> Day {
        self.day
    }

    /// The due date the check moved on from, which undo brings back.
    pub fn due(self) -> Day {
        self.due
    }
}

fn weekday_key(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "MO",
        Weekday::Tuesday => "TU",
        Weekday::Wednesday => "WE",
        Weekday::Thursday => "TH",
        Weekday::Friday => "FR",
        Weekday::Saturday => "SA",
        Weekday::Sunday => "SU",
    }
}

fn parse_weekdays(text: &str) -> Option<Weekdays> {
    let mut days = Weekdays::NONE;
    for key in text.split(',') {
        let day = Weekday::ALL
            .into_iter()
            .find(|day| weekday_key(*day) == key)?;
        days = days.with(day);
    }
    Some(days)
}

/// The BYMONTHDAY text of a chosen day. From the 29th up, a shorter month
/// has only some of the days, and the last of those it has is picked.
fn month_day_parts(day: u8) -> String {
    match day {
        29 => ";BYMONTHDAY=28,29;BYSETPOS=-1".into(),
        30 => ";BYMONTHDAY=28,29,30;BYSETPOS=-1".into(),
        31 => ";BYMONTHDAY=28,29,30,31;BYSETPOS=-1".into(),
        day => format!(";BYMONTHDAY={day}"),
    }
}

fn parse_month_day(day: &str, set_pos: Option<&str>) -> Option<MonthDay> {
    match (day, set_pos) {
        ("-1", None) => Some(MonthDay::Last),
        ("28,29", Some("-1")) => Some(MonthDay::On(29)),
        ("28,29,30", Some("-1")) => Some(MonthDay::On(30)),
        ("28,29,30,31", Some("-1")) => Some(MonthDay::On(31)),
        (day, None) => {
            let day: u8 = plain_number(day)?;
            (1..=31).contains(&day).then_some(MonthDay::On(day))
        }
        _ => None,
    }
}

/// Digits only, as `str::parse` also takes a leading `+`.
fn plain_number<N: std::str::FromStr>(text: &str) -> Option<N> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn day_at(days: i64) -> Option<Day> {
    i32::try_from(days).ok().map(Day::from_days)
}

fn monday_of(day: Day) -> i64 {
    i64::from(day.days()) - day.weekday().index() as i64
}

fn month_number(day: Day) -> i64 {
    let (year, month, _) = day.civil();
    i64::from(year) * 12 + i64::from(month) - 1
}

#[cfg(test)]
#[path = "repeat_tests.rs"]
mod tests;
