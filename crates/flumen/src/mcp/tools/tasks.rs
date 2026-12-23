//! `tasks`, `create_task`, and `update_task`: the task list and the
//! board, with a card's column, description, checklist, estimate, repeat,
//! and labels, and the notes linked to either.
//!
//! The list and the board never mix: a task made without a card's fields
//! goes on the list, and one made with them is a card on the board.

use flumen_model::{
    ColumnId, Day, Estimate, LabelId, MonthDay, Reminder, Repeat, RepeatFrom, Rule, SpaceId,
    TagColor, Task, TaskId, Timestamp, Unit, Weekdays,
};
use serde_json::{Map, Value, json};

use super::organize::{notes_arg, unchanged};
use super::{
    Call, Host, Reply, bool_arg, call_text, day_text, full, keep_after, keep_before, parse_day,
    require_read, require_tasks, stamp, str_arg, text,
};
use crate::shell::AppLibrary;

pub(super) fn tasks<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_tasks(&call.settings)?;
    let column = str_arg(args, "column");
    let label = str_arg(args, "label");
    // Only cards have a column or a label, so either one means the board,
    // whether `view` is left out or says all.
    let view = match (str_arg(args, "view"), column.or(label)) {
        (None | Some("all"), Some(_)) => "board",
        (Some(view), _) => view,
        (None, None) => "all",
    };
    let include_done = bool_arg(args, "include_done");
    let detail = full(args);
    let today = host.today();
    let out = host.lib(|lib| -> Result<Value, String> {
        if view != "board" {
            if column.is_some() || label.is_some() {
                return Err(format!(
                    "view: column and label narrow the board's cards, which {view:?} leaves out; use view: \"board\""
                ));
            }
            let mut tasks: Vec<&Task> = match view {
                "today" => lib.tasks_today(today),
                "upcoming" => lib.tasks_upcoming(today),
                _ => lib.tasks_open(),
            };
            if include_done && view == "all" {
                tasks.extend(lib.tasks_done());
            }
            let tasks: Vec<Value> = tasks
                .into_iter()
                .filter(|task| task_shows(lib, call, task))
                .map(|task| task_entry(lib, call, task, detail))
                .collect();
            // Board cards stay off the list, as in the app's Today and
            // Upcoming. Those views give the open cards due then beside
            // it, so nothing due is missed; the whole list says how many
            // open cards there are, so an agent knows to ask for the board.
            let columns = lib.board_columns();
            let open: Vec<&Task> = columns
                .iter()
                .filter(|col| !col.is_done())
                .flat_map(|col| lib.column_cards(col.id()))
                .filter(|card| task_shows(lib, call, card))
                .collect();
            let mut out = json!({ "view": view, "tasks": tasks });
            let due_then = |card: &&Task| match view {
                "today" => card.due().is_some_and(|due| due <= today),
                _ => card.due().is_some_and(|due| due > today),
            };
            match view {
                "today" | "upcoming" => {
                    let mut due: Vec<&Task> = open.into_iter().filter(due_then).collect();
                    due.sort_by_key(|card| (card.due(), card.created_at(), card.id()));
                    if !due.is_empty() {
                        out["board"] = json!(
                            due.into_iter()
                                .map(|card| task_entry(lib, call, card, detail))
                                .collect::<Vec<_>>()
                        );
                    }
                }
                _ if !open.is_empty() => {
                    out["board_cards"] = json!(open.len());
                    out["see_board"] = json!("view: \"board\" lists them");
                }
                _ => {}
            }
            return Ok(out);
        }
        let columns = lib.board_columns();
        let wanted = match column {
            Some(name) => Some(column_named(lib, name)?),
            None => None,
        };
        let label = match label {
            Some(name) => Some(label_named(lib, name).ok_or_else(|| {
                format!(
                    "label: no label {name:?}; the board's labels are {}",
                    names(lib.board_labels().iter().map(|l| l.title()))
                )
            })?),
            None => None,
        };
        let mut cards = vec![];
        let mut listed = vec![];
        for col in &columns {
            let held: Vec<&Task> = lib
                .column_cards(col.id())
                .into_iter()
                .filter(|card| label.is_none_or(|label| card.labels().contains(&label)))
                .filter(|card| task_shows(lib, call, card))
                .collect();
            let mut entry = json!({ "name": col.title(), "cards": held.len() });
            if col.is_done() {
                entry["done_column"] = json!(true);
            }
            listed.push(entry);
            // The done column's cards come only when asked for.
            let shown = match wanted {
                Some(id) => id == col.id(),
                None => include_done || !col.is_done(),
            };
            if shown {
                cards.extend(
                    held.into_iter()
                        .map(|card| task_entry(lib, call, card, detail)),
                );
            }
        }
        let mut out = json!({ "view": "board", "columns": listed, "tasks": cards });
        let labels = labels_listed(lib);
        if !labels.is_empty() {
            out["labels"] = json!(labels);
        }
        Ok(out)
    })?;
    Ok(text(out))
}

