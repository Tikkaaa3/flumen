//! The one task board: its columns, and where a card sits in one.
//!
//! A card is a task. The board owns its cards, so the list never shows one
//! and a task typed into the list never lands on the board.

use crate::id::{ColumnId, LabelId, TaskId};
use crate::order::OrderKey;
use crate::space::{Title, is_stored_line};
use crate::tag::TagColor;
use crate::time::Timestamp;

/// The columns a board starts with, the last of them done.
pub const STARTING_COLUMNS: [(&str, bool); 3] =
    [("To do", false), ("Doing", false), ("Done", true)];

/// The longest column name, in characters.
pub const COLUMN_TITLE_MAX: usize = 60;

/// The longest label name, in characters.
pub const LABEL_TITLE_MAX: usize = 30;

/// The longest card description, in characters.
pub const DESCRIPTION_MAX: usize = 10_000;

/// The longest checklist step, in characters.
pub const STEP_TEXT_MAX: usize = 200;

/// The most steps one card's checklist holds.
pub const STEPS_MAX: usize = 100;

/// Where a card sits: its column, its place among that column's cards, and
/// since when it has been in that column.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Card {
    column: ColumnId,
    ord: OrderKey,
    /// When the card came into its column. `None` until the task places it,
    /// which keeps the time when the column stays the same.
    since: Option<Timestamp>,
}

impl Card {
    pub fn new(column: ColumnId, ord: OrderKey) -> Card {
        Card {
            column,
            ord,
            since: None,
        }
    }

    /// The stored time the card came into its column.
    pub fn with_since(mut self, since: Option<Timestamp>) -> Card {
        self.since = since;
        self
    }

    pub fn column(&self) -> ColumnId {
        self.column
    }

    pub fn ord(&self) -> &OrderKey {
        &self.ord
    }

    pub fn since(&self) -> Option<Timestamp> {
        self.since
    }

    pub(crate) fn set_since(&mut self, since: Option<Timestamp>) {
        self.since = since;
    }
}

/// One step of a card's checklist: a line of text, checked or not. Steps
/// belong to their card and are never tasks of their own.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Step {
    text: String,
    done: bool,
}

