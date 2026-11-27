//! Reads an iCalendar (`.ics`) feed: its name, its time zones, and its
//! events. What Flumen doesn't show, such as alarms and to-dos, is skipped,
//! and a line it can't read is left out rather than failing the feed.

use std::collections::HashMap;
use std::sync::Arc;

use flumen_model::Day;

use crate::event::{Event, When};
use crate::rrule::RRule;
use crate::zone::{Local, Observance, Rules, Zone};

/// What a feed holds.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Feed {
    pub name: Option<String>,
    pub events: Vec<Event>,
}

/// One content line: its name, its parameters, and its value.
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

/// Joins folded lines: a line that starts with a space or a tab goes on
/// the one before.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t'])
            && let Some(last) = lines.last_mut()
        {
            last.push_str(rest);
        } else if !raw.is_empty() {
            lines.push(raw.to_owned());
        }
    }
    lines
}

fn parse_line(text: &str) -> Option<Line> {
    let mut quoted = false;
    let mut colon = None;
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&text[..colon], &text[colon + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| {
            (
                k.trim().to_ascii_uppercase(),
                v.trim().trim_matches('"').to_owned(),
            )
        })
        .collect();
    Some(Line {
        name,
        params,
        value: value.to_owned(),
    })
}

/// A TEXT value with its escapes read.
fn text_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn date(text: &str) -> Option<Day> {
    let t = text.trim();
    if t.len() != 8 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Day::from_civil(
        t[..4].parse().ok()?,
        t[4..6].parse().ok()?,
        t[6..8].parse().ok()?,
    )
}

/// A DATE-TIME as a local time, and whether it ended in `Z`.
fn date_time(text: &str) -> Option<(Local, bool)> {
    let (d, rest) = text.trim().split_once(['T', 't'])?;
    let day = date(d)?;
    let (clock, utc) = match rest.strip_suffix(['Z', 'z']) {
        Some(clock) => (clock, true),
        None => (rest, false),
    };
    if clock.len() < 4 || !clock.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: u32 = clock[..2].parse().ok()?;
    let m: u32 = clock[2..4].parse().ok()?;
    let s: u32 = clock.get(4..6).map_or(Some(0), |s| s.parse().ok())?;
    if h > 23 || m > 59 {
        return None;
    }
    Some((Local::new(day, h * 3600 + m * 60 + s.min(59)), utc))
}

/// An offset such as `+0100` or `-0530`, in seconds.
fn offset(text: &str) -> Option<i32> {
    let t = text.trim();
    let (sign, digits) = match t.as_bytes().first()? {
        b'+' => (1, &t[1..]),
        b'-' => (-1, &t[1..]),
        _ => (1, t),
    };
    if digits.len() < 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i32 = digits[..2].parse().ok()?;
    let m: i32 = digits[2..4].parse().ok()?;
    let s: i32 = digits.get(4..6).map_or(Some(0), |s| s.parse().ok())?;
    Some(sign * (h * 3600 + m * 60 + s))
}

/// The longest DURATION read, in seconds: ten years. A longer one, which
/// no real event has, is read as this.
pub const MOST_DURATION: i64 = 10 * 366 * 86_400;

/// A DURATION such as `PT1H30M`, `P1D`, or `-PT15M`, in seconds.
pub fn duration(text: &str) -> Option<i64> {
    let t = text.trim();
    let (sign, t) = match t.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let t = t.strip_prefix(['P', 'p'])?;
    let mut total = 0i64;
    let mut number = String::new();
    for c in t.chars() {
        match c.to_ascii_uppercase() {
            '0'..='9' => number.push(c),
            'T' => {}
            unit => {
                let n: i64 = number.parse().ok()?;
                number.clear();
                let unit: i64 = match unit {
                    'W' => 604_800,
                    'D' => 86_400,
                    'H' => 3600,
                    'M' => 60,
                    'S' => 1,
                    _ => return None,
                };
                total = total.saturating_add(n.saturating_mul(unit));
            }
        }
    }
    number
        .is_empty()
        .then_some((sign * total).clamp(-MOST_DURATION, MOST_DURATION))
}

/// The zones a feed names, by TZID.
struct Zones {
    defined: HashMap<String, Zone>,
    /// A Google export's zone for times with none.
    default: Option<Zone>,
}

impl Zones {
    /// The zone a TZID names: the time zone database's when it knows the
    /// name, which knows history the file may not spell out, then the
    /// file's own VTIMEZONE, then floating time.
    fn get(&self, tzid: Option<&str>) -> Zone {
        match tzid {
            None => self.default.clone().unwrap_or(Zone::Floating),
            Some(id) => Zone::named(id)
                .or_else(|| self.defined.get(id).cloned())
                .unwrap_or(Zone::Floating),
        }
    }

    /// One value of a DTSTART, DTEND, EXDATE, RDATE, or RECURRENCE-ID.
    fn when(&self, line: &Line, value: &str) -> Option<When> {
        let is_date = line
            .param("VALUE")
            .is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
            || !value.contains(['T', 't']);
        if is_date {
            return date(value).map(When::Date);
        }
        let (local, utc) = date_time(value)?;
        Some(if utc {
            When::Time(local, Zone::Utc)
        } else {
            When::Time(local, self.get(line.param("TZID")))
        })
    }
}