/// A task's title as this connection may read it: a link in its checklist
/// line to a note it can't see doesn't give that note's title.
pub(super) fn task_title(lib: &AppLibrary, call: &Call, task: &Task) -> String {
    lib.task_title_hiding(task, &|id| lib.ai_hidden_title(id, &call.scope))
}

/// Whether a task may come out. One that is, or was, a checklist line of
/// a note has that note's text as its title, also after the line is
/// deleted or stops being a checklist item. So it shows only when this
/// connection may read that note; to any other it reads as no task.
pub(super) fn task_shows(lib: &AppLibrary, call: &Call, task: &Task) -> bool {
    let reads = call.settings.notes_access.can_read();
    match task.line() {
        Some(line) => reads && lib.ai_visible(line.space(), &call.scope),
        None => true,
    }
}

/// A task or a card as every reply gives it. `detail` adds its
/// description, its checklist's steps, and the visible notes linked to it.
fn task_entry(lib: &AppLibrary, call: &Call, task: &Task, detail: bool) -> Value {
    let mut entry = Map::new();
    entry.insert("id".into(), json!(task.id().to_string()));
    entry.insert("title".into(), json!(task_title(lib, call, task)));
    entry.insert("done".into(), json!(task.is_done()));
    if let Some(column) = task.card().and_then(|card| lib.column(card.column())) {
        entry.insert("column".into(), json!(column.title()));
    }
    if let Some(due) = task.due() {
        entry.insert("due".into(), json!(day_text(due)));
    }
    if let Some(estimate) = task.estimate() {
        entry.insert("estimate".into(), json!(estimate.typed()));
    }
    if let Some(repeat) = task.repeat() {
        entry.insert("repeat".into(), json!(repeat_text(repeat)));
    }
    if let Some(reminder) = task.reminder() {
        entry.insert("reminder".into(), json!(reminder_text(reminder)));
    }
    if let Some(cover) = task.cover() {
        entry.insert("cover".into(), json!(cover.key()));
    }
    let labels: Vec<&str> = lib
        .card_labels(task.id())
        .into_iter()
        .map(|label| label.title())
        .collect();
    if !labels.is_empty() {
        entry.insert("labels".into(), json!(labels));
    }
    let (done, total) = task.steps_done();
    if total > 0 {
        entry.insert("checklist".into(), json!(format!("{done}/{total}")));
    }
    if detail {
        if !task.description().is_empty() {
            entry.insert("description".into(), json!(task.description()));
        }
        if total > 0 {
            let steps: Vec<Value> = task
                .steps()
                .iter()
                .map(|step| json!({ "text": step.text(), "done": step.is_done() }))
                .collect();
            entry.insert("steps".into(), Value::Array(steps));
        }
        entry.insert("created".into(), json!(stamp(task.created_at())));
        let notes = linked_notes(lib, call, task.id());
        if !notes.is_empty() {
            entry.insert("notes".into(), json!(notes));
        }
    }
    Value::Object(entry)
}

/// The paths of the notes linked to a task, oldest link first. Only notes
/// this connection may read are named.
fn linked_notes(lib: &AppLibrary, call: &Call, task: TaskId) -> Vec<String> {
    if !call.settings.notes_access.can_read() {
        return vec![];
    }
    lib.task_spaces(task)
        .into_iter()
        .filter(|note| lib.ai_visible(*note, &call.scope))
        .filter_map(|note| lib.ai_note_path(note, &call.scope))
        .collect()
}

/// The notes `key` names to link to a task or unlink from it. Naming one
/// needs read access; the note itself doesn't change.
fn link_arg(
    lib: &AppLibrary,
    call: &Call,
    args: &Value,
    key: &str,
    now: Timestamp,
) -> Result<Vec<SpaceId>, String> {
    if !strings(args, key).is_empty() {
        require_read(&call.settings).map_err(|why| unchanged(format!("{key}: {why}")))?;
    }
    notes_arg(lib, call, args, key, now, false)
}

pub(super) fn names<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let list: Vec<&str> = items.collect();
    match list.is_empty() {
        true => "none yet".into(),
        false => list.join(", "),
    }
}

/// The board's labels as replies give them: each name with its colour.
pub(super) fn labels_listed(lib: &AppLibrary) -> Vec<Value> {
    lib.board_labels()
        .iter()
        .map(|label| json!({ "name": label.title(), "color": label.color().key() }))
        .collect()
}

/// The colours a card or a label takes, as the board offers them.
pub(super) const COLORS: &str = "red, orange, yellow, green, teal, blue, purple, or pink";

/// A colour a call names for `field`.
pub(super) fn color_named(field: &str, raw: &str) -> Result<TagColor, String> {
    TagColor::from_key(&raw.trim().to_lowercase())
        .ok_or_else(|| format!("{field}: {raw:?} isn't one of the board's colours; use {COLORS}"))
}

/// What a reminder may be written as, for errors.
const REMINDER_FORMS: &str = "write \"09:00\" (on the due day), \"1 day before 09:00\", or a date and time like \"2026-12-20 09:00\"";

