//! The controls at the right end of a line's last row. A checklist line
//! has a task button, which shows on an untracked line while the pointer or
//! the caret is on it, outside draw mode, and tracks the line. A tracked
//! line shows a mark all the time, which goes to its task. In the Inbox a
//! capture has a button in that slot, on its last line, which opens its
//! menu, and a checklist line's own control sits one slot further right.

use crate::i18n::{tr, trc};
use flumen_model::{
    Block, BlockId, BlockKind, CodeLang, Point as Caret, Selected, Selection, TaskId,
};
use gpui::{Action, AnyElement, App, Bounds, Context, Pixels, Point, Window, div, prelude::*};

use super::DocumentEditor;
use super::layout::Affinity;
use super::surface::{ControlLine, Frame, Lines, PagePoint, Text, ViewMap};
use crate::clock::Clock;
use crate::key_sheet::{self, Way, boxed};
use crate::report::{FocusReport, LinesSnapshot, MarkLine};
use crate::shell::ShowTask;
use crate::spaces::display_title;

/// What a line's control is and does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Control {
    /// The button that tracks a checklist line as a task.
    Track,
    /// The mark of a tracked line, which goes to its task.
    Mark(TaskId),
    /// The button of a capture in the Inbox, which opens its menu.
    Capture,
    /// A code block's label, at its top right, naming its language. It
    /// opens the picker of languages.
    Lang(CodeLang),
    /// Beside a code block's label, while the pointer is on the block or
    /// the caret in it: copies the block's text. `copied` for a moment
    /// after a press.
    CopyCode { copied: bool },
    /// At the top right of the flashcard being written in: it hides the
    /// words selected in it as the card's next cloze. `ready` once words
    /// are selected; until then it says to select some.
    Cloze { ready: bool },
    /// The icon before a callout's title, in its look: opens the menu of
    /// looks for that callout.
    Look(flumen_model::Callout),
    /// At the right of a callout's title: folds its body away, or opens a
    /// `folded` one.
    Fold { folded: bool },
}

impl Control {
    /// The probe a replay clicks it by.
    pub fn probe(self) -> &'static str {
        match self {
            Control::Track => "line-button",
            Control::Mark(_) => "line-mark",
            Control::Capture => "capture-button",
            Control::Lang(_) => "code-label",
            Control::CopyCode { .. } => "code-copy",
            Control::Cloze { .. } => "card-cloze",
            Control::Look(_) => "callout-icon",
            Control::Fold { .. } => "callout-fold",
        }
    }

    /// What its tooltip calls it, and the keys that do what it does:
    /// Shift+F10 presses the control of the caret's line.
    fn named(self) -> (&'static str, Vec<Way>) {
        let menu = Way::Bound(boxed::<super::LineMenu>, key_sheet::PAGE);
        let on_page = |action| Way::Bound(action, key_sheet::PAGE);
        match self {
            Control::Track => (
                tr("Track as a task"),
                vec![menu, on_page(boxed::<super::TrackLine>)],
            ),
            Control::Mark(_) => (tr("Go to its task"), vec![menu]),
            Control::Capture => (tr("Capture menu"), vec![menu]),
            Control::Lang(_) => (trc("programming language", "Language"), vec![menu]),
            Control::CopyCode { .. } => (tr("Copy code"), vec![]),
            Control::Cloze { .. } => (tr("Make a cloze"), vec![on_page(boxed::<super::MakeCloze>)]),
            Control::Look(_) => (tr("Callout look"), vec![menu]),
            Control::Fold { folded: true } => (tr("Open the callout"), vec![]),
            Control::Fold { folded: false } => (tr("Fold the callout"), vec![]),
        }
    }
}

/// One line's control, as one frame shows it.
#[derive(Clone)]
pub struct LineControl {
    pub block: usize,
    pub id: BlockId,
    pub kind: Control,
    /// In window pixels.
    pub bounds: Bounds<Pixels>,
    pub hovered: bool,
    /// Its menu is open, so it shows whatever the pointer and caret do.
    pub pinned: bool,
}

/// Where a line is, for a replay to point at.
pub struct Band {
    pub probe: &'static str,
    pub block: usize,
    /// In window pixels.
    pub bounds: Bounds<Pixels>,
}

/// What the lines in view show at their right ends.
pub struct LineControls {
    pub controls: Vec<LineControl>,
    pub bands: Vec<Band>,
}

impl DocumentEditor {
    /// Keeps where the line controls a frame shows paint, for their
    /// tooltips. True when they changed, so the next frame renders them.
    pub(super) fn note_line_nodes(&mut self, shown: &LineControls) -> bool {
        let nodes: Vec<(Control, Bounds<Pixels>)> = shown
            .controls
            .iter()
            .map(|control| (control.kind, control.bounds))
            .collect();
        let changed = nodes != self.line_nodes;
        self.line_nodes = nodes;
        changed
    }