/// Reads one `RRULE`, `EXDATE`, or `RDATE` line of a Google event's
/// `recurrence` into `event`. Its zones are database names.
pub(crate) fn recurrence_line(event: &mut Event, text: &str) {
    let Some(line) = parse_line(text) else {
        return;
    };
    let zones = Zones {
        defined: HashMap::new(),
        default: None,
    };
    match line.name.as_str() {
        "RRULE" => event.rule = RRule::parse(&line.value),
        "EXDATE" => event
            .except
            .extend(line.value.split(',').filter_map(|v| zones.when(&line, v))),
        "RDATE" => event
            .extra
            .extend(line.value.split(',').filter_map(|v| zones.when(&line, v))),
        _ => {}
    }
}

/// A STANDARD or DAYLIGHT part as it is read: its start, offsets, rule, and
/// dates.
type Part = (
    Option<Local>,
    Option<i32>,
    Option<i32>,
    Option<RRule>,
    Vec<Local>,
);

/// Reads a whole feed.
pub fn parse(text: &str) -> Feed {
    let lines: Vec<Line> = unfold(text).iter().filter_map(|l| parse_line(l)).collect();
    // Time zones first, since an event may come before the zone it names.
    let mut defined = HashMap::new();
    let mut default = None;
    let mut name = None;
    let mut depth: Vec<String> = vec![];
    let mut tzid: Option<String> = None;
    let mut rules = Rules::default();
    let mut part: Option<Part> = None;
    for line in &lines {
        match line.name.as_str() {
            "BEGIN" => {
                let kind = line.value.trim().to_ascii_uppercase();
                if kind == "STANDARD" || kind == "DAYLIGHT" {
                    part = Some((None, None, None, None, vec![]));
                }
                if kind == "VTIMEZONE" {
                    tzid = None;
                    rules = Rules::default();
                }
                depth.push(kind);
                continue;
            }
            "END" => {
                let kind = depth.pop().unwrap_or_default();
                if (kind == "STANDARD" || kind == "DAYLIGHT")
                    && let Some((Some(start), Some(from), Some(to), rule, dates)) = part.take()
                {
                    rules.observances.push(Observance {
                        start,
                        from,
                        to,
                        rule,
                        dates,
                    });
                }
                if kind == "VTIMEZONE"
                    && let Some(id) = tzid.take()
                    && !rules.observances.is_empty()
                {
                    defined.insert(id, Zone::Rules(Arc::new(std::mem::take(&mut rules))));
                }
                continue;
            }
            _ => {}
        }
        match depth.last().map(String::as_str) {
            Some("VCALENDAR") => match line.name.as_str() {
                "X-WR-CALNAME" | "NAME" => name = Some(text_value(&line.value)),
                "X-WR-TIMEZONE" => default = Zone::named(&line.value),
                _ => {}
            },
            Some("VTIMEZONE") if line.name == "TZID" => tzid = Some(line.value.trim().to_owned()),
            Some("STANDARD" | "DAYLIGHT") => {
                if let Some(p) = &mut part {
                    match line.name.as_str() {
                        "DTSTART" => p.0 = date_time(&line.value).map(|(l, _)| l),
                        "TZOFFSETFROM" => p.1 = offset(&line.value),
                        "TZOFFSETTO" => p.2 = offset(&line.value),
                        "RRULE" => p.3 = RRule::parse(&line.value),
                        "RDATE" => p.4.extend(
                            line.value
                                .split(',')
                                .filter_map(|v| date_time(v).map(|(l, _)| l)),
                        ),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let zones = Zones { defined, default };

    let mut events = vec![];
    let mut current: Option<Event> = None;
    let mut ends_on: Option<When> = None;
    let mut inner = 0;
    for line in &lines {
        match (
            line.name.as_str(),
            line.value.trim().to_ascii_uppercase().as_str(),
        ) {
            ("BEGIN", "VEVENT") => {
                current = Some(Event::new("", "", When::Date(Day::from_days(0))));
                ends_on = None;
                inner = 0;
                continue;
            }
            ("END", "VEVENT") => {
                if let Some(mut event) = current.take()
                    && event.start != When::Date(Day::from_days(0))
                {
                    event.end = ends_on.take();
                    if event.uid.is_empty() {
                        event.uid = format!("no-uid-{}", events.len());
                    }
                    events.push(event);
                }
                continue;
            }
            ("BEGIN", _) if current.is_some() => {
                inner += 1;
                continue;
            }
            ("END", _) if current.is_some() => {
                inner -= 1;
                continue;
            }
            _ => {}
        }
        let Some(event) = current.as_mut().filter(|_| inner == 0) else {
            continue;
        };
        match line.name.as_str() {
            "UID" => event.uid = line.value.trim().to_owned(),
            "SUMMARY" => event.title = text_value(&line.value),
            "DTSTART" => {
                if let Some(start) = zones.when(line, &line.value) {
                    event.start = start;
                }
            }
            "DTEND" => ends_on = zones.when(line, &line.value),
            "DURATION" => event.duration = duration(&line.value),
            "RRULE" => event.rule = RRule::parse(&line.value),
            "RDATE" => event
                .extra
                .extend(line.value.split(',').filter_map(|v| zones.when(line, v))),
            "EXDATE" => event
                .except
                .extend(line.value.split(',').filter_map(|v| zones.when(line, v))),
            "RECURRENCE-ID" => event.replaces = zones.when(line, &line.value),
            "STATUS" => event.cancelled = line.value.trim().eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }
    Feed { name, events }
}

#[cfg(test)]
#[path = "ics_tests.rs"]
mod tests;