/// A reminder as a call writes it: `09:00` on the due day, `1 day before
/// 09:00` (or `after`), or `2026-12-20 09:00` in local time. A time tied to
/// the due day needs `due`; a date and time must be still to come.
fn clock(text: &str) -> Option<(u8, u8)> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}
fn reminder_arg(value: &Value, due: Option<Day>, now: Timestamp) -> Result<Reminder, String> {
    if let Some(raw) = value.as_str() {
        return parse_reminder(raw, due, now);
    }
    let bad = "reminder: give {offset_days: -1, time: \"09:00\"} and a due date";
    let obj = value.as_object().filter(|o| o.len() == 2).ok_or(bad)?;
    let offset = obj
        .get("offset_days")
        .and_then(Value::as_i64)
        .and_then(|v| i16::try_from(v).ok())
        .ok_or(bad)?;
    let time = obj.get("time").and_then(Value::as_str).ok_or(bad)?;
    let (h, m) = clock(time).ok_or(bad)?;
    due.ok_or(bad)?;
    Reminder::on_due(offset, h, m).ok_or_else(|| bad.to_owned())
}
fn parse_reminder(raw: &str, due: Option<Day>, now: Timestamp) -> Result<Reminder, String> {
    let bad = || format!("reminder: {raw:?} isn't one; {REMINDER_FORMS}");
    let lower = raw.trim().to_lowercase();
    // A date and a time: one moment, in local time.
    if let Some((date, time)) = lower.split_once([' ', 't'])
        && date.contains('-')
    {
        let day = parse_day("reminder", date).map_err(|_| bad())?;
        let (hour, minute) = clock(time).ok_or_else(bad)?;
        let at = crate::platform::local_to_timestamp(day, u16::from(hour), u16::from(minute));
        if at <= now {
            return Err(format!(
                "reminder: {} has passed; give a time still to come",
                raw.trim()
            ));
        }
        return Ok(Reminder::at(at));
    }
    // A time on the due day, or some days before or after it.
    let (days, time) = match lower.split_once(" before ").or(lower.split_once(" after ")) {
        Some((count, time)) => {
            let n = count
                .trim()
                .strip_suffix("days")
                .or_else(|| count.trim().strip_suffix("day"))
                .and_then(|n| n.trim().parse::<u16>().ok())
                .and_then(|n| i16::try_from(n).ok())
                .ok_or_else(bad)?;
            let sign = if lower.contains(" before ") { -1 } else { 1 };
            (sign * n, time)
        }
        None => (0, lower.as_str()),
    };
    let (hour, minute) = clock(time).ok_or_else(bad)?;
    if due.is_none() {
        return Err(format!(
            "reminder: {:?} is a time on the due day, and the task has no due date; give due too, or a date and time like \"2026-12-20 09:00\"",
            raw.trim()
        ));
    }
    Reminder::on_due(days, hour, minute).ok_or_else(|| {
        format!(
            "reminder: at most {} days before or after the due day",
            Reminder::MAX_OFFSET_DAYS
        )
    })
}

/// A reminder as `parse_reminder` reads it.
fn reminder_text(reminder: Reminder) -> String {
    match reminder {
        Reminder::OnDue {
            offset_days,
            hour,
            minute,
        } => {
            let time = format!("{hour:02}:{minute:02}");
            let days = |n: i16| match n.abs() {
                1 => "1 day".to_owned(),
                n => format!("{n} days"),
            };
            match offset_days {
                0 => time,
                n if n < 0 => format!("{} before {time}", days(n)),
                n => format!("{} after {time}", days(n)),
            }
        }
        Reminder::At(at) => {
            let local = crate::platform::local_time(at);
            format!(
                "{} {:02}:{:02}",
                day_text(local.day),
                local.hour,
                local.minute
            )
        }
    }
}

/// The board's column called `name`, ignoring case.
pub(super) fn column_named(lib: &AppLibrary, name: &str) -> Result<ColumnId, String> {
    let wanted = name.trim().to_lowercase();
    lib.board_columns()
        .iter()
        .find(|column| column.title().to_lowercase() == wanted)
        .map(|column| column.id())
        .ok_or_else(|| {
            format!(
                "column: no column {name:?}; the board's columns are {}",
                names(lib.board_columns().iter().map(|c| c.title()))
            )
        })
}

pub(super) fn label_named(lib: &AppLibrary, name: &str) -> Option<LabelId> {
    let wanted = name.trim().to_lowercase();
    lib.board_labels()
        .iter()
        .find(|label| label.title().to_lowercase() == wanted)
        .map(|label| label.id())
}

/// An estimate as a call gives it: `30m`, `1h 15m`, or minutes as a number.
fn parse_estimate(value: &Value) -> Result<Estimate, String> {
    let bad = || "estimate: write it like 30m, 1h 15m, or 2h, or as minutes".to_owned();
    match value {
        Value::Number(n) => n
            .as_u64()
            .and_then(|m| u32::try_from(m).ok())
            .and_then(Estimate::from_minutes)
            .ok_or_else(bad),
        Value::String(raw) => match raw.trim().parse::<u32>() {
            Ok(minutes) => Estimate::from_minutes(minutes).ok_or_else(bad),
            Err(_) => Estimate::parse(raw).ok_or_else(bad),
        },
        _ => Err(bad()),
    }
}

