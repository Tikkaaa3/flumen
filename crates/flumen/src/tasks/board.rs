//! The Tasks page's board: columns you name, add, move, and delete, and
//! the cards in them. A card is a task the list never shows, and the list's
//! tasks never show here.

use crate::i18n::{tr, trc, tx};
use flumen_model::{Column, ColumnId, DeletedColumn, LabelId, TagColor};
use gpui::{
    Div, DragMoveEvent, MouseButton, MouseDownEvent, Pixels, Point, Render, ScrollEvent, anchored,
    deferred, point,
};

use super::card_detail::{COVER_SWATCHES, CardDetail, label_pill};
use super::*;
use crate::context_menu::{MenuRow, Swatch, menu};
use crate::editor::icons::menu as icon;
use crate::focus_page::minutes;
use crate::text_field::{Edited, on_left};

/// The key context of a card, for the keys that move it.
const BOARD_CARD: &str = "BoardCard";
/// How wide a column is.
const COLUMN_WIDTH: f32 = 264.;
/// A card's title: its text size, and the lines it wraps to before it is
/// cut, whole in a tooltip.
const CARD_TITLE_SIZE: f32 = 13.5;
const CARD_TITLE_LINES: usize = 3;
/// The gap between columns.
const COLUMN_GAP: f32 = 14.;
/// How close to the board's left or right edge a drag scrolls it.
const EDGE: f32 = 56.;
/// How far one drag move near an edge scrolls the board.
const EDGE_STEP: f32 = 18.;
/// How long a card that just landed takes to fade in.
const ARRIVE: Duration = crate::ui::SLOW;
/// A card this many days in one open column shows its days in warning.
const STUCK_DAYS: i64 = 7;
/// A day, in milliseconds.
const DAY_MS: i64 = 86_400_000;

actions!(board, [CardLeft, CardRight, CardUp, CardDown, DeleteCard]);

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-left", CardLeft, Some(BOARD_CARD)),
        KeyBinding::new("ctrl-shift-right", CardRight, Some(BOARD_CARD)),
        KeyBinding::new("ctrl-up", CardUp, Some(BOARD_CARD)),
        KeyBinding::new("ctrl-down", CardDown, Some(BOARD_CARD)),
        KeyBinding::new("delete", DeleteCard, Some(BOARD_CARD)),
    ]);
}

/// A card being dragged.
#[derive(Clone)]
pub(super) struct CardDrag {
    id: TaskId,
    title: SharedString,
}

/// A column being dragged by its header.
#[derive(Clone)]
pub(super) struct ColumnDrag {
    id: ColumnId,
    title: SharedString,
}

/// What follows the pointer while a card or a column is dragged.
struct Ghost {
    title: SharedString,
    width: f32,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        div()
            .w(px(self.width))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(8.))
            .bg(theme.lane_card)
            .border_1()
            .border_color(theme.accent)
            .text_size(px(13.5))
            .text_color(theme.text)
            .opacity(0.92)
            .child(self.title.clone())
    }
}

/// Which text the board's one open field is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FieldFor {
    /// A new card at the bottom of a column.
    Card(ColumnId),
    /// A column's new name.
    Rename(ColumnId),
    /// A new column at the right end.
    Column,
}

pub(super) struct BoardField {
    pub(super) of: FieldFor,
    field: Entity<TextField>,
    /// What opened a rename by the keys, which has them again after it.
    opener: Option<FocusHandle>,
    _subs: [Subscription; 4],
}

/// What the status line can take back on the board.
pub(super) enum BoardUndo {
    /// A column just deleted, with its cards.
    Column(DeletedColumn),
    /// The done column's cards, just cleared.
    Cleared(Vec<TaskId>),
}

/// Which due days the board's filter keeps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DueFilter {
    Overdue,
    Today,
    Week,
    NoDate,
}

impl DueFilter {
    const ALL: [DueFilter; 4] = [
        DueFilter::Overdue,
        DueFilter::Today,
        DueFilter::Week,
        DueFilter::NoDate,
    ];

    fn label(self) -> &'static str {
        match self {
            DueFilter::Overdue => tr("Overdue"),
            DueFilter::Today => tr("Due today"),
            DueFilter::Week => tr("Next 7 days"),
            DueFilter::NoDate => tr("No date"),
        }
    }

    fn keeps(self, task: &Task, today: Day) -> bool {
        match (self, task.due()) {
            (DueFilter::NoDate, due) => due.is_none(),
            (_, None) => false,
            (DueFilter::Overdue, Some(due)) => due < today && !task.is_done(),
            (DueFilter::Today, Some(due)) => due == today,
            (DueFilter::Week, Some(due)) => due >= today && due <= today.plus(6),
        }
    }
}

/// Which of the filter's dropdowns is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FilterMenu {
    Labels,
    Due,
}

/// What the board's filter keeps: words, labels, and a due day.
pub(super) struct BoardFilter {
    field: Entity<TextField>,
    labels: HashSet<LabelId>,
    due: Option<DueFilter>,
    /// Cards added while the filter was on, which stay in sight until it
    /// changes, even when they don't match.
    kept: HashSet<TaskId>,
    _subs: [Subscription; 2],
}

impl BoardFilter {
    fn active(&self, cx: &App) -> bool {
        !self.field.read(cx).text().trim().is_empty()
            || !self.labels.is_empty()
            || self.due.is_some()
    }

    /// Whether `task` shows: it holds every typed word, in its title,
    /// description, steps, or labels, has one of the chosen labels, and is
    /// due as chosen.
    fn keeps(&self, task: &Task, today: Day, library: &AppLibrary, cx: &App) -> bool {
        if self.kept.contains(&task.id()) {
            return true;
        }
        if !self.labels.is_empty() && !task.labels().iter().any(|l| self.labels.contains(l)) {
            return false;
        }
        if self.due.is_some_and(|due| !due.keeps(task, today)) {
            return false;
        }
        let typed = self.field.read(cx).text().to_lowercase();
        let words: Vec<&str> = typed.split_whitespace().collect();
        if words.is_empty() {
            return true;
        }
        let mut haystack = task.display_title().to_lowercase();
        haystack.push('\n');
        haystack.push_str(&task.description().to_lowercase());
        for step in task.steps() {
            haystack.push('\n');
            haystack.push_str(&step.text().to_lowercase());
        }
        for label in library.card_labels(task.id()) {
            haystack.push('\n');
            haystack.push_str(&label.title().to_lowercase());
        }
        words.iter().all(|word| haystack.contains(word))
    }
}

/// The board's own state on the Tasks page.
#[derive(Default)]
pub(super) struct BoardState {
    /// The one field open on the board.
    pub(super) field: Option<BoardField>,
    /// The column whose menu is open, and where.
    menu: Option<(ColumnId, Point<Pixels>)>,
    /// The card whose menu is open, and where.
    card_menu: Option<(TaskId, Point<Pixels>)>,
    /// The column whose delete question is open.
    deleting: Option<ColumnId>,
    /// What the status line can bring back, with its token.
    pub(super) deleted: Option<(BoardUndo, u64)>,
    /// The filter over the board, made when the board first shows.
    filter: Option<BoardFilter>,
    /// The filter's dropdown that is open.
    filter_menu: Option<FilterMenu>,
    /// Where the press that last closed a dropdown from outside it was, so
    /// a press on its own button closes it rather than opening it again.
    filter_closed_at: Option<Point<Pixels>>,
    /// Each column's cards as shown, so a drop among filtered cards lands
    /// between the right two.
    shown_cards: HashMap<ColumnId, Vec<TaskId>>,
    /// The task panel's fields while it shows a card.
    pub(super) detail: Option<CardDetail>,
    /// What last shaped the board's width: whether the task panel was open,
    /// the window's size, and how many columns and cards showed.
    layout: Option<(bool, (i32, i32), usize, usize)>,
    /// Where a dragged card would land: its column, and the gap among the
    /// cards shown there.
    card_drop: Option<(ColumnId, usize)>,
    /// The gap among the columns a dragged column would land in.
    column_drop: Option<usize>,
    scroll: ScrollHandle,
    /// One handle per card, so a card moved by the keys keeps them.
    card_keys: HashMap<TaskId, FocusHandle>,
    /// Each column's cards, so the wheel over a long column scrolls its
    /// cards and not the board.
    column_scroll: HashMap<ColumnId, ScrollHandle>,
    /// Cards just checked or unchecked, shown a beat where they were
    /// before they move: their column, their place, and the beat's token.
    linger: HashMap<TaskId, (ColumnId, usize, u64)>,
    /// Cards that just landed after their beat, fading in.
    arrived: HashMap<TaskId, Instant>,
    /// Scrolls the board to its right end on the next frame.
    reveal_end: bool,
    /// Where the pointer holds the scrollbar's thumb, from the thumb's
    /// left end, while it drags it.
    bar_grab: Option<f32>,
}

/// Where the board's scrollbar sits, in window pixels.
#[derive(Clone, Copy)]
struct Bar {
    /// The track's left end and width.
    left: f32,
    track: f32,
    /// The thumb's width and its left end within the track.
    thumb: f32,
    at: f32,
    /// How far the board scrolls.
    max: f32,
}

impl Bar {
    /// The board offset that puts the thumb's left end at `thumb_left`.
    fn offset_for(&self, thumb_left: f32) -> f32 {
        let room = (self.track - self.thumb).max(1.);
        -(thumb_left.clamp(0., room) / room) * self.max
    }
}

/// The gap `gap` among the shown items, counted without the one that
/// moves, which sits at `from` when it is in the same list.
fn index_without(gap: usize, from: Option<usize>) -> usize {
    match from {
        Some(from) if from < gap => gap - 1,
        _ => gap,
    }
}

