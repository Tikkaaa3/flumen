//! Time zones: UTC, a fixed offset, a named zone from the time zone
//! database, the rules an `.ics` file spells out in a VTIMEZONE, and the
//! floating time an event has when it names no zone, which is read in the
//! zone it is shown in.

use std::sync::Arc;

use flumen_model::Day;

use crate::rrule::{RRule, Until};

const DAY_MS: i64 = 86_400_000;
/// The most periods of a VTIMEZONE rule looked at for one time. Real
/// zones change clocks yearly from 1601 at the earliest, a few hundred
/// periods, and every time an event shows asks again.
const MOST_ZONE_PERIODS: u32 = 5_000;

/// A local date and time with no zone, to the second.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Local {
    pub day: Day,
    /// Seconds since midnight.
    pub secs: u32,
}

impl Local {
    pub fn new(day: Day, secs: u32) -> Local {
        Local { day, secs }
    }

    /// The milliseconds this time would be in UTC.
    pub fn naive_ms(self) -> i64 {
        i64::from(self.day.days()) * DAY_MS + i64::from(self.secs) * 1000
    }

    pub fn from_naive_ms(ms: i64) -> Local {
        Local {
            day: Day::from_days(ms.div_euclid(DAY_MS) as i32),
            secs: (ms.rem_euclid(DAY_MS) / 1000) as u32,
        }
    }

    pub fn hour_minute(self) -> (u32, u32) {
        (self.secs / 3600, self.secs / 60 % 60)
    }
}

/// One part of a VTIMEZONE: from `start` on, the clock is `to` seconds
/// ahead of UTC, having been `from` before.
#[derive(Clone, PartialEq, Debug)]
pub struct Observance {
    pub start: Local,
    pub from: i32,
    pub to: i32,
    pub rule: Option<RRule>,
    pub dates: Vec<Local>,
}

/// A VTIMEZONE's observances.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Rules {
    pub observances: Vec<Observance>,
}

impl Rules {
    /// The offset in seconds at the UTC time `ms`: that of the observance
    /// whose latest change came last before it.
    fn offset_at(&self, ms: i64) -> i32 {
        let mut best: Option<(i64, i32)> = None;
        let mut earliest: Option<(i64, i32)> = None;
        let near = Local::from_naive_ms(ms).day;
        for o in &self.observances {
            let first = o.start.naive_ms() - i64::from(o.from) * 1000;
            if earliest.is_none_or(|(at, _)| first < at) {
                earliest = Some((first, o.from));
            }
            let mut changes: Vec<i64> = o
                .dates
                .iter()
                .map(|d| d.naive_ms() - i64::from(o.from) * 1000)
                .collect();
            changes.push(first);
            if let Some(rule) = &o.rule {
                let before_until = |day: Day| match rule.until {
                    None => true,
                    Some(Until::Date(until)) => day <= until,
                    Some(Until::Utc(until)) => {
                        Local::new(day, o.start.secs).naive_ms() - i64::from(o.from) * 1000 <= until
                    }
                    Some(Until::Local(until, secs)) => {
                        Local::new(day, o.start.secs) <= Local::new(until, secs)
                    }
                };
                let (from, to) = (near.plus(-400), near.plus(1));
                for day in rule.days_within(o.start.day, from, to, before_until, MOST_ZONE_PERIODS)
                {
                    changes
                        .push(Local::new(day, o.start.secs).naive_ms() - i64::from(o.from) * 1000);
                }
            }
            for at in changes.into_iter().filter(|at| *at <= ms) {
                if best.is_none_or(|(b, _)| at > b) {
                    best = Some((at, o.to));
                }
            }
        }
        best.or(earliest).map_or(0, |(_, offset)| offset)
    }
}

#[derive(Clone, Debug)]
pub enum Zone {
    Utc,
    /// No zone: read in the zone the event is shown in.
    Floating,
    /// Seconds ahead of UTC.
    Fixed(i32),
    Named(jiff::tz::TimeZone),
    Rules(Arc<Rules>),
}