/// A repeat as a call gives it: `daily`, `weekly`, `monthly`, `yearly`,
/// or `every 2 weeks` (days, weeks, months, years), ending in `after
/// done` to count from the day it is checked. A weekly one comes back on
/// the due date's weekday, a monthly one on its day of the month, and a
/// yearly one on its date.
fn parse_repeat(raw: &str, due: Day) -> Result<Repeat, String> {
    let bad = || {
        format!(
            "repeat: {raw:?} isn't one; use daily, weekly, monthly, yearly, or like \"every 2 weeks\""
        )
    };
    let lower = raw.trim().to_lowercase();
    let (lower, from) = match lower.strip_suffix("after done") {
        Some(rest) => (rest.trim().to_owned(), RepeatFrom::Finish),
        None => (lower, RepeatFrom::Due),
    };
    let (every, unit) = match lower.as_str() {
        "daily" => (1, "day"),
        "weekly" => (1, "week"),
        "monthly" => (1, "month"),
        "yearly" | "annually" => (1, "year"),
        other => {
            let rest = other.strip_prefix("every").ok_or_else(bad)?.trim();
            match rest.split_once(' ') {
                Some((n, unit)) => (n.parse::<u16>().map_err(|_| bad())?, unit.trim()),
                None => (1, rest),
            }
        }
    };
    let (_, month, day) = due.civil();
    let unit = match unit.trim_end_matches('s') {
        "day" => Unit::Days,
        "week" => Unit::Weeks(Weekdays::of(due.weekday())),
        "month" => Unit::Months(MonthDay::On(day as u8)),
        "year" => Unit::Years {
            month: month as u8,
            day: day as u8,
        },
        _ => return Err(bad()),
    };
    Rule::new(every, unit)
        .map(|rule| Repeat::new(rule, from))
        .ok_or_else(bad)
}

/// A repeat as `parse_repeat` reads it; one the app made that these words
/// can't say comes as its calendar rule.
fn repeat_text(repeat: Repeat) -> String {
    let rule = repeat.rule();
    let unit = match rule.unit() {
        Unit::Days => "day",
        Unit::Weeks(days) if days.iter().count() == 1 => "week",
        Unit::Months(MonthDay::On(_)) => "month",
        Unit::Years { .. } => "year",
        _ => return rule.rrule(),
    };
    let base = match (rule.every(), unit) {
        (1, "day") => "daily".to_owned(),
        (1, unit) => format!("{unit}ly"),
        (n, unit) => format!("every {n} {unit}s"),
    };
    match repeat.from() {
        RepeatFrom::Due => base,
        RepeatFrom::Finish => format!("{base} after done"),
    }
}

/// The column a new card goes in: the one named, or the board's first
/// open one. A board never shown has no columns yet, so it gets its
/// starting ones, without changing which of the list and the board shows.
pub(super) fn column_for(
    lib: &mut AppLibrary,
    name: Option<&str>,
    now: flumen_model::Timestamp,
) -> Result<ColumnId, String> {
    if lib.board_columns().is_empty() {
        let showed = lib.ui().tasks_board();
        lib.set_tasks_board_with(true, crate::tasks::board::starting_columns(), now);
        if !showed {
            lib.set_tasks_board(false, now);
        }
    }
    match name {
        Some(name) => column_named(lib, name),
        None => {
            let columns = lib.board_columns();
            columns
                .iter()
                .find(|column| !column.is_done())
                .or(columns.first())
                .map(|column| column.id())
                .ok_or_else(|| {
                    "column: the board has no columns; the user adds one in Flumen".to_owned()
                })
        }
    }
}

/// Puts `labels` on a card in place of those it has, making each label
/// the board doesn't have yet.
fn set_labels(lib: &mut AppLibrary, id: TaskId, labels: &[&str], now: flumen_model::Timestamp) {
    let wanted: Vec<LabelId> = labels
        .iter()
        .filter_map(|name| label_named(lib, name).or_else(|| lib.add_label(name, None, now)))
        .collect();
    let has: Vec<LabelId> = lib
        .task(id)
        .map(|t| t.labels().to_vec())
        .unwrap_or_default();
    for label in has.iter().filter(|label| !wanted.contains(label)) {
        lib.toggle_card_label(id, *label, now);
    }
    for label in wanted.iter().filter(|label| !has.contains(label)) {
        lib.toggle_card_label(id, *label, now);
    }
}

fn strings<'a>(args: &'a Value, key: &str) -> Vec<&'a str> {
    args.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

