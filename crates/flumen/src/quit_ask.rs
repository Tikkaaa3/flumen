//! Quitting while saves fail asks first. The changes since the first failed
//! save are only in memory then, so a quit would lose them; the person
//! chooses between keeping Flumen open, still trying, and quitting anyway.
//! A quit while saves seem fine saves once more first, so a save that
//! first fails at the quit asks too, and so does one that doesn't finish
//! in time: nobody knows then whether it reached the file. That save is
//! tried again at the next quit, so a slow save that has since finished
//! lets it go. Restoring a backup asks the same way,
//! and a Windows shutdown, restart or sign-out waits for the same answer,
//! as a Mac's does, and Quit in its Dock (`platform::guard_session_end`).

use std::rc::Rc;

use gpui::{
    App, Global, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement,
    Styled, div, prelude::FluentBuilder, px,
};

use crate::i18n::tr;
use crate::keys;
use crate::platform::{self, Hwnd};
use crate::replay::probe;
use crate::theme::Theme;

/// How the person asked to quit, so the answer can finish the same way.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuitWay {
    /// The main window's close button, when closing quits the app.
    Close(Hwnd),
    /// The tray's Quit, the companion icon's, or a Windows session end.
    Quit,
    /// Restoring a backup, which restarts Flumen.
    Restore,
}

/// The last save before a quit: it saves what the windows hold and waits
/// for the file, and says whether that failed or didn't finish in time.
type LastSave = Rc<dyn Fn(&mut App) -> bool>;

/// What a Restore answer goes on with.
type GoOn = Box<dyn FnOnce(&mut App)>;

/// What a quit does next.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Go,
    Ask,
    SaveFirst,
}

#[derive(Default)]
struct QuitGuard {
    /// Saves are failing or have stopped.
    failing: bool,
    /// The question is showing, for this way of quitting.
    asking: Option<QuitWay>,
    /// The person chose to close and lose changes: the close that answer
    /// sends goes through once.
    confirmed: bool,
    last_save: Option<LastSave>,
    restore: Option<GoOn>,
}

impl Global for QuitGuard {}

impl QuitGuard {
    /// What this quit does next; it starts asking if saves are failing.
    fn ask(&mut self, way: QuitWay) -> Step {
        if std::mem::take(&mut self.confirmed) {
            Step::Go
        } else if self.failing {
            self.asking = Some(way);
            Step::Ask
        } else if self.last_save.is_some() {
            Step::SaveFirst
        } else {
            Step::Go
        }
    }

    /// The last save before the quit failed or didn't finish: ask. Saves
    /// are not marked failing for it, since a save that was only slow
    /// sends no event when it finishes; the next quit saves first again.
    fn save_failed(&mut self, way: QuitWay) {
        self.asking = Some(way);
    }

    fn set_failing(&mut self, failing: bool) {
        self.failing = failing;
        if !failing {
            // Saving again: nothing would be lost, so nothing to ask, and
            // an earlier answer no longer holds.
            self.asking = None;
            self.confirmed = false;
            self.restore = None;
        }
    }

    /// The way to finish quitting, when the answer is to quit.
    fn answer(&mut self, quit: bool) -> Option<QuitWay> {
        let way = self.asking.take();
        // Only a close comes back through the close steps, which must let
        // it pass then.
        self.confirmed = quit && matches!(way, Some(QuitWay::Close(_)));
        if !quit {
            self.restore = None;
        }
        way.filter(|_| quit)
    }
}

/// Sets the last save that runs before a quit while saves seem fine.
pub fn set_last_save(save: impl Fn(&mut App) -> bool + 'static, cx: &mut App) {
    cx.default_global::<QuitGuard>().last_save = Some(Rc::new(save));
}

/// Called as the save health changes.
pub fn set_failing(failing: bool, cx: &mut App) {
    cx.default_global::<QuitGuard>().set_failing(failing);
    platform::set_saves_failing(failing);
    cx.refresh_windows();
}

/// Called when a close that was let through hid the window instead of
/// quitting: the next quit asks again.
pub fn close_hid(cx: &mut App) {
    cx.default_global::<QuitGuard>().confirmed = false;
}

/// Whether a quit must wait: when saves are failing, or the last save
/// fails now, this shows the question and returns true, and the caller
/// doesn't quit yet.
pub fn asks(way: QuitWay, cx: &mut App) -> bool {
    let asks = match cx.default_global::<QuitGuard>().ask(way) {
        Step::Go => false,
        Step::Ask => true,
        Step::SaveFirst => {
            let failed = last_save_fails(cx);
            if failed {
                cx.global_mut::<QuitGuard>().save_failed(way);
            }
            failed
        }
    };
    if asks {
        shown(way, cx);
    }
    asks
}

