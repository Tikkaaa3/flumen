//! `Ctrl+/` and `F1`: the Keyboard shortcuts dialog, every shortcut in one
//! place. A filter field, the app-wide shortcuts in the design's order,
//! then the rest in groups, the group for where the keys were first. Each row's keys are read from the live keymap, the bindings of its
//! action in the key context where that action runs, so the sheet never
//! goes stale; a row whose action has no binding is left out. Keys the code
//! reads itself, such as `Enter` writing in a picked box, and text typed at
//! a line's start are written once here, in the same table.
//!
//! The same table names the palette's actions, and `tip` builds a
//! control's tooltip, "Bold · Ctrl+B", from the same bindings.

use crate::i18n::{tr, trc, tx};
use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyContext, Keymap,
    Keystroke, Role, ScrollHandle, SharedString, Subscription, Window, actions, div, prelude::*,
    px,
};

use crate::platform::{self, KeyBinding};
use crate::replay::{probe, probing};
use crate::text_field::{Cancelled, TextField};
use crate::theme::Theme;

actions!(key_sheet, [ToggleKeys, CloseKeys, SheetNext, SheetPrev]);

/// Around the sheet, where the arrows and `Tab` walk its rows.
const CONTEXT: &str = "KeySheet";
/// The app-wide shortcuts the dialog lists first, in the design's order:
/// each name, and the action and place whose keys it shows.
const APP_WIDE: &[(&str, ActionFn, Place)] = &[
    (
        tx("New scratch"),
        boxed::<crate::shell::NewScratch>,
        ANYWHERE,
    ),
    (tx("Notes bar"), boxed::<crate::shell::ShowNotes>, ANYWHERE),
    (tx("Focus"), go_focus, ANYWHERE),
    (tx("Tasks"), go_tasks, ANYWHERE),
    (
        tx("Settings"),
        boxed::<crate::shell::ToggleSettings>,
        ANYWHERE,
    ),
    (
        tx("Search notes and tasks"),
        boxed::<crate::search::ToggleSearch>,
        ANYWHERE,
    ),
    (
        tx("Commands"),
        boxed::<crate::palette::TogglePalette>,
        ANYWHERE,
    ),
    (
        tx("Split / Split off"),
        boxed::<crate::tabs::SplitPane>,
        ANYWHERE,
    ),
    (tx("Other pane"), boxed::<crate::tabs::OtherPane>, ANYWHERE),
    (tx("New tab"), boxed::<crate::tabs::NewTab>, ANYWHERE),
    (tx("Close tab"), boxed::<crate::tabs::CloseTab>, ANYWHERE),
    (tx("Reopen tab"), boxed::<crate::tabs::ReopenTab>, ANYWHERE),
    (tx("Cycle tabs"), boxed::<crate::tabs::NextTab>, ANYWHERE),
    (tx("Keyboard shortcuts"), boxed::<ToggleKeys>, ANYWHERE),
];

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        // The later binding is the one the palette and the tooltips show.
        KeyBinding::new("f1", ToggleKeys, None),
        KeyBinding::new("ctrl-/", ToggleKeys, None),
        KeyBinding::new("escape", CloseKeys, Some(CONTEXT)),
        KeyBinding::new("down", SheetNext, Some(CONTEXT)),
        KeyBinding::new("tab", SheetNext, Some(CONTEXT)),
        KeyBinding::new("up", SheetPrev, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SheetPrev, Some(CONTEXT)),
    ]);
}

/// A group of the sheet, in the sheet's order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    General,
    Notes,
    Page,
    Space,
    Table,
    Callout,
    Cards,
    Tasks,
    Typing,
    Vim,
}

impl Group {
    pub const ALL: [Group; 10] = [
        Group::General,
        Group::Notes,
        Group::Page,
        Group::Space,
        Group::Table,
        Group::Callout,
        Group::Cards,
        Group::Tasks,
        Group::Typing,
        Group::Vim,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::General => tr("General"),
            Group::Notes => tr("Notes and tabs"),
            Group::Page => tr("Page"),
            Group::Space => tr("Note space"),
            Group::Table => tr("Table"),
            Group::Callout => tr("Callout"),
            Group::Cards => tr("Cards and study"),
            Group::Tasks => tr("Tasks"),
            Group::Typing => tr("Typing"),
            Group::Vim => tr("Vim mode"),
        }
    }
}

/// An action, made fresh for each look-up.
pub type ActionFn = fn() -> Box<dyn Action>;

/// The key contexts from the window's root down to where an action runs,
/// as `KeyContext::parse` reads each.
pub type Place = &'static [&'static str];

/// Anywhere in the main window.
pub const ANYWHERE: Place = &["Window"];
/// A popup menu or a list, outside a text field.
pub const MENU: Place = &["Window", "Items"];
/// The search, while it is open.
pub const SEARCH: Place = &["Window", "Search"];
/// A row of the notes bar's tree.
pub const NOTES_ROW: Place = &["Window", "SpaceControls NotesBar", "NotesTreeRow"];
/// A filter chip of the notes bar.
pub const TAG_CHIP: Place = &["Window", "SpaceControls", "FilterChip"];
/// The note's details line.
pub const DETAILS_LINE: Place = &["Window", "NoteDetails", "NoteDetailsLine"];
/// A note's text, with the caret in it.
pub const PAGE: Place = &["Window", "Editor"];
/// The draw row.
pub const DRAWING: Place = &["Window", "Editor DrawRow"];
/// A note space with nothing to type into.
pub const SPACE: Place = &["Window", "Editor NoCaret SpaceKeys ToolKeys"];
/// A note space with one box picked.
pub const PICKED_BOX: Place = &["Window", "Editor NoCaret BoxPicked SpaceKeys ToolKeys"];
/// A note space with a connection picked.
pub const PICKED_LINE: Place = &["Window", "Editor NoCaret LinePicked SpaceKeys"];
/// `Ctrl+L` aiming a line from a picked box.
pub const AIMING: Place = &["Window", "Editor NoCaret Aiming"];
/// A PDF note's pane.
pub const PDF: Place = &["Window", "PdfView"];
/// A study session.
pub const REVIEW: Place = &["Window", "Review"];
/// The Tasks page, its due chips, and its board's cards.
pub const TASKS: Place = &["Window", "Tasks"];
pub const DUE_CHIP: Place = &["Window", "Tasks", "DueChip"];
pub const BOARD_CARD: Place = &["Window", "Tasks", "BoardCard"];

/// What ends a text shortcut typed at a line's start.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Then {
    Space,
    Enter,
    /// The last character typed does it.
    Nothing,
}

/// One way the keys do something.
#[derive(Clone, Copy)]
pub enum Way {
    /// An action's bindings in `Place`, read from the live keymap.
    Bound(ActionFn, Place),
    /// Keys the code reads itself, not through an action, as GPUI names
    /// them: `enter`, `shift-right`.
    Keys(&'static [&'static str]),
    /// A key held down, as `Space` for the hand.
    Hold(&'static str),
    /// Text typed at a line's start, each one way, then what ends it.
    Typed(&'static [&'static str], Then),
}

/// Whether and when the palette offers a row's action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Offer {
    No,
    /// While the action is available where the keys are.
    Here,
    /// Wherever the keys are; the app takes it.
    Always,
}

/// A row of the sheet, and the palette's name for its action.
#[derive(Clone, Copy)]
pub struct Row {
    pub group: Group,
    pub name: &'static str,
    pub way: Way,
    /// What the palette runs, for a row whose keys are no binding of its own.
    run: Option<ActionFn>,
    pub offer: Offer,
}

impl Row {
    /// The action the row runs, if any.
    pub fn action(&self) -> Option<ActionFn> {
        match self.way {
            Way::Bound(action, _) => Some(action),
            _ => self.run,
        }
    }

