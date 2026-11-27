//! Middle-click autoscroll, as a browser has it: a middle press leaves a
//! mark where it was, and the view scrolls toward the pointer, faster the
//! further the pointer is from the mark. Held and dragged, it stops when the
//! button goes up; clicked, it keeps going until any button press, the
//! wheel, or `Esc`. Note pages and lists scroll this way. A PDF starts it on
//! a click, as its middle-button drag pans; a note space only pans. While
//! nothing autoscrolls, nothing wakes.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, ScrollEvent, ScrollHandle, Styled,
    Task, anchored, deferred, div, point, px,
};

use crate::platform::{CAPTION_FONT, GLYPH_DOWN};
use crate::theme::Theme;

/// How far from the mark the pointer may be before scrolling starts.
pub const DEAD: f32 = 10.;
/// How far a middle press may move and still count as a click.
pub const CLICK_SLOP: f32 = 4.;
/// One step of scrolling, about a frame.
const FRAME: Duration = Duration::from_millis(16);
/// The longest gap one step makes up for, so a stalled frame never jumps.
const MAX_STEP: Duration = Duration::from_millis(100);
const GLYPH_UP: &str = "\u{E70E}";

/// Pixels a second for a pointer `offset` pixels from the mark: nothing
/// inside the dead zone, then faster the further it goes.
pub fn speed(offset: f32) -> f32 {
    let beyond = offset.abs() - DEAD;
    if beyond <= 0. {
        return 0.;
    }
    offset.signum() * 40. * (beyond / 10.).powf(1.5)
}

/// Whether a middle press at `from` that went up at `to` was a click, not a
/// drag.
pub fn is_click(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    let moved = to - from;
    f32::from(moved.x).abs() <= CLICK_SLOP && f32::from(moved.y).abs() <= CLICK_SLOP
}

/// Scrolls what `handle` tracks down by `dy` pixels, up when negative,
/// within its ends. False when it was already at the end.
pub fn scroll_handle_by(handle: &ScrollHandle, dy: f32) -> bool {
    let offset = handle.offset();
    let max = handle.max_offset();
    let y = (offset.y - px(dy)).clamp(-max.y.max(px(0.)), px(0.));
    if y == offset.y {
        return false;
    }
    handle.set_offset(point(offset.x, y));
    true
}

/// Gives a scrolling list middle-click autoscroll: a middle press starts
/// it, any press stops it, and a middle press held and dragged stops when
/// it goes up. `slot` is where the view keeps it, and `handle` the list's
/// scroll handle. The view draws `mark` itself.
pub fn list<V: 'static, E: InteractiveElement>(
    element: E,
    slot: fn(&mut V) -> &mut Option<Autoscroll>,
    handle: fn(&V) -> ScrollHandle,
    cx: &mut Context<V>,
) -> E {
    element
        .capture_any_mouse_down(cx.listener(move |view, _: &MouseDownEvent, _, cx| {
            if slot(view).take().is_some() {
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                let auto = Autoscroll::start(
                    event.position,
                    false,
                    slot,
                    move |view: &mut V, _, dy, cx| {
                        if scroll_handle_by(&handle(view), dy) {
                            cx.notify();
                        }
                    },
                    cx,
                );
                *slot(view) = Some(auto);
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .on_mouse_up(
            MouseButton::Middle,
            cx.listener(move |view, event: &MouseUpEvent, _, cx| {
                let held = slot(view)
                    .as_ref()
                    .is_some_and(|auto| auto.held_away(event.position));
                if held {
                    *slot(view) = None;
                    cx.notify();
                }
            }),
        )
        .on_mouse_move(cx.listener(move |view, event: &MouseMoveEvent, _, _| {
            if let Some(auto) = slot(view).as_mut() {
                auto.pointer(event.position);
            }
        }))
        .on_scroll(cx.listener(move |view, _: &ScrollEvent, _, cx| {
            if slot(view).take().is_some() {
                cx.notify();
            }
        }))
}

/// One autoscroll under way: its mark, where the pointer is, and the loop
/// that scrolls.
pub struct Autoscroll {
    anchor: Point<Pixels>,
    at: Point<Pixels>,
    across: bool,
    last: Instant,
    _ticks: Task<()>,
}

impl Autoscroll {
    /// Starts scrolling from a mark at `anchor`, in window pixels. `across`
    /// scrolls sideways too. Each step calls `scroll` with the pixels to
    /// move by, positive to show what is right and below. `slot` is where
    /// the view keeps it, and the loop ends once that is `None`.
    pub fn start<V: 'static>(
        anchor: Point<Pixels>,
        across: bool,
        slot: fn(&mut V) -> &mut Option<Autoscroll>,
        scroll: impl Fn(&mut V, f32, f32, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Autoscroll {
        let ticks = cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                let going = view.update(cx, |view, cx| {
                    let Some(auto) = slot(view).as_mut() else {
                        return false;
                    };
                    let now = Instant::now();
                    let dt = now.duration_since(auto.last).min(MAX_STEP).as_secs_f32();
                    auto.last = now;
                    let off = auto.at - auto.anchor;
                    let dy = speed(f32::from(off.y)) * dt;
                    let dx = if auto.across {
                        speed(f32::from(off.x)) * dt
                    } else {
                        0.
                    };
                    if dx != 0. || dy != 0. {
                        scroll(view, dx, dy, cx);
                    }
                    true
                });
                if !matches!(going, Ok(true)) {
                    return;
                }
            }
        });
        Autoscroll {
            anchor,
            at: anchor,
            across,
            last: Instant::now(),
            _ticks: ticks,
        }
    }

    /// Whether a middle button that went up at `at` was held and dragged
    /// away from the mark, which ends autoscroll, rather than clicked.
    pub fn held_away(&self, at: Point<Pixels>) -> bool {
        !is_click(self.anchor, at)
    }

    /// The pointer moved to `at`, in window pixels.
    pub fn pointer(&mut self, at: Point<Pixels>) {
        self.at = at;
    }

    /// The mark: a small disc with arrows, where the click was.
    pub fn mark(&self, theme: &Theme) -> AnyElement {
        let size = 26.;
        let arrow = |glyph: &'static str| {
            div()
                .font_family(CAPTION_FONT)
                .text_size(px(7.))
                .line_height(px(8.))
                .child(glyph)
        };
        deferred(
            anchored()
                .position(self.anchor - point(px(size / 2.), px(size / 2.)))
                .child(
                    div()
                        .size(px(size))
                        .rounded(px(size / 2.))
                        .bg(theme.raised)
                        .border_1()
                        .border_color(theme.muted)
                        .shadow_md()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .text_color(theme.text)
                        .child(arrow(GLYPH_UP))
                        .child(div().size(px(4.)).rounded(px(2.)).bg(theme.text))
                        .child(arrow(GLYPH_DOWN)),
                ),
        )
        .with_priority(2)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_moves_inside_the_dead_zone_and_further_is_faster() {
        assert_eq!(speed(0.), 0.);
        assert_eq!(speed(DEAD), 0.);
        assert_eq!(speed(-DEAD), 0.);
        let (near, far) = (speed(30.), speed(150.));
        assert!(near > 0. && far > near * 5., "{near} {far}");
        assert_eq!(speed(-30.), -near);
    }

    #[test]
    fn a_press_that_stays_put_is_a_click() {
        let from = point(px(100.), px(100.));
        assert!(is_click(from, point(px(103.), px(97.))));
        assert!(!is_click(from, point(px(100.), px(106.))));
    }
}
