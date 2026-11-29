use super::super::fixture::*;
use super::*;
use crate::repeat::{MonthDay, RepeatFrom, Rule, Unit};
use crate::task::{Line, NoRepeat};
use crate::{BlockKind, Weekday, Weekdays};

const TODO: BlockKind = BlockKind::Check { done: false };
const MIN: i64 = 60_000;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn d(y: i32, m: u32, day: u32) -> Day {
    Day::from_civil(y, m, day).unwrap()
}

fn daily() -> Repeat {
    Repeat::new(Rule::new(1, Unit::Days).unwrap(), RepeatFrom::Due)
}

fn monthly_31(from: RepeatFrom) -> Repeat {
    Repeat::new(Rule::new(1, Unit::Months(MonthDay::On(31))).unwrap(), from)
}

fn due_of(lib: &Lib, id: TaskId) -> Option<(i32, u32, u32)> {
    lib.task(id).unwrap().due().map(Day::civil)
}

/// A library with one task due on `due` that repeats by `repeat`.
fn repeating(repeat: Repeat, due: Day) -> (Lib, TaskId) {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Water the plants", Some(due), t(1)).unwrap();
    lib.set_repeat(id, repeat, t(2));
    recorded(&mut lib);
    (lib, id)
}

/// Runs a session on `task` from `start` for `minutes`.
fn work(lib: &mut Lib, task: TaskId, start: i64, minutes: i64) {
    let _ = lib.focus_on_task(task, t(start));
    let _ = lib.stop_timer(t(start + minutes * MIN));
}

#[test]
fn a_check_records_a_completion_and_moves_the_date_in_one_batch() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));

    let done = lib.complete_repeat(id, d(2026, 11, 9), t(100)).unwrap();

    let task = lib.task(id).unwrap();
    assert_eq!(due_of(&lib, id), Some((2026, 11, 10)));
    assert!(!task.is_done(), "the task itself stays open");
    let batches = recorded(&mut lib);
    assert_eq!(batches.len(), 1, "one batch, saved whole or not at all");
    let completion = lib.completions_done()[0];
    assert_eq!(completion, done);
    assert_eq!((completion.task(), completion.day()), (id, d(2026, 11, 9)));
    assert_eq!(completion.due(), d(2026, 11, 9));
    assert!(batches[0].contains(&Change::Completion(completion)));
    assert!(matches!(batches[0][0], Change::Task(_)));
}

#[test]
fn a_task_that_doesnt_repeat_records_no_completion() {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Once", Some(d(2026, 11, 9)), t(1)).unwrap();
    recorded(&mut lib);
    assert_eq!(lib.complete_repeat(id, d(2026, 11, 9), t(2)), None);
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn five_checks_leave_five_completions_newest_first() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    for n in 0..5 {
        lib.complete_repeat(id, d(2026, 11, 9 + n), t(100 + i64::from(n)))
            .unwrap();
    }
    assert_eq!(due_of(&lib, id), Some((2026, 11, 14)));
    let days: Vec<u32> = lib
        .completions_done()
        .iter()
        .map(|c| c.day().civil().2)
        .collect();
    assert_eq!(days, [13, 12, 11, 10, 9]);
}

#[test]
fn a_late_task_records_one_completion_and_skips_the_missed_dates() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 1));
    lib.complete_repeat(id, d(2026, 11, 9), t(100)).unwrap();
    assert_eq!(due_of(&lib, id), Some((2026, 11, 10)));
    assert_eq!(lib.completions_done().len(), 1);
}

#[test]
fn a_monthly_task_on_the_31st_lands_right_in_both_modes() {
    for from in [RepeatFrom::Due, RepeatFrom::Finish] {
        let (mut lib, id) = repeating(monthly_31(from), d(2026, 1, 31));
        let mut dates = vec![];
        for n in 0..4 {
            let due = lib.task(id).unwrap().due().unwrap();
            lib.complete_repeat(id, due, t(100 + n)).unwrap();
            dates.push(due_of(&lib, id).unwrap());
        }
        assert_eq!(
            dates,
            [(2026, 2, 28), (2026, 3, 31), (2026, 4, 30), (2026, 5, 31)],
            "{from:?}"
        );
    }
}

