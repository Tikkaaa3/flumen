use super::*;

fn d(y: i32, m: u32, day: u32) -> Day {
    Day::from_civil(y, m, day).unwrap()
}

fn rule(every: u16, unit: Unit) -> Rule {
    Rule::new(every, unit).unwrap()
}

fn due(rule: Rule) -> Repeat {
    Repeat::new(rule, RepeatFrom::Due)
}

fn finish(rule: Rule) -> Repeat {
    Repeat::new(rule, RepeatFrom::Finish)
}

fn weeks(days: &[Weekday]) -> Unit {
    Unit::Weeks(days.iter().fold(Weekdays::NONE, |set, day| set.with(*day)))
}

const WEEKDAYS: Unit = Unit::Weeks(Weekdays::WORK);

/// Checks the task on its due date `count` times, and lists the dates.
fn on_time(repeat: Repeat, first: Day, count: usize) -> Vec<(i32, u32, u32)> {
    let mut dates = vec![];
    let mut at = first;
    for _ in 0..count {
        at = repeat.next_due(at, at).unwrap();
        dates.push(at.civil());
    }
    dates
}

fn both(rule: Rule) -> [Repeat; 2] {
    [due(rule), finish(rule)]
}

#[test]
fn a_daily_task_checked_five_days_in_a_row_moves_a_day_each_time() {
    for repeat in both(rule(1, Unit::Days)) {
        assert_eq!(
            on_time(repeat, d(2026, 11, 28), 5),
            vec![
                (2026, 11, 29),
                (2026, 11, 30),
                (2026, 12, 1),
                (2026, 12, 2),
                (2026, 12, 3)
            ],
            "{repeat:?}"
        );
    }
}

#[test]
fn a_weekday_task_crosses_the_weekend() {
    for repeat in both(rule(1, WEEKDAYS)) {
        // 12 November 2026 is a Thursday.
        assert_eq!(
            on_time(repeat, d(2026, 11, 12), 4),
            vec![
                (2026, 11, 13),
                (2026, 11, 16),
                (2026, 11, 17),
                (2026, 11, 18)
            ],
            "{repeat:?}"
        );
    }
}

#[test]
fn a_weekday_task_checked_over_the_weekend_comes_back_on_monday() {
    // Due Friday the 13th, checked on Saturday and on Sunday.
    for repeat in both(rule(1, WEEKDAYS)) {
        for finished in [d(2026, 11, 14), d(2026, 11, 15)] {
            assert_eq!(
                repeat.next_due(d(2026, 11, 13), finished),
                Some(d(2026, 11, 16)),
                "{repeat:?} checked {finished:?}"
            );
        }
    }
}

#[test]
fn a_monthly_task_on_the_31st_keeps_its_day_through_a_leap_year() {
    let expected = vec![
        (2024, 2, 29),
        (2024, 3, 31),
        (2024, 4, 30),
        (2024, 5, 31),
        (2024, 6, 30),
        (2024, 7, 31),
        (2024, 8, 31),
        (2024, 9, 30),
        (2024, 10, 31),
        (2024, 11, 30),
        (2024, 12, 31),
        (2025, 1, 31),
        (2025, 2, 28),
        (2025, 3, 31),
    ];
    for repeat in both(rule(1, Unit::Months(MonthDay::On(31)))) {
        assert_eq!(on_time(repeat, d(2024, 1, 31), 14), expected, "{repeat:?}");
    }
}

#[test]
fn the_29th_and_30th_fall_back_only_in_shorter_months() {
    for repeat in both(rule(1, Unit::Months(MonthDay::On(30)))) {
        assert_eq!(
            on_time(repeat, d(2026, 1, 30), 3),
            vec![(2026, 2, 28), (2026, 3, 30), (2026, 4, 30)],
            "{repeat:?}"
        );
    }
    for repeat in both(rule(1, Unit::Months(MonthDay::On(29)))) {
        assert_eq!(
            on_time(repeat, d(2028, 1, 29), 3),
            vec![(2028, 2, 29), (2028, 3, 29), (2028, 4, 29)],
            "{repeat:?} in a leap year"
        );
        assert_eq!(
            on_time(repeat, d(2026, 1, 29), 2),
            vec![(2026, 2, 28), (2026, 3, 29)],
            "{repeat:?} in another year"
        );
    }
}

#[test]
fn the_last_day_of_the_month_is_each_months_own() {
    for repeat in both(rule(1, Unit::Months(MonthDay::Last))) {
        assert_eq!(
            on_time(repeat, d(2026, 1, 31), 4),
            vec![(2026, 2, 28), (2026, 3, 31), (2026, 4, 30), (2026, 5, 31)],
            "{repeat:?}"
        );
    }
}