    const fn offered(mut self, offer: Offer) -> Row {
        self.offer = offer;
        self
    }

    const fn runs(mut self, run: ActionFn) -> Row {
        self.run = Some(run);
        self
    }
}

const fn row(group: Group, name: &'static str, way: Way) -> Row {
    Row {
        group,
        name,
        way,
        run: None,
        offer: Offer::No,
    }
}

const fn bound(group: Group, name: &'static str, action: ActionFn, place: Place) -> Row {
    row(group, name, Way::Bound(action, place))
}

/// A unit action, as a table names one.
pub fn boxed<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

pub fn go_focus() -> Box<dyn Action> {
    Box::new(crate::shell::Navigate(flumen_model::Page::Focus))
}

pub fn go_tasks() -> Box<dyn Action> {
    Box::new(crate::shell::Navigate(flumen_model::Page::Tasks))
}

fn study_due() -> Box<dyn Action> {
    Box::new(crate::shell::StudyDue)
}

/// The keys that resize a picked box or image, which its handles' tooltip
/// names.
pub const RESIZE: &[Way] = &[
    Way::Bound(widen, PICKED_BOX),
    Way::Bound(narrow, PICKED_BOX),
];

fn widen() -> Box<dyn Action> {
    Box::new(crate::editor::Resize(crate::editor::RESIZE_STEP))
}

fn narrow() -> Box<dyn Action> {
    Box::new(crate::editor::Resize(-crate::editor::RESIZE_STEP))
}

fn widen_far() -> Box<dyn Action> {
    Box::new(crate::editor::Resize(crate::editor::RESIZE_FAR))
}

fn narrow_far() -> Box<dyn Action> {
    Box::new(crate::editor::Resize(-crate::editor::RESIZE_FAR))
}

fn lower() -> Box<dyn Action> {
    Box::new(crate::editor::MoveImage(true))
}

fn higher() -> Box<dyn Action> {
    Box::new(crate::editor::MoveImage(false))
}

fn quick(tool: crate::editor::DrawTool) -> Box<dyn Action> {
    Box::new(crate::editor::QuickTool(tool))
}

fn quick_rectangle() -> Box<dyn Action> {
    quick(crate::editor::DrawTool::Rectangle)
}

fn quick_diamond() -> Box<dyn Action> {
    quick(crate::editor::DrawTool::Diamond)
}

fn quick_ellipse() -> Box<dyn Action> {
    quick(crate::editor::DrawTool::Ellipse)
}

fn quick_line() -> Box<dyn Action> {
    quick(crate::editor::DrawTool::Line)
}

fn quick_arrow() -> Box<dyn Action> {
    quick(crate::editor::DrawTool::Arrow)
}

// The ways the keys do something that are no action's binding, each written
// once, for the sheet and the tooltips.

/// `Enter` or `Space` presses the control with the keys.
pub const PRESS: Way = Way::Keys(&["enter", "space"]);
/// `Esc` closes a menu, a popup, or a panel.
pub const CLOSE: Way = Way::Keys(&["escape"]);
/// `Shift+F10` or the Menu key opens the menu of what has the keys.
pub const MENU_KEY: Way = Way::Keys(&["shift-f10"]);
/// `Enter` writes in a picked box, and opens what a picked card shows.
pub const ENTER: Way = Way::Keys(&["enter"]);
/// `Delete` removes the pick.
pub const DELETE: Way = Way::Keys(&["delete"]);
/// The arrows move the pick, or pan the view with nothing picked.
pub const ARROWS: Way = Way::Keys(&["left", "right", "up", "down"]);
/// With `Shift`, five times as far.
pub const SHIFT_ARROWS: Way = Way::Keys(&["shift-left", "shift-right", "shift-up", "shift-down"]);
/// `Esc` while writing in a box leaves the box picked.
pub const STOP_WRITING: Way = Way::Keys(&["escape"]);
/// The hand pans while `Space` is held.
pub const HOLD_SPACE: Way = Way::Hold("space");
/// A card's answer, on its band or in a study session.
pub const SHOW_ANSWER: Way = Way::Keys(&["space"]);
pub const AGAIN: Way = Way::Keys(&["1"]);
pub const HARD: Way = Way::Keys(&["2"]);
pub const GOOD: Way = Way::Keys(&["3"]);
pub const EASY: Way = Way::Keys(&["4"]);
/// `Space` on a task's row checks it.
pub const CHECK_TASK: Way = Way::Keys(&["space"]);

// Text typed at a line's start, from `edit.rs`'s prefix shortcuts, its
// `---` and `|a|b|` on Enter, its `==` and `~~` pairs, and `[[`.
pub const TYPE_HEADING: Way = Way::Typed(&["#", "##", "###"], Then::Space);
pub const TYPE_BULLETS: Way = Way::Typed(&["-"], Then::Space);
pub const TYPE_NUMBERS: Way = Way::Typed(&["1."], Then::Space);
pub const TYPE_CHECK: Way = Way::Typed(&["[]", "[ ]"], Then::Space);
pub const TYPE_QUOTE: Way = Way::Typed(&[">"], Then::Space);
pub const TYPE_CALLOUT: Way = Way::Typed(&["!!", "> [!note]"], Then::Space);
pub const TYPE_FOLDED: Way = Way::Typed(&["> [!note]-"], Then::Space);
pub const TYPE_CARD: Way = Way::Typed(&["??"], Then::Space);
pub const TYPE_CODE: Way = Way::Typed(&["```"], Then::Nothing);
pub const TYPE_DIVIDER: Way = Way::Typed(&["---"], Then::Enter);
pub const TYPE_TABLE: Way = Way::Typed(&["|a|b|"], Then::Enter);
pub const TYPE_HIGHLIGHT: Way = Way::Typed(&["==text=="], Then::Nothing);
pub const TYPE_STRIKE: Way = Way::Typed(&["~~text~~"], Then::Nothing);
pub const TYPE_NOTE_LINK: Way = Way::Typed(&["[["], Then::Nothing);
pub const TYPE_WEB_LINK: Way = Way::Typed(&["example.com"], Then::Space);
/// `>` first in the finder lists the commands, as `Ctrl+P` opens it.
pub const TYPE_COMMANDS: Way = Way::Typed(&[">"], Then::Nothing);
/// `Backspace` on the bare `>` lists the notes again.
pub const BACK_TO_NOTES: Way = Way::Keys(&["backspace"]);

// Vim mode's keys past its motions and operators, which Vim's own help
// lists; the editor's Vim reads them itself, with the setting on.
pub const VIM_HALF_DOWN: Way = Way::Keys(&["ctrl-d"]);
pub const VIM_HALF_UP: Way = Way::Keys(&["ctrl-u"]);
pub const VIM_SCREEN_DOWN: Way = Way::Keys(&["ctrl-f"]);
pub const VIM_SCREEN_UP: Way = Way::Keys(&["ctrl-b"]);
pub const VIM_BLOCK: Way = Way::Keys(&["ctrl-v"]);
pub const VIM_WORD_BACK: Way = Way::Keys(&["ctrl-w"]);
pub const VIM_SCREEN_LINES: Way = Way::Typed(&["H", "M", "L"], Then::Nothing);
pub const VIM_REGISTER: Way = Way::Typed(&["\"a", "\"0", "\"+"], Then::Nothing);
pub const VIM_RECORD: Way = Way::Typed(&["qa", "q"], Then::Nothing);
pub const VIM_PLAY: Way = Way::Typed(&["@a", "@@"], Then::Nothing);
pub const VIM_MARK: Way = Way::Typed(&["ma"], Then::Nothing);
pub const VIM_TO_MARK: Way = Way::Typed(&["`a", "'a"], Then::Nothing);
pub const VIM_SEARCH: Way = Way::Typed(&["/", "?"], Then::Nothing);
pub const VIM_GO_TO_LINE: Way = Way::Typed(&[":12"], Then::Enter);
pub const VIM_SUBSTITUTE: Way = Way::Typed(&[":s/a/b/g", ":%s/a/b/g"], Then::Enter);
pub const VIM_CLOSE: Way = Way::Typed(&[":q"], Then::Enter);

