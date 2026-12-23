//! The Tasks page: Today, Upcoming, and All, the field that adds a task,
//! and each task's row with its box, title, due date, and Space chips. The
//! page shows the board instead when you switch to it.

pub(crate) mod board;
mod card_detail;
pub mod dates;
mod plan;

pub use board::card_detail;
// For the keys sheet, which names their keys.
pub use board::{CardDown, CardLeft, CardRight, CardUp, DeleteCard};

use crate::i18n::{tr, trc, tx};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{
    BlockId, Completion, CompletionId, Day, NeedsDocument, Page, Reminder, Space, SpaceId, Task,
    TaskId, TasksView, Timestamp, UiState,
};
use flumen_store::Writer;
use gpui::{
    Action, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable,
    HoverListenerMode, MouseButton, MouseDownEvent, Pixels, Point, Role, ScrollHandle,
    SharedString, Stateful, Subscription, Toggled, Window, actions, div, prelude::*, px,
};

use crate::calendars::strip::{self, StripEvent};
use crate::clock::Clock;
use crate::editor::icons;
use crate::keys;
use crate::loads::{Applied, LoadQueue, Queued, Settled};
use crate::motion;
use crate::picker::{self, Dismissed, PickKey, Picked, Picker};
use crate::platform::KeyBinding;
use crate::replay::probe;
use crate::report::{CompletionLine, FadedLine, FocusReport, TaskLine, TasksSnapshot};
use crate::shell::{AppLibrary, OpenLine};
use crate::spaces::display_title;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;
use crate::ticker::timer_verb;
use crate::ui;

actions!(tasks, [Dismiss, RenameSelected, ClearDue]);

const CONTEXT: &str = "Tasks";
/// Under this width the details sheet leaves a task's row room for little
/// more than its name.
const SQUEEZED_WINDOW: f32 = 800.;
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
/// The room a row's `...` takes at its end, kept by rows without one.
const ACTIONS_WIDTH: f32 = 30.;
/// The task details panel, as wide as the design's.
const SHEET_WIDTH: f32 = 364.;
/// How far the panel floats in from the page's edges.
const SHEET_INSET: f32 = 8.;
/// The room the list leaves at its right while the panel is open.
const SHEET_ROOM: f32 = SHEET_WIDTH + 3. * SHEET_INSET;

/// The list's column, as wide as the design's, centred on the page.
const LIST_WIDTH: f32 = 736.;
/// A view's title, as the Tasks, Focus and Settings pages show it.
pub const PAGE_TITLE: f32 = 26.;
/// How many days ahead Upcoming shows a day that has events and no tasks.
const EVENT_DAYS: i32 = 14;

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
        TasksView::Today => tr("Today"),
        TasksView::Upcoming => tr("Upcoming"),
        TasksView::All => tr("All"),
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
/// Restore, except on a joined line, whose row offers "Restore the note"
/// itself. `owner` tells apart chips of one Space on different rows, and
/// `probes` names the chip's probe and Restore's, with their index.
pub fn space_chip(
    library: &Entity<AppLibrary>,
    owner: String,
    chip: &Chip,
    probes: (&'static str, &'static str, usize),
    theme: &Theme,
) -> AnyElement {
    space_chip_in(library, owner, chip, probes, true, theme)
}