impl PartialEq for Zone {
    fn eq(&self, other: &Zone) -> bool {
        match (self, other) {
            (Zone::Utc, Zone::Utc) | (Zone::Floating, Zone::Floating) => true,
            (Zone::Fixed(a), Zone::Fixed(b)) => a == b,
            (Zone::Named(a), Zone::Named(b)) => a.iana_name() == b.iana_name(),
            (Zone::Rules(a), Zone::Rules(b)) => a == b,
            _ => false,
        }
    }
}

impl Zone {
    /// A zone from the time zone database by its IANA name, such as
    /// `Europe/Berlin`. A name with a path in front, as some calendars
    /// write it, is found by its last parts.
    pub fn named(name: &str) -> Option<Zone> {
        let name = name.trim().trim_matches('"');
        if name.eq_ignore_ascii_case("utc") || name.eq_ignore_ascii_case("etc/utc") || name == "Z" {
            return Some(Zone::Utc);
        }
        let parts: Vec<&str> = name.split('/').filter(|p| !p.is_empty()).collect();
        (0..parts.len()).find_map(|from| {
            let candidate = parts[from..].join("/");
            if !candidate.contains('/') && from > 0 {
                return None;
            }
            jiff::tz::TimeZone::get(&candidate).ok().map(Zone::Named)
        })
    }

    /// The system's own zone, or UTC when Windows can't say.
    pub fn system() -> Zone {
        jiff::tz::TimeZone::try_system()
            .map(Zone::Named)
            .unwrap_or(Zone::Utc)
    }

    fn concrete<'a>(&'a self, shown_in: &'a Zone) -> &'a Zone {
        match self {
            Zone::Floating => match shown_in {
                Zone::Floating => &Zone::Utc,
                other => other,
            },
            other => other,
        }
    }

    /// The UTC time, in milliseconds, of `local` here. A time a change of
    /// clocks skips is read with the offset before it, and one it repeats
    /// as the first of the two.
    pub fn to_utc(&self, local: Local, shown_in: &Zone) -> i64 {
        let naive = local.naive_ms();
        match self.concrete(shown_in) {
            Zone::Utc | Zone::Floating => naive,
            Zone::Fixed(offset) => naive - i64::from(*offset) * 1000,
            Zone::Named(tz) => {
                let (y, m, d) = local.day.civil();
                let (h, mi) = local.hour_minute();
                let s = local.secs % 60;
                jiff::civil::DateTime::new(
                    y as i16, m as i8, d as i8, h as i8, mi as i8, s as i8, 0,
                )
                .ok()
                .and_then(|dt| tz.to_timestamp(dt).ok())
                .map_or(naive, |at| at.as_millisecond())
            }
            Zone::Rules(rules) => {
                let mut offsets: Vec<i32> = rules
                    .observances
                    .iter()
                    .flat_map(|o| [o.from, o.to])
                    .collect();
                offsets.sort_unstable();
                offsets.dedup();
                // The earliest UTC time that reads as `local`, which is the
                // first of a repeated hour.
                offsets
                    .iter()
                    .map(|off| naive - i64::from(*off) * 1000)
                    .filter(|at| naive - i64::from(rules.offset_at(*at)) * 1000 == *at)
                    .min()
                    .unwrap_or_else(|| {
                        // A skipped time takes the offset from before the change.
                        let most = offsets.last().copied().unwrap_or(0);
                        let before = naive - i64::from(most) * 1000 - 3_600_000;
                        naive - i64::from(rules.offset_at(before)) * 1000
                    })
            }
        }
    }

