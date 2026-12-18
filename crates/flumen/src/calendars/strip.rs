//! The slim strip of a day's events over its tasks, and the Focus page's
//! line about the next event.

use crate::i18n::tr;
use flumen_calendar::Occurrence;
use flumen_model::{Day, Timestamp};
use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};

use super::Calendars;
use crate::replay::probe;
use crate::theme::Theme;

/// One event as a strip shows it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StripEvent {
    /// "09:00", "All day", or "until 01:00" on a later day of an event
    /// that started before it.
    pub time: String,
    pub title: String,
}

/// The events of each day from `from` to `to` among `found`, by day.
pub fn by_day(
    calendars: &Calendars,
    found: &[Occurrence],
    from: Day,
    to: Day,
) -> std::collections::BTreeMap<Day, Vec<StripEvent>> {
    let mut days: std::collections::BTreeMap<Day, Vec<StripEvent>> = Default::default();
    for o in found {
        let (first, last) = (o.first_day.max(from), o.last_day.min(to));
        for n in 0..=(last.days() - first.days()).max(-1) {
            let day = first.plus(n);
            days.entry(day).or_default().push(StripEvent {
                time: if o.all_day {
                    tr("All day").into()
                } else if o.first_day == day {
                    calendars.clock_text(o.start)
                } else {
                    trf!("until {time}", time = calendars.clock_text(o.end))
                },
                title: o.title.clone(),
            });
        }
    }
    days
}

/// The line `--report-focus` prints for one event of a strip.
pub fn report_line(day: Day, event: &StripEvent) -> String {
    let (y, m, d) = day.civil();
    format!(
        "day={y:04}-{m:02}-{d:02} time={:?} title={:?}",
        event.time, event.title
    )
}

/// The strip: each event as a small tag with its time and title, above the
/// day's tasks, with a `calendar-event` probe per event numbered from
/// `first`.
pub fn strip(events: &[StripEvent], first: usize, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .mx(px(8.))
        .mt(px(2.))
        .mb(px(8.))
        .text_size(px(12.))
        .children(events.iter().enumerate().map(|(k, event)| {
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .pl(px(8.))
                .pr(px(10.))
                .rounded(px(crate::ui::R2))
                .bg(theme.well_2)
                .border_1()
                .border_l_2()
                .border_color(theme.line)
                .text_color(theme.ink)
                .child(probe("calendar-event", first + k))
                .child(
                    div()
                        .font_weight(crate::ui::SEMIBOLD)
                        .text_color(theme.accent_ink)
                        .child(event.time.clone()),
                )
                .child(div().text_color(theme.ink_2).child(event.title.clone()))
        }))
        .into_any_element()
}

/// "Meeting in 25 min", "Meeting at 14:00", or "Meeting tomorrow at 09:00".
pub fn next_text(calendars: &Calendars, next: &Occurrence, now: Timestamp, today: Day) -> String {
    let minutes = (next.start - now.as_millis() + 59_999) / 60_000;
    if minutes < 60 {
        trf!(
            "{event} in {minutes} min",
            event = next.title,
            minutes = minutes
        )
    } else if next.first_day == today {
        trf!(
            "{event} at {time}",
            event = next.title,
            time = calendars.clock_text(next.start)
        )
    } else {
        trf!(
            "{event} tomorrow at {time}",
            event = next.title,
            time = calendars.clock_text(next.start)
        )
    }
}