/// [`space_chip`], in the soft accent tint when `tinted`, or bare in the
/// accent colour for a frame that is tinted itself, as the Focus page's
/// picked notes are.
pub fn space_chip_in(
    library: &Entity<AppLibrary>,
    owner: String,
    chip: &Chip,
    probes: (&'static str, &'static str, usize),
    tinted: bool,
    theme: &Theme,
) -> AnyElement {
    let (chip_probe, restore_probe, nth) = probes;
    let space = chip.space;
    let name = match chip.trashed {
        true => trf!("{title}, in Trash", title = chip.title),
        false => chip.title.to_string(),
    };
    // A note's link, as the design shows a task's note: its page icon in
    // the third ink and its name in the second, quiet until the pointer
    // gives it the hover fill and the accent's ink. A joined line's link
    // shows the line's icon instead. In a tinted frame, as the Focus
    // page's picked notes, it takes the frame's accent ink.
    let glyph = match chip.line {
        Some(_) => icons::menu::LINK,
        None => icons::menu::PAGE,
    };
    let (hover, accent_ink) = (theme.hover, theme.accent_ink);
    let ink = if tinted {
        theme.ink_2
    } else {
        theme.accent_ink
    };
    let frame = keys::tab_stop(
        div().id(SharedString::from(format!("chip-{owner}-{space}"))),
        Role::Link,
        name,
        theme,
    )
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .gap(px(5.))
    .h(px(22.))
    .px(px(6.))
    .rounded(px(ui::R2))
    .text_size(px(ui::TEXT_SM))
    .text_color(ink)
    .when(!chip.trashed, |frame| {
        frame.hover(move |s| s.bg(hover).text_color(accent_ink))
    })
    .child(probe(chip_probe, nth))
    .child(
        div()
            .flex_none()
            .text_color(if tinted {
                theme.ink_3
            } else {
                theme.accent_ink
            })
            .child(icons::icon(
                glyph,
                ui::ICON_SM,
                if tinted {
                    theme.ink_3
                } else {
                    theme.accent_ink
                },
            )),
    )
    .child(
        div()
            .max_w(px(160.))
            .truncate()
            .when(chip.trashed, |title| title.line_through())
            .child(chip.title.clone()),
    )
    .when(!chip.trashed, |frame| {
        frame.tooltip(crate::key_sheet::tooltip(tr("Open the linked note"), &[]))
    });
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
        .text_color(theme.ink_3)
        .child(div().text_size(px(ui::TEXT_XS)).child(tr("In Trash")))
        .when(restore, |frame| {
            frame.child(
                keys::tab_stop(
                    div().id(SharedString::from(format!("restore-{owner}-{space}"))),
                    Role::Button,
                    trf!("Restore {title}", title = chip.title),
                    theme,
                )
                .relative()
                .px(px(6.))
                .rounded(px(ui::R2))
                .text_color(theme.accent_ink)
                .hover(|s| s.underline())
                .child(probe(restore_probe, nth))
                .child(tr("Restore"))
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
            estimate: task.estimate().map(|estimate| {
                dates::estimate_progress(estimate, library.time_worked_ms(task.id()))
            }),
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

/// The width each task's title had in the last frame, in a list row or on
/// a board card, so a title cut to fit gets its whole text in a tooltip.
#[derive(Clone, Default)]
pub(crate) struct TitleRoom(Rc<RefCell<HashMap<TaskId, f32>>>);

impl TitleRoom {
    /// Drawn over a title, it keeps the width the title had.
    pub(crate) fn probe(&self, task: TaskId) -> impl IntoElement + use<> {
        let room = self.0.clone();
        gpui::canvas(
            move |bounds, _, _| {
                room.borrow_mut().insert(task, f32::from(bounds.size.width));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Whether `title`, at `size` px, took more than `lines` lines of the
    /// width it had in the last frame, so it was cut.
    pub(crate) fn cut(
        &self,
        task: TaskId,
        title: &str,
        size: f32,
        lines: usize,
        window: &Window,
    ) -> bool {
        let Some(width) = self.0.borrow().get(&task).copied().filter(|w| *w > 0.) else {
            return false;
        };
        let font = gpui::Font {
            fallbacks: crate::i18n::font_fallbacks(),
            ..gpui::font(ui::text_face())
        };
        let run = gpui::TextRun {
            len: title.len(),
            font,
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let Ok(shaped) = window.text_system().shape_text(
            title.to_owned().into(),
            px(size),
            &[run],
            Some(px(width)),
            None,
        ) else {
            return false;
        };
        shaped
            .iter()
            .map(|line| line.wrap_boundaries().len() + 1)
            .sum::<usize>()
            > lines
    }
}

/// How wide a cut title's tooltip grows before it wraps.
const TITLE_TIP_WIDTH: f32 = 360.;
/// A tooltip's padding at each side, as `ui::tip` draws it.
const TIP_PAD: f32 = 8.;

/// A cut title's tooltip: the whole title, wrapped.
struct TitleTip(SharedString);

impl Render for TitleTip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A width of its own, the title's or at most `TITLE_TIP_WIDTH`, so
        // the text wraps inside it and the tooltip grows to its lines.
        let font = gpui::Font {
            fallbacks: crate::i18n::font_fallbacks(),
            ..gpui::font(ui::text_face())
        };
        let run = gpui::TextRun {
            len: self.0.len(),
            font,
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(self.0.clone(), px(ui::TEXT_SM), &[run], None);
        let width = (f32::from(line.width) + TIP_PAD * 2. + 2.).min(TITLE_TIP_WIDTH);
        ui::tip(self.0.clone(), None, cx.global::<Theme>())
            .flex_col()
            .items_stretch()
            .w(px(width))
            .line_height(gpui::relative(1.4))
    }
}

/// The tooltip of a title cut to fit, for `.tooltip`.
pub(crate) fn title_tip(title: SharedString) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| TitleTip(title.clone())).into()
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
    /// How wide each title was, for the tooltip on a cut one.
    title_room: TitleRoom,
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
    /// The words the list is filtered by, shown as a chip under the tabs.
    filter: Option<String>,
    /// The open Filter tasks dialog's field.
    filter_field: Option<Entity<TextField>>,
    /// A row's menu from its `...` button: the task and where it opened.
    row_menu: Option<(TaskId, Point<Pixels>)>,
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
        let add = cx.new(|cx| {
            TextField::new(tx("Add a task and press Enter"), cx)
                .compact()
                .bare()
        });
        cx.subscribe_in(&add, window, |page, _, _: &Submitted, window, cx| {
            page.add_typed(window, cx)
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
                page.problem =
                    Some(trf!("The note can\u{2019}t be opened: {reason}", reason = reason).into());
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
            title_room: TitleRoom::default(),
            lingering: HashMap::new(),
            repeat_lingering: HashMap::new(),
            check_pops: HashMap::new(),
            inspector: None,
            // Done shows its tasks, as the design does; its heading folds it.
            done_open: true,
            filter: None,
            filter_field: None,
            row_menu: None,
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

    /// Adds the task typed in the field at the top of the list, due on the
    /// view's nearest day, and empties the field for the next.
    fn add_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.add.clone();
        let text = field.read(cx).text().to_owned();
        let today = Clock::today(cx);
        let due = due_on_add(self.library.read(cx).ui().tasks_view(), today);
        self.change(cx, |library, now| {
            library.add_task(&text, due, now);
        });
        field.update(cx, |field, cx| field.set_text("", cx));
        window.focus(&field.focus_handle(cx), cx);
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
            let mut field = TextField::new(tx("Task title"), cx).compact();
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

    /// A row's menu from its `...` button: open the task's details, focus
    /// on it, rename it, set its due date, repeat or estimate, link a note,
    /// or delete it.
    fn row_menu_element(
        &self,
        id: TaskId,
        at: Point<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::context_menu::{MenuRow, menu};
        use crate::editor::icons::{Glyph, menu as icon};
        let done = self.library.read(cx).task(id).is_some_and(Task::is_done);
        let mut rows = vec![
            MenuRow::new(
                "task-menu-open",
                tr("Open details"),
                move |page: &mut Self, window, cx| page.inspect_task(id, None, window, cx),
            )
            .icon(icon::PANEL),
        ];
        if !done {
            rows.push(
                MenuRow::new(
                    "task-menu-focus",
                    tr("Focus on this task"),
                    move |page: &mut Self, _, cx| page.focus_on(id, cx),
                )
                .icon(icon::FOCUS),
            );
        }
        rows.push(
            MenuRow::new(
                "task-menu-rename",
                tr("Rename"),
                move |page: &mut Self, window, cx| page.start_rename(id, false, window, cx),
            )
            .icon(icon::PEN),
        );
        let props: [(&'static str, &'static str, plan::InspectorProp, Glyph); 4] = [
            (
                "task-menu-due",
                tr("Due date\u{2026}"),
                plan::InspectorProp::Due,
                icon::CALENDAR,
            ),
            (
                "task-menu-repeat",
                tr("Repeat\u{2026}"),
                plan::InspectorProp::Repeat,
                icon::UNDO,
            ),
            (
                "task-menu-estimate",
                tr("Estimate\u{2026}"),
                plan::InspectorProp::Estimate,
                icon::FOCUS,
            ),
            (
                "task-menu-link",
                tr("Link a note\u{2026}"),
                plan::InspectorProp::Notes,
                icon::NOTE,
            ),
        ];
        for (ix, (row_id, label, prop, glyph)) in props.into_iter().enumerate() {
            let row = MenuRow::new(row_id, label, move |page: &mut Self, window, cx| {
                let was_open = page.inspector.as_ref().is_some_and(|insp| insp.task == id);
                page.inspect_task(id, Some(prop), window, cx);
                // Linking from the menu is a quick pick: when the picker
                // closes, the panel it needed closes with it.
                if let Some(insp) = &mut page.inspector
                    && prop == plan::InspectorProp::Notes
                    && !was_open
                {
                    insp.from_menu = true;
                }
            })
            .icon(glyph);
            rows.push(if ix == 0 { row.rule() } else { row });
        }
        rows.push(
            MenuRow::new(
                "task-menu-delete",
                tr("Delete task"),
                move |page: &mut Self, window, cx| {
                    page.delete(id, cx);
                    window.focus(&page.focus, cx);
                },
            )
            .icon(icon::TRASH)
            .rule(),
        );
        menu(
            "task-menu",
            tr("Task actions"),
            at,
            rows,
            theme,
            |page: &mut Self, cx| {
                page.row_menu = None;
                cx.notify();
            },
            cx,
        )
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
    /// Whether a task's title holds the list's filter, ignoring case.
    fn passes(&self, title: &str) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|words| title.to_lowercase().contains(&words.to_lowercase()))
    }

    /// Opens Filter tasks with the filter's words typed in its field.
    fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.filter.clone().unwrap_or_default();
        let field = cx.new(|cx| {
            let mut field = TextField::new(tx("Words in a task’s name"), cx)
                .named(tx("Filter tasks"))
                .in_bar(13., 20.);
            field.set_text(&words, cx);
            field
        });
        cx.subscribe_in(&field, window, |page, _, _: &Submitted, window, cx| {
            page.apply_filter(window, cx);
        })
        .detach();
        cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.close_filter(window, cx);
        })
        .detach();
        window.focus(&field.focus_handle(cx), cx);
        self.filter_field = Some(field);
        cx.notify();
    }

    /// Filters the list by the dialog's words, or shows it all when none.
    fn apply_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = &self.filter_field {
            let words = field.read(cx).text().trim().to_owned();
            self.filter = (!words.is_empty()).then_some(words);
        }
        self.close_filter(window, cx);
    }

    fn close_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_field = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The Filter tasks dialog: a field and Save, as the design asks.
    fn filter_dialog(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let field = self.filter_field.as_ref()?;
        let body = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(crate::context_menu::dialog_field(
                field,
                "tasks-filter-field",
                theme,
                window,
                cx,
            ))
            .child(
                crate::context_menu::dialog_primary("tasks-filter-save", tr("Save"), theme)
                    .child(probe("tasks-filter-save", 0))
                    .on_click(cx.listener(|page, _, window, cx| {
                        cx.stop_propagation();
                        page.apply_filter(window, cx);
                    })),
            );
        Some(crate::context_menu::dialog(
            "tasks-filter",
            "tasks-filter",
            tr("Filter tasks"),
            body,
            theme,
            window,
            cx,
            |page: &mut Self, window, cx| page.close_filter(window, cx),
        ))
    }

    fn listing(&self, today: Day, cx: &App) -> Listing {
        let library = self.library.read(cx);
        let view = library.ui().tasks_view();
        let mut open = match view {
            TasksView::Today => library.tasks_today(today),
            TasksView::Upcoming => library.tasks_upcoming(today),
            TasksView::All => library.tasks_open(),
        };
        open.retain(|task| !self.repeat_lingering.contains_key(&task.id()));
        open.retain(|task| self.passes(task.display_title()));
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
            .filter(|task| self.passes(task.display_title()))
            .map(|task| RowData::read(task, None, library))
            .collect();
        let completions = match view {
            TasksView::All => library
                .completions_done()
                .into_iter()
                .filter_map(|completion| CompletionRow::read(completion, library))
                .filter(|row| self.passes(&row.title))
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
                    .filter(|(task, _)| self.passes(task.display_title()))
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

    /// The page's top, on one line: the Tasks title, the view's segments
    /// (on the board, its filters), then at the right search, the filter's
    /// words while one is set, and the list and board segments. The list
    /// adds the field that adds a task under it.
    fn header(
        &self,
        view: TasksView,
        board_filters: Option<AnyElement>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let board = board_filters.is_some();
        let hover = theme.hover;
        let tabs = TasksView::ALL.into_iter().enumerate().map(|(k, each)| {
            let selected = each == view;
            ui::segment(
                keys::tab_stop(div().id(each.key()), Role::Tab, view_label(each), theme)
                    .aria_selected(selected),
                selected,
                true,
                theme,
            )
            .child(probe("tasks-view", k))
            .child(view_label(each))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.set_view(each, cx)))
        });
        // Find tasks: a dialog whose words filter the list.
        let search = ui::icon_button(
            "tasks-search",
            icons::menu::SEARCH,
            tr("Find tasks"),
            ui::H,
            ui::Lit::Off,
            theme,
        )
        .child(probe("tasks-search", 0))
        .tooltip(crate::key_sheet::tooltip(tr("Find tasks"), &[]))
        .on_click(cx.listener(|page, _, window, cx| {
            cx.stop_propagation();
            page.open_filter(window, cx);
        }));
        // The filter's words with an x that shows the whole list again.
        let filter_chip = self.filter.clone().map(|words| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(ui::H))
                .pl(px(10.))
                .pr(px(2.))
                .rounded(px(ui::R2))
                .bg(theme.accent_soft)
                .text_color(theme.accent_ink)
                .text_size(px(ui::TEXT))
                .font_weight(ui::MEDIUM)
                .child(div().max_w(px(220.)).truncate().child(words))
                .child(
                    keys::tab_stop(
                        div().id("tasks-filter-clear"),
                        Role::Button,
                        tr("Clear the filter"),
                        theme,
                    )
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(ui::H_SM))
                    .rounded(px(ui::R2))
                    .hover(move |s| s.bg(hover))
                    .child(ui::glyph(icons::menu::CLOSE, ui::ICON_SM))
                    .child(probe("tasks-filter-clear", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, _, cx| {
                        cx.stop_propagation();
                        page.filter = None;
                        cx.notify();
                    })),
                )
        });
        // The framed field where a task is typed: a plus before it, and
        // its Add button at its end.
        let typing = self.add.focus_handle(cx).is_focused(window);
        let add = ui::field_frame(typing, theme)
            .mt(px(4.))
            .h(px(38.))
            .pl(px(12.))
            .pr(px(4.))
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .text_color(theme.ink_3)
                    .child(ui::glyph(icons::menu::PLUS, ui::ICON)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.ink)
                    .child(self.add.clone()),
            )
            .child(probe("tasks-add", 0))
            .child(
                ui::button_frame(
                    keys::tab_stop(div().id("tasks-add-button"), Role::Button, tr("Add"), theme),
                    ui::Kind::Quiet,
                    ui::Size::Small,
                    true,
                    theme,
                )
                .h(px(30.))
                .child(tr("Add"))
                .child(probe("tasks-add-button", 0))
                .on_click(cx.listener(|page, _, window, cx| {
                    cx.stop_propagation();
                    page.add_typed(window, cx);
                })),
            );
        let pad_x = 32.;
        // The list's views as segments, or over the board its filters.
        let second = match board_filters {
            None => ui::segments("tasks-views", tr("Tasks to show"), theme)
                .children(tabs)
                .into_any_element(),
            Some(filters) => filters,
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .when(!board, |header| header.max_w(px(LIST_WIDTH + 2. * pad_x)))
            .self_center()
            .px(px(pad_x))
            .pt(px(28.))
            .pb(px(if board { 14. } else { 6. }))
            .child(
                // What a narrow window or a longer language leaves no room
                // for goes on a second line.
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .mb(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .font_family(ui::display_face())
                            .text_size(px(PAGE_TITLE))
                            .line_height(px(32.))
                            .font_weight(ui::BOLD)
                            .text_color(theme.ink)
                            .child(tr("Tasks")),
                    )
                    .child(second)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(12.))
                            .ml_auto()
                            .child(search)
                            .children(filter_chip)
                            .child(self.mode_switch(board, theme, cx)),
                    ),
            )
            .when(!board, |header| header.child(add))
    }

    fn row(
        &self,
        ix: usize,
        row: &RowData,
        today: Day,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        // A title cut to the row's width shows whole in a tooltip.
        let cut = self.title_room.cut(id, &row.title, ui::TEXT_MD, 1, window);
        let read_only = row.trashed_line.is_some();
        let inspected = self.inspector.as_ref().is_some_and(|i| i.task == id);
        let renaming = self.rename.as_ref().filter(|r| r.task == id);
        let selected = inspected || self.selected == Some(id);
        let highlighted = self.highlight.is_some_and(|(task, _)| task == id);
        let hover = theme.hover;
        // The row under the pointer, picked or with the keys shows its
        // quiet actions.
        let current = selected || self.hovered == Some(id) || self.keys_in == Some(id);
        let meta_icon = |glyph| icons::icon(glyph, ui::ICON_SM, theme.ink_3);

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
            .flex_1()
            .min_w_0()
            .py(px(5.))
            .text_size(px(ui::TEXT_MD))
            .text_color(theme.ink)
            .truncate()
            .when(row.done, |title| {
                title.line_through().text_color(theme.ink_3)
            })
            .child(probe("task-title", ix))
            .child(row.title.clone())
            .child(self.title_room.probe(id))
            .when(cut, |title| title.tooltip(title_tip(row.title.clone())))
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
                    tr("Overdue").to_owned()
                } else {
                    dates::chip(due, today)
                };
                Some(
                    meta_frame(
                        format!("due-{id}"),
                        {
                            let date = dates::chip_in_sentence(due, today);
                            let due = if overdue {
                                trf!("Due {date}, overdue", date = date)
                            } else {
                                trf!("Due {date}", date = date)
                            };
                            match row.repeat.as_ref() {
                                Some(repeat) => trf!("{due}. {repeat}", due = due, repeat = repeat),
                                None => due,
                            }
                        },
                        theme,
                    )
                    .text_color(if overdue { theme.warn } else { theme.ink_2 })
                    // The date keeps its one line: Devanagari's measure can
                    // fall short of its shaped width and wrap mid-letter.
                    .whitespace_nowrap()
                    .child(probe("task-due", ix))
                    .child(meta_icon(icons::menu::CALENDAR))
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
            // A row with no date says so, muted, in the date's place; a
            // click sets one.
            // It shows only while the row is current, as the row's other
            // actions do.
            None if !row.under_day && !read_only => Some(
                meta_frame(format!("due-{id}"), tr("No date"), theme)
                    .when(!current, |chip| chip.opacity(0.))
                    .whitespace_nowrap()
                    .child(probe("task-due", ix))
                    .child(meta_icon(icons::menu::CALENDAR))
                    .child(tr("No date"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, window, cx| {
                        cx.stop_propagation();
                        page.inspect_task(id, Some(plan::InspectorProp::Due), window, cx);
                    }))
                    .into_any_element(),
            ),
            None => None,
        };

        // How the task repeats, after its links.
        let repeat = row.repeat.as_ref().map(|text| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .gap(px(5.))
                .max_w(px(220.))
                .text_size(px(ui::TEXT_SM))
                .text_color(theme.ink_3)
                .child(meta_icon(icons::menu::REPEAT))
                .child(
                    div()
                        .id(SharedString::from(format!("repeat-{id}")))
                        .min_w_0()
                        .truncate()
                        // Longer in other languages: cut, whole in a tooltip.
                        .when(crate::i18n::current() != crate::i18n::Lang::En, |line| {
                            line.tooltip(crate::key_sheet::tooltip(text.clone(), &[]))
                        })
                        .child(text.clone()),
                )
        });

        let estimate = row.estimate.as_ref().map(|text| {
            meta_frame(
                format!("estimate-{id}"),
                trf!("Estimate, {text}", text = text),
                theme,
            )
            .child(probe("task-estimate", ix))
            .child(meta_icon(icons::menu::CLOCK))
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
                } if offset_days < 0 => trn!(
                    "{count}d before {time}",
                    "{count}d before {time}",
                    -offset_days,
                    time = format!("{hour:02}:{minute:02}")
                ),
                Reminder::OnDue {
                    offset_days,
                    hour,
                    minute,
                } => trn!(
                    "+{count}d {time}",
                    "+{count}d {time}",
                    offset_days,
                    time = format!("{hour:02}:{minute:02}")
                ),
                Reminder::At(at) => {
                    let local = crate::platform::local_time(at);
                    trcf!(
                        "date: day and time",
                        "{date} {time}",
                        date = dates::chip(local.day, today),
                        time = format!("{:02}:{:02}", local.hour, local.minute)
                    )
                }
            };
            let aria = match (row.reminded, rem) {
                (true, _) => trf!("Reminder, {time}, sent", time = label),
                (false, Reminder::OnDue { .. }) if row.repeat.is_some() => {
                    trf!("Reminder, {time}, repeats with task", time = label)
                }
                (false, Reminder::OnDue { .. }) => {
                    trf!("Reminder, {time}, follows due date", time = label)
                }
                (false, Reminder::At(_)) => trf!("Reminder, {time}", time = label),
            };
            meta_frame(format!("reminder-{id}"), aria, theme)
                .child(probe("task-reminder", ix))
                .child(icons::icon(
                    icons::menu::BELL,
                    ui::ICON_SM,
                    if row.reminded {
                        theme.ink_3
                    } else {
                        theme.accent_ink
                    },
                ))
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

        // The row's `...` plans the task in its details sheet; the row's
        // actions are its right-click menu.
        let menu_open = self.row_menu.is_some_and(|(task, _)| task == id);
        let more = (!read_only).then(|| {
            keys::tab_stop(
                div().id(SharedString::from(format!("task-more-{id}"))),
                Role::Button,
                trf!("Plan {title}", title = row.title),
                theme,
            )
            .tooltip(crate::key_sheet::tooltip(tr("Plan task"), &[]))
            .map(|more| {
                ui::icon_frame(
                    more,
                    ui::H,
                    if menu_open {
                        ui::Lit::Open
                    } else {
                        ui::Lit::Off
                    },
                    theme,
                )
            })
            // Drawn on every row so its probe stays, seen only while the
            // row is current.
            .when(!current && !menu_open, |more| more.opacity(0.))
            .child(crate::context_menu::menu_icon(
                icons::menu::MORE,
                theme.ink_3,
            ))
            .child(probe("task-more", ix))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| {
                cx.stop_propagation();
                page.inspect_task(id, None, window, cx);
            }))
        });

        // Beside the details sheet in a small window there is room for the
        // name alone; the sheet has the rest.
        let squeezed =
            self.inspector.is_some() && window.viewport_size().width < px(SQUEEZED_WINDOW);
        let restore_space = row.trashed_line.map(|space| {
            text_button(format!("restore-space-{id}"), tr("Restore the note"), theme)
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
            .gap(px(11.))
            .min_h(px(36.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(ui::R2))
            .when(selected, |row| row.bg(theme.accent_soft))
            .when(!selected, |row| row.hover(move |s| s.bg(hover)))
            .when(highlighted, |row| row.bg(theme.accent_soft_2))
            .on_hover(cx.listener(move |page, over: &bool, _, cx| page.hover(id, *over, cx)))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| {
                cx.stop_propagation();
                page.inspect_task(id, None, window, cx);
            }))
            .when(!read_only, |line| {
                line.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |page, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        page.row_menu = Some((id, event.position));
                        cx.notify();
                    }),
                )
            })
            // A key press under a still pointer must not end the hover.
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .child(probe("task-row", ix))
            .child(check)
            .child(title)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .children(restore_space)
                    .children(repeat)
                    .children(estimate)
                    .children(reminder),
            )
            .child(
                div()
                    .flex()
                    .flex_initial()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .max_w(px(300.))
                    .overflow_hidden()
                    .children(chips.into_iter().filter(|_| !squeezed)),
            )
            .children(due.filter(|_| !squeezed))
            .children(more)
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
        let name = trf!("{title}, repeat done {day}", title = row.title, day = day);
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
            .gap(px(11.))
            .min_h(px(36.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(ui::R2))
            .child(probe("completion-row", ix))
            .child(check)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(ui::TEXT_MD))
                    .truncate()
                    .line_through()
                    .text_color(theme.ink_3)
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(icons::icon(icons::menu::REPEAT, ui::ICON_SM, theme.ink_3))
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
            .gap(px(11.))
            .min_h(px(32.))
            .pl(px(8.))
            .pr(px(4.))
            .opacity(0.55)
            .role(Role::ListItem)
            .aria_label(trf!(
                "{title}, repeats {date}",
                title = row.title,
                date = dates::chip_in_sentence(row.day, today)
            ))
            .child(probe("task-faded", ix))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .child(icons::icon(icons::menu::REPEAT, ui::ICON_SM, theme.ink_3)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(ui::TEXT_MD))
                    .truncate()
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(dates::chip(row.day, today)),
            )
            .child(div().flex_none().w(px(ACTIONS_WIDTH)))
            .into_any_element()
    }

    /// The status line: a small note floating at the bottom-right of the
    /// page, above the board's scrollbar, so it never moves what is under it.
    /// Beside an open sheet it keeps to the list's side, so the sheet never
    /// covers its Undo.
    fn status(&self, board: bool, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let column = self.board_status();
        let text: SharedString =
            match (&self.deleted, &self.completed, &self.checked, &self.problem) {
                _ if column.is_some() => column.unwrap_or_default().into(),
                (Some(deleted), _, _, _) => {
                    trf!("Deleted \u{201c}{title}\u{201d}", title = deleted.title).into()
                }
                (None, Some(completed), _, _) => {
                    trf!("Completed \u{201c}{title}\u{201d}", title = completed.title).into()
                }
                (None, None, Some(checked), _) => match checked.next {
                    Some(next) => trf!(
                        "Done \u{201c}{title}\u{201d}. Next: {date}",
                        title = checked.title,
                        date = dates::short(next)
                    )
                    .into(),
                    None => trf!("Done \u{201c}{title}\u{201d}", title = checked.title).into(),
                },
                (None, None, None, Some(problem)) => problem.clone(),
                (None, None, None, None) => return None,
            };
        let undoable = self.deleted.is_some()
            || self.completed.is_some()
            || self.checked.is_some()
            || self.board.deleted.is_some();
        let sheet = match self.inspector.is_some() {
            true => SHEET_ROOM,
            false => 0.,
        };
        let card = div()
            .id("tasks-status")
            .cursor_pointer()
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .min_w_0()
            .max_w(px(480.))
            .h(px(38.))
            .pl(px(14.))
            .pr(px(6.))
            .rounded(px(ui::R_POP))
            .bg(theme.tip_bg)
            .text_color(theme.tip_ink)
            .shadow(theme.shadow(3))
            .text_size(px(ui::TEXT))
            .child(
                ui::says(div().id("tasks-status-text"), text.clone())
                    .min_w_0()
                    .truncate()
                    .child(text),
            )
            .when(undoable, |line| {
                line.child(
                    toast_button("tasks-undo", tr("Undo"), theme)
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
                    toast_button("tasks-problem", tr("Dismiss"), theme)
                        .cursor_pointer()
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.problem = None;
                            cx.notify();
                        })),
                )
            });
        // As wide as its words, not the page.
        Some(
            div()
                .absolute()
                .left(px(24.))
                .right(px(24. + sheet))
                .bottom(px(if board { 30. } else { 16. }))
                .flex()
                .justify_end()
                .child(card)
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
    .size(px(16.))
    .rounded(px(ui::R1))
    .border(px(1.5))
    .border_color(if done {
        motion::lerp_hsla(theme.ink_3, theme.accent, fill_alpha)
    } else {
        theme.ink_3
    })
    .when(!done, |check| {
        let accent = theme.accent;
        check.hover(move |s| s.border_color(accent))
    })
    .when_some(halo, |check, shadows| check.shadow(shadows))
    .when(done, |check| {
        check
            .bg(theme.accent.opacity(fill_alpha))
            .child(icons::drawn(
                icons::menu::CHECK,
                icons::Pen {
                    size: 11.,
                    weight: 2.6,
                    dash: None,
                },
                theme.on_accent.opacity(tick_alpha),
            ))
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
        .gap(px(5.))
        .px(px(4.))
        .rounded(px(ui::R1))
        .text_color(theme.ink_3)
}

fn text_button(id: String, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(SharedString::from(id)), Role::Button, label, theme)
        .relative()
        .flex_none()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(ui::R2))
        .text_size(px(ui::TEXT_SM))
        .font_weight(ui::MEDIUM)
        .text_color(theme.accent_ink)
        .hover(move |s| s.bg(hover))
        .child(label)
}