    /// The local time here at the UTC time `ms`.
    pub fn to_local(&self, ms: i64, shown_in: &Zone) -> Local {
        match self.concrete(shown_in) {
            Zone::Utc | Zone::Floating => Local::from_naive_ms(ms),
            Zone::Fixed(offset) => Local::from_naive_ms(ms + i64::from(*offset) * 1000),
            Zone::Named(tz) => match jiff::Timestamp::from_millisecond(ms) {
                Ok(at) => {
                    let offset = tz.to_offset(at).seconds();
                    Local::from_naive_ms(ms + i64::from(offset) * 1000)
                }
                Err(_) => Local::from_naive_ms(ms),
            },
            Zone::Rules(rules) => Local::from_naive_ms(ms + i64::from(rules.offset_at(ms)) * 1000),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(y: i32, m: u32, d: u32, h: u32, mi: u32) -> Local {
        Local::new(Day::from_civil(y, m, d).unwrap(), h * 3600 + mi * 60)
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, mi: u32) -> i64 {
        local(y, m, d, h, mi).naive_ms()
    }

    #[test]
    fn a_named_zone_moves_its_offset_at_the_change_of_clocks() {
        let berlin = Zone::named("Europe/Berlin").expect("the bundled database has Berlin");
        assert_eq!(
            berlin.to_utc(local(2026, 3, 28, 9, 0), &Zone::Utc),
            utc(2026, 3, 28, 8, 0)
        );
        assert_eq!(
            berlin.to_utc(local(2026, 3, 30, 9, 0), &Zone::Utc),
            utc(2026, 3, 30, 7, 0)
        );
        assert_eq!(
            berlin.to_local(utc(2026, 7, 1, 12, 0), &Zone::Utc),
            local(2026, 7, 1, 14, 0)
        );
        assert!(Zone::named("/mozilla.org/20050126_1/Europe/Berlin").is_some());
        assert!(Zone::named("Nowhere/Special").is_none());
        assert_eq!(Zone::named("UTC"), Some(Zone::Utc));
    }

    #[test]
    fn floating_time_is_read_where_it_is_shown() {
        let shown = Zone::Fixed(3600);
        assert_eq!(
            Zone::Floating.to_utc(local(2026, 11, 20, 9, 0), &shown),
            utc(2026, 11, 20, 8, 0)
        );
    }

    /// A VTIMEZONE as Outlook writes one, under a name the database lacks.
    pub(crate) fn custom_rules() -> Rules {
        let rule = |text| RRule::parse(text);
        Rules {
            observances: vec![
                Observance {
                    start: local(1601, 10, 28, 3, 0),
                    from: 7200,
                    to: 3600,
                    rule: rule("FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10"),
                    dates: vec![],
                },
                Observance {
                    start: local(1601, 3, 25, 2, 0),
                    from: 3600,
                    to: 7200,
                    rule: rule("FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3"),
                    dates: vec![],
                },
            ],
        }
    }

    #[test]
    fn vtimezone_rules_change_offsets_on_their_dates() {
        let zone = Zone::Rules(Arc::new(custom_rules()));
        // Summer time starts on 29 March 2026 at 2:00.
        assert_eq!(
            zone.to_utc(local(2026, 3, 28, 9, 0), &Zone::Utc),
            utc(2026, 3, 28, 8, 0)
        );
        assert_eq!(
            zone.to_utc(local(2026, 3, 29, 9, 0), &Zone::Utc),
            utc(2026, 3, 29, 7, 0)
        );
        // And ends on 25 October 2026 at 3:00.
        assert_eq!(
            zone.to_utc(local(2026, 10, 24, 9, 0), &Zone::Utc),
            utc(2026, 10, 24, 7, 0)
        );
        assert_eq!(
            zone.to_utc(local(2026, 10, 26, 9, 0), &Zone::Utc),
            utc(2026, 10, 26, 8, 0)
        );
        assert_eq!(
            zone.to_local(utc(2026, 7, 1, 12, 0), &Zone::Utc),
            local(2026, 7, 1, 14, 0)
        );
        assert_eq!(
            zone.to_local(utc(2026, 12, 1, 12, 0), &Zone::Utc),
            local(2026, 12, 1, 13, 0)
        );
    }
}
