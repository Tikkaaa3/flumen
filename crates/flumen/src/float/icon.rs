//! The companion's disc: a small round window that stays on top and never
//! takes the foreground. It shows the logo's f, alone on the glass, inside
//! a perimeter progress rim that fills in the logo's colours as a session
//! runs; while a session runs it grows into a pill with the time. The f's
//! wave carries the state: the logo's colours, grey while paused, one calm
//! colour on a break. When idle and not hovered it sits quietly at
//! reduced opacity, brightening smoothly on hover or while active. A click
//! opens the bar, and a press that moves drags the window.
//!
//! The window is as wide as what shows, growing away from the screen edge
//! the disc rests on; its region is that shape, so the corners of the
//! window take no click.

use crate::i18n::tr;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{Phase, State};
use gpui::{
    App, Context, Entity, FocusHandle, FontWeight, Hsla, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Role, Task, TextRun, Window, canvas, div, prelude::*, px,
};

use super::glass::{self, Glass, Hue, Mark, Tween};
use super::{FloatEvent, FloatSender, Message};
use crate::clock::Clock;
use crate::motion;
use crate::platform::{self, Effect, Effects, Hwnd, Outline, RoundRect};
use crate::replay;
use crate::report::{FloatFace, FloatReport, ReadAt};
use crate::shell::{AppLibrary, stop_navigation};
use crate::theme::Theme;
use crate::ticker::{self, Face, FaceState, Ring, Ticker};

/// The disc's side, and the pill's height, in logical pixels.
pub const DISC: f32 = 40.;
const GAP: f32 = 8.;
/// How far a press moves, in logical pixels, before it is a drag.
const DRAG_AFTER: f32 = 4.;
/// Subtle opacity while the companion is idle and not hovered.
const IDLE_ALPHA: f32 = 0.45;
/// Slightly higher opacity while a timer is running/paused and not hovered,
/// so the countdown stays legible without drawing focus.
const RUNNING_IDLE_ALPHA: f32 = 0.62;
/// How quickly opacity settles between dimmed and active.
const FADE_DURATION: Duration = Duration::from_millis(140);
/// How long an unanswered "Time’s up" pulses before it holds a steady
/// glow, so a pill nobody looks at stops costing frames.
const PULSE_FOR: Duration = Duration::from_secs(60);
/// How often a hidden disc with a running or ringing timer looks again,
/// only to start moving once it shows.
const HIDDEN_PACE: Duration = Duration::from_secs(1);

fn dim_color(mut color: Hsla, alpha: f32) -> Hsla {
    color.a *= alpha;
    color
}

/// Shared with the controller.
#[derive(Clone, Default)]
pub struct Shared {
    /// The window grows to the left of the disc, which rests on the right
    /// half of its monitor.
    pub toward_left: Rc<Cell<bool>>,
    /// The time's-up pill was looked at, by opening the timer.
    pub looked: Rc<Cell<bool>>,
    /// The bar or its confirmation is open, so the label saying what a
    /// click does stays away.
    pub bar_open: Rc<Cell<bool>>,
    /// The bar is open and not confirming: a click on the disc closes it.
    pub bar_capturing: Rc<Cell<bool>>,
    /// The left button is down on the disc and hasn't yet moved past the
    /// drag threshold.
    pub pressed: Rc<Cell<bool>>,
    /// Whether the bar was open, and not confirming, when that press came.
    /// The click decides by this, so a bar that closed between the press
    /// and the release is not opened again.
    pub open_at_press: Rc<Cell<bool>>,
    /// A click away the bar heard during that press, held back for the
    /// click to decide. A press that ends as neither a click nor a drag
    /// hands it back, so the bar never stays open behind the user's back.
    pub away_held: Rc<Cell<bool>>,
    /// A drag of the disc is under way, from the press that moved past the
    /// threshold until the controller hears the drag end. The window keeps
    /// its size and shape all that time.
    pub dragging: Rc<Cell<bool>>,
}

