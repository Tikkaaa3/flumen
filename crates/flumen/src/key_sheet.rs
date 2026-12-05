//! `Ctrl+/` and `F1`: the keys sheet, every shortcut in one place. A filter
//! field, then the shortcuts in groups, the group for where the keys were
//! first. Each row's keys are read from the live keymap, the bindings of its
//! action in the key context where that action runs, so the sheet never
//! goes stale; a row whose action has no binding is left out. Keys the code
//! reads itself, such as `Enter` writing in a picked box, and text typed at
//! a line's start are written once here, in the same table.
//!
//! The same table names the palette's actions, and `tip` builds a
//! control's tooltip, "Bold · Ctrl+B", from the same bindings.

use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, KeyContext,
    Keymap, Keystroke, Role, ScrollHandle, SharedString, Subscription, Window, actions, div,
    prelude::*, px,
};

use crate::replay::{probe, probing};
use crate::text_field::{Cancelled, TextField};
use crate::theme::Theme;

actions!(key_sheet, [ToggleKeys, CloseKeys, SheetNext, SheetPrev]);

/// Around the sheet, where the arrows and `Tab` walk its rows.
const CONTEXT: &str = "KeySheet";
/// How wide the sheet is.
const WIDTH: f32 = 560.;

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
            Group::General => "General",
            Group::Notes => "Notes and tabs",
            Group::Page => "Page",
            Group::Space => "Note space",
            Group::Table => "Table",
            Group::Callout => "Callout",
            Group::Cards => "Cards and study",
            Group::Tasks => "Tasks",
            Group::Typing => "Typing",
            Group::Vim => "Vim mode",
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
pub const GOT_IT: Way = Way::Keys(&["2"]);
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
    bound(General, "Keyboard shortcuts", boxed::<ToggleKeys>, ANYWHERE).offered(Always),
    bound(
        General,
        "Command palette",
        boxed::<crate::palette::TogglePalette>,
        ANYWHERE,
    ),
    row(General, "Commands in the finder", TYPE_COMMANDS),
    row(
        General,
        "Back to the notes from the commands",
        BACK_TO_NOTES,
    ),
    bound(
        General,
        "Search notes",
        boxed::<crate::search::ToggleSearch>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        "Browse files from the search",
        boxed::<crate::search::SearchBrowse>,
        SEARCH,
    ),
    bound(
        General,
        "New scratch note",
        boxed::<crate::shell::NewScratch>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        "New note page",
        boxed::<crate::palette::NewNotePage>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        "New note space",
        boxed::<crate::palette::NewNoteSpace>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        "Open a file\u{2026}",
        boxed::<crate::palette::OpenAFile>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        "Open a folder\u{2026}",
        boxed::<crate::palette::OpenAFolder>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        "Show notes",
        boxed::<crate::shell::ShowNotes>,
        ANYWHERE,
    )
    .offered(Always),
    bound(General, "Go to Focus", go_focus, ANYWHERE).offered(Always),
    bound(General, "Go to Tasks", go_tasks, ANYWHERE).offered(Always),
    bound(
        General,
        "Settings",
        boxed::<crate::shell::ToggleSettings>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        General,
        "Next control",
        boxed::<crate::keys::FocusNext>,
        ANYWHERE,
    ),
    bound(
        General,
        "Previous control",
        boxed::<crate::keys::FocusPrev>,
        ANYWHERE,
    ),
    bound(
        General,
        "Next item in a menu",
        boxed::<crate::keys::FocusNext>,
        MENU,
    ),
    bound(
        General,
        "Previous item in a menu",
        boxed::<crate::keys::FocusPrev>,
        MENU,
    ),
    row(General, "Press the control with the keys", PRESS),
    row(General, "Open the menu of what has the keys", MENU_KEY),
    row(General, "Close a menu, a popup, or a panel", CLOSE),
    bound(Notes, "New tab", boxed::<crate::tabs::NewTab>, ANYWHERE).offered(Always),
    bound(Notes, "Close tab", boxed::<crate::tabs::CloseTab>, ANYWHERE).offered(Always),
    bound(
        Notes,
        "Reopen closed tab",
        boxed::<crate::tabs::ReopenTab>,
        ANYWHERE,
    )
    .offered(Always),
    bound(Notes, "Next tab", boxed::<crate::tabs::NextTab>, ANYWHERE).offered(Always),
    bound(
        Notes,
        "Previous tab",
        boxed::<crate::tabs::PrevTab>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        "Move tab left",
        boxed::<crate::tabs::MoveTabLeft>,
        ANYWHERE,
    ),
    bound(
        Notes,
        "Move tab right",
        boxed::<crate::tabs::MoveTabRight>,
        ANYWHERE,
    ),
    bound(Notes, "Split", boxed::<crate::tabs::SplitPane>, ANYWHERE).offered(Always),
    bound(
        Notes,
        "Other pane",
        boxed::<crate::tabs::OtherPane>,
        ANYWHERE,
    )
    .offered(Always),
    bound(
        Notes,
        "Rename note",
        boxed::<crate::spaces::RenameNote>,
        ANYWHERE,
    ),
    bound(
        Notes,
        "Note details",
        boxed::<crate::spaces::ShowDetails>,
        DETAILS_LINE,
    ),
    bound(
        Notes,
        "Pick a note in the bar",
        boxed::<crate::spaces::TogglePick>,
        NOTES_ROW,
    ),
    bound(
        Notes,
        "Move the picked notes to the Trash",
        boxed::<crate::spaces::TrashPicked>,
        NOTES_ROW,
    ),
    bound(
        Notes,
        "Rename a tag",
        boxed::<crate::spaces::RenameTag>,
        TAG_CHIP,
    ),
    bound(
        Notes,
        "Delete a tag",
        boxed::<crate::spaces::DeleteTag>,
        TAG_CHIP,
    ),
    bound(Page, "Find in note", boxed::<e::FindInNote>, PAGE).offered(Here),
    bound(Page, "Find next", boxed::<e::FindNext>, PAGE),
    bound(Page, "Find previous", boxed::<e::FindPrev>, PAGE),
    bound(Page, "Bold", boxed::<e::Bold>, PAGE).offered(Here),
    bound(Page, "Italic", boxed::<e::Italic>, PAGE).offered(Here),
    bound(Page, "Highlight", boxed::<e::HighlightText>, PAGE).offered(Here),
    bound(Page, "Strikethrough", boxed::<e::StrikeText>, PAGE).offered(Here),
    bound(Page, "Inline code", boxed::<e::InlineCode>, PAGE),
    bound(Page, "Link\u{2026}", boxed::<e::EditLink>, PAGE).offered(Here),
    bound(Page, "Copy code block", boxed::<e::CopyCodeBlock>, PAGE).offered(Here),
    bound(
        Page,
        "Check or uncheck a line",
        boxed::<e::ToggleDone>,
        PAGE,
    ),
    bound(Page, "Track a checklist line", boxed::<e::TrackLine>, PAGE),
    bound(Page, "Move a line in", boxed::<e::Indent>, PAGE),
    bound(Page, "Move a line out", boxed::<e::Outdent>, PAGE),
    bound(Page, "Menu at the caret", boxed::<e::LineMenu>, PAGE),
    bound(Page, "Undo", boxed::<e::Undo>, PAGE).offered(Here),
    bound(Page, "Redo", boxed::<e::Redo>, PAGE).offered(Here),
    bound(Page, "Cut", boxed::<e::Cut>, PAGE),
    bound(Page, "Copy", boxed::<e::Copy>, PAGE),
    bound(Page, "Paste", boxed::<e::Paste>, PAGE),
    bound(Page, "Select all", boxed::<e::SelectAll>, PAGE),
    bound(Page, "Start of the note", boxed::<e::DocumentStart>, PAGE),
    bound(Page, "End of the note", boxed::<e::DocumentEnd>, PAGE),
    bound(Page, "Zoom in", boxed::<e::ZoomIn>, PAGE),
    bound(Page, "Zoom out", boxed::<e::ZoomOut>, PAGE),
    bound(Page, "Actual size", boxed::<e::ZoomReset>, PAGE),
    bound(Page, "Widen the picked image or box", widen, PAGE),
    bound(Page, "Narrow the picked image or box", narrow, PAGE),
    bound(Page, "Widen it far", widen_far, PAGE),
    bound(Page, "Narrow it far", narrow_far, PAGE),
    bound(Page, "Move the picked image down", lower, PAGE),
    bound(Page, "Move the picked image up", higher, PAGE),
    bound(Page, "Copy style", boxed::<e::CopyStyle>, PAGE),
    bound(Page, "Paste style", boxed::<e::PasteStyle>, PAGE),
    bound(Page, "Draw", boxed::<e::ToggleDraw>, PAGE).offered(Here),
    bound(
        Page,
        "Done with the draw or text row",
        boxed::<e::LeaveDraw>,
        PAGE,
    ),
    bound(Page, "Pen", boxed::<e::SelectPen>, DRAWING),
    bound(Page, "Highlighter", boxed::<e::SelectHighlighter>, DRAWING),
    bound(Page, "Eraser", boxed::<e::SelectEraser>, DRAWING),
    bound(
        Page,
        "Stroke eraser",
        boxed::<e::SelectStrokeEraser>,
        DRAWING,
    ),
    bound(Page, "Lasso", boxed::<e::SelectLasso>, DRAWING),
    bound(Page, "Rectangle", boxed::<e::SelectRectangle>, DRAWING),
    bound(Page, "Diamond", boxed::<e::SelectDiamond>, DRAWING),
    bound(Page, "Ellipse", boxed::<e::SelectEllipse>, DRAWING),
    bound(Page, "Line", boxed::<e::SelectLine>, DRAWING),
    bound(Page, "Arrow", boxed::<e::SelectArrow>, DRAWING),
    bound(
        Page,
        "Keep the tool after drawing",
        boxed::<e::KeepTool>,
        DRAWING,
    ),
    bound(Space, "Fit", boxed::<e::FitAll>, SPACE).offered(Here),
    bound(Space, "Zoom to it", boxed::<e::ZoomToPick>, SPACE).offered(Here),
    row(Space, "Write", ENTER)
        .runs(boxed::<e::WritePick>)
        .offered(Here),
    row(Space, "Open", ENTER)
        .runs(boxed::<e::OpenPick>)
        .offered(Here),
    bound(Space, "Note card\u{2026}", boxed::<e::NoteCardPick>, SPACE).offered(Here),
    bound(Space, "Link card\u{2026}", boxed::<e::LinkCardForm>, SPACE).offered(Here),
    row(Space, "Delete", DELETE)
        .runs(boxed::<e::DeletePick>)
        .offered(Here),
    row(Space, "Stop writing, keep the box picked", STOP_WRITING),
    row(Space, "Move the pick, or pan the view", ARROWS),
    row(Space, "Move or pan far", SHIFT_ARROWS),
    row(Space, "Pan with the hand", HOLD_SPACE),
    bound(Space, "Next box", boxed::<e::PickNext>, SPACE),
    bound(Space, "Previous box", boxed::<e::PickPrev>, SPACE),
    bound(
        Space,
        "Draw a line from the pick",
        boxed::<e::ConnectPick>,
        SPACE,
    ),
    bound(Space, "New box joined to it", boxed::<e::AimNewBox>, AIMING),
    bound(
        Space,
        "New flashcard joined to it",
        boxed::<e::AimNewCard>,
        AIMING,
    ),
    bound(Space, "Line colour", boxed::<e::StepTint>, PICKED_LINE),
    bound(Space, "Line ends", boxed::<e::StepHeads>, PICKED_LINE),
    bound(Space, "Box border", boxed::<e::StepBorder>, PICKED_BOX),
    bound(Space, "Taller box", lower, SPACE),
    bound(Space, "Shorter box", higher, SPACE),
    bound(Space, "Bring forward", boxed::<e::BringForward>, SPACE),
    bound(Space, "Send back", boxed::<e::SendBack>, SPACE),
    bound(Space, "Bring to front", boxed::<e::BringToFront>, SPACE),
    bound(Space, "Send to back", boxed::<e::SendToBack>, SPACE),
    bound(Space, "Group", boxed::<e::GroupPick>, SPACE),
    bound(Space, "Ungroup", boxed::<e::UngroupPick>, SPACE),
    bound(Space, "Lock", boxed::<e::LockPick>, SPACE),
    bound(Space, "Dot grid", boxed::<e::ToggleGrid>, SPACE),
    bound(Space, "Rectangle", quick_rectangle, SPACE),
    bound(Space, "Diamond", quick_diamond, SPACE),
    bound(Space, "Ellipse", quick_ellipse, SPACE),
    bound(Space, "Line", quick_line, SPACE),
    bound(Space, "Arrow", quick_arrow, SPACE),
    bound(Table, "Next cell", boxed::<e::Indent>, PAGE),
    bound(Table, "Previous cell", boxed::<e::Outdent>, PAGE),
    bound(Table, "Table menu", boxed::<e::LineMenu>, PAGE),
    bound(
        Table,
        "Insert table row above",
        boxed::<e::InsertRowAbove>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        "Insert table row below",
        boxed::<e::InsertRowBelow>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        "Insert table column left",
        boxed::<e::InsertColumnLeft>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        "Insert table column right",
        boxed::<e::InsertColumnRight>,
        PAGE,
    )
    .offered(Here),
    // Before the row and the column, so its whole name picks it first.
    bound(Table, "Delete table", boxed::<e::DeleteTable>, PAGE).offered(Here),
    bound(Table, "Delete table row", boxed::<e::DeleteTableRow>, PAGE).offered(Here),
    bound(
        Table,
        "Delete table column",
        boxed::<e::DeleteTableColumn>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        "Step table column alignment",
        boxed::<e::StepColumnAlign>,
        PAGE,
    )
    .offered(Here),
    bound(Table, "Table header row", boxed::<e::ToggleHeaderRow>, PAGE).offered(Here),
    bound(
        Table,
        "Move table column left",
        boxed::<e::MoveColumnLeft>,
        PAGE,
    )
    .offered(Here),
    bound(
        Table,
        "Move table column right",
        boxed::<e::MoveColumnRight>,
        PAGE,
    )
    .offered(Here),
    bound(Table, "Move table row up", boxed::<e::MoveRowUp>, PAGE).offered(Here),
    bound(Table, "Move table row down", boxed::<e::MoveRowDown>, PAGE).offered(Here),
    bound(Callout, "Callout menu", boxed::<e::LineMenu>, PAGE),
    bound(Cards, "Make a cloze", boxed::<e::MakeCloze>, PAGE),
    bound(Cards, "Study due cards", study_due, ANYWHERE).offered(Always),
    row(Cards, "Show the answer", SHOW_ANSWER),
    row(Cards, "Again", AGAIN),
    row(Cards, "Got it", GOT_IT),
    bound(
        Cards,
        "Undo the last grade",
        boxed::<crate::spaces::UndoGrade>,
        REVIEW,
    ),
    bound(
        Cards,
        "Close the session",
        boxed::<crate::spaces::CloseReview>,
        REVIEW,
    ),
    row(Tasks, "Check a task", CHECK_TASK),
    bound(
        Tasks,
        "Rename the task",
        boxed::<crate::tasks::RenameSelected>,
        TASKS,
    ),
    bound(
        Tasks,
        "Close the open menu",
        boxed::<crate::tasks::Dismiss>,
        TASKS,
    ),
    bound(
        Tasks,
        "Clear the due date",
        boxed::<crate::tasks::ClearDue>,
        DUE_CHIP,
    ),
    bound(
        Tasks,
        "Move the card left",
        boxed::<crate::tasks::CardLeft>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        "Move the card right",
        boxed::<crate::tasks::CardRight>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        "Move the card up",
        boxed::<crate::tasks::CardUp>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        "Move the card down",
        boxed::<crate::tasks::CardDown>,
        BOARD_CARD,
    ),
    bound(
        Tasks,
        "Delete the card",
        boxed::<crate::tasks::DeleteCard>,
        BOARD_CARD,
    ),
    row(Typing, "Heading", TYPE_HEADING),
    row(Typing, "Bulleted list", TYPE_BULLETS),
    row(Typing, "Numbered list", TYPE_NUMBERS),
    row(Typing, "Checklist line", TYPE_CHECK),
    row(Typing, "Quote", TYPE_QUOTE),
    row(Typing, "Callout", TYPE_CALLOUT),
    row(Typing, "Folded callout", TYPE_FOLDED),
    row(Typing, "Flashcard", TYPE_CARD),
    row(Typing, "Code block", TYPE_CODE),
    row(Typing, "Divider", TYPE_DIVIDER),
    row(Typing, "Table", TYPE_TABLE),
    row(Typing, "Highlight", TYPE_HIGHLIGHT),
    row(Typing, "Strikethrough", TYPE_STRIKE),
    row(Typing, "Link to a note", TYPE_NOTE_LINK),
    row(Typing, "Web link", TYPE_WEB_LINK),
    row(Vim, "Half a screen down", VIM_HALF_DOWN),
    row(Vim, "Half a screen up", VIM_HALF_UP),
    row(Vim, "A screen down", VIM_SCREEN_DOWN),
    row(Vim, "A screen up", VIM_SCREEN_UP),
    row(
        Vim,
        "Top, middle, or bottom of the screen",
        VIM_SCREEN_LINES,
    ),
    row(Vim, "Visual block", VIM_BLOCK),
    row(
        Vim,
        "Delete the word before the caret in Insert",
        VIM_WORD_BACK,
    ),
    row(
        Vim,
        "Name a register for the next yank or put",
        VIM_REGISTER,
    ),
    row(Vim, "Record a macro, and stop", VIM_RECORD),
    row(Vim, "Play a macro, or the last one again", VIM_PLAY),
    row(Vim, "Set a mark", VIM_MARK),
    row(Vim, "Go to a mark or its line", VIM_TO_MARK),
    row(Vim, "Search with a pattern, forward or back", VIM_SEARCH),
    row(Vim, "Go to a line", VIM_GO_TO_LINE),
    row(Vim, "Replace on the line, or on every line", VIM_SUBSTITUTE),
    row(Vim, "Close the tab", VIM_CLOSE),
];

