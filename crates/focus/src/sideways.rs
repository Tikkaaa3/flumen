//! A thin scrollbar along the bottom of a pane whose sheet is wider than
//! the pane, over the content: a note page or a PDF zoomed past the pane's
//! width. It is the visible way to the hidden part, beside `Shift`+wheel
//! and a touchpad's sideways swipe. It shows only while there is something
//! to scroll to, and reads where the pane is in the frame that lays it out.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, Hitbox, HitboxBehavior, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Styled,
    Window, canvas, div, fill, point, px, size,
};

use crate::replay;
use crate::theme::Theme;

/// The strip the bar takes at the pane's bottom, which a press on it
/// keeps from the content under it.
pub const HEIGHT: Pixels = px(12.);
/// The thumb's thickness, under the strip's middle.
const THICK: Pixels = px(6.);
const MIN_THUMB: Pixels = px(28.);
/// Room kept clear at the strip's ends.
const INSET: Pixels = px(6.);

/// What a pane shows across, in any one unit: the content's left and right
/// edges, and the left edge and width of the part in view.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Across {
    pub from: f32,
    pub to: f32,
    pub left: f32,
    pub span: f32,
}

impl Across {
    /// Whether some of the content is out of view sideways.
    pub fn wider(self) -> bool {
        self.to - self.from > self.span + 0.5
    }

    /// The left edge in view furthest right.
    fn most(self) -> f32 {
        (self.to - self.span).max(self.from)
    }

    /// The thumb in `track`: as wide as the part in view is of the whole,
    /// and as far along as it is.
    fn thumb(self, track: Bounds<Pixels>) -> Bounds<Pixels> {
        let whole = (self.to - self.from).max(f32::EPSILON);
        let width = (track.size.width * (self.span / whole)).max(MIN_THUMB);
        let room = (track.size.width - width).max(px(0.));
        let along = match self.most() > self.from {
            true => ((self.left - self.from) / (self.most() - self.from)).clamp(0., 1.),
            false => 0.,
        };
        Bounds::new(
            point(track.left() + room * along, track.top()),
            size(width.min(track.size.width), track.size.height),
        )
    }

    /// The left edge in view that puts the thumb's left at window x `x`.
    fn left_at(self, track: Bounds<Pixels>, x: Pixels) -> f32 {
        let thumb = self.thumb(track);
        let room = track.size.width - thumb.size.width;
        if room <= px(0.) {
            return self.from;
        }
        let along = ((x - track.left()) / room).clamp(0., 1.);
        self.from + along * (self.most() - self.from)
    }
}

/// Moves the left edge in view.
type ScrollTo = Rc<dyn Fn(f32, &mut App)>;

/// Where the bar painted, for its handlers.
struct Painted {
    across: Across,
    track: Bounds<Pixels>,
    strip: Hitbox,
    thumb: Hitbox,
    end: Hitbox,
}

