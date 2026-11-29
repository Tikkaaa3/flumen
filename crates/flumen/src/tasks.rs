//! The Tasks page: Today, Upcoming, and All, the field that adds a task,
//! and each task's row with its box, title, due date, and Space chips. The
//! page shows the board instead when you switch to it.

mod board;
mod card_detail;
pub mod dates;
mod plan;

pub use board::card_detail;
// For the keys sheet, which names their keys.
pub use board::{CardDown, CardLeft, CardRight, CardUp, DeleteCard};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use flumen_model::{
    BlockId, Completion, CompletionId, Day, NeedsDocument, Page, Reminder, Space, SpaceId, Task,
    TaskId, TasksView, Timestamp, UiState,
};
use flumen_store::Writer;
use gpui::{
    Action, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable,
    HoverListenerMode, KeyBinding, Role, ScrollHandle, SharedString, Stateful, Subscription,
    Toggled, Window, actions, div, prelude::*, px,
};

use crate::calendars::strip::{self, StripEvent};
use crate::clock::Clock;
use crate::keys;
use crate::loads::{Applied, LoadQueue, Queued, Settled};
use crate::motion;
use crate::picker::{self, Dismissed, PickKey, Picked, Picker};
use crate::platform::{
    CAPTION_FONT, GLYPH_ADD, GLYPH_BELL, GLYPH_CHECK, GLYPH_DOWN, GLYPH_LEFT, GLYPH_LINE,
    GLYPH_LINK, GLYPH_PLAY, GLYPH_REPEAT, GLYPH_RIGHT,
};
use crate::replay::probe;
use crate::report::{CompletionLine, FadedLine, FocusReport, TaskLine, TasksSnapshot};
use crate::search::ToggleSearch;
use crate::shell::{AppLibrary, OpenLine};
use crate::spaces::display_title;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;
use crate::ticker::timer_verb;

actions!(tasks, [Dismiss, RenameSelected, ClearDue]);

const CONTEXT: &str = "Tasks";
/// A task's due chip with the keys.
const DUE_CHIP: &str = "DueChip";
/// Brief checkmark beat before a checked task moves into Done (or its next repeat).
const LINGER: Duration = Duration::from_millis(550);
/// How long the status line offers to undo a check or delete.
const UNDO_FOR: Duration = Duration::from_secs(8);
/// How long a task shown from elsewhere stays highlighted.
const HIGHLIGHT_FOR: Duration = Duration::from_millis(1500);
/// Chip probes are numbered ten per row.
const CHIPS_PER_ROW: usize = 10;
/// How many later times of a repeating task Upcoming shows.
const FADED_TIMES: usize = 3;
/// The width of a row's quiet hover Focus button when the inspector is closed.
const ACTIONS_WIDTH: f32 = 30.;
/// How many days ahead Upcoming shows a day that has events and no tasks.
const EVENT_DAYS: i32 = 14;
/// The search icon's glyph in Segoe Fluent Icons.
const GLYPH_SEARCH: &str = "\u{E721}";

/// Pushes a day's strip of events once, noting the day as shown.
type DayStrip<'a> = dyn FnMut(Day, &mut Vec<AnyElement>, &mut HashSet<Day>) + 'a;

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("f2", RenameSelected, Some(CONTEXT)),
        KeyBinding::new("delete", ClearDue, Some(DUE_CHIP)),
    ]);
    board::bind_keys(cx);
}

fn view_label(view: TasksView) -> &'static str {
    match view {
        TasksView::Today => "Today",
        TasksView::Upcoming => "Upcoming",
        TasksView::All => "All",
    }
}

/// The view the window shows, or `None` on another page.
fn shown_view(ui: &UiState) -> Option<TasksView> {
    (ui.page() == Page::Tasks).then(|| ui.tasks_view())
}

/// The day a task typed into each view is due.
fn due_on_add(view: TasksView, today: Day) -> Option<Day> {
    match view {
        TasksView::Today => Some(today),
        TasksView::Upcoming => Some(today.plus(1)),
        TasksView::All => None,
    }
}

/// The open tasks a view lists, with the lingering checked ones kept in
/// the places they had, in the view's order: by day in Today and Upcoming,
/// each day under its heading, and by creation within a day and in All.
pub fn listed<'a>(
    view: TasksView,
    today: Day,
    open: Vec<&'a Task>,
    lingering: impl Iterator<Item = &'a Task>,
) -> Vec<&'a Task> {
    let fits = |task: &Task| match view {
        TasksView::Today => task.due().is_some_and(|due| due <= today),
        TasksView::Upcoming => task.due().is_some_and(|due| due > today),
        TasksView::All => true,
    };
    let mut tasks = open;
    tasks.extend(lingering.filter(|task| task.is_live() && task.is_done() && fits(task)));
    tasks.sort_by_key(|task| {
        let day = (view != TasksView::All).then(|| task.due());
        (day, task.created_at(), task.id())
    });
    tasks.dedup_by_key(|task| task.id());
    tasks
}

/// The done tasks a view's Done section folds, the most recently done
/// first: in Today those due today or earlier that were done today, in
/// Upcoming those due later, and in All every one. `done_on` gives the
/// local day a task was done.
pub fn done_listed(
    view: TasksView,
    today: Day,
    done: Vec<&Task>,
    done_on: impl Fn(&Task) -> Option<Day>,
) -> Vec<&Task> {
    done.into_iter()
        .filter(|task| match view {
            TasksView::Today => {
                task.due().is_some_and(|due| due <= today) && done_on(task) == Some(today)
            }
            TasksView::Upcoming => task.due().is_some_and(|due| due > today),
            TasksView::All => true,
        })
        .collect()
}

/// The heading over a day's tasks in Today and Upcoming, which All, kept
/// in the order the tasks were typed, has none of.
fn day_heading(view: TasksView, due: Option<Day>, today: Day) -> Option<String> {
    match (view, due) {
        (TasksView::Today, Some(due)) => Some(dates::past_heading(due, today)),
        (TasksView::Upcoming, Some(due)) => Some(dates::heading(due, today)),
        _ => None,
    }
}

/// A verb the page may have to call again once a document has loaded.
enum LineVerb {
    Done(TaskId, bool),
    Rename(TaskId, String),
    Restore(TaskId),
}

impl Queued for LineVerb {
    fn replaces(&self, earlier: &LineVerb) -> bool {
        match (self, earlier) {
            (LineVerb::Done(a, _), LineVerb::Done(b, _))
            | (LineVerb::Rename(a, _), LineVerb::Rename(b, _))
            | (LineVerb::Restore(a), LineVerb::Restore(b)) => a == b,
            _ => false,
        }
    }

    fn apply(&self, library: &mut AppLibrary, now: Timestamp) -> Applied {
        let result = match self {
            LineVerb::Done(id, done) => library.set_task_done(*id, *done, now),
            LineVerb::Rename(id, text) => library.rename_task(*id, text, now),
            LineVerb::Restore(id) => library.restore_task(*id, now),
        };
        match result {
            Ok(()) => Applied::Done,
            Err(NeedsDocument(space)) => Applied::Needs(space),
        }
    }
}

struct Rename {
    task: TaskId,
    field: Entity<TextField>,
    _blur: Subscription,
}

struct Deleted {
    task: TaskId,
    title: SharedString,
    token: u64,
}

/// A plain task just checked, which the status line can take back.
struct Completed {
    task: TaskId,
    title: SharedString,
    token: u64,
}

/// A repeating task just checked, which the status line can take back.
struct Checked {
    completion: Completion,
    title: SharedString,
    next: Option<Day>,
    token: u64,
}

/// One Space chip on a row.
pub struct Chip {
    pub space: SpaceId,
    pub title: SharedString,
    pub trashed: bool,
    /// The block of the task's joined line, on the chip of its Space, which
    /// comes first and opens the line.
    pub line: Option<BlockId>,
}

impl Chip {
    pub fn of(space: &Space) -> Chip {
        Chip {
            space: space.id(),
            title: display_title(space),
            trashed: !space.is_active(),
            line: None,
        }
    }
}