pub(super) fn create_task<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_tasks(&call.settings)?;
    let title = str_arg(args, "title").unwrap_or("");
    if title.trim().is_empty() {
        return Err("title: it is empty; give the task a title".into());
    }
    let due = str_arg(args, "due")
        .map(|raw| parse_day("due", raw))
        .transpose()?;
    let estimate = match args.get("estimate") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_estimate(value)?),
    };
    let repeat = match (str_arg(args, "repeat"), due) {
        (None, _) => None,
        (Some(raw), Some(due)) => Some(parse_repeat(raw, due)?),
        (Some(_), None) => {
            return Err(
                "repeat: a repeating task needs a due date to count from; give due too".into(),
            );
        }
    };
    let now = host.now();
    let reminder = args
        .get("reminder")
        .map(|raw| reminder_arg(raw, due, now))
        .transpose()?;
    let cover = str_arg(args, "cover")
        .map(|raw| color_named("cover", raw))
        .transpose()?;
    let column = str_arg(args, "column");
    let description = str_arg(args, "description");
    let checklist = strings(args, "checklist");
    let labels = strings(args, "labels");
    let card = column.is_some()
        || description.is_some()
        || !checklist.is_empty()
        || !labels.is_empty()
        || cover.is_some();
    let out = host.lib_mut(|lib| -> Result<Value, String> {
        // Every note is found before anything is saved.
        let notes = link_arg(lib, call, args, "notes", now)?;
        let id = match card {
            true => {
                let column = column_for(lib, column, now)?;
                lib.add_card(column, title, now)
            }
            false => lib.add_task(title, None, now),
        }
        .ok_or_else(|| "title: it is empty; give the task a title".to_owned())?;
        if due.is_some() {
            lib.set_due(id, due, now);
        }
        if estimate.is_some() {
            lib.set_estimate(id, estimate, now);
        }
        if let Some(repeat) = repeat {
            lib.set_repeat(id, repeat, now);
        }
        if reminder.is_some() {
            lib.set_reminder(id, reminder, now);
        }
        if cover.is_some() {
            lib.set_card_cover(id, cover, now);
        }
        if let Some(description) = description {
            lib.set_card_description(id, description, now);
        }
        for step in &checklist {
            lib.add_card_step(id, step, now);
        }
        if !labels.is_empty() {
            set_labels(lib, id, &labels, now);
        }
        for note in &notes {
            lib.link_task(id, *note);
        }
        let task = lib
            .task(id)
            .ok_or_else(|| "the task wasn't kept; try again".to_owned())?;
        let mut entry = task_entry(lib, call, task, false);
        if !notes.is_empty() {
            entry["notes"] = json!(linked_notes(lib, call, id));
        }
        Ok(entry)
    })?;
    if reminder.is_some() {
        host.reminders_on();
    }
    Ok(text(out))
}

