//! The Inbox's captures in the editor: the menu a capture's button opens,
//! its three actions, and the line at the foot that says what one did.
//! What a capture is stays with `Document::capture_at`. Nothing here keeps
//! a copy of it.

use crate::i18n::tr;
use std::time::Duration;

use flumen_model::{
    Block, BlockId, Library, MoveError, Persist, Point as Caret, Selection, Space, SpaceId, TaskId,
    ToTask,
};
use gpui::{
    Action, Anchor, AnyElement, App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, Pixels,
    Point, Role, SharedString, Window, div, prelude::*, px,
};

use super::DocumentEditor;
use super::layout::Affinity;
use super::line_control::{Control, LineControl, LineControls};
use crate::clock::Clock;
use crate::keys;
use crate::loads::{Applied, LoadQueue, Queued, Settled};
use crate::picker::{self, Dismissed, PickKey, Picked, Picker, popup_frame_keyed};
use crate::platform;
use crate::replay::probe;
use crate::report::{CaptureLine, FocusReport, InboxSnapshot};
use crate::shell::{AppLibrary, ShowTask};
use crate::spaces::display_title;
use crate::tasks::dates;
use crate::theme::Theme;

/// How long the foot of the Inbox says what an action did.
const STATUS_FOR: Duration = Duration::from_secs(8);
const MENU_WIDTH: f32 = 200.;
/// The gap `popup_frame` leaves between a popup and what it opens from.
const MENU_GAP: f32 = 4.;
/// The most room the menu's items and the picker take under the button,
/// with their frame.
const ITEMS_HEIGHT: f32 = 160.;
const PICKER_HEIGHT: f32 = 320.;

/// What the editor holds for the Inbox, and for no other Space.
pub(super) struct Captures {
    menu: Option<Menu>,
    /// Around the menu's items, which `Shift+F10` gives the keys, so the
    /// arrows reach the items.
    pub(super) keys: FocusHandle,
    /// Moves a capture, loading the target's document first when it isn't
    /// in memory. The Spaces page holds it, so a move that waits outlives
    /// this editor.
    moves: Entity<LoadQueue<MoveCapture>>,
    /// The editor's top left in the last frame, which the menu is placed
    /// from.
    origin: Point<Pixels>,
}

/// The open capture menu. It is pinned to the block whose button opened
/// it: from the click until it closes, the button, the tint, and the
/// action's target are that block's capture, whatever the pointer and the
/// focus do.
struct Menu {
    block: BlockId,
    /// The pinned button, from the editor's top left.
    anchor: Bounds<Pixels>,
    view: MenuView,
}

enum MenuView {
    Items,
    /// Where to move the capture.
    Spaces(Entity<Picker>),
}

#[derive(Clone, PartialEq)]
pub(super) enum Did {
    Moved(SpaceId),
    MadeTask(TaskId),
    /// Every line of the capture was tracked, so its first line's task is
    /// the one it left.
    KeptTask(TaskId),
    Deleted,
    /// Why the target's document couldn't load.
    Failed(SharedString),
    Skipped(SharedString),
}

/// Where the foot's link goes.
#[derive(Debug, PartialEq)]
enum Link {
    Open(SpaceId),
    Show(TaskId),
}

impl Did {
    /// The link beside what the foot says, when it leads somewhere. A Space
    /// in the Trash can't be opened, so a capture moved to one has none.
    fn link<P: Persist>(&self, library: &Library<P>) -> Option<Link> {
        match *self {
            Did::Moved(space) => library
                .space(space)
                .is_some_and(Space::is_active)
                .then_some(Link::Open(space)),
            Did::MadeTask(task) | Did::KeptTask(task) => Some(Link::Show(task)),
            Did::Deleted | Did::Failed(_) | Did::Skipped(_) => None,
        }
    }
}

/// A capture on its way to a Space, by any block of it.
pub struct MoveCapture {
    block: BlockId,
    to: SpaceId,
    /// The index the capture started at when it was sent, where the caret
    /// goes if it was in it.
    at: usize,
}

impl Queued for MoveCapture {
    fn replaces(&self, earlier: &Self) -> bool {
        self.block == earlier.block
    }