// ---- Keys as text and caps ----------------------------------------------

/// One key as the menus and the caps write it.
fn key_name(key: &str) -> String {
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
    let mut caps: Vec<String> = [
        (modifiers.control, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (modifiers.platform, "Win"),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| name.to_owned())
    .collect();
    caps.push(key_name(key));
    caps
}

/// A binding's caps, its keystrokes one after another.
fn binding_caps(binding: &KeyBinding) -> Vec<String> {
    binding
        .keystrokes()
        .iter()
        .flat_map(|keystroke| caps_of(keystroke.inner()))
        .collect()
}

/// A key binding as the menus write one, as `Ctrl+Shift+H`.
pub fn keys_text(binding: &KeyBinding) -> String {
    binding
        .keystrokes()
        .iter()
        .map(|keystroke| caps_of(keystroke.inner()).join("+"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Keys as GPUI names them, `shift-f10`, as the menus write them.
fn named_keys(keys: &'static str) -> Option<Vec<String>> {
    Keystroke::parse(keys)
        .ok()
        .map(|keystroke| caps_of(&keystroke))
}

/// A second form Windows may report the same keys as, which is bound beside
/// the plain one and would only repeat it: `!` for `Shift+1`, `Ctrl+}` for
/// `Ctrl+Shift+]`, the Menu key for `Shift+F10`, `Ctrl++` for `Ctrl+=`.
fn typed_form(binding: &KeyBinding) -> bool {
    binding.keystrokes().iter().any(|keystroke| {
        matches!(
            keystroke.inner().key.as_str(),
            "!" | "@" | "{" | "}" | "+" | "menu"
        )
    })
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
pub fn bindings_in(keymap: &Keymap, action: &dyn Action, place: Place) -> Vec<KeyBinding> {
    let stack = stack(place);
    let mut out: Vec<KeyBinding> = vec![];
    for binding in keymap.bindings_for_action(action).rev() {
        let here = binding
            .predicate()
            .is_none_or(|predicate| predicate.depth_of(&stack).is_some());
        let (found, _) = keymap.bindings_for_input(binding.keystrokes(), &stack);
        let wins = found
            .first()
            .is_some_and(|winner| winner.action().partial_eq(binding.action()));
        let again = out.iter().any(|kept| keys_text(kept) == keys_text(binding));
        if here && wins && !again && !typed_form(binding) {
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
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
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
                .filter_map(|keys| named_keys(keys).map(|caps| caps.join("+")))
                .collect();
            (!keys.is_empty()).then(|| or_list(&keys))
        }
        Way::Hold(key) => named_keys(key).map(|caps| format!("hold {}", caps.join("+"))),
        Way::Typed(marks, then) => {
            let marks: Vec<String> = marks.iter().map(|mark| (*mark).to_owned()).collect();
            Some(format!(
                "type {}{}",
                or_list(&marks),
                match then {
                    Then::Space => " and a space",
                    Then::Enter => " then Enter",
                    Then::Nothing => "",
                }
            ))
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
    match ways.is_empty() {
        true => name.to_owned(),
        false => format!("{name} \u{b7} {}", ways.join(", or ")),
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

/// The keys that win for `action` in `place` as one small cap writes them,
/// `Ctrl K`.
pub fn cap_text(action: ActionFn, place: Place, cx: &App) -> Option<SharedString> {
    bindings_in(&cx.key_bindings().borrow(), &*action(), place)
        .first()
        .map(|binding| binding_caps(binding).join(" ").into())
}

/// A control's `.tooltip(..)`: its name and its keys, read from the live
/// keymap when it shows, in the toolbar's quiet style.
pub fn tooltip(
    name: impl Into<SharedString>,
    ways: &[Way],
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let (name, ways) = (name.into(), ways.to_vec());
    move |_, cx| {
        let text = tip(&name, &ways, cx);
        cx.new(|_| KeyTip(text)).into()
    }
}

/// A tooltip of one quiet line.
pub struct KeyTip(SharedString);

impl Render for KeyTip {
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
            .child(self.0.clone())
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
            Look::Keys(keys) => keys.iter().map(|caps| caps.join("+")).collect(),
            Look::Hold(caps) => vec![caps.join("+")],
            Look::Typed(..) => vec![],
        }
    }

    /// Whether it holds every word of `query`, by name, group, or keys,
    /// ignoring case.
    fn matches(&self, query: &str) -> bool {
        let text = format!(
            "{} {} {}",
            self.name,
            self.group.title(),
            self.key_texts().join(" ")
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
                    or_list(&keys.iter().map(|caps| caps.join("+")).collect::<Vec<_>>())
                }
                _ => way_text(keymap, row.way).unwrap_or_default(),
            };
            Some(Shown {
                group: row.group,
                name: row.name,
                look,
                label: format!("{}, {spoken}", row.name),
            })
        })
        .collect()
}

// ---- The sheet ---------------------------------------------------------

pub enum KeySheetEvent {
    /// `Esc`, `Ctrl+/`, `F1`, or a press outside: the keys go back.
    Dismissed,
}

pub struct KeySheet {
    field: Entity<TextField>,
    rows: Vec<Shown>,
    /// One per row, so the arrows can give a row the keys.
    handles: Vec<FocusHandle>,
    first: Group,
    restore: Option<FocusHandle>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<KeySheetEvent> for KeySheet {}

impl KeySheet {
    /// The sheet, `first`'s group first, its field taking the keys from
    /// `restore`.
    pub fn new(
        first: Group,
        restore: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> KeySheet {
        let rows = shown(&cx.key_bindings().borrow(), first);
        let handles = rows.iter().map(|_| cx.focus_handle()).collect();
        let field =
            cx.new(|cx| TextField::new("Find a shortcut by name or keys\u{2026}", cx).compact());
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
                    .scroll_to_item(child_of(&self.rows, &listed, to - 1));
            }
        }
        cx.notify();
    }
}

/// The place in the list's children of the `at`th listed row: each group's
/// heading comes before its rows.
fn child_of(rows: &[Shown], listed: &[usize], at: usize) -> usize {
    let mut child = 0;
    let mut group = None;
    for (k, ix) in listed.iter().enumerate() {
        if group != Some(rows[*ix].group) {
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

/// `look` as caps, with a faint word between two ways.
fn look_caps(look: &Look, theme: &Theme) -> gpui::Div {
    let faint = |word: &'static str| {
        div()
            .flex_none()
            .text_size(px(11.))
            .text_color(theme.faint)
            .child(word)
    };
    let mut out = div().flex().flex_none().items_center().gap(px(6.));
    match look {
        // Three keys or more with the same modifiers, as the arrows, show
        // the modifiers once and then the keys.
        Look::Keys(keys)
            if keys.len() > 2
                && keys
                    .iter()
                    .all(|caps| caps[..caps.len() - 1] == keys[0][..keys[0].len() - 1]) =>
        {
            let shared = keys[0][..keys[0].len() - 1].to_vec();
            if !shared.is_empty() {
                out = out
                    .child(crate::settings::caps(shared, theme))
                    .child(faint("+"));
            }
            out = out.child(crate::settings::caps(
                keys.iter().filter_map(|caps| caps.last().cloned()),
                theme,
            ));
        }
        Look::Keys(keys) => {
            for (k, caps) in keys.iter().enumerate() {
                if k > 0 {
                    out = out.child(faint("or"));
                }
                out = out.child(crate::settings::caps(caps.iter().cloned(), theme));
            }
        }
        Look::Hold(caps) => {
            out = out
                .child(faint("hold"))
                .child(crate::settings::caps(caps.iter().cloned(), theme));
        }
        Look::Typed(marks, then) => {
            for (k, mark) in marks.iter().enumerate() {
                if k > 0 {
                    out = out.child(faint("or"));
                }
                out = out.child(crate::settings::caps([*mark], theme));
            }
            let then = match then {
                Then::Space => Some("Space"),
                Then::Enter => Some("Enter"),
                Then::Nothing => None,
            };
            if let Some(then) = then {
                out = out
                    .child(faint("then"))
                    .child(crate::settings::caps([then], theme));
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
            if group != Some(row.group) {
                group = Some(row.group);
                children.push(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .pt(px(if children.is_empty() { 4. } else { 12. }))
                        .pb(px(3.))
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.faint)
                        .child(row.group.title().to_uppercase())
                        .into_any_element(),
                );
            }
            let (hover, selected) = (theme.hover, theme.selected);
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
                    .min_h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .hover(move |s| s.bg(hover))
                    .when(keyed, |item| item.bg(selected))
                    .child(probe("keys-sheet-row", k))
                    .child(div().flex_1().min_w_0().truncate().child(row.name))
                    .child(look_caps(&row.look, &theme))
                    .into_any_element(),
            );
        }
        if listed.is_empty() {
            children.push(
                div()
                    .relative()
                    .px(px(8.))
                    .py(px(8.))
                    .text_color(theme.faint)
                    .child(probe("keys-sheet-empty", 0))
                    .child("No shortcut has that name or those keys")
                    .into_any_element(),
            );
        }
        div()
            .absolute()
            .top(px(48.))
            .bottom(px(48.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .items_start()
            .px(px(16.))
            .child(
                div()
                    .id("key-sheet")
                    .key_context(CONTEXT)
                    .on_action(
                        cx.listener(|sheet, _: &SheetNext, window, cx| sheet.step(1, window, cx)),
                    )
                    .on_action(
                        cx.listener(|sheet, _: &SheetPrev, window, cx| sheet.step(-1, window, cx)),
                    )
                    .on_action(
                        cx.listener(|_, _: &CloseKeys, _, cx| cx.emit(KeySheetEvent::Dismissed)),
                    )
                    .role(Role::Dialog)
                    .aria_label("Keyboard shortcuts")
                    .occlude()
                    .flex()
                    .flex_col()
                    .w(px(WIDTH))
                    .max_w_full()
                    .max_h_full()
                    .p(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .shadow_md()
                    .text_size(px(13.))
                    .text_color(theme.text)
                    .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(KeySheetEvent::Dismissed)))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(self.field.clone())
                            .child(probe("keys-sheet-field", 0)),
                    )
                    .child(div().flex_none().h(px(1.)).my(px(4.)).bg(theme.border))
                    .child(
                        div()
                            .id("key-sheet-list")
                            .role(Role::List)
                            .aria_label("Shortcuts")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(children),
                    ),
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
                    keys.push(part);
                }
            }
            rest = &rest[end..];
        }
        keys.sort();
        keys.dedup();
        keys
    }

    #[test]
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
        assert_eq!(keys(Group::Page, "Bold"), ["Ctrl+B"]);
        assert_eq!(keys(Group::General, "Keyboard shortcuts"), ["Ctrl+/", "F1"]);
        assert_eq!(keys(Group::Page, "Redo"), ["Ctrl+Y", "Ctrl+Shift+Z"]);
        // The rail's Ctrl+1 to Ctrl+4 first.
        assert_eq!(
            keys(Group::General, "New scratch note"),
            ["Ctrl+1", "Ctrl+N"]
        );
        // Its second form, `!`, would only repeat it.
        assert_eq!(keys(Group::Space, "Fit"), ["Shift+1"]);
        assert_eq!(keys(Group::Space, "Bring to front"), ["Ctrl+Shift+]"]);
        assert_eq!(keys(Group::Space, "Next box"), ["Tab"]);
        assert_eq!(keys(Group::Table, "Next cell"), ["Tab"]);
        assert_eq!(keys(Group::Space, "Note card\u{2026}"), ["N"]);
        assert_eq!(keys(Group::Space, "New box joined to it"), ["N"]);
        assert_eq!(keys(Group::Page, "Pen"), ["P"]);
        assert_eq!(
            keys(Group::Table, "Insert table row below"),
            ["Ctrl+Alt+Down"]
        );
        assert_eq!(keys(Group::Notes, "Rename note"), ["F2"]);
        assert_eq!(keys(Group::Space, "Write"), ["Enter"]);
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
        assert!(names("ctrl+b").contains(&"Bold"));
        assert!(names("zoom").contains(&"Zoom to it"));
        assert!(names("TABLE").contains(&"Next cell"), "by the group's name");
        assert!(names("nothing like this").is_empty());
    }

    #[test]
    fn a_tooltip_is_its_name_then_its_keys() {
        let keymap = keymap();
        let bold = [Way::Bound(boxed::<e::Bold>, PAGE)];
        assert_eq!(tip_text(&keymap, "Bold", &bold), "Bold \u{b7} Ctrl+B");
        let highlight = [Way::Bound(boxed::<e::HighlightText>, PAGE), TYPE_HIGHLIGHT];
        assert_eq!(
            tip_text(&keymap, "Highlight", &highlight),
            "Highlight \u{b7} Ctrl+Shift+H, or type ==text=="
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