#[test]
fn undo_restores_the_date_and_removes_the_completion_in_one_step() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 1));
    let done = lib.complete_repeat(id, d(2026, 11, 9), t(100)).unwrap();
    recorded(&mut lib);

    lib.undo_completion(done, t(200));

    assert_eq!(due_of(&lib, id), Some((2026, 11, 1)));
    assert!(lib.completions_done().is_empty());
    let batches = recorded(&mut lib);
    assert_eq!(batches.len(), 1, "one step");
    assert!(batches[0].contains(&Change::CompletionRemoved { id: done.id() }));
    assert!(matches!(batches[0][0], Change::Task(_)));

    lib.undo_completion(done, t(300));
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new(), "only once");
}

#[test]
fn a_clock_set_back_keeps_the_last_check_the_latest() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));

    let first = lib.complete_repeat(id, d(2026, 11, 9), t(1_000)).unwrap();
    let second = lib.complete_repeat(id, d(2026, 11, 10), t(500)).unwrap();

    assert!(second.done_at() > first.done_at());
    assert!(lib.can_undo(second));
    assert!(!lib.can_undo(first));
}

#[test]
fn only_the_latest_check_can_be_undone() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    let first = lib.complete_repeat(id, d(2026, 11, 9), t(100)).unwrap();
    let second = lib.complete_repeat(id, d(2026, 11, 10), t(200)).unwrap();
    recorded(&mut lib);

    assert!(!lib.can_undo(first));
    lib.undo_completion(first, t(300));
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
    assert_eq!(due_of(&lib, id), Some((2026, 11, 11)));

    lib.undo_completion(second, t(400));
    assert_eq!(due_of(&lib, id), Some((2026, 11, 10)));
    assert!(lib.can_undo(first), "the one before is next");
}

#[test]
fn undo_after_the_repeat_ended_still_restores_the_date() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    let done = lib.complete_repeat(id, d(2026, 11, 9), t(100)).unwrap();
    lib.end_repeat(id, t(150));
    lib.undo_completion(done, t(200));
    assert_eq!(due_of(&lib, id), Some((2026, 11, 9)));
    assert_eq!(
        lib.task(id).unwrap().repeat(),
        None,
        "the repeat stays ended"
    );
}

#[test]
fn a_deleted_task_hides_its_completions_and_brings_them_back() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    let done = lib.complete_repeat(id, d(2026, 11, 9), t(100)).unwrap();
    lib.delete_task(id, t(200));
    assert!(lib.completions_done().is_empty());
    assert!(!lib.can_undo(done));
    lib.restore_task(id, t(300)).unwrap();
    assert_eq!(lib.completions_done().len(), 1);
}

#[test]
fn skip_moves_the_date_and_records_nothing() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    lib.skip_repeat(id, d(2026, 11, 9), t(100));
    assert_eq!(due_of(&lib, id), Some((2026, 11, 10)));
    assert!(lib.completions_done().is_empty());
    let batches = recorded(&mut lib);
    assert_eq!(batches.len(), 1);
    assert!(matches!(batches[0][..], [Change::Task(_)]));
}

#[test]
fn skip_does_nothing_to_a_task_that_doesnt_repeat() {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Once", Some(d(2026, 11, 9)), t(1)).unwrap();
    recorded(&mut lib);
    lib.skip_repeat(id, d(2026, 11, 9), t(2));
    assert_eq!(due_of(&lib, id), Some((2026, 11, 9)));
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn end_repeat_keeps_the_task_and_its_due_date() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    lib.end_repeat(id, t(100));
    let task = lib.task(id).unwrap();
    assert_eq!(task.repeat(), None);
    assert!(task.is_live() && !task.is_done());
    assert_eq!(due_of(&lib, id), Some((2026, 11, 9)));
}