/// A Space's chip, which opens the Space, or its joined line when it has
/// one. A trashed Space's chip is struck through with "In Trash" and
/// Restore, except on a joined line, whose row offers "Restore the Space"
/// itself. `owner` tells apart chips of one Space on different rows, and
/// `probes` names the chip's probe and Restore's, with their index.
pub fn space_chip(
    library: &Entity<AppLibrary>,
    owner: String,
    chip: &Chip,
    probes: (&'static str, &'static str, usize),
    theme: &Theme,
) -> AnyElement {
    let (chip_probe, restore_probe, nth) = probes;
    let space = chip.space;
    let name = match chip.trashed {
        true => format!("{}, in Trash", chip.title),
        false => chip.title.to_string(),
    };
    // A note's link, in the link blue with no frame, as the sketch shows
    // a task's note right after its name.
    let frame = chip_frame(format!("chip-{owner}-{space}"), Role::Link, name, theme)
        .border_color(gpui::transparent_black())
        .px(px(4.))
        .text_size(px(13.))
        .text_color(theme.link)
        .child(probe(chip_probe, nth))
        .child(
            div()
                .font_family(CAPTION_FONT)
                .text_size(px(11.))
                .when(chip.line.is_some(), |glyph| glyph.text_color(theme.accent))
                .child(if chip.line.is_some() {
                    GLYPH_LINE
                } else {
                    GLYPH_LINK
                }),
        )
        .child(
            div()
                .max_w(px(160.))
                .truncate()
                .when(chip.trashed, |title| title.line_through())
                .child(chip.title.clone()),
        );
    let library = library.clone();
    if !chip.trashed {
        let line = chip.line;
        return frame
            .cursor_pointer()
            .on_click(move |_, window, cx| match line {
                Some(block) => window.dispatch_action(OpenLine { space, block }.boxed_clone(), cx),
                None => {
                    let now = Clock::now(cx);
                    library.update(cx, |library, cx| {
                        library.open_space(space, now);
                        cx.notify();
                    })
                }
            })
            .into_any_element();
    }
    let restore = chip.line.is_none();
    frame
        .text_color(theme.muted)
        .child(div().text_size(px(11.)).child("In Trash"))
        .when(restore, |frame| {
            frame.child(
                keys::tab_stop(
                    div().id(SharedString::from(format!("restore-{owner}-{space}"))),
                    Role::Button,
                    format!("Restore {}", chip.title),
                    theme,
                )
                .relative()
                .px(px(6.))
                .rounded(px(8.))
                .text_color(theme.accent)
                .hover(|s| s.underline())
                .child(probe(restore_probe, nth))
                .child("Restore")
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let now = Clock::now(cx);
                    library.update(cx, |library, cx| {
                        library.restore_space(space, now);
                        cx.notify();
                    });
                }),
            )
        })
        .into_any_element()
}

/// What a row shows, read out of the library before building it.
struct RowData {
    id: TaskId,
    heading: Option<String>,
    title: SharedString,
    done: bool,
    due: Option<Day>,
    /// Whether the row sits under a day heading that already names its due
    /// day, as the open rows of Today and Upcoming do.
    under_day: bool,
    line: bool,
    /// The trashed Space of a joined line, which makes the row read only.
    trashed_line: Option<SpaceId>,
    chips: Vec<Chip>,
    done_at: Option<Timestamp>,
    /// The time worked beside the estimate.
    estimate: Option<String>,
    /// How the task repeats, in words.
    repeat: Option<String>,
    /// Optional reminder (due-anchored or specific), and whether its current
    /// occurrence has already fired.
    reminder: Option<Reminder>,
    reminded: bool,
}

/// One check of a repeating task, as the Done group lists it.
struct CompletionRow {
    id: CompletionId,
    completion: Completion,
    title: SharedString,
    undoable: bool,
}

impl CompletionRow {
    fn read(completion: Completion, library: &AppLibrary) -> Option<CompletionRow> {
        let task = library.task(completion.task())?;
        Some(CompletionRow {
            id: completion.id(),
            completion,
            title: task.display_title().trim().to_owned().into(),
            undoable: library.can_undo(completion),
        })
    }
}

/// A later time of a repeating task in Upcoming.
struct FadedRow {
    heading: Option<String>,
    title: SharedString,
    day: Day,
}

/// What the page lists, read out of the library before building it.
struct Listing {
    rows: Vec<RowData>,
    /// The view's done tasks, which its Done section folds.
    done: Vec<RowData>,
    completions: Vec<CompletionRow>,
    faded: Vec<FadedRow>,
}

impl RowData {
    fn read(task: &Task, heading: Option<String>, library: &AppLibrary) -> RowData {
        let line = task.joined_line();
        let mut spaces = library.task_spaces(task.id());
        if let Some(line) = line {
            spaces.retain(|space| *space != line.space());
            spaces.insert(0, line.space());
        }
        let chips = spaces
            .into_iter()
            .filter_map(|id| library.space(id).map(|space| (id, space)))
            .map(|(id, space)| Chip {
                line: line.filter(|l| l.space() == id).map(|l| l.block()),
                ..Chip::of(space)
            })
            .collect();
        RowData {
            id: task.id(),
            heading,
            title: task.display_title().trim().to_owned().into(),
            done: task.is_done(),
            due: task.due(),
            under_day: false,
            line: line.is_some(),
            trashed_line: line
                .map(|l| l.space())
                .filter(|space| !library.space(*space).is_some_and(Space::is_active)),
            chips,
            done_at: task.done_at(),
            estimate: task
                .estimate()
                .map(|estimate| estimate.progress(library.time_worked_ms(task.id()))),
            repeat: task.repeat().map(dates::repeat_summary),
            reminder: task.reminder(),
            reminded: task.reminder_fired(crate::platform::local_to_timestamp),
        }
    }

    fn report(&self, today: Day) -> TaskLine {
        TaskLine {
            heading: self.heading.clone(),
            title: self.title.to_string(),
            done: self.done,
            due: self.due,
            overdue: self.overdue(today),
            line: self.line,
            read_only: self.trashed_line.is_some(),
            links: self
                .chips
                .iter()
                .map(|chip| (chip.title.to_string(), chip.trashed))
                .collect(),
            estimate: self.estimate.clone(),
            repeat: self.repeat.clone(),
        }
    }

    fn overdue(&self, today: Day) -> bool {
        !self.done && self.due.is_some_and(|due| due < today)
    }
}

pub struct TasksPage {
    library: Entity<AppLibrary>,
    focus: FocusHandle,
    add: Entity<TextField>,
    rename: Option<Rename>,
    /// The row a single click picked, which `F2` renames.
    selected: Option<TaskId>,
    hovered: Option<TaskId>,
    /// Whether the last click on a task's box checked a repeating task.
    repeat_checked: bool,
    /// Tasks checked here that show a brief beat before moving to Done.
    lingering: HashMap<TaskId, u64>,
    /// Repeating tasks just checked: kept in place with their completed day and
    /// checked state for a brief beat before moving to their next occurrence.
    repeat_lingering: HashMap<TaskId, (Day, u64)>,
    /// Active 150 ms checkmark fade/pop transitions on newly completed tasks.
    /// Pruned automatically when settled so idle CPU stays at zero.
    check_pops: HashMap<TaskId, Instant>,
    /// The right-hand Task Inspector for the selected task.
    inspector: Option<plan::InspectorState>,
    done_open: bool,
    deleted: Option<Deleted>,
    completed: Option<Completed>,
    checked: Option<Checked>,
    /// Why a document couldn't load for a change.
    problem: Option<SharedString>,
    /// Calls the changes that may need a line's document, the latest of
    /// each kind per task while one loads.
    loading: Entity<LoadQueue<LineVerb>>,
    next_token: u64,
    /// The page and view the last frame showed, so leaving either ends
    /// every linger.
    shown: Option<TasksView>,
    /// A task shown from elsewhere, with the token of its countdown.
    highlight: Option<(TaskId, u64)>,
    /// A task the next frame scrolls into view.
    reveal: Option<TaskId>,
    scroll: ScrollHandle,
    /// The list's middle-click autoscroll, while it runs.
    auto: Option<crate::autoscroll::Autoscroll>,
    /// One handle per row, around its controls, so a row shows its hover
    /// focus button while the keys are on any of them.
    row_keys: HashMap<TaskId, FocusHandle>,
    /// The row the keys were in when this frame was built.
    keys_in: Option<TaskId>,
    /// What had the keys when this frame was built, so the list scrolls to
    /// a row only as the keys move into it.
    focused: Option<FocusHandle>,
    /// The board's fields, menus, and drags.
    board: board::BoardState,
}

impl TasksPage {
    pub fn new(
        library: Entity<AppLibrary>,
        store: Writer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let add = cx.new(|cx| TextField::new("Add a task", cx).compact().bare());
        cx.subscribe_in(&add, window, |page, field, _: &Submitted, window, cx| {
            let text = field.read(cx).text().to_owned();
            let today = Clock::today(cx);
            let due = due_on_add(page.library.read(cx).ui().tasks_view(), today);
            page.change(cx, |library, now| {
                library.add_task(&text, due, now);
            });
            field.update(cx, |field, cx| field.set_text("", cx));
            window.focus(&field.focus_handle(cx), cx);
        })
        .detach();
        cx.on_focus(&add.focus_handle(cx), window, |page, _, cx| {
            if page.inspector.is_some() {
                page.dismiss_inspector(cx);
            }
        })
        .detach();
        cx.observe(&library, |page, library, cx| {
            let view = shown_view(library.read(cx).ui());
            if view != page.shown {
                page.leave_view(cx);
                page.shown = view;
            }
        })
        .detach();
        let shown = shown_view(library.read(cx).ui());
        if let Some(calendars) = crate::calendars::get(cx) {
            cx.observe(&calendars, |_, _, cx| cx.notify()).detach();
        }
        let loading = cx.new(|_| LoadQueue::new(library.clone(), store));
        cx.subscribe(&loading, |page, _, settled, cx| {
            if let Settled::Failed(reason) = settled {
                page.problem = Some(format!("The Space can\u{2019}t be opened: {reason}").into());
                cx.notify();
            }
        })
        .detach();
        TasksPage {
            library,
            focus: cx.focus_handle(),
            add,
            rename: None,
            selected: None,
            hovered: None,
            repeat_checked: false,
            lingering: HashMap::new(),
            repeat_lingering: HashMap::new(),
            check_pops: HashMap::new(),
            inspector: None,
            done_open: false,
            deleted: None,
            completed: None,
            checked: None,
            problem: None,
            loading,
            next_token: 0,
            shown,
            highlight: None,
            reveal: None,
            scroll: ScrollHandle::new(),
            auto: None,
            row_keys: HashMap::new(),
            keys_in: None,
            focused: None,
            board: board::BoardState::default(),
        }
    }

    fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    fn leave_view(&mut self, cx: &mut Context<Self>) {
        self.lingering.clear();
        self.repeat_lingering.clear();
        self.check_pops.clear();
        self.commit_inspector_title(cx);
        self.inspector = None;
        // The field leaves with the view, and its blur would come too late.
        self.end_rename(true, cx);
        self.selected = None;
        // A row that leaves the screen never hears the pointer leave it.
        self.hovered = None;
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AppLibrary, Timestamp)) {
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            change(library, now);
            cx.notify();
        });
    }

    /// Calls a verb that may need its line's document.
    fn line_verb(&mut self, verb: LineVerb, cx: &mut Context<Self>) {
        self.loading
            .update(cx, |loading, cx| loading.call(verb, cx));
    }

    /// Whether `id` is done, counting a check that waits for its document.
    /// Every box that toggles through this page shows this, so the next
    /// click toggles what the person sees.
    pub fn shown_done(&self, id: TaskId, cx: &App) -> Option<bool> {
        let waiting = self
            .loading
            .read(cx)
            .waiting()
            .find_map(|verb| match *verb {
                LineVerb::Done(task, done) if task == id => Some(done),
                _ => None,
            });
        waiting.or_else(|| self.library.read(cx).task(id).map(Task::is_done))
    }

    /// Goes to the Tasks page in a view that lists `id`, opening the Done
    /// group for a done task, then scrolls the task into view and
    /// highlights it for `HIGHLIGHT_FOR`.
    pub fn show_task(&mut self, id: TaskId, cx: &mut Context<Self>) {
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let task = library.task(id).filter(|task| task.is_live());
        if task.is_some_and(|task| task.card().is_some()) {
            self.show_card(id, cx);
            return;
        }
        let view = library.ui().tasks_view();
        let listed = task.is_some_and(|task| {
            !task.is_done()
                && match view {
                    TasksView::Today => task.due().is_some_and(|due| due <= today),
                    TasksView::Upcoming => task.due().is_some_and(|due| due > today),
                    TasksView::All => true,
                }
        });
        let view = if listed { view } else { TasksView::All };
        if task.is_some_and(Task::is_done) {
            self.done_open = true;
        }
        let found = task.is_some();
        self.library.update(cx, |library, cx| {
            library.set_tasks_view(view);
            if library.ui().tasks_board() {
                library.set_tasks_board(false, Clock::now(cx));
            }
            library.navigate(Page::Tasks);
            cx.notify();
        });
        if !found {
            return;
        }
        let token = self.token();
        self.highlight = Some((id, token));
        self.reveal = Some(id);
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

    /// Checks or unchecks a task from outside the page, such as the Linked
    /// panel, through the same path as its box here.
    /// Whether a click on `id`'s box counts, as `check_click_counts` says.
    pub fn takes_check_click(&mut self, id: TaskId, clicks: usize, cx: &App) -> bool {
        if self.repeat_lingering.contains_key(&id) {
            return false;
        }
        let repeats = self
            .library
            .read(cx)
            .task(id)
            .is_some_and(|task| task.repeat().is_some());
        let counts = check_click_counts(clicks, repeats, self.repeat_checked);
        if clicks <= 1 {
            self.repeat_checked = repeats;
        }
        counts
    }

    pub fn toggle_task(&mut self, id: TaskId, cx: &mut Context<Self>) {
        if self.complete_repeat(id, cx) {
            return;
        }
        if let Some(done) = self.shown_done(id, cx) {
            if !done && motion::enabled() {
                self.check_pops.insert(id, Instant::now());
            } else {
                self.check_pops.remove(&id);
            }
            self.line_verb(LineVerb::Done(id, !done), cx);
        }
    }

    /// Samples an active 150 ms completion pop for `id`, pruning settled
    /// entries and requesting a frame on `window` only while animating.
    pub fn sample_check_pop(&mut self, id: TaskId, window: &mut Window) -> Option<f32> {
        if !motion::enabled() {
            self.check_pops.clear();
            return None;
        }
        let started = *self.check_pops.get(&id)?;
        let t = started.elapsed().as_secs_f32() / motion::CHECK_POP.as_secs_f32();
        if t >= 1. {
            self.check_pops.remove(&id);
            None
        } else {
            window.request_animation_frame();
            Some(t)
        }
    }

    /// The library's observer ends the lingers when the view changes.
    fn set_view(&mut self, view: TasksView, cx: &mut Context<Self>) {
        self.library.update(cx, |library, cx| {
            library.set_tasks_view(view);
            cx.notify();
        });
    }

    /// Checks a repeating task: it moves to its next time and stays open,
    /// and the status line offers to take the check back. False for a task
    /// that doesn't repeat, which nothing here changes.
    fn complete_repeat(&mut self, id: TaskId, cx: &mut Context<Self>) -> bool {
        let today = Clock::today(cx);
        let now = Clock::now(cx);
        let old_due = self.library.read(cx).task(id).and_then(Task::due);
        let done = self.library.update(cx, |library, cx| {
            let done = library.complete_repeat(id, today, now);
            cx.notify();
            done
        });
        let Some(completion) = done else {
            return false;
        };
        if let Some(old_due) = old_due {
            if motion::enabled() {
                self.check_pops.insert(id, Instant::now());
            }
            let linger_token = self.token();
            self.repeat_lingering.insert(id, (old_due, linger_token));
            cx.spawn(async move |page, cx| {
                cx.background_executor().timer(LINGER).await;
                let _ = page.update(cx, |page, cx| {
                    if page
                        .repeat_lingering
                        .get(&id)
                        .is_some_and(|(_, t)| *t == linger_token)
                    {
                        page.repeat_lingering.remove(&id);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let library = self.library.read(cx);
        let task = library.task(id);
        let title: SharedString = task
            .map_or("", Task::display_title)
            .trim()
            .to_owned()
            .into();
        let next = task.and_then(Task::due);
        let token = self.token();
        self.deleted = None;
        self.completed = None;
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
        true
    }

    /// Takes a check back: the due date returns and the completion goes.
    fn undo_check(&mut self, completion: Completion, cx: &mut Context<Self>) {
        self.repeat_lingering.remove(&completion.task());
        self.check_pops.remove(&completion.task());
        if self
            .checked
            .as_ref()
            .is_some_and(|c| c.completion == completion)
        {
            self.checked = None;
        }
        self.change(cx, |library, now| {
            library.undo_completion(completion, now);
        });
    }

    fn toggle_done(&mut self, id: TaskId, cx: &mut Context<Self>) {
        if self.complete_repeat(id, cx) {
            return;
        }
        let Some(done) = self.shown_done(id, cx) else {
            return;
        };
        if done {
            self.lingering.remove(&id);
            self.check_pops.remove(&id);
            if self.completed.as_ref().is_some_and(|c| c.task == id) {
                self.completed = None;
            }
        } else {
            if motion::enabled() {
                self.check_pops.insert(id, Instant::now());
            }
            let token = self.token();
            self.lingering.insert(id, token);
            // Always move into Done after a brief beat regardless of hover,
            // and offer a quiet Undo bar in case of an accidental click.
            self.count_down(id, token, cx);
            let title: SharedString = self
                .library
                .read(cx)
                .task(id)
                .map_or("", Task::display_title)
                .trim()
                .to_owned()
                .into();
            let undo_token = self.token();
            self.deleted = None;
            self.checked = None;
            self.completed = Some(Completed {
                task: id,
                title,
                token: undo_token,
            });
            cx.spawn(async move |page, cx| {
                cx.background_executor().timer(UNDO_FOR).await;
                let _ = page.update(cx, |page, cx| {
                    if page
                        .completed
                        .as_ref()
                        .is_some_and(|c| c.token == undo_token)
                    {
                        page.completed = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.line_verb(LineVerb::Done(id, !done), cx);
    }

    fn undo_completed(&mut self, cx: &mut Context<Self>) {
        if let Some(completed) = self.completed.take() {
            self.lingering.remove(&completed.task);
            self.check_pops.remove(&completed.task);
            self.line_verb(LineVerb::Done(completed.task, false), cx);
        }
    }

    /// Ends the brief checkmark beat of `id` after `LINGER`.
    fn count_down(&mut self, id: TaskId, token: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(LINGER).await;
            let _ = page.update(cx, |page, cx| {
                if page.lingering.get(&id) == Some(&token) {
                    page.lingering.remove(&id);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// GPUI may tell the row the pointer entered before the one it left,
    /// so leaving only clears `hovered` when it still names this row.
    fn hover(&mut self, id: TaskId, over: bool, cx: &mut Context<Self>) {
        if over {
            self.hovered = Some(id);
        } else if self.hovered == Some(id) {
            self.hovered = None;
        }
        cx.notify();
    }

    /// Renames a task in place. `bare` drops the field's frame, for a card
    /// that draws its own.
    fn start_rename(
        &mut self,
        id: TaskId,
        bare: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = self.library.read(cx);
        let Some(task) = library.task(id) else {
            return;
        };
        let read_only = task
            .joined_line()
            .is_some_and(|line| !library.space(line.space()).is_some_and(Space::is_active));
        if read_only {
            return;
        }
        let title = task.title().trim().to_owned();
        let field = cx.new(|cx| {
            let mut field = TextField::new("Task title", cx).compact();
            if bare {
                field = field.bare();
            }
            field.set_text(&title, cx);
            field
        });
        cx.subscribe_in(&field, window, |page, _, _: &Submitted, window, cx| {
            page.end_rename(true, cx);
            window.focus(&page.focus, cx);
        })
        .detach();
        cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.end_rename(false, cx);
            window.focus(&page.focus, cx);
        })
        .detach();
        // Focus that moved on stays where it went, such as the add field.
        let _blur = cx.on_blur(&field.focus_handle(cx), window, |page, _, cx| {
            page.end_rename(true, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        self.selected = Some(id);
        self.rename = Some(Rename {
            task: id,
            field,
            _blur,
        });
        cx.notify();
    }

    /// Ends a rename, keeping the typed title when `keep`. False when no
    /// rename was going on.
    fn end_rename(&mut self, keep: bool, cx: &mut Context<Self>) -> bool {
        let Some(rename) = self.rename.take() else {
            return false;
        };
        if keep {
            let text = rename.field.read(cx).text().to_owned();
            self.line_verb(LineVerb::Rename(rename.task, text), cx);
        }
        cx.notify();
        true
    }

    fn delete(&mut self, id: TaskId, cx: &mut Context<Self>) {
        let Some(title) = self.library.read(cx).task(id).map(Task::display_title) else {
            return;
        };
        let title: SharedString = title.trim().to_owned().into();
        self.change(cx, |library, now| library.delete_task(id, now));
        self.lingering.remove(&id);
        self.repeat_lingering.remove(&id);
        if self.inspector.as_ref().is_some_and(|i| i.task == id) {
            self.inspector = None;
        }
        if self.selected == Some(id) {
            self.selected = None;
        }
        let token = self.token();
        self.checked = None;
        self.completed = None;
        self.deleted = Some(Deleted {
            task: id,
            title,
            token,
        });
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if page.deleted.as_ref().is_some_and(|d| d.token == token) {
                    page.deleted = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Starts focus on the task, or points the running session at it, and
    /// goes to the Focus page.
    fn focus_on(&mut self, id: TaskId, cx: &mut Context<Self>) {
        timer_verb(&self.library, "focus", cx, |library, now| {
            library.focus_on_task(id, now)
        });
        self.library.update(cx, |library, cx| {
            library.navigate(Page::Focus);
            cx.notify();
        });
    }

    fn undo_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(deleted) = self.deleted.take() {
            self.line_verb(LineVerb::Restore(deleted.task), cx);
        }
    }

    fn toggle_link(&mut self, task: TaskId, space: SpaceId, linked: bool, cx: &mut Context<Self>) {
        self.change(cx, |library, _| {
            if linked {
                library.unlink_task(task, space);
            } else {
                library.link_task(task, space);
            }
        });
    }

    fn set_due(&mut self, id: TaskId, due: Option<Day>, cx: &mut Context<Self>) {
        self.change(cx, |library, now| library.set_due(id, due, now));
    }

    /// What the view shows, read out of the library. The faded times are
    /// worked out only for Upcoming, the one view that shows them.
    fn listing(&self, today: Day, cx: &App) -> Listing {
        let library = self.library.read(cx);
        let view = library.ui().tasks_view();
        let mut open = match view {
            TasksView::Today => library.tasks_today(today),
            TasksView::Upcoming => library.tasks_upcoming(today),
            TasksView::All => library.tasks_open(),
        };
        open.retain(|task| !self.repeat_lingering.contains_key(&task.id()));
        let lingering = self.lingering.keys().filter_map(|id| library.task(*id));
        let mut entries: Vec<(&Task, Option<Day>, bool)> = listed(view, today, open, lingering)
            .into_iter()
            .map(|task| {
                let done = self
                    .shown_done(task.id(), cx)
                    .unwrap_or_else(|| task.is_done())
                    || self.lingering.contains_key(&task.id());
                (task, task.due(), done)
            })
            .collect();
        let fits_day = |day: Day| match view {
            TasksView::Today => day <= today,
            TasksView::Upcoming => day > today,
            TasksView::All => true,
        };
        for (&id, &(old_due, _)) in &self.repeat_lingering {
            if fits_day(old_due)
                && let Some(task) = library.task(id).filter(|t| t.is_live())
            {
                entries.push((task, Some(old_due), true));
            }
        }
        entries.sort_by_key(|(task, due, _)| {
            let day = (view != TasksView::All).then_some(*due);
            (day, task.created_at(), task.id())
        });
        let mut last_day = None;
        let rows: Vec<RowData> = entries
            .into_iter()
            .map(|(task, shown_due, done)| {
                let heading = day_heading(view, shown_due, today)
                    .filter(|_| last_day != Some(shown_due))
                    .inspect(|_| last_day = Some(shown_due));
                let mut row = RowData::read(task, heading, library);
                row.due = shown_due;
                row.under_day = view != TasksView::All && shown_due.is_some();
                row.done = done;
                row
            })
            .collect();
        let done_on = |task: &Task| task.done_at().map(crate::platform::local_day);
        let done = done_listed(view, today, library.tasks_done(), done_on)
            .into_iter()
            .filter(|task| !self.lingering.contains_key(&task.id()))
            .map(|task| RowData::read(task, None, library))
            .collect();
        let completions = match view {
            TasksView::All => library
                .completions_done()
                .into_iter()
                .filter_map(|completion| CompletionRow::read(completion, library))
                .collect(),
            _ => vec![],
        };
        let faded = match view {
            TasksView::Upcoming => {
                let task_days: HashSet<Day> = rows.iter().filter_map(|row| row.due).collect();
                let mut last_day = None;
                library
                    .faded_times(today, FADED_TIMES)
                    .into_iter()
                    .map(|(task, day)| {
                        let first = last_day != Some(day) && !task_days.contains(&day);
                        last_day = Some(day);
                        FadedRow {
                            heading: first.then(|| dates::heading(day, today)),
                            title: task.display_title().trim().to_owned().into(),
                            day,
                        }
                    })
                    .collect()
            }
            _ => vec![],
        };
        Listing {
            rows,
            done,
            completions,
            faded,
        }
    }

    /// The events each day of the view has, from the shown calendars.
    fn event_days(
        view: TasksView,
        today: Day,
        rows: &[RowData],
        cx: &App,
    ) -> BTreeMap<Day, Vec<StripEvent>> {
        let Some(calendars) = crate::calendars::get(cx) else {
            return BTreeMap::new();
        };
        let (from, to) = match view {
            TasksView::Today => (today, today),
            TasksView::Upcoming => {
                let last = rows.iter().filter_map(|row| row.due).max().unwrap_or(today);
                (
                    today.plus(1),
                    last.max(today.plus(EVENT_DAYS)).min(today.plus(400)),
                )
            }
            TasksView::All => return BTreeMap::new(),
        };
        let calendars = calendars.read(cx);
        let found = calendars.occurrences(from, to, cx);
        strip::by_day(calendars, &found, from, to)
    }

    /// The page's top: the view's name in large type with a quiet line
    /// under it, then on the right the view's tabs, the list and board
    /// switch, and search. The list adds the quiet row that adds a task.
    fn header(
        &self,
        view: TasksView,
        board: bool,
        subtitle: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tabs = TasksView::ALL.into_iter().enumerate().map(|(k, each)| {
            let selected = each == view;
            let text = theme.text;
            keys::tab_stop(div().id(each.key()), Role::Tab, view_label(each), theme)
                .aria_selected(selected)
                .relative()
                .flex()
                .items_center()
                .h(px(30.))
                .px(px(1.))
                .text_size(px(13.))
                .border_b_2()
                .when(selected, |tab| {
                    tab.border_color(theme.text)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(!selected, |tab| {
                    tab.border_color(gpui::transparent_black())
                        .text_color(theme.muted)
                        .hover(move |s| s.text_color(text))
                })
                .child(probe("tasks-view", k))
                .child(view_label(each))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| page.set_view(each, cx)))
        });
        // The app's search, which finds tasks as well as notes.
        let find_ways = [crate::key_sheet::Way::Bound(
            crate::key_sheet::boxed::<ToggleSearch>,
            crate::key_sheet::ANYWHERE,
        )];
        let search = icon_button(
            "tasks-search".to_owned(),
            GLYPH_SEARCH,
            crate::key_sheet::tip("Find a task", &find_ways, cx),
            theme,
        )
        .size(px(30.))
        .rounded(px(8.))
        .text_size(px(14.))
        .child(probe("tasks-search", 0))
        .tooltip(crate::key_sheet::tooltip("Find a task", &find_ways))
        .cursor_pointer()
        .on_click(|_, window, cx| window.dispatch_action(ToggleSearch.boxed_clone(), cx));
        // The quiet row where a task is typed, at the top of the list.
        let add = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(40.))
            .mt(px(16.))
            .px(px(10.))
            .border_b_1()
            .border_color(theme.sheet_border)
            .text_size(px(13.5))
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(12.))
                    .text_color(theme.faint)
                    .child(GLYPH_ADD),
            )
            .child(div().flex_1().min_w_0().child(self.add.clone()))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.faint)
                    .child("Enter"),
            )
            .child(probe("tasks-add", 0));
        let pad_x = match (board, self.inspector.is_some()) {
            (true, _) => 24.,
            (false, true) => 24.,
            (false, false) => 32.,
        };
        let tabs = (!board).then(|| div().flex().gap(px(18.)).children(tabs));
        let title = if board { "Board" } else { view_label(view) };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .px(px(pad_x))
            .pt(px(22.))
            .pb(px(if board { 0. } else { 6. }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_initial()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .line_height(px(28.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme.faint)
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(div().flex_1())
                    .children(tabs)
                    .child(self.mode_switch(board, theme, cx))
                    .child(search),
            )
            .when(!board, |header| header.child(add))
    }

    fn row(
        &self,
        ix: usize,
        row: &RowData,
        today: Day,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        let read_only = row.trashed_line.is_some();
        let inspector_open = self.inspector.is_some();
        let inspected = self.inspector.as_ref().is_some_and(|i| i.task == id);
        let renaming = self.rename.as_ref().filter(|r| r.task == id);
        let hovered = self.hovered == Some(id) || self.keys_in == Some(id);
        let selected = inspected || self.selected == Some(id);
        let highlighted = self.highlight.is_some_and(|(task, _)| task == id);
        let hover = theme.hover;

        let pop = self.check_pops.get(&id).and_then(|started| {
            let t = started.elapsed().as_secs_f32() / motion::CHECK_POP.as_secs_f32();
            (t < 1.).then_some(t)
        });
        let check = check_box_pop(
            format!("check-{id}"),
            row.title.clone(),
            row.done,
            pop,
            theme,
        )
        .when(read_only, |check| check.opacity(0.5))
        .when(!read_only, |check| {
            check.on_click(cx.listener(move |page, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if page.takes_check_click(id, event.click_count(), cx) {
                    page.toggle_done(id, cx);
                }
            }))
        })
        .child(probe("task-check", ix));

        let title: AnyElement = match renaming {
            Some(rename) => div()
                .relative()
                .flex_1()
                .min_w_0()
                // GPUI tells a blur only to an active window, and a press
                // elsewhere ends the rename either way.
                .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                    page.end_rename(true, cx);
                }))
                .child(rename.field.clone())
                .child(probe("task-rename", 0))
                .into_any_element(),
            None => keys::tab_stop(
                div().id(SharedString::from(format!("title-{id}"))),
                Role::ListItem,
                row.title.clone(),
                theme,
            )
            .aria_selected(selected)
            .relative()
            .flex_initial()
            .min_w_0()
            .py(px(2.))
            .text_size(px(13.5))
            .truncate()
            .when(row.done, |title| {
                title.line_through().text_color(theme.muted)
            })
            .child(probe("task-title", ix))
            .child(row.title.clone())
            // Delete clears the due date from the row as from its chip, since
            // a row under its day's heading shows no chip.
            .when(row.due.is_some() && row.trashed_line.is_none(), |title| {
                title.key_context(DUE_CHIP).on_action(
                    cx.listener(move |page, _: &ClearDue, _, cx| page.set_due(id, None, cx)),
                )
            })
            .cursor_pointer()
            .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if event.click_count() >= 2 {
                    page.start_rename(id, false, window, cx);
                } else {
                    page.inspect_task(id, None, window, cx);
                }
            }))
            .into_any_element(),
        };

        // In Today and Upcoming the day's heading says when an open task is
        // due, so its row shows a chip only to say it is overdue; done rows,
        // folded under Done, name their day themselves.
        let overdue = row.overdue(today);
        let show_due = !row.under_day || overdue;
        let due: Option<AnyElement> = match row.due.filter(|_| show_due) {
            Some(due) => {
                let shown = if row.under_day {
                    "Overdue".to_owned()
                } else {
                    dates::chip(due, today)
                };
                Some(
                    meta_frame(
                        format!("due-{id}"),
                        format!(
                            "Due {}{}{}",
                            dates::chip(due, today),
                            if overdue { ", overdue" } else { "" },
                            row.repeat
                                .as_ref()
                                .map_or(String::new(), |repeat| format!(". {repeat}"))
                        ),
                        theme,
                    )
                    .when(overdue, |chip| {
                        chip.text_color(theme.warning_text)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .child(probe("task-due", ix))
                    .child(shown)
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, window, cx| {
                        cx.stop_propagation();
                        page.inspect_task(id, Some(plan::InspectorProp::Due), window, cx);
                    }))
                    .key_context(DUE_CHIP)
                    .on_action(
                        cx.listener(move |page, _: &ClearDue, _, cx| page.set_due(id, None, cx)),
                    )
                    .into_any_element(),
                )
            }
            None => None,
        };

        // How the task repeats, after its links.
        let repeat = row.repeat.as_ref().map(|text| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(theme.faint)
                .child(
                    div()
                        .font_family(CAPTION_FONT)
                        .text_size(px(10.))
                        .child(GLYPH_REPEAT),
                )
                .child(text.clone())
        });

        let estimate = row.estimate.as_ref().map(|text| {
            meta_frame(format!("estimate-{id}"), format!("Estimate, {text}"), theme)
                .child(probe("task-estimate", ix))
                .child(text.clone())
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    cx.stop_propagation();
                    page.inspect_task(id, Some(plan::InspectorProp::Estimate), window, cx);
                }))
        });

        let reminder = row.reminder.filter(|_| !row.done).map(|rem| {
            let label = match rem {
                Reminder::OnDue {
                    offset_days: 0,
                    hour,
                    minute,
                } => format!("{hour:02}:{minute:02}"),
                Reminder::OnDue {
                    offset_days,
                    hour,
                    minute,
                } if offset_days < 0 => format!("{}d before {hour:02}:{minute:02}", -offset_days),
                Reminder::OnDue {
                    offset_days,
                    hour,
                    minute,
                } => format!("+{offset_days}d {hour:02}:{minute:02}"),
                Reminder::At(at) => {
                    let local = crate::platform::local_time(at);
                    format!(
                        "{} {:02}:{:02}",
                        dates::chip(local.day, today),
                        local.hour,
                        local.minute
                    )
                }
            };
            let suffix = match (row.reminded, rem) {
                (true, _) => ", sent",
                (false, Reminder::OnDue { .. }) if row.repeat.is_some() => ", repeats with task",
                (false, Reminder::OnDue { .. }) => ", follows due date",
                (false, Reminder::At(_)) => "",
            };
            let aria = format!("Reminder, {label}{suffix}");
            meta_frame(format!("reminder-{id}"), aria, theme)
                .child(probe("task-reminder", ix))
                .child(
                    div()
                        .font_family(CAPTION_FONT)
                        .text_size(px(10.))
                        .text_color(if row.reminded {
                            theme.faint
                        } else {
                            theme.accent
                        })
                        .child(GLYPH_BELL),
                )
                .child(label)
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    cx.stop_propagation();
                    page.inspect_task(id, Some(plan::InspectorProp::Reminder), window, cx);
                }))
        });

        // The linked notes, as links right after the name.
        let chips: Vec<AnyElement> = row
            .chips
            .iter()
            .enumerate()
            .map(|(k, chip)| {
                space_chip(
                    &self.library,
                    format!("{id}"),
                    chip,
                    ("task-chip", "task-chip-restore", ix * CHIPS_PER_ROW + k),
                    theme,
                )
            })
            .collect();

        // Show the single quiet hover Focus button ONLY while the right-hand
        // inspector is closed, so there is never a duplicate Focus button.
        let actions = (!inspector_open).then(|| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(px(ACTIONS_WIDTH))
                .when(!hovered, |actions| actions.opacity(0.))
                .when(renaming.is_none() && !row.done, |actions| {
                    actions.child(
                        play_button(format!("focus-{id}"), "Focus on this task", theme)
                            .when(hovered, |button| button.child(probe("task-focus", ix)))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                cx.stop_propagation();
                                page.focus_on(id, cx);
                            })),
                    )
                })
        });

        let restore_space = row.trashed_line.map(|space| {
            text_button(format!("restore-space-{id}"), "Restore the Space", theme)
                .child(probe("task-restore-space", ix))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.change(cx, |library, now| library.restore_space(space, now))
                }))
        });

        div()
            .id(SharedString::from(format!("task-{id}")))
            .role(Role::Group)
            .aria_label(row.title.clone())
            .when_some(self.row_keys.get(&id), |row, keys| row.track_focus(keys))
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(40.))
            .px(px(10.))
            .rounded(px(8.))
            .when(selected, |row| row.bg(theme.selected))
            .when(!selected, |row| row.hover(move |s| s.bg(hover)))
            .when(highlighted, |row| row.bg(theme.selection))
            .on_hover(cx.listener(move |page, over: &bool, _, cx| page.hover(id, *over, cx)))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| {
                cx.stop_propagation();
                page.inspect_task(id, None, window, cx);
            }))
            // A key press under a still pointer must not end the hover.
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .child(probe("task-row", ix))
            .child(check)
            .child(title)
            .child(
                div()
                    .flex()
                    .flex_initial()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .max_w(px(if inspector_open { 220. } else { 360. }))
                    .overflow_hidden()
                    .children(chips),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .children(restore_space)
                    .children(repeat)
                    .children(estimate)
                    .children(reminder)
                    .children(due),
            )
            .children(actions)
            .into_any_element()
    }

    /// A check of a repeating task in the Done group. Its box takes back the
    /// latest check of a task, and an older one only shows what happened.
    fn completion_row(
        &self,
        ix: usize,
        row: &CompletionRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let completion = row.completion;
        let day = dates::short(completion.day());
        let name = format!("{}, repeat done {day}", row.title);
        let check = keys::disabled(
            check_box(format!("completion-check-{}", row.id), name, true, theme),
            !row.undoable,
        )
        .when(!row.undoable, |check| check.opacity(0.5))
        .when(row.undoable, |check| {
            check.on_click(cx.listener(move |page, _, _, cx| {
                cx.stop_propagation();
                page.undo_check(completion, cx);
            }))
        })
        .child(probe("completion-check", ix));
        div()
            .id(SharedString::from(format!("completion-{}", row.id)))
            .role(Role::Group)
            .aria_label(row.title.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(40.))
            .px(px(10.))
            .child(probe("completion-row", ix))
            .child(check)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.5))
                    .truncate()
                    .line_through()
                    .text_color(theme.muted)
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(
                        div()
                            .font_family(CAPTION_FONT)
                            .text_size(px(10.))
                            .child(GLYPH_REPEAT),
                    )
                    .child(day),
            )
            .child(div().flex_none().w(px(ACTIONS_WIDTH)))
            .into_any_element()
    }

    /// A later time of a repeating task. It is no task of its own, so
    /// nothing on it can be checked or changed.
    fn faded_row(ix: usize, row: &FadedRow, today: Day, theme: &Theme) -> AnyElement {
        div()
            .id(SharedString::from(format!("faded-{ix}")))
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(32.))
            .px(px(10.))
            .opacity(0.55)
            .role(Role::ListItem)
            .aria_label(format!(
                "{}, repeats {}",
                row.title,
                dates::chip(row.day, today)
            ))
            .child(probe("task-faded", ix))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child(GLYPH_REPEAT),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.5))
                    .truncate()
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(dates::chip(row.day, today)),
            )
            .child(div().flex_none().w(px(ACTIONS_WIDTH)))
            .into_any_element()
    }

    /// The status line: a small note floating at the bottom-right of the
    /// page, above the board's scrollbar, so it never moves what is under it.
    fn status(&self, board: bool, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let column = self.board_status();
        let text: SharedString =
            match (&self.deleted, &self.completed, &self.checked, &self.problem) {
                _ if column.is_some() => column.unwrap_or_default().into(),
                (Some(deleted), _, _, _) => {
                    format!("Deleted \u{201c}{}\u{201d}", deleted.title).into()
                }
                (None, Some(completed), _, _) => {
                    format!("Completed \u{201c}{}\u{201d}", completed.title).into()
                }
                (None, None, Some(checked), _) => match checked.next {
                    Some(next) => format!(
                        "Done \u{201c}{}\u{201d}. Next: {}",
                        checked.title,
                        dates::short(next)
                    )
                    .into(),
                    None => format!("Done \u{201c}{}\u{201d}", checked.title).into(),
                },
                (None, None, None, Some(problem)) => problem.clone(),
                (None, None, None, None) => return None,
            };
        let undoable = self.deleted.is_some()
            || self.completed.is_some()
            || self.checked.is_some()
            || self.board.deleted.is_some();
        Some(
            div()
                .id("tasks-status")
                .cursor_pointer()
                .on_click(|_, _, cx| cx.stop_propagation())
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(16.))
                // As wide as its words, not the page.
                .absolute()
                .right(px(24.))
                .bottom(px(if board { 30. } else { 16. }))
                .max_w(px(480.))
                .h(px(40.))
                .pl(px(14.))
                .pr(px(6.))
                .rounded(px(8.))
                .bg(theme.raised)
                .border_1()
                .border_color(theme.border)
                .shadow_md()
                .text_size(px(13.))
                .child(div().min_w_0().truncate().child(text))
                .when(undoable, |line| {
                    line.child(
                        text_button("tasks-undo".to_owned(), "Undo", theme)
                            .child(probe("tasks-undo", 0))
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, _, cx| {
                                if page.board.deleted.is_some() {
                                    page.undo_delete_column(cx);
                                } else if let Some(completion) =
                                    page.checked.as_ref().map(|c| c.completion)
                                {
                                    page.undo_check(completion, cx);
                                } else if page.completed.is_some() {
                                    page.undo_completed(cx);
                                } else {
                                    page.undo_delete(cx);
                                }
                            })),
                    )
                })
                .when(!undoable, |line| {
                    line.child(
                        text_button("tasks-problem".to_owned(), "Dismiss", theme)
                            .cursor_pointer()
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.problem = None;
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }
}

/// A task's box, checked or not, as the Tasks page and the Linked panel
/// show it.
pub fn check_box(
    id: String,
    name: impl Into<SharedString>,
    done: bool,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    check_box_pop(id, name, done, None, theme)
}

/// Like [`check_box`], with an optional 150 ms completion fade/pop progress
/// (`0.0..1.0`) rendered purely with GPU opacity and an expanding accent halo
/// so sibling layout never shifts.
pub fn check_box_pop(
    id: String,
    name: impl Into<SharedString>,
    done: bool,
    pop: Option<f32>,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let pop = pop.filter(|_| done);
    let fill_alpha = pop.map_or(1., motion::ease_out_cubic);
    let tick_alpha = pop.map_or(1., |t| ((t - 0.15) / 0.85).clamp(0., 1.));
    let halo = pop.map(|t| {
        let e = motion::ease_out_cubic(t);
        vec![gpui::BoxShadow {
            color: theme.accent.opacity(0.38 * (1. - e)),
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(2. * e),
            spread_radius: px(4.5 * e),
            inset: false,
        }]
    });
    keys::tab_stop(
        div().id(SharedString::from(id)),
        Role::CheckBox,
        name,
        theme,
    )
    .aria_toggled(if done { Toggled::True } else { Toggled::False })
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(px(18.))
    .rounded(px(4.))
    .border_1()
    .border_color(if done {
        motion::lerp_hsla(theme.muted, theme.accent, fill_alpha)
    } else {
        theme.muted
    })
    .when_some(halo, |check, shadows| check.shadow(shadows))
    .when(done, |check| {
        check.bg(theme.accent.opacity(fill_alpha)).child(
            div()
                .font_family(CAPTION_FONT)
                .text_size(px(11.))
                .text_color(theme.on_accent.opacity(tick_alpha))
                .child(GLYPH_CHECK),
        )
    })
}

pub fn chip_frame(
    id: String,
    role: Role,
    name: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(SharedString::from(id)), role, name, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(22.))
        .px(px(8.))
        .rounded(px(11.))
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.))
        .hover(move |s| s.bg(hover))
}

