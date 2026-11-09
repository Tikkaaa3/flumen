//! The task button and mark at the right end of a checklist line's last
//! row. The button shows on an untracked line while the pointer or the
//! caret is on it, outside draw mode, and tracks the line. A tracked line
//! shows the mark all the time, which goes to its task.

use focus_model::{Block, BlockId, BlockKind, Point as Caret, Selected, Selection, TaskId};
use gpui::{Action, App, Bounds, Context, Pixels, Point, Window};

use super::DocumentEditor;
use super::layout::Affinity;
use super::surface::{Frame, Text};
use crate::clock::Clock;
use crate::report::{FocusReport, LinesSnapshot, MarkLine};
use crate::shell::ShowTask;
use crate::spaces::display_title;

/// One line's button or mark, as one frame shows it.
pub struct LineControl {
    pub block: usize,
    pub id: BlockId,
    /// The line's task, which makes this its mark.
    pub task: Option<TaskId>,
    /// In window pixels.
    pub bounds: Bounds<Pixels>,
    pub hovered: bool,
}

/// What the checklist lines in view show at their right ends.
pub struct LineTasks {
    pub controls: Vec<LineControl>,
    /// Where each line is, in window pixels, by block index, for a replay
    /// to point at.
    pub bands: Vec<(usize, Bounds<Pixels>)>,
}

impl DocumentEditor {
    /// The marks of the tracked lines in view and, outside draw mode, the
    /// button of the line under the pointer and of the caret's line. A
    /// canvas too far out to read its text shows neither.
    pub(super) fn line_tasks(&self, frame: &Frame, focused: bool, cx: &App) -> LineTasks {
        let mut tasks = LineTasks {
            controls: vec![],
            bands: vec![],
        };
        if self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars {
            return tasks;
        }
        let library = self.library.read(cx);
        let pointer = self.pointer.map(|at| self.view.to_page(at));
        let caret = self
            .selection
            .filter(|_| focused)
            .map(|selection| selection.head.block);
        let drawing = self.draw.is_some();
        for line in frame.check_lines(&self.view) {
            tasks.bands.extend(
                line.bands
                    .iter()
                    .map(|band| (line.block, self.view.to_screen(*band))),
            );
            let Some(button) = line.button else {
                continue;
            };
            let id = frame.id(line.block);
            let task = library.line_task(id);
            let pointed = pointer.is_some_and(|at| {
                button.contains(at) || line.bands.iter().any(|band| band.contains(at))
            });
            if task.is_none() && (drawing || !(pointed || caret == Some(id))) {
                continue;
            }
            let bounds = self.view.to_screen(button);
            tasks.controls.push(LineControl {
                block: line.block,
                id,
                task,
                bounds,
                hovered: !drawing && self.pointer.is_some_and(|at| bounds.contains(&at)),
            });
        }
        tasks
    }

    /// The line under the pointer in the last frame, and whether the
    /// pointer is on its button.
    fn pointer_line(&self) -> Option<(usize, bool)> {
        let frame = self.frame.as_ref()?;
        let at = self.view.to_page(self.pointer?);
        frame.check_lines(&self.view).into_iter().find_map(|line| {
            let on_button = line.button.is_some_and(|button| button.contains(at));
            (on_button || line.bands.iter().any(|band| band.contains(at)))
                .then_some((line.block, on_button))
        })
    }

    /// Follows the window's pointer, `None` once it has left the window,
    /// and draws again when it moves onto or off a line or a button.
    pub(super) fn track_pointer(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let before = self.pointer_line();
        self.pointer = at;
        if self.pointer_line() != before {
            cx.notify();
        }
    }

    /// A press on a line's button tracks the line. A press on its mark goes
    /// to its task.
    pub(super) fn press_line_task(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.library.read(cx).line_task(block) {
            Some(task) => window.dispatch_action(ShowTask(task).boxed_clone(), cx),
            None => self.set_tracked(block, true, cx),
        }
    }

    /// `Ctrl+Shift+T`: tracks the caret's checklist line, or stops tracking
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
        if !checklist {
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
        let head = Caret {
            block,
            offset: end as u32,
        };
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
    pub(super) fn observe_lines(&self, frame: &Frame, tasks: &LineTasks, cx: &mut App) {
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
                .filter(|control| control.task.is_none())
                .map(|control| control.block)
                .collect(),
            marks: tasks
                .controls
                .iter()
                .filter_map(|control| {
                    let task = library.task(control.task?)?;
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
