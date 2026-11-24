use super::fixture::*;
use super::*;
use crate::{Day, Repeat, RepeatFrom, Rule, TagColor, Task, TaskId, Unit};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn today() -> Day {
    Day::from_civil(2026, 11, 24).unwrap()
}

/// A library whose board has its starting columns.
fn board() -> (Lib, [ColumnId; 3]) {
    let mut lib = lib_with(&[(P, "")]);
    lib.set_tasks_board(true, NOW);
    let ids: Vec<ColumnId> = lib.board_columns().iter().map(|c| c.id()).collect();
    recorded(&mut lib);
    (lib, [ids[0], ids[1], ids[2]])
}

fn names(lib: &Lib) -> Vec<(String, bool)> {
    lib.board_columns()
        .iter()
        .map(|c| (c.title().to_owned(), c.is_done()))
        .collect()
}

fn cards(lib: &Lib, column: ColumnId) -> Vec<&str> {
    lib.column_cards(column)
        .into_iter()
        .map(Task::title)
        .collect()
}

fn done(lib: &Lib, id: TaskId) -> bool {
    lib.task(id).unwrap().is_done()
}

#[test]
fn the_board_starts_with_to_do_doing_and_done_once() {
    let mut lib = lib_with(&[(P, "")]);
    assert!(lib.board_columns().is_empty(), "no board until it shows");
    lib.set_tasks_board(true, NOW);
    assert!(lib.ui().tasks_board());
    assert_eq!(
        names(&lib),
        [
            ("To do".into(), false),
            ("Doing".into(), false),
            ("Done".into(), true)
        ]
    );
    let saved = recorded(&mut lib);
    let columns = saved
        .iter()
        .flatten()
        .filter(|c| matches!(c, Change::Column(_)))
        .count();
    assert_eq!(columns, 3, "each column is saved");
    lib.set_tasks_board(false, NOW);
    lib.set_tasks_board(true, NOW);
    assert_eq!(lib.board_columns().len(), 3, "showing it again adds none");
}

#[test]
fn the_list_and_the_board_never_share_a_task() {
    let (mut lib, [todo, _, done_col]) = board();
    let listed = lib.add_task("Listed", Some(today()), t(2)).unwrap();
    let card = lib.add_card(todo, "Carded", t(3)).unwrap();
    let due_card = lib.add_card(todo, "Due card", t(4)).unwrap();
    lib.set_due(due_card, Some(today()), t(5));
    let ids = |tasks: Vec<&Task>| tasks.into_iter().map(Task::id).collect::<Vec<_>>();
    assert_eq!(ids(lib.tasks_open()), [listed]);
    assert_eq!(ids(lib.tasks_today(today())), [listed]);
    assert!(cards(&lib, todo).contains(&"Carded"));
    assert!(
        lib.column_cards(todo)
            .iter()
            .all(|task| task.id() != listed)
    );
    lib.set_task_done(card, true, t(6)).unwrap();
    assert!(
        lib.tasks_done().is_empty(),
        "a checked card isn't in the list's Done"
    );
    assert_eq!(cards(&lib, done_col), ["Carded"]);
}

#[test]
fn a_card_added_to_a_column_goes_to_its_bottom() {
    let (mut lib, [todo, doing, done_col]) = board();
    lib.add_card(todo, "a", t(2)).unwrap();
    lib.add_card(todo, "b", t(3)).unwrap();
    lib.add_card(doing, "c", t(4)).unwrap();
    assert_eq!(cards(&lib, todo), ["a", "b"]);
    assert_eq!(cards(&lib, doing), ["c"]);
    let finished = lib.add_card(done_col, "d", t(5)).unwrap();
    assert!(done(&lib, finished), "a card added to Done is checked");
    assert_eq!(lib.add_card(todo, "  ", t(6)), None);
}

#[test]
fn moving_a_card_places_it_and_checks_it_by_its_column() {
    let (mut lib, [todo, doing, done_col]) = board();
    let a = lib.add_card(todo, "a", t(2)).unwrap();
    lib.add_card(todo, "b", t(3)).unwrap();
    lib.add_card(todo, "c", t(4)).unwrap();
    lib.move_card(a, todo, 2, today(), t(5));
    assert_eq!(cards(&lib, todo), ["b", "c", "a"]);
    lib.move_card(a, todo, 0, today(), t(6));
    assert_eq!(cards(&lib, todo), ["a", "b", "c"]);
    lib.move_card(a, doing, 0, today(), t(7));
    assert_eq!(cards(&lib, doing), ["a"]);
    assert!(!done(&lib, a));
    lib.move_card(a, done_col, 0, today(), t(8));
    assert!(done(&lib, a), "into Done is checked");
    lib.move_card(a, todo, 1, today(), t(9));
    assert!(!done(&lib, a), "out of Done is unchecked");
    assert_eq!(cards(&lib, todo), ["b", "a", "c"]);
}