use crate::editor as e;
use Group::*;
use Offer::{Always, Here};

/// Every row, in its group's order. The palette lists the offered ones in
/// this order, after the note's own.
pub const ROWS: &[Row] = &[
    bound(
        General,
        tx("Keyboard shortcuts"),
        boxed::<ToggleKeys>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("Command palette"),
        boxed::<crate::palette::TogglePalette>,
        ANYWHERE,
    ),
    row(General, tx("Commands in the finder"), TYPE_COMMANDS),
    row(
        General,
        tx("Back to the notes from the commands"),
        BACK_TO_NOTES,
    ),
    bound(
        General,
        tx("Search notes"),
        boxed::<crate::search::ToggleSearch>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("Browse files from the search"),
        boxed::<crate::search::SearchBrowse>,
        SEARCH,
    ),
    bound(
        General,
        tx("New scratch note"),
        boxed::<crate::shell::NewScratch>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("New note page"),
        boxed::<crate::palette::NewNotePage>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("New note space"),
        boxed::<crate::palette::NewNoteSpace>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("Open a file\u{2026}"),
        boxed::<crate::palette::OpenAFile>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("Open a folder\u{2026}"),
        boxed::<crate::palette::OpenAFolder>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("Show notes"),
        boxed::<crate::shell::ShowNotes>,
        ANYWHERE,
    )
    .offered(Always),
    bound(General, tx("Go to Focus"), go_focus, ANYWHERE).offered(Always),
    bound(General, tx("Go to Tasks"), go_tasks, ANYWHERE).offered(Always),
    bound(
        General,
        tx("Settings"),
        boxed::<crate::shell::ToggleSettings>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        tx("Next control"),
        boxed::<crate::keys::FocusNext>,
        ANYWHERE,
    ),
    bound(
        General,
        tx("Previous control"),
        boxed::<crate::keys::FocusPrev>,
        ANYWHERE,
    ),
    bound(
        General,
        tx("Next item in a menu"),
        boxed::<crate::keys::FocusNext>,
        MENU,
    ),
    bound(
        General,
        tx("Previous item in a menu"),
        boxed::<crate::keys::FocusPrev>,
        MENU,
    ),
    row(General, tx("Press the focused control"), PRESS),
    row(General, tx("Open the focused item\u{2019}s menu"), MENU_KEY),
    row(General, tx("Close a menu, a popup, or a panel"), CLOSE),
    bound(Notes, tx("New tab"), boxed::<crate::tabs::NewTab>, ANYWHERE).offered(Always),
    bound(
        Notes,
        tx("Close tab"),
        boxed::<crate::tabs::CloseTab>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        tx("Reopen closed tab"),
        boxed::<crate::tabs::ReopenTab>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        tx("Next tab"),
        boxed::<crate::tabs::NextTab>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        tx("Previous tab"),
        boxed::<crate::tabs::PrevTab>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        tx("Move tab left"),
        boxed::<crate::tabs::MoveTabLeft>,
        ANYWHERE,
    ),
    bound(
        Notes,
        tx("Move tab right"),
        boxed::<crate::tabs::MoveTabRight>,
        ANYWHERE,
    ),
    bound(
        Notes,
        tx("Split"),
        boxed::<crate::tabs::SplitPane>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        tx("Other pane"),
        boxed::<crate::tabs::OtherPane>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        tx("Rename note"),
        boxed::<crate::spaces::RenameNote>,
        ANYWHERE,
    ),
    bound(
        Notes,
        tx("Note details"),
        boxed::<crate::spaces::ShowDetails>,
        DETAILS_LINE,
    ),
    bound(
        Notes,
        tx("Pick a note in the bar"),
        boxed::<crate::spaces::TogglePick>,
        NOTES_ROW,
    ),
    bound(
        Notes,
        tx("Move the picked notes to the Trash"),
        boxed::<crate::spaces::TrashPicked>,
        NOTES_ROW,
    ),
    bound(
        Notes,
        tx("Rename a tag"),
        boxed::<crate::spaces::RenameTag>,
        TAG_CHIP,
    ),
    bound(
        Notes,
        tx("Delete a tag"),
        boxed::<crate::spaces::DeleteTag>,
        TAG_CHIP,
    ),
    bound(Page, tx("Find in note"), boxed::<e::FindInNote>, PAGE).offered(Here),
    bound(Page, tx("Find next"), boxed::<e::FindNext>, PAGE),
    bound(Page, tx("Find previous"), boxed::<e::FindPrev>, PAGE),
    bound(
        Page,
        tx("Go to page"),
        boxed::<crate::pdf::view::PdfGoToPage>,
        PDF,
    ),
    bound(Page, tx("Bold"), boxed::<e::Bold>, PAGE).offered(Here),
    bound(Page, tx("Italic"), boxed::<e::Italic>, PAGE).offered(Here),
    bound(Page, tx("Highlight"), boxed::<e::HighlightText>, PAGE).offered(Here),
    bound(Page, tx("Strikethrough"), boxed::<e::StrikeText>, PAGE).offered(Here),
    bound(Page, tx("Inline code"), boxed::<e::InlineCode>, PAGE),
    bound(Page, tx("Link\u{2026}"), boxed::<e::EditLink>, PAGE).offered(Here),
    bound(Page, tx("Copy code block"), boxed::<e::CopyCodeBlock>, PAGE).offered(Here),
    bound(
        Page,
        tx("Check or uncheck a line"),
        boxed::<e::ToggleDone>,
        PAGE,
    ),
    bound(
        Page,
        tx("Track a checklist line"),
        boxed::<e::TrackLine>,
        PAGE,
    ),
    bound(Page, tx("Move a line in"), boxed::<e::Indent>, PAGE),
    bound(Page, tx("Move a line out"), boxed::<e::Outdent>, PAGE),
    bound(Page, tx("Menu at the caret"), boxed::<e::LineMenu>, PAGE),
    bound(Page, tx("Undo"), boxed::<e::Undo>, PAGE).offered(Here),
    bound(Page, tx("Redo"), boxed::<e::Redo>, PAGE).offered(Here),
    bound(Page, tx("Cut"), boxed::<e::Cut>, PAGE),
    bound(Page, tx("Copy"), boxed::<e::Copy>, PAGE),
    bound(Page, tx("Paste"), boxed::<e::Paste>, PAGE),
    bound(Page, tx("Select all"), boxed::<e::SelectAll>, PAGE),
    bound(
        Page,
        tx("Start of the note"),
        boxed::<e::DocumentStart>,
        PAGE,
    ),
    bound(Page, tx("End of the note"), boxed::<e::DocumentEnd>, PAGE),
    bound(Page, tx("Zoom in"), boxed::<e::ZoomIn>, PAGE),
    bound(Page, tx("Zoom out"), boxed::<e::ZoomOut>, PAGE),
    bound(Page, tx("Actual size"), boxed::<e::ZoomReset>, PAGE),
    bound(Page, tx("Widen the picked image or box"), widen, PAGE),
    bound(Page, tx("Narrow the picked image or box"), narrow, PAGE),
    bound(Page, tx("Widen it far"), widen_far, PAGE),
    bound(Page, tx("Narrow it far"), narrow_far, PAGE),
    bound(Page, tx("Move the picked image down"), lower, PAGE),
    bound(Page, tx("Move the picked image up"), higher, PAGE),
    bound(Page, tx("Copy style"), boxed::<e::CopyStyle>, PAGE),
    bound(Page, tx("Paste style"), boxed::<e::PasteStyle>, PAGE),
    bound(Page, tx("Draw"), boxed::<e::ToggleDraw>, PAGE).offered(Here),
    bound(
        Page,
        tx("Done with the draw or text row"),
        boxed::<e::LeaveDraw>,
        PAGE,
    ),
    bound(Page, tx("Pen"), boxed::<e::SelectPen>, DRAWING),
    bound(
        Page,
        tx("Highlighter"),
        boxed::<e::SelectHighlighter>,
        DRAWING,
    ),
    bound(Page, tx("Eraser"), boxed::<e::SelectEraser>, DRAWING),
    bound(
        Page,
        tx("Stroke eraser"),
        boxed::<e::SelectStrokeEraser>,
        DRAWING,
    ),
    bound(Page, tx("Lasso"), boxed::<e::SelectLasso>, DRAWING),
    bound(Page, tx("Rectangle"), boxed::<e::SelectRectangle>, DRAWING),
    bound(Page, tx("Diamond"), boxed::<e::SelectDiamond>, DRAWING),
    bound(Page, tx("Ellipse"), boxed::<e::SelectEllipse>, DRAWING),
    bound(Page, tx("Line"), boxed::<e::SelectLine>, DRAWING),
    bound(Page, tx("Arrow"), boxed::<e::SelectArrow>, DRAWING),
    bound(
        Page,
        tx("Keep the tool after drawing"),
        boxed::<e::KeepTool>,
        DRAWING,
    ),
    bound(Space, tx("Fit"), boxed::<e::FitAll>, SPACE).offered(Here),
    bound(Space, tx("Zoom to it"), boxed::<e::ZoomToPick>, SPACE).offered(Here),
    row(Space, tx("Write"), ENTER)
        .runs(boxed::<e::WritePick>)
        .offered(Here),
    row(Space, tx("Open"), ENTER)
        .runs(boxed::<e::OpenPick>)
        .offered(Here),
    bound(
        Space,
        tx("Note card\u{2026}"),
        boxed::<e::NoteCardPick>,
        SPACE,
    )
    .offered(Here),
    bound(
        Space,
        tx("Link card\u{2026}"),
        boxed::<e::LinkCardForm>,
        SPACE,
    )
    .offered(Here),
    row(Space, tx("Delete"), DELETE)
        .runs(boxed::<e::DeletePick>)
        .offered(Here),
    row(Space, tx("Stop writing, keep the box picked"), STOP_WRITING),
    row(Space, tx("Move the pick, or pan the view"), ARROWS),
    row(Space, tx("Move or pan far"), SHIFT_ARROWS),
    row(Space, tx("Pan with the hand"), HOLD_SPACE),
    bound(Space, tx("Next box"), boxed::<e::PickNext>, SPACE),
    bound(Space, tx("Previous box"), boxed::<e::PickPrev>, SPACE),
    bound(
        Space,
        tx("Draw a line from the pick"),
        boxed::<e::ConnectPick>,
        SPACE,
    ),
    bound(
        Space,
        tx("New box joined to it"),
        boxed::<e::AimNewBox>,
        AIMING,
    ),
    bound(
        Space,
        tx("New flashcard joined to it"),
        boxed::<e::AimNewCard>,
        AIMING,
    ),
    bound(Space, tx("Line colour"), boxed::<e::StepTint>, PICKED_LINE),
    bound(Space, tx("Line ends"), boxed::<e::StepHeads>, PICKED_LINE),
    bound(Space, tx("Box border"), boxed::<e::StepBorder>, PICKED_BOX),
    bound(Space, tx("Taller box"), lower, SPACE),
    bound(Space, tx("Shorter box"), higher, SPACE),
    bound(Space, tx("Bring forward"), boxed::<e::BringForward>, SPACE),
    bound(Space, tx("Send back"), boxed::<e::SendBack>, SPACE),
    bound(Space, tx("Bring to front"), boxed::<e::BringToFront>, SPACE),
    bound(Space, tx("Send to back"), boxed::<e::SendToBack>, SPACE),
    bound(Space, tx("Group"), boxed::<e::GroupPick>, SPACE),
    bound(Space, tx("Ungroup"), boxed::<e::UngroupPick>, SPACE),
    bound(Space, tx("Lock"), boxed::<e::LockPick>, SPACE),
    bound(Space, tx("Dot grid"), boxed::<e::ToggleGrid>, SPACE),
    bound(Space, tx("Rectangle"), quick_rectangle, SPACE),
    bound(Space, tx("Diamond"), quick_diamond, SPACE),
    bound(Space, tx("Ellipse"), quick_ellipse, SPACE),
    bound(Space, tx("Line"), quick_line, SPACE),
    bound(Space, tx("Arrow"), quick_arrow, SPACE),
    bound(Table, tx("Next cell"), boxed::<e::Indent>, PAGE),
    bound(Table, tx("Previous cell"), boxed::<e::Outdent>, PAGE),
    bound(Table, tx("Table menu"), boxed::<e::LineMenu>, PAGE),
    bound(
        Table,
        tx("Insert table row above"),
        boxed::<e::InsertRowAbove>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Insert table row below"),
        boxed::<e::InsertRowBelow>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Insert table column left"),
        boxed::<e::InsertColumnLeft>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Insert table column right"),
        boxed::<e::InsertColumnRight>,
        PAGE,
    )
    .offered(Here),
    // Before the row and the column, so its whole name picks it first.
    bound(Table, tx("Delete table"), boxed::<e::DeleteTable>, PAGE).offered(Here),
    bound(
        Table,
        tx("Delete table row"),
        boxed::<e::DeleteTableRow>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Delete table column"),
        boxed::<e::DeleteTableColumn>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Step table column alignment"),
        boxed::<e::StepColumnAlign>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Table header row"),
        boxed::<e::ToggleHeaderRow>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Move table column left"),
        boxed::<e::MoveColumnLeft>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        tx("Move table column right"),
        boxed::<e::MoveColumnRight>,
        PAGE,
    )
    .offered(Here),
    bound(Table, tx("Move table row up"), boxed::<e::MoveRowUp>, PAGE).offered(Here),
    bound(
        Table,
        tx("Move table row down"),
        boxed::<e::MoveRowDown>,
        PAGE,
    )
    .offered(Here),
    bound(Callout, tx("Callout menu"), boxed::<e::LineMenu>, PAGE),
    bound(Cards, tx("Make a cloze"), boxed::<e::MakeCloze>, PAGE),
    bound(Cards, tx("Study due cards"), study_due, ANYWHERE).offered(Always),
    row(Cards, tx("Show the answer"), SHOW_ANSWER),
    row(Cards, tx("Again"), AGAIN),
    row(Cards, tx("Hard"), HARD),
    row(Cards, tx("Good"), GOOD),
    row(Cards, tx("Easy"), EASY),
    bound(
        Cards,
        tx("Undo the last grade"),
        boxed::<crate::spaces::UndoGrade>,
        REVIEW,
    ),
    bound(
        Cards,
        tx("Close the session"),
        boxed::<crate::spaces::CloseReview>,
        REVIEW,
    ),
    row(Tasks, tx("Check a task"), CHECK_TASK),
    bound(
        Tasks,
        tx("Rename the task"),
        boxed::<crate::tasks::RenameSelected>,
        TASKS,
    ),
    bound(
        Tasks,
        tx("Close the open menu"),
        boxed::<crate::tasks::Dismiss>,
        TASKS,
    ),
    bound(
        Tasks,
        tx("Clear the due date"),
        boxed::<crate::tasks::ClearDue>,
        DUE_CHIP,
    ),
    bound(
        Tasks,
        tx("Move the card left"),
        boxed::<crate::tasks::CardLeft>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        tx("Move the card right"),
        boxed::<crate::tasks::CardRight>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        tx("Move the card up"),
        boxed::<crate::tasks::CardUp>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        tx("Move the card down"),
        boxed::<crate::tasks::CardDown>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        tx("Delete the card"),
        boxed::<crate::tasks::DeleteCard>,
        BOARD_CARD,
    ),
    row(Typing, tx("Heading"), TYPE_HEADING),
    row(Typing, tx("Bulleted list"), TYPE_BULLETS),
    row(Typing, tx("Numbered list"), TYPE_NUMBERS),
    row(Typing, tx("Checklist line"), TYPE_CHECK),
    row(Typing, tx("Quote"), TYPE_QUOTE),
    row(Typing, tx("Callout"), TYPE_CALLOUT),
    row(Typing, tx("Folded callout"), TYPE_FOLDED),
    row(Typing, tx("Flashcard"), TYPE_CARD),
    row(Typing, tx("Code block"), TYPE_CODE),
    row(Typing, tx("Divider"), TYPE_DIVIDER),
    row(Typing, tx("Table"), TYPE_TABLE),
    row(Typing, tx("Highlight"), TYPE_HIGHLIGHT),
    row(Typing, tx("Strikethrough"), TYPE_STRIKE),
    row(Typing, tx("Link to a note"), TYPE_NOTE_LINK),
    row(Typing, tx("Web link"), TYPE_WEB_LINK),
    row(Vim, tx("Half a screen down"), VIM_HALF_DOWN),
    row(Vim, tx("Half a screen up"), VIM_HALF_UP),
    row(Vim, tx("A screen down"), VIM_SCREEN_DOWN),
    row(Vim, tx("A screen up"), VIM_SCREEN_UP),
    row(
        Vim,
        tx("Top, middle, or bottom of the screen"),
        VIM_SCREEN_LINES,
    ),
    row(Vim, tx("Visual block"), VIM_BLOCK),
    row(
        Vim,
        tx("Delete the word before the caret in Insert"),
        VIM_WORD_BACK,
    ),
    row(
        Vim,
        tx("Name a register for the next yank or put"),
        VIM_REGISTER,
    ),
    row(Vim, tx("Record a macro, and stop"), VIM_RECORD),
    row(Vim, tx("Play a macro, or the last one again"), VIM_PLAY),
    row(Vim, tx("Set a mark"), VIM_MARK),
    row(Vim, tx("Go to a mark or its line"), VIM_TO_MARK),
    row(
        Vim,
        tx("Search with a pattern, forward or back"),
        VIM_SEARCH,
    ),
    row(Vim, tx("Go to a line"), VIM_GO_TO_LINE),
    row(
        Vim,
        tx("Replace on the line, or on every line"),
        VIM_SUBSTITUTE,
    ),
    row(Vim, tx("Close the tab"), VIM_CLOSE),
];

