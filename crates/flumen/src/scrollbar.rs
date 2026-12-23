//! A slim scrollbar along the right edge of a long pane, over the content,
//! in the theme's colours: a thin thumb that says where the view is and how
//! long the whole is. It shows while the view scrolls and while the pointer
//! is on it, and fades out when idle. Its thumb widens under the pointer and
//! can be dragged, and a press on the track brings the thumb there. It shows
//! only while there is more than fits.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, Hitbox, HitboxBehavior, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, ScrollHandle,
    Styled, Window, canvas, div, fill, point, px, size,
};

use crate::replay;
use crate::theme::Theme;

/// The strip along the pane's right edge that takes the pointer.
pub const WIDTH: Pixels = px(14.);
/// The thumb's thickness at rest, and under the pointer or held.
const THIN: Pixels = px(4.);
const WIDE: Pixels = px(8.);
/// Room between the thumb and the pane's right edge.
const EDGE: Pixels = px(3.);
const MIN_THUMB: Pixels = px(32.);
/// Room kept clear at the track's ends.
const INSET: Pixels = px(4.);
/// How long the thumb stays after the view last moved, then how long it
/// takes to fade.
const STAYS: Duration = Duration::from_millis(900);
const FADES: Duration = Duration::from_millis(350);

/// What a pane shows down its length, in any one unit: the content's top
/// and bottom, and the top and height of the part in view.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Along {
    pub from: f32,
    pub to: f32,
    pub top: f32,
    pub span: f32,
}

impl Along {
    /// Whether some of the content is out of view.
    pub fn longer(self) -> bool {
        self.to - self.from > self.span + 0.5
    }

    /// The top in view furthest down.
    fn most(self) -> f32 {
        (self.to - self.span).max(self.from)
    }

    /// The thumb in `track`: as tall as the part in view is of the whole,
    /// and as far down as it is.
    fn thumb(self, track: Bounds<Pixels>) -> Bounds<Pixels> {
        let whole = (self.to - self.from).max(f32::EPSILON);
        let height = (track.size.height * (self.span / whole)).max(MIN_THUMB);
        let room = (track.size.height - height).max(px(0.));
        let down = match self.most() > self.from {
            true => ((self.top - self.from) / (self.most() - self.from)).clamp(0., 1.),
            false => 0.,
        };
        Bounds::new(
            point(track.left(), track.top() + room * down),
            size(track.size.width, height.min(track.size.height)),
        )
    }

    /// The top in view that puts the thumb's top at window y `y`.
    fn top_at(self, track: Bounds<Pixels>, y: Pixels) -> f32 {
        let thumb = self.thumb(track);
        let room = track.size.height - thumb.size.height;
        if room <= px(0.) {
            return self.from;
        }
        let down = ((y - track.top()) / room).clamp(0., 1.);
        self.from + down * (self.most() - self.from)
    }
}

/// What a bar keeps across frames: where on the thumb a drag holds it,
/// when the view last moved, and where it was then.
#[derive(Default)]
pub struct State {
    grab: Cell<Option<Pixels>>,
    moved_at: Cell<Option<Instant>>,
    last_top: Cell<Option<f32>>,
    hovered: Cell<bool>,
}

impl State {
    /// Whether a drag holds the thumb.
    pub fn held(&self) -> bool {
        self.grab.get().is_some()
    }

    /// How much the thumb shows now, from 0 to 1, and whether it is still
    /// fading, so the next frame should draw it again.
    fn shown(&self, top: f32, lit: bool) -> (f32, bool) {
        if self
            .last_top
            .replace(Some(top))
            .is_some_and(|was| (was - top).abs() > 0.01)
        {
            self.moved_at.set(Some(Instant::now()));
        }
        if lit {
            return (1., false);
        }
        let Some(at) = self.moved_at.get() else {
            return (0., false);
        };
        let since = at.elapsed();
        if since < STAYS {
            return (1., true);
        }
        let fading = (since - STAYS).as_secs_f32() / FADES.as_secs_f32();
        match fading < 1. {
            true => (1. - fading, true),
            false => (0., false),
        }
    }
}