#[test]
fn every_n_of_each_unit_counts_n_periods() {
    let cases = [
        (
            rule(3, Unit::Days),
            d(2026, 11, 9),
            vec![(2026, 11, 12), (2026, 11, 15), (2026, 11, 18)],
        ),
        (
            rule(2, weeks(&[Weekday::Monday])),
            d(2026, 11, 9),
            vec![(2026, 11, 23), (2026, 12, 7), (2026, 12, 21)],
        ),
        (
            rule(3, Unit::Months(MonthDay::On(15))),
            d(2026, 11, 15),
            vec![(2027, 2, 15), (2027, 5, 15), (2027, 8, 15)],
        ),
        (
            rule(2, Unit::Months(MonthDay::On(31))),
            d(2026, 12, 31),
            vec![(2027, 2, 28), (2027, 4, 30), (2027, 6, 30)],
        ),
        (
            rule(2, Unit::Years { month: 3, day: 14 }),
            d(2026, 3, 14),
            vec![(2028, 3, 14), (2030, 3, 14), (2032, 3, 14)],
        ),
    ];
    for (rule, first, expected) in cases {
        for repeat in both(rule) {
            assert_eq!(on_time(repeat, first, 3), expected, "{repeat:?}");
        }
    }
}

#[test]
fn chosen_weekdays_walk_the_week_and_skip_the_weeks_between() {
    let days = weeks(&[Weekday::Monday, Weekday::Wednesday, Weekday::Friday]);
    for repeat in both(rule(1, days)) {
        assert_eq!(
            on_time(repeat, d(2026, 11, 9), 4),
            vec![
                (2026, 11, 11),
                (2026, 11, 13),
                (2026, 11, 16),
                (2026, 11, 18)
            ],
            "{repeat:?}"
        );
    }
    for repeat in both(rule(2, days)) {
        assert_eq!(
            on_time(repeat, d(2026, 11, 11), 3),
            vec![(2026, 11, 13), (2026, 11, 23), (2026, 11, 25)],
            "{repeat:?} every other week"
        );
    }
}

#[test]
fn a_yearly_task_on_29_february_uses_the_28th_in_other_years() {
    for repeat in both(rule(1, Unit::Years { month: 2, day: 29 })) {
        assert_eq!(
            on_time(repeat, d(2024, 2, 29), 5),
            vec![
                (2025, 2, 28),
                (2026, 2, 28),
                (2027, 2, 28),
                (2028, 2, 29),
                (2029, 2, 28)
            ],
            "{repeat:?}"
        );
    }
}

#[test]
fn a_late_task_from_its_due_date_skips_to_the_next_date_after_today() {
    let daily = due(rule(1, Unit::Days));
    assert_eq!(
        daily.next_due(d(2026, 11, 1), d(2026, 11, 9)),
        Some(d(2026, 11, 10))
    );
    let every_third = due(rule(3, Unit::Days));
    assert_eq!(
        every_third.next_due(d(2026, 11, 1), d(2026, 11, 9)),
        Some(d(2026, 11, 10)),
        "1, 4, 7, then 10 keeps the series"
    );
    assert_eq!(
        every_third.next_due(d(2026, 11, 1), d(2026, 11, 10)),
        Some(d(2026, 11, 13)),
        "a date that falls on today is not after today"
    );
    let mondays = due(rule(1, weeks(&[Weekday::Monday])));
    assert_eq!(
        mondays.next_due(d(2026, 11, 2), d(2026, 11, 18)),
        Some(d(2026, 11, 23)),
        "a Monday report stays on Mondays"
    );
    let monthly = due(rule(1, Unit::Months(MonthDay::On(31))));
    assert_eq!(
        monthly.next_due(d(2026, 1, 31), d(2026, 4, 30)),
        Some(d(2026, 5, 31)),
        "the 31st comes back after the months missed"
    );
    let yearly = due(rule(1, Unit::Years { month: 2, day: 29 }));
    assert_eq!(
        yearly.next_due(d(2024, 2, 29), d(2027, 6, 1)),
        Some(d(2028, 2, 29))
    );
}

#[test]
fn a_late_task_from_when_you_finish_counts_from_the_day_it_was_checked() {
    let water = finish(rule(3, Unit::Days));
    assert_eq!(
        water.next_due(d(2026, 11, 1), d(2026, 11, 9)),
        Some(d(2026, 11, 12))
    );
    let mondays = finish(rule(2, weeks(&[Weekday::Monday])));
    assert_eq!(
        mondays.next_due(d(2026, 11, 2), d(2026, 11, 18)),
        Some(d(2026, 11, 30)),
        "two weeks on from the week it was checked in"
    );
    let monthly = finish(rule(1, Unit::Months(MonthDay::On(15))));
    assert_eq!(
        monthly.next_due(d(2026, 1, 15), d(2026, 4, 20)),
        Some(d(2026, 5, 15))
    );
    let yearly = finish(rule(1, Unit::Years { month: 12, day: 31 }));
    assert_eq!(
        yearly.next_due(d(2026, 12, 31), d(2027, 1, 1)),
        Some(d(2027, 12, 31)),
        "a day late doesn't cost a year"
    );
}