    /// The verb looks the capture up by its block each time, so a second
    /// call for a capture that has gone is refused.
    fn apply(&self, library: &mut AppLibrary, now: flumen_model::Timestamp) -> Applied {
        match library.move_capture(self.block, self.to, now) {
            Ok(()) => Applied::Done,
            Err(MoveError::NeedsDocument(space)) => Applied::Needs(space),
            Err(MoveError::Refused) => match self.why_refused(library) {
                Some(reason) => Applied::Failed(reason),
                None => Applied::Refused,
            },
        }
    }
}

impl MoveCapture {
    /// Why a capture that is still in the Inbox can't go to its Space.
    /// `None` when the capture has gone, which whatever took it has said.
    fn why_refused(&self, library: &AppLibrary) -> Option<SharedString> {
        library.shown(SpaceId::INBOX)?.index_of(self.block)?;
        match library.space(self.to) {
            None => Some(tr("the note is gone").into()),
            Some(space) if !space.is_active() => Some(tr("the note is in the Trash").into()),
            Some(_) => None,
        }
    }
}

impl Captures {
    pub(super) fn new(
        moves: Entity<LoadQueue<MoveCapture>>,
        cx: &mut Context<DocumentEditor>,
    ) -> Self {
        cx.subscribe(&moves, |editor, _, settled, cx| match settled {
            Settled::Done(moved) => editor.capture_done(Did::Moved(moved.to), moved.at, cx),
            Settled::Failed(reason) => editor.say(Did::Failed(reason.clone()), cx),
        })
        .detach();
        Captures {
            menu: None,
            keys: cx.focus_handle(),
            moves,
            origin: Point::default(),
        }
    }

    /// The block whose capture the open menu is pinned to.
    pub(super) fn pinned(&self) -> Option<BlockId> {
        self.menu.as_ref().map(|menu| menu.block)
    }
}

impl DocumentEditor {
    /// A press on a capture's button opens its menu, or closes it when it
    /// was the one open. The press that closes it is also a press outside
    /// the menu, which closes it first, so this reads what the frame drew.
    pub(super) fn press_capture_button(&mut self, control: &LineControl, cx: &mut Context<Self>) {
        let Some(captures) = &mut self.captures else {
            return;
        };
        captures.menu = (!control.pinned).then(|| Menu {
            block: control.id,
            anchor: Bounds::new(control.bounds.origin - captures.origin, control.bounds.size),
            view: MenuView::Items,
        });
        cx.notify();
    }