// ---- Keys as text and caps ----------------------------------------------

/// One key as the menus and the caps write it.
fn key_name(key: &str) -> String {
    if let Some(sign) = platform::key_sign(key) {
        return sign.to_owned();
    }
    match key {
        "pageup" => "PgUp".to_owned(),
        "pagedown" => "PgDn".to_owned(),
        "escape" => "Esc".to_owned(),
        other if other.chars().count() == 1 => other.to_uppercase(),
        other => {
            let mut chars = other.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

/// A keystroke's caps: its modifiers, then its key.
fn caps_of(keystroke: &Keystroke) -> Vec<String> {
    let Keystroke { modifiers, key, .. } = keystroke;
    let held = [
        modifiers.control,
        modifiers.alt,
        modifiers.shift,
        modifiers.platform,
    ];
    let mut caps: Vec<String> = (held.into_iter().zip(platform::MODIFIER_KEYS))
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_owned())
        .collect();
    caps.push(key_name(key));
    caps
}

/// Caps as one shortcut, as `Ctrl+Shift+H`.
fn joined(caps: &[String]) -> String {
    caps.join(platform::KEY_JOINT)
}

/// A binding's caps, its keystrokes one after another.
fn binding_caps(binding: &gpui::KeyBinding) -> Vec<String> {
    binding
        .keystrokes()
        .iter()
        .flat_map(|keystroke| caps_of(keystroke.inner()))
        .collect()
}

/// A key binding as the menus write one, as `Ctrl+Shift+H`.
pub fn keys_text(binding: &gpui::KeyBinding) -> String {
    binding
        .keystrokes()
        .iter()
        .map(|keystroke| joined(&caps_of(keystroke.inner())))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Keys as GPUI names them, `shift-f10`, as the menus write them.
fn named_keys(keys: &'static str) -> Option<Vec<String>> {
    Keystroke::parse(platform::read_keys(keys))
        .ok()
        .map(|keystroke| caps_of(&keystroke))
}

/// Keys bound beside an action's own that would only repeat them.
fn repeats(binding: &gpui::KeyBinding) -> bool {
    let mut keystrokes = binding.keystrokes().iter();
    keystrokes.any(|keystroke| platform::repeats(keystroke.inner()))
}

fn stack(place: Place) -> Vec<KeyContext> {
    place
        .iter()
        .map(|context| KeyContext::parse(context).unwrap_or_default())
        .collect()
}

/// The bindings that run `action` in `place`, the one that wins first. One
/// that another binding of the same keys takes over there is left out, and
/// so is a second form of the same keys.
pub fn bindings_in(keymap: &Keymap, action: &dyn Action, place: Place) -> Vec<gpui::KeyBinding> {
    let stack = stack(place);
    let mut out: Vec<gpui::KeyBinding> = vec![];
    for binding in keymap.bindings_for_action(action).rev() {
        let here = binding
            .predicate()
            .is_none_or(|predicate| predicate.depth_of(&stack).is_some());
        let (found, _) = keymap.bindings_for_input(binding.keystrokes(), &stack);
        let wins = found
            .first()
            .is_some_and(|winner| winner.action().partial_eq(binding.action()));
        let again = out.iter().any(|kept| keys_text(kept) == keys_text(binding));
        if here && wins && !again && !repeats(binding) {
            out.push(binding.clone());
        }
    }
    out
}

/// A list as a sentence ends one: `a`, `a or b`, `a, b or c`.
fn or_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => trf!(
            "{list} or {last}",
            list = rest.join(trc("list separator", ", ")),
            last = last
        ),
    }
}

/// How a way reads in a tooltip or to a screen reader, or `None` for an
/// action with no binding there.
pub fn way_text(keymap: &Keymap, way: Way) -> Option<String> {
    match way {
        Way::Bound(action, place) => {
            let keys: Vec<String> = bindings_in(keymap, &*action(), place)
                .iter()
                .map(keys_text)
                .collect();
            (!keys.is_empty()).then(|| or_list(&keys))
        }
        Way::Keys(keys) => {
            let keys: Vec<String> = keys
                .iter()
                .filter_map(|keys| named_keys(keys).map(|caps| joined(&caps)))
                .collect();
            (!keys.is_empty()).then(|| or_list(&keys))
        }
        Way::Hold(key) => named_keys(key).map(|caps| trf!("hold {keys}", keys = joined(&caps))),
        Way::Typed(marks, then) => {
            let marks: Vec<String> = marks.iter().map(|mark| (*mark).to_owned()).collect();
            let marks = or_list(&marks);
            Some(match then {
                Then::Space => trf!("type {marks} and a space", marks = marks),
                Then::Enter => trf!("type {marks} then Enter", marks = marks),
                Then::Nothing => trf!("type {marks}", marks = marks),
            })
        }
    }
}

/// A control's tooltip, its name and each way the keys do what it does, as
/// "Bold · Ctrl+B". A control with no key keeps its plain name.
pub fn tip_text(keymap: &Keymap, name: &str, ways: &[Way]) -> String {
    let ways: Vec<String> = ways
        .iter()
        .filter_map(|way| way_text(keymap, *way))
        .collect();
    let name = tr(name);
    match ways.is_empty() {
        true => name.to_owned(),
        false => trf!(
            "{name} \u{b7} {keys}",
            name = name,
            keys = ways.join(tr(", or "))
        ),
    }
}

/// `tip_text` from the app's live keymap.
pub fn tip(name: &str, ways: &[Way], cx: &App) -> SharedString {
    tip_text(&cx.key_bindings().borrow(), name, ways).into()
}

/// The keys that win for `action` in `place`, as the rail's tooltips show
/// one key each.
pub fn first_keys(action: ActionFn, place: Place, cx: &App) -> Option<SharedString> {
    bindings_in(&cx.key_bindings().borrow(), &*action(), place)
        .first()
        .map(|binding| keys_text(binding).into())
}

/// A control's `.tooltip(..)`: its name and its keys, read from the live
/// keymap when it shows, in the toolbar's quiet style.
pub fn tooltip(
    name: impl Into<SharedString>,
    ways: &[Way],
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let (name, ways) = (name.into(), ways.to_vec());
    let name: SharedString = tr(&name).to_owned().into();
    move |_, cx| {
        let keys = tip_keys(&cx.key_bindings().borrow(), &ways);
        let name = name.clone();
        cx.new(|_| KeyTip { name, keys }).into()
    }
}

/// The keys of `ways` as a tooltip shows them after the name, as
/// "Ctrl+B", or `None` when no key does it.
pub fn tip_keys(keymap: &Keymap, ways: &[Way]) -> Option<SharedString> {
    let ways: Vec<String> = ways
        .iter()
        .filter_map(|way| way_text(keymap, *way))
        .collect();
    (!ways.is_empty()).then(|| ways.join(tr(", or ")).into())
}

/// A tooltip: the design's pill, its name and then its keys, dimmed.
pub struct KeyTip {
    name: SharedString,
    keys: Option<SharedString>,
}

impl Render for KeyTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        crate::ui::tip(self.name.clone(), self.keys.clone(), theme)
    }
}