/// A row's quiet fact that opens its editor: faint text with no frame,
/// which only a hover marks as a button.
fn meta_frame(id: String, name: impl Into<SharedString>, theme: &Theme) -> Stateful<gpui::Div> {
    chip_frame(id, Role::Button, name, theme)
        .border_color(gpui::transparent_black())
        .px(px(4.))
        .rounded(px(5.))
        .text_color(theme.faint)
}

/// The quiet Play button that starts focus on a row or a card, shown on
/// hover: the accent glyph in a small bordered square.
fn play_button(id: String, name: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let stroke = theme.tab_stroke;
    keys::tab_stop(div().id(SharedString::from(id)), Role::Button, name, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(7.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .font_family(CAPTION_FONT)
        .text_size(px(11.))
        .text_color(theme.accent)
        .hover(move |s| s.border_color(stroke))
        .child(GLYPH_PLAY)
}

fn icon_button(
    id: String,
    glyph: &'static str,
    name: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(SharedString::from(id)), Role::Button, name, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(6.))
        .font_family(CAPTION_FONT)
        .text_size(px(12.))
        .text_color(theme.muted)
        .hover(move |s| s.bg(hover))
        .child(glyph)
}

/// The small note a quiet control shows under the pointer.
struct TaskTip(&'static str);

impl Render for TaskTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        div()
            .px(px(6.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .text_color(theme.text)
            .text_size(px(12.))
            .child(self.0)
    }
}

fn text_button(id: String, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(SharedString::from(id)), Role::Button, label, theme)
        .relative()
        .flex_none()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(theme.accent)
        .hover(move |s| s.bg(hover))
        .child(label)
}

fn menu_item_id(
    id: SharedString,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::MenuItem, label, theme)
        .relative()
        .flex()
        .items_center()
        .h(px(28.))
        .px(px(8.))
        .rounded(px(6.))
        .hover(move |s| s.bg(hover))
}