#[test]
fn checking_a_card_moves_it_to_done_and_back() {
    let (mut lib, [todo, doing, done_col]) = board();
    lib.add_card(todo, "first", t(2)).unwrap();
    let a = lib.add_card(doing, "a", t(3)).unwrap();
    lib.set_task_done(a, true, t(4)).unwrap();
    assert_eq!(cards(&lib, done_col), ["a"]);
    lib.set_task_done(a, false, t(5)).unwrap();
    assert_eq!(
        cards(&lib, todo),
        ["a", "first"],
        "back at the top of the first column"
    );
}

#[test]
fn a_board_without_a_done_column_checks_in_place() {
    let (mut lib, [todo, _, done_col]) = board();
    lib.set_done_column(done_col, false, t(2));
    assert!(lib.done_column().is_none());
    let a = lib.add_card(todo, "a", t(3)).unwrap();
    lib.set_task_done(a, true, t(4)).unwrap();
    assert!(done(&lib, a));
    assert_eq!(cards(&lib, todo), ["a"]);
}

#[test]
fn one_column_counts_as_done_and_its_cards_follow() {
    let (mut lib, [todo, doing, done_col]) = board();
    let a = lib.add_card(doing, "a", t(2)).unwrap();
    let b = lib.add_card(done_col, "b", t(3)).unwrap();
    lib.set_done_column(doing, true, t(4));
    assert_eq!(lib.done_column().map(Column::id), Some(doing));
    assert!(
        !lib.column(done_col).unwrap().is_done(),
        "the last one stops counting"
    );
    assert!(done(&lib, a), "cards in the new done column are checked");
    assert!(!done(&lib, b), "cards in the old one are unchecked");
    let _ = todo;
}

#[test]
fn a_repeating_card_moved_to_done_takes_its_next_date() {
    let (mut lib, [todo, doing, done_col]) = board();
    let a = lib.add_card(doing, "water plants", t(2)).unwrap();
    lib.set_due(a, Some(today()), t(3));
    lib.set_repeat(
        a,
        Repeat::new(Rule::new(1, Unit::Days).unwrap(), RepeatFrom::Due),
        t(4),
    );
    let completion = lib.move_card(a, done_col, 0, today(), t(5));
    assert!(completion.is_some(), "a check is recorded");
    let task = lib.task(a).unwrap();
    assert!(!task.is_done(), "a repeating task stays open");
    assert_eq!(task.due(), Some(today().plus(1)));
    assert_eq!(cards(&lib, todo), ["water plants"]);
}

#[test]
fn columns_are_added_renamed_and_moved() {
    let (mut lib, [todo, _, _]) = board();
    let review = lib.add_column("Review", t(2)).unwrap();
    assert_eq!(names(&lib).last().unwrap().0, "Review");
    lib.rename_column(review, "  In review ", t(3));
    lib.rename_column(review, "   ", t(4));
    assert_eq!(lib.column(review).unwrap().title(), "In review");
    lib.move_column(review, 0, t(5));
    assert_eq!(names(&lib)[0].0, "In review");
    lib.move_column(todo, 3, t(6));
    let order: Vec<String> = names(&lib).into_iter().map(|(n, _)| n).collect();
    assert_eq!(order, ["In review", "Doing", "Done", "To do"]);
}

#[test]
fn deleting_a_column_moves_its_cards_and_undo_brings_it_back() {
    let (mut lib, [todo, doing, done_col]) = board();
    lib.add_card(todo, "x", t(2)).unwrap();
    let a = lib.add_card(doing, "a", t(3)).unwrap();
    let b = lib.add_card(doing, "b", t(4)).unwrap();
    let deleted = lib.delete_column(doing, Some(done_col), t(5)).unwrap();
    assert_eq!(lib.board_columns().len(), 2);
    assert_eq!(cards(&lib, done_col), ["a", "b"]);
    assert!(
        done(&lib, a) && done(&lib, b),
        "moved into Done, they are checked"
    );
    lib.undo_delete_column(&deleted, t(6));
    assert_eq!(lib.board_columns().len(), 3);
    assert_eq!(cards(&lib, doing), ["a", "b"]);
    assert!(!done(&lib, a) && !done(&lib, b));
}

#[test]
fn deleting_a_column_can_trash_its_cards() {
    let (mut lib, [todo, doing, _]) = board();
    let a = lib.add_card(doing, "a", t(2)).unwrap();
    let deleted = lib.delete_column(doing, None, t(3)).unwrap();
    assert!(deleted.trashed);
    assert!(!lib.task(a).unwrap().is_live());
    lib.undo_delete_column(&deleted, t(4));
    assert!(lib.task(a).unwrap().is_live());
    assert_eq!(cards(&lib, doing), ["a"]);
    let _ = todo;
}

#[test]
fn the_last_column_stays() {
    let (mut lib, [todo, doing, done_col]) = board();
    assert!(lib.delete_column(doing, None, t(2)).is_some());
    assert!(lib.delete_column(done_col, None, t(3)).is_some());
    assert_eq!(lib.delete_column(todo, None, t(4)), None);
    assert_eq!(lib.board_columns().len(), 1);
}