// ---- The rows as the sheet shows them ----------------------------------

/// What a row shows on its right.
#[derive(Clone, PartialEq, Debug)]
pub enum Look {
    /// Each binding's caps, the one that wins first.
    Keys(Vec<Vec<String>>),
    /// A key held down.
    Hold(Vec<String>),
    /// Text typed at a line's start.
    Typed(&'static [&'static str], Then),
}

/// A row as the sheet shows it.
#[derive(Clone, Debug)]
pub struct Shown {
    pub group: Group,
    pub name: &'static str,
    pub look: Look,
    /// What a screen reader says: the name, then the keys.
    pub label: String,
}

impl Shown {
    /// Each set of keys the row shows, as the menus write it.
    pub fn key_texts(&self) -> Vec<String> {
        match &self.look {
            Look::Keys(keys) => keys.iter().map(|caps| joined(caps)).collect(),
            Look::Hold(caps) => vec![joined(caps)],
            Look::Typed(..) => vec![],
        }
    }

    /// Whether it holds every word of `query`, by name, group, or keys,
    /// ignoring case.
    fn matches(&self, query: &str) -> bool {
        let keys = self.key_texts().join(" ");
        let text = format!(
            "{} {} {} {keys} {}",
            tr(self.name),
            self.name,
            self.group.title(),
            platform::spelled(&keys)
        )
        .to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| text.contains(word))
    }
}