/// The live task `raw` names: by its id, or by its exact title when one
/// task has it, as this connection reads it, so a link in a task's line
/// to a note it can't see matches only by what stands for it.
pub(super) fn task_named(lib: &AppLibrary, call: &Call, raw: &str) -> Result<TaskId, String> {
    let raw = raw.trim();
    if let Some(id) = TaskId::parse_str(raw)
        && lib
            .task(id)
            .is_some_and(|task| task.is_live() && task_shows(lib, call, task))
    {
        return Ok(id);
    }
    let wanted = raw.to_lowercase();
    let mut all: Vec<&Task> = lib.tasks_open();
    all.extend(lib.tasks_done());
    for column in lib.board_columns() {
        all.extend(lib.column_cards(column.id()));
    }
    let mut found: Vec<&&Task> = all
        .iter()
        .filter(|task| task_shows(lib, call, task))
        .filter(|task| task_title(lib, call, task).to_lowercase() == wanted)
        .collect();
    // An open task wins over a done one of the same title; a done one is
    // named only when no open one has it.
    if found.iter().any(|task| !task.is_done()) {
        found.retain(|task| !task.is_done());
    }
    match found.as_slice() {
        [only] => Ok(only.id()),
        [] => Err(format!(
            "task: no task has the id or title {raw:?}; tasks lists them with their ids"
        )),
        several => Err(format!(
            "task: {} tasks are titled {raw:?}: {}; name one by its id",
            several.len(),
            several
                .iter()
                .map(|task| task.id().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

pub(super) async fn update_task<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_tasks(&call.settings)?;
    let scope = &call.scope;
    let has = |key: &str| args.as_object().is_some_and(|o| o.contains_key(key));
    if let Some(delete) = args.get("delete").and_then(Value::as_bool) {
        let others = args
            .as_object()
            .into_iter()
            .flatten()
            .any(|(key, _)| !matches!(key.as_str(), "task" | "delete" | "model"));
        if others {
            return Err("delete: give it with task alone; nothing was changed".into());
        }
        return match delete {
            true => delete_task(host, call, args),
            false => undelete_task(host, call, args).await,
        };
    }
    let title = str_arg(args, "title");
    if title.is_some_and(|title| title.trim().is_empty()) {
        return Err("title: it is empty; leave it out to keep the task's title".into());
    }
    let done = args.get("done").and_then(Value::as_bool);
    let due = match args.get("due") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => Some(Some(parse_day("due", value.as_str().unwrap_or(""))?)),
    };
    let estimate = match args.get("estimate") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => Some(Some(parse_estimate(value)?)),
    };
    let cover = match args.get("cover") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => Some(Some(color_named("cover", value.as_str().unwrap_or(""))?)),
    };
    let column = str_arg(args, "column");
    let description = str_arg(args, "description");
    let add_checklist = strings(args, "add_checklist");
    let tick = str_arg(args, "tick");
    let untick = str_arg(args, "untick");
    let remove_step = str_arg(args, "remove_step");
    let labels = has("labels").then(|| strings(args, "labels"));
    let links = ["add_notes", "remove_notes"]
        .iter()
        .any(|key| !strings(args, key).is_empty());
    let card_fields: Vec<&str> = [
        ("column", column.is_some()),
        ("description", description.is_some()),
        ("add_checklist", !add_checklist.is_empty()),
        ("tick", tick.is_some()),
        ("untick", untick.is_some()),
        ("remove_step", remove_step.is_some()),
        ("labels", labels.is_some()),
        ("cover", cover.is_some()),
    ]
    .into_iter()
    .filter(|(_, given)| *given)
    .map(|(name, _)| name)
    .collect();
    let changes = title.is_some()
        || done.is_some()
        || due.is_some()
        || estimate.is_some()
        || has("repeat")
        || has("reminder")
        || links
        || !card_fields.is_empty();
    if !changes {
        return Err("nothing to change: give title, done, due, reminder, column, description, add_checklist, tick, untick, remove_step, estimate, repeat, labels, cover, add_notes, remove_notes, or delete".into());
    }

    // A task that is a checklist line of a note takes its title and its
    // done state from that line, so changing either changes the note: that
    // needs edit access and a note this connection sees.
    let edits_line = title.is_some() || done.is_some();
    let now = host.now();
    let (task, line_note, link, unlink) = host.lib(|lib| {
        let id = task_named(lib, call, str_arg(args, "task").unwrap_or(""))?;
        let task = lib.task(id).ok_or_else(|| "task: it is gone".to_owned())?;
        if let Some(field) = card_fields.first()
            && task.card().is_none()
        {
            return Err(format!(
                "{field}: this task is on the list, and only a card on the board has it; create_task with a column makes a card"
            ));
        }
        let line = task.joined_line().filter(|_| edits_line);
        if let Some(line) = line
            && (!call.settings.notes_access.can_write() || !lib.ai_visible(line.space(), scope))
        {
            return Err(
                "task: its title and done state are a checklist line in a note this connection can't edit; change it in Flumen"
                    .into(),
            );
        }
        // Every note is found before anything is saved.
        let link = link_arg(lib, call, args, "add_notes", now)?;
        let unlink = link_arg(lib, call, args, "remove_notes", now)?;
        if let Some(both) = link.iter().find(|note| unlink.contains(note)) {
            return Err(format!(
                "remove_notes: \"{}\" is in add_notes too; give it in one; nothing was changed",
                lib.ai_note_path(*both, scope).unwrap_or_default()
            ));
        }
        Ok((id, line.map(|line| line.space()), link, unlink))
    })?;
    if let Some(note) = line_note {
        super::load_visible(host, call, note).await.map_err(|_| {
            "task: its title and done state are a checklist line in a note this connection can't edit; change it in Flumen".to_owned()
        })?;
        keep_before(host, note);
    }

    let today = host.today();
    let out = host.lib_mut(|lib| -> Result<Value, String> {
        let current = lib
            .task(task)
            .filter(|t| t.is_live())
            .ok_or_else(|| "task: it is gone".to_owned())?;
        // Checked again, now that the note has loaded.
        if let Some(line) = current.joined_line().filter(|_| edits_line)
            && (!call.settings.notes_access.can_write() || !lib.ai_visible(line.space(), scope))
        {
            return Err("task: its line is in a note this connection can't edit".into());
        }
        if !link.iter().chain(&unlink).all(|note| lib.ai_visible(*note, scope)) {
            return Err(unchanged(super::gone()));
        }
        let repeat = match args.get("repeat") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(value) => {
                let due = due
                    .unwrap_or(current.due())
                    .ok_or_else(|| "repeat: a repeating task needs a due date to count from; give due too".to_owned())?;
                Some(Some(parse_repeat(value.as_str().unwrap_or(""), due)?))
            }
        };
        // A time on the due day counts from the due date the call gives,
        // else the one the task has.
        let reminder = match args.get("reminder") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(value) => Some(Some(reminder_arg(
                value,
                due.unwrap_or(current.due()),
                now,
            )?)),
        };
        let column = match column {
            Some(name) => Some(column_named(lib, name)?),
            None => None,
        };
        let step = match tick {
            Some(wanted) => Some(step_named(lib.task(task), wanted, "tick")?),
            None => None,
        };
        let unstep = match untick {
            Some(wanted) => Some(step_named(lib.task(task), wanted, "untick")?),
            None => None,
        };
        let gone_step = match remove_step {
            Some(wanted) => Some(step_named(lib.task(task), wanted, "remove_step")?),
            None => None,
        };
        if let Some(title) = title {
            // A line holding a link to a note this connection can't see
            // keeps its text, as it read it masked: a title written back
            // would change or drop that link.
            let hides = current
                .joined_line()
                .is_some_and(|line| lib.ai_block_hides_link(line.space(), line.block(), scope));
            let same = task_title(lib, call, current).trim() == title.trim();
            match (hides, same) {
                (true, true) => {}
                (true, false) => {
                    return Err("title: this task's checklist line links to a note you can't see, so Flumen leaves its title as it is; change its other fields, or ask the user".into());
                }
                (false, _) => {
                    lib.rename_task(task, title, now)
                        .map_err(|_| "task: its note couldn't be read; try again".to_owned())?;
                }
            }
        }
        if let Some(due) = due {
            lib.set_due(task, due, now);
        }
        if let Some(estimate) = estimate {
            lib.set_estimate(task, estimate, now);
        }
        if let Some(reminder) = reminder {
            lib.set_reminder(task, reminder, now);
        }
        if let Some(cover) = cover {
            lib.set_card_cover(task, cover, now);
        }
        match repeat {
            Some(Some(repeat)) => {
                if let Some(why) = lib.task(task).and_then(Task::repeat_refused) {
                    return Err(format!("repeat: {}", no_repeat(why)));
                }
                lib.set_repeat(task, repeat, now);
            }
            Some(None) => lib.end_repeat(task, now),
            None => {}
        }
        if let Some(description) = description {
            lib.set_card_description(task, description, now);
        }
        for step in &add_checklist {
            if !lib.add_card_step(task, step, now) {
                return Err(format!(
                    "add_checklist: {step:?} couldn't be added; a step needs text, and a checklist holds at most {} steps",
                    flumen_model::STEPS_MAX
                ));
            }
        }
        if let Some(index) = step {
            lib.set_card_step_done(task, index, true, now);
        }
        if let Some(index) = unstep {
            lib.set_card_step_done(task, index, false, now);
        }
        // Last, so the steps named above are found where they were.
        if let Some(index) = gone_step {
            lib.remove_card_step(task, index, now);
        }
        if let Some(labels) = &labels {
            set_labels(lib, task, labels, now);
        }
        if let Some(column) = column {
            let at = lib.column_cards(column).len();
            lib.move_card(task, column, at, today, now);
        }
        if let Some(done) = done {
            let repeats = lib
                .task(task)
                .is_some_and(|t| t.repeat().is_some() && t.due().is_some() && t.joined_line().is_none());
            match (done, repeats) {
                // Checking a repeating task records the check and moves it
                // to its next date, as checking it in Flumen does.
                (true, true) => {
                    lib.complete_repeat(task, today, now);
                }
                _ => lib
                    .set_task_done(task, done, now)
                    .map_err(|_| "task: its note couldn't be read; try again".to_owned())?,
            }
        }
        // After every step that can fail.
        for note in &link {
            lib.link_task(task, *note);
        }
        for note in &unlink {
            lib.unlink_task(task, *note);
        }
        let after = lib.task(task).ok_or_else(|| "task: it is gone".to_owned())?;
        let mut entry = task_entry(lib, call, after, false);
        if links {
            entry["notes"] = json!(linked_notes(lib, call, task));
        }
        Ok(entry)
    })?;
    if let Some(note) = line_note {
        keep_after(host, call, note);
    }
    if args.get("reminder").is_some_and(|r| !r.is_null()) {
        host.reminders_on();
    }
    Ok(text(out))
}