/// An action on the floating status line, which is a toast.
fn toast_button(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    ui::toast_action(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        theme,
    )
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
            heading: Some(trc("state", "Done").into()),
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
                _ if self.filter.is_some() => tr("No task matches the filter."),
                TasksView::Today => tr("Nothing is due today."),
                TasksView::Upcoming => tr("Nothing is due later."),
                TasksView::All => tr("No tasks yet. Add one above."),
            };
            div()
                .px(px(8.))
                .pt(px(12.))
                .pb(px(8.))
                .text_size(px(ui::TEXT))
                .text_color(theme.ink_3)
                .child(note)
        });
        let mut list: Vec<AnyElement> = vec![];
        // The list's child that holds the task to scroll to.
        let mut reveal = None;
        // A day's name, with its date beside it in faint type when the name
        // is a near one such as Today.
        let day_heading = |heading: &String, day: Option<Day>, first: bool| {
            let near = [tr("Today"), tr("Tomorrow"), tr("Yesterday")].contains(&heading.as_str());
            div()
                .flex()
                .items_baseline()
                .gap(px(6.))
                .px(px(8.))
                .pt(px(if first { 12. } else { 22. }))
                .pb(px(4.))
                .text_size(px(ui::TEXT_SM))
                .font_weight(ui::SEMIBOLD)
                .text_color(theme.ink_2)
                .child(heading.clone())
                .children(day.filter(|_| near).map(|day| {
                    div()
                        .font_weight(ui::MEDIUM)
                        .text_color(theme.ink_3)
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
            list.push(self.row(ix, row, today, &theme, window, cx));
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
                trf!("Done tasks, {count}", count = count),
                &theme,
            )
            .aria_expanded(open)
            .relative()
            .flex()
            .items_center()
            .gap(px(4.))
            .mt(px(22.))
            .mb(px(2.))
            .px(px(8.))
            .rounded(px(ui::R2))
            .hover(move |s| s.bg(hover))
            .child(probe("tasks-done", 0))
            .child(section_heading(trc("state", "Done"), count, &theme))
            .child(icons::icon(
                if open {
                    icons::menu::DOWN
                } else {
                    icons::menu::RIGHT
                },
                ui::ICON_SM,
                theme.ink_3,
            ))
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
                    done_rows.push(self.row(
                        first_done + tasks_shown,
                        row,
                        today,
                        &theme,
                        window,
                        cx,
                    ));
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
        let inspector = self.inspector_panel(today, &theme, window, cx);
        // The sheet slides over the list, which stays where it is.
        let pad_x = 32.;
        let row_menu = self
            .row_menu
            .map(|(id, at)| self.row_menu_element(id, at, &theme, cx));
        let filter_dialog = self.filter_dialog(&theme, window, cx);
        let open_heading = div()
            .mt(px(16.))
            .mb(px(2.))
            .px(px(8.))
            .child(section_heading(trc("state", "Open"), open_count, &theme));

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
                    // The list narrows beside the details panel, so it
                    // covers no row.
                    .when(self.inspector.is_some(), |main| main.pr(px(SHEET_ROOM)))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, window, cx| {
                        // A press beside the sheet closes it; the keys stay
                        // where the press put them, such as the add field.
                        if page.inspector.is_some() {
                            let typing = page.add.focus_handle(cx).is_focused(window);
                            if typing {
                                page.dismiss_inspector(cx);
                            } else {
                                page.close_inspector(window, cx);
                            }
                        }
                    }))
                    .child(self.header(view, None, &theme, window, cx))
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
                        .w_full()
                        .max_w(px(LIST_WIDTH + 2. * pad_x))
                        .self_center()
                        .overflow_y_scroll()
                        .px(px(pad_x))
                        // Room for the status line to float over.
                        .pb(px(72.))
                        .child(open_heading)
                        .children(empty)
                        .children(list)
                        .children(done_group)
                        .children(done_rows)
                        .children(self.auto.as_ref().map(|auto| auto.mark(&theme))),
                    )
                    .children(status),
            )
            .children(inspector)
            .children(row_menu)
            .children(filter_dialog)
            .into_any_element()
    }
}