pub struct IconView {
    library: Entity<AppLibrary>,
    events: FloatSender,
    shared: Shared,
    hwnd: Option<Hwnd>,
    /// Where the left button went down on the disc, until it comes up or
    /// the press becomes a drag. A drag clears it, because GPUI gets no
    /// mouse-up after the system's move loop.
    press: Option<Point<Pixels>>,
    hovered: bool,
    /// The timer state last drawn, so a library change that leaves the
    /// timer alone does not redraw the icon.
    drawn: State,
    /// Held from the start, so a key that reaches the icon reaches its
    /// root, not only the app's own handlers.
    focus: FocusHandle,
    /// Draws the breathing dot, pulse, or opacity fade again, only while one
    /// moves, at the pace it was started with.
    motion: Option<(Duration, Task<()>)>,
    /// When the timer's time came up, while it is up, so the pulse can end.
    up_since: Option<Instant>,
    /// Looks at the pointer while hovered, and only then, so a fast exit
    /// without a Windows mouse-leave still dims the disc back down.
    watch: Option<Task<()>>,
    started: Instant,
    /// Smoothly blends between dimmed idle opacity and full hover/active
    /// opacity.
    dim: Tween,
    /// Smoothly tweens the perimeter progress rim across state transitions and
    /// timer ticks.
    ring_part: Tween,
    /// Smoothly blends the mark's active accent presence (`0.0` paused/idle,
    /// `1.0` running/up).
    ring_active: Tween,
    /// The window width and the region last asked for.
    sent: Option<(u32, Outline)>,
}

impl IconView {
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: &Entity<Ticker>,
        events: FloatSender,
        shared: Shared,
        window: &mut Window,
        cx: &mut Context<IconView>,
    ) -> IconView {
        replay::register(replay::Target::Icon, window, cx);
        cx.on_release(|_, cx| replay::forget(replay::Target::Icon, cx))
            .detach();
        // Only the controller closes the icon: a `WM_CLOSE` from outside,
        // as `taskkill` without `/F` or an installer sends every window,
        // would leave it holding a window that is gone. It asks the app to
        // quit instead, which removes the icon on the way.
        let closing = events.clone();
        window.on_window_should_close(cx, move |_, _| {
            closing.send(FloatEvent::IconCloseAsked);
            false
        });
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
        let now_ts = Clock::now(cx);
        let (drawn, init_part, init_active) = {
            let lib = library.read(cx);
            let face = Face::of_library(lib, now_ts);
            let ring = ticker::ring(lib.timer(), now_ts);
            let up = matches!(face.state, FaceState::Waiting | FaceState::Finished);
            let paused = face.state == FaceState::Paused;
            let part = if up {
                1.
            } else if paused {
                0.
            } else {
                match ring {
                    Ring::Off => 0.,
                    Ring::Whole => 1.,
                    Ring::Part(part) => part,
                }
            };
            let active = if paused { 0. } else { 1. };
            (lib.timer().state(), part, active)
        };
        IconView {
            focus,
            drawn,
            library,
            events,
            shared,
            hwnd: Hwnd::try_of(window),
            press: None,
            hovered: false,
            motion: None,
            up_since: None,
            watch: None,
            started: Instant::now(),
            dim: Tween::still(IDLE_ALPHA),
            ring_part: Tween::still(init_part),
            ring_active: Tween::still(init_active),
            sent: None,
        }
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<IconView>) {
        let Some(from) = self.press else {
            // A drag whose move loop never began, as when the button came up
            // first, ends with the next move made with no button down.
            if self.shared.dragging.get() && event.pressed_button != Some(MouseButton::Left) {
                self.end_drag(cx);
            }
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            self.shared.pressed.set(false);
            self.hand_back_away();
            cx.notify();
            return;
        }
        let (dx, dy) = (event.position.x - from.x, event.position.y - from.y);
        if dx.abs() > px(DRAG_AFTER) || dy.abs() > px(DRAG_AFTER) {
            self.begin_drag(cx);
        }
    }

    /// The press became a drag: the system's move loop takes the window.
    fn begin_drag(&mut self, cx: &mut Context<IconView>) {
        self.press = None;
        self.shared.pressed.set(false);
        self.shared.dragging.set(true);
        self.events.send(FloatEvent::DragStarted);
        cx.notify();
        // A replay moves the disc with its own steps, never with the
        // system's move loop, which follows the real pointer.
        if !crate::replay::probing(cx)
            && let Some(hwnd) = self.hwnd
        {
            platform::start_drag(hwnd);
        }
    }

    /// A press that ended as neither a click nor a drag (released off the
    /// disc, or its mouse-up lost) lets a click away it held back close
    /// the bar after all, keeping what was typed.
    fn hand_back_away(&self) {
        if self.shared.away_held.replace(false) && self.shared.bar_capturing.get() {
            self.events.send(FloatEvent::Dismiss(super::Dismiss::Away));
        }
    }

    /// A press and release that never moved past the threshold is a click:
    /// it opens the bar, or the timer while a session runs.
    fn released(&mut self, cx: &mut Context<IconView>) {
        self.shared.pressed.set(false);
        if self.press.take().is_some() {
            self.events.send(FloatEvent::IconClicked);
            cx.notify();
        } else if self.shared.dragging.get() {
            self.end_drag(cx);
        }
    }

    /// Whether the pointer is over the disc's window now: the replay's
    /// pointer while a replay runs, and the real one, against the window's
    /// shape, otherwise.
    fn pointer_over(&self, window: &Window, cx: &App) -> bool {
        replay::pointer_over(window.window_handle().window_id(), cx)
            .unwrap_or_else(|| self.hwnd.is_some_and(platform::pointer_over))
    }

    fn keep_watching(&mut self, watching: bool, cx: &mut Context<IconView>) {
        match (watching, self.watch.is_some()) {
            (true, false) => {
                self.watch = Some(cx.spawn(async move |icon, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(100))
                            .await;
                        if icon.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }));
            }
            (false, true) => self.watch = None,
            _ => {}
        }
    }

    fn end_drag(&mut self, cx: &mut Context<IconView>) {
        self.shared.dragging.set(false);
        self.reshape(cx);
    }

    /// Keeps a task drawing the icon again every `pace` while the dot
    /// breathes or the pill pulses, and none while nothing moves.
    fn keep_moving(&mut self, pace: Option<Duration>, cx: &mut Context<IconView>) {
        let running = self.motion.as_ref().map(|(pace, _)| *pace);
        if pace == running {
            return;
        }
        self.motion = pace.map(|pace| {
            if running.is_none() {
                self.started = Instant::now();
            }
            let task = cx.spawn(async move |icon, cx| {
                loop {
                    cx.background_executor().timer(pace).await;
                    if icon.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            });
            (pace, task)
        });
    }

    /// Asks the controller for a window `width` logical pixels wide, and
    /// gives it the shape of what shows, once either changes. Both go
    /// through the controller's task, never from inside this frame.
    fn send_shape(&mut self, width: f32, parts: &[RoundRect]) {
        let Some(hwnd) = self.hwnd else {
            return;
        };
        let outline = Outline::of(parts);
        let wanted = (width as u32, outline);
        if self.sent == Some(wanted) {
            return;
        }
        let width_changed = self.sent.is_none_or(|(w, _)| w != wanted.0);
        self.sent = Some(wanted);
        if width_changed {
            self.events.send(FloatEvent::IconWidth(width as u16));
        }
        let mut effects = Effects::default();
        effects.push(Effect::Shape { hwnd, outline });
        let _ = self.events.0.try_send(Message::Apply(effects));
    }

    /// The shape is the controller's to resend after it moved the window,
    /// such as onto a monitor of another scale.
    pub fn reshape(&mut self, cx: &mut Context<IconView>) {
        self.sent = None;
        cx.notify();
    }
}