/// Deletes a task, as Delete in Flumen does: it leaves every list and
/// the board, and a checklist line it was stays in its note as a plain
/// line. Flumen keeps it, so `delete: false` with its id brings it back.
fn delete_task<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    let now = host.now();
    let out = host.lib_mut(|lib| -> Result<Value, String> {
        let id = task_named(lib, call, str_arg(args, "task").unwrap_or(""))?;
        // A checklist line of a note stops being tracked, which changes
        // that note: as for its title and done state, that needs edit
        // access. A task joined to a note the app can't see reads as none
        // (`task_named`).
        if lib.task(id).is_some_and(|task| line_locked(lib, call, task)) {
            return Err(LINE_LOCKED.into());
        }
        let title = lib
            .task(id)
            .map(|task| task_title(lib, call, task))
            .unwrap_or_default();
        lib.delete_task(id, now);
        Ok(json!({
            "deleted": { "id": id.to_string(), "title": title },
            "undo": call_text(call, "update_task", json!({ "task": id.to_string(), "delete": false })),
        }))
    })?;
    Ok(text(out))
}

/// What deleting or bringing back a task that is a note's checklist line
/// says when the app may not change that note.
const LINE_LOCKED: &str =
    "task: it is a checklist line in a note this connection can't edit; delete it in Flumen";