#[test]
fn a_repeating_task_is_never_marked_done() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    lib.set_task_done(id, true, t(100)).unwrap();
    assert!(!lib.task(id).unwrap().is_done());
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn clearing_the_due_date_ends_the_repeat() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    lib.set_due(id, None, t(100));
    assert_eq!(lib.task(id).unwrap().repeat(), None);
    lib.set_due(id, Some(d(2026, 11, 12)), t(200));
    assert_eq!(lib.task(id).unwrap().repeat(), None, "it doesn't come back");
}

#[test]
fn moving_the_due_date_keeps_the_repeat() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    lib.set_due(id, Some(d(2026, 11, 20)), t(100));
    assert_eq!(lib.task(id).unwrap().repeat(), Some(daily()));
}

#[test]
fn a_task_with_no_date_cant_repeat() {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Someday", None, t(1)).unwrap();
    recorded(&mut lib);
    assert_eq!(
        lib.task(id).unwrap().repeat_refused(),
        Some(NoRepeat::NoDate)
    );
    lib.set_repeat(id, daily(), t(2));
    assert_eq!(lib.task(id).unwrap().repeat(), None);
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn a_done_task_cant_repeat() {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Done", Some(d(2026, 11, 9)), t(1)).unwrap();
    lib.set_task_done(id, true, t(2)).unwrap();
    recorded(&mut lib);
    assert_eq!(lib.task(id).unwrap().repeat_refused(), Some(NoRepeat::Done));
    lib.set_repeat(id, daily(), t(3));
    assert_eq!(lib.task(id).unwrap().repeat(), None);
}

#[test]
fn a_task_joined_to_a_line_cant_repeat() {
    let mut lib = lib_with(&[(TODO, "Buy bread")]);
    let task = lib.promote_line(space_id(), id(1), NOW).unwrap();
    lib.set_due(task, Some(d(2026, 11, 9)), t(1));
    recorded(&mut lib);

    assert_eq!(
        lib.task(task).unwrap().repeat_refused(),
        Some(NoRepeat::OnLine)
    );
    lib.set_repeat(task, daily(), t(2));

    assert_eq!(lib.task(task).unwrap().repeat(), None);
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn a_task_that_left_its_line_still_cant_repeat_as_it_could_rejoin() {
    let left = Line::new(space_id(), id(1), false);
    let task = Task::from_stored(
        TaskId::from_bytes(&[3; 16]).unwrap(),
        "Buy bread".into(),
        None,
        Some(d(2026, 11, 9)),
        Some(left),
        t(1),
        t(1),
        None,
    )
    .unwrap();
    assert_eq!(task.joined_line(), None);
    assert_eq!(task.repeat_refused(), Some(NoRepeat::OnLine));
    assert_eq!(
        task.with_repeat(Some(daily())).repeat(),
        None,
        "a stored repeat on such a task ends as it loads"
    );
}

#[test]
fn an_estimate_is_set_and_cleared() {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Write", None, t(1)).unwrap();
    let forty = Estimate::from_minutes(40);
    lib.set_estimate(id, forty, t(2));
    assert_eq!(lib.task(id).unwrap().estimate(), forty);
    recorded(&mut lib);
    lib.set_estimate(id, forty, t(3));
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "the same estimate saves nothing"
    );
    lib.set_estimate(id, None, t(4));
    assert_eq!(lib.task(id).unwrap().estimate(), None);
}

#[test]
fn a_task_that_doesnt_repeat_counts_all_its_sessions() {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Write", None, t(1)).unwrap();
    let other = lib.add_task("Other", None, t(2)).unwrap();
    work(&mut lib, id, 10 * MIN, 25);
    work(&mut lib, other, 50 * MIN, 5);
    work(&mut lib, id, 100 * MIN, 15);
    assert_eq!(lib.time_worked_ms(id), 40 * MIN);
    assert_eq!(lib.time_worked_ms(other), 5 * MIN);
}

#[test]
fn time_worked_starts_from_zero_each_time_the_task_comes_back() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    work(&mut lib, id, 10 * MIN, 25);
    assert_eq!(lib.time_worked_ms(id), 25 * MIN);

    let done = lib
        .complete_repeat(id, d(2026, 11, 9), t(60 * MIN))
        .unwrap();
    assert_eq!(lib.time_worked_ms(id), 0, "this occurrence starts empty");
    assert_eq!(lib.history().len(), 1, "the earlier session stays");

    work(&mut lib, id, 90 * MIN, 10);
    assert_eq!(lib.time_worked_ms(id), 10 * MIN);

    lib.undo_completion(done, t(200 * MIN));
    assert_eq!(
        lib.time_worked_ms(id),
        35 * MIN,
        "undo puts the check's sessions back in this occurrence"
    );
}