#[test]
fn a_card_restored_after_its_column_went_lands_on_the_first_column() {
    let (mut lib, [todo, doing, _]) = board();
    let a = lib.add_card(doing, "a", t(2)).unwrap();
    lib.delete_task(a, t(3));
    lib.delete_column(doing, None, t(4)).unwrap();
    lib.restore_task(a, t(5)).unwrap();
    assert_eq!(cards(&lib, todo), ["a"]);
}

#[test]
fn a_card_is_saved_with_its_place() {
    let (mut lib, [todo, _, _]) = board();
    lib.add_card(todo, "a", t(2)).unwrap();
    let saved = recorded(&mut lib);
    let card = saved.iter().flatten().find_map(|c| match c {
        Change::Task(task) => task.card().cloned(),
        _ => None,
    });
    assert_eq!(card.map(|c| c.column()), Some(todo));
}

#[test]
fn a_card_knows_since_when_it_is_in_its_column() {
    let (mut lib, [todo, doing, _]) = board();
    let card = lib.add_card(todo, "Paint", t(1_000)).unwrap();
    let since = |lib: &Lib| lib.task(card).unwrap().card().unwrap().since();
    assert_eq!(since(&lib), Some(t(1_000)));
    lib.move_card(card, todo, 0, today(), t(2_000));
    assert_eq!(
        since(&lib),
        Some(t(1_000)),
        "moving within the column keeps it"
    );
    lib.move_card(card, doing, 0, today(), t(3_000));
    assert_eq!(since(&lib), Some(t(3_000)), "a new column starts it again");
}

#[test]
fn a_card_holds_a_description_a_checklist_and_a_colour() {
    let (mut lib, [todo, _, _]) = board();
    let card = lib.add_card(todo, "Paint", NOW).unwrap();
    lib.set_card_description(card, "\nTwo coats.\n\nWhite.\n\n", NOW);
    assert_eq!(
        lib.task(card).unwrap().description(),
        "Two coats.\n\nWhite."
    );
    assert!(lib.add_card_step(card, "Buy paint", NOW));
    assert!(lib.add_card_step(card, "Sand", NOW));
    assert!(
        !lib.add_card_step(card, "  ", NOW),
        "a blank step is refused"
    );
    lib.set_card_step_done(card, 0, true, NOW);
    lib.rename_card_step(card, 1, "Sand the walls", NOW);
    assert_eq!(lib.task(card).unwrap().steps_done(), (1, 2));
    lib.move_card_step(card, 1, 0, NOW);
    assert_eq!(lib.task(card).unwrap().steps()[0].text(), "Sand the walls");
    lib.rename_card_step(card, 0, "", NOW);
    assert_eq!(
        lib.task(card).unwrap().steps_done(),
        (1, 1),
        "blank text removes a step"
    );
    lib.set_card_cover(card, Some(TagColor::Teal), NOW);
    assert_eq!(lib.task(card).unwrap().cover(), Some(TagColor::Teal));
    let saved = recorded(&mut lib);
    assert!(!saved.is_empty(), "each edit is saved");
}

#[test]
fn labels_go_on_cards_and_leave_them_when_deleted() {
    let (mut lib, [todo, _, _]) = board();
    let card = lib.add_card(todo, "Paint", NOW).unwrap();
    let home = lib.add_label("Home", None, NOW).unwrap();
    let urgent = lib.add_label("Urgent", Some(TagColor::Red), NOW).unwrap();
    assert!(lib.add_label(" ", None, NOW).is_none());
    assert_eq!(
        lib.label(home).unwrap().color(),
        TagColor::ALL[0],
        "the palette's first"
    );
    lib.toggle_card_label(card, urgent, NOW);
    lib.toggle_card_label(card, home, NOW);
    let titles = |lib: &Lib| -> Vec<String> {
        lib.card_labels(card)
            .iter()
            .map(|l| l.title().to_owned())
            .collect()
    };
    assert_eq!(titles(&lib), ["Urgent", "Home"], "in the order put on");
    lib.toggle_card_label(card, urgent, NOW);
    assert_eq!(titles(&lib), ["Home"]);
    lib.rename_label(home, "House", NOW);
    assert_eq!(titles(&lib), ["House"]);
    lib.delete_label(home, NOW);
    assert!(lib.task(card).unwrap().labels().is_empty());
    assert_eq!(lib.board_labels().len(), 1);
}

#[test]
fn clearing_the_done_column_can_be_taken_back() {
    let (mut lib, [todo, _, done_column]) = board();
    let a = lib.add_card(done_column, "A", NOW).unwrap();
    let b = lib.add_card(done_column, "B", NOW).unwrap();
    let open = lib.add_card(todo, "Open", NOW).unwrap();
    let cleared = lib.clear_done_cards(t(5_000));
    assert_eq!(cleared, [a, b]);
    assert!(cards(&lib, done_column).is_empty());
    assert!(lib.task(open).unwrap().is_live(), "other columns stay");
    lib.restore_cards(&cleared, t(6_000));
    assert_eq!(cards(&lib, done_column), ["A", "B"]);
    assert!(done(&lib, a) && done(&lib, b));
}