    /// A tooltip over each line control, "Callout look · Shift+F10". It
    /// takes no press: the painted control does.
    pub(super) fn line_tip_nodes(&self) -> Vec<AnyElement> {
        // The layer they go in starts where the note's view does.
        let corner = self.view.viewport().origin;
        self.line_nodes
            .iter()
            .enumerate()
            .map(|(k, (kind, bounds))| {
                let (name, ways) = kind.named();
                div()
                    .id(("line-tip-node", k))
                    .tooltip(key_sheet::tooltip(name, &ways))
                    .absolute()
                    .left(bounds.left() - corner.x)
                    .top(bounds.top() - corner.y)
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .into_any_element()
            })
            .collect()
    }

    /// A tooltip over each resize handle of the one box picked on a note
    /// space, "Resize · Alt+Right, or Alt+Left". It takes no press: the
    /// painted handle does.
    pub(super) fn handle_tip_nodes(&self) -> Vec<AnyElement> {
        let (Some(id), Some(frame)) = (self.lone_box(), self.frame.as_ref()) else {
            return vec![];
        };
        if self.draw.is_some() || self.pdf {
            return vec![];
        }
        let Some(ix) = frame.boxes().iter().position(|column| column.id == id) else {
            return vec![];
        };
        let corner = self.view.viewport().origin;
        frame
            .handle_rects(ix, &self.view)
            .into_iter()
            .enumerate()
            .map(|(k, bounds)| {
                div()
                    .id(("handle-tip-node", k))
                    .tooltip(key_sheet::tooltip(tr("Resize"), key_sheet::RESIZE))
                    .absolute()
                    .left(bounds.left() - corner.x)
                    .top(bounds.top() - corner.y)
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .into_any_element()
            })
            .collect()
    }

    /// Which lines carry controls: every line of the Inbox, and the
    /// checklist lines of any other Space.
    fn lines(&self) -> Lines {
        match self.captures {
            Some(_) => Lines::All,
            None => Lines::Checks,
        }
    }

    /// How many slots a line has: the capture's and the checklist line's
    /// in the Inbox, and the checklist line's alone anywhere else.
    fn slots(&self) -> usize {
        match self.captures {
            Some(_) => 2,
            None => 1,
        }
    }

    /// The marks of the tracked lines in view and, outside draw mode, the
    /// button of the line under the pointer and of the caret's line. In
    /// the Inbox, also the button of the capture under the pointer and of
    /// the caret's capture, or only that of the capture whose menu is open.
    /// A canvas too far out to read its text shows none.
    pub(super) fn line_controls(&self, frame: &Frame, focused: bool, cx: &App) -> LineControls {
        let mut shown = LineControls {
            controls: vec![],
            bands: vec![],
        };
        if self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars {
            return shown;
        }
        let library = self.library.read(cx);
        let document = self.document(cx);
        let pointer = self.pointer.map(|at| self.view.to_page(at));
        let caret = self
            .selection
            .filter(|_| focused)
            .and_then(|selection| frame.index_of(selection.head.block));
        let drawing = self.draw.is_some();
        // The one place that tells the Inbox from any other Space.
        let inbox = self.captures.as_ref();
        let pinned = inbox
            .and_then(|captures| captures.pinned())
            .and_then(|block| frame.index_of(block));
        let control = |kind, block: usize, slot, pinned| {
            let bounds = self.view.to_screen(slot);
            LineControl {
                block,
                id: frame.id(block),
                kind,
                bounds,
                hovered: !drawing && self.pointer.is_some_and(|at| bounds.contains(&at)),
                pinned,
            }
        };
        let slots = self.slots();
        // The pointer is on the capture being walked, on any of its lines
        // in view.
        let mut on_capture = false;
        for line in frame.control_lines(&self.view, self.lines()) {
            let is_check = document
                .get(line.block)
                .is_some_and(|block| matches!(block.kind(), BlockKind::Check { .. }));
            let pointed = pointer_on(&line, pointer, &self.view, slots);
            let capture = inbox.and_then(|_| document.capture_at(line.block));
            if is_check {
                shown.bands.extend(bands(&line, "check-line", self.view));
            }
            if let Some(run) = &capture {
                shown.bands.extend(bands(&line, "capture-line", self.view));
                on_capture = pointed || (on_capture && line.block > run.start);
                let has_caret = caret.is_some_and(|caret| run.contains(&caret));
                let is_pinned = pinned.is_some_and(|pinned| run.contains(&pinned));
                let wanted = match pinned {
                    Some(_) => is_pinned,
                    None => !drawing && (on_capture || has_caret),
                };
                if let Some(slot) = line.slot.filter(|_| wanted && line.block + 1 == run.end) {
                    shown
                        .controls
                        .push(control(Control::Capture, line.block, slot, is_pinned));
                }
            }
            let Some(slot) = line.slot.filter(|_| is_check) else {
                continue;
            };
            let task = library.line_task(frame.id(line.block));
            if task.is_none() && (drawing || !(pointed || caret == Some(line.block))) {
                continue;
            }
            let slot = match inbox {
                Some(_) => ControlLine::next_slot(slot, &self.view),
                None => slot,
            };
            let kind = task.map_or(Control::Track, Control::Mark);
            shown.controls.push(control(kind, line.block, slot, false));
        }
        shown
    }

