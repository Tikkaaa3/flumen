//! The editor for one Space, on Pages or on a canvas. One entity edits the
//! whole document. It reads the blocks from `Library` every frame and keeps
//! no copy.

mod alt_text;
mod callout;
mod canvas;
mod canvas_check;
mod canvas_export;
mod capture;
mod card_clip;
mod card_face;
mod code;
mod connect;
mod cover;
mod draw_prefs;
mod drawings;
mod drawn;
mod element;
mod embed;
mod find;
mod gone;
pub use find::{FindInNote, FindNext, FindPrev};
pub(crate) use ink::Tool as DrawTool;
pub(crate) use link::open as open_web;
pub use outline::{is_open as outline_open, toggle as toggle_outline};
pub use painter::{CHIP_PAD, CHIP_RADIUS};
mod fit;
pub mod icons;
mod image;
mod ink;
mod input;
mod intake;
mod joined;
mod layer_menu;
mod layout;
mod line_control;
mod link;
pub(crate) mod motion;
mod note_pick;
mod outline;
mod painter;
mod panel;
mod pick;
mod picks;
mod pointer;
mod replay;
mod rich_clip;
mod shape_link;
mod sketch;
mod snap;
mod surface;
mod table;
mod table_grips;
mod toolbar;
mod vim;

use crate::i18n::tr;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use flumen_model::{
    Block, BlockId, BlockKind, BoxId, DeleteBy, Document, Edit, InkAnchor, InkColor, InkWidth,
    InsertBy, Layout, Mark, MarkSet, Point as Caret, Rev, Selected, Selection, ShapeId, SpaceId,
    Stroke, StrokeId, StrokePlacement,
};
use gpui::{
    AnyWindowHandle, App, Bounds, ClipboardItem, Context, CursorStyle, Entity, ExternalPaths,
    FocusHandle, Focusable, KeyContext, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Role, ScrollEvent, SharedString, Subscription,
    Window, actions, div, point, prelude::*, px,
};

use crate::clock::Clock;
use crate::loads::LoadQueue;
use crate::platform::{KeyBinding, command_held, windows_keys};
use crate::report::{CanvasPaint, InkLine, InkReport, Measured, PageReport, PageSnapshot, Report};
use crate::shell::AppLibrary;
use crate::theme::Theme;
use canvas::Canvas;
pub use canvas_check::{
    ALONG, Crossing, NEAR, box_sizes, check_canvas, line_label_size, measure_box,
};
pub use canvas_export::{CanvasBackground, CardsShown, canvas_png, canvas_png_fit, canvas_svg};
use capture::Captures;
pub use capture::MoveCapture;
use card_face::CardFaces;
pub use draw_prefs::load as load_draw_prefs;
pub use draw_prefs::{
    dots as dots_shown, set_dots, set_snap, set_vim, snap as snapping, vim as vim_on,
};
pub use drawings::{ArtKind, ArtPaint, MarkArt, Record, drawings, pdf_art};
use element::DocumentElement;
pub use embed::card_shows;
pub use image::ImageFiles;
pub(crate) use image::decode as decode_image;
pub(crate) use image::upright as upright_image;
use ink::{
    Done, Draw, DrawStyle, Drawing as InkDrawing, Gesture, InkCache, Live, OnScreen,
    SIMPLIFY_TOLERANCE, Tool,
};
pub use intake::{canvas_image_width, page_image_width};
use layout::{Affinity, BlockLayout, Cache, Room};
use motion::{Dir, Unit};
use pointer::Pointer;
pub use replay::{
    EditorReplay, EditorStep, parse_step as parse_replay_step, step_kind as replay_step_kind,
};
pub use surface::{DETAILS_ROOM, card_edge};
use surface::{
    Drawable, Frame, InkMark, InkOn, InkOrigin, Landing, Metrics, Overlay, PagePoint, PageRect,
    Placed, PlacedInk, ScrollAnchor, Spot, Surface, Text, ViewMap,
};

pub use toolbar::dock as editor_dock;

/// How tall the plain strip a note space's head sits on is, in the Dock
/// style; with the Ribbon the head floats over the canvas.
pub const CANVAS_HEAD_STRIP: f32 = PAGE_BAR;
/// Where a note page's title row starts with the Ribbon, which leaves the
/// page no bar: just under the Ribbon.
const RIBBON_HEAD_TOP: Pixels = px(24.);
/// How tall a note page's bar is: the row its undo, zoom, star, Study,
/// Linked and `...` sit in, above the text, which never runs under them.
pub const PAGE_BAR: f32 = 42.;
/// Where the bar's row of controls sits from its top, centred in it.
pub const PAGE_BAR_ROW_TOP: f32 = (PAGE_BAR - toolbar::CLUSTER_ROW) / 2.;
pub use toolbar::{
    CLUSTER_RIGHT, CLUSTER_ROW, CLUSTER_TOP, Corner, PageAt, PaneDoes, PanePress, RIBBON_BUTTON,
    RIBBON_CORNER, RIBBON_COUNT_GAP, RIBBON_COUNT_PAD, RIBBON_DRAW_PAIRED, RIBBON_ICON,
    RIBBON_TEXT_SIZE, RIBBON_TIMER, RibbonCount, RibbonEnd, RibbonTarget, cluster, cluster_at,
    cluster_lifts, cluster_width, dock_width, history_at, history_width, page_label, ribbon_modes,
    ribbon_tools, zoom_dialog, zoom_width,
};

const CONTEXT: &str = "Editor";
/// Where undo and redo start from a bar's left edge.
const HISTORY_LEFT: f32 = 8.;
/// A note page's title row, in page units at 100%.
/// One line of it: the title's 34 px at a line height of 1.16, and each
/// further line it wraps to takes as much again.
pub const FLOW_TITLE_ROW_PX: f32 = 40.;
/// How far the note's own corner (star, Study, `...`) sits from the pane's
/// right, as the page places it.
const CORNER_RIGHT: f32 = 10.;
/// The editor's context on a canvas with no caret, where `Tab` and
/// `Shift+Tab` pick the boxes in turn.
const NO_CARET: &str = "Editor NoCaret";
/// The editor with the keys on a control drawn in it, such as the page bar's
/// Undo or a button over the cover: `Tab`, `Enter` and the arrows are then
/// the control's, and the note's shortcuts still work.
const ON_CONTROL: &str = "Editor OnControl";
/// Where the keys write and move the caret.
pub(crate) const TYPING: &str = "Editor && !OnControl";
/// The same with a connection picked, whose keys are plain letters that
/// typing never needs while a connection is picked.
const LINE_PICKED: &str = "Editor NoCaret LinePicked";
/// The same with one box picked.
const BOX_PICKED: &str = "Editor NoCaret BoxPicked";
/// The editor while the draw row is open.
const DRAW_ROW: &str = "Editor && DrawRow";
/// A note space with nothing to type into, where a letter opens the draw
/// row with that shape tool.
const TOOL_KEYS: &str = "Editor && ToolKeys";
/// A note space with nothing to type into and no click waiting for typing,
/// where `Shift+1` fits everything and `Shift+2` zooms to the pick.
const SPACE_KEYS: &str = "Editor && SpaceKeys";
/// `Ctrl+L` aiming a line from a picked box, where `N` makes a joined box.
const AIMING: &str = "Editor && Aiming";
/// How far `Alt+Left` and `Alt+Right` resize a box or an image, and with
/// `Shift`.
pub(crate) const RESIZE_STEP: f32 = 10.;
pub(crate) const RESIZE_FAR: f32 = 50.;
/// Shaping all 200 blocks of a 20-page document cold takes about 82 ms, so
/// a frame measures ahead of the view at most this long.
const MEASURE_BUDGET: Duration = Duration::from_millis(3);
/// How long a frame may measure toward a view the frontier holds back,
/// after a jump such as a cold `Ctrl+End`.
const CHASE_BUDGET: Duration = Duration::from_millis(8);
const WHEEL_LINE: Pixels = px(26.);
/// Windows scrolls this many lines per wheel notch unless the person
/// changed it.
pub const LINES_PER_NOTCH: f32 = 3.;
/// `Tab` off a list indents to the next multiple of this many spaces.
const TAB_STOP: usize = 4;
/// How far a pinch spreads or closes for a note page to step one zoom
/// level, as the pinch's summed scale.
const PAGE_PINCH_STEP: f32 = 0.12;
/// How much of the mouse's distance past the viewport edge a drag scrolls
/// per frame.
const DRAG_SCROLL: f32 = 0.25;

/// How far a wheel turn or a touchpad pan scrolls a note page sideways and
/// down. `Shift`+wheel, or a touchpad's sideways part, goes sideways. GPUI's
/// Windows backend already reports `Shift`+wheel as a sideways turn, so it
/// is read as one; only a `Shift`ed turn that came in upright is turned.
fn wheel_across(shift: bool, wheel: Point<Pixels>) -> (Pixels, Pixels) {
    match shift {
        true if wheel.x == px(0.) => (wheel.y, px(0.)),
        true => (wheel.x, px(0.)),
        false => (wheel.x, wheel.y),
    }
}

#[cfg(test)]
mod wheel_tests {
    use super::*;

    #[test]
    fn shift_and_the_wheel_scroll_a_note_page_sideways_as_windows_reports_them() {
        let turn = |x: f32, y: f32| point(px(x), px(y));
        assert_eq!(
            wheel_across(true, turn(-60., 0.)),
            (px(-60.), px(0.)),
            "Windows reports Shift+wheel sideways, and it scrolls sideways"
        );
        assert_eq!(wheel_across(true, turn(0., -60.)), (px(-60.), px(0.)));
        assert_eq!(wheel_across(false, turn(0., -60.)), (px(0.), px(-60.)));
        assert_eq!(
            wheel_across(false, turn(25., -10.)),
            (px(25.), px(-10.)),
            "a touchpad pans both ways at once"
        );
    }

    #[test]
    fn only_a_block_that_holds_the_caret_on_its_own_terms_gets_a_spare_line() {
        for kind in [
            BlockKind::Card,
            BlockKind::Code(flumen_model::CodeLang::Plain),
            BlockKind::Divider,
        ] {
            assert!(needs_end_line(kind), "{kind:?}");
        }
        for kind in [
            BlockKind::Paragraph,
            BlockKind::Heading(flumen_model::HeadingLevel::One),
            BlockKind::Bulleted,
            BlockKind::Check { done: false },
            BlockKind::Quote,
        ] {
            assert!(!needs_end_line(kind), "{kind:?}");
        }
    }
}

/// What the first frame shaped and how long that took, for
/// `--exit-after-first-frame`.
pub static FIRST_FRAME_SHAPING: OnceLock<(usize, Duration)> = OnceLock::new();

actions!(
    editor,
    [
        Left,
        Right,
        Up,
        Down,
        PageUp,
        PageDown,
        WordLeft,
        WordRight,
        Home,
        End,
        DocumentStart,
        DocumentEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectPageUp,
        SelectPageDown,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        SelectAll,
        Backspace,
        Delete,
        DeleteWordBack,
        DeleteWordForward,
        DeleteToLineStart,
        Newline,
        ToggleDone,
        Indent,
        Outdent,
        EditLink,
        Bold,
        Italic,
        InlineCode,
        HighlightText,
        StrikeText,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        ToggleDraw,
        LeaveDraw,
        WidthFine,
        WidthMedium,
        WidthBold,
        ColorInk,
        ColorRed,
        ColorBlue,
        ColorGreen,
        SelectPen,
        KeepTool,
        SelectEraser,
        SelectStrokeEraser,
        SelectLasso,
        SelectHighlighter,
        SelectRectangle,
        SelectDiamond,
        SelectEllipse,
        SelectLine,
        SelectArrow,
        BringForward,
        SendBack,
        BringToFront,
        SendToBack,
        GroupPick,
        UngroupPick,
        LockPick,
        ToggleGrid,
        ToggleSnap,
        MakeCloze,
        CopyStyle,
        PasteStyle,
        TrackLine,
        LineMenu,
        PickNext,
        PickPrev,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ConnectPick,
        StepTint,
        StepHeads,
        StepBorder,
        CopyCodeBlock,
        FitAll,
        ZoomToPick,
        WritePick,
        DeletePick,
        AimNewBox,
        AimNewCard,
        InsertRowAbove,
        InsertRowBelow,
        InsertColumnLeft,
        InsertColumnRight,
        DeleteTableRow,
        DeleteTableColumn,
        StepColumnAlign,
        ToggleHeaderRow,
        DeleteTable,
        MoveColumnLeft,
        MoveColumnRight,
        MoveRowUp,
        MoveRowDown,
        NoteCardPick,
        LinkCardForm,
        OpenPick,
    ]
);

/// Widens a picked box or image by this many units, or narrows it when
/// negative.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = editor, no_json)]
pub struct Resize(pub f32);

/// Moves a picked Pages image one block down, or up when false. On a note
/// space it makes a lone picked text box taller, or shorter when false.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = editor, no_json)]
pub struct MoveImage(pub bool);

/// Opens the draw row with a shape or line tool, from its letter.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = editor, no_json)]
pub struct QuickTool(pub Tool);

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    let context = Some(CONTEXT);
    let typing = Some(TYPING);
    cx.bind_keys([
        KeyBinding::new("left", Left, typing),
        KeyBinding::new("right", Right, typing),
        KeyBinding::new("up", Up, typing),
        KeyBinding::new("down", Down, typing),
        KeyBinding::new("pageup", PageUp, typing),
        KeyBinding::new("pagedown", PageDown, typing),
        KeyBinding::new("ctrl-left", WordLeft, typing),
        KeyBinding::new("ctrl-right", WordRight, typing),
        KeyBinding::new("home", Home, typing),
        KeyBinding::new("end", End, typing),
        KeyBinding::new("ctrl-home", DocumentStart, typing),
        KeyBinding::new("ctrl-end", DocumentEnd, typing),
        KeyBinding::new("shift-left", SelectLeft, typing),
        KeyBinding::new("shift-right", SelectRight, typing),
        KeyBinding::new("shift-up", SelectUp, typing),
        KeyBinding::new("shift-down", SelectDown, typing),
        KeyBinding::new("shift-pageup", SelectPageUp, typing),
        KeyBinding::new("shift-pagedown", SelectPageDown, typing),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, typing),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, typing),
        KeyBinding::new("shift-home", SelectHome, typing),
        KeyBinding::new("shift-end", SelectEnd, typing),
        KeyBinding::new("ctrl-shift-home", SelectDocumentStart, typing),
        KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, typing),
        KeyBinding::new("ctrl-a", SelectAll, typing),
        KeyBinding::new("backspace", Backspace, typing),
        KeyBinding::new("delete", Delete, typing),
        KeyBinding::new("ctrl-backspace", DeleteWordBack, typing),
        KeyBinding::new("ctrl-delete", DeleteWordForward, typing),
        KeyBinding::new("enter", Newline, typing),
        KeyBinding::new("ctrl-enter", ToggleDone, typing),
        KeyBinding::new("ctrl-b", Bold, context),
        // `Ctrl+K` stays the app's search.
        KeyBinding::new("ctrl-shift-k", EditLink, context),
        KeyBinding::new(
            "tab",
            Indent,
            Some("Editor && !NoCaret && !DrawRow && !OnControl"),
        ),
        KeyBinding::new(
            "shift-tab",
            Outdent,
            Some("Editor && !NoCaret && !DrawRow && !OnControl"),
        ),
        KeyBinding::new("tab", crate::keys::FocusNext, Some("Editor && OnControl")),
        KeyBinding::new("ctrl-i", Italic, context),
        KeyBinding::new("ctrl-`", InlineCode, context),
        KeyBinding::new("ctrl-shift-h", HighlightText, context),
        KeyBinding::new("ctrl-shift-x", StrikeText, context),
        KeyBinding::new("ctrl-c", Copy, context),
        KeyBinding::new("ctrl-x", Cut, context),
        KeyBinding::new("ctrl-v", Paste, context),
        KeyBinding::new("ctrl-z", Undo, context),
        // The later binding is the one the palette and the tooltips show.
        KeyBinding::new("ctrl-shift-z", Redo, context),
        KeyBinding::new("ctrl-y", Redo, context),
        KeyBinding::new("ctrl-d", ToggleDraw, context),
        KeyBinding::new("escape", LeaveDraw, context),
        KeyBinding::new("ctrl-shift-enter", TrackLine, context),
        KeyBinding::new("shift-f10", LineMenu, context),
        KeyBinding::new("menu", LineMenu, context),
        KeyBinding::new("alt-left", Resize(-RESIZE_STEP), context),
        KeyBinding::new("alt-right", Resize(RESIZE_STEP), context),
        KeyBinding::new("alt-shift-left", Resize(-RESIZE_FAR), context),
        KeyBinding::new("alt-shift-right", Resize(RESIZE_FAR), context),
        KeyBinding::new("alt-up", MoveImage(false), context),
        KeyBinding::new("alt-down", MoveImage(true), context),
        KeyBinding::new("ctrl-=", ZoomIn, context),
        KeyBinding::new("ctrl--", ZoomOut, context),
        KeyBinding::new("ctrl-0", ZoomReset, context),
        KeyBinding::new("tab", PickNext, Some("Editor && NoCaret")),
        KeyBinding::new("shift-tab", PickPrev, Some("Editor && NoCaret")),
        KeyBinding::new("ctrl-l", ConnectPick, Some("Editor && NoCaret")),
        // Windows may report `Shift+1` and `Shift+2` as the characters they
        // type, so both are bound; the later binding is the one the palette
        // and the menus show.
        KeyBinding::new("!", FitAll, Some(SPACE_KEYS)),
        KeyBinding::new("shift-1", FitAll, Some(SPACE_KEYS)),
        KeyBinding::new("@", ZoomToPick, Some(SPACE_KEYS)),
        KeyBinding::new("shift-2", ZoomToPick, Some(SPACE_KEYS)),
        KeyBinding::new("n", AimNewBox, Some(AIMING)),
        KeyBinding::new("f", AimNewCard, Some(AIMING)),
        KeyBinding::new("c", StepTint, Some("Editor && LinePicked")),
        KeyBinding::new("a", StepHeads, Some("Editor && LinePicked")),
        KeyBinding::new("b", StepBorder, Some("Editor && BoxPicked")),
        KeyBinding::new("ctrl-]", BringForward, context),
        KeyBinding::new("ctrl-[", SendBack, context),
        // Windows reports `Shift+]` as `}`, and other platforms as `shift-]`.
        KeyBinding::new("ctrl-shift-]", BringToFront, context),
        KeyBinding::new("ctrl-}", BringToFront, context),
        KeyBinding::new("ctrl-shift-[", SendToBack, context),
        KeyBinding::new("ctrl-{", SendToBack, context),
        KeyBinding::new("ctrl-g", GroupPick, context),
        KeyBinding::new("ctrl-shift-g", UngroupPick, context),
        KeyBinding::new("ctrl-shift-l", LockPick, context),
        KeyBinding::new("ctrl-'", ToggleGrid, context),
        KeyBinding::new("ctrl-shift-c", MakeCloze, context),
        KeyBinding::new("ctrl-alt-c", CopyStyle, context),
        KeyBinding::new("ctrl-alt-v", PasteStyle, context),
        // In a table: a column right or left of the caret's, a row below
        // or above it.
        KeyBinding::new("ctrl-alt-right", InsertColumnRight, context),
        KeyBinding::new("ctrl-alt-left", InsertColumnLeft, context),
        KeyBinding::new("ctrl-alt-down", InsertRowBelow, context),
        KeyBinding::new("ctrl-alt-up", InsertRowAbove, context),
        // While the draw row is open a letter takes a tool, and typing waits
        // for the row to close.
        KeyBinding::new("p", SelectPen, Some(DRAW_ROW)),
        KeyBinding::new("h", SelectHighlighter, Some(DRAW_ROW)),
        KeyBinding::new("e", SelectEraser, Some(DRAW_ROW)),
        KeyBinding::new("x", SelectStrokeEraser, Some(DRAW_ROW)),
        KeyBinding::new("s", SelectLasso, Some(DRAW_ROW)),
        KeyBinding::new("r", SelectRectangle, Some(DRAW_ROW)),
        KeyBinding::new("d", SelectDiamond, Some(DRAW_ROW)),
        KeyBinding::new("o", SelectEllipse, Some(DRAW_ROW)),
        KeyBinding::new("l", SelectLine, Some(DRAW_ROW)),
        KeyBinding::new("a", SelectArrow, Some(DRAW_ROW)),
        KeyBinding::new("tab", PickNext, Some(DRAW_ROW)),
        KeyBinding::new("shift-tab", PickPrev, Some(DRAW_ROW)),
        KeyBinding::new("q", KeepTool, Some(DRAW_ROW)),
        KeyBinding::new("r", QuickTool(Tool::Rectangle), Some(TOOL_KEYS)),
        KeyBinding::new("d", QuickTool(Tool::Diamond), Some(TOOL_KEYS)),
        KeyBinding::new("o", QuickTool(Tool::Ellipse), Some(TOOL_KEYS)),
        KeyBinding::new("a", QuickTool(Tool::Arrow), Some(TOOL_KEYS)),
        KeyBinding::new("l", QuickTool(Tool::Line), Some(TOOL_KEYS)),
        KeyBinding::new("n", NoteCardPick, Some(TOOL_KEYS)),
        KeyBinding::new("k", LinkCardForm, Some(TOOL_KEYS)),
    ]);
    find::bind_keys(cx);
}

/// What the corner's word count was counted from: the document as it was,
/// and the selection.
#[derive(Clone, Copy, PartialEq, Debug)]
struct WordsKey {
    rev: flumen_model::Rev,
    previewing: bool,
    selection: Option<Selection>,
}

/// What the text row's lit state was read from.
#[derive(Clone, Copy, PartialEq)]
struct BarKey {
    rev: Rev,
    previewing: bool,
    at: Selection,
    typing: Option<MarkSet>,
}

/// The text row's lit state, and what it was read from.
#[derive(Clone, Copy)]
struct BarTarget {
    key: BarKey,
    target: Option<toolbar::Target>,
}

/// A note page's words, and the selection's while there is one.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Words {
    all: usize,
    selected: Option<usize>,
}

impl std::fmt::Display for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let all = grouped(self.all);
        let text = match self.selected {
            Some(selected) => trn!(
                "{picked} of {count} word",
                "{picked} of {count} words",
                self.all,
                picked = grouped(selected),
                count = all
            ),
            None => trn!("{count} word", "{count} words", self.all, count = all),
        };
        f.write_str(&text)
    }
}

/// Whether a note page's last block of `kind` gets a spare line after it,
/// for a click below it or a step past its end: what holds the caret only
/// on its own terms.
fn needs_end_line(kind: BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Card
            | BlockKind::Code(_)
            | BlockKind::Image { .. }
            | BlockKind::Table(_)
            | BlockKind::Callout(_)
            | BlockKind::Divider
            | BlockKind::NoteCard { .. }
            | BlockKind::LinkCard
    )
}

/// `n` with a comma between each three digits, as `2,000`.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, c) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Paint may spend the measuring budgets and take a drag-scroll step. A
/// key handler or an IME query only needs a frame that matches the
/// document, so it does the required shaping and nothing more.
#[derive(Clone, Copy, PartialEq)]
enum PrepareMode {
    Paint,
    Query,
}

/// What a wheel turn or a pinch did, for `--report-latency`: scroll Pages
/// or pan a canvas, or zoom one.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Wheeled {
    Scroll,
    Zoom,
}

/// The first pass over a document that shapes every block.
struct Measuring {
    started: Instant,
    shaping: Duration,
    passes: u32,
}

/// A mouse drag that extends the selection by the unit its click chose.
struct Drag {
    unit: DragUnit,
    /// The unit under the first click, which the selection always keeps.
    first: (Caret, Caret),
    /// The mouse in window coordinates.
    position: Point<Pixels>,
}

#[derive(Clone, Copy, PartialEq)]
enum DragUnit {
    Char,
    Word,
    Block,
}

