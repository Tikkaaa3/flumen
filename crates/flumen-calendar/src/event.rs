//! An event as a calendar sends it, and the times it happens in a span of
//! days, with its repeats, exceptions, and moved times worked out.

use std::collections::{BTreeMap, HashMap, HashSet};

use flumen_model::Day;

use crate::ics::MOST_DURATION;
use crate::rrule::{RRule, Until};
use crate::zone::{Local, Zone};

const DAY_MS: i64 = 86_400_000;

/// When an event starts or ends.
#[derive(Clone, PartialEq, Debug)]
pub enum When {
    /// A whole day.
    Date(Day),
    /// A local time in a zone.
    Time(Local, Zone),
}

impl When {
    fn utc(&self, shown_in: &Zone) -> i64 {
        match self {
            When::Date(day) => i64::from(day.days()) * DAY_MS,
            When::Time(local, zone) => zone.to_utc(*local, shown_in),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Event {
    pub uid: String,
    pub title: String,
    pub start: When,
    /// The end, after the last moment. `None` is one day for a whole-day
    /// event and no time for a timed one.
    pub end: Option<When>,
    /// A length in seconds, when the event gives one instead of an end.
    pub duration: Option<i64>,
    pub rule: Option<RRule>,
    pub extra: Vec<When>,
    pub except: Vec<When>,
    /// The time of the repeat this one replaces.
    pub replaces: Option<When>,
    pub cancelled: bool,
}

impl Event {
    pub fn new(uid: &str, title: &str, start: When) -> Event {
        Event {
            uid: uid.into(),
            title: title.into(),
            start,
            end: None,
            duration: None,
            rule: None,
            extra: vec![],
            except: vec![],
            replaces: None,
            cancelled: false,
        }
    }

    fn all_day(&self) -> bool {
        matches!(self.start, When::Date(_))
    }

    /// Its length: in days for a whole-day event, in milliseconds for
    /// another, at most `MOST_DURATION`, however far its end is.
    fn length(&self, shown_in: &Zone) -> i64 {
        const MOST_DAYS: i64 = MOST_DURATION / 86_400;
        if let Some(secs) = self.duration {
            let secs = secs.clamp(0, MOST_DURATION);
            return if self.all_day() {
                (secs / 86_400).max(1)
            } else {
                secs * 1000
            };
        }
        match (&self.start, &self.end) {
            (When::Date(start), Some(When::Date(end))) => {
                (i64::from(end.days()) - i64::from(start.days())).clamp(1, MOST_DAYS)
            }
            (When::Date(_), _) => 1,
            (start, Some(end)) => end
                .utc(shown_in)
                .saturating_sub(start.utc(shown_in))
                .clamp(0, MOST_DURATION * 1000),
            (_, None) => 0,
        }
    }
}

/// One time an event happens, as it shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Occurrence {
    pub title: String,
    pub all_day: bool,
    /// UTC milliseconds. A whole-day event starts at its first day's local
    /// midnight.
    pub start: i64,
    pub end: i64,
    /// The local days it covers, first and last.
    pub first_day: Day,
    pub last_day: Day,
}

impl Occurrence {
    pub fn covers(&self, day: Day) -> bool {
        self.first_day <= day && day <= self.last_day
    }
}

fn occurrence(title: &str, start: &When, length: i64, shown_in: &Zone) -> Occurrence {
    match start {
        When::Date(day) => {
            let last = day.plus((length - 1).clamp(0, i64::from(i32::MAX)) as i32);
            Occurrence {
                title: title.into(),
                all_day: true,
                start: shown_in.to_utc(Local::new(*day, 0), shown_in),
                end: shown_in.to_utc(Local::new(last.plus(1), 0), shown_in),
                first_day: *day,
                last_day: last,
            }
        }
        When::Time(local, zone) => {
            let start = zone.to_utc(*local, shown_in);
            let end = start.saturating_add(length);
            let first_day = shown_in.to_local(start, shown_in).day;
            // An event that ends at midnight doesn't reach the next day.
            let last_day = shown_in.to_local((end - 1).max(start), shown_in).day;
            Occurrence {
                title: title.into(),
                all_day: false,
                start,
                end,
                first_day,
                last_day,
            }
        }
    }
}

/// The key a repeat is matched by: its start in UTC milliseconds.
fn key(when: &When, shown_in: &Zone) -> i64 {
    when.utc(shown_in)
}

/// Every time `events` happen on the days `from` to `to` shown in
/// `shown_in`, by start. Events that share a uid are one series: the one
/// without `replaces` is the series, and each other replaces one of its
/// times, or cancels it.
pub fn occurrences(events: &[Event], from: Day, to: Day, shown_in: &Zone) -> Vec<Occurrence> {
    let mut series: BTreeMap<&str, (Option<&Event>, Vec<&Event>)> = BTreeMap::new();
    for event in events {
        let slot = series.entry(&event.uid).or_default();
        if event.replaces.is_some() {
            slot.1.push(event);
        } else if slot.0.is_none() {
            slot.0 = Some(event);
        }
    }
    let mut out = vec![];
    let fits = |o: &Occurrence| o.last_day >= from && o.first_day <= to;
    for (_, (master, changes)) in series {
        let mut replaced: HashMap<i64, &Event> = HashMap::new();
        for change in &changes {
            if let Some(at) = &change.replaces {
                replaced.insert(key(at, shown_in), change);
            }
        }
        let mut used: HashSet<i64> = HashSet::new();
        if let Some(master) = master.filter(|m| !m.cancelled) {
            let length = master.length(shown_in);
            let excluded: HashSet<i64> = master.except.iter().map(|w| key(w, shown_in)).collect();
            let mut starts: Vec<When> = vec![];
            match &master.rule {
                None => starts.push(master.start.clone()),
                Some(rule) => {
                    let (first, secs, zone) = match &master.start {
                        When::Date(day) => (*day, None, None),
                        When::Time(local, zone) => (local.day, Some(local.secs), Some(zone)),
                    };
                    let before_until = |day: Day| match rule.until {
                        None => true,
                        Some(Until::Date(until)) => day <= until,
                        Some(Until::Utc(until)) => match (secs, zone) {
                            (Some(secs), Some(zone)) => {
                                zone.to_utc(Local::new(day, secs), shown_in) <= until
                            }
                            _ => i64::from(day.days()) * DAY_MS <= until,
                        },
                        Some(Until::Local(until, until_secs)) => {
                            Local::new(day, secs.unwrap_or(0)) <= Local::new(until, until_secs)
                        }
                    };
                    let reach = (length / DAY_MS).clamp(0, 366) as i32;
                    for day in rule.days(first, from.plus(-2 - reach), to.plus(2), before_until) {
                        starts.push(match (secs, zone) {
                            (Some(secs), Some(zone)) => {
                                When::Time(Local::new(day, secs), zone.clone())
                            }
                            _ => When::Date(day),
                        });
                    }
                }
            }
            starts.extend(master.extra.iter().cloned());
            for start in starts {
                let at = key(&start, shown_in);
                if excluded.contains(&at) || !used.insert(at) {
                    continue;
                }
                let found = match replaced.get(&at) {
                    Some(change) if change.cancelled => continue,
                    Some(change) => occurrence(
                        &change.title,
                        &change.start,
                        change.length(shown_in),
                        shown_in,
                    ),
                    None => occurrence(&master.title, &start, length, shown_in),
                };
                if fits(&found) {
                    out.push(found);
                }
            }
        }
        // A change whose time the series doesn't reach in this span, or with
        // no series at all, still shows where it was moved to.
        for change in changes {
            let at = change.replaces.as_ref().map(|w| key(w, shown_in));
            if change.cancelled || at.is_some_and(|at| used.contains(&at)) {
                continue;
            }
            let found = occurrence(
                &change.title,
                &change.start,
                change.length(shown_in),
                shown_in,
            );
            if fits(&found) {
                out.push(found);
            }
        }
    }
    out.sort_by(|a, b| {
        (a.first_day, !a.all_day, a.start, &a.title).cmp(&(
            b.first_day,
            !b.all_day,
            b.start,
            &b.title,
        ))
    });
    out
}