#[test]
fn a_session_running_across_a_check_belongs_to_the_time_it_started_in() {
    let (mut lib, id) = repeating(daily(), d(2026, 11, 9));
    let _ = lib.focus_on_task(id, t(10 * MIN));
    lib.complete_repeat(id, d(2026, 11, 9), t(20 * MIN))
        .unwrap();
    let _ = lib.stop_timer(t(30 * MIN));
    assert_eq!(lib.time_worked_ms(id), 0);
}

#[test]
fn faded_times_list_the_next_three_of_each_open_repeating_task() {
    let today = d(2026, 11, 9);
    let (mut lib, id) = repeating(daily(), today.plus(1));
    lib.add_task("Once", Some(today.plus(1)), t(3)).unwrap();
    let weekly = lib.add_task("Report", Some(today), t(4)).unwrap();
    lib.set_repeat(
        weekly,
        Repeat::new(
            Rule::new(1, Unit::Weeks(Weekdays::of(Weekday::Monday))).unwrap(),
            RepeatFrom::Due,
        ),
        t(5),
    );

    let times: Vec<(&str, u32, u32)> = lib
        .faded_times(today, 3)
        .into_iter()
        .map(|(task, day)| (task.title(), day.civil().1, day.civil().2))
        .collect();

    assert_eq!(
        times,
        [
            ("Water the plants", 11, 11),
            ("Water the plants", 11, 12),
            ("Water the plants", 11, 13),
            ("Report", 11, 16),
            ("Report", 11, 23),
            ("Report", 11, 30),
        ]
    );
    assert_eq!(lib.tasks_open().len(), 3, "no copies were made");

    lib.end_repeat(id, t(6));
    assert_eq!(
        lib.faded_times(today, 3).len(),
        3,
        "an ended repeat fades out"
    );
}

#[test]
fn task_reminder_fires_once_and_never_double_fires_unless_rescheduled() {
    let utc = |day: Day, h: u16, m: u16| {
        Timestamp::from_millis(
            i64::from(day.days()) * 86_400_000 + i64::from(h) * 3_600_000 + i64::from(m) * 60_000,
        )
    };
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Take pills", None, t(10)).unwrap();
    lib.set_reminder(id, Some(crate::Reminder::at(t(1_000))), t(20));

    assert_eq!(lib.next_reminder_at(utc), Some(t(1_000)));
    assert!(lib.due_reminders(t(999), utc).is_empty());
    assert_eq!(lib.due_reminders(t(1_000), utc).len(), 1);
    assert_eq!(lib.upcoming_reminders(t(500), utc).len(), 1);

    assert!(lib.mark_reminded(id, t(1_000), t(1_050), t(1_050)));
    assert!(
        !lib.mark_reminded(id, t(1_000), t(1_100), t(1_100)),
        "never double-fires"
    );
    assert!(lib.due_reminders(t(2_000), utc).is_empty());
    assert_eq!(lib.next_reminder_at(utc), None);
    assert!(lib.task(id).unwrap().reminder_fired(utc));

    // Rescheduling to a new time re-arms the reminder.
    lib.set_reminder(id, Some(crate::Reminder::at(t(5_000))), t(1_200));
    assert!(!lib.task(id).unwrap().reminder_fired(utc));
    assert_eq!(lib.next_reminder_at(utc), Some(t(5_000)));
    assert_eq!(lib.due_reminders(t(5_000), utc).len(), 1);

    // Done or deleted tasks never surface as due reminders.
    lib.set_task_done(id, true, t(1_300)).unwrap();
    assert!(lib.due_reminders(t(9_000), utc).is_empty());
    assert_eq!(lib.next_reminder_at(utc), None);
}

