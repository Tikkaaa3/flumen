//! A text field adapted from `gpui-pre/examples/input.rs`: one line, or
//! with `multiline` several, which wrap at the field's width, grow to a
//! number of rows, and then scroll. It emits `Edited` after every accepted
//! edit. IME composition emits only when the composed text is committed.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    GlobalElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, Role, SharedString, Style, Subscription, TextRun, UTF16Selection,
    UnderlineStyle, Window, WrappedLine, actions, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::editor as e;
use crate::editor::motion::{word_end_after, word_start_before};
use crate::platform::{self, KeyBinding};
use crate::rows::{Affinity, Row, end_affinity, offset_at, row_of, wrapped_rows, x_for};
use crate::theme::Theme;

actions!(
    text_field,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Up,
        Down,
        SelectUp,
        SelectDown,
        NewLine,
        Paste,
        Cut,
        Copy,
        Submit,
        Done
    ]
);

pub(crate) const CONTEXT: &str = "TextField";
/// A multi-line field's second context, so its keys bind nowhere else and
/// a single-line field leaves Up and Down to whatever holds it.
const AREA: &str = "TextArea";

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some(CONTEXT)),
        KeyBinding::new("delete", Delete, Some(CONTEXT)),
        KeyBinding::new("left", Left, Some(CONTEXT)),
        KeyBinding::new("right", Right, Some(CONTEXT)),
        KeyBinding::new("shift-left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("shift-right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("ctrl-a", SelectAll, Some(CONTEXT)),
        KeyBinding::new("home", Home, Some(CONTEXT)),
        KeyBinding::new("end", End, Some(CONTEXT)),
        KeyBinding::new("ctrl-v", Paste, Some(CONTEXT)),
        KeyBinding::new("ctrl-x", Cut, Some(CONTEXT)),
        KeyBinding::new("ctrl-c", Copy, Some(CONTEXT)),
        KeyBinding::new("enter", Submit, Some(CONTEXT)),
        KeyBinding::new("escape", Done, Some(CONTEXT)),
        KeyBinding::new("up", Up, Some(AREA)),
        KeyBinding::new("down", Down, Some(AREA)),
        KeyBinding::new("shift-up", SelectUp, Some(AREA)),
        KeyBinding::new("shift-down", SelectDown, Some(AREA)),
        KeyBinding::new("shift-enter", NewLine, Some(AREA)),
    ]);
}

/// Where Up or Down lands from `row` when the caret keeps to `x`: the
/// nearest place on the row above or below, or the text's start or end
/// when there is no such row.
fn vertical(rows: &[Row], row: usize, x: Pixels, down: bool) -> (u32, Affinity) {
    let target = if down {
        Some(row + 1).filter(|next| *next < rows.len())
    } else {
        row.checked_sub(1)
    };
    match target {
        Some(target) => offset_at(rows, target, x),
        None if down => (rows[rows.len() - 1].bytes.end, Affinity::Downstream),
        None => (rows[0].bytes.start, Affinity::Downstream),
    }
}

/// The start or the end of `row`, with the affinity that keeps the caret
/// on it.
fn row_edge(rows: &[Row], row: usize, end: bool) -> (u32, Affinity) {
    if end {
        let offset = rows[row].bytes.end;
        (offset, end_affinity(rows, row, offset))
    } else {
        (rows[row].bytes.start, Affinity::Downstream)
    }
}

/// How many rows a field of `total` rows shows.
fn shown_rows(total: usize, max_rows: Option<usize>) -> usize {
    max_rows.map_or(1, |max| total.clamp(1, max.max(1)))
}

/// The first row to show, from the one shown now, so that the caret's row
/// is among the `shown` and no room is left under the last row.
fn scrolled(first: usize, caret_row: usize, shown: usize, total: usize) -> usize {
    let first = first.min(total.saturating_sub(shown));
    if caret_row < first {
        caret_row
    } else if caret_row >= first + shown {
        caret_row + 1 - shown
    } else {
        first
    }
}

/// How far a one-line field's text is scrolled left, from how far it was:
/// the least change that keeps the caret, at `caret` from the text's start,
/// inside a box `width` wide, and no more than the text needs, so a text
/// that fits never scrolls and the end of a long one meets the box's edge.
fn scrolled_x(scroll: Pixels, caret: Pixels, text: Pixels, width: Pixels) -> Pixels {
    // Room for the caret itself past the last letter.
    let room = (width - CARET_ROOM).max(px(0.));
    let most = (text - room).max(px(0.));
    let scroll = if caret < scroll {
        caret
    } else if caret > scroll + room {
        caret - room
    } else {
        scroll
    };
    scroll.clamp(px(0.), most)
}

/// The caret's width plus a pixel, kept free at a one-line field's right
/// edge so the caret shows at the end of a text that fills the field.
const CARET_ROOM: Pixels = px(2.5);