/// Whether `task` is, or rejoins when brought back, a checklist line of a
/// note this connection can't change.
fn line_locked(lib: &AppLibrary, call: &Call, task: &Task) -> bool {
    task.line().is_some_and(|line| {
        (task.joined_line().is_some() || !task.is_live())
            && (!call.settings.notes_access.can_write()
                || !lib.ai_visible(line.space(), &call.scope))
    })
}

/// Brings back a task deleted before, found by its id only: a deleted
/// task's title may be any old one's.
async fn undelete_task<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    let raw = str_arg(args, "task").unwrap_or("").trim();
    let found = host.lib(|lib| -> Result<TaskId, String> {
        let id = TaskId::parse_str(raw)
            .filter(|id| {
                lib.task(*id)
                    .is_some_and(|task| task_shows(lib, call, task))
            })
            .ok_or_else(|| {
                format!("task: no task has the id {raw:?}; give the id the reply to delete gave")
            })?;
        match lib.task(id).is_some_and(Task::is_live) {
            true => Err(format!(
                "delete: {raw:?} isn't deleted; nothing was changed"
            )),
            false
                if lib
                    .task(id)
                    .is_some_and(|task| line_locked(lib, call, task)) =>
            {
                Err(LINE_LOCKED.replace("delete it", "bring it back"))
            }
            false => Ok(id),
        }
    })?;
    let now = host.now();
    // A task that was a checklist line joins it again, which needs its
    // note's text.
    for _ in 0..2 {
        let needs = host.lib_mut(|lib| lib.restore_task(found, now).err());
        match needs {
            None => break,
            Some(flumen_model::NeedsDocument(note)) => {
                host.load(note)
                    .await
                    .map_err(|_| "task: its note couldn't be read; try again".to_owned())?;
            }
        }
    }
    let out = host.lib(|lib| {
        let task = lib
            .task(found)
            .filter(|task| task.is_live())
            .ok_or_else(|| "task: it couldn't come back; try again".to_owned())?;
        Ok::<Value, String>(json!({ "restored": task_entry(lib, call, task, false) }))
    })?;
    Ok(text(out))
}

/// The step of a card's checklist that `wanted` names, for `field`: the
/// one with that text, or else the one step holding it.
fn step_named(task: Option<&Task>, wanted: &str, field: &str) -> Result<usize, String> {
    let steps = task.map(Task::steps).unwrap_or_default();
    let lower = wanted.trim().to_lowercase();
    let exact = steps
        .iter()
        .position(|step| step.text().to_lowercase() == lower);
    let holding: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.text().to_lowercase().contains(&lower))
        .map(|(ix, _)| ix)
        .collect();
    match (exact, holding.as_slice()) {
        (Some(ix), _) => Ok(ix),
        (None, [only]) if !lower.is_empty() => Ok(*only),
        _ => Err(format!(
            "{field}: no one step is {wanted:?}; the checklist's steps are {}",
            names(steps.iter().map(|step| step.text()))
        )),
    }
}

fn no_repeat(why: flumen_model::NoRepeat) -> &'static str {
    match why {
        flumen_model::NoRepeat::NoDate => "a repeating task needs a due date; give due too",
        flumen_model::NoRepeat::OnLine => "a task that is a checklist line of a note can't repeat",
        flumen_model::NoRepeat::Done => "a done task can't repeat; send done: false first",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_and_repeats_read_as_they_are_written() {
        let minutes = |value: Value| parse_estimate(&value).map(Estimate::minutes);
        assert_eq!(minutes(json!("30m")), Ok(30));
        assert_eq!(minutes(json!("1h 15m")), Ok(75));
        assert_eq!(minutes(json!("2h")), Ok(120));
        assert_eq!(minutes(json!(45)), Ok(45));
        assert_eq!(minutes(json!("45")), Ok(45));
        assert!(minutes(json!("soon")).unwrap_err().contains("like 30m"));
        assert!(minutes(json!(0)).is_err());

        // 2026-11-27 is a Friday.
        let due = Day::from_civil(2026, 11, 27).unwrap();
        for (raw, shown) in [
            ("daily", "daily"),
            ("Weekly", "weekly"),
            ("monthly", "monthly"),
            ("yearly", "yearly"),
            ("every 2 weeks", "every 2 weeks"),
            ("every 3 days after done", "every 3 days after done"),
            ("every week", "weekly"),
        ] {
            let repeat = parse_repeat(raw, due).unwrap();
            assert_eq!(repeat_text(repeat), shown, "{raw}");
        }
        let weekly = parse_repeat("weekly", due).unwrap();
        assert_eq!(weekly.rule().rrule(), "FREQ=WEEKLY;BYDAY=FR");
        assert_eq!(
            weekly.next_due(due, due),
            Some(Day::from_civil(2026, 12, 4).unwrap())
        );
        assert!(
            parse_repeat("sometimes", due)
                .unwrap_err()
                .contains("every 2 weeks")
        );
        assert!(parse_repeat("every 0 days", due).is_err());
    }
}