/// What a card's face shows besides its title: labels above it, a colour
/// down its left edge, and a line under it of due day, estimate, repeat,
/// reminder, description, checklist, time in its column, focused time, and
/// the notes it links.
struct CardFacts {
    due: Option<(String, bool)>,
    estimate: Option<String>,
    repeats: bool,
    reminder: bool,
    notes: Vec<SharedString>,
    labels: Vec<(SharedString, TagColor)>,
    cover: Option<TagColor>,
    described: bool,
    steps: Option<(usize, usize)>,
    /// Whole days in an open column, from one.
    days: Option<i64>,
    /// Time focused on the card, when no estimate shows it already.
    focused: Option<String>,
}

impl CardFacts {
    /// The face in words, for the report.
    fn face(&self) -> String {
        let mut parts = vec![];
        if !self.labels.is_empty() {
            let names: Vec<&str> = self.labels.iter().map(|(n, _)| n.as_ref()).collect();
            parts.push(format!("labels={}", names.join(",")));
        }
        if let Some(cover) = self.cover {
            parts.push(format!("cover={}", cover.key()));
        }
        if self.described {
            parts.push("description".into());
        }
        if let Some((done, all)) = self.steps {
            parts.push(format!("steps={done}/{all}"));
        }
        if let Some(days) = self.days {
            parts.push(format!("days={days}"));
        }
        if let Some(focused) = &self.focused {
            parts.push(format!("focused={focused}"));
        }
        parts.join(" ")
    }
}

/// The place in a column's full list of a gap among the cards it shows.
fn gap_in_full(all: &[TaskId], shown: &[TaskId], gap: usize) -> usize {
    let at = |id: &TaskId| all.iter().position(|each| each == id);
    match shown.get(gap) {
        Some(next) => at(next).unwrap_or(all.len()),
        None => shown.last().and_then(at).map_or(all.len(), |last| last + 1),
    }
}

/// The column a card sits in, to tell it apart in a picker.
pub fn card_detail(task: &Task, library: &AppLibrary) -> Option<String> {
    let column = library.column(task.card()?.column())?;
    Some(trf!("Board \u{b7} {column}", column = column.title()))
}

/// What a new board's three columns are called, in the interface's
/// language. From then on they are the person's to rename.
pub fn starting_columns() -> [&'static str; 3] {
    [
        trc("board column", "To do"),
        trc("board column", "Doing"),
        trc("board column", "Done"),
    ]
}

impl TasksPage {
    /// Shows the board or the list.
    pub(super) fn set_board(&mut self, on: bool, cx: &mut Context<Self>) {
        self.end_board_field(false, cx);
        self.board.menu = None;
        self.board.card_menu = None;
        self.board.filter_menu = None;
        self.board.deleting = None;
        self.leave_view(cx);
        self.change(cx, |library, now| {
            library.set_tasks_board_with(on, starting_columns(), now)
        });
    }