impl Step {
    /// A step from typed text: one line, trimmed, cut to `STEP_TEXT_MAX`.
    /// `None` for blank text.
    pub fn new(text: &str, done: bool) -> Option<Step> {
        let text: String = text
            .split(['\n', '\r'])
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(STEP_TEXT_MAX)
            .collect();
        let text = text.trim_end().to_owned();
        (!text.is_empty()).then_some(Step { text, done })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub(crate) fn set_done(&mut self, done: bool) {
        self.done = done;
    }
}

/// A checklist as it is stored: one step a line, `1` or `0` for done, then
/// a tab and its text.
pub fn encode_steps(steps: &[Step]) -> String {
    steps
        .iter()
        .map(|step| format!("{}\t{}", u8::from(step.done), step.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The steps a stored checklist holds. A line Flumen can't read ends there,
/// and the rest still load.
pub fn decode_steps(stored: &str) -> Vec<Step> {
    stored
        .lines()
        .filter_map(|line| {
            let (done, text) = line.split_once('\t')?;
            Step::new(text, done == "1")
        })
        .take(STEPS_MAX)
        .collect()
}

/// A card description as it is kept: its lines trimmed at the end, blank
/// lines at either end dropped, and cut to `DESCRIPTION_MAX`.
pub fn clean_description(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.is_empty());
    let last = lines.iter().rposition(|l| !l.is_empty());
    let (Some(first), Some(last)) = (first, last) else {
        return String::new();
    };
    let kept = lines[first..=last].join("\n");
    kept.chars()
        .take(DESCRIPTION_MAX)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// A label you put on cards: a short name and a colour. Labels belong to
/// the board, apart from the tags notes have.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Label {
    id: LabelId,
    title: String,
    color: TagColor,
    ord: OrderKey,
    created_at: Timestamp,
    updated_at: Timestamp,
    deleted_at: Option<Timestamp>,
}

impl Label {
    pub fn from_stored(
        id: LabelId,
        title: String,
        color: TagColor,
        ord: OrderKey,
        created_at: Timestamp,
        updated_at: Timestamp,
        deleted_at: Option<Timestamp>,
    ) -> Result<Label, ColumnError> {
        if !is_stored_line(&title) {
            return Err(ColumnError::BlankTitle);
        }
        if updated_at < created_at || deleted_at.is_some_and(|at| at < created_at) {
            return Err(ColumnError::TimeBeforeCreation);
        }
        Ok(Label {
            id,
            title,
            color,
            ord,
            created_at,
            updated_at,
            deleted_at,
        })
    }

    pub(crate) fn new(title: &Title, color: TagColor, ord: OrderKey, now: Timestamp) -> Label {
        Label {
            id: LabelId::generate(),
            title: clip_to(title.as_str(), LABEL_TITLE_MAX),
            color,
            ord,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }
    }

    pub fn id(&self) -> LabelId {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn color(&self) -> TagColor {
        self.color
    }

    pub fn ord(&self) -> &OrderKey {
        &self.ord
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn deleted_at(&self) -> Option<Timestamp> {
        self.deleted_at
    }

    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none()
    }

    pub(crate) fn set_title(&mut self, title: &Title, now: Timestamp) -> bool {
        let title = clip_to(title.as_str(), LABEL_TITLE_MAX);
        if self.title == title {
            return false;
        }
        self.title = title;
        self.touch(now);
        true
    }

    pub(crate) fn set_color(&mut self, color: TagColor, now: Timestamp) -> bool {
        if self.color == color {
            return false;
        }
        self.color = color;
        self.touch(now);
        true
    }

    pub(crate) fn delete(&mut self, now: Timestamp) {
        self.deleted_at = Some(now.max(self.created_at));
        self.touch(now);
    }

    fn touch(&mut self, now: Timestamp) {
        self.updated_at = now.max(self.updated_at);
    }
}

/// One column of the board. At most one live column counts as done: a card
/// moved into it is checked, and a card checked anywhere moves into it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Column {
    id: ColumnId,
    title: String,
    ord: OrderKey,
    done: bool,
    created_at: Timestamp,
    updated_at: Timestamp,
    deleted_at: Option<Timestamp>,
}

/// Why a stored column doesn't load.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColumnError {
    BlankTitle,
    TimeBeforeCreation,
}

impl Column {
    pub fn from_stored(
        id: ColumnId,
        title: String,
        ord: OrderKey,
        done: bool,
        created_at: Timestamp,
        updated_at: Timestamp,
        deleted_at: Option<Timestamp>,
    ) -> Result<Column, ColumnError> {
        if !is_stored_line(&title) {
            return Err(ColumnError::BlankTitle);
        }
        if updated_at < created_at || deleted_at.is_some_and(|at| at < created_at) {
            return Err(ColumnError::TimeBeforeCreation);
        }
        Ok(Column {
            id,
            title,
            ord,
            done,
            created_at,
            updated_at,
            deleted_at,
        })
    }

    pub(crate) fn new(title: &Title, ord: OrderKey, done: bool, now: Timestamp) -> Column {
        Column {
            id: ColumnId::generate(),
            title: clip(title.as_str()),
            ord,
            done,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }
    }

    pub fn id(&self) -> ColumnId {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn ord(&self) -> &OrderKey {
        &self.ord
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn deleted_at(&self) -> Option<Timestamp> {
        self.deleted_at
    }

    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none()
    }

    pub(crate) fn set_title(&mut self, title: &Title, now: Timestamp) -> bool {
        let title = clip(title.as_str());
        if self.title == title {
            return false;
        }
        self.title = title;
        self.touch(now);
        true
    }

    pub(crate) fn set_ord(&mut self, ord: OrderKey, now: Timestamp) -> bool {
        if self.ord == ord {
            return false;
        }
        self.ord = ord;
        self.touch(now);
        true
    }

    pub(crate) fn set_done(&mut self, done: bool, now: Timestamp) -> bool {
        if self.done == done {
            return false;
        }
        self.done = done;
        self.touch(now);
        true
    }

    pub(crate) fn delete(&mut self, now: Timestamp) {
        self.deleted_at = Some(now.max(self.created_at));
        self.touch(now);
    }

    pub(crate) fn undelete(&mut self, now: Timestamp) {
        self.deleted_at = None;
        self.touch(now);
    }

    fn touch(&mut self, now: Timestamp) {
        self.updated_at = now.max(self.updated_at);
    }
}

/// A column name cut to `COLUMN_TITLE_MAX` characters, trimmed again.
fn clip(title: &str) -> String {
    clip_to(title, COLUMN_TITLE_MAX)
}

/// A name cut to `max` characters, trimmed again.
fn clip_to(title: &str, max: usize) -> String {
    title
        .chars()
        .take(max)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// A column taken off the board with what happened to its cards, so the
/// status line can put it all back.
#[derive(Clone, PartialEq, Debug)]
pub struct DeletedColumn {
    pub column: ColumnId,
    pub title: String,
    /// Each card that was in it, as it was.
    pub cards: Vec<(TaskId, Card, Option<Timestamp>)>,
    /// Whether the cards went to the Trash rather than another column.
    pub trashed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    #[test]
    fn a_stored_column_needs_a_name_and_times_in_order() {
        let id = ColumnId::from_bytes(&[4; 16]).unwrap();
        let ord = OrderKey::first();
        assert_eq!(
            Column::from_stored(id, " ".into(), ord.clone(), false, t(1), t(1), None),
            Err(ColumnError::BlankTitle)
        );
        assert_eq!(
            Column::from_stored(id, "Doing".into(), ord.clone(), false, t(5), t(1), None),
            Err(ColumnError::TimeBeforeCreation)
        );
        assert!(
            Column::from_stored(id, "Doing".into(), ord, false, t(1), t(2), Some(t(3))).is_ok()
        );
    }

    #[test]
    fn a_checklist_survives_being_stored() {
        let steps = vec![
            Step::new("Buy paint", true).unwrap(),
            Step::new("  Sand the\nwalls ", false).unwrap(),
        ];
        assert_eq!(steps[1].text(), "Sand the walls", "one line, trimmed");
        assert_eq!(decode_steps(&encode_steps(&steps)), steps);
        assert_eq!(
            decode_steps("1\tok\nnonsense\n0\t \n0\tnext"),
            vec![
                Step::new("ok", true).unwrap(),
                Step::new("next", false).unwrap()
            ],
            "lines Flumen can't read are skipped"
        );
        assert!(Step::new(" \n ", false).is_none());
    }

    #[test]
    fn a_description_keeps_its_inner_lines() {
        assert_eq!(
            clean_description("\n\n  First  \n\nSecond\n\n"),
            "  First\n\nSecond"
        );
        assert_eq!(clean_description(" \n "), "");
    }

    #[test]
    fn a_long_name_is_cut() {
        let long = "x".repeat(COLUMN_TITLE_MAX + 20);
        let column = Column::new(
            &Title::parse(&long).unwrap(),
            OrderKey::first(),
            false,
            t(1),
        );
        assert_eq!(column.title().chars().count(), COLUMN_TITLE_MAX);
    }
}