/// Every row the keymap gives keys to, `first`'s group first, then the
/// others in the sheet's order.
pub fn shown(keymap: &Keymap, first: Group) -> Vec<Shown> {
    let mut order = vec![first];
    order.extend(Group::ALL.into_iter().filter(|group| *group != first));
    order
        .into_iter()
        .flat_map(|group| ROWS.iter().filter(move |row| row.group == group))
        .filter_map(|row| {
            let look = match row.way {
                Way::Bound(action, place) => {
                    let keys: Vec<Vec<String>> = bindings_in(keymap, &*action(), place)
                        .iter()
                        .map(binding_caps)
                        .collect();
                    if keys.is_empty() {
                        return None;
                    }
                    Look::Keys(keys)
                }
                Way::Keys(keys) => {
                    Look::Keys(keys.iter().filter_map(|keys| named_keys(keys)).collect())
                }
                Way::Hold(key) => Look::Hold(named_keys(key)?),
                Way::Typed(marks, then) => Look::Typed(marks, then),
            };
            let spoken = match &look {
                Look::Keys(keys) => {
                    or_list(&keys.iter().map(|caps| joined(caps)).collect::<Vec<_>>())
                }
                _ => way_text(keymap, row.way).unwrap_or_default(),
            };
            Some(Shown {
                group: row.group,
                name: row.name,
                look,
                label: trf!("{name}, {keys}", name = tr(row.name), keys = spoken),
            })
        })
        .collect()
}

/// The app-wide rows, each with every binding of its action, then Quick
/// capture with the companion's `capture` hotkey while it has one.
fn app_wide(keymap: &Keymap, capture: Option<String>) -> Vec<Shown> {
    let mut rows: Vec<Shown> = APP_WIDE
        .iter()
        .filter_map(|(name, action, place)| {
            let keys: Vec<Vec<String>> = bindings_in(keymap, &*action(), place)
                .iter()
                .map(binding_caps)
                .collect();
            let first = joined(keys.first()?);
            Some(Shown {
                group: Group::General,
                name,
                look: Look::Keys(keys),
                label: trf!("{name}, {keys}", name = tr(name), keys = first),
            })
        })
        .collect();
    if let Some(capture) = capture {
        let caps: Vec<String> = capture.split('+').map(str::to_owned).collect();
        rows.push(Shown {
            group: Group::General,
            name: tx("Quick capture"),
            label: trf!("{name}, {keys}", name = tr("Quick capture"), keys = capture),
            look: Look::Keys(vec![caps]),
        });
    }
    rows
}

// ---- The sheet ---------------------------------------------------------

pub enum KeySheetEvent {
    /// `Esc`, `Ctrl+/`, `F1`, or a press outside: the keys go back.
    Dismissed,
}