impl Focusable for TasksPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TasksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_inspector_from_library(window, cx);
        if !self.check_pops.is_empty() {
            if !motion::enabled() {
                self.check_pops.clear();
            } else {
                let now = Instant::now();
                self.check_pops.retain(|_, started| {
                    now.saturating_duration_since(*started) < motion::CHECK_POP
                });
                if !self.check_pops.is_empty() {
                    window.request_animation_frame();
                }
            }
        }
        let theme = *cx.global::<Theme>();
        let today = Clock::today(cx);
        let view = self.library.read(cx).ui().tasks_view();
        let board = self.library.read(cx).ui().tasks_board();
        if board {
            return self.render_board(today, &theme, window, cx);
        }
        let Listing {
            rows,
            done,
            completions,
            faded,
        } = self.listing(today, cx);
        let done_count = done.len() + completions.len();
        let open_count = rows.iter().filter(|row| !row.done).count();
        let shown_done = if self.done_open { done } else { vec![] };
        let shown_completions = if self.done_open { completions } else { vec![] };
        let ids: HashSet<TaskId> = rows.iter().chain(&shown_done).map(|row| row.id).collect();
        self.row_keys.retain(|id, _| ids.contains(id));
        for id in &ids {
            self.row_keys
                .entry(*id)
                .or_insert_with(|| cx.focus_handle());
        }
        self.keys_in = self
            .row_keys
            .iter()
            .find(|(_, keys)| keys.contains_focused(window, cx))
            .map(|(id, _)| *id);
        let focused = window.focused(cx);
        if focused != self.focused {
            self.focused = focused;
            self.reveal = self.reveal.or(self.keys_in);
        }

        let mut report_rows: Vec<TaskLine> = rows.iter().map(|row| row.report(today)).collect();
        report_rows.extend(shown_done.iter().map(|row| TaskLine {
            heading: Some("Done".into()),
            ..row.report(today)
        }));
        let highlight = self
            .highlight
            .and_then(|(id, _)| rows.iter().chain(&shown_done).position(|row| row.id == id));
        let refused = self
            .inspector
            .as_ref()
            .filter(|i| i.open == Some(plan::InspectorProp::Repeat))
            .and_then(|i| self.library.read(cx).task(i.task))
            .and_then(Task::repeat_refused)
            .filter(|r| !matches!(r, flumen_model::NoRepeat::NoDate))
            .map(|refused| plan::refusal_text(refused).to_owned());
        FocusReport::observe_tasks(
            cx,
            TasksSnapshot {
                view,
                done_group: Some((self.done_open, done_count)),
                undo: self
                    .deleted
                    .as_ref()
                    .map(|d| d.title.to_string())
                    .or_else(|| self.completed.as_ref().map(|c| c.title.to_string()))
                    .or_else(|| self.checked.as_ref().map(|c| c.title.to_string())),
                highlight,
                rows: report_rows,
                faded: faded
                    .iter()
                    .map(|row| FadedLine {
                        heading: row.heading.clone(),
                        title: row.title.to_string(),
                        day: row.day,
                    })
                    .collect(),
                completions: shown_completions
                    .iter()
                    .map(|row| CompletionLine {
                        title: row.title.to_string(),
                        day: row.completion.day(),
                        undoable: row.undoable,
                    })
                    .collect(),
                refused,
            },
        );

        let empty = (rows.is_empty() && faded.is_empty()).then(|| {
            let note = match view {
                TasksView::Today => "Nothing is due today.",
                TasksView::Upcoming => "Nothing is due later.",
                TasksView::All => "No tasks yet. Add one above.",
            };
            div()
                .px(px(10.))
                .pt(px(16.))
                .pb(px(8.))
                .text_size(px(13.))
                .text_color(theme.faint)
                .child(note)
        });
        let mut list: Vec<AnyElement> = vec![];
        // The list's child that holds the task to scroll to.
        let mut reveal = None;
        // A day's name, with its date beside it in faint type when the name
        // is a near one such as Today.
        let day_heading = |heading: &String, day: Option<Day>, first: bool| {
            let near = matches!(heading.as_str(), "Today" | "Tomorrow" | "Yesterday");
            div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .px(px(10.))
                .pt(px(if first { 16. } else { 22. }))
                .pb(px(6.))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(heading.clone())
                .children(day.filter(|_| near).map(|day| {
                    div()
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(theme.faint)
                        .child(dates::short(day))
                }))
                .into_any_element()
        };
        // Each day's events, in a strip under its heading. A day with events
        // and no tasks gets a heading of its own: today in Today, and a day
        // of the next two weeks in Upcoming.
        let event_days = Self::event_days(view, today, &rows, cx);
        let mut shown_days: HashSet<Day> = HashSet::new();
        let mut events_shown = 0;
        let mut lone = event_days
            .keys()
            .copied()
            .filter(|day| match view {
                TasksView::Today => *day == today,
                TasksView::Upcoming => *day <= today.plus(EVENT_DAYS),
                TasksView::All => false,
            })
            .collect::<Vec<Day>>()
            .into_iter()
            .peekable();
        let mut day_strip = |day: Day, list: &mut Vec<AnyElement>, shown: &mut HashSet<Day>| {
            if let Some(events) = event_days.get(&day)
                && shown.insert(day)
            {
                list.push(strip::strip(events, events_shown, &theme));
                events_shown += events.len();
            }
        };
        let mut lone_days = |before: Option<Day>,
                             list: &mut Vec<AnyElement>,
                             shown: &mut HashSet<Day>,
                             day_strip: &mut DayStrip| {
            while let Some(day) = lone.next_if(|day| before.is_none_or(|before| *day < before)) {
                if !shown.contains(&day) {
                    list.push(day_heading(
                        &dates::past_heading(day, today),
                        Some(day),
                        list.is_empty(),
                    ));
                    day_strip(day, list, shown);
                }
            }
        };
        // A day's tasks come before its faded times.
        let mut later = faded.iter().enumerate().peekable();
        for (ix, row) in rows.iter().enumerate() {
            while let Some((k, time)) = later.next_if(|(_, time)| Some(time.day) < row.due) {
                if let Some(heading) = &time.heading {
                    lone_days(Some(time.day), &mut list, &mut shown_days, &mut day_strip);
                    list.push(day_heading(heading, Some(time.day), list.is_empty()));
                    day_strip(time.day, &mut list, &mut shown_days);
                }
                list.push(Self::faded_row(k, time, today, &theme));
            }
            if let Some(heading) = &row.heading {
                if let Some(due) = row.due {
                    lone_days(Some(due), &mut list, &mut shown_days, &mut day_strip);
                }
                list.push(day_heading(heading, row.due, list.is_empty()));
                if let Some(due) = row.due {
                    day_strip(due, &mut list, &mut shown_days);
                }
            }
            if self.reveal == Some(row.id) {
                reveal = Some(list.len());
            }
            list.push(self.row(ix, row, today, &theme, cx));
        }
        for (k, time) in later {
            if let Some(heading) = &time.heading {
                lone_days(Some(time.day), &mut list, &mut shown_days, &mut day_strip);
                list.push(day_heading(heading, Some(time.day), list.is_empty()));
                day_strip(time.day, &mut list, &mut shown_days);
            }
            list.push(Self::faded_row(k, time, today, &theme));
        }
        lone_days(None, &mut list, &mut shown_days, &mut day_strip);
        FocusReport::observe_calendars(
            cx,
            crate::report::CalendarSnapshot {
                place: "tasks",
                lines: event_days
                    .iter()
                    .filter(|(day, _)| shown_days.contains(day))
                    .flat_map(|(day, events)| events.iter().map(|e| strip::report_line(*day, e)))
                    .collect(),
            },
        );
        let before_list = usize::from(empty.is_some());
        let done_group = (done_count > 0).then_some(done_count).map(|count| {
            let open = self.done_open;
            let hover = theme.hover;
            keys::tab_stop(
                div().id("tasks-done"),
                Role::Button,
                format!("Done tasks, {count}"),
                &theme,
            )
            .aria_expanded(open)
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .mt(px(18.))
            .px(px(10.))
            .h(px(30.))
            .rounded(px(7.))
            .text_size(px(12.5))
            .text_color(theme.muted)
            .hover(move |s| s.bg(hover))
            .child(probe("tasks-done", 0))
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(9.))
                    .child(if open { GLYPH_DOWN } else { GLYPH_RIGHT }),
            )
            .child("Done")
            .child(div().text_color(theme.faint).child(count.to_string()))
            .cursor_pointer()
            .on_click(cx.listener(|page, _, _, cx| {
                page.done_open = !page.done_open;
                cx.notify();
            }))
        });
        let first_done = rows.len();
        let before_done = before_list + list.len() + usize::from(done_group.is_some());
        // Done tasks and checks of repeating tasks, the latest first.
        let mut done_rows: Vec<AnyElement> = vec![];
        let mut reveal_done = None;
        let (mut tasks_shown, mut checks_shown) = (0, 0);
        loop {
            let task = shown_done.get(tasks_shown);
            let check = shown_completions.get(checks_shown);
            match (task, check) {
                (Some(row), other)
                    if other.is_none_or(|c| row.done_at >= Some(c.completion.done_at())) =>
                {
                    if Some(row.id) == self.reveal {
                        reveal_done = Some(done_rows.len());
                    }
                    done_rows.push(self.row(first_done + tasks_shown, row, today, &theme, cx));
                    tasks_shown += 1;
                }
                (_, Some(row)) => {
                    done_rows.push(self.completion_row(checks_shown, row, &theme, cx));
                    checks_shown += 1;
                }
                _ => break,
            }
        }
        let reveal = reveal
            .map(|k| before_list + k)
            .or(reveal_done.map(|k| before_done + k));
        if let Some(child) = reveal {
            self.scroll.scroll_to_item(child);
            self.reveal = None;
        }
        let status = self.status(false, &theme, cx);
        let inspector = self.inspector_panel(today, &theme, cx);
        let pad_x = if inspector.is_some() { 24. } else { 32. };
        let subtitle = format!("{} \u{b7} {open_count} open", dates::heading(today, today));

        self.page_root(cx)
            .child(
                div()
                    .id("tasks-main")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, window, cx| {
                        if page.inspector.is_some() {
                            page.close_inspector(window, cx);
                        }
                    }))
                    .child(self.header(view, false, subtitle, &theme, cx))
                    .child(
                        crate::autoscroll::list(
                            div()
                                .id("tasks-list")
                                .key_context(keys::ITEMS)
                                .track_scroll(&self.scroll),
                            |page: &mut Self| &mut page.auto,
                            |page| page.scroll.clone(),
                            cx,
                        )
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(pad_x))
                        // Room for the status line to float over.
                        .pb(px(72.))
                        .children(empty)
                        .children(list)
                        .children(done_group)
                        .children(done_rows)
                        .children(self.auto.as_ref().map(|auto| auto.mark(&theme))),
                    )
                    .children(status),
            )
            .children(inspector)
            .into_any_element()
    }
}