    /// Closes the board's open menu, question, or field. False when none
    /// was open.
    pub(super) fn board_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let shut = self.board.menu.take().is_some()
            || self.board.card_menu.take().is_some()
            || self.board.filter_menu.take().is_some()
            || self.board.deleting.take().is_some();
        if !shut && self.card_detail_dismiss(window, cx) {
            return true;
        }
        if !shut && !self.end_board_field(false, cx) {
            return false;
        }
        if !keys::give_back_open(window, cx) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
        true
    }

    fn open_board_field(&mut self, of: FieldFor, window: &mut Window, cx: &mut Context<Self>) {
        self.end_board_field(true, cx);
        self.board.menu = None;
        let (placeholder, text) = match of {
            FieldFor::Card(_) => (tr("Card title"), String::new()),
            FieldFor::Column => (tr("Column name"), String::new()),
            FieldFor::Rename(id) => (
                tr("Column name"),
                self.library
                    .read(cx)
                    .column(id)
                    .map_or(String::new(), |c| c.title().to_owned()),
            ),
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new(placeholder, cx).compact().bare();
            field.set_text(&text, cx);
            if !text.is_empty() {
                field.select_whole(cx);
            }
            field
        });
        let submitted = cx.subscribe_in(&field, window, |page, _, _: &Submitted, window, cx| {
            page.submit_board_field(window, cx);
        });
        let cancelled = cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            let opener = page.board.field.as_ref().and_then(|f| f.opener.clone());
            page.end_board_field(false, cx);
            window.focus(&opener.unwrap_or_else(|| page.focus.clone()), cx);
        });
        let left = on_left(&field, window, cx, |page, _, cx| {
            page.end_board_field(true, cx);
        });
        // Text typed is kept as the window goes behind another one. A field
        // with nothing typed waits for the person to come back.
        let behind = cx.observe_window_activation(window, move |page, window, cx| {
            let typed = |f: &BoardField| f.field.read(cx).text() != text;
            if !window.is_window_active() && page.board.field.as_ref().is_some_and(typed) {
                page.end_board_field(true, cx);
            }
        });
        let opener = window
            .focused(cx)
            .filter(|_| matches!(of, FieldFor::Rename(_)) && window.last_input_was_keyboard());
        window.focus(&field.focus_handle(cx), cx);
        self.board.reveal_end = of == FieldFor::Column;
        self.board.field = Some(BoardField {
            of,
            field,
            opener,
            _subs: [submitted, cancelled, left, behind],
        });
        cx.notify();
    }

    /// Enter in the board's field: a card or a column is added and the
    /// field stays for the next, and a rename ends.
    fn submit_board_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.board.field else {
            return;
        };
        let (of, field) = (open.of, open.field.clone());
        let text = field.read(cx).text().to_owned();
        match of {
            // The field gave up focus on Enter, and takes it back for the
            // next one.
            FieldFor::Card(column) => {
                self.add_card(column, &text, cx);
                field.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&field.focus_handle(cx), cx);
            }
            FieldFor::Column => {
                self.change(cx, |library, now| {
                    library.add_column(&text, now);
                });
                field.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&field.focus_handle(cx), cx);
                self.board.reveal_end = true;
            }
            FieldFor::Rename(_) => {
                let keys = open.opener.clone().unwrap_or_else(|| self.focus.clone());
                self.end_board_field(true, cx);
                window.focus(&keys, cx);
            }
        }
        cx.notify();
    }

    /// Adds a card typed into a column. While the filter is on, the new card
    /// stays in sight even when it doesn't match.
    fn add_card(&mut self, column: ColumnId, text: &str, cx: &mut Context<Self>) {
        let added = self.library.update(cx, |library, cx| {
            let added = library.add_card(column, text, Clock::now(cx));
            cx.notify();
            added
        });
        if let (Some(id), Some(filter)) = (added, &mut self.board.filter) {
            filter.kept.insert(id);
        }
    }

    /// Ends the board's field, keeping what it holds when `keep`. False
    /// when none was open.
    pub(super) fn end_board_field(&mut self, keep: bool, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.board.field.take() else {
            return false;
        };
        let text = open.field.read(cx).text().to_owned();
        if keep && !text.trim().is_empty() {
            if let FieldFor::Card(column) = open.of {
                self.add_card(column, &text, cx);
            }
            self.change(cx, |library, now| match open.of {
                FieldFor::Card(_) => {}
                FieldFor::Column => {
                    library.add_column(&text, now);
                }
                FieldFor::Rename(id) => library.rename_column(id, &text, now),
            });
        }
        cx.notify();
        true
    }

    /// Lands a dragged card where the pointer shows, or at the bottom of
    /// `column` when it shows nothing there.
    fn drop_card(&mut self, drag: &CardDrag, column: ColumnId, cx: &mut Context<Self>) {
        let all: Vec<TaskId> = self
            .library
            .read(cx)
            .column_cards(column)
            .iter()
            .map(|task| task.id())
            .collect();
        let shown: Vec<TaskId> = self.board.shown_cards.get(&column).map_or_else(
            || all.clone(),
            |shown| {
                shown
                    .iter()
                    .copied()
                    .filter(|id| all.contains(id))
                    .collect()
            },
        );
        let gap = match self.board.card_drop.take() {
            Some((on, gap)) if on == column => gap.min(shown.len()),
            _ => shown.len(),
        };
        let from = all.iter().position(|id| *id == drag.id);
        let index = index_without(gap_in_full(&all, &shown, gap), from);
        self.move_card(drag.id, column, index, cx);
    }

    fn move_card(&mut self, id: TaskId, column: ColumnId, index: usize, cx: &mut Context<Self>) {
        let today = Clock::today(cx);
        let checked = self.library.update(cx, |library, cx| {
            let now = Clock::now(cx);
            let checked = library.move_card(id, column, index, today, now);
            cx.notify();
            checked
        });
        if let Some(completion) = checked {
            self.offer_check(completion, cx);
        }
    }

    /// The status line offers to take back a check of a repeating card.
    fn offer_check(&mut self, completion: Completion, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let task = library.task(completion.task());
        let title: SharedString = task
            .map_or("", Task::display_title)
            .trim()
            .to_owned()
            .into();
        let next = task.and_then(Task::due);
        let token = self.token();
        self.deleted = None;
        self.completed = None;
        self.board.deleted = None;
        self.checked = Some(Checked {
            completion,
            title,
            next,
            token,
        });
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if page.checked.as_ref().is_some_and(|c| c.token == token) {
                    page.checked = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Lands a dragged column where the pointer shows.
    fn drop_column(&mut self, drag: &ColumnDrag, cx: &mut Context<Self>) {
        let Some(gap) = self.board.column_drop.take() else {
            cx.notify();
            return;
        };
        let from = self
            .library
            .read(cx)
            .board_columns()
            .iter()
            .position(|c| c.id() == drag.id);
        let index = index_without(gap, from);
        let id = drag.id;
        self.change(cx, |library, now| library.move_column(id, index, now));
    }

    /// Moves a card by the keys: `dx` columns across, landing at the same
    /// height, or `dy` places up or down its column.
    fn nudge_card(&mut self, id: TaskId, dx: isize, dy: isize, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let Some(column) = library.task(id).and_then(Task::card).map(|c| c.column()) else {
            return;
        };
        let columns: Vec<ColumnId> = library.board_columns().iter().map(|c| c.id()).collect();
        let Some(at) = columns.iter().position(|c| *c == column) else {
            return;
        };
        let cards = library.column_cards(column);
        let Some(place) = cards.iter().position(|task| task.id() == id) else {
            return;
        };
        let (to, index) = if dx != 0 {
            let Some(to) = at.checked_add_signed(dx).and_then(|k| columns.get(k)) else {
                return;
            };
            (*to, place.min(library.column_cards(*to).len()))
        } else {
            let Some(index) = place.checked_add_signed(dy).filter(|k| *k < cards.len()) else {
                return;
            };
            (column, index)
        };
        self.move_card(id, to, index, cx);
    }

    /// Deletes a column whose cards go to `to`, or to the Trash, and offers
    /// to bring it all back.
    fn delete_column(&mut self, id: ColumnId, to: Option<ColumnId>, cx: &mut Context<Self>) {
        self.board.deleting = None;
        self.board.menu = None;
        let deleted = self.library.update(cx, |library, cx| {
            let deleted = library.delete_column(id, to, Clock::now(cx));
            cx.notify();
            deleted
        });
        let Some(deleted) = deleted else {
            return;
        };
        if self
            .inspector
            .as_ref()
            .is_some_and(|i| deleted.trashed && deleted.cards.iter().any(|c| c.0 == i.task))
        {
            self.inspector = None;
        }
        let token = self.token();
        self.deleted = None;
        self.completed = None;
        self.checked = None;
        self.board.deleted = Some((BoardUndo::Column(deleted), token));
        self.forget_board_undo(token, cx);
    }

    /// Deletes the done column's cards, and offers to bring them back.
    fn clear_done_cards(&mut self, cx: &mut Context<Self>) {
        self.board.menu = None;
        let cleared = self.library.update(cx, |library, cx| {
            let cleared = library.clear_done_cards(Clock::now(cx));
            cx.notify();
            cleared
        });
        if cleared.is_empty() {
            return;
        }
        if self
            .inspector
            .as_ref()
            .is_some_and(|i| cleared.contains(&i.task))
        {
            self.inspector = None;
        }
        let token = self.token();
        self.deleted = None;
        self.completed = None;
        self.checked = None;
        self.board.deleted = Some((BoardUndo::Cleared(cleared), token));
        self.forget_board_undo(token, cx);
    }

    /// Lets the status line's offer go once its time is up.
    fn forget_board_undo(&mut self, token: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if page
                    .board
                    .deleted
                    .as_ref()
                    .is_some_and(|(_, t)| *t == token)
                {
                    page.board.deleted = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Asks where a column's cards go before deleting it, or deletes an
    /// empty one at once.
    fn ask_delete_column(&mut self, id: ColumnId, cx: &mut Context<Self>) {
        self.board.menu = None;
        if self.library.read(cx).column_cards(id).is_empty() {
            self.delete_column(id, None, cx);
        } else {
            self.board.deleting = Some(id);
            cx.notify();
        }
    }

    pub(super) fn undo_delete_column(&mut self, cx: &mut Context<Self>) {
        match self.board.deleted.take() {
            Some((BoardUndo::Column(deleted), _)) => {
                self.change(cx, |library, now| library.undo_delete_column(&deleted, now));
            }
            Some((BoardUndo::Cleared(cards), _)) => {
                self.change(cx, |library, now| library.restore_cards(&cards, now));
            }
            None => {}
        }
    }

    /// The status line's words for a deleted column or cleared cards.
    pub(super) fn board_status(&self) -> Option<String> {
        let deleted = match &self.board.deleted.as_ref()?.0 {
            BoardUndo::Column(deleted) => deleted,
            BoardUndo::Cleared(cards) => {
                return Some(trn!(
                    "Cleared {count} done card",
                    "Cleared {count} done cards",
                    cards.len()
                ));
            }
        };
        let cards = deleted.cards.len();
        let title = &deleted.title;
        Some(match (cards, deleted.trashed) {
            (0, _) => trf!("Deleted the column \u{201c}{title}\u{201d}", title = title),
            (_, true) => trn!(
                "Deleted \u{201c}{title}\u{201d} and its card",
                "Deleted \u{201c}{title}\u{201d} and its {count} cards",
                cards,
                title = title
            ),
            (_, false) => trn!(
                "Deleted \u{201c}{title}\u{201d} and moved its card",
                "Deleted \u{201c}{title}\u{201d} and moved its {count} cards",
                cards,
                title = title
            ),
        })
    }

    /// Shows a card from elsewhere: the board, with the card highlighted.
    pub(super) fn show_card(&mut self, id: TaskId, cx: &mut Context<Self>) {
        self.library.update(cx, |library, cx| {
            library.set_tasks_board_with(true, starting_columns(), Clock::now(cx));
            library.navigate(Page::Tasks);
            cx.notify();
        });
        let token = self.token();
        self.highlight = Some((id, token));
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(HIGHLIGHT_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if page.highlight.is_some_and(|(_, t)| t == token) {
                    page.highlight = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The switch between the list and the board, at the top right of the
    /// page: two segments with their icons, the one in use raised.
    pub(super) fn mode_switch(
        &self,
        board: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let options = [
            (tr("List"), false, icons::menu::LIST),
            (tr("Board"), true, icons::menu::SPACE),
        ];
        let buttons = options
            .into_iter()
            .enumerate()
            .map(|(k, (label, on, glyph))| {
                let selected = on == board;
                ui::segment(
                    keys::tab_stop(
                        div().id(SharedString::from(format!("tasks-mode-{label}"))),
                        Role::Tab,
                        label,
                        theme,
                    )
                    .aria_selected(selected),
                    selected,
                    true,
                    theme,
                )
                .px(px(8.))
                .child(probe("tasks-mode", k))
                .child(
                    div()
                        .flex_none()
                        .text_color(if selected { theme.ink_2 } else { theme.ink_3 })
                        .child(ui::glyph(glyph, ui::ICON_SM)),
                )
                .child(label)
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    if page.library.read(cx).ui().tasks_board() != on {
                        page.set_board(on, cx);
                    }
                }))
            });
        ui::segments("tasks-modes", tr("List or board"), theme).children(buttons)
    }

    fn card_facts(
        task: &Task,
        in_done: bool,
        today: Day,
        now: Timestamp,
        library: &AppLibrary,
    ) -> CardFacts {
        let worked = library.time_worked_ms(task.id());
        let since = task
            .card()
            .and_then(|card| card.since())
            .unwrap_or(task.created_at());
        let days = (now.as_millis() - since.as_millis()) / DAY_MS;
        let (checked, steps) = task.steps_done();
        CardFacts {
            due: task
                .due()
                .map(|due| (dates::chip(due, today), !task.is_done() && due < today)),
            estimate: task
                .estimate()
                .map(|estimate| dates::estimate_progress(estimate, worked)),
            repeats: task.repeat().is_some(),
            reminder: task.reminder().is_some() && !task.is_done(),
            notes: library
                .task_spaces(task.id())
                .into_iter()
                .filter_map(|id| library.space(id))
                .map(display_title)
                .collect(),
            labels: library
                .card_labels(task.id())
                .iter()
                .map(|l| (l.title().to_owned().into(), l.color()))
                .collect(),
            cover: task.cover(),
            described: !task.description().is_empty(),
            steps: (steps > 0).then_some((checked, steps)),
            days: (days >= 1 && !in_done && !task.is_done()).then_some(days),
            focused: (worked >= 60_000 && task.estimate().is_none()).then(|| minutes(worked)),
        }
    }

    /// The board: its columns left to right, then the column that adds one.
    /// The board and, apart, its filters for the header's second line.
    pub(super) fn board_view(
        &mut self,
        today: Day,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        if !cx.has_active_drag() {
            self.board.card_drop = None;
            self.board.column_drop = None;
        }
        if std::mem::take(&mut self.board.reveal_end) {
            // The frame's layout keeps the offset inside the board.
            let y = self.board.scroll.offset().y;
            self.board.scroll.set_offset(point(px(-100_000.), y));
        }
        self.board
            .arrived
            .retain(|_, at| motion::enabled() && at.elapsed() < ARRIVE);
        struct Shown {
            column: Column,
            cards: Vec<(Task, CardFacts)>,
        }
        if self.board.filter.is_none() {
            let field = cx.new(|cx| TextField::new(tx("Filter cards"), cx).compact().bare());
            let edited = cx.subscribe(&field, |page: &mut Self, _, _: &Edited, cx| {
                if let Some(filter) = &mut page.board.filter {
                    filter.kept.clear();
                }
                cx.notify();
            });
            let cleared =
                cx.subscribe_in(&field, window, |page, field, _: &Cancelled, window, cx| {
                    field.update(cx, |f, cx| f.set_text("", cx));
                    window.focus(&page.focus, cx);
                });
            self.board.filter = Some(BoardFilter {
                field,
                labels: HashSet::new(),
                due: None,
                kept: HashSet::new(),
                _subs: [edited, cleared],
            });
        }
        let now = Clock::now(cx);
        let library = self.library.read(cx);
        // A label deleted since it was chosen filters nothing.
        if let Some(filter) = &mut self.board.filter {
            filter
                .labels
                .retain(|l| library.label(*l).is_some_and(|l| l.is_live()));
        }
        let filter = self.board.filter.as_ref().filter(|f| f.active(cx));
        let words = self.filter.is_some();
        let mut total = 0;
        let shown: Vec<Shown> = library
            .board_columns()
            .into_iter()
            .map(|column| {
                let cards = library.column_cards(column.id());
                total += cards.len();
                Shown {
                    column: column.clone(),
                    cards: cards
                        .into_iter()
                        .filter(|task| filter.is_none_or(|f| f.keeps(task, today, library, cx)))
                        .filter(|task| self.passes(task.display_title()))
                        .map(|task| {
                            let facts =
                                Self::card_facts(task, column.is_done(), today, now, library);
                            (task.clone(), facts)
                        })
                        .collect(),
                }
            })
            .collect();
        let filtering = filter.is_some() || words;
        let has_done = library.done_column().is_some();
        // A card in its beat shows where it was, checked as it is now.
        let mut shown = shown;
        for (id, (was, at, _)) in &self.board.linger {
            let Some(from) = shown
                .iter()
                .position(|s| s.cards.iter().any(|(task, _)| task.id() == *id))
            else {
                continue;
            };
            let Some(to) = shown.iter().position(|s| s.column.id() == *was) else {
                continue;
            };
            if from == to {
                continue;
            }
            let k = shown[from]
                .cards
                .iter()
                .position(|(task, _)| task.id() == *id)
                .expect("found above");
            let card = shown[from].cards.remove(k);
            let at = (*at).min(shown[to].cards.len());
            shown[to].cards.insert(at, card);
        }
        self.board.shown_cards = shown
            .iter()
            .map(|s| (s.column.id(), s.cards.iter().map(|(t, _)| t.id()).collect()))
            .collect();
        let showing: usize = shown.iter().map(|s| s.cards.len()).sum();
        let column_ids: HashSet<ColumnId> = shown.iter().map(|s| s.column.id()).collect();
        self.board
            .column_scroll
            .retain(|id, _| column_ids.contains(id));
        for id in &column_ids {
            self.board.column_scroll.entry(*id).or_default();
        }
        let ids: HashSet<TaskId> = shown
            .iter()
            .flat_map(|s| s.cards.iter().map(|(task, _)| task.id()))
            .collect();
        self.board.card_keys.retain(|id, _| ids.contains(id));
        for id in &ids {
            self.board
                .card_keys
                .entry(*id)
                // A handle an element tracks says itself that it is a stop.
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        FocusReport::observe_board(
            cx,
            crate::report::BoardSnapshot {
                columns: shown
                    .iter()
                    .map(|s| {
                        (
                            s.column.title().to_owned(),
                            s.column.is_done(),
                            s.cards
                                .iter()
                                .map(|(task, facts)| {
                                    (
                                        task.display_title().trim().to_owned(),
                                        task.is_done(),
                                        facts.face(),
                                    )
                                })
                                .collect(),
                        )
                    })
                    .collect(),
                undo: self
                    .board_status()
                    .or_else(|| self.deleted.as_ref().map(|d| d.title.to_string()))
                    .or_else(|| self.completed.as_ref().map(|c| c.title.to_string()))
                    .or_else(|| self.checked.as_ref().map(|c| c.title.to_string())),
                deleting: self
                    .board
                    .deleting
                    .and_then(|id| shown.iter().find(|s| s.column.id() == id))
                    .map(|s| s.column.title().to_owned()),
            },
        );
        let count = shown.len();
        // The scrollbar reads the board's last layout, so when what shapes
        // it changes, one more frame draws the bar for the new one.
        let size = window.viewport_size();
        let layout = (
            self.inspector.is_some(),
            (f32::from(size.width) as i32, f32::from(size.height) as i32),
            count,
            showing,
        );
        if self.board.layout.replace(layout) != Some(layout) {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let others: Vec<(ColumnId, SharedString)> = shown
            .iter()
            .map(|s| (s.column.id(), s.column.title().to_owned().into()))
            .collect();
        let mut first_card = 0;
        let columns: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(ix, s)| {
                let element = self.board_column(
                    ix, first_card, &s.column, &s.cards, count, &others, theme, window, cx,
                );
                first_card += s.cards.len();
                element
            })
            .collect();
        let add_column = self.add_column_slot(count, theme, cx);
        let menu = self
            .board
            .menu
            .map(|(id, at)| self.column_menu(id, at, count, theme, cx));
        let card_menu = self
            .board
            .card_menu
            .filter(|(id, _)| ids.contains(id))
            .map(|(id, at)| self.card_menu(id, at, theme, cx));
        let filter_bar = self.filter_bar(filtering, showing, total, theme, cx);
        // Without a done column, checked cards stay put, and this says how
        // to choose one.
        let no_done = (!has_done).then(|| {
            div()
                .flex_none()
                .mx(px(32.))
                .mb(px(12.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(ui::R3))
                .border_1()
                .border_color(theme.line)
                .text_size(px(ui::TEXT_SM))
                .text_color(theme.ink_3)
                .child(tr(
                    "No column counts as done, so a checked card stays where it is. \
                     To choose one, open a column\u{2019}s \u{b7}\u{b7}\u{b7} menu and pick \
                     \u{201c}Use as the done column\u{201d}.",
                ))
        });
        let board = div()
            .id("board")
            .flex()
            .flex_row()
            .items_start()
            .gap(px(COLUMN_GAP))
            .flex_initial()
            .min_h_0()
            .w_full()
            .overflow_x_scroll()
            .track_scroll(&self.board.scroll)
            .relative()
            .child(probe("board", 0))
            .px(px(32.))
            .pt(px(0.))
            .pb(px(10.))
            .children(columns)
            .child(add_column)
            .children(menu)
            .children(card_menu)
            // Dragging near an edge scrolls the board that way.
            .on_drag_move(cx.listener(|page, event: &DragMoveEvent<CardDrag>, _, cx| {
                page.drag_near_edge(event.bounds, event.event.position, cx);
            }))
            .on_drag_move(
                cx.listener(|page, event: &DragMoveEvent<ColumnDrag>, _, cx| {
                    page.drag_near_edge(event.bounds, event.event.position, cx);
                }),
            );
        // The board keeps the list's column, as the design does, with Add
        // column under it.
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .children(no_done)
            .child(board)
            .children(self.board_scrollbar(theme, cx))
            // A thumb held by the pointer follows it anywhere over the board,
            // and lets go on release.
            .on_mouse_move(cx.listener(|page, event: &gpui::MouseMoveEvent, _, cx| {
                if page.board.bar_grab.is_some() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        page.drag_bar(f32::from(event.position.x), cx);
                    } else {
                        page.board.bar_grab = None;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|page, _, _, cx| {
                    if page.board.bar_grab.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|page, _, _, cx| {
                    if page.board.bar_grab.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .into_any_element();
        (filter_bar, body)
    }

    fn bar(&self) -> Option<Bar> {
        let max = f32::from(self.board.scroll.max_offset().x);
        let bounds = self.board.scroll.bounds();
        let view = f32::from(bounds.size.width);
        // The board's padding overflows it by about 64 pixels when every
        // column is in sight, and that needs no bar.
        if max < 80. || view < 1. {
            return None;
        }
        let track = (view - 64.).max(1.);
        let thumb = (track * view / (view + max)).max(32.).min(track);
        let along = -f32::from(self.board.scroll.offset().x) / max;
        Some(Bar {
            left: f32::from(bounds.left()) + 32.,
            track,
            thumb,
            at: along * (track - thumb),
            max,
        })
    }

    /// Moves the held thumb so it sits under the pointer at `x`.
    fn drag_bar(&mut self, x: f32, cx: &mut Context<Self>) {
        let (Some(bar), Some(grab)) = (self.bar(), self.board.bar_grab) else {
            return;
        };
        let y = self.board.scroll.offset().y;
        let to = px(bar.offset_for(x - bar.left - grab));
        if to != self.board.scroll.offset().x {
            self.board.scroll.set_offset(point(to, y));
            cx.notify();
        }
    }

    /// Scrolls the board while a drag is near its left or right edge.
    fn drag_near_edge(
        &mut self,
        bounds: gpui::Bounds<Pixels>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !bounds.contains(&at) {
            return;
        }
        let step = if at.x < bounds.left() + px(EDGE) {
            EDGE_STEP
        } else if at.x > bounds.right() - px(EDGE) {
            -EDGE_STEP
        } else {
            return;
        };
        let offset = self.board.scroll.offset();
        let max = self.board.scroll.max_offset().x;
        let x = (offset.x + px(step)).clamp(-max, px(0.));
        if x != offset.x {
            self.board.scroll.set_offset(point(x, offset.y));
            cx.notify();
        }
    }

    /// A thin bar under the board that shows how far it is scrolled, when
    /// its columns don't all fit. Pressing the track jumps there, and the
    /// thumb drags.
    fn board_scrollbar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = self.bar()?;
        let held = self.board.bar_grab.is_some();
        let (thumb_color, hover_color) = (theme.tab_stroke, theme.faint);
        Some(
            div()
                .flex_none()
                .h(px(16.))
                .px(px(24.))
                .flex()
                .items_center()
                .child(
                    div()
                        .id("board-scrollbar")
                        .relative()
                        .w_full()
                        .h(px(12.))
                        .flex()
                        .items_center()
                        .child(probe("board-scrollbar", 0))
                        .child(div().w_full().h(px(6.)).rounded(px(3.)).bg(theme.hover))
                        .child(
                            div()
                                .absolute()
                                .top(px(3.))
                                .h(px(6.))
                                .left(px(bar.at))
                                .w(px(bar.thumb))
                                .rounded(px(3.))
                                .bg(if held { hover_color } else { thumb_color })
                                .hover(move |s| s.bg(hover_color))
                                .child(probe("board-scrollbar-thumb", 0)),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |page, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let x = f32::from(event.position.x) - bar.left;
                                let on_thumb = x >= bar.at && x <= bar.at + bar.thumb;
                                // Off the thumb, the thumb jumps to centre
                                // on the press and drags from there.
                                let grab = if on_thumb { x - bar.at } else { bar.thumb / 2. };
                                page.board.bar_grab = Some(grab);
                                page.drag_bar(f32::from(event.position.x), cx);
                                cx.notify();
                            }),
                        ),
                )
                .into_any_element(),
        )
    }

    #[expect(clippy::too_many_arguments, reason = "one column's parts")]
    fn board_column(
        &self,
        ix: usize,
        first_card: usize,
        column: &Column,
        cards: &[(Task, CardFacts)],
        count: usize,
        others: &[(ColumnId, SharedString)],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = column.id();
        let title: SharedString = column.title().to_owned().into();
        let renaming = self
            .board
            .field
            .as_ref()
            .filter(|f| f.of == FieldFor::Rename(id))
            .map(|f| f.field.clone());
        let hover = theme.hover;
        let name: AnyElement = match renaming {
            Some(field) => div()
                .relative()
                .flex_1()
                .min_w_0()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(ui::R2))
                .bg(theme.raised)
                .shadow(theme.shadow(1))
                .text_size(px(ui::TEXT))
                .font_weight(ui::SEMIBOLD)
                .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                    page.end_board_field(true, cx);
                }))
                .child(field)
                .child(probe("board-rename", 0))
                .into_any_element(),
            None => keys::tab_stop(
                div().id(SharedString::from(format!("board-title-{id}"))),
                Role::Button,
                trf!("Rename {title}", title = title),
                theme,
            )
            .relative()
            .flex_initial()
            .min_w_0()
            .px(px(2.))
            .py(px(2.))
            .rounded(px(ui::R1))
            .text_size(px(ui::TEXT))
            .font_weight(ui::SEMIBOLD)
            .text_color(theme.ink)
            .truncate()
            .hover(move |s| s.bg(hover))
            .child(probe("board-column-title", ix))
            .child(title.clone())
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| {
                cx.stop_propagation();
                page.open_board_field(FieldFor::Rename(id), window, cx);
            }))
            .into_any_element(),
        };
        // The done column says so with a check in the accent's ink.
        let done_mark = column.is_done().then(|| {
            div()
                .flex_none()
                .child(icons::icon(icon::CHECK, ui::ICON_SM, theme.accent_ink))
        });
        let shown_count = div()
            .flex_none()
            .text_size(px(ui::TEXT_SM))
            .font_weight(ui::MEDIUM)
            .text_color(theme.ink_3)
            .child(cards.len().to_string());
        let head_group = SharedString::from(format!("board-head-{id}"));
        let menu_open = self.board.menu.is_some_and(|(open, _)| open == id);
        let more = ui::on_hover(
            ui::icon_button(
                SharedString::from(format!("board-menu-{id}")),
                icon::MORE,
                tr("Column actions"),
                ui::H_SM,
                ui::Lit::Off,
                theme,
            ),
            head_group.clone(),
            theme,
        )
        .aria_expanded(menu_open)
        // The column's actions show with the pointer on its head; its pen
        // renames it, as the design's does. Drawn unseen otherwise, so
        // their probes stay.
        .child(probe("board-column-menu", ix))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |page, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                page.board.menu = match page.board.menu {
                    Some((open, _)) if open == id => None,
                    _ => Some((id, event.position)),
                };
                cx.notify();
            }),
        )
        .cursor_pointer()
        // The mouse opened it as it was pressed.
        .on_click(cx.listener(move |page, event: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if matches!(event, ClickEvent::Keyboard(_)) {
                page.board.menu = Some((id, event.position()));
                cx.notify();
            }
        }));
        // For the pointer: the title beside it is the keys' way to rename.
        let pen = ui::on_hover(
            ui::icon_button(
                SharedString::from(format!("board-pen-{id}")),
                icon::PEN,
                trf!("Rename {title}", title = title),
                ui::H_SM,
                ui::Lit::Off,
                theme,
            ),
            head_group,
            theme,
        )
        .tab_stop(false)
        .child(probe("board-column-rename", ix))
        .tooltip(crate::key_sheet::tooltip(tr("Rename column"), &[]))
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, window, cx| {
            cx.stop_propagation();
            page.open_board_field(FieldFor::Rename(id), window, cx);
        }));
        let drag = ColumnDrag {
            id,
            title: title.clone(),
        };
        let header = div()
            .id(SharedString::from(format!("board-header-{id}")))
            .group(SharedString::from(format!("board-head-{id}")))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .h(px(32.))
            .pl(px(4.))
            .pr(px(2.))
            .cursor_grab()
            .child(name)
            .child(shown_count)
            .children(done_mark)
            .child(div().flex_1())
            .child(more)
            .child(pen)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |page, event: &MouseDownEvent, _, cx| {
                    page.board.menu = Some((id, event.position));
                    cx.notify();
                }),
            )
            .on_drag(drag, |drag: &ColumnDrag, _, _, cx| {
                cx.new(|_| Ghost {
                    title: drag.title.clone(),
                    width: 200.,
                })
            });

        let question = (self.board.deleting == Some(id))
            .then(|| self.delete_question(id, &title, cards.len(), others, theme, cx));

        let dropping = self
            .board
            .card_drop
            .filter(|(on, _)| *on == id)
            .map(|(_, gap)| gap);
        let list: Vec<AnyElement> = cards
            .iter()
            .enumerate()
            .map(|(k, (task, facts))| {
                self.board_card(
                    first_card + k,
                    k,
                    id,
                    task,
                    facts,
                    dropping == Some(k),
                    theme,
                    window,
                    cx,
                )
            })
            .collect();
        let adding = self
            .board
            .field
            .as_ref()
            .filter(|f| f.of == FieldFor::Card(id))
            .map(|f| f.field.clone());
        let add: AnyElement = match adding {
            Some(field) => div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(5.))
                .child(
                    div()
                        .relative()
                        .px(px(10.))
                        .py(px(9.))
                        .rounded(px(ui::R3))
                        .bg(theme.raised)
                        .shadow(vec![gpui::BoxShadow {
                            color: theme.accent,
                            offset: gpui::point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(1.),
                            inset: false,
                        }])
                        .text_size(px(13.5))
                        .child(field)
                        .child(probe("board-add-card-field", ix)),
                )
                .child(field_hint(tr("Enter adds \u{b7} Esc closes"), theme))
                .into_any_element(),
            None => keys::tab_stop(
                div().id(SharedString::from(format!("board-add-{id}"))),
                Role::Button,
                trf!("Add a card to {title}", title = title),
                theme,
            )
            .map(|add| quiet_row(add, 30., theme))
            .child(probe("board-add-card", ix))
            .child(ui::glyph(icon::PLUS, ui::ICON_SM))
            .child(tr("Add card"))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| {
                cx.stop_propagation();
                page.open_board_field(FieldFor::Card(id), window, cx);
            }))
            .into_any_element(),
        };
        let shown = cards.len();
        // Below the last card, a drop lands at the bottom.
        let end = div()
            .id(SharedString::from(format!("board-end-{id}")))
            .relative()
            .flex_none()
            .min_h(px(if shown == 0 { 40. } else { 0. }))
            .when(dropping == Some(shown), |end| {
                end.child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(theme.accent),
                )
            })
            .child(probe("board-column-end", ix))
            .on_drag_move(
                cx.listener(move |page, event: &DragMoveEvent<CardDrag>, _, cx| {
                    if event.bounds.contains(&event.event.position)
                        && page.board.card_drop != Some((id, shown))
                    {
                        page.board.card_drop = Some((id, shown));
                        cx.notify();
                    }
                }),
            );
        let column_gap = self.board.column_drop;
        let cards_scroll = self.board.column_scroll.get(&id).cloned();
        let line = |left: bool| {
            div()
                .absolute()
                .top(px(4.))
                .bottom(px(4.))
                .when(left, |l| l.left(px(-COLUMN_GAP / 2. - 1.)))
                .when(!left, |l| l.right(px(-COLUMN_GAP / 2. - 1.)))
                .w(px(2.))
                .rounded(px(1.))
                .bg(theme.accent)
        };
        let cards_list = div()
            .id(SharedString::from(format!("board-cards-{id}")))
            .flex()
            .flex_col()
            .flex_shrink(1.)
            .min_h_0()
            .gap(px(6.))
            .overflow_y_scroll()
            .when_some(cards_scroll.clone(), |list, handle| {
                list.track_scroll(&handle)
            })
            // A column long enough to scroll keeps an up-and-down wheel for
            // its cards; elsewhere the wheel moves the board sideways.
            .on_scroll(move |event: &ScrollEvent, window, cx| {
                let Some(handle) = &cards_scroll else {
                    return;
                };
                let delta = event.delta.pixel_delta(window.line_height());
                if handle.max_offset().y > px(0.) && delta.y.abs() >= delta.x.abs() {
                    cx.stop_propagation();
                }
            })
            .children(list)
            .child(end);
        div()
            .id(SharedString::from(format!("board-column-{id}")))
            .role(Role::Group)
            .aria_label(title.clone())
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(COLUMN_WIDTH))
            .max_h_full()
            // The column's room takes drops below its lane too.
            .min_h(px(290.))
            .child(probe("board-column", ix))
            .when(column_gap == Some(ix), |c| c.child(line(true)))
            .when(column_gap == Some(ix + 1) && ix + 1 == count, |c| {
                c.child(line(false))
            })
            .child(header)
            .children(question)
            .child(
                // The lane: the fainter well with a hairline and a 12 px
                // corner, its cards 6 px apart, Add card at its foot.
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink(1.)
                    .min_h_0()
                    .p(px(6.))
                    .gap(px(6.))
                    .rounded(px(ui::R4))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.well_2)
                    .child(cards_list)
                    .child(add),
            )
            .on_drag_move(
                cx.listener(move |page, event: &DragMoveEvent<ColumnDrag>, _, cx| {
                    let (bounds, at) = (event.bounds, event.event.position);
                    if bounds.contains(&at) {
                        let gap = ix + usize::from(at.x > bounds.center().x);
                        if page.board.column_drop != Some(gap) {
                            page.board.column_drop = Some(gap);
                            cx.notify();
                        }
                    }
                }),
            )
            .on_drop(cx.listener(move |page, drag: &CardDrag, _, cx| {
                page.drop_card(drag, id, cx);
            }))
            .on_drop(cx.listener(|page, drag: &ColumnDrag, _, cx| {
                page.drop_column(drag, cx);
            }))
            .into_any_element()
    }

    #[expect(clippy::too_many_arguments, reason = "one card's parts")]
    fn board_card(
        &self,
        nth: usize,
        k: usize,
        column: ColumnId,
        task: &Task,
        facts: &CardFacts,
        drop_before: bool,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = task.id();
        let title: SharedString = task.display_title().trim().to_owned().into();
        let done = task.is_done();
        let inspected = self.inspector.as_ref().is_some_and(|i| i.task == id);
        let highlighted = self.highlight.is_some_and(|(task, _)| task == id);
        let pop = self.check_pops.get(&id).and_then(|started| {
            let t = started.elapsed().as_secs_f32() / motion::CHECK_POP.as_secs_f32();
            (t < 1.).then_some(t)
        });
        let check = check_box_pop(format!("card-check-{id}"), title.clone(), done, pop, theme)
            // The box always shows in the card's gutter, as the design's.
            .mt(px(2.))
            .child(probe("board-card-check", nth))
            .cursor_pointer()
            .on_click(cx.listener(move |page, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if page.takes_check_click(id, event.click_count(), cx) {
                    page.toggle_card(id, cx);
                }
            }));
        let renaming = self.rename.as_ref().filter(|r| r.task == id);
        let is_renaming = renaming.is_some();
        let name: AnyElement = match renaming {
            Some(rename) => div()
                .id("card-rename")
                .relative()
                .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                    page.end_rename(true, cx);
                }))
                .cursor_pointer()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(rename.field.clone())
                .child(probe("board-card-rename", 0))
                .into_any_element(),
            // Up to three lines, then cut, with the whole title in a
            // tooltip.
            None => div()
                .id(SharedString::from(format!("card-title-{id}")))
                .relative()
                .text_size(px(CARD_TITLE_SIZE))
                .line_height(px(19.))
                .text_color(theme.ink)
                .line_clamp(CARD_TITLE_LINES)
                .text_ellipsis()
                .when(done, |t| t.line_through().text_color(theme.ink_3))
                .child(title.clone())
                .child(self.title_room.probe(id))
                .when(
                    self.title_room
                        .cut(id, &title, CARD_TITLE_SIZE, CARD_TITLE_LINES, window),
                    |t| t.tooltip(super::title_tip(title.clone())),
                )
                .into_any_element(),
        };
        // A card that just landed after its beat fades in.
        let fade = self
            .board
            .arrived
            .get(&id)
            .map(|at| at.elapsed().as_secs_f32() / ARRIVE.as_secs_f32())
            .filter(|t| *t < 1.);
        if fade.is_some() {
            window.request_animation_frame();
        }
        let mut facts_row: Vec<AnyElement> = vec![];
        let labels = (!facts.labels.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(10.))
                .gap_y(px(2.))
                .children(
                    facts
                        .labels
                        .iter()
                        .map(|(name, color)| label_pill(name.clone(), *color, theme)),
                )
        });
        if let Some((day, overdue)) = &facts.due {
            facts_row.push(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(ui::TEXT_SM))
                    .text_color(if *overdue { theme.warn } else { theme.ink_3 })
                    .child(ui::glyph(icon::CALENDAR, 13.))
                    .child(day.clone())
                    .into_any_element(),
            );
        }
        // A card's facts in one style: a 13 px stroke icon and 12 px text
        // in the third ink, or a colour that says something.
        let glyph = |glyph: icons::Glyph, color| {
            div()
                .flex_none()
                .text_color(color)
                .child(ui::glyph(glyph, 13.))
                .into_any_element()
        };
        let counted = |glyph: icons::Glyph, text: String, color| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .text_size(px(ui::TEXT_SM))
                .text_color(color)
                .child(ui::glyph(glyph, 13.))
                .child(text)
                .into_any_element()
        };
        if facts.repeats {
            facts_row.push(glyph(icon::REPEAT, theme.ink_3));
        }
        if facts.reminder {
            facts_row.push(glyph(icon::BELL, theme.accent_ink));
        }
        if let Some(estimate) = &facts.estimate {
            facts_row.push(counted(icon::CLOCK, estimate.clone(), theme.ink_3));
        }
        if let Some(focused) = &facts.focused {
            facts_row.push(counted(icon::TIMER, focused.clone(), theme.ink_3));
        }
        if facts.described {
            facts_row.push(glyph(icon::PILCROW, theme.ink_3));
        }
        if let Some((checked, all)) = facts.steps {
            let color = if checked == all {
                theme.accent_ink
            } else {
                theme.ink_3
            };
            facts_row.push(counted(icon::CHECKLIST, format!("{checked}/{all}"), color));
        }
        if let Some(days) = facts.days {
            let color = if days >= STUCK_DAYS {
                theme.warn
            } else {
                theme.ink_3
            };
            facts_row.push(counted(
                icon::HISTORY,
                trf!("{count}d", count = days),
                color,
            ));
        }
        if let Some(first) = facts.notes.first() {
            let more = facts.notes.len() - 1;
            facts_row.push(
                div()
                    .flex()
                    .flex_initial()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(ui::TEXT_SM))
                    .text_color(theme.ink_2)
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.ink_3)
                            .child(ui::glyph(icon::PAGE, 13.)),
                    )
                    .child(div().truncate().child(first.clone()))
                    .when(more > 0, |chip| chip.child(format!("+{more}")))
                    .into_any_element(),
            );
        }
        let drag = CardDrag {
            id,
            title: title.clone(),
        };
        // Under the pointer a card lifts to the medium shadow.
        let lift = theme.shadow(2);
        let mut card = keys::tab_stop(
            div().id(SharedString::from(format!("card-{id}"))),
            Role::ListItem,
            title.clone(),
            theme,
        )
        .aria_selected(inspected)
        .key_context(BOARD_CARD);
        if let Some(keys) = self.board.card_keys.get(&id) {
            card = card.track_focus(keys);
        }
        // A card's colour, as a small square in its top-right corner.
        let cover = facts.cover.map(|color| {
            div()
                .absolute()
                .top(px(10.))
                .right(px(9.))
                .size(px(8.))
                .rounded(px(2.))
                .bg(theme.tag_dot(color))
        });
        // The card: the raised step with an 8 px corner and the resting
        // shadow; the one open in the panel wears the accent's line.
        let open_ring = vec![gpui::BoxShadow {
            color: theme.accent,
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.5),
            inset: true,
        }];
        card.relative()
            .flex()
            .flex_none()
            .items_start()
            .gap(px(9.))
            .pl(px(10.))
            .pr(px(if cover.is_some() { 22. } else { 10. }))
            .py(px(9.))
            .rounded(px(ui::R3))
            .bg(theme.raised)
            .shadow(if inspected {
                open_ring
            } else {
                theme.shadow(1)
            })
            .when(highlighted, |card| card.bg(theme.accent_soft_2))
            .when(!highlighted && !inspected, |card| {
                card.hover(move |s| s.shadow(lift.clone()))
            })
            .cursor_grab()
            .on_hover(cx.listener(move |page, over: &bool, _, cx| page.hover(id, *over, cx)))
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .when(drop_before, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(-5.))
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(theme.accent),
                )
            })
            .when_some(fade, |card, t| {
                card.opacity(0.3 + 0.7 * motion::ease_out_cubic(t))
            })
            .child(probe("board-card", nth))
            .children(cover)
            .child(check)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(name)
                    .children(labels)
                    .when(!facts_row.is_empty(), |body| {
                        body.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .overflow_hidden()
                                .children(facts_row),
                        )
                    }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |page, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    page.board.menu = None;
                    page.board.card_menu = Some((id, event.position));
                    cx.notify();
                }),
            )
            .cursor_pointer()
            .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if event.click_count() >= 2 {
                    page.start_rename(id, true, window, cx);
                } else {
                    page.inspect_task(id, None, window, cx);
                }
            }))
            // While renaming, a drag selects the text instead.
            .when(!is_renaming, |card| {
                card.on_drag(drag, |drag: &CardDrag, _, _, cx| {
                    cx.new(|_| Ghost {
                        title: drag.title.clone(),
                        width: COLUMN_WIDTH - 24.,
                    })
                })
            })
            .on_drag_move(
                cx.listener(move |page, event: &DragMoveEvent<CardDrag>, _, cx| {
                    let (bounds, at) = (event.bounds, event.event.position);
                    if bounds.contains(&at) {
                        let gap = k + usize::from(at.y > bounds.center().y);
                        if page.board.card_drop != Some((column, gap)) {
                            page.board.card_drop = Some((column, gap));
                            cx.notify();
                        }
                    }
                }),
            )
            .on_action(cx.listener(move |page, _: &CardLeft, _, cx| page.nudge_card(id, -1, 0, cx)))
            .on_action(cx.listener(move |page, _: &CardRight, _, cx| page.nudge_card(id, 1, 0, cx)))
            .on_action(cx.listener(move |page, _: &CardUp, _, cx| page.nudge_card(id, 0, -1, cx)))
            .on_action(cx.listener(move |page, _: &CardDown, _, cx| page.nudge_card(id, 0, 1, cx)))
            .on_action(cx.listener(move |page, _: &DeleteCard, window, cx| {
                page.delete(id, cx);
                window.focus(&page.focus, cx);
            }))
            .into_any_element()
    }

    /// Checks or unchecks a card. The library moves it in or out of the
    /// done column at once, and the board shows it a beat where it was,
    /// ticked or not, before it moves there.
    fn toggle_card(&mut self, id: TaskId, cx: &mut Context<Self>) {
        if self.complete_repeat(id, cx) {
            return;
        }
        let Some(done) = self.shown_done(id, cx) else {
            return;
        };
        let library = self.library.read(cx);
        let task = library.task(id);
        let title: SharedString = task
            .map_or("", Task::display_title)
            .trim()
            .to_owned()
            .into();
        let place = task
            .and_then(Task::card)
            .map(|card| card.column())
            .and_then(|column| {
                let at = library
                    .column_cards(column)
                    .iter()
                    .position(|task| task.id() == id)?;
                Some((column, at))
            });
        if !done && motion::enabled() {
            self.check_pops.insert(id, Instant::now());
        }
        if let Some((column, at)) = place {
            let token = self.token();
            self.board.linger.insert(id, (column, at, token));
            cx.spawn(async move |page, cx| {
                cx.background_executor().timer(LINGER).await;
                let _ = page.update(cx, |page, cx| {
                    if page
                        .board
                        .linger
                        .get(&id)
                        .is_some_and(|(_, _, t)| *t == token)
                    {
                        page.board.linger.remove(&id);
                        if motion::enabled() {
                            page.board.arrived.insert(id, Instant::now());
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if !done {
            let token = self.token();
            self.deleted = None;
            self.checked = None;
            self.board.deleted = None;
            self.completed = Some(Completed {
                task: id,
                title,
                token,
            });
            cx.spawn(async move |page, cx| {
                cx.background_executor().timer(UNDO_FOR).await;
                let _ = page.update(cx, |page, cx| {
                    if page.completed.as_ref().is_some_and(|c| c.token == token) {
                        page.completed = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.line_verb(LineVerb::Done(id, !done), cx);
    }

    /// What a column's delete question asks: where its cards go.
    fn delete_question(
        &self,
        id: ColumnId,
        title: &SharedString,
        cards: usize,
        others: &[(ColumnId, SharedString)],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_done = self
            .library
            .read(cx)
            .column(id)
            .is_some_and(Column::is_done);
        let hover = theme.hover;
        let choice = |key: String, label: String, probe_name: &'static str, nth: usize| {
            keys::tab_stop(
                div().id(SharedString::from(key)),
                Role::Button,
                label.clone(),
                theme,
            )
            .relative()
            .flex()
            .items_center()
            .h(px(28.))
            .px(px(8.))
            .rounded(px(6.))
            .text_size(px(13.))
            .hover(move |s| s.bg(hover))
            .child(probe(probe_name, nth))
            .child(label)
        };
        let targets = others
            .iter()
            .filter(|(other, _)| *other != id)
            .enumerate()
            .map(|(k, (to, name))| {
                let to = *to;
                choice(
                    format!("board-delete-to-{to}"),
                    trf!("Move to {name}", name = name),
                    "board-delete-to",
                    k,
                )
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.delete_column(id, Some(to), cx);
                }))
                .into_any_element()
            })
            .collect::<Vec<_>>();
        div()
            .id(SharedString::from(format!("board-delete-{id}")))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .mt(px(8.))
            .p(px(8.))
            .rounded(px(9.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.warning)
            .cursor_pointer()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.))
                    .pb(px(4.))
                    .text_size(px(13.))
                    .child(trn!(
                        "Delete \u{201c}{title}\u{201d}? Its card goes to:",
                        "Delete \u{201c}{title}\u{201d}? Its {count} cards go to:",
                        cards,
                        title = title
                    )),
            )
            .when(is_done, |question| {
                question.child(
                    div()
                        .px(px(8.))
                        .pb(px(4.))
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(
                            tr("This is the done column. Without it, a checked card stays where \
                             it is until you pick \u{201c}Use as the done column\u{201d} on another."),
                        ),
                )
            })
            .children(targets)
            .child(
                choice(
                    format!("board-delete-trash-{id}"),
                    tr("Delete the cards too").into(),
                    "board-delete-trash",
                    0,
                )
                .text_color(theme.warning_text)
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.delete_column(id, None, cx);
                })),
            )
            .child(
                choice(
                    format!("board-delete-cancel-{id}"),
                    tr("Keep the column").into(),
                    "board-delete-cancel",
                    0,
                )
                .text_color(theme.muted)
                .cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| {
                    cx.stop_propagation();
                    page.board.deleting = None;
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    /// The column's menu.
    fn column_menu(
        &self,
        id: ColumnId,
        at: Point<Pixels>,
        count: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let library = self.library.read(cx);
        let columns = library.board_columns();
        let place = columns.iter().position(|c| c.id() == id).unwrap_or(0);
        let done = library.column(id).is_some_and(Column::is_done);
        let cards = library.column_cards(id).len();
        let mut rows = vec![
            MenuRow::new(
                "board-menu-rename",
                tr("Rename"),
                move |page: &mut Self, window, cx| {
                    page.open_board_field(FieldFor::Rename(id), window, cx);
                },
            )
            .icon(icon::PEN),
            MenuRow::new(
                "board-menu-done",
                if done {
                    tr("Stop using as the done column")
                } else {
                    tr("Use as the done column")
                },
                move |page: &mut Self, _, cx| {
                    page.change(cx, |library, now| library.set_done_column(id, !done, now));
                },
            )
            .icon(icon::CHECK),
            MenuRow::new(
                "board-menu-left",
                tr("Move left"),
                move |page: &mut Self, _, cx| {
                    page.change(cx, |library, now| library.move_column(id, place - 1, now));
                },
            )
            .icon(icon::BACK)
            .enabled(place > 0)
            .rule(),
            MenuRow::new(
                "board-menu-right",
                tr("Move right"),
                move |page: &mut Self, _, cx| {
                    page.change(cx, |library, now| library.move_column(id, place + 1, now));
                },
            )
            .icon(icon::RIGHT)
            .enabled(place + 1 < count),
            MenuRow::new(
                "board-menu-delete",
                tr("Delete column"),
                move |page: &mut Self, _, cx| {
                    page.ask_delete_column(id, cx);
                },
            )
            .icon(icon::TRASH)
            .enabled(count > 1)
            .rule(),
        ];
        if done {
            rows.insert(
                2,
                MenuRow::new(
                    "board-menu-clear",
                    tr("Clear done cards"),
                    |page: &mut Self, _, cx| page.clear_done_cards(cx),
                )
                .icon(icon::TRASH)
                .enabled(cards > 0),
            );
        }
        menu(
            "board-menu",
            tr("Column actions"),
            at,
            rows,
            theme,
            |page: &mut Self, cx| {
                page.board.menu = None;
                cx.notify();
            },
            cx,
        )
    }

    /// A card's menu: open it, colour its edge, or delete it.
    fn card_menu(
        &self,
        id: TaskId,
        at: Point<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = self.library.read(cx).task(id).and_then(Task::cover);
        let pick = move |color: Option<TagColor>| {
            move |page: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                page.change(cx, |library, now| library.set_card_cover(id, color, now));
            }
        };
        let mut swatches = vec![Swatch::new(
            "card-cover-none",
            tr("No colour"),
            None,
            now.is_none(),
            pick(None),
        )];
        swatches.extend(COVER_SWATCHES.into_iter().map(|(key, color)| {
            Swatch::new(
                key,
                color.label(),
                Some(theme.tag_dot(color)),
                now == Some(color),
                pick(Some(color)),
            )
        }));
        let rows = vec![
            MenuRow::new(
                "card-menu-open",
                tr("Open details"),
                move |page: &mut Self, window, cx| page.inspect_task(id, None, window, cx),
            )
            .icon(icon::PANEL),
            MenuRow::new(
                "card-menu-rename",
                tr("Rename"),
                move |page: &mut Self, window, cx| page.start_rename(id, true, window, cx),
            )
            .icon(icon::PEN),
            MenuRow::swatches("card-menu-color", tr("Colour"), swatches).rule(),
            MenuRow::new(
                "card-menu-delete",
                tr("Delete card"),
                move |page: &mut Self, window, cx| {
                    page.delete(id, cx);
                    window.focus(&page.focus, cx);
                },
            )
            .icon(icon::TRASH)
            .rule(),
        ];
        menu(
            "card-menu",
            tr("Card actions"),
            at,
            rows,
            theme,
            |page: &mut Self, cx| {
                page.board.card_menu = None;
                cx.notify();
            },
            cx,
        )
    }

    /// The row over the board that filters its cards by words, labels, and
    /// due day.
    fn filter_bar(
        &self,
        filtering: bool,
        showing: usize,
        total: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(filter) = &self.board.filter else {
            return div().into_any_element();
        };
        let open = self.board.filter_menu;
        // One choice in a filter's dropdown, with a tick when it is on.
        let item = |key: String, role: Role, on: bool, k: usize, probe_name: &'static str| {
            keys::tab_stop(div().id(SharedString::from(key.clone())), role, key, theme)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .map(|line| crate::context_menu::menu_line(line, true, false, theme))
                .child(probe(probe_name, k))
        };
        let tick = |on: bool| {
            div().flex_none().w(px(16.)).when(on, |t| {
                t.child(icons::icon(icon::CHECK, ui::ICON, theme.accent_ink))
            })
        };
        let board_labels: Vec<(LabelId, SharedString, TagColor)> = self
            .library
            .read(cx)
            .board_labels()
            .iter()
            .map(|l| (l.id(), l.title().to_owned().into(), l.color()))
            .collect();
        let labels: Vec<AnyElement> = board_labels
            .iter()
            .enumerate()
            .map(|(k, (id, title, color))| {
                let id = *id;
                let on = filter.labels.contains(&id);
                item(
                    trf!("Label {title}", title = title),
                    Role::MenuItemCheckBox,
                    on,
                    k,
                    "board-filter-label",
                )
                .child(tick(on))
                .child(
                    div()
                        .flex_none()
                        .size(px(7.))
                        .rounded_full()
                        .bg(theme.tag_dot(*color)),
                )
                .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(filter) = &mut page.board.filter {
                        filter.kept.clear();
                        if !filter.labels.remove(&id) {
                            filter.labels.insert(id);
                        }
                    }
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect();
        let dues: Vec<AnyElement> = DueFilter::ALL
            .into_iter()
            .enumerate()
            .map(|(k, due)| {
                let on = filter.due == Some(due);
                item(
                    due.label().to_owned(),
                    Role::MenuItemRadio,
                    on,
                    k,
                    "board-filter-due",
                )
                .child(tick(on))
                .child(due.label())
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(filter) = &mut page.board.filter {
                        filter.kept.clear();
                        filter.due = if filter.due == Some(due) {
                            None
                        } else {
                            Some(due)
                        };
                    }
                    page.board.filter_menu = None;
                    keys::give_back_open(window, cx);
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect();
        let labels_on = filter.labels.len();
        let labels_menu = (!board_labels.is_empty()).then(|| {
            let text = match labels_on {
                0 => tr("Labels").to_owned(),
                n => trf!("Labels \u{b7} {count}", count = n),
            };
            self.filter_dropdown(
                FilterMenu::Labels,
                text,
                labels_on > 0,
                open == Some(FilterMenu::Labels),
                labels,
                theme,
                cx,
            )
        });
        let due_text = filter
            .due
            .map_or(tr("All dates"), DueFilter::label)
            .to_owned();
        let due_menu = self.filter_dropdown(
            FilterMenu::Due,
            due_text,
            filter.due.is_some(),
            open == Some(FilterMenu::Due),
            dues,
            theme,
            cx,
        );
        let clear = filtering.then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(trn!(
                    "{showing} of {count} card",
                    "{showing} of {count} cards",
                    total,
                    showing = showing
                ))
                .child(
                    text_button("board-filter-clear".into(), tr("Clear"), theme)
                        .child(probe("board-filter-clear", 0))
                        .cursor_pointer()
                        .on_click(cx.listener(|page, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(filter) = &mut page.board.filter {
                                filter.labels.clear();
                                filter.kept.clear();
                                filter.due = None;
                                let field = filter.field.clone();
                                field.update(cx, |f, cx| f.set_text("", cx));
                            }
                            page.filter = None;
                            cx.notify();
                        })),
                )
        });
        // Words filter the board from the header's search icon, as they
        // do the list.
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(due_menu)
            .children(labels_menu)
            .children(clear)
            .into_any_element()
    }

    /// A filter's button with its choices in a small list under it, which
    /// stays open while labels are picked and closes on a press outside it.
    #[expect(clippy::too_many_arguments, reason = "one dropdown's parts")]
    fn filter_dropdown(
        &self,
        which: FilterMenu,
        text: String,
        on: bool,
        open: bool,
        items: Vec<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, probe_name, name) = match which {
            FilterMenu::Labels => (
                "board-filter-labels",
                "board-filter-labels",
                tr("Filter by label"),
            ),
            FilterMenu::Due => (
                "board-filter-dues",
                "board-filter-dues",
                tr("Filter by due date"),
            ),
        };
        // A select as wide as its words, the filter's choice in it.
        let button = ui::select_frame(
            keys::tab_stop(div().id(key), Role::Button, name, theme).aria_expanded(open),
            text,
            open,
            true,
            theme,
        )
        .min_w(px(0.))
        .when(on, |b| {
            b.font_weight(ui::MEDIUM).text_color(theme.accent_ink)
        })
        .child(probe(probe_name, 0))
        .cursor_pointer()
        .on_click(cx.listener(move |page, event: &ClickEvent, _, cx| {
            cx.stop_propagation();
            // The press that closed this list from outside it was on
            // this button, so it stays closed.
            let closed_here = match event {
                ClickEvent::Mouse(click) => {
                    page.board.filter_closed_at == Some(click.down.position)
                }
                _ => false,
            };
            page.board.filter_closed_at = None;
            page.board.filter_menu = match page.board.filter_menu {
                Some(now) if now == which => None,
                _ if closed_here => None,
                _ => Some(which),
            };
            cx.notify();
        }));
        let list = open.then(|| {
            let body = keys::hold(div(), key, true, cx)
                .id(SharedString::from(format!("{key}-menu")))
                .role(Role::Menu)
                .aria_label(name)
                .key_context(keys::ITEMS)
                .occlude()
                .flex()
                .flex_col()
                .min_w(px(200.))
                .max_w(px(280.))
                .p(px(4.))
                .rounded(px(ui::R_POP))
                .bg(theme.raised)
                .shadow(theme.shadow(3))
                .text_size(px(ui::TEXT))
                .text_color(theme.ink)
                .cursor_pointer()
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(|page, event: &MouseDownEvent, _, cx| {
                    page.board.filter_menu = None;
                    page.board.filter_closed_at = Some(event.position);
                    cx.notify();
                }))
                .children(items);
            div().absolute().top(px(36.)).left_0().child(
                deferred(anchored().snap_to_window_with_margin(px(8.)).child(
                    crate::motion::popover_enter(body, "board-filter-enter", -4.),
                ))
                .with_priority(1),
            )
        });
        div()
            .relative()
            .flex_none()
            .child(button)
            .children(list)
            .into_any_element()
    }

    /// The slot after the last column, which adds a column.
    fn add_column_slot(&self, count: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let field = self
            .board
            .field
            .as_ref()
            .filter(|f| f.of == FieldFor::Column)
            .map(|f| f.field.clone());
        let body: AnyElement = match field {
            Some(field) => div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    ui::field_frame(true, theme)
                        .text_color(theme.ink)
                        .font_weight(ui::SEMIBOLD)
                        .child(div().flex_1().min_w_0().child(field))
                        .child(probe("board-add-column-field", 0)),
                )
                .child(field_hint(tr("Enter adds \u{b7} Esc closes"), theme))
                .into_any_element(),
            None => keys::tab_stop(
                div().id("board-add-column"),
                Role::Button,
                tr("Add a column"),
                theme,
            )
            .map(|add| quiet_row(add, 34., theme))
            .child(probe("board-add-column", 0))
            .child(ui::glyph(icon::PLUS, ui::ICON_SM))
            .child(tr("Add column"))
            .cursor_pointer()
            .on_click(cx.listener(|page, _, window, cx| {
                cx.stop_propagation();
                page.open_board_field(FieldFor::Column, window, cx);
            }))
            .into_any_element(),
        };
        div()
            .id("board-add-slot")
            .flex_none()
            .w(px(COLUMN_WIDTH))
            // In line with the lanes, under an empty head.
            .pt(px(32.))
            .child(body)
            // A column dropped here lands at the right end.
            .on_drag_move(
                cx.listener(move |page, event: &DragMoveEvent<ColumnDrag>, _, cx| {
                    if event.bounds.contains(&event.event.position)
                        && page.board.column_drop != Some(count)
                    {
                        page.board.column_drop = Some(count);
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(|page, drag: &ColumnDrag, _, cx| {
                page.drop_column(drag, cx);
            }))
            .into_any_element()
    }
}

/// The quiet line under a board field that says what its keys do.
fn field_hint(text: &'static str, theme: &Theme) -> Div {
    div()
        .px(px(6.))
        .text_size(px(ui::TEXT_XS))
        .text_color(theme.ink_3)
        .child(text)
}

/// A quiet row that adds, as Add card and Add column: `height` tall, its
/// plus and words in the third ink, the hover fill and `ink` under the
/// pointer.
fn quiet_row(row: Stateful<Div>, height: f32, theme: &Theme) -> Stateful<Div> {
    let (hover, ink) = (theme.hover, theme.ink);
    row.relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.))
        .h(px(height))
        .px(px(8.))
        .rounded(px(ui::R2))
        .text_size(px(ui::TEXT))
        .text_color(theme.ink_3)
        .hover(move |s| s.bg(hover).text_color(ink))
}

#[cfg(test)]
mod tests {
    use super::{TaskId, gap_in_full, index_without};

    #[test]
    fn a_gap_among_filtered_cards_lands_between_the_same_two() {
        let ids: Vec<TaskId> = (1..=5u8)
            .map(|k| TaskId::from_bytes(&[k; 16]).unwrap())
            .collect();
        let shown = [ids[1], ids[3]];
        assert_eq!(gap_in_full(&ids, &shown, 0), 1, "before the first shown");
        assert_eq!(gap_in_full(&ids, &shown, 1), 3, "before the second shown");
        assert_eq!(
            gap_in_full(&ids, &shown, 2),
            4,
            "right after the last shown"
        );
        assert_eq!(gap_in_full(&ids, &[], 0), 5, "nothing shown: the bottom");
        assert_eq!(gap_in_full(&ids, &ids, 5), 5, "unfiltered, as it was");
    }

    #[test]
    fn a_gap_after_the_moving_item_counts_without_it() {
        assert_eq!(
            index_without(3, Some(1)),
            2,
            "below itself, one fewer above"
        );
        assert_eq!(index_without(1, Some(1)), 1, "right where it was");
        assert_eq!(index_without(0, Some(2)), 0);
        assert_eq!(index_without(2, None), 2, "from another column");
    }
}