pub struct KeySheet {
    field: Entity<TextField>,
    /// The app-wide rows first, then the groups'.
    rows: Vec<Shown>,
    /// How many of `rows` are app-wide, listed with no heading.
    app: usize,
    /// One per row, so the arrows can give a row the keys.
    handles: Vec<FocusHandle>,
    first: Group,
    restore: Option<FocusHandle>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<KeySheetEvent> for KeySheet {}

impl KeySheet {
    /// The sheet, the app-wide shortcuts and Quick capture's `capture`
    /// hotkey first, then `first`'s group, its field taking the keys from
    /// `restore`.
    pub fn new(
        first: Group,
        capture: Option<String>,
        restore: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> KeySheet {
        let keymap = cx.key_bindings();
        let mut rows = app_wide(&keymap.borrow(), capture);
        let app = rows.len();
        // A group's row the app-wide list already shows is left out there.
        let groups: Vec<Shown> = shown(&keymap.borrow(), first)
            .into_iter()
            .filter(|row| {
                let keys = row.key_texts();
                keys.is_empty() || !rows[..app].iter().any(|kept| kept.key_texts() == keys)
            })
            .collect();
        rows.extend(groups);
        let handles = rows.iter().map(|_| cx.focus_handle()).collect();
        let field = cx.new(|cx| TextField::new(tx("Type to search"), cx).in_bar(15., 22.));
        let typed = cx.observe(&field, |sheet: &mut KeySheet, _, cx| {
            sheet.scroll.set_offset(gpui::point(px(0.), px(0.)));
            sheet.report(cx);
            cx.notify();
        });
        let cancelled = cx.subscribe(&field, |_, _, _: &Cancelled, cx| {
            cx.emit(KeySheetEvent::Dismissed)
        });
        window.focus(&field.focus_handle(cx), cx);
        let sheet = KeySheet {
            field,
            rows,
            app,
            handles,
            first,
            restore,
            scroll: ScrollHandle::new(),
            _subscriptions: [typed, cancelled],
        };
        sheet.report(cx);
        sheet
    }

    /// What had the keys when it opened.
    pub fn restore(&self) -> Option<FocusHandle> {
        self.restore.clone()
    }

    /// Tells a replay what the sheet lists.
    fn report(&self, cx: &App) {
        if probing(cx) {
            let query = self.field.read(cx).text();
            println!(
                "keys-sheet open=true first=\"{}\" rows={} query={query:?} unix-ms={}",
                self.first.title(),
                self.listed(cx).len(),
                crate::report::unix_ms()
            );
        }
    }

    /// The rows that match what is typed, by their place in `rows`.
    fn listed(&self, cx: &App) -> Vec<usize> {
        let query = self.field.read(cx).text();
        (0..self.rows.len())
            .filter(|ix| self.rows[*ix].matches(query))
            .collect()
    }

    /// Moves the keys `by` places through the field and the listed rows,
    /// round from the last to the field, and keeps the one with them in view.
    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self.listed(cx);
        let at = listed
            .iter()
            .position(|ix| self.handles[*ix].is_focused(window))
            .map_or(0, |at| at + 1);
        let count = listed.len() as isize + 1;
        let to = (at as isize + by).rem_euclid(count) as usize;
        match to {
            0 => window.focus(&self.field.focus_handle(cx), cx),
            to => {
                let ix = listed[to - 1];
                window.focus(&self.handles[ix], cx);
                self.scroll
                    .scroll_to_item(child_of(&self.rows, self.app, &listed, to - 1));
            }
        }
        cx.notify();
    }
}

/// The place in the list's children of the `at`th listed row: each group's
/// heading comes before its rows, and the first `app` rows have none.
fn child_of(rows: &[Shown], app: usize, listed: &[usize], at: usize) -> usize {
    let mut child = 0;
    let mut group = None;
    for (k, ix) in listed.iter().enumerate() {
        if *ix >= app && group != Some(rows[*ix].group) {
            group = Some(rows[*ix].group);
            child += 1;
        }
        if k == at {
            return child;
        }
        child += 1;
    }
    child
}

/// `look` as the design writes keys: each way in one small key, as
/// `Ctrl+1`, with a faint word between two ways.
fn look_caps(look: &Look, theme: &Theme) -> gpui::Div {
    let faint = |word: &'static str| {
        div()
            .flex_none()
            .text_size(px(crate::ui::TEXT_XS))
            .text_color(theme.ink_3)
            .child(word)
    };
    let kbd = |text: String| crate::ui::key_cap(text, theme);
    let mut out = div().flex().flex_none().items_center().gap(px(5.));
    match look {
        Look::Keys(keys) => {
            for (k, caps) in keys.iter().enumerate() {
                if k > 0 {
                    out = out.child(faint(trc("key sheet", "or")));
                }
                out = out.child(kbd(joined(caps)));
            }
        }
        Look::Hold(caps) => {
            out = out
                .child(faint(trc("key sheet", "hold")))
                .child(kbd(joined(caps)));
        }
        Look::Typed(marks, then) => {
            for (k, mark) in marks.iter().enumerate() {
                if k > 0 {
                    out = out.child(faint(trc("key sheet", "or")));
                }
                out = out.child(kbd((*mark).to_owned()));
            }
            let then = match then {
                Then::Space => Some(key_name("space")),
                Then::Enter => Some(key_name("enter")),
                Then::Nothing => None,
            };
            if let Some(then) = then {
                out = out.child(faint(trc("key sheet", "then"))).child(kbd(then));
            }
        }
    }
    out
}