/// The bar, laid over the bottom of the pane it sits in. `across` reads the
/// pane's view in this frame, and `scroll_to` moves its left edge in view;
/// `grab` keeps where on the thumb a drag holds it, across frames. Its
/// probes are `hscroll`, `hscroll-thumb`, and `hscroll-end`, the track's
/// right end.
pub fn bar(
    across: impl Fn(&mut App) -> Option<Across> + 'static,
    scroll_to: impl Fn(f32, &mut App) + 'static,
    grab: Rc<Cell<Option<Pixels>>>,
) -> AnyElement {
    let scroll_to: ScrollTo = Rc::new(scroll_to);
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(HEIGHT)
        .child(
            canvas(
                move |bounds, window, cx| {
                    let across = across(cx).filter(|a| a.wider())?;
                    let track = Bounds::new(
                        point(bounds.left() + INSET, bounds.top() + (HEIGHT - THICK) / 2.),
                        size((bounds.size.width - INSET * 2.).max(px(0.)), THICK),
                    );
                    let strip =
                        window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll);
                    let thumb = window.insert_hitbox(across.thumb(track), HitboxBehavior::Normal);
                    let end = Bounds::new(
                        point(track.right() - px(2.), track.top()),
                        size(px(2.), track.size.height),
                    );
                    let end = window.insert_hitbox(end, HitboxBehavior::Normal);
                    Some(Painted {
                        across,
                        track,
                        strip,
                        thumb,
                        end,
                    })
                },
                move |_, painted, window, cx| {
                    let Some(painted) = painted else {
                        grab.set(None);
                        return;
                    };
                    paint_bar(&painted, grab.get().is_some(), window, cx);
                    handle(painted, grab.clone(), scroll_to.clone(), window, cx);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn paint_bar(painted: &Painted, held: bool, window: &mut Window, cx: &mut App) {
    let theme = cx.global::<Theme>();
    let thumb = painted.across.thumb(painted.track);
    let lit = held || painted.strip.is_hovered(window);
    let color = theme.muted.opacity(if lit { 0.75 } else { 0.45 });
    window.paint_quad(fill(thumb, color).corner_radii(THICK / 2.));
    window.set_cursor_style(CursorStyle::Arrow, &painted.strip);
}

fn handle(
    painted: Painted,
    grab: Rc<Cell<Option<Pixels>>>,
    scroll_to: ScrollTo,
    window: &mut Window,
    cx: &mut App,
) {
    let Painted {
        across,
        track,
        strip,
        thumb,
        end,
    } = painted;
    let shown = across.thumb(track);
    {
        let (grab, scroll_to, strip) = (grab.clone(), scroll_to.clone(), strip.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            if !strip.is_hovered(window) {
                // A press anywhere else ends a grab the bar never heard
                // let go of (the pane hidden mid-drag), so that press's
                // own drag can't also scroll the sheet sideways.
                grab.set(None);
                return;
            }
            cx.stop_propagation();
            let x = event.position.x;
            // A press on the thumb holds it where it was pressed, and one
            // beside it brings the thumb's middle there.
            let held = match shown.contains(&event.position) {
                true => x - shown.left(),
                false => shown.size.width / 2.,
            };
            grab.set(Some(held));
            scroll_to(across.left_at(track, x - held), cx);
        });
    }
    {
        let (grab, scroll_to) = (grab.clone(), scroll_to.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let Some(held) = grab.get() else {
                return;
            };
            if event.pressed_button != Some(MouseButton::Left) {
                grab.set(None);
                return;
            }
            scroll_to(across.left_at(track, event.position.x - held), cx);
        });
    }
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
        if phase == DispatchPhase::Bubble {
            grab.set(None);
        }
    });
    replay::register_probe("hscroll", 0, strip, window, cx);
    replay::register_probe("hscroll-thumb", 0, thumb, window, cx);
    replay::register_probe("hscroll-end", 0, end, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Bounds<Pixels> {
        Bounds::new(point(px(10.), px(0.)), size(px(200.), THICK))
    }

    #[test]
    fn the_thumb_is_the_part_in_view_and_moves_the_view_from_end_to_end() {
        let across = Across {
            from: -20.,
            to: 820.,
            left: -20.,
            span: 420.,
        };
        assert!(across.wider());
        let thumb = across.thumb(track());
        assert_eq!(
            thumb.size.width,
            px(100.),
            "half the content in view, half the track"
        );
        assert_eq!(thumb.left(), px(10.), "at the left end");
        let right = Across {
            left: 400.,
            ..across
        };
        assert_eq!(right.thumb(track()).right(), px(210.), "at the right end");
        assert_eq!(
            across.left_at(track(), px(110.)),
            400.,
            "the thumb at the far end shows the right edge"
        );
        assert_eq!(across.left_at(track(), px(500.)), 400., "and never past it");
        assert_eq!(across.left_at(track(), px(-50.)), -20., "or the left edge");
        assert_eq!(
            across.left_at(track(), px(60.)),
            190.,
            "halfway along, halfway across"
        );
        let fits = Across {
            span: 840.,
            ..across
        };
        assert!(!fits.wider(), "content that fits has no bar");
    }
}