fn text_width(window: &Window, text: &str, size: f32, mono: bool) -> f32 {
    let mut font = window.text_style().font();
    if mono {
        font.family = platform::MONO_FONT.into();
    }
    font.weight = FontWeight::SEMIBOLD;
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(text.to_owned().into(), px(size), &[run], None)
            .width,
    )
}

/// `w` rounded up to a multiple of 4.
fn by_four(w: f32) -> f32 {
    (w / 4.).ceil() * 4.
}

impl Render for IconView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let g = Glass::of(&theme);
        let now = Clock::now(cx);
        let library = self.library.read(cx);
        let timer = library.timer();
        let ring = ticker::ring(timer, now);
        let face = Face::of_library(library, now);
        let hotkey = library.companion().hotkey().to_string();
        let breaks = matches!(face.phase, Some(Phase::ShortBreak | Phase::LongBreak));
        FloatReport::observe_face(
            cx,
            FloatFace {
                place: "icon",
                state: ticker::state_key(face.state),
                shown: face.time(),
                ring,
                read: ReadAt(now),
            },
        );
        let up = matches!(face.state, FaceState::Waiting | FaceState::Finished);
        if !up {
            self.shared.looked.set(false);
        }
        let running = face.state == FaceState::Running;
        let paused = face.state == FaceState::Paused;
        let pulsing = up && !self.shared.looked.get();
        match (up, self.up_since) {
            (true, None) => self.up_since = Some(Instant::now()),
            (false, Some(_)) => self.up_since = None,
            _ => {}
        }
        let pulse_moves = pulsing && self.up_since.is_some_and(|at| at.elapsed() < PULSE_FOR);
        // A hidden disc draws nothing anyone sees: it only looks now and
        // then, to start moving again once the controller shows it.
        let hidden = self.hwnd.is_some_and(platform::is_hidden);
        let animates = glass::animates();
        let text = match face.state {
            FaceState::Idle => None,
            FaceState::Running | FaceState::Paused => Some(face.time()),
            FaceState::Waiting | FaceState::Finished => Some(tr("Time’s up").to_owned()),
        };
        // When expanded into a pill, the 28 px ringed mark sits 6 px inside
        // the 40 px left endcap so the rim is concentric with the pill's arc.
        let pill_w = match &text {
            Some(text) => by_four(6. + 28. + GAP + text_width(window, text, 14., false) + 14.),
            None => DISC,
        };
        // While the button is down or the disc is being dragged the window
        // keeps the size and shape it had at the press so nothing under the
        // pointer moves.
        let over = self.pointer_over(window, cx);
        // A flick can leave the disc in one mouse event, so its window
        // never hears a move past the threshold: a press still held with
        // the pointer off the disc's own shape is a drag all the same. A
        // window above that the press came through doesn't count.
        let off_shape = !crate::replay::probing(cx)
            && self
                .hwnd
                .is_some_and(|hwnd| !platform::pointer_on_shape(hwnd));
        if self.press.is_some() && off_shape && platform::primary_button_down() {
            self.begin_drag(cx);
        }
        let frozen = self.press.is_some() || self.shared.dragging.get();
        if self.hovered && !over && !frozen {
            self.hovered = false;
        }
        // While hovered, check the pointer every 100 ms so a fast exit
        // without a Windows mouse-leave still dims the icon back down.
        // During a press too, to see a flick leave.
        self.keep_watching(
            ((self.hovered || over) && !frozen || self.press.is_some()) && !hidden,
            cx,
        );
        let engaged = over || self.hovered || frozen || self.shared.bar_open.get() || up;
        crate::report::FloatReport::icon_lit(cx, engaged);
        let target_alpha = if engaged {
            1.0
        } else if text.is_some() {
            RUNNING_IDLE_ALPHA
        } else {
            IDLE_ALPHA
        };
        let now_inst = Instant::now();
        self.dim.retarget(target_alpha, FADE_DURATION, now_inst);
        let alpha = self.dim.value(now_inst);
        let target_part = if up {
            1.
        } else if paused {
            0.
        } else {
            match ring {
                Ring::Off => 0.,
                Ring::Whole => 1.,
                Ring::Part(part) => part,
            }
        };
        let target_active = if paused { 0. } else { 1. };
        if text.is_none() {
            self.ring_part.snap(0.);
            self.ring_active.snap(1.);
        } else {
            self.ring_part
                .retarget(target_part, motion::TIMER_STATE, now_inst);
            self.ring_active
                .retarget(target_active, motion::TIMER_STATE, now_inst);
        }
        let shown_part = self.ring_part.value(now_inst).clamp(0., 1.);
        let shown_active = self.ring_active.value(now_inst).clamp(0., 1.);
        let tweening = self.dim.moving(now_inst)
            || self.ring_part.moving(now_inst)
            || self.ring_active.moving(now_inst);
        // Short state tweens run at display refresh rate and stop cleanly on
        // settle; ongoing breathing/pulsing runs at paced 30 fps ONLY while a
        // timer is actively running or ringing (0% idle CPU when settled).
        if animates && tweening {
            window.request_animation_frame();
        }
        let pace = (animates && (running || pulse_moves)).then_some(if hidden {
            HIDDEN_PACE
        } else {
            glass::FRAME
        });
        self.keep_moving(pace, cx);
        let since = self.started.elapsed();
        // The f dims less than the glass around it, so an idle disc is
        // still read as Flumen's.
        let glyph_alpha = alpha.sqrt();
        let hue = Hue {
            live: shown_active,
            calm: breaks.then_some(g.calm),
            ..g.hue()
        };
        let breath = if running && animates {
            glass::breath(since)
        } else {
            1.
        };
        let wave = hue.faded(glyph_alpha * breath);
        let stem = dim_color(
            motion::lerp_hsla(g.faint, g.text, shown_active),
            glyph_alpha,
        );
        let width = if frozen && let Some((sent, _)) = self.sent {
            sent as f32
        } else {
            pill_w
        };
        let left = self.shared.toward_left.get();
        let scale = window.scale_factor();
        let p = |v: f32| (v * scale).round() as i32;
        let pill_x = if left { width - pill_w } else { 0. };
        let parts = vec![RoundRect {
            x: p(pill_x),
            y: 0,
            w: p(pill_x + pill_w) - p(pill_x),
            h: p(DISC),
            radius: p(DISC / 2.),
        }];
        self.send_shape(width, &parts);
        // The glass edge in two tones, a dark line outside and a light one
        // inside it, so the disc holds against a wallpaper of either kind.
        let edge = dim_color(g.rim_out, alpha);
        let inner = dim_color(g.rim_in, alpha);
        let mut wash = g.wash * alpha;
        if pulse_moves && animates {
            wash *= 0.25 + 0.75 * glass::pulse(since);
        }
        let deep = g.deep;
        let idle = text.is_none();
        let mark = if idle {
            // Perimeter Progress Rim: on the 40 px idle disc, the track hugs
            // the outer rim so the f has room to breathe.
            Mark {
                size: DISC,
                part: 0.,
                track: dim_color(g.track, alpha),
                ring: hue.faded(alpha),
                wave,
                stem,
                dashed: false,
                glyph: 26.,
                rim_inset: 1.5,
                rim_width: 1.8,
            }
        } else {
            Mark {
                size: 28.,
                part: shown_part,
                track: dim_color(g.track, alpha),
                ring: hue.faded(alpha),
                wave,
                stem,
                dashed: paused,
                glyph: 18.,
                rim_inset: 1.5,
                rim_width: 2.0,
            }
        };
        let pill = div()
            .id("float-icon")
            .relative()
            .child(replay::probe("float-icon", 0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(GAP))
            .h(px(DISC))
            .w(px(pill_w))
            .when(!idle, |pill| pill.justify_start().pl(px(6.)).pr(px(14.)))
            // A contrasting edge on the disc too, so it holds against a
            // wallpaper of its own colour.
            .border_1()
            .border_color(edge)
            .rounded(px(DISC / 2.))
            .bg(dim_color(g.fill, alpha))
            .when(pulsing, |pill| {
                pill.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            glass::paint_wash(bounds, bounds.size.height / 2., wash, deep, window)
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .rounded(px(DISC / 2. - 1.))
                    .border_1()
                    .border_color(inner),
            )
            .child(mark.element())
            .when_some(text, |pill, text| {
                pill.child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_nowrap()
                        .text_color(dim_color(if paused { g.muted } else { g.text }, alpha))
                        .child(text),
                )
            });
        let name = match face.state {
            FaceState::Idle => trf!("Capture ({hotkey})", hotkey = hotkey),
            FaceState::Waiting | FaceState::Finished => tr("Time’s up: open the timer").to_owned(),
            _ => trf!("Focus timer {time}: open the timer", time = face.time()),
        };
        stop_navigation(div())
            .map(crate::ui::root_font)
            .id("float-icon-root")
            .role(Role::Button)
            .aria_label(name)
            .aria_description(face.title())
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .items_center()
            .when(left, |root| root.justify_end())
            .text_color(g.text)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|icon, event: &MouseDownEvent, _, _| {
                    icon.press = Some(event.position);
                    icon.shared.pressed.set(true);
                    icon.shared.away_held.set(false);
                    icon.shared
                        .open_at_press
                        .set(icon.shared.bar_capturing.get());
                }),
            )
            .on_hover(cx.listener(|icon, hovered: &bool, _, cx| {
                if icon.hovered != *hovered {
                    icon.hovered = *hovered;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|icon, event, _, cx| icon.moved(event, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|icon, _, _, cx| icon.released(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|icon, _, _, cx| {
                    let pressed = icon.press.take().is_some();
                    icon.shared.pressed.set(false);
                    if icon.shared.dragging.get() {
                        icon.end_drag(cx);
                    }
                    if pressed {
                        icon.hand_back_away();
                    }
                    cx.notify();
                }),
            )
            .child(replay::frame_start())
            .child(pill)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_round_up_to_a_multiple_of_4() {
        assert_eq!(by_four(40.), 40.);
        assert_eq!(by_four(93.2), 96.);
        assert_eq!(by_four(0.1), 4.);
    }
}