pub struct DocumentEditor {
    library: Entity<AppLibrary>,
    space: SpaceId,
    focus: FocusHandle,
    /// The caret and what it selects. `None` while a canvas has no caret.
    /// Pages always has one.
    selection: Option<Selection>,
    affinity: Affinity,
    /// The x Up and Down aim for, kept across vertical moves.
    goal_x: Option<Pixels>,
    /// The IME composition. Its text is real document text in one block.
    marked: Option<(Caret, Caret)>,
    /// Whether the editor is asking GPUI to end the platform's
    /// composition, as a press during one does.
    ending: crate::text_field::Ending,
    /// The view, composition, and selection the IME windows were last
    /// placed for.
    ime_placed: Option<(ViewMap, (Caret, Caret), Option<Selection>)>,
    /// Set by a mark shortcut with a collapsed caret (or on a canvas before a
    /// text box starts): the marks the next typed text takes.
    typing_marks: Option<MarkSet>,
    /// Pre-selected block kind on a canvas before typing creates a new box.
    pending_kind: BlockKind,
    /// The shape a double click on it waits to write a label for, and the
    /// pending click it set, which typing there starts the label from.
    pending_label: Option<(ShapeId, PagePoint)>,
    drag: Option<Drag>,
    resizing: Option<pick::ImageResize>,
    /// A Pages image pressed on, which a drag moves in the flow.
    image_move: Option<pick::ImageMove>,
    /// A picked image's alt text, while it is typed.
    alt_edit: Option<alt_text::AltEdit>,
    /// A link's address, while it is typed.
    link_edit: Option<link::LinkEdit>,
    /// The link under the pointer, which a tip names.
    hover_link: Option<link::HoverLink>,
    /// The offer to restore a note in the Trash, by its link.
    restore_offer: Option<link::RestoreOffer>,
    /// The note picker `[[` opened, while it is open.
    note_pick: Option<note_pick::NotePick>,
    /// The picker **Note card** opened, while it is open.
    card_pick: Option<embed::CardPick>,
    /// The **Link card...** form, while it is open.
    link_form: Option<embed::LinkForm>,
    /// The pages note cards show, as last laid out.
    card_previews: embed::CardPreviews,
    /// The find bar, while it is open.
    find: Option<find::NoteFind>,
    /// Set while draw mode is on.
    draw: Option<Draw>,
    /// Whether the toolbar shows its text row. Draw mode shows the draw
    /// row, and otherwise the main row shows.
    text_row: bool,
    /// Whether a shape or line tool stays after drawing one, the toolbar's
    /// lock. Otherwise one shape hands back to Select, with it picked.
    keep_tool: bool,
    /// The box last fitted to its text and the width that gave it, so
    /// typing faster than frames paint keeps it fitting. See `fit.rs`.
    fitted: Option<(BoxId, f32)>,
    /// The width each box had when Fit to text was turned on for it, which
    /// turning it off gives back. See `fit.rs`.
    unfit: HashMap<BoxId, f32>,
    /// Whether the toolbar's hand is the tool, so the left button pans a
    /// note space.
    hand: bool,
    /// Where the window's pointer is, for the checklist lines' task
    /// buttons. `None` once it has left the window.
    pointer: Option<Point<Pixels>>,
    style: DrawStyle,
    layouts: Cache,
    inks: InkCache,
    /// The eraser's cut pieces and a resize or turn on the way, kept while
    /// they stay the same.
    previews: ink::PreviewInk,
    /// The highlighter stroke being drawn.
    live_band: ink::LiveBand,
    /// The paths of the shapes in view.
    shape_cache: drawn::ShapeCache,
    /// Every line's path.
    curves: connect::Curves,
    /// A handle of the pick being dragged.
    pick_drag: Option<picks::PickDrag>,
    /// The drawing settings panel.
    panel: panel::Panel,
    /// The sheets of a Pages Space.
    surface: Surface,
    /// Where a canvas is viewed and what the pointer does on it. `Some`
    /// exactly when the Space is a canvas, which a Space stays for its life.
    canvas: Option<Canvas>,
    /// The capture menu and what the last capture action did. `Some`
    /// exactly when the Space is the Inbox, the only Space whose lines are
    /// captures.
    captures: Option<Captures>,
    /// What the note's cards show: their faces, and which one is written in.
    cards: CardFaces,
    /// Active 150 ms completion pop animations for newly checked checklist
    /// items. Pruned automatically when settled so idle CPU stays at zero.
    check_pops: HashMap<BlockId, Instant>,
    /// Code blocks' colours and the language picker.
    code: code::Code,
    /// The open right-click menu, if one is open.
    layer_menu: Option<layer_menu::EditorMenu>,
    /// A table's column, row, or whole, picked by its grip.
    table_pick: Option<table_grips::TablePick>,
    /// A table grip pressed on, which a drag moves its column or row by.
    grip_drag: Option<table_grips::GripDrag>,
    /// The table handles the last frame showed, which a screen reader
    /// finds as buttons where they paint.
    grip_nodes: Vec<(BlockId, table_grips::Grip, Bounds<Pixels>, Bounds<Pixels>)>,
    /// The line controls the last frame showed, by where they paint, for
    /// their tooltips.
    line_nodes: Vec<(line_control::Control, Bounds<Pixels>)>,
    /// The menu of callout looks, and the toolbar button it opens from.
    looks: callout::Looks,
    /// A note page's middle-click autoscroll, while one runs.
    auto: Option<crate::autoscroll::Autoscroll>,
    images: image::Images,
    intakes: intake::Intakes,
    answered_pick: Option<Vec<std::path::PathBuf>>,
    /// What the last action did, at the foot, with the token of its
    /// countdown.
    status: Option<(capture::Did, u64)>,
    status_token: u64,
    /// The last placement, for hit-testing and IME bounds.
    frame: Option<Rc<Frame>>,
    view: ViewMap,
    /// Where Pages is scrolled.
    scroll: ScrollAnchor,
    /// The block `scroll` names and its revision when `scroll` was taken.
    scroll_from: Option<(BlockId, Rev)>,
    /// A note page's own zoom, which goes with the note into any pane, so
    /// a narrower pane shows less of the sheet, never a smaller copy.
    page_zoom: f32,
    /// The page x at a note page's left edge while its sheet is wider than
    /// the pane, which scrolls sideways.
    page_left: Pixels,
    /// Whether a pane narrower than the sheet at the note's zoom shows it at
    /// fit width. On when the note opens, off once it is zoomed by hand, and
    /// on again with `Ctrl+0` or the pill's Fit. It is never saved, and fit
    /// width never changes `page_zoom`.
    page_fit: bool,
    /// The part of a zoom step the wheel with `Ctrl` or a pinch has turned
    /// on a note page and not yet taken.
    page_notches: f32,
    /// Keeps a touchpad's two-finger scroll on a note page to the axis it
    /// started on, as a page reads best; the canvas pans freely instead.
    page_rail: gpui::OngoingScroll,
    /// The cover the last layout made room for above the title.
    cover_shown: Option<flumen_model::Cover>,
    /// Whether the picture behind the page's bar is light at its left end
    /// and at its right, as the cover's paint last measured it.
    cover_tone: cover::ToneCache,
    /// Reposition, while it runs.
    cover_edit: Option<cover::CoverEdit>,
    /// The keys of Reposition, on its Cancel and Save.
    cover_keys: FocusHandle,
    /// The outline, which takes the keys as they open it.
    outline_keys: FocusHandle,
    /// Whether the Zoom dialog, from the zoom's percent, is open.
    zoom_menu: bool,
    /// Whether the last frame showed the note page at fit width.
    page_fitted: bool,
    /// How many lines a note page's head row of tags wrapped to when the
    /// page last drew it, so the first sheet keeps room for each.
    head_rows: usize,
    /// How many lines a note page's title wrapped to when the page last
    /// drew it, so the first sheet keeps room for each.
    head_title_lines: usize,
    /// Whether a note page's head shows its details line, which its `v`
    /// opens, so the page keeps room for it.
    head_details: bool,
    /// How wide the note's own corner is (star, Study, Linked, `...`), as
    /// the page last measured it, which the undo and zoom pill sits left
    /// of, or under when the pane is too narrow for both in one row.
    corner_width: f32,
    /// How far a note page's bar has slid away as the page scrolls down.
    bar_slide: crate::motion::BarSlide,
    /// Whether the pane last held the page bar shown: a menu, panel or
    /// picker from it is open.
    bar_held: bool,
    /// Hold the bar's undo and redo, and its zoom, so a key on one keeps
    /// the bar shown.
    bar_keys: [FocusHandle; 2],
    /// Where on its thumb a drag holds the sideways scrollbar.
    sideways_grab: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    /// The note page's scrollbar down its right edge, across frames.
    page_scrollbar: std::rc::Rc<crate::scrollbar::State>,
    /// The empty paragraph made below a note page's last card, image, or
    /// code, which goes again when the caret leaves it empty.
    end_line: Option<BlockId>,
    /// Set by edits and caret moves: the next frame scrolls the caret into
    /// view.
    reveal: bool,
    /// Set with `reveal` by a jump to a search match: the reveal centres
    /// the caret on Pages, and the caret's box on a canvas.
    centre: bool,
    /// Set by `jump_to` or `caret_at_line_end` so a Canvas jump plays a smooth
    /// 165 ms ease-out camera tween (while typing and normal caret movement
    /// never animate).
    jump_tween: bool,
    measuring: Option<Measuring>,
    /// When the input being handled reached the editor.
    input_at: Option<Instant>,
    /// Inputs that changed the document and wait for the frame that draws
    /// them, for `--report-latency`.
    undrawn: Vec<Instant>,
    /// When the last frame that asked for the next one started, for
    /// `--report-latency`.
    asked_at: Option<Instant>,
    /// Set by a wheel turn until the next frame starts, and when the last
    /// frame that followed a wheel turn started, for `--report-latency`.
    wheeled: Option<Wheeled>,
    wheel_frame: Option<(Instant, Wheeled)>,
    wants_next_frame: bool,
    /// Sees every keystroke before its binding runs, so a key that moves
    /// the caret or undoes also drops the lasso's selection.
    _keys: Subscription,
    /// Vim mode's state on this page, when the setting is on.
    vim: vim::Vim,
    /// The text the platform sends after a keystroke Vim took, which is
    /// not typed.
    vim_swallow: Option<String>,
    _vim_blur: Subscription,
    _vim_off: Subscription,
    /// Sees the window go inactive, which keeps the editor's focus but
    /// sends the key-up that ends a `Space` pan to another window.
    _activation: Subscription,
    /// Set for a PDF note's marks, which its PDF pane shows over its pages:
    /// the pane sets the view, routes the pointer, and paints the paper.
    pdf: bool,
    /// While split, the pane the note shows in and whether it holds the
    /// keys, whose icon the strip paints before the zoom.
    pub pane_mark: Option<(crate::tabs::Pane, bool)>,
    /// The pane shows an earlier version of the note, which takes no edits,
    /// so it gets no toolbar and no undo and zoom.
    pub in_history: bool,
    /// The page the view is at on a note page, as the last frame laid it
    /// out, which the pane's corner shows.
    page_now: Option<surface::PageNumber>,
    /// The note page's words, and the selection's while there is one, as
    /// the pane's corner says them, kept until the document or the
    /// selection changes, since the corner is built several times a frame.
    words_now: Option<(WordsKey, Words)>,
    /// Whether the words fit in the corner, as the last frame found.
    words_fit: bool,
    /// Whether the last Dock drawn for this editor took two lines, in a
    /// pane too narrow for one. The Dock is drawn by the pane, so this is
    /// set while it reads the editor.
    dock_two: std::cell::Cell<bool>,
    /// The text row's target, kept for the document revision, selection,
    /// and typing marks it was read for, since the bar state is read
    /// several times a frame and a huge selection is slow to read.
    bar_target: std::cell::Cell<Option<BarTarget>>,
    /// Where the last frame painted the note, so the note stays still on
    /// screen as the Ribbon's lines come and go above it, and how far they
    /// have moved the view's top down so far.
    painted_at: Option<Bounds<Pixels>>,
    shifted: Pixels,
}