impl TasksPage {
    /// The page's frame with its keys, shared by the list and the board.
    fn page_root(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        div()
            .key_context(CONTEXT)
            .id("tasks-page")
            .role(Role::Main)
            .aria_label("Tasks")
            .track_focus(&self.focus)
            .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                if page.inspector.is_some() {
                    page.dismiss_inspector(cx);
                }
            }))
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| {
                if page.auto.take().is_some() {
                    cx.notify();
                    return;
                }
                if page.board_dismiss(cx) {
                    window.focus(&page.focus, cx);
                    return;
                }
                if let Some(insp) = &mut page.inspector
                    && insp.open.take().is_some()
                {
                    insp.note_picker = None;
                    window.focus(&page.focus, cx);
                    cx.notify();
                    return;
                }
                if page.inspector.is_some() {
                    page.close_inspector(window, cx);
                    return;
                }
                page.selected = None;
                window.focus(&page.focus, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|page, _: &RenameSelected, window, cx| {
                if let Some(id) = page.selected.or(page.hovered) {
                    page.inspect_task(id, None, window, cx);
                    if let Some(insp) = &page.inspector {
                        window.focus(&insp.title.focus_handle(cx), cx);
                    }
                }
            }))
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .h_full()
    }

    /// The page while it shows the board.
    fn render_board(
        &mut self,
        today: Day,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.library.read(cx).ui().tasks_view();
        self.sync_card_detail(window, cx);
        let board = self.board_view(today, theme, window, cx);
        let status = self.status(true, theme, cx);
        let inspector = self.inspector_panel(today, theme, cx);
        let subtitle = self.board_subtitle(cx);
        self.page_root(cx)
            .child(
                div()
                    .id("tasks-main")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, window, cx| {
                        if page.inspector.is_some() {
                            page.close_inspector(window, cx);
                        }
                        if page.board.field.is_some() {
                            page.end_board_field(true, cx);
                        }
                    }))
                    .child(self.header(view, true, subtitle, theme, cx))
                    .child(board)
                    .children(status),
            )
            .children(inspector)
            .into_any_element()
    }
}