impl Render for KeySheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let listed = self.listed(cx);
        let mut children: Vec<gpui::AnyElement> = vec![];
        let mut group = None;
        for (k, ix) in listed.iter().enumerate() {
            let row = &self.rows[*ix];
            // The app-wide rows have no heading; each group after them has
            // the finder's caption, as Find's Recent.
            if *ix >= self.app && group != Some(row.group) {
                group = Some(row.group);
                children.push(
                    crate::context_menu::menu_caption(row.group.title(), &theme)
                        .flex_none()
                        .when(!children.is_empty(), |caption| caption.mt(px(8.)))
                        .into_any_element(),
                );
            }
            let hover = theme.hover;
            let keyed = self.handles[*ix].is_focused(window);
            children.push(
                div()
                    .id(("keys-row", *ix))
                    .track_focus(&self.handles[*ix])
                    .role(Role::ListItem)
                    .aria_label(row.label.clone())
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(crate::context_menu::FINDER_ROW))
                    .pl(px(10.))
                    .pr(px(8.))
                    .rounded(px(crate::ui::R2))
                    .when(keyed, |item| item.bg(theme.accent_soft))
                    .when(!keyed, |item| item.hover(move |s| s.bg(hover)))
                    .child(probe("keys-sheet-row", k))
                    .child(div().flex_1().min_w_0().truncate().child(tr(row.name)))
                    .child(match (&row.look, *ix < self.app) {
                        // An app-wide row shows its first keys alone, as
                        // the design does; the field still finds the rest.
                        (Look::Keys(keys), true) => {
                            look_caps(&Look::Keys(keys[..1].to_vec()), &theme)
                        }
                        (look, _) => look_caps(look, &theme),
                    })
                    .into_any_element(),
            );
        }
        if listed.is_empty() {
            children.push(
                div()
                    .relative()
                    .px(px(10.))
                    .py(px(10.))
                    .text_color(theme.ink_3)
                    .child(probe("keys-sheet-empty", 0))
                    .child(tr("No shortcut has that name or those keys"))
                    .into_any_element(),
            );
        }
        let list_height = (window.viewport_size().height - px(330.)).max(px(120.));
        // Around the field too, so its keys reach the list.
        let keys = div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|sheet, _: &SheetNext, window, cx| sheet.step(1, window, cx)))
            .on_action(cx.listener(|sheet, _: &SheetPrev, window, cx| sheet.step(-1, window, cx)))
            .on_action(cx.listener(|_, _: &CloseKeys, _, cx| cx.emit(KeySheetEvent::Dismissed)));
        let body = div()
            .flex()
            .flex_col()
            .min_h_0()
            .text_color(theme.ink)
            .child(
                div()
                    .id("key-sheet-list")
                    .role(Role::List)
                    .aria_label(tr("Shortcuts"))
                    .flex()
                    .flex_col()
                    .max_h(list_height)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(children),
            );
        // The sheet's name and what it lists, along the foot.
        let foot = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .font_weight(crate::ui::SEMIBOLD)
                    .text_color(theme.ink_2)
                    .child(tr("Keyboard shortcuts")),
            )
            .child(
                div()
                    .id("key-sheet-hint")
                    .min_w_0()
                    .truncate()
                    // Longer in other languages: cut, it is whole in a tooltip.
                    .when(crate::i18n::current() != crate::i18n::Lang::En, |hint| {
                        hint.tooltip(tooltip(tr(platform::KEYS_HINT), &[]))
                    })
                    .child(tr(platform::KEYS_HINT)),
            );
        crate::context_menu::finder(
            "key-sheet",
            tr("Keyboard shortcuts"),
            "key-sheet",
            &["keys-sheet-field"],
            crate::editor::icons::menu::KEYBOARD,
            &self.field,
            keys,
            None,
            body,
            foot,
            &theme,
            window,
            cx,
            |_: &mut KeySheet, _, cx| cx.emit(KeySheetEvent::Dismissed),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::editor as e;

    /// The app's keymap, bound as the app binds it.
    fn keymap() -> Keymap {
        let mut keymap = Keymap::default();
        crate::keys::bind_all(&mut keymap);
        keymap
    }

    fn row_named<'a>(rows: &'a [Shown], group: Group, name: &str) -> &'a Shown {
        rows.iter()
            .find(|row| row.group == group && row.name == name)
            .unwrap_or_else(|| panic!("the sheet has {name} in {group:?}"))
    }

    /// Keys the inventory presses that the sheet leaves out, each with why.
    const LEFT_OUT: &[(&str, &str)] = &[(
        "ctrl-alt-k",
        "the companion's capture shortcut, which the person records in Settings, where it shows as key caps of its own",
    )];

    /// Every key a walk of `scripts/keyboard/inventory.psd1` presses: the
    /// tokens of its `Keys` lists that are no wait, text, or pause.
    fn inventory_keys() -> Vec<&'static str> {
        let inventory: &'static str = include_str!("../../../scripts/keyboard/inventory.psd1");
        let mut keys = vec![];
        let mut rest = inventory;
        while let Some(at) = rest.find("Keys = ") {
            rest = &rest[at + "Keys = ".len()..];
            let end = ["Expect =", "Dump =", "}"]
                .iter()
                .filter_map(|stop| rest.find(stop))
                .min()
                .unwrap_or(rest.len());
            let list = &rest[..end];
            for (k, part) in list.split('\'').enumerate() {
                // The odd parts are inside the quotes.
                if k % 2 == 1 && !part.contains(':') && !part.is_empty() {
                    // `down*2` presses Down twice.
                    keys.push(part.split_once('*').map_or(part, |(key, _)| key));
                }
            }
            rest = &rest[end..];
        }
        keys.sort();
        keys.dedup();
        keys
    }

    /// What a test expects on Windows, or on a Mac.
    fn own(windows: &'static [&'static str], mac: &'static [&'static str]) -> Vec<&'static str> {
        match cfg!(target_os = "macos") {
            true => mac.to_vec(),
            false => windows.to_vec(),
        }
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "the inventory presses the keys Windows has"
    )]
    fn every_key_the_inventory_presses_has_a_row_or_a_reason() {
        let keymap = keymap();
        let rows = shown(&keymap, Group::General);
        let listed: HashSet<String> = rows.iter().flat_map(Shown::key_texts).collect();
        let pressed = inventory_keys();
        assert!(pressed.len() > 30, "the inventory reads: {pressed:?}");
        for keys in pressed {
            let text = named_keys(keys)
                .unwrap_or_else(|| panic!("{keys} is a key"))
                .join("+");
            let reason = LEFT_OUT.iter().find(|(left, _)| *left == keys);
            assert!(
                listed.contains(&text) || reason.is_some(),
                "the inventory presses {keys} ({text}), which no row of the keys sheet shows and LEFT_OUT gives no reason for"
            );
        }
    }

    #[test]
    fn the_sheets_own_keys_are_in_the_inventory() {
        let pressed = inventory_keys();
        for keys in ["ctrl-/", "f1", "escape"] {
            assert!(pressed.contains(&keys), "the inventory presses {keys}");
        }
    }

    #[test]
    fn a_row_shows_the_bindings_of_its_action_where_it_runs() {
        let rows = shown(&keymap(), Group::Page);
        assert_eq!(
            rows[0].group,
            Group::Page,
            "the group the keys were in comes first"
        );
        let keys = |group, name| row_named(&rows, group, name).key_texts();
        assert_eq!(keys(Group::Page, "Bold"), own(&["Ctrl+B"], &["\u{2318}B"]));
        assert_eq!(
            keys(Group::General, "Keyboard shortcuts"),
            own(&["Ctrl+/", "F1"], &["\u{2318}/"])
        );
        assert_eq!(
            keys(Group::Page, "Redo"),
            own(&["Ctrl+Y", "Ctrl+Shift+Z"], &["\u{21e7}\u{2318}Z"])
        );
        // The rail's Ctrl+1 to Ctrl+4 first.
        assert_eq!(
            keys(Group::General, "New scratch note"),
            own(&["Ctrl+1", "Ctrl+N"], &["\u{2318}1", "\u{2318}N"])
        );
        // Its second form, `!`, would only repeat it.
        assert_eq!(keys(Group::Space, "Fit"), own(&["Shift+1"], &["\u{21e7}1"]));
        assert_eq!(
            keys(Group::Space, "Bring to front"),
            own(&["Ctrl+Shift+]"], &["\u{21e7}\u{2318}]"])
        );
        let tab = own(&["Tab"], &["\u{21e5}"]);
        assert_eq!(keys(Group::Space, "Next box"), tab);
        assert_eq!(keys(Group::Table, "Next cell"), tab);
        assert_eq!(keys(Group::Space, "Note card\u{2026}"), ["N"]);
        assert_eq!(keys(Group::Space, "New box joined to it"), ["N"]);
        assert_eq!(keys(Group::Page, "Pen"), ["P"]);
        assert_eq!(
            keys(Group::Page, "Go to page"),
            own(&["Alt+G"], &["\u{2325}G"])
        );
        assert_eq!(
            keys(Group::Table, "Insert table row below"),
            own(&["Ctrl+Alt+Down"], &["\u{2325}\u{2318}\u{2193}"])
        );
        assert_eq!(keys(Group::Notes, "Rename note"), ["F2"]);
        assert_eq!(keys(Group::Space, "Write"), own(&["Enter"], &["\u{21a9}"]));
        // A row whose action has no binding is left out.
        assert!(rows.iter().all(|row| row.name != "Delete table"));
        assert!(rows.iter().all(|row| row.name != "New note page"));
    }

    #[test]
    fn a_name_is_written_once_in_each_group() {
        for group in Group::ALL {
            let mut names: Vec<&str> = ROWS
                .iter()
                .filter(|row| row.group == group)
                .map(|row| row.name)
                .collect();
            let count = names.len();
            names.sort();
            names.dedup();
            assert_eq!(names.len(), count, "{group:?} names a row twice");
        }
    }

    #[test]
    fn typing_filters_by_name_group_or_keys() {
        let rows = shown(&keymap(), Group::General);
        let names = |query: &str| -> Vec<&str> {
            rows.iter()
                .filter(|row| row.matches(query))
                .map(|row| row.name)
                .collect()
        };
        assert!(names(own(&["ctrl+b"], &["cmd+b"])[0]).contains(&"Bold"));
        assert!(names("zoom").contains(&"Zoom to it"));
        assert!(names("TABLE").contains(&"Next cell"), "by the group's name");
        assert!(names("nothing like this").is_empty());
    }

    #[test]
    fn a_tooltip_is_its_name_then_its_keys() {
        let keymap = keymap();
        let bold = [Way::Bound(boxed::<e::Bold>, PAGE)];
        assert_eq!(
            tip_text(&keymap, "Bold", &bold),
            platform::keys_in("Bold \u{b7} Ctrl+B")
        );
        let highlight = [Way::Bound(boxed::<e::HighlightText>, PAGE), TYPE_HIGHLIGHT];
        assert_eq!(
            tip_text(&keymap, "Highlight", &highlight),
            platform::keys_in("Highlight \u{b7} Ctrl+Shift+H, or type ==text==")
        );
        assert_eq!(
            tip_text(&keymap, "Hand", &[HOLD_SPACE]),
            "Hand \u{b7} hold Space"
        );
        assert_eq!(
            tip_text(&keymap, "Heading", &[TYPE_HEADING]),
            "Heading \u{b7} type #, ## or ### and a space"
        );
        // No key: the plain name.
        let unbound = [Way::Bound(boxed::<e::DeleteTable>, PAGE)];
        assert_eq!(tip_text(&keymap, "Delete table", &unbound), "Delete table");
        assert_eq!(tip_text(&keymap, "Frame", &[]), "Frame");
    }
}