/// The part of each row a selection covers, as x from the row's left edge.
/// A row whose line break is selected shows 4 px more, so an empty line
/// in a selection shows too.
fn selected_spans(rows: &[Row], selected: &Range<u32>) -> Vec<(usize, Range<Pixels>)> {
    let mut spans = vec![];
    for (ix, row) in rows.iter().enumerate() {
        let from = selected.start.max(row.bytes.start);
        let to = selected.end.min(row.bytes.end);
        let breaks = rows.get(ix + 1).is_some_and(|next| next.line != row.line);
        let past_break = breaks && selected.start <= row.bytes.end && selected.end > row.bytes.end;
        if !row.cells.is_empty() {
            // A row with right-to-left text: the selected clusters wherever
            // they stand, and the break's 4 px at the row's end.
            spans.extend(
                crate::rows::spans(rows, ix, from, to)
                    .into_iter()
                    .map(|span| (ix, span)),
            );
            if past_break {
                let end = x_for(rows, ix, row.bytes.end);
                spans.push((ix, end..end + px(4.)));
            }
        } else if from < to || past_break {
            let from = from.min(row.bytes.end);
            let end = x_for(rows, ix, to.max(from)) + px(if past_break { 4. } else { 0. });
            spans.push((ix, x_for(rows, ix, from)..end));
        }
    }
    spans
}

/// Whether Enter, or Shift+Enter, only commits an IME composition: a
/// composed text that is still being chosen isn't submitted or replaced
/// by a line break.
fn enter_commits(marked: Option<&Range<usize>>) -> bool {
    marked.is_some_and(|marked| !marked.is_empty())
}

/// What a press on a field does to its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    /// Places the caret where the press is and starts a drag that selects.
    Caret,
    /// Moves the selection's end to where the press is, as `Shift` does.
    Extend,
    /// Selects the whole text, as a double-click on a name renamed in
    /// place does.
    Whole,
}

/// What a press with `click_count` does, with `Shift` held or not, in a
/// field where a double-click selects the whole text or one where it
/// doesn't.
fn press_kind(click_count: usize, shift: bool, whole_on_double: bool) -> Press {
    match (whole_on_double && click_count >= 2, shift) {
        (true, _) => Press::Whole,
        (false, true) => Press::Extend,
        (false, false) => Press::Caret,
    }
}

/// Ending the platform's IME composition. GPUI can't end one on request,
/// but after each paint it asks whether the focused input takes text, and
/// when it doesn't, it has the IME commit what it holds. The IME then sends
/// its result, which replaces the composition where it is, so the composed
/// text lands once. Text is off from the request until the frame after the
/// next one is drawn. The note editor and the text field both use it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Ending {
    /// Text is taken.
    #[default]
    Taking,
    /// The end was asked for; the next frame's paint answers "no text".
    Asked,
    /// That frame is drawn; the one after it takes text again.
    Drawn,
}

impl Ending {
    pub(crate) fn ask(&mut self) {
        if *self == Ending::Taking {
            *self = Ending::Asked;
        }
    }

    /// Called while drawing a frame. True the first time after `ask`, when
    /// the next frame should take text again.
    pub(crate) fn drawn(&mut self) -> bool {
        let first = *self == Ending::Asked;
        if first {
            *self = Ending::Drawn;
        }
        first
    }

    pub(crate) fn done(&mut self) {
        *self = Ending::Taking;
    }

    pub(crate) fn takes_text(self) -> bool {
        self == Ending::Taking
    }
}

/// What a paste puts in the field: its line breaks as `'\n'` in a
/// multi-line field, and as spaces in a single line.
fn pasted(text: &str, multiline: bool) -> String {
    if multiline {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.replace(['\r', '\n'], " ")
    }
}

/// The one row of a text with nothing in it.
fn blank_row() -> Vec<Row> {
    vec![Row {
        line: 0,
        bytes: 0..0,
        stops: vec![(0, px(0.))],
        cells: vec![],
    }]
}

/// Shapes `text`, wrapped at `wrap` when there is one. A shaping error
/// leaves nothing to paint.
fn shape(
    text: SharedString,
    runs: &[TextRun],
    font_size: Pixels,
    wrap: Option<Pixels>,
    window: &Window,
) -> Vec<WrappedLine> {
    window
        .text_system()
        .shape_text(text, font_size, runs, wrap, None)
        .map_or(vec![], |lines| lines.into_vec())
}

fn rows_of(text: &SharedString, lines: &[WrappedLine]) -> Vec<Row> {
    let rows = if text.is_empty() {
        vec![]
    } else {
        wrapped_rows(lines)
    };
    if rows.is_empty() { blank_row() } else { rows }
}

