use super::*;
use crate::event::{Occurrence, occurrences};

fn d(y: i32, m: u32, day: u32) -> Day {
    Day::from_civil(y, m, day).unwrap()
}

fn utc(y: i32, m: u32, day: u32, h: u32, mi: u32) -> i64 {
    Local::new(d(y, m, day), h * 3600 + mi * 60).naive_ms()
}

fn feed(events: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\nX-WR-CALNAME:Team\r\n\
         BEGIN:VTIMEZONE\r\nTZID:Custom Standard Time\r\n\
         BEGIN:STANDARD\r\nDTSTART:16011028T030000\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\n\
         TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\n\
         BEGIN:DAYLIGHT\r\nDTSTART:16010325T020000\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\r\n\
         TZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n\
         {events}END:VCALENDAR\r\n"
    )
}

fn shown(text: &str, from: Day, to: Day, zone: &Zone) -> Vec<Occurrence> {
    occurrences(&parse(text).events, from, to, zone)
}

#[test]
fn utc_and_vtimezone_times_land_on_their_instants() {
    let text = feed(
        "BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Stand-up\r\nDTSTART:20261120T090000Z\r\n\
         DTEND:20261120T091500Z\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:b\r\nSUMMARY:Review\\, with notes\r\n\
         DTSTART;TZID=Custom Standard Time:20260715T100000\r\n\
         DTEND;TZID=Custom Standard Time:20260715T110000\r\nEND:VEVENT\r\n",
    );
    let parsed = parse(&text);
    assert_eq!(parsed.name.as_deref(), Some("Team"));
    let all = occurrences(&parsed.events, d(2026, 1, 1), d(2026, 12, 31), &Zone::Utc);
    assert_eq!(all.len(), 2);
    let review = &all[0];
    assert_eq!(review.title, "Review, with notes");
    assert_eq!(
        (review.start, review.end),
        (utc(2026, 7, 15, 8, 0), utc(2026, 7, 15, 9, 0)),
        "10:00 at +02:00 in summer"
    );
    let standup = &all[1];
    assert_eq!(
        (standup.start, standup.end),
        (utc(2026, 11, 20, 9, 0), utc(2026, 11, 20, 9, 15))
    );
}

#[test]
fn all_day_events_cover_their_days_and_no_more() {
    let text = feed(
        "BEGIN:VEVENT\r\nUID:trip\r\nSUMMARY:Trip\r\nDTSTART;VALUE=DATE:20261123\r\n\
         DTEND;VALUE=DATE:20261126\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:day\r\nSUMMARY:Holiday\r\nDTSTART;VALUE=DATE:20261127\r\nEND:VEVENT\r\n",
    );
    let shown_in = Zone::Fixed(3600);
    let all = shown(&text, d(2026, 11, 20), d(2026, 11, 30), &shown_in);
    let trip = all.iter().find(|o| o.title == "Trip").unwrap();
    assert!(trip.all_day);
    assert_eq!(
        (trip.first_day, trip.last_day),
        (d(2026, 11, 23), d(2026, 11, 25))
    );
    let holiday = all.iter().find(|o| o.title == "Holiday").unwrap();
    assert_eq!(
        (holiday.first_day, holiday.last_day),
        (d(2026, 11, 27), d(2026, 11, 27))
    );
    assert!(shown(&text, d(2026, 11, 26), d(2026, 11, 26), &shown_in).is_empty());
}

#[test]
fn a_repeat_skips_its_exdates_and_shows_a_moved_time_where_it_went() {
    let text = feed(
        "BEGIN:VEVENT\r\nUID:weekly\r\nSUMMARY:Planning\r\n\
         DTSTART:20261102T140000Z\r\nDTEND:20261102T150000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=5\r\nEXDATE:20261109T140000Z\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:weekly\r\nRECURRENCE-ID:20261116T140000Z\r\nSUMMARY:Planning (moved)\r\n\
         DTSTART:20261117T100000Z\r\nDTEND:20261117T110000Z\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:weekly\r\nRECURRENCE-ID:20261123T140000Z\r\nSTATUS:CANCELLED\r\n\
         DTSTART:20261123T140000Z\r\nEND:VEVENT\r\n",
    );
    let all = shown(&text, d(2026, 11, 1), d(2026, 12, 31), &Zone::Utc);
    let seen: Vec<(String, (i32, u32, u32))> = all
        .iter()
        .map(|o| (o.title.clone(), o.first_day.civil()))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("Planning".into(), (2026, 11, 2)),
            ("Planning (moved)".into(), (2026, 11, 17)),
            ("Planning".into(), (2026, 11, 30)),
        ],
        "the 9th is excluded, the 16th moved to the 17th, the 23rd cancelled"
    );
}