impl Drop for DocumentEditor {
    fn drop(&mut self) {
        crate::report::LIVE_EDITORS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl DocumentEditor {
    /// The document must be in memory. `Library` never evicts one, so it
    /// stays there for the editor's life. Pages opens with the caret at the
    /// start, and a canvas with no caret where it was last viewed.
    pub fn new(
        library: Entity<AppLibrary>,
        moves: Entity<LoadQueue<MoveCapture>>,
        space: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let document = library
            .read(cx)
            .shown(space)
            .expect("the editor opens a loaded document");
        let (selection, canvas) = match document.layout() {
            Layout::Pages => {
                let start = document
                    .start()
                    .expect("a Pages document always holds a block");
                (Some(Selection::caret(start)), None)
            }
            // A PDF note's marks sit on its pages as on a note space, and
            // its pane sets the view.
            Layout::Canvas | Layout::Pdf => (None, Some(Canvas::open(document.view()))),
        };
        let pdf = document.layout() == Layout::Pdf;
        // A PDF's pane sets its view, so it is never fitted to its marks.
        let canvas = canvas.map(|mut canvas| {
            if pdf {
                canvas.fit_first = canvas::FitFirst::Off;
            }
            canvas
        });
        crate::report::LIVE_EDITORS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _activation = cx.observe_window_activation(window, |editor, window, cx| {
            if !window.is_window_active() && editor.loaded(cx) {
                editor.end_space_pan(cx);
            }
        });
        let captures = (space == SpaceId::INBOX).then(|| Captures::new(moves, cx));
        cx.on_release(|editor: &mut DocumentEditor, cx| {
            editor.images.orphan(cx);
            editor.vim_let_go(cx);
        })
        .detach();
        let images = image::Images::new(
            cx.try_global::<image::ImageFiles>()
                .map(|files| files.0.clone()),
        );
        let focus_for_vim = cx.focus_handle().tab_stop(true);
        let mut editor = DocumentEditor {
            library,
            space,
            focus: focus_for_vim.clone(),
            selection,
            affinity: Affinity::Downstream,
            goal_x: None,
            marked: None,
            ending: crate::text_field::Ending::default(),
            ime_placed: None,
            typing_marks: None,
            pending_kind: BlockKind::Paragraph,
            pending_label: None,
            drag: None,
            resizing: None,
            image_move: None,
            alt_edit: None,
            link_edit: None,
            hover_link: None,
            restore_offer: None,
            note_pick: None,
            card_pick: None,
            link_form: None,
            card_previews: embed::CardPreviews::default(),
            find: None,
            draw: None,
            text_row: false,
            keep_tool: false,
            fitted: None,
            unfit: HashMap::new(),
            hand: false,
            pointer: None,
            style: draw_prefs::style(cx),
            layouts: Cache::default(),
            inks: InkCache::default(),
            previews: ink::PreviewInk::default(),
            live_band: ink::LiveBand::default(),
            shape_cache: drawn::ShapeCache::default(),
            curves: connect::Curves::default(),
            pick_drag: None,
            panel: panel::Panel::default(),
            surface: Surface::a4(),
            canvas,
            captures,
            cards: CardFaces::default(),
            check_pops: HashMap::new(),
            code: code::Code::default(),
            layer_menu: None,
            table_pick: None,
            grip_drag: None,
            grip_nodes: vec![],
            line_nodes: vec![],
            looks: callout::Looks::new(cx),
            auto: None,
            images,
            intakes: intake::Intakes::default(),
            answered_pick: None,
            status: None,
            status_token: 0,
            frame: None,
            view: ViewMap::default(),
            scroll: ScrollAnchor::Start,
            scroll_from: None,
            page_zoom: 1.,
            page_left: px(0.),
            page_fit: true,
            page_notches: 0.,
            page_rail: gpui::OngoingScroll::default(),
            cover_shown: None,
            cover_tone: Default::default(),
            cover_edit: None,
            cover_keys: cx.focus_handle().tab_stop(true),
            outline_keys: cx.focus_handle(),
            zoom_menu: false,
            page_fitted: false,
            head_rows: 1,
            head_title_lines: 1,
            head_details: false,
            corner_width: 0.,
            bar_slide: Default::default(),
            bar_held: false,
            bar_keys: [cx.focus_handle(), cx.focus_handle()],
            sideways_grab: Default::default(),
            page_scrollbar: Default::default(),
            end_line: None,
            reveal: false,
            centre: false,
            jump_tween: false,
            measuring: Some(Measuring {
                started: Instant::now(),
                shaping: Duration::ZERO,
                passes: 0,
            }),
            input_at: None,
            undrawn: vec![],
            asked_at: None,
            wheeled: None,
            wheel_frame: None,
            wants_next_frame: false,
            _keys: Self::watch_keys(window.window_handle(), cx),
            vim: vim::Vim::default(),
            vim_swallow: None,
            _vim_blur: cx.on_blur(&focus_for_vim, window, |editor, _, cx| {
                // The IME commits into whatever takes the focus, so the
                // composition here is over and its text stays as it is,
                // plain in a note Connect copies into AI apps.
                editor.end_composition(cx);
                editor.vim_blur(cx)
            }),
            _vim_off: cx.observe_global::<draw_prefs::DrawPrefs>(|editor, cx| {
                if !vim_on(cx) {
                    editor.vim_let_go(cx);
                }
            }),
            _activation,
            pdf,
            pane_mark: None,
            in_history: false,
            page_now: None,
            words_now: None,
            words_fit: true,
            dock_two: std::cell::Cell::new(false),
            bar_target: std::cell::Cell::new(None),
            painted_at: None,
            shifted: px(0.),
        };
        // A page whose head stands for its first heading opens on the line
        // after it.
        if let Some(selection) = editor.selection {
            editor.selection = Some(editor.past_title(selection, cx));
        }
        editor
    }

    /// Where a note page's name floats on its first sheet, from the
    /// editor's top left, with the row's width and the zoom, as the next
    /// frame will draw it. The scroll is read now, so the name moves with a
    /// wheel in the same frame as the text. `None` on a canvas, and before
    /// the first frame.
    pub fn sheet_head(&self) -> Option<(Point<Pixels>, Pixels, f32)> {
        let frame = self.frame.as_ref()?;
        let (at, width) = frame.head()?;
        let view = self.view.at(frame.resolve(self.scroll)?);
        let origin = view.viewport().origin;
        let at = view.to_window(at);
        let zoom = view.zoom();
        Some((point(at.x - origin.x, at.y - origin.y), width * zoom, zoom))
    }

    /// A named note page's first block when it is a heading that says the
    /// note's title, with a line after it: the head's title stands for it,
    /// so the page leaves it out. It stays in the note, so an export, the
    /// note's history, agents, and undo see it as it is. `None` on a note
    /// space or a PDF, for a note named after its first line, and once the
    /// heading or the title says anything else.
    pub(super) fn title_block(&self, cx: &App) -> Option<BlockId> {
        if self.canvas.is_some() {
            return None;
        }
        let library = self.library.read(cx);
        let space = library.space(self.space)?;
        if space.auto_title() {
            return None;
        }
        let doc = library.shown(self.space)?;
        doc.get(1)?;
        doc.title_heading(space.title()?.as_str())
    }

    /// `selection` with each end out of the hidden title heading
    /// (`title_block`): an end there goes to the start of the line after
    /// it, so no click, key, undo, or find leaves the caret in text that
    /// isn't shown.
    fn past_title(&self, selection: Selection, cx: &App) -> Selection {
        let Some(hidden) = self.title_block(cx) else {
            return selection;
        };
        let doc = self.document(cx);
        let Some(next) = doc.index_of(hidden).and_then(|ix| doc.get(ix + 1)) else {
            return selection;
        };
        let out = |at: flumen_model::Point| match at.block == hidden {
            true => flumen_model::Point {
                block: next.id(),
                offset: 0,
            },
            false => at,
        };
        Selection {
            anchor: out(selection.anchor),
            head: out(selection.head),
        }
    }

    /// How many lines the head row of tags wrapped to, as the page last
    /// told it.
    pub fn head_rows(&self) -> usize {
        self.head_rows
    }

    /// How many lines the note page's title wrapped to when it last drew.
    pub fn head_title_lines(&self) -> usize {
        self.head_title_lines
    }

    /// Tells the editor how many lines the title wrapped to, so the first
    /// sheet keeps room for each. Whether it changed.
    pub fn set_head_title_lines(&mut self, lines: usize) -> bool {
        let lines = lines.max(1);
        let changed = lines != self.head_title_lines;
        self.head_title_lines = lines;
        changed
    }

    /// Tells the editor whether the head shows its details line. Whether
    /// it changed.
    pub fn set_head_details(&mut self, open: bool) -> bool {
        let changed = open != self.head_details;
        self.head_details = open;
        changed
    }

    /// Whether the head shows its details line, as the page last told it.
    pub fn head_details(&self) -> bool {
        self.head_details
    }

    /// How wide the note's own corner was, as the page last measured it.
    pub fn corner_width(&self) -> f32 {
        self.corner_width
    }

    /// Tells the editor how wide the note's own corner is. Whether it
    /// changed.
    pub fn set_corner_width(&mut self, width: f32) -> bool {
        let changed = (width - self.corner_width).abs() > 0.5;
        if changed {
            self.corner_width = width;
        }
        changed
    }

    /// Whether the undo and zoom pill sits under the note's corner, as a
    /// pane too narrow for both in one row has it.
    fn cluster_stacked(&self) -> bool {
        if crate::theme::ribbon() || self.in_history || self.pdf {
            return false;
        }
        let pane = f32::from(self.view.viewport().size.width);
        let corner = self.corner();
        // Undo and redo at the bar's left end, the zoom left of the note's
        // own corner at its right.
        let row = toolbar::history_width(&corner) + toolbar::zoom_width(&corner, false);
        // The design keeps the bar one row in a narrow pane, its counts
        // dropping their words; only a pane too narrow for the row stacks.
        pane > 0. && row + self.corner_width + 40. > pane
    }

    /// Where a note page's title row starts on its sheet: under the
    /// page's bar, as far down the pane as it always sat, or under one row
    /// of the pane's floating controls where there is no bar. The bar lies
    /// over the page's top, which keeps the bar's room at every zoom, so
    /// the bar sliding away moves no text. Under a cover, just under the
    /// cover's foot, the bar lying on the cover.
    fn head_top(&self) -> Pixels {
        let room = self.bar_room();
        if self.cover_shown.is_some() {
            return self.cover_foot() + px(cover::COVER_GAP);
        }
        match self.page_bar_height() {
            Some(_) => surface::FLOW_HEAD_TOP - px(PAGE_BAR) + room,
            // With the Ribbon the page keeps no bar: the title sits just
            // under the Ribbon.
            None if crate::theme::ribbon() && !self.in_history => RIBBON_HEAD_TOP,
            None => surface::FLOW_HEAD_TOP,
        }
    }

    /// Where a cover starts down the page, in page units: at the page's
    /// top, under the bar that lies on it, or with the Ribbon under the
    /// page's bar, which keeps its own ground there.
    pub(super) fn cover_start(&self) -> Pixels {
        match crate::theme::ribbon() {
            true => self.bar_room(),
            false => px(0.),
        }
    }

    /// How far down the page a cover reaches from the page's top, in page
    /// units: `COVER_HEIGHT` under the bar that lies on it, or at a small
    /// zoom enough for the bar, the cover's fade and a strip of picture
    /// between them; with the Ribbon, `COVER_HEIGHT` under the page's bar.
    pub(super) fn cover_foot(&self) -> Pixels {
        let room = self.bar_room();
        match crate::theme::ribbon() {
            true => room + px(cover::COVER_HEIGHT),
            false => px(cover::COVER_HEIGHT).max(room + px(cover::COVER_FADE + cover::COVER_CLEAR)),
        }
    }

    /// Whether the note page's bar lies on its cover this frame: the page
    /// is at or near its top, so the picture, not its fade, is behind the
    /// whole bar. The bar then has no ground of its own and its controls
    /// are drawn for a picture. Never with the Ribbon, which keeps its own
    /// ground.
    pub fn bar_on_cover(&self) -> bool {
        let Some(bar) = self.page_bar_height() else {
            return false;
        };
        if self.cover_shown.is_none() || crate::theme::ribbon() {
            return false;
        }
        let zoom = self.view.zoom();
        let scrolled = self
            .frame
            .as_ref()
            .and_then(|frame| frame.resolve(self.scroll))
            .map_or(0., |top| f32::from(top) * zoom);
        let picture = f32::from(self.cover_foot()) * zoom - cover::COVER_FADE * zoom;
        scrolled <= PAGE_BAR && scrolled + bar <= picture
    }

    /// What the note page's bar lies on this frame: `None` off the cover,
    /// else how light the picture is behind its left and right ends.
    pub fn bar_glass(&self) -> Option<cover::CoverTone> {
        self.bar_on_cover()
            .then(|| cover::tone_of(&self.cover_tone))
    }

    /// The room a note page keeps at its top for its bar, in page units.
    fn bar_room(&self) -> Pixels {
        let zoom = surface::clamp_page_zoom(self.page_zoom);
        px(self.page_bar_height().unwrap_or(0.) / zoom)
    }

    /// How far up the note page's bar sits this frame, slid away as the
    /// page scrolls down: 0 while it shows in full.
    pub fn bar_shift(&self) -> f32 {
        self.page_bar_height()
            .map_or(0., |bar| bar * self.bar_slide.away())
    }

    /// How much of the pane's top the note page's bar covers this frame.
    fn bar_cover(&self) -> f32 {
        self.page_bar_height()
            .map_or(0., |bar| bar - self.bar_shift())
    }

    /// Settles where the note page's bar is this frame, before the pane
    /// draws it: away while the page scrolls down, back as it scrolls up or
    /// reaches its top, and shown while the pointer is in its strip, a key
    /// is on one of its controls, the Zoom dialog is open, or the page holds
    /// it (`held`: a menu, panel or picker from the bar). It never slides on
    /// a note space or a PDF's marks, or with the Ribbon, which holds the
    /// tools.
    pub fn settle_bar(&mut self, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.page_bar_height().is_none() || crate::theme::ribbon() {
            self.bar_slide.show();
            return;
        }
        self.bar_held = held;
        let was = self.bar_slide.away();
        if let Some(top) = self
            .frame
            .as_ref()
            .and_then(|frame| frame.resolve(self.scroll))
        {
            let zoom = self.view.zoom();
            self.bar_slide.scrolled(f32::from(top) * zoom, zoom);
        }
        let held = held
            || self.zoom_menu
            || self
                .bar_keys
                .iter()
                .any(|keys| keys.contains_focused(window, cx));
        let moving = self.bar_slide.settle(held, Instant::now());
        crate::motion::redraw_bar(moving || self.bar_slide.away() != was, window);
    }

    /// Tells the bar whether the pointer at `at` in the window is in its
    /// strip at the pane's top.
    fn point_bar(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.page_bar_height().is_none() {
            return;
        }
        let view = self.view.viewport();
        let inside = at.y >= view.top()
            && at.y < view.top() + px(PAGE_BAR)
            && at.x >= view.left()
            && at.x < view.right();
        if self.bar_slide.point(inside) {
            cx.notify();
        }
    }

    /// How tall the note page's bar is, which holds the page's controls
    /// above its text: one row, or two while the pane is too narrow for
    /// both its undo and zoom and the note's own corner. `None` on a note
    /// space, a PDF, and in History, and always in the Ribbon style, as the
    /// Ribbon holds every control of the note it acts on.
    pub fn page_bar_height(&self) -> Option<f32> {
        if self.canvas.is_some() || self.pdf || self.in_history || crate::theme::ribbon() {
            return None;
        }
        Some(match self.cluster_stacked() {
            true => PAGE_BAR + toolbar::CLUSTER_ROW + 6.,
            false => PAGE_BAR,
        })
    }

    /// The note page's bar: the page's own ground, with a hairline under
    /// it once the text has scrolled up beneath it. It lies over the page's
    /// top, and slides up out of the pane as the page scrolls down.
    fn page_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let height = self.page_bar_height()?;
        let scrolled = self
            .frame
            .as_ref()
            .and_then(|frame| frame.resolve(self.scroll))
            .is_some_and(|top| top > px(0.5));
        // On the cover the bar has no ground and no line: the picture shows
        // through, its shade under the bar's controls.
        let on_cover = self.bar_on_cover();
        let ground = match on_cover {
            true => gpui::transparent_black(),
            false => theme.background,
        };
        Some(
            div()
                .id("page-bar")
                .group("page-bar")
                .occlude()
                .absolute()
                .top(px(-self.bar_shift()))
                .left_0()
                .right_0()
                .h(px(height))
                .bg(ground)
                // Under the bar the pointer keeps it shown.
                .on_mouse_move(cx.listener(|editor, _: &gpui::MouseMoveEvent, _, cx| {
                    if editor.bar_slide.point(true) {
                        cx.notify();
                    }
                }))
                .border_b_1()
                .border_color(match scrolled && !on_cover {
                    true => theme.border,
                    false => ground,
                })
                // The wheel over the bar scrolls the page under it.
                .on_scroll(
                    cx.listener(|editor, event: &ScrollEvent, _, cx| {
                        editor.scroll_wheel(event, cx)
                    }),
                )
                .children(self.add_cover_button(theme, cx)),
        )
    }

    /// Tells the editor how many lines the head row of tags wrapped to, so
    /// the first sheet keeps room for each. Whether it changed.
    pub fn set_head_rows(&mut self, rows: usize) -> bool {
        let rows = rows.max(1);
        let changed = rows != self.head_rows;
        self.head_rows = rows;
        changed
    }

    /// Where the name floats in the window this frame, once the editor's
    /// prepaint has placed it, for `--report-pages`.
    pub(super) fn report_head(&self, cx: &mut App) {
        let Some(frame) = self.frame.as_ref() else {
            return;
        };
        let Some((at, _)) = frame.head() else { return };
        let Some(resolved) = frame.resolve(self.scroll) else {
            return;
        };
        let at = self.view.at(resolved).to_window(at);
        crate::report::SplitReport::head(cx, self.space, f32::from(at.x), f32::from(at.y));
    }

    /// A note page's own zoom, which the tabs file keeps for it. `None` on
    /// a note space, whose view the library keeps, and on a PDF's marks.
    pub fn page_zoom(&self) -> Option<f32> {
        self.canvas.is_none().then_some(self.page_zoom)
    }

    /// The scrollbar along a note page's bottom, while its sheet is wider
    /// than the pane. It reads the view this frame's layout made, since it
    /// is laid out after the page, and moves the sheet's left edge in view.
    fn sideways_bar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.canvas.is_some() {
            return None;
        }
        let (read, write) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::sideways::bar(
            move |cx| {
                let editor = read.upgrade()?;
                let editor = editor.read(cx);
                editor.surface.across(&editor.view)
            },
            move |left, cx| {
                if let Some(editor) = write.upgrade() {
                    editor.update(cx, |editor, cx| {
                        editor.page_left = px(left);
                        cx.notify();
                    });
                }
            },
            self.sideways_grab.clone(),
        ))
    }

    /// The slim scrollbar down a note page's right edge, under its bar:
    /// how far down the page the view is and how long the page is, kept
    /// clear of the Dock's room at the foot. A drag or a press on its track
    /// moves the view there.
    fn page_scrollbar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.canvas.is_some() {
            return None;
        }
        let top = px(self.bar_cover());
        let (read, write) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::scrollbar::bar(
            top,
            move |cx| {
                let editor = read.upgrade()?;
                let editor = editor.read(cx);
                let frame = editor.frame.as_ref()?;
                let view = &editor.view;
                let foot = view.page_length(editor.foot_room());
                Some(crate::scrollbar::Along {
                    from: 0.,
                    to: f32::from(frame.height() + foot),
                    top: f32::from(view.top()),
                    span: f32::from(view.height()),
                })
            },
            move |top, cx| {
                if let Some(editor) = write.upgrade() {
                    editor.update(cx, |editor, cx| {
                        let Some(frame) = &editor.frame else {
                            return;
                        };
                        editor.scroll = frame.capture(px(top));
                        editor.wheeled = Some(Wheeled::Scroll);
                        cx.notify();
                    });
                }
            },
            self.page_scrollbar.clone(),
        ))
    }

    /// Sets a note page's zoom, keeping the caret in view.
    pub fn set_page_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let zoom = surface::clamp_page_zoom(zoom);
        if self.canvas.is_some() || zoom == self.page_zoom {
            return;
        }
        self.page_zoom = zoom;
        self.reveal = true;
        self.wheeled = Some(Wheeled::Zoom);
        cx.notify();
    }

    /// Where a note page opens: at its kept zoom, else at the zoom that
    /// fits its sheet in `width`, the content area's, up to 100%.
    pub fn open_page_zoom(&mut self, kept: Option<f32>, _width: Pixels) {
        // The page flows to the pane's width, so it opens at 100%.
        self.page_zoom = surface::clamp_page_zoom(kept.unwrap_or(1.));
    }

    // ---- On a PDF page --------------------------------------------------

    /// Whether this edits a PDF note's marks.
    pub fn is_pdf(&self) -> bool {
        self.pdf
    }

    /// The view's top-left corner in canvas units and its zoom.
    pub fn pdf_view(&self) -> Option<([f32; 2], f32)> {
        let view = &self.canvas.as_ref()?.view;
        Some((view.corner_coords(), view.zoom()))
    }

    /// The PDF pane moved its pages: the marks follow.
    pub fn set_pdf_view(&mut self, corner: [f32; 2], zoom: f32) {
        if let Some(canvas) = &mut self.canvas {
            canvas.cancel_tween();
            canvas.view.set(corner, zoom);
        }
    }

    /// The PDF pane's pointer moved, which the marks follow as their own.
    pub fn pdf_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mouse_move(event, window, cx);
    }

    /// The PDF pane's left button went up.
    pub fn pdf_mouse_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mouse_up(window, cx);
    }

    /// Whether draw mode is on.
    pub fn is_drawing(&self) -> bool {
        self.draw.is_some()
    }

    /// Whether the toolbar's text row shows, the text tool on a PDF page.
    pub fn types_notes(&self) -> bool {
        self.text_row
    }

    /// Only the keys of the editor's own window: what is typed in the
    /// companion's bar is never the editor's.
    fn watch_keys(home: AnyWindowHandle, cx: &mut Context<Self>) -> Subscription {
        let editor = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != home {
                return;
            }
            if let Some(editor) = editor.upgrade()
                && editor.read(cx).loaded(cx)
            {
                // The hex field's keys are its own. Any of them would drop
                // the pick, and the field with it.
                if editor.read(cx).typing_hex(window, cx) {
                    return;
                }
                // Vim's keys come before the app's on a note page.
                if editor.update(cx, |editor, cx| {
                    editor.vim_keystroke(&event.keystroke, window, cx)
                }) {
                    cx.stop_propagation();
                    return;
                }
                let keystroke = windows_keys(&event.keystroke);
                editor.update(cx, |editor, cx| editor.key_down(&keystroke, cx));
            }
        })
    }

    /// Stamps an input as it reaches the editor, so the latency includes
    /// the edit work, and immediately cancels any in-flight canvas camera tween.
    fn begin_input(&mut self) {
        self.cancel_camera_tween();
        self.input_at = Some(Instant::now());
    }

    /// Cancels any in-flight canvas camera tween immediately, leaving the view
    /// where it currently sits on screen.
    pub(super) fn cancel_camera_tween(&mut self) {
        if let Some(canvas) = &mut self.canvas {
            canvas.cancel_tween();
        }
    }

    /// Prunes settled checklist completion pops and reports whether any are
    /// still animating.
    pub(super) fn check_pops_animating(&mut self) -> bool {
        if self.check_pops.is_empty() {
            return false;
        }
        if !crate::motion::enabled() {
            self.check_pops.clear();
            return false;
        }
        let now = Instant::now();
        self.check_pops.retain(|_, started| {
            now.saturating_duration_since(*started) < crate::motion::CHECK_POP
        });
        !self.check_pops.is_empty()
    }

    /// Called while drawing a frame. GPUI places the IME candidate window
    /// only when a composition starts, so a composition that scrolls the
    /// view, grows, or moves its caret asks GPUI to place it again.
    fn follow_composition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placed = self
            .marked
            .map(|marked| (self.view, marked, self.selection));
        if placed.is_some() && placed != self.ime_placed {
            window.invalidate_character_coordinates();
        }
        self.ime_placed = placed;
        // GPUI asks after this frame's paint whether text is taken, and ends
        // the composition when it isn't; the next frame takes text again.
        if self.ending.drawn() {
            let editor = cx.entity();
            window.on_next_frame(move |_, cx| {
                editor.update(cx, |editor, cx| {
                    editor.ending.done();
                    // The IME's result, if it had one, landed while the
                    // "no text" frame was painted. A composition still
                    // marked now is one the IME already ended elsewhere,
                    // as in a field focused meanwhile, and stays as text.
                    editor.end_composition(cx);
                    cx.notify();
                })
            });
        }
    }

    /// Called while drawing a frame. GPUI runs next-frame callbacks when the
    /// following frame starts, so each edit drawn now is timed from its input
    /// to then.
    fn time_drawn_inputs(&mut self, window: &mut Window, cx: &App) {
        if self.undrawn.is_empty() || !cx.has_global::<Report>() {
            self.undrawn.clear();
            return;
        }
        let inputs = std::mem::take(&mut self.undrawn);
        window.on_next_frame(move |_, cx| {
            Report::record(cx, |report| {
                report
                    .latencies
                    .extend(inputs.iter().map(|input| input.elapsed()));
            });
        });
    }

    /// Records the gaps that end at this frame's start, and returns
    /// what kind of wheel turn led to this frame, if one did.
    fn time_frame(&mut self, started: Instant, cx: &mut App) -> Option<Wheeled> {
        if let Some(asked) = self.asked_at.take() {
            Report::record(cx, |report| report.gaps.push(started - asked));
        }
        if self.wants_next_frame {
            self.asked_at = Some(started);
        }
        let wheeled = self.wheeled.take();
        if let (Some(now), Some((last, before))) = (wheeled, self.wheel_frame)
            && now == before
        {
            let zoom = self.canvas.as_ref().map_or(1., |canvas| canvas.view.zoom());
            Report::record(cx, |report| {
                let frames = report.frames.len();
                match now {
                    Wheeled::Scroll => {
                        report.scroll_gaps.push(started - last);
                        report.scroll_gap_frames.push(frames);
                    }
                    Wheeled::Zoom => {
                        report.zoom_gaps.push(started - last);
                        report.zoom_gap_zooms.push(zoom);
                        report.zoom_gap_frames.push(frames);
                    }
                }
            });
        }
        self.wheel_frame = wheeled.map(|kind| (started, kind));
        wheeled
    }

    fn document<'a>(&self, cx: &'a App) -> &'a Document {
        self.library
            .read(cx)
            .shown(self.space)
            .unwrap_or_else(|| gone::document(self.note_layout()))
    }

    /// The kind of note this editor shows, which the stand-in for a note
    /// gone from memory matches.
    fn note_layout(&self) -> Layout {
        match (self.pdf, self.canvas.is_some()) {
            (true, _) => Layout::Pdf,
            (false, true) => Layout::Canvas,
            (false, false) => Layout::Pages,
        }
    }

    /// Whether the note is still in memory. An empty scratch note closed in
    /// its tab is removed at once, while the window still holds its editor
    /// as the text input handler until the next frame, and the keystroke
    /// watcher lives as long as the editor does. Those calls from the
    /// platform find nothing to do instead of reading a document that left.
    pub(super) fn loaded(&self, cx: &App) -> bool {
        self.library.read(cx).shown(self.space).is_some()
    }

    /// The blocks the caret moves and selects in: every block on Pages,
    /// and the caret's text box on a canvas. `None` without a caret.
    fn scope(&self, cx: &App) -> Option<Range<usize>> {
        let doc = self.document(cx);
        let head = self.selection?.head;
        match doc.block(head.block)?.textbox() {
            Some(id) => doc.box_blocks(id),
            None => Some(0..doc.iter().len()),
        }
    }

    /// The first and last caret positions of the caret's scope.
    fn scope_ends(&self, cx: &App) -> Option<(Caret, Caret)> {
        let doc = self.document(cx);
        let blocks = self.scope(cx)?;
        let first = doc.get(blocks.start)?;
        let last = doc.get(blocks.end.checked_sub(1)?)?;
        let start = Caret {
            block: first.id(),
            offset: 0,
        };
        let end = Caret {
            block: last.id(),
            offset: motion::shown_len(last),
        };
        Some((start, end))
    }

    fn metrics(&mut self, block: &Block, rev: Rev, room: Room) -> Metrics {
        let style = room.block_style(block);
        if let Some(resize) = self.resizing.filter(|resize| resize.block == block.id())
            && let Some(layout) = layout::image_at(block, room, resize.width)
        {
            return Metrics::Measured(Rc::new(layout));
        }
        if let Some(layout) = self.layouts.fresh(block.id(), rev, room) {
            return Metrics::Measured(layout);
        }
        if let Some(layout) = self.layouts.image(block, rev, room) {
            return Metrics::Measured(layout);
        }
        match self.layouts.stale_rows(block.id()) {
            Some(rows) => Metrics::Stale { style, rows },
            None => Metrics::Estimated {
                style,
                rows: layout::estimate(block, room),
            },
        }
    }

    /// Lays the document out on sheets for a viewport, under the settle
    /// rule: the view never shows a break that an unmeasured block can
    /// still move. The caret's block and every stale block in view are
    /// shaped first, whatever it costs. Then `Paint` measures toward the
    /// view the person asked for within `CHASE_BUDGET` when the frontier
    /// holds it back, or ahead in document order within `MEASURE_BUDGET`.
    fn prepare(
        &mut self,
        viewport: Bounds<Pixels>,
        mode: PrepareMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Frame> {
        if mode == PrepareMode::Paint {
            self.keep_still(viewport);
        }
        if self.canvas.is_some() {
            return self.prepare_canvas(viewport, mode, window, cx);
        }
        // A named note's heading, its head row of tags, and its details line
        // take room on the first sheet, so naming or tagging a note places
        // the first line below them.
        let (named, has_tags) =
            self.library
                .read(cx)
                .space(self.space)
                .map_or((false, false), |space| {
                    (
                        !space.auto_title() && space.title().is_some(),
                        !space.tags().is_empty(),
                    )
                });
        let _ = named;
        let tag_rows = if has_tags { self.head_rows } else { 1 };
        let zoom = surface::clamp_page_zoom(self.page_zoom);
        self.page_fitted = false;
        self.cover_shown = self.cover_now(cx);
        if self.cover_shown.is_none() {
            self.cover_edit = None;
        }
        self.surface = Surface::flowing(
            viewport.size,
            zoom,
            self.head_top(),
            self.head_title_lines,
            tag_rows,
            self.head_details,
        );
        // The head's title stands for a first heading that says it, which
        // takes no room, and no caret stays in it.
        let hidden = self.title_block(cx);
        if let Some(selection) = self.selection {
            let kept = self.past_title(selection, cx);
            if kept != selection {
                self.selection = Some(kept);
            }
        }
        // The page flows to the pane's width at the note's own zoom, so a
        // split or a divider drag reflows it and never scales it down.
        let fit = self.surface.view_at(viewport, zoom, self.page_left);
        let library = self.library.clone();
        let document = library
            .read(cx)
            .shown(self.space)
            .unwrap_or_else(|| gone::document(self.note_layout()));
        self.cards.sync(document, self.selection);
        let blocks: Vec<(&Block, Rev)> = document.iter().collect();
        let room = self.surface.room();
        let mut metrics: Vec<Metrics> = blocks
            .iter()
            .map(|(block, rev)| self.metrics(block, *rev, room))
            .collect();
        let markers = document.markers();
        let surface = &self.surface;
        let cards = &self.cards;
        let place = |metrics: &[Metrics]| {
            surface.place(
                blocks
                    .iter()
                    .zip(metrics)
                    .zip(&markers)
                    .map(|(((block, _), metrics), marker)| Placed {
                        id: block.id(),
                        metrics: cards.shown(block, metrics.clone()),
                        marker: *marker,
                        spare: hidden == Some(block.id()),
                    })
                    .collect(),
            )
        };
        let caret = self
            .selection
            .and_then(|selection| document.index_of(selection.head.block));
        let drag_scroll = match mode {
            PrepareMode::Paint => self.drag_scroll(viewport),
            PrepareMode::Query => px(0.),
        };
        let (scroll, fallback) = (
            self.scroll,
            self.selection.map(|selection| ScrollAnchor::Row {
                block: selection.head.block,
                row: 0,
                dy: px(0.),
            }),
        );
        let head = caret.zip(self.selection).map(|(block, selection)| {
            let at = Spot {
                block,
                offset: selection.head.offset,
            };
            (at, self.affinity)
        });
        let (reveal, centre) = (self.reveal, self.centre);
        let drag = fit.page_length(drag_scroll);
        // The Dock covers the view's foot, so the last line scrolls above
        // it and the caret is kept clear of it.
        let foot = fit.page_length(self.foot_room());
        // The bar covers the view's top, so the caret is kept clear of it
        // whether it shows or not.
        let bar = fit.page_length(px(self.page_bar_height().unwrap_or(0.)));
        let view_of = |frame: &Frame| {
            let mut desired = frame
                .resolve(scroll)
                .or_else(|| fallback.and_then(|fallback| frame.resolve(fallback)))
                .unwrap_or_default()
                + drag;
            if reveal
                && let Some(caret) = head.and_then(|(at, affinity)| frame.caret_rect(at, affinity))
            {
                let at = fit.at(desired);
                desired = match centre {
                    true => at.centre(caret),
                    false => at.reveal_over(caret, bar, foot),
                };
            }
            let desired = desired.clamp(px(0.), (frame.height() - fit.height() + foot).max(px(0.)));
            (desired, frame.settle(desired, fit.height() - foot))
        };

        let started = Instant::now();
        let layouts = &mut self.layouts;
        let mut shape = |ix: usize, metrics: &mut [Metrics], window: &mut Window| {
            let (block, rev) = blocks[ix];
            metrics[ix] = Metrics::Measured(layouts.shape(block, rev, room, window));
        };
        let mut shaped = 0;
        if let Some(ix) = caret
            && !matches!(metrics[ix], Metrics::Measured(_))
        {
            shape(ix, &mut metrics, window);
            shaped += 1;
        }
        let mut frame = place(&metrics);
        let mut measured_ahead = mode == PrepareMode::Query;
        loop {
            let (desired, top) = view_of(&frame);
            let stale = frame.stale_in(top, top + fit.height());
            if !stale.is_empty() {
                for ix in stale {
                    shape(ix, &mut metrics, window);
                    shaped += 1;
                }
                frame = place(&metrics);
                continue;
            }
            if measured_ahead {
                break;
            }
            measured_ahead = true;
            let bottom = desired + fit.height();
            let chase = frame.settled() < bottom;
            let (deadline, order) = if chase {
                let mut order = frame.unmeasured_in(desired, bottom);
                order.extend(
                    frame
                        .frontier()
                        .into_iter()
                        .flat_map(|ix| ix..metrics.len()),
                );
                (Instant::now() + CHASE_BUDGET, order)
            } else {
                (
                    Instant::now() + MEASURE_BUDGET,
                    (0..metrics.len()).collect(),
                )
            };
            let before = shaped;
            for ix in order {
                if matches!(metrics[ix], Metrics::Measured(_)) {
                    continue;
                }
                if Instant::now() >= deadline {
                    break;
                }
                shape(ix, &mut metrics, window);
                shaped += 1;
                if chase {
                    frame = place(&metrics);
                    if frame.settled() >= bottom {
                        break;
                    }
                }
            }
            if shaped == before {
                break;
            }
            frame = place(&metrics);
        }
        let pending = metrics
            .iter()
            .any(|metrics| !matches!(metrics, Metrics::Measured(_)));

        let (desired, top) = view_of(&frame);
        // An anchor that still names this place in the same text stays as it
        // was taken: a place in the gap below a block's last line names a
        // later line in a narrower pane, which the wider one doesn't have,
        // so taking it anew there would move the note on the way back.
        let from = |anchor: ScrollAnchor| match anchor {
            ScrollAnchor::Start => None,
            ScrollAnchor::Row { block, .. } => document
                .index_of(block)
                .and_then(|ix| blocks.get(ix))
                .map(|(_, rev)| (block, *rev)),
        };
        let stays = self.scroll_from.is_some()
            && self.scroll_from == from(scroll)
            && frame.resolve(scroll) == Some(desired);
        if !stays {
            self.scroll = frame.capture(desired);
            self.scroll_from = from(self.scroll);
        }
        // A sheet wider than the pane keeps the caret in view sideways too.
        let caret_rect = head.and_then(|(at, affinity)| frame.caret_rect(at, affinity));
        let left = match caret_rect.filter(|_| reveal) {
            Some(caret) => fit.reveal_left(caret),
            None => fit.left_edge(),
        };
        let fit = match left {
            Some(left) => self.surface.view_at(viewport, zoom, left),
            None => fit,
        };
        self.page_left = fit.left_edge().unwrap_or(self.page_left);
        self.view = fit.at(top);
        if self.layouts.len() > frame.len() {
            let live: HashSet<BlockId> = (0..frame.len()).map(|ix| frame.id(ix)).collect();
            self.layouts.retain(|id| live.contains(&id));
        }
        let frame = Rc::new(frame);
        self.frame = Some(frame.clone());
        if mode == PrepareMode::Paint {
            let _ = FIRST_FRAME_SHAPING.set((shaped, started.elapsed()));
            self.track_measuring(shaped, started.elapsed(), pending, &frame, cx);
            self.observe_pages(&frame, cx);
            if cx.has_global::<PageReport>()
                && let Some(at) = frame.first_line()
            {
                let view = self.view;
                let pane = view.viewport().size;
                PageReport::observe_layout(
                    cx,
                    f32::from(view.to_window(at).y),
                    (f32::from(pane.width), f32::from(pane.height)),
                    view.zoom(),
                    (self.page_zoom, self.page_fitted),
                );
                PageReport::observe_across(cx, self.surface.across(&self.view));
            }
            self.observe_pick(&frame, cx);
            self.observe_faces(&frame, cx);
            self.observe_ink(&frame, cx);
            self.reveal = reveal && top < desired;
            self.centre &= self.reveal;
            if drag_scroll != px(0.) {
                self.extend_drag(cx);
            }
            self.wants_next_frame = pending
                || self.reveal
                || drag_scroll != px(0.)
                || self.cards.animating()
                || self.check_pops_animating();
            if self.wants_next_frame {
                let editor = cx.entity();
                window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
            }
        }
        frame
    }

    fn track_measuring(
        &mut self,
        shaped: usize,
        took: Duration,
        pending: bool,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) {
        let Some(measuring) = &mut self.measuring else {
            return;
        };
        measuring.passes += 1;
        if shaped > 0 {
            measuring.shaping += took;
        }
        if pending {
            return;
        }
        let measured = Measured {
            blocks: frame.len(),
            pages: frame.pages(),
            shaping: measuring.shaping,
            passes: measuring.passes,
            wall: measuring.started.elapsed(),
        };
        self.measuring = None;
        Report::record(cx, |report| {
            report.measured.get_or_insert(measured);
        });
    }

    fn observe_pages(&self, frame: &Frame, cx: &mut Context<Self>) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let Some(starts) = frame.page_starts() else {
            return;
        };
        let spot = |point: Caret| {
            Some(Spot {
                block: frame.index_of(point.block)?,
                offset: point.offset,
            })
        };
        let Some(selection) = self.selection else {
            return;
        };
        let (Some(anchor), Some(head)) = (spot(selection.anchor), spot(selection.head)) else {
            return;
        };
        let (Some(caret_page), Some(view_page)) = (
            frame.page_of(head, self.affinity),
            frame.page_number(&self.view),
        ) else {
            return;
        };
        let snapshot = PageSnapshot {
            starts: starts
                .iter()
                .map(|start| (start.block, frame.id(start.block), start.offset))
                .collect(),
            zoom: self.view.zoom(),
            caret_page,
            view_page: view_page.page,
            anchor: (anchor.block, anchor.offset),
            head: (head.block, head.offset),
        };
        PageReport::observe(cx, snapshot, frame.card_pieces(), self.layouts.shapes());
    }

    /// Every stroke where a settled frame puts it, for `--report-ink`.
    fn observe_ink(&self, frame: &Frame, cx: &mut Context<Self>) {
        if !cx.has_global::<InkReport>() || !frame.measured() {
            return;
        }
        let blocks: HashMap<BlockId, usize> =
            (0..frame.len()).map(|ix| (frame.id(ix), ix)).collect();
        let mut strokes: Vec<&Stroke> = self.document(cx).strokes().collect();
        strokes.sort_by_key(|stroke| stroke.seq());
        let mut lines = Vec::with_capacity(strokes.len());
        for stroke in strokes {
            let anchor = stroke.anchor();
            let Some(at) = anchor.point() else {
                return;
            };
            let block = blocks[&at.block];
            let Some(InkOrigin {
                on: InkOn::Sheet(sheet),
                at: origin,
            }) = frame.ink_origin(ink::spot(anchor, block))
            else {
                return;
            };
            let [x, y] = frame.on_sheet(sheet, origin);
            let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN; 2]);
            for [px, py] in stroke.points() {
                min = [min[0].min(*px), min[1].min(*py)];
                max = [max[0].max(*px), max[1].max(*py)];
            }
            lines.push(InkLine {
                seq: stroke.seq(),
                margin: matches!(anchor, InkAnchor::Margin { .. }),
                block,
                at: at.offset,
                sheet,
                origin: [x, y],
                bounds: [x + min[0], y + min[1], x + max[0], y + max[1]],
            });
        }
        InkReport::observe(cx, lines);
    }

    /// A frame that matches the document now. Key handlers call it, since
    /// an edit since the last paint may have changed the blocks.
    fn fresh_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Rc<Frame> {
        self.prepare(self.view.viewport(), PrepareMode::Query, window, cx)
    }

    /// A block's layout from `frame`, shaped now when it was only estimated.
    fn layout_of(
        &mut self,
        frame: &Frame,
        ix: usize,
        window: &mut Window,
        cx: &App,
    ) -> Rc<BlockLayout> {
        if let Some(layout) = frame.layout(ix) {
            return layout.clone();
        }
        let doc = self.document(cx);
        let (block, rev) = doc
            .iter()
            .nth(ix)
            .expect("a fresh frame has the document's blocks");
        let room = surface::block_room(doc, block).unwrap_or_else(|| self.surface.room());
        self.layouts.shape(block, rev, room, window)
    }

    /// The ink in view in paint order, then the stroke or loop being
    /// drawn, and the lasso's selection's box on Pages. A stroke an
    /// eraser has touched shows as what it would leave of it. A selection
    /// being moved shows where it goes: on Pages on the sheet its first
    /// point is over, and on a canvas over every box, but for the strokes
    /// that ride a picked box, which go with it. A canvas's pick is the
    /// pointer's, and paints its own box.
    fn placed_ink(
        &mut self,
        frame: &Frame,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<PlacedInk>, Option<PageRect>) {
        let editor = cx.entity();
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return (Vec::new(), None);
        };
        let gesture = self.draw.as_ref().map(|draw| &draw.gesture);
        let picked = gesture.and_then(Gesture::picked);
        let shift = gesture.map_or([0., 0.], Gesture::shift);
        let pointer = self.canvas.as_ref().map(|canvas| &canvas.pointer);
        let pick = pointer.and_then(Pointer::picked);
        let pick_shift = match pointer {
            Some(Pointer::Moving { from, to, .. }) => to.from(*from),
            _ => [0., 0.],
        };
        let pick_strokes: Vec<StrokeId> =
            pick.map_or(vec![], |pick| pick.strokes().iter().copied().collect());
        let selected = picked.map_or(&pick_strokes[..], |picked| picked.ids());
        let carry = self.pick_preview(cx);
        let extra = self.pick_extra(frame, cx);
        let previews = &mut self.previews;
        let mut screen = OnScreen::new(doc, frame, &self.view, &mut self.inks)
            .keeping(selected)
            .with_pick_extra(extra)
            .budget(ink::TESSELLATE_BUDGET);
        let cuts: HashMap<StrokeId, &[Vec<[f32; 2]>]> = gesture
            .map_or(&[][..], Gesture::cuts)
            .iter()
            .map(|cut| (cut.id, &cut.pieces[..]))
            .collect();
        let mut ink: Vec<(u64, PlacedInk)> = screen
            .shown()
            .iter()
            .flat_map(|shown| {
                let id = shown.stroke.id();
                let seq = shown.stroke.seq();
                let color = theme
                    .ink(shown.stroke.color())
                    .opacity(f32::from(shown.stroke.opacity()) / 100.);
                let pen = shown.stroke.pen();
                if let Some(pieces) = cuts.get(&id) {
                    let width = ink::drawn_width(shown.stroke);
                    return pieces
                        .iter()
                        .map(|piece| {
                            (
                                seq,
                                PlacedInk {
                                    seq,
                                    on: shown.origin.on,
                                    origin: shown.origin.at,
                                    mark: InkMark::Path(previews.path(piece, width, pen)),
                                    color,
                                    gradient: None,
                                },
                            )
                        })
                        .collect();
                }
                // A resize or a turn in progress draws the stroke again where
                // it is going. A move only shifts its path.
                if let Some(preview) = &carry
                    && preview.carries_stroke(id)
                    && !matches!(preview.xform(), picks::Xform::Move(_))
                {
                    let xform = preview.xform();
                    let points: Vec<[f32; 2]> = shown
                        .stroke
                        .points()
                        .iter()
                        .map(|p| xform.point(shown.origin.at.offset(*p).coords()))
                        .collect();
                    let width = ink::drawn_width(shown.stroke);
                    return vec![(
                        seq,
                        PlacedInk {
                            seq,
                            on: shown.origin.on,
                            origin: PagePoint::new(0., 0.),
                            mark: InkMark::Path(previews.path(&points, width, pen)),
                            color,
                            gradient: None,
                        },
                    )];
                }
                let moved = picked.is_some_and(|p| p.ids().contains(&id));
                let carried = pick.is_some_and(|pick| {
                    let rides = matches!(shown.origin.on, InkOn::Box(ix)
                        if pick.boxes().contains(&frame.boxes()[ix].id));
                    pick.strokes().contains(&id) && !rides
                });
                let (on, origin) = if moved && shift != [0., 0.] {
                    let origin = shown.origin.at.offset(shift);
                    let first = origin.offset(shown.stroke.points()[0]);
                    (InkOn::Sheet(frame.sheet_near(first)), origin)
                } else if carried && pick_shift != [0., 0.] {
                    (InkOn::Canvas, shown.origin.at.offset(pick_shift))
                } else {
                    (shown.origin.on, shown.origin.at)
                };
                vec![(
                    seq,
                    PlacedInk {
                        seq,
                        on,
                        origin,
                        mark: shown.mark.offset(origin.from(shown.origin.at)),
                        color,
                        gradient: None,
                    },
                )]
            })
            .collect();
        let selection = picked.and_then(|picked| screen.selection_box(picked, shift));
        let deferred = screen.deferred();
        let painted_ids: Option<HashSet<StrokeId>> = cx.has_global::<InkReport>().then(|| {
            screen
                .shown()
                .iter()
                .map(|shown| shown.stroke.id())
                .collect()
        });
        let (drawing, painted) = (screen.drawing(), screen.painted());
        let canvas_paint = self.canvas.is_some().then(|| CanvasPaint {
            zoom: self.view.zoom(),
            view: {
                let b = self.view.page_bounds();
                [b.left(), b.top(), b.right(), b.bottom()].map(f32::from)
            },
            in_view: painted.in_view,
            painted: painted.painted,
            dots: painted.dots,
            full_vertices: painted.full_vertices,
            vertices: painted.vertices,
            coarse: match drawing {
                InkDrawing::Coarse { step } => Some(ink::coarse_tolerance(step)),
                InkDrawing::Full => None,
            },
            bars: Text::on_canvas(&self.view) == Text::Bars,
            deferred,
        });
        if deferred {
            window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
        }
        if self.inks.len() > doc.strokes().len() {
            self.inks.retain(|id| doc.stroke(id).is_some());
        }
        let drawn = self.placed_drawn(frame, theme, window, cx);
        if !drawn.is_empty() {
            ink.extend(drawn);
            ink.sort_by_key(|(seq, _)| *seq);
        }
        let mut ink: Vec<PlacedInk> = ink.into_iter().map(|(_, ink)| ink).collect();
        InkReport::painted(cx, ink.len(), deferred);
        if let Some(painted) = painted_ids {
            let editor = cx.entity_id();
            InkReport::painted_strokes(cx, editor, |id| painted.contains(&id));
        }
        if let Some(paint) = canvas_paint {
            InkReport::canvas_painted(cx, paint);
            let filled = !deferred && painted.painted == painted.in_view;
            Report::record(cx, |report| {
                report.canvas_frames.push((Instant::now(), filled))
            });
        }
        let gesture = self.draw.as_ref().map(|draw| &draw.gesture);
        let live = match gesture {
            Some(Gesture::Drawing(live)) => {
                let pen = match live.tool {
                    Tool::Highlighter => self.style.highlighter,
                    _ => self.style.pen,
                };
                let spread = match live.tool {
                    Tool::Highlighter => flumen_model::PenKind::Highlighter.spread(),
                    _ => 1.,
                };
                let width = pen.width.page_units() * spread;
                let color = theme.ink(pen.color).opacity(f32::from(pen.opacity) / 100.);
                let kind = match live.tool {
                    Tool::Highlighter => flumen_model::PenKind::Highlighter,
                    _ => flumen_model::PenKind::Pen,
                };
                Some((live, false, width, color, kind))
            }
            Some(Gesture::Looping(live)) => Some((
                live,
                true,
                InkWidth::Fine.page_units(),
                theme.muted,
                flumen_model::PenKind::Pen,
            )),
            _ => None,
        };
        if let Some((live, closed, width, color, kind)) = live {
            let first = live.points[0];
            let mut points: Vec<[f32; 2]> = live.points.iter().map(|at| at.from(first)).collect();
            if closed {
                points.push([0., 0.]);
            }
            let paths = match kind {
                flumen_model::PenKind::Highlighter => {
                    self.live_band.paths(first.coords(), &points, width)
                }
                flumen_model::PenKind::Pen => vec![Rc::new(ink::tessellate_at(&points, width))],
            };
            ink.extend(paths.into_iter().map(|path| PlacedInk {
                seq: u64::MAX,
                on: live.on.into(),
                origin: first,
                mark: InkMark::Path(path),
                color,
                gradient: None,
            }));
        }
        self.previews.sweep();
        (ink, selection)
    }

    /// What the frame paints over the text: the caret when focused, the
    /// selection, and the IME composition.
    fn overlay(&self, frame: &Frame, focused: bool, cx: &App) -> Overlay {
        let spot = |point: Caret| {
            Some(Spot {
                block: frame.index_of(point.block)?,
                offset: point.offset,
            })
        };
        // Vim's Visual shows its own cursor inside the selection, as a
        // block like Normal's.
        let block = focused && self.vim_block_caret(cx);
        let vim_cursor = self.vim.visual_cursor().filter(|_| block);
        let caret_at = match vim_cursor {
            Some(cursor) => Some((cursor, Affinity::Downstream)),
            None => self
                .selection
                .filter(|selection| focused && selection.is_caret())
                .map(|selection| (selection.head, self.affinity)),
        };
        let caret = caret_at.and_then(|(at, affinity)| Some((spot(at)?, affinity)));
        let block_caret = block && caret.is_some();
        let selection = self
            .selection
            .filter(|selection| !selection.is_caret())
            .and_then(|selection| self.document(cx).range(selection.anchor, selection.head))
            .and_then(|range| Some((spot(range.start())?, spot(range.end())?)));
        let (mut found, found_current) = self.found_spots(frame);
        // A Vim block's other lines paint as the selection does.
        let block_rows = self.vim_block_rows(cx);
        if !block_rows.is_empty() {
            found.extend(
                block_rows
                    .into_iter()
                    .filter_map(|(start, end)| Some((spot(start)?, spot(end)?))),
            );
            found.sort_by_key(|(start, _)| (start.block, start.offset));
        }
        let composition = self.marked.and_then(|(start, end)| {
            Some((frame.index_of(start.block)?, start.offset..end.offset))
        });
        let now = Instant::now();
        let check_pops = if crate::motion::enabled() && !self.check_pops.is_empty() {
            self.check_pops
                .iter()
                .filter_map(|(id, started)| {
                    let t = now.saturating_duration_since(*started).as_secs_f32()
                        / crate::motion::CHECK_POP.as_secs_f32();
                    (t < 1.).then(|| Some((frame.index_of(*id)?, t))).flatten()
                })
                .collect()
        } else {
            HashMap::new()
        };
        Overlay {
            caret,
            block_caret,
            selection,
            found,
            found_current,
            composition,
            tint: self.pinned_capture(cx),
            marks: self.canvas_marks(frame, cx),
            code: HashMap::new(),
            images: HashMap::new(),
            face_images: HashMap::new(),
            card_colors: self
                .document(cx)
                .iter()
                .filter_map(|(block, _)| Some((frame.index_of(block.id())?, block.color()?)))
                .collect(),
            links: self
                .document(cx)
                .iter()
                .filter(|(block, _)| !block.marks().links().is_empty())
                .filter_map(|(block, _)| {
                    let library = self.library.read(cx);
                    let links = block
                        .marks()
                        .links()
                        .iter()
                        .map(|l| (l.range(), link::LinkLook::of(&l.target, library)))
                        .collect();
                    Some((frame.index_of(block.id())?, links))
                })
                .collect(),
            quotes: self
                .document(cx)
                .iter()
                .filter(|(block, _)| block.kind() == BlockKind::Quote)
                .filter_map(|(block, _)| frame.index_of(block.id()))
                .collect(),
            dividers: self
                .document(cx)
                .iter()
                .filter(|(block, _)| block.kind() == BlockKind::Divider)
                .filter_map(|(block, _)| frame.index_of(block.id()))
                .collect(),
            callouts: self
                .document(cx)
                .iter()
                .filter_map(|(block, _)| {
                    Some((frame.index_of(block.id())?, block.kind().callout()?))
                })
                .collect(),
            hover_line: self.pointer_check(cx).and_then(|id| frame.index_of(id)),
            writing: self
                .selection
                .filter(|_| focused || self.looks.open())
                .map(|at| at.head.block)
                .filter(|id| {
                    let block = self.document(cx).block(*id);
                    block.is_some_and(|block| block.kind().callout().is_some())
                })
                .and_then(|id| frame.index_of(id)),
            styled: self
                .document(cx)
                .iter()
                .filter_map(|(block, _)| {
                    let styled = surface::Styled::of(block.marks())?;
                    Some((frame.index_of(block.id())?, styled))
                })
                .collect(),
            suspended: self
                .document(cx)
                .iter()
                .filter(|(block, _)| block.kind() == BlockKind::Card)
                .filter(|(block, _)| self.library.read(cx).card_suspended(block.id()))
                .filter_map(|(block, _)| frame.index_of(block.id()))
                .collect(),
            lines: vec![],
            frames: vec![],
            preview: None,
            flip: self
                .cards
                .flipping(now)
                .and_then(|(id, done)| Some((frame.index_of(id)?, done))),
            check_pops,
            bare: self.pdf,
            grid: self.dot_step(cx),
            cards: HashMap::new(),
        }
    }

    /// Moves the head, and the anchor too unless `select`. Every caret move
    /// ends here.
    fn move_head(
        &mut self,
        mut head: Caret,
        select: bool,
        affinity: Affinity,
        cx: &mut Context<Self>,
    ) {
        self.cancel_camera_tween();
        // A composition the move leaves is over, as it stands.
        if let Some(shift) = self.end_composition(cx) {
            head = shift(head);
            if let Some(selection) = self.selection.as_mut() {
                selection.anchor = shift(selection.anchor);
            }
        }
        let selection = match self.selection.filter(|_| select) {
            Some(selection) => Selection {
                anchor: selection.anchor,
                head,
            },
            None => Selection::caret(head),
        };
        self.place_selection(selection, cx);
        self.affinity = affinity;
        self.goal_x = None;
        self.marked = None;
        self.typing_marks = None;
        self.reveal = true;
        self.centre = false;
        self.jump_tween = false;
        self.leave_end_line(cx);
        cx.notify();
    }

    /// Ends a composition the IME didn't commit, as when the focus or the
    /// caret leaves it: its text stays as it stands, and in a note Connect
    /// copies into AI apps it lands plain, as a commit does there. Gives
    /// how a caret after it moves, when its text changed.
    fn end_composition(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl Fn(Caret) -> Caret + use<>> {
        let (start, end) = self.marked.take()?;
        let space = self.space;
        let now = Clock::now(cx);
        let gone = self.library.update(cx, |library, _| {
            library.end_composition(space, start, end, now)
        })?;
        cx.notify();
        // Within one line, a caret after it moves back by what went.
        let gone = match start.block == end.block {
            true => gone,
            false => 0,
        };
        Some(
            move |c: Caret| match c.block == end.block && c.offset >= end.offset {
                true => Caret {
                    block: c.block,
                    offset: c.offset - gone,
                },
                false => c,
            },
        )
    }

    /// Below a note page's last block, when it is a card, an image, code,
    /// a table, a callout, or a divider, which hold the caret only on their
    /// own terms: a new empty paragraph after it, with the caret in it. A
    /// heading, a list item, or a quote takes the caret at its end, and
    /// Enter goes on from there. True when it made one.
    fn add_end_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.canvas.is_some() {
            return false;
        }
        let doc = self.document(cx);
        let Some((last, _)) = doc.iter().last() else {
            return false;
        };
        if !needs_end_line(last.kind()) {
            return false;
        }
        let after = last.id();
        self.begin_input();
        if !self.apply(|_, _| Some(Edit::AddEndLine { after }), window, cx) {
            return false;
        }
        self.end_line = self.selection.map(|selection| selection.head.block);
        true
    }

    /// A move forward from `head` that went nowhere, at the end of the
    /// note's last block, goes on to a new line after it.
    fn past_end(&mut self, head: Caret, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let last = self.document(cx).iter().last().map(|(block, _)| block.id());
        last == Some(head.block) && self.add_end_line(window, cx)
    }

    /// Takes away the line `add_end_line` made once the caret has left it
    /// empty, joining the step that made it when nothing came between.
    fn leave_end_line(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.end_line else {
            return;
        };
        let Some(selection) = self.selection else {
            return;
        };
        // A selection still anchored on the line keeps it: removing it
        // would leave the anchor on a block that is gone, and every edit
        // after that would be refused. It goes once the selection
        // collapses somewhere else.
        if selection.head.block == line || selection.anchor.block == line {
            return;
        }
        self.end_line = None;
        // Taking it away is an edit, which would end what redo can bring
        // back, so the empty line stays while there is something to redo.
        if self.library.read(cx).has_redo(self.space) {
            return;
        }
        let (space, now) = (self.space, Clock::now(cx));
        let edit = Edit::RemoveEndLine { block: line };
        self.library.update(cx, |library, _| {
            library.edit(space, selection.into(), edit, now)
        });
    }

    /// Sets the selection, which takes a card's face whole.
    fn place_selection(&mut self, selection: Selection, cx: &App) {
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return;
        };
        // No caret lands in a body a folded callout hides, nor in the
        // heading a page's head stands for.
        let selection = self.past_title(motion::shown_selection(doc, selection), cx);
        self.cards.sync(doc, Some(selection));
        self.selection = Some(self.cards.snap(doc, selection));
    }

    /// The one path from a user intent at the caret to `Library`. Every
    /// key, mouse, and IME edit ends here or in `commit`. Only the editor
    /// is notified: the shell and the Spaces list don't show document
    /// content, so a keystroke doesn't render them again.
    fn apply(
        &mut self,
        edit: impl FnOnce(&Document, Selection) -> Option<Edit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (space, Some(at)) = (self.space, self.selection) else {
            self.input_at = None;
            return false;
        };
        let now = Clock::now(cx);
        let fitting = self.fitting_box(cx);
        let table = self.table_in_box(cx);
        let selected = self.library.update(cx, |library, _| {
            let edit = edit(library.shown(space)?, at)?;
            library.edit(space, at.into(), edit, now)
        });
        let landed = self.land(selected, window, cx);
        match (fitting, table) {
            (Some(textbox), _) if landed => self.fit_box(textbox, window, cx),
            (None, Some(table)) if landed => self.widen_for_table(table, window, cx),
            _ => {}
        }
        landed
    }

    /// Applies an edit that needs no caret, such as adding, moving,
    /// resizing, or removing boxes, at what is selected.
    fn commit(
        &mut self,
        at: Selected,
        edit: Edit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let space = self.space;
        let now = Clock::now(cx);
        let selected = self
            .library
            .update(cx, |library, _| library.edit(space, at, edit, now));
        let landed = self.land(selected, window, cx);
        if landed {
            self.centre_label(window, cx);
        }
        landed
    }

    /// When the caret is in a shape's label, sizes the label to its text and
    /// centres it on the shape again, as part of the edit just made.
    fn centre_label(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&Pointer::Editing { textbox }) = self.canvas.as_ref().map(|c| &c.pointer) else {
            return;
        };
        self.centre_box_label(textbox, window, cx);
    }

    /// Sizes `textbox` to its text and centres it on its shape again, when
    /// it is a shape's label, as part of the edit just made.
    fn centre_box_label(&mut self, textbox: BoxId, window: &mut Window, cx: &mut Context<Self>) {
        if flumen_model::label_shape(self.document(cx), textbox).is_none() {
            return;
        }
        let (space, now) = (self.space, Clock::now(cx));
        let text = window.text_system().clone();
        let measure = |doc: &Document, id: BoxId| canvas_check::measure_lone_box(doc, id, &text);
        let moved = self.library.update(cx, |library, _| {
            library.centre_label(space, textbox, &measure, now)
        });
        if moved {
            cx.notify();
        }
    }

    /// The caret, or a canvas's pick, after an edit, an undo, or a redo.
    /// `None` when the model refused the edit or had no step. Pages always
    /// keeps a caret. A step on Pages that held no caret, such as **Make
    /// them cards** from the import notice or a fold with nothing selected,
    /// still changed the page: the caret stays where it was, kept inside
    /// what is left, and the page paints again, but the result is `false`
    /// as no caret landed.
    fn land(
        &mut self,
        selected: Option<Selected>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(selected) = selected else {
            self.input_at = None;
            return false;
        };
        self.undrawn.extend(self.input_at.take());
        let landed = match (self.canvas.is_some(), selected.text()) {
            (true, _) => {
                self.land_canvas(selected, cx);
                true
            }
            (false, Some(selection)) => {
                self.selection = Some(selection);
                true
            }
            (false, None) => false,
        };
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            self.selection = None;
            cx.notify();
            return false;
        };
        if !landed {
            self.selection = self.selection.and_then(|selection| {
                let start = doc.start()?;
                Some(Selection {
                    anchor: doc.clamp(selection.anchor).unwrap_or(start),
                    head: doc.clamp(selection.head).unwrap_or(start),
                })
            });
        }
        self.selection = self
            .selection
            .map(|selection| self.past_title(motion::shown_selection(doc, selection), cx));
        self.cards.landed(doc, self.selection);
        self.affinity = Affinity::Downstream;
        self.goal_x = None;
        self.marked = None;
        self.typing_marks = None;
        self.reveal = landed;
        self.leave_end_line(cx);
        window.notify_text_input_changed(&self.focus);
        cx.notify();
        landed
    }

    /// Undo and redo land on what the step had selected: on Pages a caret
    /// that falls back to the start, on a canvas also a pick or nothing.
    fn history(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.history_step(redo, false, window, cx);
    }

    /// `history`, and whether there was a step to take.
    /// Undo or redo. `held` steps inside the open hold and keeps it, as
    /// `u` inside a Vim macro does.
    fn history_step(
        &mut self,
        redo: bool,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.begin_input();
        let (space, canvas) = (self.space, self.canvas.is_some());
        let now = Clock::now(cx);
        let restored = self.library.update(cx, |library, _| {
            let selected = match (redo, held) {
                (true, false) => library.redo(space, now),
                (false, false) => library.undo(space, now),
                (true, true) => library.redo_held(space, now),
                (false, true) => library.undo_held(space, now),
            }?;
            let Selected::Text(selection) = selected else {
                return Some(selected);
            };
            let doc = library.shown(space)?;
            let (anchor, head) = (doc.clamp(selection.anchor), doc.clamp(selection.head));
            if canvas {
                return Some(match anchor.zip(head) {
                    Some((anchor, head)) => Selected::Text(Selection { anchor, head }),
                    None => Selected::Nothing,
                });
            }
            let start = doc.start()?;
            Some(Selected::Text(Selection {
                anchor: anchor.unwrap_or(start),
                head: head.unwrap_or(start),
            }))
        });
        let stepped = restored.is_some();
        self.land(restored, window, cx);
        stepped
    }

    /// Whether the text toolbar can pre-select formatting for a new canvas
    /// text box before any text has been typed.
    fn can_preset_canvas_text(&self) -> bool {
        self.canvas.is_some() && self.selection.is_none()
    }

    /// After a typed `=` or `~` closed `==text==` or `~~text~~`, which the
    /// model turned into the mark, text typed next is plain: the mark the
    /// caret would carry on from the text before it is left out.
    pub(super) fn after_closing_pair(&mut self, typed: &str, cx: &mut Context<Self>) {
        let mark = match typed {
            "=" => flumen_model::Mark::Highlight,
            "~" => flumen_model::Mark::Strike,
            _ => return,
        };
        let Some(head) = self.selection.map(|s| s.head) else {
            return;
        };
        let doc = self.document(cx);
        let closed = doc.block(head.block).is_some_and(|block| {
            let before = &block.text()[..head.offset as usize];
            !before.ends_with(typed)
                && block
                    .marks()
                    .covers(head.offset.saturating_sub(1)..head.offset, mark)
        });
        if closed {
            let marks = doc.inherited_marks(head).with(mark, false);
            self.typing_marks = Some(marks);
        }
    }

    /// The text the selection holds, as a copy would take it, while it
    /// holds some.
    pub fn selected_text(&self, cx: &App) -> Option<String> {
        let selection = self.selection.filter(|s| !s.is_caret())?;
        let doc = self.document(cx);
        let range = doc.range(selection.anchor, selection.head)?;
        Some(doc.text_in(range)).filter(|text| !text.is_empty())
    }

    /// With a selection, toggles `mark` over it. With a caret (or on a canvas
    /// before typing starts a box), toggles it in the marks the next typed
    /// text takes, except in code, which takes none.
    fn toggle_mark(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection else {
            if self.can_preset_canvas_text() && !self.pending_kind.is_code() {
                let marks = self.typing_marks.unwrap_or(MarkSet::EMPTY);
                self.typing_marks = Some(marks.with(mark, !marks.contains(mark)));
                cx.notify();
            }
            return;
        };
        if selection.is_caret() {
            let doc = self.document(cx);
            if doc
                .block(selection.head.block)
                .is_some_and(|b| b.kind().is_code())
            {
                return;
            }
            let marks = self
                .typing_marks
                .unwrap_or_else(|| self.document(cx).inherited_marks(selection.head));
            self.typing_marks = Some(marks.with(mark, !marks.contains(mark)));
            cx.notify();
            return;
        }
        self.begin_input();
        self.apply(
            |doc, at| {
                Some(Edit::ToggleMark {
                    range: doc.range(at.anchor, at.head)?,
                    mark,
                })
            },
            window,
            cx,
        );
    }

    /// A toolbar button's press. It acts at the caret or the selection, as
    /// its shortcut does. A block or mark press during an IME composition
    /// does nothing: GPUI can't end the platform's composition, so the IME's
    /// next update would land a second copy of the composed text.
    fn press(&mut self, does: toolbar::Does, window: &mut Window, cx: &mut Context<Self>) {
        let composing = self.marked.is_some();
        match does {
            toolbar::Does::Shape(_)
            | toolbar::Does::Cycle(_)
            | toolbar::Does::CalloutMenu
            | toolbar::Does::Mark(_)
            | toolbar::Does::Image
                if composing => {}
            toolbar::Does::CalloutMenu => self.open_bar_looks(window, cx),
            toolbar::Does::Image => self.pick_images(window, cx),
            toolbar::Does::NoteCard => self.open_note_card_pick(window, cx),
            toolbar::Does::Hand => {
                self.hand = self.canvas.is_some();
                cx.notify();
            }
            toolbar::Does::Select => {
                self.hand = false;
                cx.notify();
            }
            toolbar::Does::KeepTool => {
                self.keep_tool = !self.keep_tool;
                cx.notify();
            }
            toolbar::Does::TextRow => {
                if self.draw.is_some() {
                    self.toggle_draw(&ToggleDraw, window, cx);
                }
                self.hand = false;
                self.text_row = true;
                cx.notify();
            }
            toolbar::Does::Cycle(cycle) => {
                if self.can_preset_canvas_text() {
                    self.pending_kind = cycle.applied_to_kind(self.pending_kind);
                    cx.notify();
                    return;
                }
                self.begin_input();
                self.apply(
                    |doc, at| {
                        let range = doc.range(at.anchor, at.head)?;
                        Some(Edit::SetKind {
                            range,
                            kind: cycle.applied(doc, range),
                        })
                    },
                    window,
                    cx,
                );
            }
            toolbar::Does::Shape(toolbar::Shape::Card)
                if self.can_preset_canvas_text() && !self.pdf =>
            {
                self.place_card_now(window, cx)
            }
            toolbar::Does::Shape(shape) => {
                if self.can_preset_canvas_text() {
                    self.pending_kind = shape.applied_to_kind(self.pending_kind);
                    if self.pending_kind.is_code() {
                        self.typing_marks = None;
                    }
                    cx.notify();
                    return;
                }
                self.begin_input();
                self.apply(
                    |doc, at| {
                        let range = doc.range(at.anchor, at.head)?;
                        Some(Edit::SetKind {
                            range,
                            kind: shape.applied(doc, range),
                        })
                    },
                    window,
                    cx,
                );
            }
            toolbar::Does::Mark(mark) => self.toggle_mark(mark, window, cx),
            toolbar::Does::Link if composing => {}
            toolbar::Does::Link => self.open_link(window, cx),
            toolbar::Does::Draw => {
                if self.draw.is_none() {
                    self.pending_kind = BlockKind::Paragraph;
                    if self.selection.is_none() {
                        self.typing_marks = None;
                    }
                    self.toggle_draw(&ToggleDraw, window, cx);
                }
            }
            toolbar::Does::Done => {
                if self.draw.is_some() {
                    self.toggle_draw(&ToggleDraw, window, cx);
                }
                self.text_row = false;
                self.pending_kind = BlockKind::Paragraph;
                if self.selection.is_none() {
                    self.typing_marks = None;
                }
                cx.notify();
            }
            toolbar::Does::Tool(tool) => self.choose(tool, cx),
        }
    }

    /// A press on the pane's own column.
    pub fn press_pane(
        &mut self,
        does: toolbar::PaneDoes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match does {
            toolbar::PaneDoes::Undo => self.history(false, window, cx),
            toolbar::PaneDoes::Redo => self.history(true, window, cx),
            toolbar::PaneDoes::ZoomMenu => {
                self.zoom_menu = true;
                cx.notify();
            }
            // Only a PDF's pane shows a page number.
            toolbar::PaneDoes::GoToPage => {}
        }
    }

    /// The Zoom dialog's pick: a step, or Fit as the pill's Fit does.
    fn zoom_pick(&mut self, zoom: Option<f32>, cx: &mut Context<Self>) {
        self.zoom_menu = false;
        let Some(zoom) = zoom else {
            self.zoom_to_fit(cx);
            return;
        };
        if self.canvas.is_none() {
            self.page_fit = false;
            self.set_page_zoom(zoom, cx);
            cx.notify();
            return;
        }
        self.tween_canvas(cx, |view, viewport| {
            view.zoom_to(zoom, viewport.center(), viewport)
        });
    }

    /// The Zoom dialog while it is open, its step lit at the zoom shown.
    fn zoom_menu(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.zoom_menu {
            return None;
        }
        let now = self
            .canvas
            .as_ref()
            .map_or(self.view.zoom(), |canvas| canvas.view.zoom());
        Some(toolbar::zoom_dialog(
            now,
            self.canvas.is_some(),
            theme,
            window,
            cx,
            |editor, zoom, _, cx| editor.zoom_pick(zoom, cx),
            |editor, _, cx| {
                editor.zoom_menu = false;
                cx.notify();
            },
        ))
    }

    /// Moves the view with the pane's top when only the top moved, as the
    /// Ribbon's second and third lines come and go: the page scrolls, and a
    /// note space's view pans, by the same height, so the note stays still.
    fn keep_still(&mut self, viewport: Bounds<Pixels>) {
        let Some(last) = self.painted_at.replace(viewport) else {
            return;
        };
        let dy = viewport.top() - last.top();
        // Back in the Dock, the view goes back to where the Ribbon's first
        // line alone left it.
        if !crate::theme::ribbon() {
            let back = std::mem::replace(&mut self.shifted, px(0.));
            if back != px(0.) {
                self.move_view(-back, viewport);
            }
            return;
        }
        if dy == px(0.)
            || last.bottom() != viewport.bottom()
            || last.size.width != viewport.size.width
        {
            return;
        }
        self.shifted += dy;
        self.move_view(dy, viewport);
    }

    /// Moves what the view shows `dy` screen pixels up: a page scrolls on,
    /// and a note space's view pans.
    fn move_view(&mut self, dy: Pixels, viewport: Bounds<Pixels>) {
        if let Some(canvas) = &mut self.canvas {
            canvas.view.pan(point(px(0.), -dy), viewport);
        } else if let Some(frame) = &self.frame
            && let Some(top) = frame.resolve(self.scroll)
        {
            self.scroll = frame.capture(top + self.view.page_length(dy));
        }
    }

    /// What the pane's undo and zoom show: the page, on a note page, and
    /// the zoom, which says so at fit width since it isn't the note's own.
    pub fn corner(&self) -> toolbar::Corner {
        let zoom = match self.page_fitted {
            true => trf!(
                "Fit \u{b7} {percent}%",
                percent = format!("{:.0}", self.view.zoom() * 100.)
            ),
            false => format!("{:.0}%", self.view.zoom() * 100.),
        };
        toolbar::Corner {
            // A note page is one flowing sheet: no page to show. Its `...`
            // counts the words.
            page: None,
            zoom: zoom.into(),
            undo: true,
            pages: None,
        }
    }

    fn page_text(&self, words: bool) -> Option<String> {
        let page = self.page_now?;
        Some(
            match self.words_now.as_ref().map(|(_, w)| w).filter(|_| words) {
                Some(words) => trf!("{page} \u{b7} {words}", page = page, words = words),
                None => page.to_string(),
            },
        )
    }

    /// Whether the words fit in the corner: always with the Ribbon and in
    /// History, which have no Dock, and in the Dock unless they alone
    /// would raise the corner over it.
    fn words_fit(&self, cx: &App) -> bool {
        if crate::theme::ribbon() || self.in_history || self.words_now.is_none() {
            return true;
        }
        let lifts = |words: bool| {
            let corner = toolbar::Corner {
                page: self.page_text(words).map(Into::into),
                ..self.corner()
            };
            self.cluster_lifts(&corner, cx)
        };
        !lifts(true) || lifts(false)
    }

    /// Keeps the page the view is at for the pane's corner, with the
    /// note's words, and draws the corner again when either changes. The
    /// words are counted again only when the document or the selection
    /// changed.
    fn note_page(&mut self, page: Option<surface::PageNumber>, cx: &mut Context<Self>) {
        let words = page.is_some().then(|| self.count_words(cx));
        let before = (
            self.page_now,
            self.words_now.as_ref().map(|(_, w)| *w),
            self.words_fit,
        );
        self.page_now = page;
        self.words_now = words;
        self.words_fit = self.words_fit(cx);
        if before
            != (
                self.page_now,
                self.words_now.as_ref().map(|(_, w)| *w),
                self.words_fit,
            )
        {
            cx.notify();
        }
    }

    /// The note's words and the selection's, from the last count while
    /// nothing they come from changed.
    fn count_words(&self, cx: &App) -> (WordsKey, Words) {
        let library = self.library.read(cx);
        let doc = self.document(cx);
        let key = WordsKey {
            rev: doc.rev(),
            previewing: library.previewing(self.space),
            selection: self.selection.filter(|s| !s.is_caret()),
        };
        if let Some((kept, words)) = &self.words_now
            && *kept == key
        {
            return (key, *words);
        }
        use unicode_segmentation::UnicodeSegmentation;
        let all = match &self.words_now {
            Some((kept, words)) if kept.rev == key.rev && kept.previewing == key.previewing => {
                words.all
            }
            _ => doc
                .iter()
                .map(|(block, _)| block.text().unicode_words().count())
                .sum(),
        };
        let selected = self
            .selected_text(cx)
            .map(|text| text.unicode_words().count());
        (key, Words { all, selected })
    }

    /// The room at the pane's foot that whatever opens near the bottom
    /// keeps clear of: the Dock and the corner, in the Dock style, outside
    /// History.
    pub(super) fn foot_room(&self) -> Pixels {
        match self.in_history {
            true => px(0.),
            false => toolbar::dock_room(self.dock_two.get()),
        }
    }

    /// The zoom controls float at the top and take no room at the foot.
    pub(super) fn foot_clear(&self, _cx: &App) -> Pixels {
        if crate::theme::ribbon() {
            px(0.)
        } else {
            self.foot_room()
        }
    }

    /// How wide the foot's status line may run from the left before the
    /// Dock, or the pane's corner in a pane without one.
    pub(super) fn foot_width(&self, cx: &App) -> Pixels {
        const WIDEST: f32 = 560.;
        if self.in_history || crate::theme::ribbon() {
            return px(WIDEST);
        }
        let pane = f32::from(self.view.viewport().size.width);
        let corner = self.corner();
        let keyed = self.pane_mark.is_none_or(|(_, keyed)| keyed);
        let room = match keyed {
            true => (pane - toolbar::dock_width(self.bar_state(cx), self.pdf)) / 2. - 24.,
            false => pane - toolbar::cluster_width(&corner, self.pane_mark.is_some()) - 46.,
        };
        px(room.clamp(80., WIDEST))
    }

    /// The outline fits between the zoom controls and the Dock.
    pub(super) fn outline_height(&self, cx: &App) -> Pixels {
        const TALLEST: f32 = 420.;
        let pane = f32::from(self.view.viewport().size.height);
        if pane <= 0. {
            return px(TALLEST);
        }
        let foot = f32::from(self.foot_clear(cx)).max(12.);
        px((pane - outline::TOP - foot).clamp(80., TALLEST))
    }

    /// The Dock's corner for this pane, outside History in the Dock style:
    /// on a bar, undo and redo at its left end and the zoom at its right,
    /// left of the note's own corner. It rises above the Dock in a keyed
    /// pane too narrow for both.
    fn cluster(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        if self.in_history || crate::theme::ribbon() {
            return vec![];
        }
        let corner = self.corner();
        // On the cover, drawn for the picture behind them: undo and redo
        // for its left end, the zoom for its right.
        let glass = self.bar_glass();
        let (left, right) = match glass {
            Some(tone) => (
                theme.over_picture(tone.left),
                theme.over_picture(tone.right),
            ),
            None => (*theme, *theme),
        };
        let editor = cx.entity().downgrade();
        let press: toolbar::PanePress = std::rc::Rc::new(move |does, window, cx| {
            if let Some(editor) = editor.upgrade() {
                editor.update(cx, |editor, cx| {
                    window.focus(&editor.focus.clone(), cx);
                    editor.press_pane(does, window, cx)
                })
            }
        });
        // In one row with the note's own corner, left of it, or under it
        // in a pane too narrow for both.
        // On a note page, in its bar's row, or the bar's second row.
        let top = match self.page_bar_height() {
            Some(_) => PAGE_BAR_ROW_TOP,
            None => toolbar::CLUSTER_TOP,
        } - self.bar_shift();
        let at = match self.cluster_stacked() {
            true => (px(top + toolbar::CLUSTER_ROW + 6.), px(CORNER_RIGHT)),
            false => (px(top), px(CORNER_RIGHT + self.corner_width + 4.)),
        };
        // In a note page's bar, or on a note space's head strip, its
        // buttons sit flat on the bar, as the note's own corner beside them
        // does: no pill over the text. Lifted over the Dock, it floats.
        let flat = self.history_room() > 0.;
        let [history_keys, zoom_keys] = &self.bar_keys;
        let history = flat
            .then(|| {
                let at = (px(top), px(HISTORY_LEFT));
                toolbar::history_at(&corner, None, at, history_keys, press.clone(), &left, cx)
            })
            .flatten();
        let zoom = toolbar::cluster_at(
            corner,
            None,
            None,
            at,
            flat,
            flat.then_some(zoom_keys),
            press,
            &right,
            cx,
        );
        history.into_iter().chain(Some(zoom)).collect()
    }

    /// How wide undo and redo are at the left end of this pane's bar, with
    /// the gap after them; 0 where they float in the corner's pill, as over
    /// the Dock or on a note space too narrow for one row.
    pub fn history_room(&self) -> f32 {
        if self.in_history || crate::theme::ribbon() {
            return 0.;
        }
        let flat =
            self.page_bar_height().is_some() || (self.canvas.is_some() && !self.cluster_stacked());
        match flat {
            true => HISTORY_LEFT + toolbar::history_width(&self.corner()) + 6.,
            false => 0.,
        }
    }

    /// Whether the last Dock drawn for this editor took two lines.
    pub fn dock_two(&self) -> bool {
        self.dock_two.get()
    }

    /// Whether this pane's corner rises above the Dock: only the pane with
    /// the keys has a Dock.
    pub fn cluster_lifts(&self, corner: &toolbar::Corner, cx: &App) -> bool {
        let keyed = self.pane_mark.is_none_or(|(_, keyed)| keyed);
        let pane = f32::from(self.view.viewport().size.width);
        keyed
            && pane > 0.
            && toolbar::cluster_lifts(
                pane,
                toolbar::dock_width(self.bar_state(cx), self.pdf),
                toolbar::cluster_width(corner, self.pane_mark.is_some()),
            )
    }

    pub fn bar_state(&self, cx: &App) -> toolbar::State {
        match (&self.draw, self.text_row) {
            (Some(draw), _) => toolbar::State::Draw {
                tool: draw.gesture.tool(),
                canvas: self.document(cx).layout() == Layout::Canvas,
                keep: self.keep_tool,
            },
            (None, true) => toolbar::State::Text {
                at: match self.selection {
                    Some(at) => self.bar_target(at, cx),
                    None if self.can_preset_canvas_text() => Some(toolbar::Target::pending(
                        self.pending_kind,
                        self.typing_marks,
                    )),
                    None => None,
                },
            },
            (None, false) => toolbar::State::Main {
                canvas: self.canvas.is_some() && !self.pdf,
                hand: self.hand,
                card: self.can_preset_canvas_text() && self.pending_kind == BlockKind::Card,
            },
        }
    }

    /// What the text row lights for the selection `at`, read again only
    /// when the document, the selection, or the typing marks changed.
    fn bar_target(&self, at: Selection, cx: &App) -> Option<toolbar::Target> {
        let doc = self.document(cx);
        let key = BarKey {
            rev: doc.rev(),
            previewing: self.library.read(cx).previewing(self.space),
            at,
            typing: self.typing_marks,
        };
        if let Some(kept) = self.bar_target.get()
            && kept.key == key
        {
            return kept.target;
        }
        let target = toolbar::Target::read(doc, at, self.typing_marks);
        self.bar_target.set(Some(BarTarget { key, target }));
        target
    }

    fn toggle_done(&mut self, block: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let was_unchecked = matches!(
            self.document(cx).block(block).map(Block::kind),
            Some(BlockKind::Check { done: false })
        );
        self.begin_input();
        // With no caret, as a click on a picked box's checkbox on a note space
        // has none, it ticks at the pick, which stays.
        let ticked = match self.selection {
            Some(_) => self.apply(|_, _| Some(Edit::ToggleDone { block }), window, cx),
            None => {
                let at = self.canvas_selected();
                self.commit(at, Edit::ToggleDone { block }, window, cx)
            }
        };
        if ticked {
            if was_unchecked && crate::motion::enabled() {
                self.check_pops.insert(block, Instant::now());
            } else {
                self.check_pops.remove(&block);
            }
        }
    }

    /// Puts the caret in card `block` to write in it, at its question's
    /// end, as Study's Edit does. False when it is no card of this note.
    pub fn edit_card(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(card) = self
            .document(cx)
            .block(block)
            .filter(|b| b.kind() == BlockKind::Card)
        else {
            return false;
        };
        let offset = flumen_model::CardParts::of(card.text()).question.end;
        if self.canvas.is_some() {
            self.land_canvas(
                Selected::Text(Selection::caret(Caret { block, offset })),
                cx,
            );
        }
        self.write_in_card(block, offset, cx);
        window.notify_text_input_changed(&self.focus);
        true
    }

    /// A picked image goes to the clipboard as its file. Text copies as
    /// text, which leaves out any image in the span.
    /// `Tab` and `Shift+Tab`: list lines in the selection move a level in
    /// or out, as one step. In a table they move to the next cell or the
    /// one before, and `Tab` in the last cell adds a row. Elsewhere `Tab`
    /// types a tab, as it always has.
    fn indent(&mut self, out: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.indent_or_leave(out, true, window, cx);
    }

    /// `Tab` and `Shift+Tab`. Off a list and a table, `Shift+Tab` moves the
    /// keys back only when `may_leave`: a Vim macro playing keys must not
    /// take the focus from the note it is still editing.
    pub(super) fn indent_or_leave(
        &mut self,
        out: bool,
        may_leave: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selection) = self.selection else {
            return;
        };
        if self.caret_on_face(cx) || self.marked.is_some() {
            return;
        }
        let op = match out {
            true => flumen_model::TableOp::Prev,
            false => flumen_model::TableOp::Next,
        };
        if self.table_op(op, window, cx) {
            return;
        }
        let doc = self.document(cx);
        let lists = doc
            .range(selection.anchor, selection.head)
            .is_some_and(|range| {
                let (Some(first), Some(last)) = (
                    doc.index_of(range.start().block),
                    doc.index_of(range.end().block),
                ) else {
                    return false;
                };
                (first..=last).any(|ix| doc.get(ix).is_some_and(|b| b.kind().is_list()))
            });
        if lists {
            self.begin_input();
            self.apply(
                |doc, at| {
                    Some(Edit::Indent {
                        range: doc.range(at.anchor, at.head)?,
                        out,
                    })
                },
                window,
                cx,
            );
        } else if !out {
            // Off a list, `Tab` indents with spaces to the next stop of
            // four, which every font shows and every export keeps; a tab
            // character draws no width. Over a selection in more than one
            // block it does nothing rather than replace the text.
            if selection.anchor.block != selection.head.block {
                return;
            }
            let Some(text) = doc.block(selection.head.block).map(|b| b.text().to_owned()) else {
                return;
            };
            let start = selection.anchor.offset.min(selection.head.offset) as usize;
            let column = text[..start.min(text.len())]
                .rsplit('\n')
                .next()
                .map_or(0, |line| line.chars().count());
            let spaces = " ".repeat(TAB_STOP - column % TAB_STOP);
            self.begin_input();
            let target = (selection.anchor, selection.head);
            self.insert(target, &spaces, InsertBy::Typing, window, cx);
        } else if let Some(cut) = self.leading_indent(selection, cx) {
            // `Shift+Tab` takes one stop of the line's own indent back.
            let block = selection.head.block;
            let at = |offset: u32| flumen_model::Point { block, offset };
            self.begin_input();
            self.insert((at(0), at(cut)), "", InsertBy::Typing, window, cx);
            let back = |point: flumen_model::Point| at(point.offset.saturating_sub(cut));
            self.selection = Some(Selection {
                anchor: back(selection.anchor),
                head: back(selection.head),
            });
            cx.notify();
        } else if may_leave {
            // With nothing to take back, `Shift+Tab` moves the keys back, the
            // keyboard's way to the note's controls; `Tab` never leaves.
            window.focus_prev(cx);
        }
    }

    /// How many bytes of indent `Shift+Tab` takes from the start of the
    /// caret's line: up to one stop of spaces, or a tab. `None` when the
    /// selection spans blocks or the line starts with neither.
    fn leading_indent(&self, selection: Selection, cx: &App) -> Option<u32> {
        if selection.anchor.block != selection.head.block {
            return None;
        }
        let doc = self.document(cx);
        let text = doc.block(selection.head.block)?.text();
        let cut = match text.starts_with('\t') {
            true => 1,
            false => text
                .bytes()
                .take(TAB_STOP)
                .take_while(|b| *b == b' ')
                .count() as u32,
        };
        (cut > 0).then_some(cut)
    }

    fn copy(&mut self, _: &Copy, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_box_picture(window, cx) || self.copy_pick(window, cx) || self.copy_cards(cx) {
            return;
        }
        if let Some(image) = self.picked_image(cx) {
            self.copy_image(image, None, cx);
            return;
        }
        if self.copy_rich(cx) {
            return;
        }
        let Some(selection) = self.selection else {
            return;
        };
        let doc = self.document(cx);
        if let Some(range) = doc.range(selection.anchor, selection.head)
            && !range.is_empty()
        {
            let text = doc.text_in(range);
            crate::replay::write_clipboard(ClipboardItem::new_string(text), cx);
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.cut_pick(window, cx) || self.cut_cards(window, cx) {
            return;
        }
        if self.picked_image(cx).is_some() {
            self.copy(&Copy, window, cx);
            if !self.delete_picked(window, cx) {
                self.delete(Dir::Forward, Unit::Grapheme, window, cx);
            }
            return;
        }
        if self.selection.is_none_or(|selection| selection.is_caret()) {
            return;
        }
        self.copy(&Copy, window, cx);
        self.delete(Dir::Back, Unit::Grapheme, window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.paste_pick(window, cx) || self.paste_cards(window, cx) {
            return;
        }
        self.begin_input();
        if let Some(item) = crate::replay::read_clipboard(cx) {
            self.paste_item(&item, window, cx);
        }
    }

    /// Pastes over the selection, or starts a box at a pending click. An
    /// image goes in as `take_images` lands it, unless there is text.
    fn paste_item(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        let offered = intake::offered_by(item);
        if !offered.is_empty() {
            return self.take_images(offered, intake::Landing::Paste, window, cx);
        }
        if self.paste_rich(item, window, cx) {
            return;
        }
        let Some(text) = item.text() else {
            return;
        };
        if self.paste_link(&text, window, cx) {
            return;
        }
        if let Some(selection) = self.selection {
            let target = (selection.anchor, selection.head);
            self.insert(target, &text, InsertBy::Paste, window, cx);
        } else {
            self.start_box(&text, InsertBy::Paste, window, cx);
        }
    }

    /// Replaces `target` with typed, composed, or pasted text, which takes
    /// the marks of the character before it.
    fn insert(
        &mut self,
        target: (Caret, Caret),
        text: &str,
        by: InsertBy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A face shows one side of a card, so nothing is typed into it.
        if self.caret_on_face(cx) {
            self.input_at = None;
            return false;
        }
        let typing_marks = self.typing_marks;
        self.apply(
            |doc, _| {
                let range = doc.range(target.0, target.1)?;
                Some(Edit::Insert {
                    range,
                    text: text.into(),
                    marks: typing_marks.unwrap_or_else(|| doc.inherited_marks(range.start())),
                    by,
                })
            },
            window,
            cx,
        )
    }

    /// Backspace and Delete: the selection if there is one, else one
    /// grapheme or word. Backspace at a block start has its own edit, which
    /// turns a list item into a paragraph or joins a paragraph to the block
    /// above.
    fn delete(&mut self, dir: Dir, unit: Unit, window: &mut Window, cx: &mut Context<Self>) {
        if self.caret_on_face(cx) {
            return;
        }
        self.begin_input();
        // The line after the hidden title heading starts the page as shown,
        // so Backspace at its start never joins it to that heading.
        let after_title = self.title_block(cx).and_then(|hidden| {
            let doc = self.document(cx);
            doc.get(doc.index_of(hidden)? + 1).map(|block| block.id())
        });
        self.apply(
            |doc, at| {
                let range = doc.range(at.anchor, at.head)?;
                if dir == Dir::Back
                    && range.is_empty()
                    && at.head.offset == 0
                    && Some(at.head.block) == after_title
                    && doc.block(at.head.block).is_some_and(|block| {
                        block.kind() == BlockKind::Paragraph && block.depth() == 0
                    })
                {
                    return None;
                }
                if !range.is_empty() {
                    return Some(Edit::Delete {
                        range,
                        by: DeleteBy::Selection,
                    });
                }
                // The caret on an image is its pick, which either key
                // removes, even when nothing follows it.
                if doc
                    .block(at.head.block)
                    .is_some_and(|block| block.kind().is_image())
                {
                    return Some(Edit::Delete {
                        range,
                        by: DeleteBy::Char,
                    });
                }
                if dir == Dir::Back && at.head.offset == 0 {
                    return Some(Edit::BackspaceAtStart {
                        block: at.head.block,
                    });
                }
                let by = match unit {
                    Unit::Grapheme => DeleteBy::Char,
                    Unit::Word => DeleteBy::Word,
                };
                let range = motion::delete_range(doc, at.head, dir, unit)?;
                Some(Edit::Delete { range, by })
            },
            window,
            cx,
        );
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.note_pick_key(note_pick::PickKey::Enter, window, cx) {
            return;
        }
        if self.place_by_keys(window, cx) {
            return;
        }
        if self.selection.is_none() {
            self.canvas_enter(window, cx);
            return;
        }
        if self.write_in_picked(cx) {
            return;
        }
        self.begin_input();
        self.apply(
            |doc, at| {
                Some(Edit::Break {
                    range: doc.range(at.anchor, at.head)?,
                })
            },
            window,
            cx,
        );
    }

    /// With no caret, the arrows act on a canvas's pick or view, and `Shift`
    /// goes further.
    fn horizontal(
        &mut self,
        dir: Dir,
        unit: Unit,
        select: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if unit == Unit::Grapheme
            && self.draw.is_some()
            && self.nudge_pick([dir.sign(), 0.], select, window, cx)
        {
            return;
        }
        let Some(selection) = self.selection else {
            if unit == Unit::Grapheme {
                self.canvas_arrow([dir.sign(), 0.], select, window, cx);
            }
            return;
        };
        let doc = self.document(cx);
        let head = match self.cards.step(doc, selection.head, dir) {
            Some(head) => head,
            None => match doc.range(selection.anchor, selection.head) {
                Some(range) if !select && !range.is_empty() && unit == Unit::Grapheme => {
                    match dir {
                        Dir::Back => range.start(),
                        Dir::Forward => range.end(),
                    }
                }
                _ => motion::horizontal(doc, selection.head, dir, unit),
            },
        };
        // Right at the very end of a last card, image, or code block goes
        // on to a new line after it; a selection only collapses.
        if !select
            && dir == Dir::Forward
            && selection.is_caret()
            && head == selection.head
            && self.past_end(head, window, cx)
        {
            return;
        }
        self.move_head(head, select, Affinity::Downstream, cx);
    }

    fn vertical(&mut self, dir: Dir, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.vertical_by(dir, select, true, window, cx);
    }

    /// Up or Down. On the first or last row `edge` goes to the row's
    /// start or end, as the app's keys do; without it the caret stays, as
    /// Vim's `j` and `k` do. True when the caret went to another row.
    pub(super) fn vertical_by(
        &mut self,
        dir: Dir,
        select: bool,
        edge: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.draw.is_some() && self.nudge_pick([0., dir.sign()], select, window, cx) {
            return true;
        }
        let Some(head) = self.selection.map(|selection| selection.head) else {
            self.canvas_arrow([0., dir.sign()], select, window, cx);
            return false;
        };
        if let Some(step) = self.cards.step(self.document(cx), head, dir) {
            if !select && dir == Dir::Forward && step == head && self.past_end(head, window, cx) {
                return true;
            }
            self.move_head(step, select, Affinity::Downstream, cx);
            return step != head;
        }
        // Down from the last row of a last card, image, code block, or
        // table goes on to a new line after it.
        if !select && dir == Dir::Forward && self.spare_line_below(window, cx) {
            return true;
        }
        let frame = self.fresh_frame(window, cx);
        let Some(block) = frame.index_of(head.block) else {
            return false;
        };
        let at = Spot {
            block,
            offset: head.offset,
        };
        let Some(mut blocks) = self.scope(cx) else {
            return false;
        };
        // The hidden title heading isn't a row anyone sees, so no move
        // goes into it: Up from the first line shown is at the edge.
        if let Some(hidden) = self.title_block(cx).and_then(|id| frame.index_of(id))
            && blocks.start == hidden
            && hidden + 1 < blocks.end
        {
            blocks.start = hidden + 1;
        }
        let goal = self.goal(&frame, at, window, cx);
        let affinity = self.affinity;
        let mut layout = |ix: usize| self.layout_of(&frame, ix, window, cx);
        let ((spot, affinity), moved) =
            motion::vertical_moved(at, affinity, goal, dir, blocks, &mut layout);
        if !moved && !edge {
            return false;
        }
        let head = Caret {
            block: frame.id(spot.block),
            offset: spot.offset,
        };
        self.move_head(head, select, affinity, cx);
        self.goal_x = Some(goal);
        moved
    }

    /// Down from the last row of a last card, image, code block, or table
    /// adds a new line after it and goes there. False, changing nothing,
    /// anywhere else.
    pub(super) fn spare_line_below(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(head) = self.selection.map(|selection| selection.head) else {
            return false;
        };
        if let Some(step) = self.cards.step(self.document(cx), head, Dir::Forward) {
            return step == head && self.past_end(head, window, cx);
        }
        let frame = self.fresh_frame(window, cx);
        let Some(block) = frame.index_of(head.block) else {
            return false;
        };
        if block + 1 != frame.len() {
            return false;
        }
        let at = Spot {
            block,
            offset: head.offset,
        };
        let goal = self.goal(&frame, at, window, cx);
        let layout = self.layout_of(&frame, block, window, cx);
        let row = layout.row_of(head.offset, self.affinity);
        let last_row = layout
            .row_step(row, true, goal - layout.style.inset)
            .is_none();
        last_row && self.past_end(head, window, cx)
    }

    /// The x Up, Down, PageUp, and PageDown aim for, from the block's left
    /// edge, so a list's inset doesn't move the caret on screen.
    fn goal(&mut self, frame: &Frame, at: Spot, window: &mut Window, cx: &App) -> Pixels {
        if let Some(goal) = self.goal_x {
            return goal;
        }
        let layout = self.layout_of(frame, at.block, window, cx);
        let row = layout.row_of(at.offset, self.affinity);
        layout.x_for(row, at.offset) + layout.style.inset
    }

    /// PageUp and PageDown move the caret about one viewport and the view
    /// by as much, so the caret keeps its place on screen. A target row that
    /// isn't measured is shaped first, so the caret lands where it will
    /// stay. On a canvas the caret stays in its box, and with no caret the
    /// view moves a viewport.
    fn page(&mut self, dir: Dir, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.page_by(dir, 1., select, window, cx);
    }

    /// `page` by `part` of a viewport: Vim's `Ctrl+D` and `Ctrl+U` move
    /// half of one.
    fn page_by(
        &mut self,
        dir: Dir,
        part: f32,
        select: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(head) = self.selection.map(|selection| selection.head) else {
            self.on_canvas(cx, |canvas, viewport| {
                let height = match dir {
                    Dir::Back => viewport.size.height,
                    Dir::Forward => -viewport.size.height,
                };
                canvas.view.pan(point(px(0.), height), viewport);
            });
            return;
        };
        let mut frame = self.fresh_frame(window, cx);
        let (Some(block), Some(blocks), Some((start, end))) = (
            frame.index_of(head.block),
            self.scope(cx),
            self.scope_ends(cx),
        ) else {
            return;
        };
        let at = Spot {
            block,
            offset: head.offset,
        };
        let goal = self.goal(&frame, at, window, cx);
        let distance = match dir {
            Dir::Back => -self.view.height() * part,
            Dir::Forward => self.view.height() * part,
        };
        let affinity = self.affinity;
        let (head, landed) = loop {
            match frame.landing(at, affinity, goal, distance, blocks.clone()) {
                Landing::At(spot, affinity) => {
                    let head = Caret {
                        block: frame.id(spot.block),
                        offset: spot.offset,
                    };
                    break (head, affinity);
                }
                Landing::Start => break (start, Affinity::Downstream),
                Landing::End => break (end, Affinity::Downstream),
                Landing::Measure(ix) => {
                    self.layout_of(&frame, ix, window, cx);
                    frame = self.fresh_frame(window, cx);
                }
            }
        };
        let after = frame.index_of(head.block).and_then(|block| {
            let spot = Spot {
                block,
                offset: head.offset,
            };
            frame.caret_rect(spot, landed)
        });
        if let (Some(before), Some(after)) = (frame.caret_rect(at, affinity), after) {
            if self.canvas.is_some() {
                let screen = self.view.to_screen(after).top() - self.view.to_screen(before).top();
                self.on_canvas(cx, |canvas, viewport| {
                    canvas.view.pan(point(px(0.), -screen), viewport);
                });
            } else {
                self.scroll = frame.capture(self.view.follow(before, after));
            }
        }
        self.move_head(head, select, landed, cx);
        self.goal_x = Some(goal);
    }

    /// The caret places on the screen's top and bottom rows that show
    /// whole, for Vim's `H`, `M`, and `L`.
    fn screen_rows(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Caret, Caret)> {
        let frame = self.fresh_frame(window, cx);
        let view = self.view.at(frame.resolve(self.scroll)?);
        let hit = |part: f32| {
            let (spot, _) = frame.hit(view.down_the_view(part))?;
            Some(Caret {
                block: frame.id(spot.block),
                offset: spot.offset,
            })
        };
        Some((hit(0.)?, hit(1.)?))
    }

    fn row_edge(&mut self, dir: Dir, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(head) = self.selection.map(|selection| selection.head) else {
            return;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(block) = frame.index_of(head.block) else {
            return;
        };
        let layout = self.layout_of(&frame, block, window, cx);
        let (offset, affinity) = motion::row_edge(&layout, head.offset, self.affinity, dir);
        let head = Caret {
            block: head.block,
            offset,
        };
        self.move_head(head, select, affinity, cx);
    }

    /// `Ctrl+Home` and `Ctrl+End` go to the document's start and end, or a
    /// text box's on a canvas. On Pages `Ctrl+Home` also scrolls to the
    /// frame's top, so the document's start looks the same as when it
    /// opens.
    fn document_edge(&mut self, dir: Dir, select: bool, cx: &mut Context<Self>) {
        let Some((start, end)) = self.scope_ends(cx) else {
            return;
        };
        let head = match dir {
            Dir::Back => start,
            Dir::Forward => end,
        };
        self.move_head(head, select, Affinity::Downstream, cx);
        if dir == Dir::Back && self.canvas.is_none() {
            self.scroll = ScrollAnchor::Start;
        }
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        if self.pick_everything(window, cx) {
            return;
        }
        let Some((start, end)) = self.scope_ends(cx) else {
            return;
        };
        self.move_head(end, false, Affinity::Downstream, cx);
        self.set_anchor(start, cx);
    }

    /// Moves the anchor of the selection a caret move just made.
    fn set_anchor(&mut self, anchor: Caret, cx: &App) {
        if let Some(selection) = self.selection {
            self.place_selection(
                Selection {
                    anchor,
                    ..selection
                },
                cx,
            );
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        InkReport::pressed(cx);
        self.cancel_camera_tween();
        window.focus(&self.focus, cx);
        if self.composition_holds_press(cx) {
            return;
        }
        if event.button == MouseButton::Left && self.press_table_grip(event.position, window, cx) {
            return;
        }
        // A plain click only places the caret; `Ctrl` opens the link.
        if self.press_link(event.position, command_held(&event.modifiers), window, cx) {
            return;
        }
        if let Some(canvas) = &self.canvas {
            let panning = matches!(canvas.pointer, Pointer::Panning { .. });
            if self.hand && self.draw.is_none() && !panning {
                self.canvas_hand_down(event.position, cx);
                return;
            }
            if self.draw.is_some() && !panning {
                self.canvas_draw_press(event, window, cx);
            } else {
                self.canvas_press(event, window, cx);
            }
            return;
        }
        let Some(frame) = self.frame.clone() else {
            return;
        };
        let at = self.view.to_page(event.position);
        if self.draw.is_none() && self.press_image_handle(&frame, at, cx) {
            return;
        }
        if self.draw.is_some() {
            self.page_draw_press(&frame, at, event, window, cx);
            return;
        }
        self.press_text(&frame, at, event, window, cx);
    }

    /// A press on text: on a checkbox it toggles it, and anywhere else it
    /// places the caret and starts a drag that selects by the unit the
    /// click count chose.
    fn press_text(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A press in the empty space below a last card, image, or code
        // block writes on a new line after it, as a document editor does.
        if event.click_count <= 1
            && !event.modifiers.shift
            && frame.below_end(at)
            && self.add_end_line(window, cx)
        {
            return;
        }
        if let Some(ix) = frame.checkbox_at(at) {
            if event.click_count <= 1 {
                self.toggle_done(frame.id(ix), window, cx);
            }
            return;
        }
        // A page card's `×` removes it, with Undo.
        if event.click_count <= 1
            && let Some(ix) = frame.face_close_at(at)
        {
            let id = frame.id(ix);
            // Nothing else changes, as in the design: the caret stays where
            // it was, or there is none, so the next card never opens to
            // be written in.
            let kept = self
                .selection
                .filter(|at| at.anchor.block != id && at.head.block != id);
            let selected = match kept {
                Some(at) => flumen_model::Selected::Text(at),
                None => flumen_model::Selected::Nothing,
            };
            self.commit(
                selected,
                flumen_model::Edit::RemoveBlocks {
                    first: id,
                    last: id,
                },
                window,
                cx,
            );
            // The edit puts the caret where the card was, in what follows
            // it; it goes back to where it was.
            if self.selection != kept {
                self.selection = kept;
                cx.notify();
            }
            return;
        }
        // A page card's Done stops writing in it, as Esc does.
        if event.click_count <= 1 && frame.card_done_at(at).is_some() && self.stop_writing_card(cx)
        {
            return;
        }
        if self.press_card_face(frame, at, event, cx) {
            return;
        }
        if event.click_count <= 1
            && !event.modifiers.shift
            && self.press_image(frame, at, event.position, cx)
        {
            return;
        }
        let Some((spot, affinity)) = frame.hit(at) else {
            return;
        };
        let at = Caret {
            block: frame.id(spot.block),
            offset: spot.offset,
        };
        let unit = match event.click_count {
            0 | 1 => DragUnit::Char,
            2 => DragUnit::Word,
            _ => DragUnit::Block,
        };
        if unit == DragUnit::Char && event.modifiers.shift {
            self.move_head(at, true, affinity, cx);
            let anchor = self.selection.map_or(at, |selection| selection.anchor);
            self.drag = Some(Drag {
                unit,
                first: (anchor, anchor),
                position: event.position,
            });
            return;
        }
        let first = self.unit_at(at, unit, cx);
        self.move_head(first.1, false, affinity, cx);
        self.set_anchor(first.0, cx);
        self.drag = Some(Drag {
            unit,
            first,
            position: event.position,
        });
    }

    /// The start and end of the word or block around `at`.
    fn unit_at(&self, at: Caret, unit: DragUnit, cx: &App) -> (Caret, Caret) {
        let text = self.document(cx).block(at.block).map_or("", |b| b.text());
        let (start, end) = match unit {
            DragUnit::Char => (at.offset, at.offset),
            DragUnit::Word => motion::word_at(text, at.offset),
            DragUnit::Block => (0, text.len() as u32),
        };
        let caret = |offset| Caret {
            block: at.block,
            offset,
        };
        (caret(start), caret(end))
    }

    /// A left press in draw mode on a note page: on a handle of the pick it
    /// takes the handle, the lasso picks what it lands on, and otherwise the
    /// tool starts.
    fn page_draw_press(
        &mut self,
        frame: &Rc<Frame>,
        at: PagePoint,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.press_grip(event, window, cx) {
            return;
        }
        let extra = self.pick_extra(frame, cx);
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return;
        };
        if let Some(draw) = &mut self.draw {
            draw.fresh = None;
            let mut screen =
                OnScreen::new(doc, frame, &self.view, &mut self.inks).with_pick_extra(extra);
            draw.gesture
                .press(at, frame.drawable_at(at), self.style.eraser, &mut screen);
            if let Some((from, to, radius)) = draw.gesture.erase_step(at) {
                self.erase_drawn(frame, from, to, radius, cx);
            }
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The pointer at the pane's top brings the page's bar back.
        self.point_bar(event.position, cx);
        self.cards.pointer_moved(event.position);
        if event.pressed_button.is_none() {
            self.hover_links(event.position, cx);
        }
        if let Some(auto) = self.auto.as_mut() {
            auto.pointer(event.position);
            return;
        }
        if self.drag_table_grip(event, cx) {
            return;
        }
        if self.drag_grip(event, window, cx) {
            return;
        }
        if self.canvas_move(event, window, cx)
            || self.drag_image_handle(event, cx)
            || self.drag_image(event, cx)
        {
            return;
        }
        if self.draw.is_some() {
            self.draw_move(event, window, cx);
            return;
        }
        let Some(drag) = &mut self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        drag.position = event.position;
        self.extend_drag(cx);
    }

    /// Starts over on what the note shows now, as History shows an earlier
    /// version in its place or the note again: the caret goes to the start
    /// of a page, a canvas picks nothing, and whatever was half done, a
    /// drag, a composition, a field, or the find bar, ends, so nothing names
    /// what the other document holds.
    pub fn reset_for_history(&mut self, cx: &mut Context<Self>) {
        self.end_drag();
        self.marked = None;
        self.ime_placed = None;
        self.typing_marks = None;
        self.pending_label = None;
        self.alt_edit = None;
        self.link_edit = None;
        self.hover_link = None;
        self.restore_offer = None;
        self.note_pick = None;
        self.find = None;
        self.fitted = None;
        self.goal_x = None;
        self.input_at = None;
        match self.canvas.as_mut() {
            Some(canvas) => {
                canvas.pointer = Pointer::Idle;
                self.selection = None;
            }
            None => {
                self.selection = self
                    .library
                    .read(cx)
                    .shown(self.space)
                    .and_then(|doc| doc.start())
                    .map(Selection::caret);
            }
        }
        cx.notify();
    }

    /// Ends a drag whose mouse-up this editor won't see, because it left
    /// the screen while the button was down.
    pub fn end_drag(&mut self) {
        self.drag = None;
        self.resizing = None;
        self.image_move = None;
        self.pick_drag = None;
        self.grip_drag = None;
        if let Some(draw) = &mut self.draw {
            draw.gesture.cancel();
        }
        self.cancel_canvas_gesture();
    }

    fn mouse_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_card_press(cx);
        if self.release_table_grip(window, cx) {
            return;
        }
        if self.release_grip(window, cx) {
            return;
        }
        if self.canvas.is_some() {
            self.canvas_release(window, cx);
            if self.draw.is_some() {
                self.draw_up(window, cx);
            }
            if self.drag.take().is_some() {
                cx.notify();
            }
            return;
        }
        if self.release_image_handle(window, cx) || self.release_image(window, cx) {
            return;
        }
        if self.draw.is_some() {
            self.draw_up(window, cx);
            return;
        }
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    /// `Ctrl+D` copies what is picked, and with nothing picked turns draw
    /// mode on or off.
    fn draw_key(&mut self, _: &ToggleDraw, window: &mut Window, cx: &mut Context<Self>) {
        if !self.duplicate_pick(window, cx) {
            self.toggle_draw(&ToggleDraw, window, cx);
        }
    }

    fn toggle_draw(&mut self, _: &ToggleDraw, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_some() {
            self.canvas_draw_key(window, cx);
        }
        self.close_capture_menu(window, cx);
        self.style = draw_prefs::style(cx);
        // A pen in the accent's ink takes the accent there is now.
        let theme = cx.global::<Theme>();
        self.style.pen.color = ink::follow_accent(self.style.pen.color, theme);
        self.draw = match self.draw {
            Some(_) => None,
            None => Some(Draw::new(Tool::Pen)),
        };
        self.drag = None;
        self.resizing = None;
        cx.notify();
    }

    /// Sizes the erasers while one is the tool, and else what the tool
    /// draws with.
    fn set_width(&mut self, width: InkWidth, cx: &mut Context<Self>) {
        let tool = self
            .draw
            .as_ref()
            .map_or(Tool::Pen, |draw| draw.gesture.tool());
        *self.style.width(tool) = width;
        draw_prefs::save_style(self.style, cx);
        cx.notify();
    }

    fn set_color(&mut self, color: InkColor, cx: &mut Context<Self>) {
        self.style.pen.color = color;
        draw_prefs::save_style(self.style, cx);
        cx.notify();
    }

    /// `Esc` cancels what the pointer is doing, and otherwise leaves draw
    /// mode.
    fn leave_draw(&mut self, _: &LeaveDraw, window: &mut Window, cx: &mut Context<Self>) {
        if self.restore_offer.take().is_some() {
            cx.notify();
            return;
        }
        if self.note_pick_key(note_pick::PickKey::Escape, window, cx)
            || self.close_capture_menu(window, cx)
            || (self.draw.is_none() && self.close_find(window, cx))
            || (self.draw.is_none() && self.stop_writing_card(cx))
            || self.canvas_escape(window, cx)
        {
            return;
        }
        match &mut self.draw {
            None if self.text_row => self.text_row = false,
            None => cx.propagate(),
            Some(draw) => {
                if draw.fresh.take().is_none() && !draw.gesture.escape() {
                    self.draw = None;
                }
            }
        }
        cx.notify();
    }

    /// Opens the draw row with a shape or line tool, from its letter on a
    /// note space with nothing to type into.
    fn take_quick_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_none() || self.pdf {
            return;
        }
        self.hand = false;
        self.text_row = false;
        self.pending_kind = BlockKind::Paragraph;
        if self.draw.is_none() {
            self.toggle_draw(&ToggleDraw, window, cx);
        }
        self.choose(tool, cx);
        cx.notify();
    }

    /// Takes a tool and drops what was picked.
    fn choose(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if let Some(draw) = &mut self.draw {
            draw.gesture.choose(tool);
            draw.fresh = None;
            draw.erased_shapes.clear();
            draw.erased_lines.clear();
            if let Some(canvas) = &mut self.canvas
                && matches!(
                    canvas.pointer,
                    Pointer::Selected { .. } | Pointer::Line { .. }
                )
            {
                canvas.pointer = Pointer::Idle;
            }
            cx.notify();
        }
    }

    /// Follows the pointer with the button down, and notices it moving to
    /// or from where a stroke may start, which changes the cursor.
    fn draw_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(draw), Some(frame)) = (&mut self.draw, self.frame.clone()) else {
            return;
        };
        let at = self.view.to_page(event.position);
        let over_drawable = frame.drawable_at(at).is_some();
        if over_drawable != draw.over_drawable || draw.gesture.tool().erases().is_some() {
            draw.over_drawable = over_drawable;
            cx.notify();
        }
        if let Gesture::Idle(_) = draw.gesture {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.draw_up(window, cx);
            return;
        }
        let erasing = draw.gesture.erase_step(at);
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return;
        };
        let mut screen = OnScreen::new(doc, &frame, &self.view, &mut self.inks);
        draw.gesture.drag(at, &mut screen);
        if let Gesture::Shaping(draft) = &mut draw.gesture {
            draft.shift = event.modifiers.shift;
        }
        if let Some((from, to, radius)) = erasing {
            self.erase_drawn(&frame, from, to, radius, cx);
        }
        cx.notify();
    }

    /// The button goes up: a stroke is added, the erased strokes are cut
    /// or removed, each as one undo step. On a canvas the lasso's loop
    /// becomes the pointer's pick.
    fn draw_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draw) = &mut self.draw else {
            return;
        };
        let Some(frame) = self.frame.clone() else {
            return;
        };
        if self.canvas.is_some()
            && let Gesture::Looping(live) = &draw.gesture
        {
            let ring = live.points.clone();
            draw.gesture = Gesture::Idle(Tool::Lasso);
            if !self.lasso_click(&frame, &ring, cx) {
                self.pick_in_loop(&frame, &ring, cx);
            }
            cx.notify();
            return;
        }
        let ring = match &draw.gesture {
            Gesture::Looping(live) => Some(live.points.clone()),
            _ => None,
        };
        let moved = draw.gesture.picked().and_then(pointer::Picked::of_ink);
        let extra = self.pick_extra(&frame, cx);
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return;
        };
        let Some(draw) = &mut self.draw else {
            return;
        };
        let mut screen =
            OnScreen::new(doc, &frame, &self.view, &mut self.inks).with_pick_extra(extra);
        let done = draw.gesture.release(&mut screen);
        let (shapes, lines) = (
            std::mem::take(&mut draw.erased_shapes),
            std::mem::take(&mut draw.erased_lines),
        );
        cx.notify();
        if let Some(ring) = ring
            && !self.lasso_click(&frame, &ring, cx)
        {
            self.pick_page_loop(&frame, &ring, cx);
        }
        let gone = (!shapes.is_empty() || !lines.is_empty())
            .then_some(Edit::RemoveDrawn { shapes, lines });
        let (erased, done) = match done {
            Some(Done::Erase(ids)) => (Some(Edit::RemoveStrokes { ids }), None),
            Some(Done::Cut(cuts)) => (Some(Edit::CutStrokes { cuts }), None),
            rest => (None, rest),
        };
        match (erased, gone) {
            (Some(ink), Some(gone)) => {
                let selected = self.canvas_or_caret();
                let edit = Edit::Many {
                    edits: vec![ink, gone],
                    selected,
                };
                self.edit_ink(edit, window, cx);
            }
            (Some(edit), None) | (None, Some(edit)) => self.edit_ink(edit, window, cx),
            (None, None) => {}
        }
        match done {
            None => {}
            Some(Done::Stroke(live)) => self.add_stroke(live, window, cx),
            Some(Done::Shape(draft)) => self.add_drafted(draft, window, cx),
            Some(Done::Move { ids, by }) => match moved.filter(pointer::Picked::has_drawn) {
                Some(picked) => {
                    self.commit_xform(&picked, picks::Xform::Move(by), window, cx);
                    self.hold_pick(picked, cx);
                }
                None => self.move_strokes(&ids, by, window, cx),
            },
            Some(Done::Erase(_) | Done::Cut(_)) => {}
        }
    }

    /// A lasso that didn't really move picks what it was pressed on. True
    /// when it picked something.
    fn lasso_click(&mut self, frame: &Frame, ring: &[PagePoint], cx: &mut Context<Self>) -> bool {
        let Some(&first) = ring.first() else {
            return false;
        };
        let stayed = ring.iter().all(|at| {
            let [dx, dy] = at.from(first);
            dx.hypot(dy) < 4.
        });
        if !stayed {
            return false;
        }
        let Some(picked) = self
            .drawn_at(frame, first, true, cx)
            .and_then(|hit| self.pick_of_hit(hit, cx))
        else {
            return false;
        };
        self.hold_pick(picked, cx);
        true
    }

    /// The lasso's loop on a note page also holds the shapes and lines half
    /// inside it.
    fn pick_page_loop(&mut self, frame: &Frame, ring: &[PagePoint], cx: &mut Context<Self>) {
        let (shapes, lines) = self.drawn_in_loop(frame, ring, cx);
        if shapes.is_empty() && lines.is_empty() {
            return;
        }
        let Some(draw) = &mut self.draw else {
            return;
        };
        let strokes = match draw.gesture.picked() {
            Some(held) => held.ids().to_vec(),
            None => vec![],
        };
        if let Some(picked) = ink::Picked::of(
            strokes,
            shapes.into_iter().collect(),
            lines.into_iter().collect(),
        ) {
            draw.gesture = Gesture::Selected(picked);
        }
    }

    /// What an edit acts at: the pick on a note space, the caret on a note
    /// page.
    fn canvas_or_caret(&self) -> Selected {
        match self.canvas {
            Some(_) => self.canvas_selected(),
            None => self.selection.map_or(Selected::Nothing, Selected::Text),
        }
    }

    /// Moves strokes by `by` and anchors each again by the rule a new
    /// stroke follows, on the sheet its first point is now over, as one
    /// undo step. Stored points stay as they were drawn. A drag that
    /// scrolled the strokes' old place out of view still moves them.
    fn move_strokes(
        &mut self,
        ids: &[StrokeId],
        by: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let frame = self.fresh_frame(window, cx);
        let doc = self.document(cx);
        let strokes: Vec<StrokePlacement> = ids
            .iter()
            .filter_map(|id| {
                let stroke = doc.stroke(*id)?;
                let block = frame.index_of(stroke.anchor().point()?.block)?;
                let origin = frame.ink_origin(ink::spot(stroke.anchor(), block))?;
                let at = origin.at.offset(by);
                let points: Vec<_> = stroke.points().iter().map(|p| at.offset(*p)).collect();
                let sheet = Drawable::Sheet(frame.sheet_near(points[0]));
                let (anchor, points) = ink::anchor(&frame, sheet, &points)?;
                Some(StrokePlacement {
                    id: *id,
                    anchor,
                    points,
                })
            })
            .collect();
        if !strokes.is_empty() {
            self.edit_ink(Edit::ReplaceStrokes { strokes }, window, cx);
        }
    }

    /// `Delete` and `Backspace` with strokes selected remove them, as one
    /// undo step, instead of editing text.
    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let fresh = self.draw.as_ref().is_some_and(|draw| draw.fresh.is_some());
        let drawn = self
            .draw
            .as_ref()
            .and_then(|draw| draw.gesture.picked())
            .is_some_and(|picked| !picked.shapes().is_empty() || !picked.lines().is_empty());
        if (fresh || drawn) && self.delete_drawn(window, cx) {
            cx.notify();
            return true;
        }
        let Some(picked) = self
            .draw
            .as_mut()
            .and_then(|draw| draw.gesture.take_selection())
        else {
            return false;
        };
        let doc = self.document(cx);
        let ids: Vec<_> = picked
            .ids()
            .iter()
            .copied()
            .filter(|id| doc.stroke(*id).is_some())
            .collect();
        if ids.is_empty() {
            return false;
        }
        self.edit_ink(Edit::RemoveStrokes { ids }, window, cx);
        cx.notify();
        true
    }

    /// Any key but `Delete`, `Backspace`, and `Esc` drops the lasso's
    /// selection, and on a canvas any key but `Delete`, `Backspace`, the
    /// undo and redo keys, and the copy and cut of a picked image drops the
    /// pick, then does what it always does.
    fn key_down(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let copies = keystroke.modifiers.control
            && matches!(keystroke.key.as_str(), "c" | "x")
            && self.picked_image(cx).is_some();
        if !copies {
            self.canvas_keystroke(keystroke, cx);
        }
        let modified =
            keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform;
        let ink_key = matches!(keystroke.key.as_str(), "delete" | "backspace" | "escape");
        // The commands on a pick keep it. The arrows move a pick that holds
        // shapes or lines, and leave a pick of ink alone to go with the caret.
        let drawn_pick = self.pick_now().is_some_and(|picked| picked.has_drawn());
        let pick_key = match keystroke.key.as_str() {
            "left" | "right" | "up" | "down" | "tab" => drawn_pick,
            // Windows reports `Shift+]` and `Shift+[` as `}` and `{`.
            "d" | "g" | "c" | "x" | "v" | "]" | "[" | "}" | "{" => keystroke.modifiers.control,
            _ => false,
        };
        if (modified || !ink_key)
            && !pick_key
            && let Some(draw) = &mut self.draw
            && draw.gesture.take_selection().is_some()
        {
            cx.notify();
        }
    }

    /// Simplifies a drawn stroke, anchors it by the rule on the sheet where
    /// it started, and adds it.
    fn add_stroke(&mut self, live: Live, window: &mut Window, cx: &mut Context<Self>) {
        let highlighter = live.tool == Tool::Highlighter;
        let pen = if highlighter {
            self.style.highlighter
        } else {
            self.style.pen
        };
        let frame = self.fresh_frame(window, cx);
        let first = live.points[0];
        let drawn_points: Vec<[f32; 2]> = live.points.iter().map(|at| at.from(first)).collect();
        let simplified = ink::simplify(&drawn_points, SIMPLIFY_TOLERANCE);
        // A pen that follows its speed keeps the width each kept point had
        // when it was drawn.
        let pace = match !highlighter && self.style.speed && simplified.len() > 1 {
            true => {
                let every = drawn::pace_of(&drawn_points);
                let mut from = 0;
                simplified
                    .iter()
                    .map(|point| {
                        while from < drawn_points.len() - 1 && drawn_points[from] != *point {
                            from += 1;
                        }
                        every[from]
                    })
                    .collect()
            }
            false => vec![],
        };
        let kept: Vec<_> = simplified.into_iter().map(|d| first.offset(d)).collect();
        let Some((anchor, points)) = ink::anchor(&frame, live.on, &kept) else {
            return;
        };
        let look = flumen_model::StrokeLook {
            pen: if highlighter {
                flumen_model::PenKind::Highlighter
            } else {
                flumen_model::PenKind::Pen
            },
            opacity: pen.opacity,
            pace,
            group: None,
        };
        let edit = Edit::AddInk {
            anchor,
            width: pen.width,
            color: pen.color,
            points,
            look,
        };
        let newest = |doc: &Document| doc.strokes().map(|s| (s.seq(), s.id())).max();
        let before = newest(self.document(cx));
        self.edit_ink(edit, window, cx);
        if let Some((seq, id)) = newest(self.document(cx)).filter(|after| Some(*after) != before) {
            let editor = cx.entity_id();
            InkReport::committed(cx, editor, id, seq);
        }
    }

    /// Applies a stroke edit as one undo step, at the caret on Pages and at
    /// whatever is selected on a canvas, where there may be no caret. The
    /// view stays where it is, since drawing doesn't move the caret.
    fn edit_ink(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_input();
        let done = match self.canvas {
            Some(_) => self.commit(self.canvas_selected(), edit, window, cx),
            None => self.apply(|_, _| Some(edit), window, cx),
        };
        if done {
            self.reveal = false;
        }
    }

    /// The cursor in draw mode: a closed hand while a selection moves or a
    /// canvas pans, an open hand over the selection's box, and a crosshair
    /// where a stroke may start.
    fn draw_cursor(
        &self,
        frame: &Frame,
        view: &ViewMap,
        selection: Option<PageRect>,
        window: &Window,
    ) -> Option<CursorStyle> {
        let draw = self.draw.as_ref()?;
        let at = view.to_page(window.mouse_position());
        let pointer = self.canvas.as_ref().map(|canvas| &canvas.pointer);
        // GPUI's Windows backend shows the open and closed hands as the
        // arrow, so a selection to grab or being moved shows the one hand
        // Windows has.
        let grabbing = matches!(draw.gesture, Gesture::Moving { .. })
            || matches!(
                pointer,
                Some(Pointer::Moving { .. } | Pointer::Panning { .. })
            );
        if grabbing || selection.is_some_and(|rect| rect.contains(at)) {
            return Some(CursorStyle::PointingHand);
        }
        frame.drawable_at(at)?;
        Some(CursorStyle::Crosshair)
    }

    /// Flumen's own cursor for what the pointer does now, where GPUI shows
    /// `shown`, and whether it is a drag under way: the closed hand while a
    /// drag pans, move while one moves a pick, the open hand ready to pan,
    /// move over a pick to drag, and the pen or highlighter ready to draw.
    pub(super) fn own_cursor(
        &self,
        shown: Option<CursorStyle>,
    ) -> Option<(crate::platform::Cursor, bool)> {
        use crate::platform::Cursor;
        use pointer::Under;
        let pointer = self.canvas.as_ref().map(|canvas| &canvas.pointer);
        match pointer {
            Some(Pointer::Panning { drag: Some(_), .. }) => return Some((Cursor::Grab, true)),
            Some(Pointer::Panning { drag: None, .. }) => return Some((Cursor::Open, false)),
            Some(Pointer::Moving { .. }) => return Some((Cursor::Move, true)),
            _ => {}
        }
        let draw = self.draw.as_ref();
        if draw.is_some_and(|draw| matches!(draw.gesture, Gesture::Moving { .. })) {
            return Some((Cursor::Move, true));
        }
        match shown? {
            CursorStyle::PointingHand if self.hand => Some((Cursor::Open, false)),
            // In draw mode the pointing hand is over the pick's box.
            CursorStyle::PointingHand if draw.is_some() => Some((Cursor::Move, false)),
            CursorStyle::PointingHand => {
                let hover = self.canvas.as_ref().map(|canvas| &canvas.hover);
                matches!(hover, Some(Under::Grip(_) | Under::Picked))
                    .then_some((Cursor::Move, false))
            }
            CursorStyle::Crosshair => match draw?.gesture.tool() {
                Tool::Pen => Some((Cursor::Pen, false)),
                Tool::Highlighter => Some((Cursor::Highlighter, false)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The radius of the eraser's ring around the pointer, while an eraser
    /// is the tool and the pointer is where a stroke may start: the size a
    /// drag that is down keeps, else the size the next one takes.
    fn eraser_ring(&self) -> Option<f32> {
        let draw = self.draw.as_ref()?;
        (draw.over_drawable && draw.gesture.tool().erases().is_some())
            .then(|| ink::eraser_radius(draw.gesture.erasing().unwrap_or(self.style.eraser)))
    }

    /// Extends the selection to the unit under the mouse, keeping the unit
    /// the drag started on. On a canvas it keeps to the box the drag
    /// started in.
    fn extend_drag(&mut self, cx: &mut Context<Self>) {
        let (Some(drag), Some(frame)) = (&self.drag, &self.frame) else {
            return;
        };
        let at = self.view.to_page(drag.position);
        let textbox = frame
            .index_of(drag.first.0.block)
            .and_then(|block| frame.box_of(block));
        let hit = match textbox {
            Some(ix) => frame.hit_in(at, frame.boxes()[ix].blocks.clone()),
            None => frame.hit(at),
        };
        let Some((spot, affinity)) = hit else {
            return;
        };
        let at = Caret {
            block: frame.id(spot.block),
            offset: spot.offset,
        };
        let (first, unit) = (drag.first, drag.unit);
        let (start, end) = self.unit_at(at, unit, cx);
        let doc = self.document(cx);
        let before = doc
            .range(first.0, start)
            .is_some_and(|range| range.start() == start && start != first.0);
        let (anchor, head) = if before {
            (first.1, start)
        } else {
            (first.0, end)
        };
        self.move_head(head, true, affinity, cx);
        self.set_anchor(anchor, cx);
    }

    /// How far to scroll this frame while a drag holds the mouse past the
    /// top or bottom of the viewport.
    fn drag_scroll(&self, viewport: Bounds<Pixels>) -> Pixels {
        let Some(drag) = &self.drag else {
            return px(0.);
        };
        let y = drag.position.y;
        // The page's bar covers the view's top while it shows.
        let top = viewport.top() + px(self.bar_cover());
        if y < top {
            (y - top) * DRAG_SCROLL
        } else if y > viewport.bottom() {
            (y - viewport.bottom()) * DRAG_SCROLL
        } else {
            px(0.)
        }
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        // The wheel stops autoscroll, as a browser's does.
        if self.auto.take().is_some() {
            cx.notify();
            return;
        }
        if self.canvas.is_some() {
            self.canvas_wheel(event, cx);
            self.wheeled = Some(match command_held(&event.modifiers) {
                true => Wheeled::Zoom,
                false => Wheeled::Scroll,
            });
            return;
        }
        // `Ctrl` with the wheel, or a touchpad's pinch as Windows sends it,
        // zooms the page a level a notch.
        if command_held(&event.modifiers) {
            let notches = match event.delta {
                gpui::ScrollDelta::Lines(lines) => lines.y / LINES_PER_NOTCH,
                gpui::ScrollDelta::Pixels(pixels) => {
                    f32::from(pixels.y) / (f32::from(WHEEL_LINE) * LINES_PER_NOTCH)
                }
            };
            self.page_zoom_by(notches, cx);
            return;
        }
        let mut wheel = event.delta.pixel_delta(WHEEL_LINE);
        if matches!(event.delta, gpui::ScrollDelta::Pixels(_)) {
            self.page_rail.filter(&mut wheel, event.touch_phase);
        }
        let (dx, dy) = wheel_across(event.modifiers.shift, wheel);
        self.pan_page_by(f32::from(dx), f32::from(dy), cx);
    }

    /// Whether a note page's middle-click autoscroll runs.
    pub(super) fn autoscrolling(&self) -> bool {
        self.auto.is_some()
    }

    /// Stops a note page's autoscroll.
    pub(super) fn stop_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.auto.take().is_some() {
            cx.notify();
        }
    }

    /// Moves a note page's content by `dx` and `dy` window pixels, as the
    /// wheel and a middle-button drag do: down shows what is above.
    fn pan_page_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let Some(frame) = &self.frame else {
            return;
        };
        let top = frame.resolve(self.scroll).unwrap_or_default();
        if self.view.left_edge().is_some() {
            self.page_left -= self.view.page_length(px(dx));
        }
        let delta = self.view.page_length(px(dy));
        self.scroll = frame.capture(top - delta);
        self.wheeled = Some(Wheeled::Scroll);
        cx.notify();
    }
}

impl Render for DocumentEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Scrolling redraws only the page, so the bar settles here too.
        self.settle_bar(self.bar_held, window, cx);
        let theme = *cx.global::<Theme>();
        // On a PDF page the pane draws the one pill, with this editor's undo
        // and redo in it.
        let column = match self.pdf {
            true => vec![],
            false => self.cluster(&theme, cx),
        };
        let foot_status = self.foot_status(&theme, cx);
        let capture_menu = self.capture_menu(&theme, window, cx);
        let lang_menu = self.lang_menu(&theme, window, cx);
        // A pick's menu closes once what it picked is gone.
        if self.table_menu_gone(cx) {
            self.layer_menu = None;
        }
        let layer_menu = self.layer_menu(&theme, cx);
        let look_menu = self.look_menu(&theme, window, cx);
        let link_field = self.link_field(&theme, cx);
        let link_tip = self.link_tip(&theme, cx);
        let restore_card = self.restore_card(&theme, cx);
        self.follow_note_pick(cx);
        let note_pick = self.note_pick_list(&theme, cx);
        let card_pick = self.card_pick_list(&theme, cx);
        let link_form = self.link_form_card(&theme, cx);
        self.refresh_find(cx);
        let find_bar = self.find_bar(&theme, cx);
        let outline = self.outline(&theme, cx);
        let zoom_menu = self.zoom_menu(&theme, window, cx);
        // The popups sit outside the div that holds the key context, so a
        // key their field doesn't bind never reaches an editor action.
        // GPUI dispatches deferred content from where it was declared.
        // A press on the toolbar focuses that div, so the keys stay with
        // the editor.
        let no_caret = self.canvas.is_some() && self.selection.is_none();
        let on_control = !self.focus.is_focused(window) && self.focus.contains_focused(window, cx);
        let key_context = match self.canvas.as_ref().map(|canvas| &canvas.pointer) {
            _ if on_control => ON_CONTROL,
            Some(Pointer::Line { .. }) if no_caret => LINE_PICKED,
            Some(Pointer::Selected { picked }) if no_caret && connect::lone(picked).is_some() => {
                BOX_PICKED
            }
            _ if no_caret => NO_CARET,
            _ => CONTEXT,
        };
        let floating_bar = self.floating_bar(&theme, cx);
        // What is picked, and the box typed in, take their settings in a
        // row beside them in both toolbar styles, as in the design; the
        // Ribbon has the draw settings in its draw row instead.
        let local = self.draw.is_none() && self.pane_mark.is_none_or(|(_, keyed)| keyed);
        let settings_panel = match (crate::theme::ribbon() && !local) || self.in_history {
            true => None,
            false => self
                .settings(&theme, window, cx)
                .map(|settings| self.settings_dock(settings, floating_bar.is_some(), &theme, cx)),
        };
        let mut keys = KeyContext::parse(key_context).unwrap_or_default();
        if self.draw.is_some() && !on_control {
            keys.add("DrawRow");
        }
        // With nothing to type into on a note space, a shape tool's letter
        // takes it from the main row, as on a whiteboard. A click on empty
        // canvas waits for typing, so it takes no letters.
        let resting = matches!(
            self.canvas.as_ref().map(|canvas| &canvas.pointer),
            Some(Pointer::Idle | Pointer::Selected { .. } | Pointer::Line { .. })
        );
        if !self.pdf && no_caret && resting && !on_control {
            keys.add("SpaceKeys");
        }
        if matches!(
            self.canvas.as_ref().map(|canvas| &canvas.pointer),
            Some(Pointer::Aiming { .. })
        ) {
            keys.add("Aiming");
        }
        if self.draw.is_none()
            && !on_control
            && !self.pdf
            && !self.text_row
            && no_caret
            && key_context != LINE_PICKED
            && matches!(
                self.canvas.as_ref().map(|canvas| &canvas.pointer),
                Some(Pointer::Idle | Pointer::Selected { .. })
            )
        {
            keys.add("ToolKeys");
        }
        let picking = !self.pdf && self.canvas.is_some() && no_caret && self.pick_now().is_some();
        let writable = picking && self.writable_pick(cx).is_some();
        // In a table the caret's cell is said with where it is.
        let in_table = self.spoken_table_pick(cx).or_else(|| {
            let head = self.selection?.head;
            let block = self.document(cx).block(head.block)?;
            table::spoken_cell(block, head.offset)
        });
        let opens = picking && self.card_pick(cx).is_some();
        let caret_block: SharedString = self
            .selection
            .map(|at| at.head.block)
            .or_else(|| self.picked_card(cx))
            .filter(|_| window.is_a11y_active())
            .and_then(|id| self.document(cx).block(id))
            .map(|block| match &in_table {
                Some(cell) => cell.clone().into(),
                None => self.cards.spoken(block).into(),
            })
            .or_else(|| {
                // A box picked alone says its text, as the caret's block does.
                let id = self.writable_pick(cx).filter(|_| window.is_a11y_active())?;
                Some(self.spoken_box(id, cx).into())
            })
            .unwrap_or_default();
        // Said as soon as `Ctrl+L` starts aiming, and again as `Tab` aims
        // at another box.
        let aiming = self
            .aim_status(cx)
            .filter(|_| window.is_a11y_active())
            .map(|said| {
                div()
                    .id("aim-status")
                    .role(Role::Status)
                    .aria_label(said)
                    .a11y_synthetic_children(|tree| {
                        tree.parent_node().set_live(gpui::accesskit::Live::Polite)
                    })
                    .absolute()
                    .size_0()
            });
        let keyed = div()
            .id("editor")
            .role(Role::MultilineTextInput)
            .aria_label(match (self.pdf, self.canvas.is_some()) {
                (true, _) => tr("Marks on the PDF"),
                (false, true) => tr("Canvas"),
                (false, false) => tr("Page"),
            })
            .aria_value(caret_block)
            .key_context(keys)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .children(aiming)
            // `Esc` closes the Zoom dialog before anything else hears it.
            .capture_key_down(cx.listener(|e, event: &gpui::KeyDownEvent, _, cx| {
                if e.zoom_menu && event.keystroke.key == "escape" {
                    e.zoom_menu = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|e, _: &Left, w, cx| {
                e.horizontal(Dir::Back, Unit::Grapheme, false, w, cx)
            }))
            .on_action(cx.listener(|e, _: &Right, w, cx| {
                e.horizontal(Dir::Forward, Unit::Grapheme, false, w, cx)
            }))
            .on_action(cx.listener(|e, _: &WordLeft, w, cx| {
                e.horizontal(Dir::Back, Unit::Word, false, w, cx)
            }))
            .on_action(cx.listener(|e, _: &WordRight, w, cx| {
                e.horizontal(Dir::Forward, Unit::Word, false, w, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectLeft, w, cx| {
                e.horizontal(Dir::Back, Unit::Grapheme, true, w, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectRight, w, cx| {
                e.horizontal(Dir::Forward, Unit::Grapheme, true, w, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectWordLeft, w, cx| {
                e.horizontal(Dir::Back, Unit::Word, true, w, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectWordRight, w, cx| {
                e.horizontal(Dir::Forward, Unit::Word, true, w, cx)
            }))
            .on_action(cx.listener(|e, _: &Up, w, cx| {
                if !e.note_pick_key(note_pick::PickKey::Up, w, cx) {
                    e.vertical(Dir::Back, false, w, cx)
                }
            }))
            .on_action(cx.listener(|e, _: &Down, w, cx| {
                if !e.note_pick_key(note_pick::PickKey::Down, w, cx) {
                    e.vertical(Dir::Forward, false, w, cx)
                }
            }))
            .on_action(cx.listener(|e, _: &SelectUp, w, cx| e.vertical(Dir::Back, true, w, cx)))
            .on_action(
                cx.listener(|e, _: &SelectDown, w, cx| e.vertical(Dir::Forward, true, w, cx)),
            )
            .on_action(cx.listener(|e, _: &PageUp, w, cx| e.page(Dir::Back, false, w, cx)))
            .on_action(cx.listener(|e, _: &PageDown, w, cx| e.page(Dir::Forward, false, w, cx)))
            .on_action(cx.listener(|e, _: &SelectPageUp, w, cx| e.page(Dir::Back, true, w, cx)))
            .on_action(
                cx.listener(|e, _: &SelectPageDown, w, cx| e.page(Dir::Forward, true, w, cx)),
            )
            .on_action(cx.listener(|e, _: &Home, w, cx| e.row_edge(Dir::Back, false, w, cx)))
            .on_action(cx.listener(|e, _: &End, w, cx| e.row_edge(Dir::Forward, false, w, cx)))
            .on_action(cx.listener(|e, _: &SelectHome, w, cx| e.row_edge(Dir::Back, true, w, cx)))
            .on_action(cx.listener(|e, _: &SelectEnd, w, cx| e.row_edge(Dir::Forward, true, w, cx)))
            .on_action(
                cx.listener(|e, _: &DocumentStart, _, cx| e.document_edge(Dir::Back, false, cx)),
            )
            .on_action(
                cx.listener(|e, _: &DocumentEnd, _, cx| e.document_edge(Dir::Forward, false, cx)),
            )
            .on_action(
                cx.listener(|e, _: &SelectDocumentStart, _, cx| {
                    e.document_edge(Dir::Back, true, cx)
                }),
            )
            .on_action(cx.listener(|e, _: &SelectDocumentEnd, _, cx| {
                e.document_edge(Dir::Forward, true, cx)
            }))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(|e, _: &Backspace, w, cx| {
                if !e.delete_table_pick(w, cx)
                    && !e.delete_selected(w, cx)
                    && !e.delete_picked(w, cx)
                {
                    e.delete(Dir::Back, Unit::Grapheme, w, cx)
                }
            }))
            .on_action(cx.listener(|e, _: &Delete, w, cx| {
                if !e.delete_table_pick(w, cx)
                    && !e.delete_selected(w, cx)
                    && !e.delete_picked(w, cx)
                {
                    e.delete(Dir::Forward, Unit::Grapheme, w, cx)
                }
            }))
            .on_action(
                cx.listener(|e, _: &DeleteWordBack, w, cx| e.delete(Dir::Back, Unit::Word, w, cx)),
            )
            .on_action(cx.listener(|e, _: &DeleteWordForward, w, cx| {
                e.delete(Dir::Forward, Unit::Word, w, cx)
            }))
            .on_action(cx.listener(|e, _: &DeleteToLineStart, w, cx| {
                if e.selection.is_some_and(|at| at.is_caret()) {
                    e.row_edge(Dir::Back, true, w, cx);
                }
                e.delete(Dir::Back, Unit::Grapheme, w, cx)
            }))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(|e, _: &ToggleDone, w, cx| {
                if let Some(selection) = e.selection {
                    e.toggle_done(selection.head.block, w, cx)
                }
            }))
            .on_action(cx.listener(|e, _: &Indent, w, cx| {
                if !e.note_pick_key(note_pick::PickKey::Down, w, cx) {
                    e.indent(false, w, cx)
                }
            }))
            .on_action(cx.listener(|e, _: &Outdent, w, cx| {
                if !e.note_pick_key(note_pick::PickKey::Up, w, cx) {
                    e.indent(true, w, cx)
                }
            }))
            .on_action(cx.listener(|e, _: &EditLink, w, cx| e.open_link(w, cx)))
            .on_modifiers_changed(cx.listener(|e, _, _, cx| {
                if e.hover_link.is_some() {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|e, _: &Bold, w, cx| e.toggle_mark(Mark::Bold, w, cx)))
            .on_action(cx.listener(|e, _: &Italic, w, cx| e.toggle_mark(Mark::Italic, w, cx)))
            .on_action(cx.listener(|e, _: &InlineCode, w, cx| e.toggle_mark(Mark::Code, w, cx)))
            .on_action(
                cx.listener(|e, _: &HighlightText, w, cx| e.toggle_mark(Mark::Highlight, w, cx)),
            )
            .on_action(cx.listener(|e, _: &StrikeText, w, cx| e.toggle_mark(Mark::Strike, w, cx)))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|e, _: &Undo, w, cx| e.history(false, w, cx)))
            .on_action(cx.listener(|e, _: &Redo, w, cx| e.history(true, w, cx)))
            .on_action(cx.listener(Self::draw_key))
            .on_action(cx.listener(Self::leave_draw))
            .on_action(cx.listener(|e, _: &WidthFine, _, cx| e.set_width(InkWidth::Fine, cx)))
            .on_action(cx.listener(|e, _: &WidthMedium, _, cx| e.set_width(InkWidth::Medium, cx)))
            .on_action(cx.listener(|e, _: &WidthBold, _, cx| e.set_width(InkWidth::Bold, cx)))
            .on_action(cx.listener(|e, _: &ColorInk, _, cx| e.set_color(InkColor::Ink, cx)))
            .on_action(cx.listener(|e, _: &ColorRed, _, cx| e.set_color(InkColor::Red, cx)))
            .on_action(cx.listener(|e, _: &ColorBlue, _, cx| e.set_color(InkColor::Blue, cx)))
            .on_action(cx.listener(|e, _: &ColorGreen, _, cx| e.set_color(InkColor::Green, cx)))
            .on_action(cx.listener(|e, _: &SelectPen, _, cx| e.choose(Tool::Pen, cx)))
            .on_action(cx.listener(|e, _: &KeepTool, window, cx| {
                e.press(toolbar::Does::KeepTool, window, cx)
            }))
            .on_action(cx.listener(|e, QuickTool(tool): &QuickTool, window, cx| {
                e.take_quick_tool(*tool, window, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectEraser, _, cx| e.choose(Tool::Eraser, cx)))
            .on_action(
                cx.listener(|e, _: &SelectStrokeEraser, _, cx| e.choose(Tool::StrokeEraser, cx)),
            )
            .on_action(cx.listener(|e, _: &SelectLasso, _, cx| e.choose(Tool::Lasso, cx)))
            .on_action(
                cx.listener(|e, _: &SelectHighlighter, _, cx| e.choose(Tool::Highlighter, cx)),
            )
            .on_action(cx.listener(|e, _: &SelectRectangle, _, cx| e.choose(Tool::Rectangle, cx)))
            .on_action(cx.listener(|e, _: &SelectDiamond, _, cx| e.choose(Tool::Diamond, cx)))
            .on_action(cx.listener(|e, _: &SelectEllipse, _, cx| e.choose(Tool::Ellipse, cx)))
            .on_action(cx.listener(|e, _: &SelectLine, _, cx| e.choose(Tool::Line, cx)))
            .on_action(cx.listener(|e, _: &SelectArrow, _, cx| e.choose(Tool::Arrow, cx)))
            .on_action(cx.listener(|e, _: &BringForward, w, cx| {
                e.reorder_pick(flumen_model::Reorder::Forward, w, cx)
            }))
            .on_action(cx.listener(|e, _: &SendBack, w, cx| {
                e.reorder_pick(flumen_model::Reorder::Backward, w, cx)
            }))
            .on_action(cx.listener(|e, _: &BringToFront, w, cx| {
                e.reorder_pick(flumen_model::Reorder::ToFront, w, cx)
            }))
            .on_action(cx.listener(|e, _: &SendToBack, w, cx| {
                e.reorder_pick(flumen_model::Reorder::ToBack, w, cx)
            }))
            .on_action(cx.listener(|e, _: &GroupPick, w, cx| e.group_pick(w, cx)))
            .on_action(cx.listener(|e, _: &UngroupPick, w, cx| e.ungroup_pick(w, cx)))
            .on_action(cx.listener(|e, _: &LockPick, w, cx| e.lock_pick(w, cx)))
            .on_action(cx.listener(|e, _: &ToggleGrid, _, cx| e.toggle_grid(cx)))
            .on_action(cx.listener(|e, _: &ToggleSnap, _, cx| e.toggle_snap(cx)))
            .on_action(cx.listener(|e, _: &MakeCloze, w, cx| e.make_cloze(w, cx)))
            // Only while the caret is in a code block, so the palette
            // offers it only there.
            .when_some(self.caret_code_block(cx), |el, block| {
                el.on_action(
                    cx.listener(move |e, _: &CopyCodeBlock, _, cx| e.copy_code_block(block, cx)),
                )
            })
            .on_action(cx.listener(|e, _: &CopyStyle, _, cx| e.copy_style(cx)))
            .on_action(cx.listener(|e, _: &PasteStyle, w, cx| e.paste_style(w, cx)))
            .on_action(cx.listener(|e, _: &TrackLine, _, cx| e.toggle_tracked(cx)))
            .on_action(cx.listener(|e, _: &LineMenu, window, cx| {
                if !e.open_layer_menu_by_keys(window, cx)
                    && !e.open_table_pick_menu(window, cx)
                    && !e.open_table_menu_by_keys(window, cx)
                {
                    e.press_caret_control(window, cx)
                }
            }))
            // Only while the caret is in a table, so the palette offers
            // them only there.
            .when(self.caret_table(cx).is_some(), |el| {
                use flumen_model::TableOp;
                el.on_action(cx.listener(|e, _: &InsertRowAbove, w, cx| {
                    e.table_op(TableOp::RowAbove, w, cx);
                }))
                .on_action(cx.listener(|e, _: &InsertRowBelow, w, cx| {
                    e.table_op(TableOp::RowBelow, w, cx);
                }))
                .on_action(cx.listener(|e, _: &InsertColumnLeft, w, cx| {
                    e.table_op(TableOp::ColLeft, w, cx);
                }))
                .on_action(cx.listener(|e, _: &InsertColumnRight, w, cx| {
                    e.table_op(TableOp::ColRight, w, cx);
                }))
                .on_action(cx.listener(|e, _: &DeleteTableRow, w, cx| {
                    e.table_op(TableOp::RemoveRow, w, cx);
                }))
                .on_action(cx.listener(|e, _: &DeleteTableColumn, w, cx| {
                    e.table_op(TableOp::RemoveCol, w, cx);
                }))
                .on_action(cx.listener(|e, _: &StepColumnAlign, w, cx| {
                    e.table_op(TableOp::StepAlign, w, cx);
                }))
                .on_action(cx.listener(|e, _: &ToggleHeaderRow, w, cx| {
                    e.table_op(TableOp::ToggleHeader, w, cx);
                }))
                .on_action(cx.listener(|e, _: &DeleteTable, w, cx| e.delete_caret_table(w, cx)))
                .on_action(
                    cx.listener(|e, _: &MoveColumnLeft, w, cx| e.move_table_part(-1, true, w, cx)),
                )
                .on_action(
                    cx.listener(|e, _: &MoveColumnRight, w, cx| e.move_table_part(1, true, w, cx)),
                )
                .on_action(
                    cx.listener(|e, _: &MoveRowUp, w, cx| e.move_table_part(-1, false, w, cx)),
                )
                .on_action(
                    cx.listener(|e, _: &MoveRowDown, w, cx| e.move_table_part(1, false, w, cx)),
                )
            })
            .on_action(cx.listener(|e, Resize(by): &Resize, w, cx| {
                // With nothing picked a Mac's same keys step by a word.
                if !e.resize_by(*by, w, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|e, MoveImage(down): &MoveImage, w, cx| {
                // On a note space the same keys make a picked box taller or
                // shorter, as a drag of its bottom corner does.
                let by = if *down { RESIZE_STEP } else { -RESIZE_STEP };
                if !e.move_image_by(*down, w, cx) && !e.grow_pick(by, w, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|e, _: &ZoomIn, _, cx| match e.pdf {
                true => cx.propagate(),
                false => e.zoom_by_keys(Some(1), cx),
            }))
            .on_action(cx.listener(|e, _: &ZoomOut, _, cx| match e.pdf {
                true => cx.propagate(),
                false => e.zoom_by_keys(Some(-1), cx),
            }))
            .on_action(cx.listener(|e, _: &ZoomReset, _, cx| match e.pdf {
                true => cx.propagate(),
                false => e.zoom_by_keys(None, cx),
            }))
            .when(self.canvas.is_some() && !self.pdf, |el| {
                el.on_action(cx.listener(|e, _: &FitAll, _, cx| e.zoom_to_fit(cx)))
                    .on_action(cx.listener(|e, _: &AimNewBox, w, cx| e.aim_new_box(w, cx)))
                    .on_action(cx.listener(|e, _: &AimNewCard, w, cx| e.aim_new_card(w, cx)))
                    .on_action(
                        cx.listener(|e, _: &NoteCardPick, w, cx| e.open_note_card_pick(w, cx)),
                    )
                    .on_action(cx.listener(|e, _: &LinkCardForm, w, cx| e.link_card_by_keys(w, cx)))
            })
            .when(opens, |el| {
                el.on_action(cx.listener(|e, _: &OpenPick, w, cx| e.canvas_enter(w, cx)))
            })
            // Only with a pick on a note space, so the palette offers them
            // only then.
            .when(picking, |el| {
                el.on_action(cx.listener(|e, _: &ZoomToPick, w, cx| e.zoom_to_pick(w, cx)))
                    .on_action(cx.listener(|e, _: &DeletePick, w, cx| {
                        e.delete_picked(w, cx);
                    }))
            })
            .when(writable, |el| {
                el.on_action(cx.listener(|e, _: &WritePick, w, cx| e.canvas_enter(w, cx)))
            })
            .on_action(cx.listener(|e, _: &PickNext, w, cx| e.pick_in_turn(Dir::Forward, w, cx)))
            .on_action(cx.listener(|e, _: &PickPrev, w, cx| e.pick_in_turn(Dir::Back, w, cx)))
            .on_action(cx.listener(|e, _: &ConnectPick, w, cx| e.connect_pick(w, cx)))
            .on_action(cx.listener(|e, _: &StepTint, w, cx| e.step_tint(w, cx)))
            .on_action(cx.listener(|e, _: &StepHeads, w, cx| e.step_heads(w, cx)))
            .on_action(cx.listener(|e, _: &StepBorder, w, cx| e.step_border(w, cx)))
            .on_action(cx.listener(|e, _: &find::FindInNote, w, cx| e.open_find(true, w, cx)))
            .on_action(cx.listener(|e, _: &find::FindNext, w, cx| e.step_find(true, w, cx)))
            .on_action(cx.listener(|e, _: &find::FindPrev, w, cx| e.step_find(false, w, cx)))
            .on_key_down(cx.listener(|e, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && e.auto.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if e.layer_menu.is_some() && event.keystroke.key == "escape" {
                    e.layer_menu = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.keystroke.key == "escape" && e.drop_table_pick(cx) {
                    cx.stop_propagation();
                    return;
                }
                // `Space` on a control presses it, and doesn't pan.
                if e.focus.is_focused(window) && !e.card_key(event, cx) {
                    e.canvas_key_down(event, cx)
                }
            }))
            .on_key_up(cx.listener(|e, event: &KeyUpEvent, _, cx| e.canvas_key_up(event, cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    // In draw mode the desk does nothing, and the sheets set
                    // their own cursor while they paint. A canvas has no
                    // caret to place.
                    .cursor(if self.draw.is_some() || self.canvas.is_some() {
                        CursorStyle::Arrow
                    } else {
                        CursorStyle::IBeam
                    })
                    // A bare element can't read what a drop carries.
                    .on_drop(cx.listener(|editor, paths: &ExternalPaths, window, cx| {
                        // A PDF, a Markdown, text, or `.canvas` file, or a
                        // folder dropped on a note opens as notes of its
                        // own. Images go into the note, and a `.tsv` or
                        // `.csv` file's flashcards are added to it.
                        use crate::open_file::{Kind, kind_of};
                        let (cards, paths): (Vec<_>, Vec<_>) = paths
                            .paths()
                            .iter()
                            .cloned()
                            .partition(|p| kind_of(p) == Some(Kind::Cards));
                        for path in cards {
                            let library = editor.library.clone();
                            crate::open_file::open_cards(path, Some(editor.space), library, cx);
                        }
                        let (notes, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| {
                            p.is_dir()
                                || matches!(kind_of(p), Some(Kind::Pdf | Kind::Text | Kind::Canvas))
                        });
                        if !notes.is_empty() {
                            crate::open_file::open_paths(notes, editor.library.clone(), cx);
                        }
                        if !files.is_empty() {
                            let at = window.mouse_position();
                            editor.drop_files(files, at, window, cx)
                        }
                    }))
                    .child(DocumentElement {
                        editor: cx.entity(),
                    })
                    .children(self.cover_banner(&theme, cx)),
            )
            .children(self.page_bar(&theme, cx))
            .children(self.ribbon_cover_band(&theme, cx))
            .children(self.sideways_bar(cx))
            .children(self.page_scrollbar(cx))
            // A note space's head (its name, tags, `+` and `v`) sits on a
            // plain strip, as in the design, and the dots start under it.
            // With the Ribbon it floats over the canvas instead.
            .when(
                self.canvas.is_some() && !self.pdf && !crate::theme::ribbon(),
                |keyed| {
                    keyed.child(
                        div()
                            .id("space-head-strip")
                            .occlude()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(CANVAS_HEAD_STRIP))
                            .bg(theme.sheet)
                            .border_b_1()
                            .border_color(theme.line),
                    )
                },
            )
            .children(column);
        // The popups place themselves from the document area's corner. The
        // foot's link sits there too, so `Enter` on it is not a new line.
        div().relative().size_full().child(keyed).child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .children(outline)
                .children(settings_panel)
                .children(floating_bar)
                .children(find_bar)
                .children(foot_status)
                .children(capture_menu)
                .children(lang_menu)
                .children(layer_menu)
                .children(self.table_grip_nodes(cx))
                .children(self.line_tip_nodes())
                .children(self.handle_tip_nodes())
                .children(look_menu)
                .children(link_field)
                .children(link_tip)
                .children(restore_card)
                .children(note_pick)
                .children(card_pick)
                .children(link_form)
                .children(zoom_menu)
                .children(self.auto.as_ref().map(|auto| auto.mark(&theme))),
        )
    }
}

impl Focusable for DocumentEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