fn plain_run(len: usize, font: Font, color: gpui::Hsla) -> TextRun {
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// Runs `left` once the keys go from `field` to something else in its
/// window. GPUI also calls it a blur when the whole window goes behind
/// another one, but the field still has the keys then, so it stays open
/// for what the person types when they come back.
pub fn on_left<T: 'static>(
    field: &Entity<TextField>,
    window: &mut Window,
    cx: &mut Context<T>,
    left: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Subscription {
    let keys = field.focus_handle(cx);
    let left = Rc::new(left);
    let blurred = cx.on_blur(&keys, window, {
        let (keys, left) = (keys.clone(), left.clone());
        move |this, window, cx| {
            if !keys.is_focused(window) {
                left(this, window, cx);
            }
        }
    });
    // A click elsewhere in the window can bring it back and take the keys
    // in one frame, which GPUI reports as no blur.
    let open = field.downgrade();
    let back = cx.observe_window_activation(window, move |_, window, cx| {
        if !window.is_window_active() {
            return;
        }
        let (open, keys, left) = (open.clone(), keys.clone(), left.clone());
        cx.on_next_frame(window, move |this, window, cx| {
            if open.upgrade().is_some() && !keys.is_focused(window) {
                left(this, window, cx);
            }
        });
    });
    Subscription::join(blurred, back)
}

/// The field's whole text after an accepted edit.
pub struct Edited(pub SharedString);

/// Enter in the field. The field gives up focus, and a subscriber may take it.
pub struct Submitted;

/// Escape in the field. The field gives up focus.
pub struct Cancelled;

pub struct TextField {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    /// What a screen reader calls the field, when the placeholder says
    /// what to type rather than what the field is.
    name: Option<SharedString>,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    laid: Option<Laid>,
    is_selecting: bool,
    /// Body-sized text, for fields inside a list.
    compact: bool,
    /// No frame of its own, for a field drawn inside one, such as the
    /// Tasks page's add box.
    bare: bool,
    /// The most rows a multi-line field shows before it scrolls. `None`
    /// for a single line.
    max_rows: Option<usize>,
    /// The first row shown, once there are more rows than `max_rows`.
    first_row: usize,
    /// The row the caret is on where one row wraps into the next.
    affinity: Affinity,
    /// The x Up and Down keep to across rows of different lengths.
    goal_x: Option<Pixels>,
    /// How far a one-line field's text is scrolled left, so the caret
    /// stays in view in a text longer than the field.
    scroll_x: Pixels,
    /// No frame, at this text size and line height, for a field that sits
    /// in a bar of its own, such as the companion's.
    in_bar: Option<(f32, f32)>,
    /// Monospaced text, for code.
    mono: bool,
    /// A smaller size for the placeholder than for typed text.
    placeholder_size: Option<f32>,
    /// Whether Enter is asking GPUI to end the IME's composition.
    ending: Ending,
    /// A name renamed in place: a double-click selects the whole text, and
    /// the field takes presses anywhere in the height its holder gives it.
    in_place: bool,
}

/// The field's text as the last frame laid it out.
struct Laid {
    text: SharedString,
    rows: Vec<Row>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    first_row: usize,
    font: Font,
    font_size: Pixels,
    wrap: Option<Pixels>,
    /// How far the text was scrolled left; zero on a multi-line field.
    scroll_x: Pixels,
}

impl Laid {
    /// Where x zero of the text sits in the window.
    fn left(&self) -> Pixels {
        self.bounds.left() - self.scroll_x
    }
}

impl Laid {
    fn rows_shown(&self) -> usize {
        (self.bounds.size.height / self.line_height).round() as usize
    }
}

impl EventEmitter<Edited> for TextField {}
impl EventEmitter<Submitted> for TextField {}
impl EventEmitter<Cancelled> for TextField {}

impl TextField {
    /// `placeholder` and `named` take English, marked with `tx`: the field
    /// translates them each time it draws, so they follow a language change.
    pub fn new(placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        TextField {
            focus_handle: cx.focus_handle().tab_stop(true),
            content: SharedString::default(),
            placeholder: placeholder.into(),
            name: None,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            laid: None,
            is_selecting: false,
            compact: false,
            bare: false,
            max_rows: None,
            first_row: 0,
            affinity: Affinity::Downstream,
            goal_x: None,
            scroll_x: px(0.),
            in_bar: None,
            mono: false,
            placeholder_size: None,
            ending: Ending::Taking,
            in_place: false,
        }
    }

    /// For a name renamed in place, such as a note's title: a double-click
    /// anywhere in the field selects the whole name, however many words it
    /// has, and the field fills its holder's height, so a press under the
    /// line it shows still lands in it.
    pub fn in_place(self) -> Self {
        TextField {
            in_place: true,
            ..self
        }
    }

    /// Shows the placeholder at `size`, smaller than what is typed.
    pub fn placeholder_size(self, size: f32) -> Self {
        TextField {
            placeholder_size: Some(size),
            ..self
        }
    }

    /// No border, fill, or padding, with text of `size` on lines `line`
    /// tall, for a field inside a bar that draws its own frame.
    pub fn in_bar(self, size: f32, line: f32) -> Self {
        TextField {
            in_bar: Some((size, line)),
            ..self
        }
    }

    /// As [`TextField::in_bar`], on a field already made.
    pub fn set_in_bar(&mut self, size: f32, line: f32, cx: &mut Context<Self>) {
        if self.in_bar != Some((size, line)) {
            self.in_bar = Some((size, line));
            cx.notify();
        }
    }

    pub fn set_placeholder(&mut self, placeholder: &'static str, cx: &mut Context<Self>) {
        if self.placeholder != placeholder {
            self.placeholder = placeholder.into();
            cx.notify();
        }
    }

    pub fn set_mono(&mut self, mono: bool, cx: &mut Context<Self>) {
        if self.mono != mono {
            self.mono = mono;
            cx.notify();
        }
    }

    /// Types `text` at the caret, over any selection, as a key would.
    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, text, window, cx);
    }

    /// Several lines: `Shift+Enter` breaks the line, the text wraps at the
    /// field's width, and the field grows to `max_rows` rows and then
    /// scrolls to keep the caret in view. `Enter` still submits.
    pub fn multiline(self, max_rows: usize) -> Self {
        TextField {
            max_rows: Some(max_rows),
            ..self
        }
    }

    pub fn named(self, name: &'static str) -> Self {
        TextField {
            name: Some(name.into()),
            ..self
        }
    }

    /// Body-sized text and a slimmer frame, for a field in a list row.
    pub fn compact(self) -> Self {
        TextField {
            compact: true,
            ..self
        }
    }

    /// No frame or fill, for a field inside a box that draws them.
    pub fn bare(self) -> Self {
        TextField { bare: true, ..self }
    }

    /// How many rows tall the last frame drew the field.
    pub fn rows_shown(&self) -> usize {
        self.laid.as_ref().map_or(1, Laid::rows_shown)
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// The caret's byte offset in the text.
    pub fn caret(&self) -> usize {
        self.cursor_offset()
    }

    /// Replaces the text without emitting `Edited`, for showing a different
    /// record.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.set_text_at(text, text.len(), cx);
    }

    /// `set_text` with the caret at byte `caret`, or at the end when that
    /// is no character boundary of `text`.
    pub fn set_text_at(&mut self, text: &str, caret: usize, cx: &mut Context<Self>) {
        let caret = if text.is_char_boundary(caret) {
            caret
        } else {
            text.len()
        };
        self.content = SharedString::from(text.to_owned());
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range = None;
        self.caret_moved();
        cx.notify();
    }

    /// Selects the whole text, so what is typed next replaces it.
    pub fn select_whole(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.caret_moved();
        cx.notify();
    }

    /// The caret is where an edit or a plain move put it, on the later row
    /// at a wrap, and Up and Down start from its own x again.
    fn caret_moved(&mut self) {
        self.affinity = Affinity::Downstream;
        self.goal_x = None;
    }

    /// The rows of the text as it is now: the last frame's, or the text
    /// shaped again when it changed since. `None` before the first frame.
    fn rows(&self, window: &Window) -> Option<Vec<Row>> {
        let laid = self.laid.as_ref()?;
        if laid.text == self.content {
            return Some(laid.rows.clone());
        }
        let run = plain_run(self.content.len(), laid.font.clone(), gpui::black());
        let lines = shape(
            self.content.clone(),
            &[run],
            laid.font_size,
            laid.wrap,
            window,
        );
        Some(rows_of(&self.content, &lines))
    }

    fn caret_row(&self, rows: &[Row]) -> usize {
        row_of(rows, self.cursor_offset() as u32, self.affinity)
    }

    /// Moves the caret, or the selection's moving end, to an edge of its
    /// row.
    fn move_to_row_edge(&mut self, end: bool, window: &Window, cx: &mut Context<Self>) {
        let (offset, affinity) = self.row_edge(end, window);
        self.move_to(offset, window, cx);
        self.affinity = affinity;
    }

    /// Where the caret's row starts or ends.
    fn row_edge(&self, end: bool, window: &Window) -> (usize, Affinity) {
        let (offset, affinity) = match self.rows(window) {
            Some(rows) => row_edge(&rows, self.caret_row(&rows), end),
            None if end => (self.content.len() as u32, Affinity::Downstream),
            None => (0, Affinity::Downstream),
        };
        (offset as usize, affinity)
    }

    fn move_vertically(
        &mut self,
        down: bool,
        select: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rows) = self.rows(window) else {
            return;
        };
        let row = self.caret_row(&rows);
        let x = self
            .goal_x
            .unwrap_or_else(|| x_for(&rows, row, self.cursor_offset() as u32));
        let (offset, affinity) = vertical(&rows, row, x, down);
        if select {
            self.select_to(offset as usize, window, cx);
        } else {
            self.move_to(offset as usize, window, cx);
        }
        self.affinity = affinity;
        self.goal_x = Some(x);
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(false, false, window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(true, false, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(false, true, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(true, true, window, cx);
    }

    fn new_line(&mut self, _: &NewLine, window: &mut Window, cx: &mut Context<Self>) {
        if enter_commits(self.marked_range.as_ref()) {
            return self.end_composition(cx);
        }
        self.replace_text_in_range(None, "\n", window, cx);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to_row_edge(false, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to_row_edge(true, window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    /// Where a word before or after the caret starts or ends.
    fn word_edge(&self, forward: bool) -> usize {
        let at = self.cursor_offset();
        match forward {
            true => word_end_after(&self.content, at),
            false => word_start_before(&self.content, at),
        }
        .unwrap_or(at)
    }

    /// Removes the selection, or what is between the caret and `to`.
    fn delete_to(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(to, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    /// Where the system has a menu bar, on a Mac: the actions of its Edit
    /// menu and of the keys every text field has there. They are the
    /// editor's, so one menu item works in both.
    fn answers_menu_bar(
        field: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        field
            .on_action(cx.listener(|f, _: &e::Cut, w, cx| f.cut(&Cut, w, cx)))
            .on_action(cx.listener(|f, _: &e::Copy, w, cx| f.copy(&Copy, w, cx)))
            .on_action(cx.listener(|f, _: &e::Paste, w, cx| f.paste(&Paste, w, cx)))
            .on_action(cx.listener(|f, _: &e::SelectAll, w, cx| f.select_all(&SelectAll, w, cx)))
            .on_action(
                cx.listener(|f, _: &e::WordLeft, w, cx| f.move_to(f.word_edge(false), w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &e::WordRight, w, cx| f.move_to(f.word_edge(true), w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &e::SelectWordLeft, w, cx| {
                    f.select_to(f.word_edge(false), w, cx)
                }),
            )
            .on_action(
                cx.listener(|f, _: &e::SelectWordRight, w, cx| {
                    f.select_to(f.word_edge(true), w, cx)
                }),
            )
            .on_action(
                cx.listener(|f, _: &e::SelectHome, w, cx| {
                    f.select_to(f.row_edge(false, w).0, w, cx)
                }),
            )
            .on_action(
                cx.listener(|f, _: &e::SelectEnd, w, cx| f.select_to(f.row_edge(true, w).0, w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &e::DeleteWordBack, w, cx| {
                    f.delete_to(f.word_edge(false), w, cx)
                }),
            )
            .on_action(cx.listener(|f, _: &e::DeleteWordForward, w, cx| {
                f.delete_to(f.word_edge(true), w, cx)
            }))
            .on_action(cx.listener(|f, _: &e::DeleteToLineStart, w, cx| {
                f.delete_to(f.row_edge(false, w).0, w, cx)
            }))
    }

    /// Every edit is already saved, so Enter and Escape only end editing.
    fn done(&mut self, _: &Done, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        cx.emit(Cancelled);
    }

    /// Ends the IME's composition where it is. Unmarking it here alone
    /// would leave the IME composing, and its result would land a second
    /// time after the text it already shows.
    fn end_composition(&mut self, cx: &mut Context<Self>) {
        self.ending.ask();
        cx.notify();
    }

    /// Enter during an IME composition only commits it, as in every text
    /// field; the next Enter submits.
    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if enter_commits(self.marked_range.as_ref()) {
            return self.end_composition(cx);
        }
        window.blur(cx);
        cx.emit(Submitted);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (offset, affinity) = self.index_for_mouse_position(event.position);
        match press_kind(event.click_count, event.modifiers.shift, self.in_place) {
            Press::Whole => {
                // No drag follows, so a twitch of the mouse before the
                // release keeps the whole name selected.
                self.is_selecting = false;
                self.select_whole(cx);
                window.notify_text_selection_changed(&self.focus_handle);
                return;
            }
            Press::Extend => {
                self.is_selecting = true;
                self.select_to(offset, window, cx)
            }
            Press::Caret => {
                self.is_selecting = true;
                self.move_to(offset, window, cx)
            }
        }
        self.affinity = affinity;
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            let (offset, affinity) = self.index_for_mouse_position(event.position);
            self.select_to(offset, window, cx);
            self.affinity = affinity;
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = crate::replay::read_clipboard(cx).and_then(|item| item.text()) {
            let text = pasted(&text, self.max_rows.is_some());
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            crate::replay::write_clipboard(
                ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()),
                cx,
            );
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            self.copy(&Copy, window, cx);
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.caret_moved();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    /// The caret place nearest a point in the window, on the row the point
    /// is over.
    fn index_for_mouse_position(&self, position: Point<Pixels>) -> (usize, Affinity) {
        let Some(laid) = self.laid.as_ref().filter(|laid| laid.text == self.content) else {
            return (0, Affinity::Downstream);
        };
        let bounds = laid.bounds;
        if self.content.is_empty() || position.y < bounds.top() {
            return (0, Affinity::Downstream);
        }
        if position.y > bounds.bottom() {
            return (self.content.len(), Affinity::Downstream);
        }
        let over = ((position.y - bounds.top()) / laid.line_height).floor() as usize;
        let row = (laid.first_row + over).min(laid.rows.len() - 1);
        let (offset, affinity) = offset_at(&laid.rows, row, position.x - laid.left());
        (offset as usize, affinity)
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.caret_moved();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.content[..offset].encode_utf16().count()
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn splice(&mut self, range: &Range<usize>, new_text: &str) {
        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        self.caret_moved();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    /// Off for the frame that ends a composition, as Enter asks.
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.ending.takes_text()
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Edited(self.content.clone()));
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.splice(&range, new_text);
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.caret_moved();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Edited(self.content.clone()));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.splice(&range, new_text);
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        self.caret_moved();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let laid = self.laid.as_ref().filter(|l| l.text == self.content)?;
        let range = self.range_from_utf16(&range_utf16);
        // The part of the range on the row it starts on.
        let row = row_of(&laid.rows, range.start as u32, Affinity::Downstream);
        let end = (range.end as u32).min(laid.rows[row].bytes.end);
        let top = bounds.top() + laid.line_height * (row as f32 - laid.first_row as f32);
        let left = bounds.left() - laid.scroll_x;
        Some(Bounds::from_corners(
            point(left + x_for(&laid.rows, row, range.start as u32), top),
            point(left + x_for(&laid.rows, row, end), top + laid.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let laid = self.laid.as_ref().filter(|l| l.text == self.content)?;
        laid.bounds.localize(&point)?;
        Some(self.offset_to_utf16(self.index_for_mouse_position(point).0))
    }
}

struct TextElement {
    field: Entity<TextField>,
}

struct PrepaintState {
    lines: Vec<WrappedLine>,
    laid: Option<Laid>,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let line_height = window.line_height();
        let field = self.field.read(cx);
        let Some(max_rows) = field.max_rows else {
            style.size.height = line_height.into();
            return (window.request_layout(style, [], cx), ());
        };
        // The height follows the rows, which follow the width, which is
        // only known while the layout is computed.
        let text = field.content.clone();
        let text_style = window.text_style();
        let font = text_style.font();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => None,
            });
            let run = plain_run(text.len(), font.clone(), gpui::black());
            let lines = shape(text.clone(), &[run], font_size, width, window);
            let rows = shown_rows(rows_of(&text, &lines).len(), Some(max_rows));
            size(width.unwrap_or_default(), line_height * rows as f32)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let theme = *cx.global::<Theme>();
        let field = self.field.read(cx);
        let selected_range = field.selected_range.clone();
        let cursor = field.cursor_offset() as u32;
        let style = window.text_style();
        let (display_text, text_color) = if field.content.is_empty() {
            (
                crate::i18n::tr_shared(field.placeholder.clone()),
                theme.muted,
            )
        } else {
            (field.content.clone(), style.color)
        };
        let run = plain_run(display_text.len(), style.font(), text_color);
        let runs = match field.marked_range.as_ref() {
            Some(marked) => [
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            None => vec![run],
        };
        let font_size = match field.placeholder_size {
            Some(size) if field.content.is_empty() => px(size),
            _ => style.font_size.to_pixels(window.rem_size()),
        };
        let line_height = window.line_height();
        let wrap = field.max_rows.map(|_| bounds.size.width);
        let lines = shape(display_text, &runs, font_size, wrap, window);
        let rows = rows_of(&field.content, &lines);
        let shown = shown_rows(rows.len(), field.max_rows);
        let caret_row = row_of(&rows, cursor, field.affinity);
        let first_row = scrolled(field.first_row, caret_row, shown, rows.len());
        let row_top = |row: usize| bounds.top() + line_height * (row as f32 - first_row as f32);
        let visible = first_row..first_row + shown;
        // A one-line text longer than the field scrolls left to keep the
        // caret in view; the placeholder never does.
        let scroll_x = if wrap.is_none() && !field.content.is_empty() {
            let end = field.content.len() as u32;
            scrolled_x(
                field.scroll_x,
                x_for(&rows, caret_row, cursor),
                x_for(&rows, 0, end),
                bounds.size.width,
            )
        } else {
            px(0.)
        };
        let left = bounds.left() - scroll_x;
        let (selection, cursor) = if selected_range.is_empty() {
            let x = left + x_for(&rows, caret_row, cursor);
            let caret = Bounds::new(point(x, row_top(caret_row)), size(px(1.5), line_height));
            (vec![], Some(fill(caret, theme.accent)))
        } else {
            let selected = selected_range.start as u32..selected_range.end as u32;
            let quads = selected_spans(&rows, &selected)
                .into_iter()
                .filter(|(row, _)| visible.contains(row))
                .map(|(row, span)| {
                    let area = Bounds::from_corners(
                        point(left + span.start, row_top(row)),
                        point(left + span.end, row_top(row) + line_height),
                    );
                    fill(area, theme.selection)
                })
                .collect();
            (quads, None)
        };
        let laid = Laid {
            text: field.content.clone(),
            rows,
            bounds,
            line_height,
            first_row,
            font: style.font(),
            font_size,
            wrap,
            scroll_x,
        };
        PrepaintState {
            lines,
            laid: Some(laid),
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.field.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );
        // This frame's paint answers "no text", which ends the composition;
        // the next frame takes text again.
        if self.field.update(cx, |field, _| field.ending.drawn()) {
            let field = self.field.clone();
            window.on_next_frame(move |_, cx| {
                field.update(cx, |field, cx| {
                    field.ending.done();
                    // A result landed while "no text" was painted; a range
                    // still marked is a composition the IME ended elsewhere.
                    field.marked_range = None;
                    cx.notify();
                })
            });
        }
        let laid = prepaint.laid.take().expect("prepaint laid the text out");
        let line_height = laid.line_height;
        // A multi-line field clips the rows scrolled out of its box; a
        // one-line field clips only at its sides, where a long text
        // scrolls, so tall letters never lose their tops.
        let mask = if laid.wrap.is_some() {
            bounds
        } else {
            Bounds::from_corners(
                point(bounds.left(), bounds.top() - line_height),
                point(bounds.right(), bounds.bottom() + line_height),
            )
        };
        let left = laid.left();
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            for selection in prepaint.selection.drain(..) {
                window.paint_quad(selection)
            }
            let mut top = bounds.top() - line_height * laid.first_row as f32;
            for line in &prepaint.lines {
                let _ = line.paint(
                    point(left, top),
                    line_height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                top += line_height * (line.wrap_boundaries().len() + 1) as f32;
            }
            if focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        // Whoever holds a multi-line field reads its height in rows, which
        // is only known now, so it draws again when that changes. A notify
        // during a frame is dropped, so it waits for the next.
        if laid.wrap.is_some() && self.field.read(cx).rows_shown() != laid.rows_shown() {
            let field = self.field.clone();
            window.on_next_frame(move |_, cx| field.update(cx, |_, cx| cx.notify()));
        }
        self.field.update(cx, |field, _| {
            field.first_row = laid.first_row;
            field.scroll_x = laid.scroll_x;
            field.laid = Some(laid);
        });
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let focused = self.focus_handle.is_focused(window);
        let multiline = self.max_rows.is_some();
        div()
            .id("text-field")
            .role(if multiline {
                Role::MultilineTextInput
            } else {
                Role::TextInput
            })
            .aria_label(crate::i18n::tr_shared(
                self.name
                    .clone()
                    .unwrap_or_else(|| self.placeholder.clone()),
            ))
            .aria_placeholder(crate::i18n::tr_shared(self.placeholder.clone()))
            .aria_value(self.content.clone())
            .flex()
            .key_context(if multiline {
                "TextField TextArea"
            } else {
                CONTEXT
            })
            .track_focus(&self.focus_handle)
            .when(multiline, |field| {
                field
                    .on_action(cx.listener(Self::up))
                    .on_action(cx.listener(Self::down))
                    .on_action(cx.listener(Self::select_up))
                    .on_action(cx.listener(Self::select_down))
                    .on_action(cx.listener(Self::new_line))
            })
            .cursor(CursorStyle::IBeam)
            .when(platform::MENU_BAR, |field| {
                Self::answers_menu_bar(field, cx)
            })
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::done))
            .on_action(cx.listener(Self::submit))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .w_full()
            // The text keeps its own height at the top.
            .when(self.in_place, |field| field.h_full().items_start())
            .when(self.mono, |field| {
                field.font_family(crate::platform::MONO_FONT)
            })
            .map(|field| match self.in_bar {
                Some((size, line)) => field.text_size(px(size)).line_height(px(line)),
                None => field
                    .px(px(if self.compact { 8. } else { 10. }))
                    .py(px(match (self.compact, multiline) {
                        (true, _) => 3.,
                        (false, false) => 6.,
                        (false, true) => 10.,
                    }))
                    .rounded(px(6.))
                    .when(!self.bare, |field| {
                        field
                            .border_1()
                            .border_color(if focused { theme.accent } else { theme.border })
                            .bg(theme.surface)
                    })
                    .when(self.bare, |field| field.px_0())
                    .text_size(px(if self.compact { 14. } else { 20. }))
                    .line_height(px(if self.compact { 20. } else { 28. })),
            })
            .child(TextElement { field: cx.entity() })
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(line: usize, stops: &[(u32, f32)]) -> Row {
        Row {
            line,
            bytes: stops[0].0..stops[stops.len() - 1].0,
            stops: stops.iter().map(|(b, x)| (*b, px(*x))).collect(),
            cells: vec![],
        }
    }

    /// "ab cd" wrapped after "ab ", then a line break and "x", then an
    /// empty last line.
    fn rows() -> Vec<Row> {
        vec![
            row(0, &[(0, 0.), (1, 10.), (2, 20.), (3, 30.)]),
            row(0, &[(3, 0.), (4, 10.), (5, 20.)]),
            row(1, &[(6, 0.), (7, 10.)]),
            row(2, &[(8, 0.)]),
        ]
    }

    #[test]
    fn a_double_click_selects_the_whole_name_only_in_a_field_renamed_in_place() {
        // A name renamed in place: one click places the caret, a double or
        // triple click selects the whole name, with Shift held or not.
        assert_eq!(press_kind(1, false, true), Press::Caret);
        assert_eq!(press_kind(1, true, true), Press::Extend);
        assert_eq!(press_kind(2, false, true), Press::Whole);
        assert_eq!(press_kind(2, true, true), Press::Whole);
        assert_eq!(press_kind(3, false, true), Press::Whole);
        // Every other field keeps placing the caret on each press.
        assert_eq!(press_kind(1, false, false), Press::Caret);
        assert_eq!(press_kind(2, false, false), Press::Caret);
        assert_eq!(press_kind(3, false, false), Press::Caret);
        assert_eq!(press_kind(2, true, false), Press::Extend);
    }

    #[test]
    fn ending_a_composition_turns_text_off_for_one_drawn_frame() {
        let mut ending = Ending::default();
        assert!(ending.takes_text());
        assert!(!ending.drawn(), "no frame is asked for before a press");
        ending.ask();
        assert!(
            !ending.takes_text(),
            "the paint after the ask answers no text"
        );
        assert!(ending.drawn(), "the first frame drawn schedules the end");
        assert!(!ending.drawn(), "and only the first");
        assert!(!ending.takes_text(), "its paint still answers no text");
        ending.ask();
        assert_eq!(ending, Ending::Drawn, "a second ask waits for the same end");
        ending.done();
        assert!(ending.takes_text(), "the frame after takes text again");
    }

    #[test]
    fn enter_during_a_composition_only_commits_it() {
        assert!(enter_commits(Some(&(2..5))), "composed text is committed");
        assert!(!enter_commits(None), "with no composition Enter submits");
        assert!(!enter_commits(Some(&(3..3))), "nor with an empty one");
    }

    #[test]
    fn up_and_down_move_by_visual_row_and_keep_the_column() {
        let rows = rows();
        let down = Affinity::Downstream;
        assert_eq!(
            vertical(&rows, 0, px(20.), true),
            (5, down),
            "Down from \"ab|\" lands under it, at the end of \"cd\""
        );
        assert_eq!(
            vertical(&rows, 1, px(20.), true),
            (7, down),
            "Down onto a shorter row lands at its end"
        );
        assert_eq!(
            vertical(&rows, 2, px(20.), true),
            (8, down),
            "and onto an empty row at its start"
        );
        assert_eq!(
            vertical(&rows, 3, px(20.), true),
            (8, down),
            "Down on the last row goes to the end of the text"
        );
        assert_eq!(
            vertical(&rows, 2, px(9.), false),
            (4, down),
            "Up lands on the nearest place of the row above"
        );
        assert_eq!(
            vertical(&rows, 1, px(31.), false),
            (3, Affinity::Upstream),
            "Up to the end of a wrapped row stays on that row, not the start of the next"
        );
        assert_eq!(row_of(&rows, 3, Affinity::Upstream), 0);
        assert_eq!(
            vertical(&rows, 0, px(20.), false),
            (0, down),
            "Up on the first row goes to the start of the text"
        );
    }

    #[test]
    fn home_and_end_go_to_the_edges_of_the_visual_row() {
        let rows = rows();
        assert_eq!(row_edge(&rows, 0, false), (0, Affinity::Downstream));
        assert_eq!(
            row_edge(&rows, 0, true),
            (3, Affinity::Upstream),
            "End on a wrapped row stays on it"
        );
        assert_eq!(
            row_edge(&rows, 1, false),
            (3, Affinity::Downstream),
            "Home on the row after a wrap is that row's start"
        );
        assert_eq!(
            row_edge(&rows, 1, true),
            (5, Affinity::Downstream),
            "End before a line break needs no affinity"
        );
        assert_eq!(row_edge(&rows, 2, false), (6, Affinity::Downstream));
        assert_eq!(row_edge(&rows, 3, true), (8, Affinity::Downstream));
    }

    #[test]
    fn a_field_grows_to_its_rows_and_then_scrolls_to_the_caret() {
        assert_eq!(shown_rows(1, None), 1, "a single line is one row");
        assert_eq!(shown_rows(9, None), 1);
        assert_eq!(
            [1, 2, 6, 7, 40].map(|total| shown_rows(total, Some(6))),
            [1, 2, 6, 6, 6],
            "a multi-line field shows every row up to its most"
        );

        assert_eq!(scrolled(0, 5, 6, 6), 0, "six rows fit");
        assert_eq!(
            scrolled(0, 6, 6, 7),
            1,
            "a seventh row scrolls the first out"
        );
        assert_eq!(scrolled(1, 3, 6, 7), 1, "a caret in view moves nothing");
        assert_eq!(
            scrolled(4, 2, 6, 12),
            2,
            "a caret above the view pulls it up"
        );
        assert_eq!(scrolled(2, 11, 6, 12), 6, "and one below pushes it down");
        assert_eq!(
            scrolled(6, 5, 6, 8),
            2,
            "rows deleted from the end leave no room under the last row"
        );
        assert_eq!(scrolled(3, 0, 1, 1), 0, "a single line never scrolls");
    }

    #[test]
    fn a_long_line_scrolls_just_enough_to_keep_the_caret_in_view() {
        let x = |scroll: f32, caret: f32, text: f32| {
            f32::from(scrolled_x(px(scroll), px(caret), px(text), px(100.)))
        };
        assert_eq!(x(0., 50., 80.), 0., "a text that fits never scrolls");
        assert_eq!(
            x(0., 300., 300.),
            202.5,
            "the caret at the end shows at the edge"
        );
        assert_eq!(x(202.5, 250., 300.), 202.5, "a caret in view moves nothing");
        assert_eq!(
            x(202.5, 100., 300.),
            100.,
            "one left of the box pulls it back"
        );
        assert_eq!(x(202.5, 0., 300.), 0., "Home shows the start");
        assert_eq!(
            x(202.5, 120., 150.),
            52.5,
            "deleting from the end leaves no room past the text"
        );
    }

    #[test]
    fn a_selection_covers_its_part_of_each_row_and_the_breaks_inside_it() {
        let rows = rows();
        let spans = |from: u32, to: u32| -> Vec<(usize, f32, f32)> {
            selected_spans(&rows, &(from..to))
                .into_iter()
                .map(|(row, x)| (row, x.start.into(), x.end.into()))
                .collect()
        };
        assert_eq!(spans(1, 2), vec![(0, 10., 20.)], "inside one row");
        assert_eq!(
            spans(1, 4),
            vec![(0, 10., 30.), (1, 0., 10.)],
            "across a wrap, with nothing added at the wrap"
        );
        assert_eq!(
            spans(4, 7),
            vec![(1, 10., 24.), (2, 0., 10.)],
            "across a line break, which shows as 4 px past the row"
        );
        assert_eq!(spans(5, 6), vec![(1, 20., 24.)], "a line break alone shows");
        assert_eq!(
            spans(0, 8),
            vec![(0, 0., 30.), (1, 0., 24.), (2, 0., 14.)],
            "everything, where the empty last row has nothing to show"
        );
        assert_eq!(spans(3, 3), vec![], "a caret is no selection");
    }

    #[test]
    fn a_paste_keeps_its_line_breaks_only_in_a_multi_line_field() {
        assert_eq!(pasted("a\r\nb\rc\nd", true), "a\nb\nc\nd");
        assert_eq!(
            pasted("a\r\nb\rc\nd", false),
            "a  b c d",
            "a single line takes each break as a space, as it always has"
        );
    }
}