#[test]
fn an_event_across_midnight_shows_on_both_days() {
    let text = feed(
        "BEGIN:VEVENT\r\nUID:late\r\nSUMMARY:Release\r\nDTSTART:20261120T230000Z\r\n\
         DURATION:PT2H\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:edge\r\nSUMMARY:Ends at midnight\r\nDTSTART:20261121T220000Z\r\n\
         DTEND:20261122T000000Z\r\nEND:VEVENT\r\n",
    );
    let all = shown(&text, d(2026, 11, 20), d(2026, 11, 22), &Zone::Utc);
    let release = all.iter().find(|o| o.title == "Release").unwrap();
    assert_eq!(
        (release.first_day, release.last_day),
        (d(2026, 11, 20), d(2026, 11, 21))
    );
    assert!(release.covers(d(2026, 11, 21)));
    let edge = all.iter().find(|o| o.title == "Ends at midnight").unwrap();
    assert_eq!(
        (edge.first_day, edge.last_day),
        (d(2026, 11, 21), d(2026, 11, 21))
    );
}

#[test]
fn a_weekly_repeat_keeps_its_local_time_across_a_change_of_clocks() {
    let text = feed(
        "BEGIN:VEVENT\r\nUID:sync\r\nSUMMARY:Sync\r\n\
         DTSTART;TZID=Custom Standard Time:20261019T090000\r\n\
         DTEND;TZID=Custom Standard Time:20261019T093000\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:named\r\nSUMMARY:Berlin\r\n\
         DTSTART;TZID=Europe/Berlin:20260323T090000\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\nEND:VEVENT\r\n",
    );
    let all = shown(&text, d(2026, 10, 19), d(2026, 10, 26), &Zone::Utc);
    let starts: Vec<i64> = all
        .iter()
        .filter(|o| o.title == "Sync")
        .map(|o| o.start)
        .collect();
    assert_eq!(
        starts,
        vec![utc(2026, 10, 19, 7, 0), utc(2026, 10, 26, 8, 0)],
        "9:00 at +02:00, then 9:00 at +01:00 after the clocks go back on the 25th"
    );
    let berlin: Vec<i64> = shown(&text, d(2026, 3, 1), d(2026, 4, 30), &Zone::Utc)
        .iter()
        .filter(|o| o.title == "Berlin")
        .map(|o| o.start)
        .collect();
    assert_eq!(berlin, vec![utc(2026, 3, 23, 8, 0), utc(2026, 3, 30, 7, 0)]);
}

#[test]
fn a_floating_time_reads_in_the_zone_it_shows_in_and_folded_lines_join() {
    let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:f\r\nSUMMARY:Lunch with a ve\r\n ry long name\r\n\
                DTSTART:20261120T120000\r\nBEGIN:VALARM\r\nSUMMARY:Not the title\r\nEND:VALARM\r\n\
                END:VEVENT\r\nEND:VCALENDAR\r\n";
    let all = shown(text, d(2026, 11, 20), d(2026, 11, 20), &Zone::Fixed(3600));
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].title, "Lunch with a very long name");
    assert_eq!(all[0].start, utc(2026, 11, 20, 11, 0));
}

#[test]
fn durations_and_broken_lines_read_safely() {
    assert_eq!(duration("PT1H30M"), Some(5400));
    assert_eq!(duration("P1W"), Some(604_800));
    assert_eq!(duration("-PT15M"), Some(-900));
    assert_eq!(duration("1H"), None);
    let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:x\r\nDTSTART:garbage\r\nEND:VEVENT\r\n\
                BEGIN:VEVENT\r\nUID:y\r\nSUMMARY:Kept\r\nDTSTART;VALUE=DATE:20261120\r\n\
                RRULE:FREQ=SECONDLY\r\nEND:VEVENT\r\nnot a line\r\nEND:VCALENDAR";
    let all = shown(text, d(2026, 11, 1), d(2026, 12, 1), &Zone::Utc);
    assert_eq!(
        all.iter().map(|o| o.title.as_str()).collect::<Vec<_>>(),
        vec!["Kept"],
        "a rule more often than daily shows the event once"
    );
}