    /// The checklist line under the pointer in the last frame, for the
    /// hover fill behind it. None while drawing.
    pub(super) fn pointer_check(&self, cx: &App) -> Option<BlockId> {
        if self.draw.is_some() {
            return None;
        }
        let (block, _) = self.pointer_line()?;
        let id = self.frame.as_ref()?.id(block);
        let block = self.document(cx).block(id)?;
        matches!(block.kind(), BlockKind::Check { .. }).then_some(id)
    }

    /// The line under the pointer in the last frame, and which of its
    /// slots the pointer is on.
    fn pointer_line(&self) -> Option<(usize, Option<usize>)> {
        let frame = self.frame.as_ref()?;
        let at = self.view.to_page(self.pointer?);
        frame
            .control_lines(&self.view, self.lines())
            .into_iter()
            .find_map(|line| {
                let slot = line.slot.and_then(|slot| {
                    let next = ControlLine::next_slot(slot, &self.view);
                    [slot, next]
                        .iter()
                        .take(self.slots())
                        .position(|slot| slot.contains(at))
                });
                (slot.is_some() || line.bands.iter().any(|band| band.contains(at)))
                    .then_some((line.block, slot))
            })
    }

    /// Follows the window's pointer, `None` once it has left the window,
    /// and draws again when it moves onto or off a line or a button.
    pub(super) fn track_pointer(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let before = (
            self.pointer_line(),
            self.label_at_pointer(),
            self.code_at_pointer(),
            self.table_hover(),
        );
        self.pointer = at;
        let now = (
            self.pointer_line(),
            self.label_at_pointer(),
            self.code_at_pointer(),
            self.table_hover(),
        );
        if now != before {
            cx.notify();
        }
    }

    /// A press on a line's button tracks the line. A press on its mark goes
    /// to its task. A press on a capture's button opens its menu, or closes
    /// it when it was open.
    pub(super) fn press_control(
        &mut self,
        control: &LineControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composition_holds_press(cx) {
            return;
        }
        match control.kind {
            Control::Mark(task) => window.dispatch_action(ShowTask(task).boxed_clone(), cx),
            Control::Track => self.set_tracked(control.id, true, cx),
            Control::Capture => self.press_capture_button(control, cx),
            Control::Lang(lang) => self.press_code_label(control, lang, window, cx),
            Control::CopyCode { .. } => self.copy_code_block(control.id, cx),
            Control::Cloze { .. } => self.make_cloze(window, cx),
            Control::Look(_) => self.press_look(control, window, cx),
            Control::Fold { .. } => self.toggle_fold(control.id, window, cx),
        }
    }