/// Runs the last save now, as a quit while saves seem fine does: true when
/// it failed or didn't finish in time. False when no save is set.
pub fn last_save_fails(cx: &mut App) -> bool {
    let save = cx.default_global::<QuitGuard>().last_save.clone();
    save.is_some_and(|save| save(cx))
}

/// Shows the question for `way` without saving first, for a quit that
/// already knows its save failed, such as a session end Windows was told
/// to wait for.
pub fn show_ask(way: QuitWay, cx: &mut App) {
    cx.default_global::<QuitGuard>().save_failed(way);
    shown(way, cx);
}

/// Shows the Restore question, as [`show_ask`]; `go` restores when the
/// answer is to go on.
pub fn show_restore_ask(go: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    show_ask(QuitWay::Restore, cx);
    cx.global_mut::<QuitGuard>().restore = Some(Box::new(go));
}

fn shown(way: QuitWay, cx: &mut App) {
    if crate::replay::probing(cx) {
        println!("quit-ask way={}", way_name(way));
    }
    cx.refresh_windows();
}

/// Whether a restore must wait, as [`asks`]; `go` restores when the
/// answer is to go on.
pub fn asks_restore(go: impl FnOnce(&mut App) + 'static, cx: &mut App) -> bool {
    let asks = asks(QuitWay::Restore, cx);
    if asks {
        cx.global_mut::<QuitGuard>().restore = Some(Box::new(go));
    }
    asks
}

fn way_name(way: QuitWay) -> &'static str {
    match way {
        QuitWay::Close(_) => "close",
        QuitWay::Quit => "quit",
        QuitWay::Restore => "restore",
    }
}

fn answer(quit: bool, cx: &mut App) {
    let guard = cx.default_global::<QuitGuard>();
    let asked = guard.asking;
    let way = guard.answer(quit);
    let restore = guard.restore.take();
    if crate::replay::probing(cx)
        && let Some(asked) = asked
    {
        println!("quit-answer way={} quit={quit}", way_name(asked));
    }
    cx.refresh_windows();
    match way {
        // Closing again runs the window's own close steps, which now pass.
        Some(QuitWay::Close(hwnd)) => {
            if !platform::request_close(hwnd) {
                cx.quit();
            }
        }
        Some(QuitWay::Quit) => cx.quit(),
        Some(QuitWay::Restore) => {
            if let Some(go) = restore {
                go(cx);
            }
        }
        None => {}
    }
}

