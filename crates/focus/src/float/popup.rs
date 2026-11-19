//! The companion's popup: Quick Capture, and the compact timer. It opens
//! fresh each time and closes on `Enter`, `Esc`, or a click elsewhere,
//! keeping what was typed.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Role, SharedString,
    Window, div, prelude::*, px,
};

use super::{Dismiss, FloatEvent, FloatSender, PopupView};
use crate::capture;
use crate::clock::Clock;
use crate::focus_page::{Verb, primary, secondary, timer_controls};
use crate::keys;
use crate::platform::PhysRect;
use crate::replay::{self, probe};
use crate::report::{FloatFace, FloatReport};
use crate::shell::{AppLibrary, stop_navigation};
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;
use crate::ticker::{Face, FaceState, Ring, Ticker, state_key};

/// The popup's size in logical pixels, the same for both views, so the
/// window never resizes. Multiples of 4, so it is a whole number of
/// physical pixels at 125%, 150%, and 175%.
const WIDTH: f32 = 320.;
const HEIGHT: f32 = 176.;
/// Between the popup and the icon, in logical pixels.
const GAP: f32 = 8.;
/// Two rows of the field fit the fixed height with the hint below them; a
/// longer capture scrolls.
const FIELD_ROWS: usize = 2;

fn physical(logical: f32, dpi: u32) -> i32 {
    (logical * dpi as f32 / 96.).round() as i32
}

/// Where the popup opens on a monitor at `dpi` with the work area `work`:
/// beside the icon, on the side with more room, level with it, and moved
/// inside the work area at any edge; or in the middle of the work area when
/// there is no icon to open beside.
pub fn place(icon: Option<PhysRect>, work: PhysRect, dpi: u32) -> PhysRect {
    let (w, h) = (physical(WIDTH, dpi), physical(HEIGHT, dpi));
    let (x, y) = match icon {
        Some(icon) => {
            let gap = physical(GAP, dpi);
            let right_half = icon.x + icon.w / 2 >= work.x + work.w / 2;
            let x = if right_half {
                icon.x - gap - w
            } else {
                icon.x + icon.w + gap
            };
            (x, icon.y + icon.h / 2 - h / 2)
        }
        None => (work.x + (work.w - w) / 2, work.y + (work.h - h) / 2),
    };
    PhysRect {
        x: x.min(work.x + work.w - w).max(work.x),
        y: y.min(work.y + work.h - h).max(work.y),
        w,
        h,
    }
}

/// Closes the popup the way given, at once: a capture is kept before
/// the key that asked for it has finished.
pub type Dismisser = Rc<dyn Fn(Dismiss, &mut App)>;

pub struct Popup {
    library: Entity<AppLibrary>,
    events: FloatSender,
    dismiss: Dismisser,
    /// Shared with the controller, which reports it.
    view: Rc<Cell<PopupView>>,
    field: Entity<TextField>,
    focus: FocusHandle,
    /// Whether the window has been active. Losing the activation closes it
    /// only after it had it, so a popup that was never given the
    /// foreground stays open.
    was_active: bool,
}