    /// Closes the capture menu or its picker. The keys go back to the
    /// editor when the picker has them, or nothing has since its field gave
    /// them up. Says whether one was open.
    pub fn close_capture_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self
            .captures
            .as_mut()
            .and_then(|captures| captures.menu.take())
        else {
            return false;
        };
        if let MenuView::Spaces(picker) = &menu.view
            && (picker.read(cx).is_focused(window, cx) || window.focused(cx).is_none())
        {
            window.focus(&self.focus, cx);
        }
        cx.notify();
        true
    }

    /// Called while a frame is drawn: keeps the menu under its button as
    /// the view moves, and closes it once that button is no longer shown,
    /// because its capture left the view or the document.
    pub(super) fn pin_capture_menu(
        &mut self,
        shown: &LineControls,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(captures) = &mut self.captures else {
            return;
        };
        captures.origin = origin;
        let Some(menu) = &mut captures.menu else {
            return;
        };
        let anchor = shown
            .controls
            .iter()
            .find(|control| control.pinned && control.kind == Control::Capture)
            .map(|control| Bounds::new(control.bounds.origin - origin, control.bounds.size));
        if anchor == Some(menu.anchor) {
            return;
        }
        if let Some(anchor) = anchor {
            menu.anchor = anchor;
        }
        // A notify during a frame is dropped, so the menu follows or
        // closes in the next one.
        let editor = cx.entity();
        window.on_next_frame(move |window, cx| {
            editor.update(cx, |editor, cx| match anchor {
                Some(_) => cx.notify(),
                None => {
                    editor.close_capture_menu(window, cx);
                }
            });
        });
    }

    /// The menu's block and the index its capture starts at, taking the
    /// menu down. `None` when no menu is open or its capture has gone.
    fn take_menu(&mut self, cx: &mut Context<Self>) -> Option<(BlockId, usize)> {
        let menu = self.captures.as_mut()?.menu.take()?;
        cx.notify();
        let document = self.document(cx);
        let run = document.capture_at(document.index_of(menu.block)?)?;
        Some((menu.block, run.start))
    }

    /// Move to a note: swaps the menu's items for the picker of where to.
    fn pick_move_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.captures.as_ref().and_then(Captures::pinned).is_none() {
            return;
        }
        let library = self.library.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                tr("Move to a note"),
                tr("No note matches."),
                ("picker-field", "picker-item"),
                move |query, cx| picker::move_rows(library.read(cx), query, cx),
                window,
                cx,
            )
        });
        cx.subscribe_in(&picker, window, |editor, _, picked: &Picked, window, cx| {
            if let PickKey::Space(to) = picked.key {
                editor.move_capture(to, window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&picker, window, |editor, _, _: &Dismissed, window, cx| {
            editor.close_capture_menu(window, cx);
        })
        .detach();
        if let Some(menu) = self.captures.as_mut().and_then(|c| c.menu.as_mut()) {
            menu.view = MenuView::Spaces(picker);
        }
        cx.notify();
    }

    fn move_capture(&mut self, to: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((block, at)) = self.take_menu(cx) else {
            return;
        };
        if let Some(captures) = &self.captures {
            captures.moves.update(cx, |moves, cx| {
                moves.call(MoveCapture { block, to, at }, cx)
            });
        }
    }

    fn capture_into_task(&mut self, cx: &mut Context<Self>) {
        let Some((block, at)) = self.take_menu(cx) else {
            return;
        };
        let now = Clock::now(cx);
        let did = self.library.update(cx, |library, cx| {
            cx.notify();
            library.capture_to_task(block, now)
        });
        let did = match did {
            Some(ToTask::Made(task)) => Did::MadeTask(task),
            Some(ToTask::Kept(task)) => Did::KeptTask(task),
            None => return,
        };
        self.capture_done(did, at, cx);
    }

    fn delete_capture(&mut self, cx: &mut Context<Self>) {
        let Some((block, at)) = self.take_menu(cx) else {
            return;
        };
        let now = Clock::now(cx);
        let deleted = self.library.update(cx, |library, cx| {
            cx.notify();
            library.delete_capture(block, now)
        });
        if deleted {
            self.capture_done(Did::Deleted, at, cx);
        }
    }

    /// A capture that started at block `at` has left the Inbox. The caret
    /// goes where it was if it was in it, and the foot says what happened.
    fn capture_done(&mut self, did: Did, at: usize, cx: &mut Context<Self>) {
        let document = self.document(cx);
        let gone = |point: Caret| document.index_of(point.block).is_none();
        if self
            .selection
            .is_some_and(|selection| gone(selection.head) || gone(selection.anchor))
        {
            let last = document.iter().len().saturating_sub(1);
            if let Some(block) = document.get(at.min(last)).map(Block::id) {
                self.selection = Some(Selection::caret(Caret { block, offset: 0 }));
                self.affinity = Affinity::Downstream;
                self.goal_x = None;
                self.marked = None;
                self.typing_marks = None;
            }
        }
        self.say(did, cx);
    }

    pub(super) fn say(&mut self, did: Did, cx: &mut Context<Self>) {
        self.status_token += 1;
        let token = self.status_token;
        self.status = Some((did, token));
        cx.notify();
        cx.spawn(async move |editor, cx| {
            cx.background_executor().timer(STATUS_FOR).await;
            let _ = editor.update(cx, |editor, cx| {
                if editor.status.as_ref().is_some_and(|(_, t)| *t == token) {
                    editor.status = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The pinned capture's blocks, which the frame tints.
    pub(super) fn pinned_capture(&self, cx: &App) -> Option<std::ops::Range<usize>> {
        let block = self.captures.as_ref()?.pinned()?;
        let document = self.document(cx);
        document.capture_at(document.index_of(block)?)
    }

    /// When the capture holding `block` was made, as the menu's first line
    /// says it. A block stored before blocks had a time says "Earlier".
    fn capture_time(&self, block: BlockId, cx: &App) -> String {
        match self.document(cx).block(block).and_then(Block::created_at) {
            None => tr("Earlier").into(),
            Some(at) => {
                let at = platform::local_time(at);
                dates::moment(at.day, at.hour, at.minute, Clock::today(cx))
            }
        }
    }

    pub(super) fn status_text(&self, cx: &App) -> String {
        let Some((did, _)) = &self.status else {
            return String::new();
        };
        match did {
            Did::Moved(space) => {
                let library = self.library.read(cx);
                match library.space(*space) {
                    Some(space) => trf!("Moved to {title}", title = display_title(space)),
                    None => tr("Moved to another note").into(),
                }
            }
            Did::MadeTask(_) => tr("Made a task").into(),
            Did::KeptTask(_) => tr("Kept its task").into(),
            Did::Deleted => tr("Deleted").into(),
            Did::Failed(reason) => {
                trf!("Nothing moved: {reason}", reason = reason)
            }
            Did::Skipped(said) => said.to_string(),
        }
    }

    /// The menu or the picker, under the pinned button, or over it where
    /// the window has no room below, so it never covers the button it is
    /// pinned to. A child of the editor's own element, as the ink toolbar
    /// is.
    pub(super) fn capture_menu(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let captures = self.captures.as_ref()?;
        let menu = captures.menu.as_ref()?;
        let (view_key, body, height) = match &menu.view {
            MenuView::Items => (
                0usize,
                self.capture_items(menu.block, theme, cx),
                ITEMS_HEIGHT,
            ),
            MenuView::Spaces(picker) => (1usize, picker.clone().into_any_element(), PICKER_HEIGHT),
        };
        let below = captures.origin.y + menu.anchor.bottom() + px(height);
        let fits = below <= window.viewport_size().height - self.foot_room();
        let (top, corner) = if fits {
            (menu.anchor.bottom(), Anchor::TopRight)
        } else {
            // The frame keeps its gap above itself, so a menu over the
            // button gets the same gap from here.
            (menu.anchor.top() - px(MENU_GAP * 2.), Anchor::BottomRight)
        };
        Some(
            div()
                .absolute()
                .left(menu.anchor.right())
                .top(top)
                .child(popup_frame_keyed(
                    ("capture-popup-enter", view_key),
                    body,
                    corner,
                    theme,
                    cx,
                    |editor, window, cx| {
                        editor.close_capture_menu(window, cx);
                    },
                ))
                .into_any_element(),
        )
    }

    fn capture_items(&self, block: BlockId, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hover = theme.hover;
        let item = |id: &'static str, label: &'static str| {
            keys::tab_stop(div().id(id), Role::MenuItem, label, theme)
                .relative()
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .hover(move |s| s.bg(hover))
                .child(probe(id, 0))
                .child(label)
        };
        div()
            .id("capture-menu")
            .role(Role::Menu)
            .aria_label(tr("Capture"))
            .when_some(self.captures.as_ref(), |items, captures| {
                items.track_focus(&captures.keys)
            })
            // The menu sits outside the editor's key context.
            .on_key_down(cx.listener(|editor, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    window.focus(&editor.focus, cx);
                    editor.close_capture_menu(window, cx);
                }
            }))
            .w(px(MENU_WIDTH))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(self.capture_time(block, cx)),
            )
            .child(div().h(px(1.)).my(px(4.)).bg(theme.border))
            .child(
                item("capture-move", tr("Move to a note\u{2026}"))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|editor, _, window, cx| editor.pick_move_target(window, cx)),
                    ),
            )
            .child(
                item("capture-task", tr("Make it a task")).on_click(cx.listener(
                    |editor, _, window, cx| {
                        window.focus(&editor.focus, cx);
                        editor.capture_into_task(cx)
                    },
                )),
            )
            .child(
                item("capture-delete", tr("Delete"))
                    .cursor_pointer()
                    .on_click(cx.listener(|editor, _, window, cx| {
                        window.focus(&editor.focus, cx);
                        editor.delete_capture(cx)
                    })),
            )
            .into_any_element()
    }

    /// What the last action did, at the editor's foot on the strip the page
    /// number is on, with a link to where a capture went.
    pub(super) fn foot_status(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Vim's mode leads the strip while Vim mode is on.
        // A screen reader hears the mode alone, not each key of a command.
        let vim = self.vim_label(cx).map(|label| {
            crate::ui::says(div().id("vim-mode"), self.vim.label())
                .flex_none()
                .font_family(crate::platform::MONO_FONT)
                .text_color(theme.muted)
                .child(label)
        });
        let Some((did, _)) = self.status.clone() else {
            return vim.map(|vim| {
                div()
                    .absolute()
                    .left(px(16.))
                    .bottom_0()
                    .h(super::element::STRIP_HEIGHT)
                    .flex()
                    .items_center()
                    .cursor_default()
                    .text_size(px(12.))
                    .child(vim)
                    .into_any_element()
            });
        };
        let link = |label: &'static str| {
            keys::tab_stop(div().id("capture-status-link"), Role::Link, label, theme)
                .relative()
                .flex_none()
                .text_color(theme.accent)
                .hover(|s| s.underline())
                .child(probe("capture-status-link", 0))
                .child(label)
        };
        let link = did.link(self.library.read(cx)).map(|to| match to {
            Link::Open(space) => {
                link(tr("Open"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        let now = Clock::now(cx);
                        editor.library.update(cx, |library, cx| {
                            library.open_space(space, now);
                            cx.notify();
                        });
                    }))
            }
            Link::Show(task) => link(tr("Show"))
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    window.dispatch_action(ShowTask(task).boxed_clone(), cx)
                }),
        });
        Some(
            div()
                .absolute()
                .left(px(16.))
                .bottom_0()
                .h(super::element::STRIP_HEIGHT)
                .max_w(self.foot_width(cx))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_default()
                .text_size(px(12.))
                .text_color(theme.muted)
                .children(vim)
                .child(div().min_w_0().truncate().child(self.status_text(cx)))
                .children(link)
                .into_any_element(),
        )
    }

    /// The Inbox's captures, the buttons shown, the menu, and the foot,
    /// for `--report-focus`.
    pub(super) fn observe_captures(&self, shown: &LineControls, cx: &mut App) {
        let Some(captures) = &self.captures else {
            return;
        };
        if !cx.has_global::<FocusReport>() {
            return;
        }
        let document = self.document(cx);
        let mut lines = vec![];
        let mut ix = 0;
        while let Some(block) = document.get(ix) {
            let Some(run) = document.capture_at(ix) else {
                ix += 1;
                continue;
            };
            lines.push(CaptureLine {
                blocks: run.clone(),
                at: block.created_at().map(|at| at.as_millis()),
                text: block.text().to_owned(),
            });
            ix = run.end;
        }
        let menu = captures.menu.as_ref().and_then(|menu| {
            Some((
                document.index_of(menu.block)?,
                self.capture_time(menu.block, cx),
                matches!(menu.view, MenuView::Spaces(_)),
            ))
        });
        let (picks, more) = match captures.menu.as_ref().map(|menu| &menu.view) {
            Some(MenuView::Spaces(picker)) => {
                let listed = picker.read(cx).listed(cx);
                let picks = listed.rows.into_iter();
                (
                    picks
                        .map(|row| (row.title.to_string(), row.detail.unwrap_or_default()))
                        .collect(),
                    listed.more,
                )
            }
            _ => (vec![], 0),
        };
        let snapshot = InboxSnapshot {
            captures: lines,
            buttons: shown
                .controls
                .iter()
                .filter(|control| control.kind == Control::Capture)
                .map(|control| control.block)
                .collect(),
            menu,
            picks,
            more,
            status: self.status_text(cx),
        };
        FocusReport::observe_inbox(cx, snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{Change, Layout, Snapshot, Timestamp};

    #[test]
    fn the_foot_has_no_open_link_to_a_space_in_the_trash() {
        let now = Timestamp::from_millis(1_000);
        let mut library = Library::open(Snapshot::default(), Vec::<Vec<Change>>::new(), now);
        let [plan, sketch] =
            [Layout::Pages, Layout::Canvas].map(|layout| library.create_space(layout, now));
        let task = library.add_task("call the bank", None, now).unwrap();

        assert_eq!(Did::Moved(plan).link(&library), Some(Link::Open(plan)));
        assert_eq!(Did::Moved(sketch).link(&library), Some(Link::Open(sketch)));

        library.trash_space(sketch, now);

        assert_eq!(
            Did::Moved(sketch).link(&library),
            None,
            "the Space the capture went to is in the Trash, where Open would do nothing"
        );
        assert_eq!(Did::Moved(plan).link(&library), Some(Link::Open(plan)));
        assert_eq!(Did::MadeTask(task).link(&library), Some(Link::Show(task)));
        assert_eq!(Did::KeptTask(task).link(&library), Some(Link::Show(task)));
        assert_eq!(Did::Deleted.link(&library), None);
        assert_eq!(
            Did::Failed("the note is in the Trash".into()).link(&library),
            None
        );
    }
}