/// The question, over the page while it waits for an answer.
pub fn ask_bar(theme: &Theme, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let way = cx.try_global::<QuitGuard>()?.asking?;
    let (text, go) = match way {
        QuitWay::Restore => (
            tr("Flumen can’t save right now, so restoring loses the changes it hasn’t saved."),
            tr("Restore and lose changes"),
        ),
        QuitWay::Close(_) | QuitWay::Quit => (
            tr("Flumen can’t save right now, so quitting loses the changes it hasn’t saved."),
            tr("Quit and lose changes"),
        ),
    };
    let button = |id: &'static str, label: &'static str, quit: bool, theme: &Theme| {
        let hover = theme.hover;
        let accent = theme.accent;
        keys::tab_stop(div().id(id), Role::Button, label, theme)
            .relative()
            .px(px(10.))
            .py(px(2.))
            .rounded(px(4.))
            .border_1()
            .border_color(if quit { theme.border } else { theme.accent })
            .when(!quit, move |b| b.text_color(accent))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .on_click(move |_, _, cx| answer(quit, cx))
            .child(label)
            .child(probe(id, 0))
    };
    Some(
        // It takes the keys as it asks, so a screen reader reads it out.
        keys::hold(div(), "quit-ask", true, cx)
            .id("quit-ask")
            .role(Role::AlertDialog)
            .on_key_down(|event, _, cx| {
                if keys::is_escape(event) {
                    cx.stop_propagation();
                    answer(false, cx);
                }
            })
            .aria_label(text)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(6.))
            .bg(theme.chrome)
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(13.))
            .child(div().flex_1().child(text))
            .child(probe("quit-ask", 0))
            .child(button("quit-ask-keep", tr("Keep trying"), false, theme))
            .child(button("quit-ask-quit", go, true, theme)),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn hwnd() -> QuitWay {
        QuitWay::Close(Hwnd::fake(1))
    }

    #[test]
    fn a_quit_while_saves_fail_waits_for_an_answer() {
        let mut guard = QuitGuard::default();
        // Saving fine: quits at once.
        assert_eq!(guard.ask(QuitWay::Quit), Step::Go);

        guard.set_failing(true);
        assert_eq!(guard.ask(hwnd()), Step::Ask);
        // Keep trying: nothing quits, and the next quit asks again.
        assert_eq!(guard.answer(false), None);
        assert!(guard.asking.is_none());
        assert_eq!(guard.ask(hwnd()), Step::Ask);
        // Quit and lose changes: closes the way it was asked, and that
        // close's pass through the close steps no longer asks.
        assert_eq!(guard.answer(true), Some(hwnd()));
        assert_eq!(guard.ask(hwnd()), Step::Go);
        // Once only: the next close asks again.
        assert_eq!(guard.ask(hwnd()), Step::Ask);
    }

    #[test]
    fn saves_recovering_drop_the_question() {
        let mut guard = QuitGuard::default();
        guard.set_failing(true);
        assert_eq!(guard.ask(QuitWay::Quit), Step::Ask);
        guard.set_failing(false);
        assert!(guard.asking.is_none());
        assert_eq!(guard.ask(QuitWay::Quit), Step::Go);
    }

    #[test]
    fn an_answer_to_quit_holds_for_one_close_only() {
        let mut guard = QuitGuard::default();
        guard.set_failing(true);
        assert_eq!(guard.ask(hwnd()), Step::Ask);
        assert_eq!(guard.answer(true), Some(hwnd()));
        // The close hid the window instead of quitting; a later quit, by
        // the tray or the close button, asks again.
        guard.confirmed = false;
        assert_eq!(guard.ask(QuitWay::Quit), Step::Ask);
        assert_eq!(guard.answer(true), Some(QuitWay::Quit));
        assert_eq!(guard.ask(QuitWay::Quit), Step::Ask);
        // An answer, then saves recover and fail again: asks again.
        assert_eq!(guard.answer(true), Some(QuitWay::Quit));
        assert_eq!(guard.ask(hwnd()), Step::Ask);
        assert_eq!(guard.answer(true), Some(hwnd()));
        guard.set_failing(false);
        guard.set_failing(true);
        assert_eq!(guard.ask(hwnd()), Step::Ask);
        // A Restore answer is never kept for a later quit.
        assert_eq!(guard.answer(false), None);
        assert_eq!(guard.ask(QuitWay::Restore), Step::Ask);
        assert_eq!(guard.answer(true), Some(QuitWay::Restore));
        assert_eq!(guard.ask(QuitWay::Quit), Step::Ask);
    }

    #[test]
    fn a_quit_while_saves_seem_fine_saves_first() {
        let mut guard = QuitGuard {
            last_save: Some(Rc::new(|_| false)),
            ..QuitGuard::default()
        };
        assert_eq!(guard.ask(QuitWay::Quit), Step::SaveFirst);
        // That save failed or timed out: the bar asks.
        guard.save_failed(QuitWay::Quit);
        assert_eq!(guard.asking, Some(QuitWay::Quit));
        assert_eq!(guard.answer(false), None);
        // A timed-out save sends no event when it finishes, so nothing
        // marks saves failing: the next quit saves first again, and goes
        // if that save works now.
        assert!(!guard.failing);
        assert_eq!(guard.ask(QuitWay::Restore), Step::SaveFirst);
        // A yes after a failed last save holds for that close only.
        assert_eq!(guard.ask(hwnd()), Step::SaveFirst);
        guard.save_failed(hwnd());
        assert_eq!(guard.answer(true), Some(hwnd()));
        assert_eq!(guard.ask(hwnd()), Step::Go);
        assert_eq!(guard.ask(hwnd()), Step::SaveFirst);
    }

    #[test]
    fn keep_trying_on_a_restore_drops_it_and_a_later_yes_restores_once() {
        let ran = Rc::new(Cell::new(0));
        let mut guard = QuitGuard::default();
        guard.set_failing(true);
        assert_eq!(guard.ask(QuitWay::Restore), Step::Ask);
        let counted = ran.clone();
        guard.restore = Some(Box::new(move |_| counted.set(counted.get() + 1)));
        // Keep trying: the restore waiting on the answer is dropped, so a
        // later Quit and lose changes can't start it.
        assert_eq!(guard.answer(false), None);
        assert!(guard.restore.is_none());
        assert_eq!(guard.ask(QuitWay::Quit), Step::Ask);
        assert_eq!(guard.answer(true), Some(QuitWay::Quit));
        assert_eq!(ran.get(), 0, "no restore ran");
    }
}