/// Runs `f`, failing if it takes longer than `most`, even in a debug build.
fn quickly<T>(most: std::time::Duration, f: impl FnOnce() -> T) -> T {
    let started = std::time::Instant::now();
    let out = f();
    let took = started.elapsed();
    assert!(took < most, "took {took:?}");
    out
}

#[test]
fn huge_values_from_a_feed_read_without_overflowing() {
    let most = MOST_DURATION;
    assert_eq!(duration("P9223372036854775807W"), Some(most));
    assert_eq!(duration("P99999999999999D"), Some(most));
    assert_eq!(duration("PT9300000000000000S"), Some(most));
    assert_eq!(duration("-P99999999999999D"), Some(-most));
    assert_eq!(
        duration("P99999999999999999999D"),
        None,
        "too long to read at all"
    );
    for length in [
        "DURATION:P9223372036854775807W",
        "DURATION:PT9300000000000000S",
        "DTEND:99991231T000000Z",
    ] {
        let text = feed(&format!(
            "BEGIN:VEVENT\r\nUID:long\r\nSUMMARY:Long\r\nDTSTART:20261120T090000Z\r\n\
             {length}\r\nRRULE:FREQ=YEARLY;INTERVAL=2147483647\r\nEND:VEVENT\r\n"
        ));
        let all = shown(&text, d(2026, 11, 20), d(2026, 11, 21), &Zone::Utc);
        assert_eq!(all.len(), 1, "{length}");
        assert_eq!(all[0].end - all[0].start, most * 1000, "{length}");
    }
    let text = feed(
        "BEGIN:VEVENT\r\nUID:days\r\nSUMMARY:Days\r\nDTSTART;VALUE=DATE:20261120\r\n\
         DURATION:P99999999999999D\r\nEND:VEVENT\r\n",
    );
    let all = shown(&text, d(2026, 11, 20), d(2026, 11, 21), &Zone::Utc);
    assert_eq!(
        all[0].last_day,
        d(2026, 11, 20).plus((most / 86_400 - 1) as i32)
    );
}

#[test]
fn a_count_far_in_the_past_is_counted_not_walked() {
    // 300 events from the year 0 with four billion repeats each took 11.7 s
    // to show in a release build when each was walked from its start.
    let one = "BEGIN:VEVENT\r\nUID:{n}\r\nSUMMARY:Old\r\nDTSTART;VALUE=DATE:00000101\r\n\
               RRULE:FREQ=DAILY;COUNT=4000000000\r\nEND:VEVENT\r\n";
    let events: String = (0..300)
        .map(|n| one.replace("{n}", &n.to_string()))
        .collect();
    let events = parse(&feed(&events)).events;
    let all = quickly(std::time::Duration::from_secs(2), || {
        occurrences(&events, d(2026, 11, 20), d(2026, 11, 26), &Zone::Utc)
    });
    assert_eq!(all.len(), 300 * 7, "each still shows every day");
}

#[test]
fn a_hostile_vtimezone_cant_hold_up_its_events() {
    let text = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Hostile\r\n\
        BEGIN:STANDARD\r\nDTSTART:00000101T030000\r\n\
        RRULE:FREQ=DAILY;BYMONTHDAY=1,15;COUNT=4000000000\r\n\
        TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\n\
        BEGIN:DAYLIGHT\r\nDTSTART:00000101T020000\r\nRRULE:FREQ=WEEKLY;INTERVAL=4294967295\r\n\
        TZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\n\
        BEGIN:DAYLIGHT\r\nDTSTART:00000101T020000\r\nRRULE:FREQ=MONTHLY;BYDAY=\u{c9}A\r\n\
        TZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n\
        BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Daily\r\nDTSTART;TZID=Hostile:20261101T090000\r\n\
        DURATION:PT1H\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let events = parse(text).events;
    let all = quickly(std::time::Duration::from_secs(5), || {
        occurrences(&events, d(2026, 11, 1), d(2026, 11, 30), &Zone::Utc)
    });
    assert_eq!(all.len(), 30);
}