impl Popup {
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: Entity<Ticker>,
        events: FloatSender,
        dismiss: Dismisser,
        view: Rc<Cell<PopupView>>,
        window: &mut Window,
        cx: &mut Context<Popup>,
    ) -> Popup {
        replay::register(replay::Target::Popup, window, cx);
        cx.on_release(|_, cx| replay::forget(replay::Target::Popup, cx))
            .detach();
        // Only the controller closes the popup, after it has kept the text.
        window.on_window_should_close(cx, |_, _| false);
        let field = cx.new(|cx| {
            TextField::new("Write something\u{2026}", cx)
                .named("Capture")
                .multiline(FIELD_ROWS)
        });
        // Every Enter saves what was typed as a scratch note and leaves the
        // popup open for the next thought. `Shift+Enter` breaks the line.
        cx.subscribe_in(
            &field,
            window,
            |popup: &mut Popup, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                capture::keep(&text, &popup.library, cx);
                field.update(cx, |field, cx| field.set_text("", cx));
                // Enter let go of the keys; the next thought types here.
                window.focus(&field.focus_handle(cx), cx);
            },
        )
        .detach();
        let escape = dismiss.clone();
        cx.subscribe(&field, move |_, _, _: &Cancelled, cx| {
            escape(Dismiss::Escape, cx)
        })
        .detach();
        cx.observe_window_activation(window, |popup, window, cx| {
            if window.is_window_active() {
                popup.was_active = true;
            } else if popup.was_active {
                (popup.dismiss)(Dismiss::Away, cx);
            }
        })
        .detach();
        // A button that had the keys gave way to another, as Pause does to
        // Start break, so the view takes them back and Esc still closes.
        cx.on_focus_lost(window, |popup: &mut Popup, window, cx| {
            popup.show(popup.view.get(), window, cx)
        })
        .detach();
        cx.observe(&ticker, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let mut popup = Popup {
            library,
            events,
            dismiss,
            view,
            field,
            focus: cx.focus_handle(),
            was_active: false,
        };
        popup.show(PopupView::Capture, window, cx);
        popup
    }

    /// Switches to `view`. The capture view puts the caret in the field.
    pub fn show(&mut self, view: PopupView, window: &mut Window, cx: &mut Context<Popup>) {
        self.view.set(view);
        let focus = match view {
            PopupView::Capture => self.field.focus_handle(cx),
            PopupView::Timer => self.focus.clone(),
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn text(&self, cx: &gpui::App) -> String {
        self.field.read(cx).text().to_owned()
    }

    fn tab(
        &self,
        id: &'static str,
        label: &'static str,
        view: PopupView,
        theme: &Theme,
        cx: &mut Context<Popup>,
    ) -> AnyElement {
        let selected = self.view.get() == view;
        let hover = theme.hover;
        keys::tab_stop(div().id(id), Role::Tab, label, theme)
            .aria_selected(selected)
            .relative()
            .px(px(12.))
            .py(px(3.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(selected, |tab| {
                tab.bg(theme.surface).border_color(theme.border)
            })
            .when(!selected, |tab| {
                tab.text_color(theme.muted).hover(move |s| s.bg(hover))
            })
            .child(probe(id, 0))
            .child(label)
            .on_click(cx.listener(move |popup, _, window, cx| popup.show(view, window, cx)))
            .into_any_element()
    }

    fn capture_view(&self, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(6.))
            .child(
                div()
                    .relative()
                    .child(self.field.clone())
                    .child(probe("float-field", 0)),
            )
            .child(
                div()
                    .relative()
                    .child(probe("float-hint", 0))
                    .px(px(2.))
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child("Enter or Esc saves to Inbox \u{b7} Shift+Enter for a new line"),
            )
            .into_any_element()
    }

    fn timer_view(&self, face: &Face, theme: &Theme, cx: &mut Context<Popup>) -> AnyElement {
        let buttons: Vec<AnyElement> = timer_controls(face)
            .iter()
            .filter(|control| control.verb != Verb::Reset)
            .map(|control| {
                let verb = control.verb;
                let id = match verb {
                    Verb::Start => "float-start",
                    Verb::Pause => "float-pause",
                    Verb::Resume => "float-resume",
                    Verb::StartNext => "float-next",
                    Verb::Stop | Verb::Reset => "float-stop",
                };
                let button = if control.primary {
                    primary(id, control.label, theme)
                } else {
                    secondary(id, control.label, theme)
                };
                button
                    .on_click(cx.listener(move |popup, _, _, cx| verb.run(&popup.library, cx)))
                    .into_any_element()
            })
            .collect();
        let status: SharedString = match face.state {
            FaceState::Idle => "Ready".into(),
            FaceState::Running => "Running".into(),
            FaceState::Paused => "Paused".into(),
            FaceState::Waiting => "Waiting".into(),
            FaceState::Finished => "Time's up".into(),
        };
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(4.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(40.))
                            .line_height(px(48.))
                            .font_weight(gpui::FontWeight::LIGHT)
                            .child(face.time()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(if face.state == FaceState::Waiting {
                                theme.accent
                            } else {
                                theme.muted
                            })
                            .child(status),
                    ),
            )
            .child(div().flex().flex_col().gap(px(6.)).children(buttons))
            .into_any_element()
    }
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let view = self.view.get();
        let body = match view {
            PopupView::Capture => self.capture_view(&theme),
            PopupView::Timer => {
                let library = self.library.read(cx);
                let face = Face::of_library(library, Clock::now(cx));
                FloatReport::observe_face(
                    cx,
                    FloatFace {
                        place: "popup",
                        state: state_key(face.state),
                        shown: face.time(),
                        ring: Ring::Off,
                    },
                );
                self.timer_view(&face, &theme, cx)
            }
        };
        let field_focused = self.field.focus_handle(cx).is_focused(window);
        let dismiss = self.dismiss.clone();
        let hover = theme.hover;
        // In the capture view the field keeps the keyboard. A root that
        // tracked focus there would take it on any press beside the field.
        keys::walk(stop_navigation(div()))
            .id("float-popup")
            .role(Role::Dialog)
            .aria_label("Focus companion")
            .when(view == PopupView::Timer, |root| {
                // A press on a timer button leaves the keys with the root, as
                // before the buttons took them, so Escape still closes once
                // the button gives way to another.
                root.track_focus(&self.focus)
                    .capture_any_mouse_down(cx.listener(|popup, _, window, cx| {
                        window.prevent_default();
                        window.focus(&popup.focus, cx);
                    }))
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                // In the field, its own Escape closes the popup.
                if event.keystroke.key == "escape" && !field_focused {
                    dismiss(Dismiss::Escape, cx);
                }
            })
            .size_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_color(theme.text)
            .text_size(px(13.))
            .child(replay::frame_start())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("float-tabs")
                            .role(Role::TabList)
                            .aria_label("Views")
                            .flex()
                            .gap(px(2.))
                            .p(px(2.))
                            .rounded(px(8.))
                            .bg(theme.chrome)
                            .border_1()
                            .border_color(theme.border)
                            .child(self.tab(
                                "float-tab-capture",
                                "Capture",
                                PopupView::Capture,
                                &theme,
                                cx,
                            ))
                            .child(self.tab(
                                "float-tab-timer",
                                "Timer",
                                PopupView::Timer,
                                &theme,
                                cx,
                            )),
                    )
                    .child(
                        keys::tab_stop(div().id("float-open"), Role::Link, "Open Focus", &theme)
                            .relative()
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .text_color(theme.accent)
                            .hover(move |s| s.bg(hover))
                            .child(probe("float-open", 0))
                            .child("Open Focus")
                            .on_click(cx.listener(|popup, _, _, _| {
                                popup.events.send(FloatEvent::OpenMain)
                            })),
                    ),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> PhysRect {
        PhysRect { x, y, w, h }
    }

    fn overlaps(a: PhysRect, b: PhysRect) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    #[test]
    fn beside_the_icon_at_every_edge_of_both_reference_displays() {
        // The primary at 100% with a 48 px taskbar, and a 125% display to
        // its left with a 60 px one.
        let displays = [
            (rect(0, 0, 1920, 1032), 96, 56),
            (rect(-1920, 0, 1920, 1020), 120, 70),
        ];
        for (work, dpi, side) in displays {
            let (w, h) = (physical(WIDTH, dpi), physical(HEIGHT, dpi));
            let gap = physical(GAP, dpi);
            let mid_y = work.y + (work.h - side) / 2;
            let right = work.x + work.w - side - 15;
            let left = work.x + 15;
            let mid_x = work.x + work.w / 2 + 40;
            // (icon, the popup's expected left, and its expected top)
            let cases = [
                (
                    rect(right, mid_y, side, side),
                    right - gap - w,
                    mid_y + side / 2 - h / 2,
                ),
                (
                    rect(left, mid_y, side, side),
                    left + side + gap,
                    mid_y + side / 2 - h / 2,
                ),
                (rect(mid_x, work.y, side, side), mid_x - gap - w, work.y),
                (
                    rect(mid_x, work.y + work.h - side, side, side),
                    mid_x - gap - w,
                    work.y + work.h - h,
                ),
                (rect(right, work.y, side, side), right - gap - w, work.y),
                (
                    rect(left, work.y + work.h - side, side, side),
                    left + side + gap,
                    work.y + work.h - h,
                ),
            ];
            for (icon, x, y) in cases {
                let popup = place(Some(icon), work, dpi);
                assert_eq!(popup, rect(x, y, w, h), "icon {icon:?} at dpi {dpi}");
                assert!(
                    work.contains(popup),
                    "inside the work area: {popup:?} at dpi {dpi}"
                );
                assert!(
                    !overlaps(popup, icon),
                    "beside the icon: {popup:?} at dpi {dpi}"
                );
            }
        }
    }

    #[test]
    fn the_size_is_the_logical_size_at_the_monitor_scale() {
        assert_eq!(
            place(None, rect(0, 0, 1920, 1032), 96),
            rect(800, 428, 320, 176)
        );
        assert_eq!(
            place(None, rect(-1920, 0, 1920, 1020), 120),
            rect(-1160, 400, 400, 220)
        );
    }

    #[test]
    fn an_icon_too_close_to_an_edge_still_leaves_the_popup_inside() {
        let work = rect(0, 0, 1920, 1032);
        let popup = place(Some(rect(1900, 1020, 56, 56)), work, 96);
        assert!(work.contains(popup), "{popup:?}");
    }
}
