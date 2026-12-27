//! `cards`: the flashcards the user has studied, across the visible notes,
//! the ones they found hardest first, so an AI app can help with those
//! before they come back. It only reads: the user alone grades a card.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use flumen_model::{
    AiScope, Block, BlockKind, CardRef, CardSchedule, CardStatus, Day, Grade, SpaceId,
};
use serde_json::{Value, json};

use super::read::{block_markdown, clozes_of};
use super::{Call, Host, Reply, day_text, load_visible, parse_day, require_read, str_arg, text};
use crate::shell::AppLibrary;

/// How many cards a reply gives by default, and at most.
const CARDS: usize = 20;
pub(super) const MAX_CARDS: usize = 100;

/// A grade as the tools name it.
pub(super) fn grade_key(grade: Grade) -> &'static str {
    match grade {
        Grade::Again => "again",
        Grade::Hard => "hard",
        Grade::Good => "good",
        Grade::Easy => "easy",
    }
}

/// Puts what a card's reviews say of it into `entry`: when it is due, how
/// often it was reviewed and forgotten, how hard it is, and how it was last
/// graded, when Flumen has kept that.
pub(super) fn add_reviews(entry: &mut Value, schedule: &CardSchedule) {
    entry["due"] = json!(day_text(schedule.due_day));
    entry["reviews"] = json!(schedule.reps);
    entry["forgotten"] = json!(schedule.lapses);
    // One decimal: more says nothing, and an f32 would show its own digits.
    entry["difficulty"] = json!((f64::from(schedule.difficulty) * 10.0).round() / 10.0);
    if let Some(day) = schedule.last_day {
        entry["last_review"] = json!(day_text(day));
    }
    if let Some(grade) = schedule.last_grade {
        entry["last_grade"] = json!(grade_key(grade));
    }
}

/// The hardest first: by the last grade, then how often it was forgotten,
/// its difficulty, and how lately it was studied. A card whose last grade
/// isn't known goes with the Good ones, told apart by its difficulty.
fn hardest_first(a: &CardSchedule, b: &CardSchedule) -> std::cmp::Ordering {
    let rank = |s: &CardSchedule| {
        let grade = s.last_grade.unwrap_or(Grade::Good).index();
        (grade, Reverse(s.lapses))
    };
    rank(a)
        .cmp(&rank(b))
        .then(b.difficulty.total_cmp(&a.difficulty))
        .then(b.last_day.cmp(&a.last_day))
        .then((a.block, a.cloze).cmp(&(b.block, b.cloze)))
}

/// The grades `last_grade` names: one, or a list.
fn grades(args: &Value) -> Result<Vec<Grade>, String> {
    let named: Vec<&str> = match args.get("last_grade") {
        Some(Value::String(one)) => one.split(',').map(str::trim).collect(),
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    named
        .into_iter()
        .map(|name| {
            Grade::ALL
                .into_iter()
                .find(|grade| grade_key(*grade).eq_ignore_ascii_case(name))
                .ok_or_else(|| {
                    format!("last_grade: {name:?} isn't a grade; use again, hard, good, or easy")
                })
        })
        .collect()
}

pub(super) async fn cards<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_read(&call.settings)?;
    let scope = &call.scope;
    let grades = grades(args)?;
    let since = str_arg(args, "since")
        .map(|raw| parse_day("since", raw))
        .transpose()?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(CARDS, |limit| limit.clamp(1, MAX_CARDS as u64) as usize);
    let folder = match str_arg(args, "folder") {
        Some(path) => host.lib(|lib| {
            lib.ai_resolve_folder(path, scope)
                .map_err(|err| format!("folder: {err}"))
        })?,
        None => None,
    };
    let today = host.today();

    // The studied cards of the notes this app sees, and how many of those
    // were last graded before Flumen kept grades, which a filter by grade
    // leaves out.
    let (found, ungraded) = host.lib(|lib| {
        let mut seen: BTreeMap<SpaceId, bool> = BTreeMap::new();
        let mut found: Vec<CardSchedule> = lib
            .card_schedules()
            .filter(|s| s.reps > 0 && !lib.card_suspended(s.block))
            .filter(|s| since.is_none_or(|since| s.last_day.is_some_and(|day| day >= since)))
            .filter(|s| {
                *seen.entry(s.space).or_insert_with(|| {
                    let inside = folder.is_none_or(|folder| {
                        lib.space_folder(s.space)
                            .is_some_and(|at| lib.folder_within(at, folder))
                    });
                    inside && lib.ai_visible(s.space, scope)
                })
            })
            .copied()
            .collect();
        let mut ungraded = false;
        if !grades.is_empty() {
            ungraded = found.iter().any(|s| s.last_grade.is_none());
            found.retain(|s| s.last_grade.is_some_and(|grade| grades.contains(&grade)));
        }
        found.sort_by(hardest_first);
        (found, ungraded)
    });

    let mut out = vec![];
    let mut more = false;
    for schedule in found {
        // A note that can't be read, or stopped being visible, has no cards.
        if load_visible(host, call, schedule.space).await.is_err() {
            continue;
        }
        let Some(entry) = host.lib(|lib| card_entry(lib, scope, &schedule, today)) else {
            continue;
        };
        if out.len() == limit {
            more = true;
            break;
        }
        out.push(entry);
    }
    let mut reply = json!({ "cards": out, "truncated": more });
    if ungraded {
        reply["note"] = json!(
            "Some cards were last studied before Flumen kept grades. Leave out last_grade to see them too, by difficulty (1 to 10)"
        );
    }
    Ok(text(reply))
}

/// A studied card as the reply gives it, or `None` when it isn't there to
/// study any more: its block or its blank is gone, or every blank it had one
/// schedule for has its own by now.
fn card_entry(
    lib: &AppLibrary,
    scope: &AiScope,
    schedule: &CardSchedule,
    today: Day,
) -> Option<Value> {
    if !lib.ai_visible(schedule.space, scope) {
        return None;
    }
    let real = lib.document(schedule.space)?;
    let hidden = |id| lib.ai_hidden_title(id, scope);
    let shown = real.hiding_links(&hidden);
    let doc = shown.as_ref().unwrap_or(real);
    let block = doc
        .block(schedule.block)
        .filter(|block| block.kind() == BlockKind::Card)?;
    if !studied_by(lib, block, schedule.cloze) {
        return None;
    }
    let card = CardRef {
        space: schedule.space,
        block: schedule.block,
        cloze: schedule.cloze,
    };
    let mut entry = json!({
        "note": lib.ai_note_path(schedule.space, scope)?,
        "card": block_markdown(lib, scope, doc, schedule.block)?,
        "status": match lib.card_status(card, today) {
            CardStatus::Due => "due",
            _ => "later",
        },
    });
    if schedule.cloze > 0 {
        entry["cloze"] = json!(schedule.cloze);
    }
    add_reviews(&mut entry, schedule);
    Some(entry)
}

/// Whether `block` is still studied by its schedule for `cloze`. The one
/// for the whole card holds for each blank with none of its own.
fn studied_by(lib: &AppLibrary, block: &Block, cloze: u16) -> bool {
    let clozes = clozes_of(block);
    clozes.contains(&cloze)
        || (cloze == 0
            && clozes.iter().any(|cloze| {
                lib.card_schedule(block.id(), *cloze)
                    .is_some_and(|schedule| schedule.cloze == 0)
            }))
}