/// The list's heading over its open or done tasks: its name at 12 px
/// semibold in the second ink, the count after it in the third.
fn section_heading(label: &'static str, count: usize, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .text_size(px(ui::TEXT_SM))
        .font_weight(ui::SEMIBOLD)
        .text_color(theme.ink_2)
        .child(label)
        .child(
            div()
                .font_weight(ui::MEDIUM)
                .text_color(theme.ink_3)
                .child(count.to_string()),
        )
}

impl TasksPage {
    /// The page's frame with its keys, shared by the list and the board.
    fn page_root(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        div()
            .key_context(CONTEXT)
            .id("tasks-page")
            .role(Role::Main)
            .aria_label(tr("Tasks"))
            .track_focus(&self.focus)
            .relative()
            .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                if page.inspector.is_some() {
                    page.dismiss_inspector(cx);
                }
            }))
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| {
                if page.auto.take().is_some() || page.row_menu.take().is_some() {
                    cx.notify();
                    return;
                }
                if page.board_dismiss(window, cx) {
                    return;
                }
                if page.shut_inspector_prop(window, cx) {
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
                // F2 renames the task where it is, as a double click does;
                // a sheet open on it closes first.
                if let Some(id) = page.selected.or(page.hovered) {
                    if page.inspector.is_some() {
                        page.dismiss_inspector(cx);
                    }
                    let board = page.library.read(cx).ui().tasks_board();
                    page.start_rename(id, board, window, cx);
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
        let (filters, board) = self.board_view(today, theme, window, cx);
        let status = self.status(true, theme, cx);
        let inspector = self.inspector_panel(today, theme, window, cx);
        let filter_dialog = self.filter_dialog(theme, window, cx);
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
                    // The list narrows beside the details panel, so it
                    // covers no row.
                    .when(self.inspector.is_some(), |main| main.pr(px(SHEET_ROOM)))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, window, cx| {
                        if page.inspector.is_some() {
                            page.close_inspector(window, cx);
                        }
                        if page.board.field.is_some() {
                            page.end_board_field(true, cx);
                        }
                    }))
                    .child(self.header(view, Some(filters), theme, window, cx))
                    .child(board)
                    .children(status),
            )
            .children(inspector)
            .children(filter_dialog)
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