/// Whether a click on a task's box counts. Quick clicks on a plain task check
/// and uncheck it. A repeating task takes only the first: a second would record
/// another completion, and once the task moves away its row may hold another.
fn check_click_counts(clicks: usize, repeats: bool, after_repeat: bool) -> bool {
    clicks <= 1 || !(repeats || after_repeat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{Change, Library, Snapshot};

    #[test]
    fn only_the_first_of_quick_clicks_counts_on_a_repeating_task() {
        assert!(check_click_counts(1, true, false), "the first click checks");
        assert!(
            !check_click_counts(2, true, true),
            "the second is the same check"
        );
        assert!(
            !check_click_counts(2, false, true),
            "the task that moved up under the pointer stays as it was"
        );
        assert!(!check_click_counts(2, true, false));
        assert!(check_click_counts(2, false, false), "a plain task unchecks");
        assert!(check_click_counts(1, false, true), "a new click counts");
    }

    fn library() -> Library<Vec<Vec<Change>>> {
        Library::open(
            Snapshot {
                ui: UiState::new(Page::Tasks, None),
                ..Snapshot::default()
            },
            vec![],
            Timestamp::from_millis(0),
        )
    }

    #[test]
    fn a_checked_task_keeps_its_place_while_it_lingers() {
        let mut library = library();
        let today = Day::from_civil(2026, 11, 9).unwrap();
        let at = Timestamp::from_millis;
        let a = library.add_task("a", Some(today), at(1)).unwrap();
        let b = library.add_task("b", Some(today.plus(2)), at(2)).unwrap();
        let c = library.add_task("c", None, at(3)).unwrap();
        let d = library.add_task("d", Some(today.plus(1)), at(4)).unwrap();
        library.set_task_done(a, true, at(5)).unwrap();
        library.set_task_done(b, true, at(5)).unwrap();
        let titles = |view, lingering: &[TaskId]| -> Vec<String> {
            let open = match view {
                TasksView::Today => library.tasks_today(today),
                TasksView::Upcoming => library.tasks_upcoming(today),
                TasksView::All => library.tasks_open(),
            };
            let lingering = lingering.iter().filter_map(|id| library.task(*id));
            listed(view, today, open, lingering)
                .into_iter()
                .map(|task| task.title().to_owned())
                .collect()
        };
        assert_eq!(titles(TasksView::All, &[]), vec!["c", "d"]);
        assert_eq!(titles(TasksView::All, &[a, b]), vec!["a", "b", "c", "d"]);
        assert_eq!(titles(TasksView::Today, &[a, b]), vec!["a"]);
        assert_eq!(titles(TasksView::Upcoming, &[a, b]), vec!["d", "b"]);
        assert_eq!(titles(TasksView::Upcoming, &[c, d]), vec!["d"]);
    }

    #[test]
    fn today_lists_its_tasks_by_day_under_each_day_heading() {
        let mut library = library();
        let today = Day::from_civil(2026, 11, 21).unwrap();
        let at = Timestamp::from_millis;
        let late = library.add_task("late", Some(today), at(1)).unwrap();
        let old = library
            .add_task("old", Some(today.plus(-3)), at(2))
            .unwrap();
        library
            .add_task("later", Some(today.plus(2)), at(3))
            .unwrap();
        library.add_task("undated", None, at(4)).unwrap();
        library.add_task("early", Some(today), at(5)).unwrap();
        library
            .add_task("yesterday", Some(today.plus(-1)), at(6))
            .unwrap();
        type Shown = Vec<(Option<String>, String)>;
        let shown = |library: &Library<Vec<Vec<Change>>>, view, lingering: &[TaskId]| -> Shown {
            let open = match view {
                TasksView::Today => library.tasks_today(today),
                TasksView::Upcoming => library.tasks_upcoming(today),
                TasksView::All => library.tasks_open(),
            };
            let lingering = lingering.iter().filter_map(|id| library.task(*id));
            let mut last = None;
            listed(view, today, open, lingering)
                .into_iter()
                .map(|task| {
                    let heading = day_heading(view, task.due(), today)
                        .filter(|_| last != Some(task.due()))
                        .inspect(|_| last = Some(task.due()));
                    (heading, task.title().to_owned())
                })
                .collect()
        };
        let heading = |text: &str| Some(text.to_owned());
        assert_eq!(
            shown(&library, TasksView::Today, &[]),
            vec![
                (heading("Wednesday 18 November"), "old".into()),
                (heading("Yesterday"), "yesterday".into()),
                (heading("Today"), "late".into()),
                (None, "early".into()),
            ],
            "oldest day first, and in a day in the order they were typed"
        );
        assert_eq!(
            shown(&library, TasksView::All, &[]),
            ["late", "old", "later", "undated", "early", "yesterday"]
                .map(|t| (None, t.to_owned()))
                .to_vec(),
            "All keeps the order they were typed, with no headings"
        );
        // A task checked in Today keeps its place there while it lingers.
        library.set_task_done(old, true, at(7)).unwrap();
        library.set_task_done(late, true, at(7)).unwrap();
        assert_eq!(
            shown(&library, TasksView::Today, &[old, late])
                .into_iter()
                .map(|(_, title)| title)
                .collect::<Vec<_>>(),
            vec!["old", "yesterday", "late", "early"]
        );
    }

    #[test]
    fn each_view_folds_its_own_done_tasks() {
        let mut library = library();
        let today = Day::from_civil(2026, 11, 21).unwrap();
        let at = Timestamp::from_millis;
        let mut done_days = HashMap::new();
        for (title, due, done_on) in [
            ("due today, done today", Some(today), today),
            ("overdue, done today", Some(today.plus(-2)), today),
            (
                "due yesterday, done yesterday",
                Some(today.plus(-1)),
                today.plus(-1),
            ),
            ("due later, done early", Some(today.plus(3)), today),
            ("undated, done today", None, today),
        ] {
            let id = library.add_task(title, due, at(1)).unwrap();
            library.set_task_done(id, true, at(2)).unwrap();
            done_days.insert(id, done_on);
        }
        library.add_task("open", Some(today), at(3)).unwrap();
        let done = |view| -> Vec<String> {
            let mut titles: Vec<String> = done_listed(view, today, library.tasks_done(), |task| {
                done_days.get(&task.id()).copied()
            })
            .into_iter()
            .map(|task| task.title().to_owned())
            .collect();
            titles.sort();
            titles
        };
        assert_eq!(
            done(TasksView::Today),
            vec!["due today, done today", "overdue, done today"]
        );
        assert_eq!(done(TasksView::Upcoming), vec!["due later, done early"]);
        assert_eq!(done(TasksView::All).len(), 5, "All folds every done task");
    }

    #[test]
    fn a_task_typed_in_a_view_is_due_on_its_nearest_day() {
        let today = Day::from_civil(2026, 11, 9).unwrap();
        let dues: Vec<Option<(i32, u32, u32)>> = TasksView::ALL
            .into_iter()
            .map(|view| due_on_add(view, today).map(Day::civil))
            .collect();
        assert_eq!(dues, vec![Some((2026, 11, 9)), Some((2026, 11, 10)), None]);
    }
}