#[test]
fn checking_early_moves_on_from_the_date_just_done() {
    let monthly = rule(1, Unit::Months(MonthDay::On(15)));
    for repeat in both(monthly) {
        assert_eq!(
            repeat.next_due(d(2026, 11, 15), d(2026, 11, 10)),
            Some(d(2026, 12, 15)),
            "{repeat:?}"
        );
    }
    let fridays = rule(1, weeks(&[Weekday::Friday]));
    for repeat in both(fridays) {
        assert_eq!(
            repeat.next_due(d(2026, 11, 13), d(2026, 11, 11)),
            Some(d(2026, 11, 20)),
            "{repeat:?}"
        );
    }
    assert_eq!(
        due(rule(3, Unit::Days)).next_due(d(2026, 11, 20), d(2026, 11, 9)),
        Some(d(2026, 11, 23)),
        "from the due date, the series goes on from the due date"
    );
    assert_eq!(
        finish(rule(3, Unit::Days)).next_due(d(2026, 11, 20), d(2026, 11, 9)),
        Some(d(2026, 11, 12)),
        "from when you finish, the days count from the check"
    );
}

#[test]
fn skipping_takes_the_next_date_of_the_series_in_both_modes() {
    let weekly = rule(1, weeks(&[Weekday::Monday]));
    for repeat in both(weekly) {
        assert_eq!(
            repeat.skip(d(2026, 11, 9), d(2026, 11, 9)),
            Some(d(2026, 11, 16)),
            "{repeat:?} on the day"
        );
        assert_eq!(
            repeat.skip(d(2026, 11, 2), d(2026, 11, 18)),
            Some(d(2026, 11, 23)),
            "{repeat:?} late"
        );
        assert_eq!(
            repeat.skip(d(2026, 11, 16), d(2026, 11, 9)),
            Some(d(2026, 11, 23)),
            "{repeat:?} early"
        );
    }
}

#[test]
fn the_next_times_follow_the_current_one_without_changing_it() {
    let daily = due(rule(1, Unit::Days));
    assert_eq!(
        daily.next_times(d(2026, 11, 10), d(2026, 11, 9), 3),
        vec![d(2026, 11, 11), d(2026, 11, 12), d(2026, 11, 13)],
        "after the due date when it is ahead"
    );
    assert_eq!(
        daily.next_times(d(2026, 11, 1), d(2026, 11, 9), 3),
        vec![d(2026, 11, 10), d(2026, 11, 11), d(2026, 11, 12)],
        "after today when it is late"
    );
    let water = finish(rule(3, Unit::Days));
    assert_eq!(
        water.next_times(d(2026, 11, 10), d(2026, 11, 9), 2),
        vec![d(2026, 11, 13), d(2026, 11, 16)],
        "taking it to be checked on its due date"
    );
    let monthly = due(rule(1, Unit::Months(MonthDay::On(31))));
    assert_eq!(
        monthly.next_times(d(2026, 1, 31), d(2026, 1, 31), 3),
        vec![d(2026, 2, 28), d(2026, 3, 31), d(2026, 4, 30)],
        "each counts from the chosen day, not the clamped one before it"
    );
}

#[test]
fn rrule_text_is_written_as_rfc_5545_says() {
    let cases = [
        (rule(1, Unit::Days), "FREQ=DAILY"),
        (rule(3, Unit::Days), "FREQ=DAILY;INTERVAL=3"),
        (rule(1, WEEKDAYS), "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"),
        (
            rule(2, weeks(&[Weekday::Sunday, Weekday::Monday])),
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,SU",
        ),
        (
            rule(1, Unit::Months(MonthDay::On(15))),
            "FREQ=MONTHLY;BYMONTHDAY=15",
        ),
        (
            rule(1, Unit::Months(MonthDay::On(28))),
            "FREQ=MONTHLY;BYMONTHDAY=28",
        ),
        (
            rule(1, Unit::Months(MonthDay::On(29))),
            "FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1",
        ),
        (
            rule(1, Unit::Months(MonthDay::On(30))),
            "FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1",
        ),
        (
            rule(4, Unit::Months(MonthDay::On(31))),
            "FREQ=MONTHLY;INTERVAL=4;BYMONTHDAY=28,29,30,31;BYSETPOS=-1",
        ),
        (
            rule(1, Unit::Months(MonthDay::Last)),
            "FREQ=MONTHLY;BYMONTHDAY=-1",
        ),
        (
            rule(1, Unit::Years { month: 3, day: 14 }),
            "FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=14",
        ),
        (
            rule(1, Unit::Years { month: 1, day: 31 }),
            "FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=31",
        ),
        (
            rule(2, Unit::Years { month: 2, day: 29 }),
            "FREQ=YEARLY;INTERVAL=2;BYMONTH=2;BYMONTHDAY=28,29;BYSETPOS=-1",
        ),
    ];
    for (rule, text) in cases {
        assert_eq!(rule.rrule(), text);
        assert_eq!(Rule::parse(text), Some(rule), "{text} reads back");
    }
}