    /// `Shift+F10` or the menu key: presses the control of the caret's line,
    /// as a click on it does, so a capture's menu, a line's task, a code
    /// block's languages, and a callout's menu of looks, which also folds
    /// it, open from the keys.
    pub(super) fn press_caret_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(frame), Some(head)) = (self.frame.clone(), self.selection.map(|s| s.head)) else {
            return;
        };
        let Some(caret) = frame.index_of(head.block) else {
            return;
        };
        let run = self
            .captures
            .as_ref()
            .and_then(|_| self.document(cx).capture_at(caret));
        let mut controls = self.line_controls(&frame, true, cx).controls;
        controls.extend(self.code_labels(&frame, window, cx));
        controls.extend(self.look_controls(&frame, cx));
        controls.extend(self.fold_controls(&frame, cx));
        let pressed = controls.into_iter().find(|control| match control.kind {
            Control::Capture => run.as_ref().is_some_and(|run| run.contains(&control.block)),
            _ => control.block == caret,
        });
        let Some(control) = pressed else {
            return;
        };
        self.press_control(&control, window, cx);
        // A press on the button of an open menu closes it, and the editor
        // keeps the keys.
        if control.kind == Control::Capture
            && let Some(captures) = &self.captures
            && captures.pinned().is_some()
        {
            window.focus(&captures.keys, cx);
        }
    }

    /// `Ctrl+Shift+Enter`: tracks the caret's checklist line, or stops tracking
    /// it, which deletes its task.
    pub(super) fn toggle_tracked(&mut self, cx: &mut Context<Self>) {
        let Some(head) = self.selection.map(|selection| selection.head) else {
            return;
        };
        let tracked = self.library.read(cx).line_task(head.block).is_some();
        self.set_tracked(head.block, !tracked, cx);
    }

    fn set_tracked(&mut self, block: BlockId, tracked: bool, cx: &mut Context<Self>) {
        let checklist = self
            .document(cx)
            .block(block)
            .is_some_and(|block| matches!(block.kind(), BlockKind::Check { .. }));
        // A version History shows is read-only, and its lines aren't the
        // note's.
        if !checklist || self.library.read(cx).previewing(self.space) {
            return;
        }
        let (space, now) = (self.space, Clock::now(cx));
        self.library.update(cx, |library, cx| {
            match library.line_task(block) {
                Some(task) if !tracked => library.delete_task(task, now),
                None if tracked => {
                    library.promote_line(space, block, now);
                }
                _ => {}
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Puts the caret at the end of `block` and scrolls it into view. On a
    /// canvas the pointer edits the line's box, as a click in its text
    /// does, so a pick or a pending click from before can't take the keys.
    pub fn caret_at_line_end(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(end) = self
            .document(cx)
            .block(block)
            .map(Block::text)
            .map(str::len)
        else {
            return;
        };
        self.place_caret(
            Caret {
                block,
                offset: end as u32,
            },
            window,
            cx,
        );
        self.jump_tween = true;
    }

    /// Puts the caret at byte `offset` of `block`, as `caret_at_line_end`
    /// does, and centres it in the view on Pages, or centres its box on a
    /// canvas at the canvas's zoom. An offset past the text or inside a
    /// character puts it at the block's start.
    pub fn jump_to(
        &mut self,
        block: BlockId,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(text) = self.document(cx).block(block).map(Block::text) else {
            return;
        };
        let offset = if text.is_char_boundary(offset) {
            offset
        } else {
            0
        };
        self.place_caret(
            Caret {
                block,
                offset: offset as u32,
            },
            window,
            cx,
        );
        self.centre = true;
        self.jump_tween = true;
    }

    pub(super) fn place_caret(&mut self, head: Caret, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_some() {
            self.cancel_canvas_gesture();
            self.drag = None;
            let to = Selected::Text(Selection::caret(head));
            self.leave(&to, window, cx);
            self.land_canvas(to, cx);
        }
        self.move_head(head, false, Affinity::Downstream, cx);
    }

    /// The lines' buttons and marks and the caret, for `--report-focus`.
    pub(super) fn observe_lines(&self, frame: &Frame, tasks: &LineControls, cx: &mut App) {
        if !cx.has_global::<FocusReport>() {
            return;
        }
        let library = self.library.read(cx);
        let snapshot = LinesSnapshot {
            space: library
                .space(self.space)
                .map_or(String::new(), |space| display_title(space).to_string()),
            caret: self.selection.and_then(|selection| {
                Some((frame.index_of(selection.head.block)?, selection.head.offset))
            }),
            buttons: tasks
                .controls
                .iter()
                .filter(|control| control.kind == Control::Track)
                .map(|control| control.block)
                .collect(),
            marks: tasks
                .controls
                .iter()
                .filter_map(|control| {
                    let Control::Mark(task) = control.kind else {
                        return None;
                    };
                    let task = library.task(task)?;
                    Some(MarkLine {
                        block: control.block,
                        task: task.display_title().trim().to_owned(),
                        done: task.is_done(),
                    })
                })
                .collect(),
        };
        FocusReport::observe_lines(cx, snapshot);
    }
}

/// Whether the pointer is on a line: anywhere across its rows, or on one
/// of its first `slots` slots.
fn pointer_on(
    line: &ControlLine,
    pointer: Option<PagePoint>,
    view: &ViewMap,
    slots: usize,
) -> bool {
    pointer.is_some_and(|at| {
        line.bands.iter().any(|band| band.contains(at))
            || line.slot.is_some_and(|slot| {
                slot.contains(at) || (slots > 1 && ControlLine::next_slot(slot, view).contains(at))
            })
    })
}

fn bands(line: &ControlLine, probe: &'static str, view: ViewMap) -> impl Iterator<Item = Band> {
    let block = line.block;
    line.bands.iter().map(move |band| Band {
        probe,
        block,
        bounds: view.to_screen(*band),
    })
}