/// Moves the top in view.
type ScrollTo = Rc<dyn Fn(f32, &mut App)>;

/// Where the bar painted, for its handlers.
struct Painted {
    along: Along,
    track: Bounds<Pixels>,
    strip: Hitbox,
    thumb: Hitbox,
}

/// The bar, laid over the right edge of the pane it sits in, `top` down
/// from the pane's top. `along` reads the pane's view in this frame, and
/// `scroll_to` moves the top in view. Its probes are `vscroll` and
/// `vscroll-thumb`.
pub fn bar(
    top: Pixels,
    along: impl Fn(&mut App) -> Option<Along> + 'static,
    scroll_to: impl Fn(f32, &mut App) + 'static,
    state: Rc<State>,
) -> AnyElement {
    let scroll_to: ScrollTo = Rc::new(scroll_to);
    div()
        .absolute()
        .top(top)
        .right_0()
        .bottom_0()
        .w(WIDTH)
        .child(
            canvas(
                move |bounds, window, cx| {
                    let along = along(cx).filter(|a| a.longer())?;
                    let track = Bounds::new(
                        point(bounds.right() - EDGE - WIDE, bounds.top() + INSET),
                        size(WIDE, (bounds.size.height - INSET * 2.).max(px(0.))),
                    );
                    let strip =
                        window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll);
                    let thumb = window.insert_hitbox(along.thumb(track), HitboxBehavior::Normal);
                    Some(Painted {
                        along,
                        track,
                        strip,
                        thumb,
                    })
                },
                move |_, painted, window, cx| {
                    let Some(painted) = painted else {
                        state.grab.set(None);
                        return;
                    };
                    paint_bar(&painted, &state, window, cx);
                    handle(painted, state.clone(), scroll_to.clone(), window, cx);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// The bar over a pane GPUI scrolls with `handle`, such as a list or a
/// settings page; it sits over the pane's right edge, so its parent is
/// the pane's own box.
pub fn for_handle(handle: ScrollHandle, state: Rc<State>) -> AnyElement {
    let read = handle.clone();
    bar(
        px(0.),
        move |_| {
            let span = f32::from(read.bounds().size.height);
            (span > 0.).then(|| Along {
                from: 0.,
                to: span + f32::from(read.max_offset().y),
                top: -f32::from(read.offset().y),
                span,
            })
        },
        move |top, _| {
            let x = handle.offset().x;
            handle.set_offset(point(x, px(-top)));
        },
        state,
    )
}

/// `pane`, which GPUI scrolls with `handle`, with the bar over its right
/// edge, in a box that takes the pane's place in its row or column.
pub fn over(pane: impl IntoElement, handle: ScrollHandle, state: Rc<State>) -> AnyElement {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(pane)
        .child(for_handle(handle, state))
        .into_any_element()
}

fn paint_bar(painted: &Painted, state: &State, window: &mut Window, cx: &mut App) {
    let theme = cx.global::<Theme>();
    let hovered = painted.strip.is_hovered(window);
    state.hovered.set(hovered);
    let lit = hovered || state.grab.get().is_some();
    let (shown, fading) = state.shown(painted.along.top, lit);
    if fading {
        window.request_animation_frame();
    }
    window.set_cursor_style(CursorStyle::Arrow, &painted.strip);
    if shown <= 0. {
        return;
    }
    let mut thumb = painted.along.thumb(painted.track);
    let thick = if lit { WIDE } else { THIN };
    thumb.origin.x = thumb.right() - thick;
    thumb.size.width = thick;
    if lit {
        // A faint track under a lit thumb, so a press beside it reads as a
        // jump there.
        let track = Bounds::new(
            point(painted.track.right() - WIDE, painted.track.top()),
            size(WIDE, painted.track.size.height),
        );
        window.paint_quad(fill(track, theme.well.opacity(0.6)).corner_radii(WIDE / 2.));
    }
    // The design's thin bar: a `line_2` thumb on no track, `ink_4` while
    // the pointer is on it.
    let ink = if lit { theme.ink_4 } else { theme.line_2 };
    window.paint_quad(fill(thumb, ink.opacity(shown)).corner_radii(thick / 2.));
}

fn handle(
    painted: Painted,
    state: Rc<State>,
    scroll_to: ScrollTo,
    window: &mut Window,
    cx: &mut App,
) {
    let Painted {
        along,
        track,
        strip,
        thumb,
    } = painted;
    let shown = along.thumb(track);
    {
        let (state, scroll_to, strip) = (state.clone(), scroll_to.clone(), strip.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            if !strip.is_hovered(window) {
                // A press anywhere else ends a grab the bar never heard let
                // go of, so that press's own drag can't also scroll.
                state.grab.set(None);
                return;
            }
            cx.stop_propagation();
            let y = event.position.y;
            // A press on the thumb holds it where it was pressed, and one
            // beside it brings the thumb's middle there.
            let held = match y >= shown.top() && y <= shown.bottom() {
                true => y - shown.top(),
                false => shown.size.height / 2.,
            };
            state.grab.set(Some(held));
            scroll_to(along.top_at(track, y - held), cx);
            window.refresh();
        });
    }
    {
        let (state, scroll_to, strip) = (state.clone(), scroll_to.clone(), strip.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            // The thumb widens as the pointer comes onto the strip.
            if strip.is_hovered(window) != state.hovered.get() {
                window.refresh();
            }
            let Some(held) = state.grab.get() else {
                return;
            };
            if event.pressed_button != Some(MouseButton::Left) {
                state.grab.set(None);
                window.refresh();
                return;
            }
            scroll_to(along.top_at(track, event.position.y - held), cx);
            window.refresh();
        });
    }
    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && state.grab.take().is_some() {
            window.refresh();
        }
    });
    replay::register_probe("vscroll", 0, strip, window, cx);
    replay::register_probe("vscroll-thumb", 0, thumb, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(10.)), size(WIDE, px(200.)))
    }

    #[test]
    fn the_thumb_is_the_part_in_view_and_moves_the_view_from_end_to_end() {
        let along = Along {
            from: 0.,
            to: 800.,
            top: 0.,
            span: 400.,
        };
        assert!(along.longer());
        let thumb = along.thumb(track());
        assert_eq!(thumb.size.height, px(100.), "half in view, half the track");
        assert_eq!(thumb.top(), px(10.), "at the top");
        let end = Along { top: 400., ..along };
        assert_eq!(end.thumb(track()).bottom(), px(210.), "at the bottom");
        assert_eq!(
            along.top_at(track(), px(110.)),
            400.,
            "the thumb's top at the end"
        );
        assert_eq!(along.top_at(track(), px(-50.)), 0., "held to the top");
    }

    #[test]
    fn a_short_page_has_no_bar_and_a_long_one_keeps_a_thumb_to_grab() {
        let short = Along {
            from: 0.,
            to: 300.,
            top: 0.,
            span: 400.,
        };
        assert!(!short.longer());
        let long = Along {
            from: 0.,
            to: 100_000.,
            top: 0.,
            span: 400.,
        };
        assert_eq!(long.thumb(track()).size.height, MIN_THUMB);
    }

    #[test]
    fn the_thumb_shows_while_the_view_moves_and_fades_when_idle() {
        let state = State::default();
        assert_eq!(state.shown(0., false), (0., false), "a page just opened");
        assert_eq!(state.shown(40., false), (1., true), "it scrolled");
        assert_eq!(state.shown(40., true), (1., false), "under the pointer");
        state.moved_at.set(Some(
            Instant::now() - STAYS - FADES - Duration::from_millis(10),
        ));
        assert_eq!(state.shown(40., false), (0., false), "idle, gone");
    }
}