#[test]
fn every_rule_reads_back_as_itself() {
    let mut units = vec![Unit::Days, Unit::Months(MonthDay::Last)];
    units.extend((1..=31).map(|day| Unit::Months(MonthDay::On(day))));
    units.extend((1..128).map(|bits| {
        Unit::Weeks(
            Weekday::ALL
                .into_iter()
                .filter(|day| bits & (1 << day.index()) != 0)
                .fold(Weekdays::NONE, Weekdays::with),
        )
    }));
    for month in 1..=12u8 {
        for day in 1..=days_in_month(2024, u32::from(month)) as u8 {
            units.push(Unit::Years { month, day });
        }
    }
    for unit in units {
        for every in [1, 2, MOST_EVERY] {
            let rule = rule(every, unit);
            assert_eq!(Rule::parse(&rule.rrule()), Some(rule), "{}", rule.rrule());
        }
    }
}

#[test]
fn text_flumen_cant_follow_exactly_is_unreadable() {
    for bad in [
        "",
        "nonsense",
        "FREQ=HOURLY",
        "FREQ=DAILY;INTERVAL=0",
        "FREQ=DAILY;INTERVAL=1000",
        "FREQ=DAILY;INTERVAL=-2",
        "FREQ=DAILY;INTERVAL=+2",
        "FREQ=DAILY;FREQ=DAILY",
        "FREQ=DAILY;COUNT=5",
        "FREQ=DAILY;UNTIL=20270101",
        "FREQ=DAILY;BYDAY=MO",
        "INTERVAL=2",
        "FREQ=WEEKLY",
        "FREQ=WEEKLY;BYDAY=",
        "FREQ=WEEKLY;BYDAY=XX",
        "FREQ=WEEKLY;BYDAY=1MO",
        "FREQ=MONTHLY",
        "FREQ=MONTHLY;BYMONTHDAY=0",
        "FREQ=MONTHLY;BYMONTHDAY=32",
        "FREQ=MONTHLY;BYMONTHDAY=-2",
        "FREQ=MONTHLY;BYMONTHDAY=28,29",
        "FREQ=MONTHLY;BYMONTHDAY=29,30;BYSETPOS=-1",
        "FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=1",
        "FREQ=YEARLY",
        "FREQ=YEARLY;BYMONTH=2",
        "FREQ=YEARLY;BYMONTH=13;BYMONTHDAY=1",
        "FREQ=YEARLY;BYMONTH=4;BYMONTHDAY=31",
        "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29",
        "FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=28,29;BYSETPOS=-1",
        "FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=-1",
    ] {
        assert_eq!(Rule::parse(bad), None, "{bad:?}");
    }
    assert_eq!(Repeat::from_stored("not a rule", "due"), None);
    assert_eq!(Repeat::from_stored("FREQ=DAILY", "whenever"), None);
    assert_eq!(
        Repeat::from_stored("FREQ=DAILY", "finish"),
        Some(finish(rule(1, Unit::Days)))
    );
}

#[test]
fn a_rule_refuses_what_no_calendar_has() {
    assert_eq!(Rule::new(0, Unit::Days), None);
    assert_eq!(Rule::new(MOST_EVERY + 1, Unit::Days), None);
    assert_eq!(Rule::new(1, Unit::Weeks(Weekdays::NONE)), None);
    assert_eq!(Rule::new(1, Unit::Months(MonthDay::On(0))), None);
    assert_eq!(Rule::new(1, Unit::Months(MonthDay::On(32))), None);
    assert_eq!(Rule::new(1, Unit::Years { month: 0, day: 1 }), None);
    assert_eq!(Rule::new(1, Unit::Years { month: 4, day: 31 }), None);
    assert_eq!(Rule::new(1, Unit::Years { month: 2, day: 30 }), None);
}