#[test]
fn due_anchored_reminder_follows_due_date_edits_repeats_and_dst() {
    // Simulate a timezone with a +1h DST shift starting on 2026-11-10.
    let dst_day = d(2026, 11, 10);
    let local_to_ts = |day: Day, h: u16, m: u16| {
        let tz_offset_ms = if day >= dst_day { 3_600_000 } else { 0 };
        Timestamp::from_millis(
            i64::from(day.days()) * 86_400_000 + i64::from(h) * 3_600_000 + i64::from(m) * 60_000
                - tz_offset_ms,
        )
    };
    let first_day = d(2026, 11, 9);
    let (mut lib, id) = repeating(daily(), first_day);
    let on_due_9am = crate::Reminder::on_due(0, 9, 0).unwrap();
    lib.set_reminder(id, Some(on_due_9am), t(10));

    let remind_1 = local_to_ts(first_day, 9, 0);
    assert_eq!(
        lib.task(id).unwrap().reminder_time(local_to_ts),
        Some(remind_1)
    );
    assert!(lib.mark_reminded(id, remind_1, remind_1, remind_1));
    assert!(lib.task(id).unwrap().reminder_fired(local_to_ts));

    // Completing advances due +1 day across DST: resolves to exact local 09:00 and re-arms!
    let done = lib
        .complete_repeat(id, first_day, t(remind_1.as_millis() + 60_000))
        .unwrap();
    let remind_2 = local_to_ts(dst_day, 9, 0);
    let task = lib.task(id).unwrap();
    assert_eq!(task.reminder(), Some(on_due_9am));
    assert_eq!(task.reminder_time(local_to_ts), Some(remind_2));
    assert_eq!(task.reminded_at(), None);
    assert_eq!(task.pending_reminder(local_to_ts), Some(remind_2));

    // Undoing restores due and reminder back to the original day.
    lib.undo_completion(done, t(remind_1.as_millis() + 120_000));
    assert_eq!(
        lib.task(id).unwrap().reminder_time(local_to_ts),
        Some(remind_1)
    );

    // Skipping advances both due date and reminder to the next day.
    lib.skip_repeat(id, first_day, t(remind_1.as_millis() + 180_000));
    assert_eq!(
        lib.task(id).unwrap().reminder_time(local_to_ts),
        Some(remind_2)
    );

    // Manually moving due date also moves the due-anchored reminder and re-arms it.
    let friday = d(2026, 11, 13);
    lib.mark_reminded(id, remind_2, remind_2, remind_2);
    lib.set_due(id, Some(friday), t(remind_2.as_millis() + 60_000));
    assert_eq!(
        lib.task(id).unwrap().pending_reminder(local_to_ts),
        Some(local_to_ts(friday, 9, 0))
    );

    // Clearing the due date clears a due-anchored reminder cleanly.
    lib.set_due(id, None, t(remind_2.as_millis() + 120_000));
    assert_eq!(lib.task(id).unwrap().reminder(), None);
}
