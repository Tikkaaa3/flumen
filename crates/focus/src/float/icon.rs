//! The companion's icon: a small round window that stays on top and never
//! takes the foreground. A click opens the popup, a press that moves drags
//! the window, and while a timer runs a thin ring shows how far it has gone.

use std::f32::consts::TAU;

use focus_model::{Phase, State};
use gpui::{
    Context, Entity, FocusHandle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder,
    Pixels, Point, Role, Window, canvas, div, point, prelude::*, px,
};

use super::{FloatEvent, FloatSender};
use crate::clock::Clock;
use crate::platform::{self, CAPTION_FONT, GLYPH_PEN, Hwnd};
use crate::replay;
use crate::report::{FloatFace, FloatReport};
use crate::shell::{AppLibrary, stop_navigation};
use crate::theme::Theme;
use crate::ticker::{self, Face, Ring, Ticker};

const DISC: f32 = 44.;
/// The ring sits between the disc and the window's edge.
const RING_RADIUS: f32 = 25.;
const RING_WIDTH: f32 = 2.;
/// How far a press moves, in logical pixels, before it is a drag.
const DRAG_AFTER: f32 = 4.;

pub struct IconView {
    library: Entity<AppLibrary>,
    events: FloatSender,
    hwnd: Hwnd,
    /// Where the left button went down on the disc, until it comes up or
    /// the press becomes a drag. A drag clears it, because GPUI gets no
    /// mouse-up after the system's move loop.
    press: Option<Point<Pixels>>,
    /// The timer state last drawn, so a library change that leaves the
    /// timer alone does not redraw the icon.
    drawn: State,
    /// Held from the start, so a key that reaches the icon reaches its
    /// root, not only the app's own handlers.
    focus: FocusHandle,
}

impl IconView {
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: &Entity<Ticker>,
        events: FloatSender,
        window: &mut Window,
        cx: &mut Context<IconView>,
    ) -> IconView {
        replay::register(replay::Target::Icon, window, cx);
        cx.on_release(|_, cx| replay::forget(replay::Target::Icon, cx))
            .detach();
        // Only the controller closes the icon. A `WM_CLOSE` from outside,
        // as `taskkill` sends every window, would leave it holding a
        // window that is gone.
        window.on_window_should_close(cx, |_, _| false);
        cx.observe(ticker, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |icon, library, cx| {
            let state = library.read(cx).timer().state();
            if state != icon.drawn {
                icon.drawn = state;
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        IconView {
            focus,
            drawn: library.read(cx).timer().state(),
            library,
            events,
            hwnd: Hwnd::of(window),
            press: None,
        }
    }

    fn moved(&mut self, event: &MouseMoveEvent) {
        let Some(from) = self.press else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return;
        }
        let (dx, dy) = (event.position.x - from.x, event.position.y - from.y);
        if dx.abs() > px(DRAG_AFTER) || dy.abs() > px(DRAG_AFTER) {
            self.press = None;
            platform::start_drag(self.hwnd);
        }
    }

    fn released(&mut self) {
        if self.press.take().is_some() {
            self.events.send(FloatEvent::IconClicked);
        }
    }
}

impl Render for IconView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let now = Clock::now(cx);
        let library = self.library.read(cx);
        let timer = library.timer();
        let ring = ticker::ring(timer, now);
        let face = Face::of(timer, library.prefs(), now);
        let color = match face.phase {
            Some(Phase::ShortBreak | Phase::LongBreak) => theme.muted,
            Some(Phase::Focus) | None => theme.accent,
        };
        FloatReport::observe_face(
            cx,
            FloatFace {
                place: "icon",
                state: ticker::state_key(face.state),
                shown: face.time(),
                ring,
            },
        );
        stop_navigation(div())
            .id("float-icon-root")
            .role(Role::Button)
            .aria_label("Focus companion")
            .aria_description(face.title())
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_move(cx.listener(|icon, event, _, _| icon.moved(event)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|icon, _, _, _| icon.released()),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|icon, _, _, _| icon.press = None),
            )
            .child(replay::frame_start())
            .child(ring_of(ring, color))
            .child(
                div()
                    .id("float-icon")
                    .relative()
                    .child(replay::probe("float-icon", 0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(DISC))
                    .rounded_full()
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.muted)
                    .font_family(CAPTION_FONT)
                    .text_size(px(16.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|icon, event: &MouseDownEvent, _, _| {
                            icon.press = Some(event.position)
                        }),
                    )
                    .child(GLYPH_PEN),
            )
    }
}

/// The ring from the top, clockwise, as far as `ring` goes. GPUI paints the
/// path at the window's scale, so it stays sharp at 125%.
fn ring_of(ring: Ring, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let part = match ring {
                Ring::Off => return,
                Ring::Whole => 1.,
                Ring::Part(part) => part,
            };
            if part <= 0. {
                return;
            }
            let (c, r) = (bounds.center(), px(RING_RADIUS));
            let at = |turn: f32| {
                let angle = TAU * turn;
                point(c.x + r * angle.sin(), c.y - r * angle.cos())
            };
            let radii = point(r, r);
            let mut path = PathBuilder::stroke(px(RING_WIDTH));
            path.move_to(at(0.));
            if part >= 1. {
                path.arc_to(radii, px(0.), false, true, at(0.5));
                path.arc_to(radii, px(0.), false, true, at(0.));
                path.close();
            } else {
                path.arc_to(radii, px(0.), part > 0.5, true, at(part));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
