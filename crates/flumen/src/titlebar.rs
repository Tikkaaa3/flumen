use std::time::Duration;

use gpui::{
    App, Bounds, Context, DispatchPhase, Entity, IntoElement, MouseMoveEvent, ParentElement,
    Pixels, Styled, Task, Window, WindowControlArea, canvas, div, point, prelude::*, px, white,
};

use crate::platform::{self, GLYPH_CLOSE, GLYPH_MAXIMIZE, GLYPH_MINIMIZE, GLYPH_RESTORE};
use crate::replay;
use crate::report::SplitReport;
use crate::theme::Theme;

pub const HEIGHT: f32 = 32.;
/// The main window's title row: the tab strip, the notes bar's heading
/// and the rail's mark.
pub const MAIN_HEIGHT: f32 = 44.;
const BUTTON_WIDTH: f32 = 44.;
/// How often a lit caption button checks the real pointer is still on it.
const WATCH: Duration = Duration::from_millis(50);

/// The drawn title bar. Each area is tagged with a `WindowControlArea`, and
/// Windows handles the clicks, double-click to maximize, and Snap Layouts
/// through `WM_NCHITTEST`, so there are no click handlers here.
pub fn title_bar(
    title: &'static str,
    resizable: bool,
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .relative()
        .flex()
        .flex_none()
        .h(px(HEIGHT))
        .w_full()
        .bg(theme.chrome)
        .text_color(theme.text)
        .child(
            div()
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .pl(px(14.))
                .text_size(px(12.))
                .window_control_area(WindowControlArea::Drag)
                .child(title),
        )
        .child(caption_buttons(resizable, window, cx, theme))
        .children(top_line(window, theme))
}

/// The one-pixel line along a window's top edge, over what is there. Windows
/// frames the other three sides, and from Windows 11 this one too, so there
/// is none to draw then, nor while the window is maximized. Its parent must
/// be `relative` and start at the window's top.
pub fn top_line(window: &Window, theme: &Theme) -> Option<impl IntoElement + use<>> {
    platform::draws_top_line(platform::windows_build(), window.is_maximized()).then(|| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(1.))
            .bg(theme.line_2)
            .child(replay::probe("top-line", 0))
    })
}

/// Which caption button is lit, kept here rather than by a GPUI `hover`
/// style. A `hover` style on an element without an id never asks for a
/// frame, so the light came with whatever drew the window next, and a
/// button's `WM_NCMOUSELEAVE` leaves GPUI's pointer where it last was, so
/// a button left for outside the window, or for Snap Layouts, stayed lit.
#[derive(Default)]
struct CaptionHover {
    lit: Option<WindowControlArea>,
    /// Each button's bounds in the last frame, in the window.
    bounds: Vec<(WindowControlArea, Bounds<Pixels>)>,
    watch: Option<Task<()>>,
}

impl CaptionHover {
    fn hovered(
        &mut self,
        area: WindowControlArea,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lit = match hovered {
            true => Some(area),
            false if self.lit == Some(area) => None,
            false => self.lit,
        };
        if lit == self.lit {
            return;
        }
        self.lit = lit;
        cx.notify();
        // While a button is lit, it checks the real pointer is still on it,
        // since Windows may tell GPUI nothing when the pointer leaves.
        if lit.is_some() && self.watch.is_none() && !replay::probing(cx) {
            self.watch = Some(cx.spawn_in(window, async move |hover, cx| {
                loop {
                    cx.background_executor().timer(WATCH).await;
                    let still = hover.update_in(cx, |hover, window, cx| {
                        if hover.lit.is_some() && !hover.pointer_on_lit(window) {
                            hover.lit = None;
                            cx.notify();
                        }
                        if hover.lit.is_none() {
                            hover.watch = None;
                        }
                        hover.lit.is_some()
                    });
                    if !matches!(still, Ok(true)) {
                        break;
                    }
                }
            }));
        }
    }

    /// Whether the real pointer is on the lit button. It asks Windows, so
    /// it holds when GPUI heard nothing of the pointer leaving.
    fn pointer_on_lit(&self, window: &Window) -> bool {
        let Some(bounds) = self
            .bounds
            .iter()
            .find(|(area, _)| Some(*area) == self.lit)
            .map(|(_, bounds)| *bounds)
        else {
            return false;
        };
        // A pointer Windows can't report, as on a locked desktop, counts as
        // off the button, so the button goes dark and the 50 ms watch stops.
        let Some((x, y)) = platform::Hwnd::try_of(window).and_then(platform::pointer_in_client)
        else {
            return false;
        };
        let scale = window.scale_factor();
        bounds.contains(&point(px(x as f32 / scale), px(y as f32 / scale)))
    }

    fn place(&mut self, area: WindowControlArea, bounds: Bounds<Pixels>) {
        match self.bounds.iter_mut().find(|(at, _)| *at == area) {
            Some((_, at)) => *at = bounds,
            None => self.bounds.push((area, bounds)),
        }
    }
}

/// Minimize and maximize when `resizable`, then close, at a title bar's
/// right end. Only the button under the pointer is lit, from the frame
/// after the pointer reaches it until it leaves.
pub fn caption_buttons(
    resizable: bool,
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
) -> impl IntoElement {
    let max_glyph = if window.is_maximized() {
        GLYPH_RESTORE
    } else {
        GLYPH_MAXIMIZE
    };
    let hover = window.use_keyed_state("caption-hover", cx, |_, _| CaptionHover::default());
    // A replay moves GPUI's pointer and never the real one, so only outside
    // a replay does the real pointer have to be on the button too.
    let lit = {
        let state = hover.read(cx);
        state
            .lit
            .filter(|_| replay::probing(cx) || state.pointer_on_lit(window))
    };
    div()
        .flex()
        .flex_none()
        .h_full()
        .when(resizable, |bar| {
            bar.child(caption_button(
                WindowControlArea::Min,
                GLYPH_MINIMIZE,
                lit,
                &hover,
                theme,
            ))
            .child(caption_button(
                WindowControlArea::Max,
                max_glyph,
                lit,
                &hover,
                theme,
            ))
        })
        .child(caption_button(
            WindowControlArea::Close,
            GLYPH_CLOSE,
            lit,
            &hover,
            theme,
        ))
        .child(
            canvas(
                |_, _, _| {},
                |_, _, window, cx| {
                    if cx.has_global::<SplitReport>() {
                        window.on_mouse_event(|_: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                SplitReport::pointer_moved(cx);
                            }
                        });
                        SplitReport::caption_done(cx);
                    }
                },
            )
            .size_0(),
        )
}

fn caption_button(
    area: WindowControlArea,
    glyph: &'static str,
    lit: Option<WindowControlArea>,
    hover: &Entity<CaptionHover>,
    theme: &Theme,
) -> impl IntoElement {
    let (name, probe) = match area {
        WindowControlArea::Min => ("min", "caption-min"),
        WindowControlArea::Max => ("max", "caption-max"),
        _ => ("close", "caption-close"),
    };
    let is_lit = lit == Some(area);
    let (hovered, placed) = (hover.clone(), hover.clone());
    div()
        .id(("caption", area as usize))
        .relative()
        .flex()
        .flex_none()
        .w(px(BUTTON_WIDTH))
        .h_full()
        .items_center()
        .justify_center()
        .font_family(crate::ui::caption_face())
        .text_size(px(10.))
        .text_color(theme.muted)
        .window_control_area(area)
        .on_hover(move |on, window, cx| {
            hovered.update(cx, |hover, cx| hover.hovered(area, *on, window, cx));
        })
        .when(is_lit, |button| match area {
            WindowControlArea::Close => button.bg(theme.close_hover()).text_color(white()),
            _ => button.bg(theme.hover),
        })
        .child(glyph)
        .child(replay::probe(probe, 0))
        .child(
            canvas(
                move |bounds, _, cx| placed.update(cx, |hover, _| hover.place(area, bounds)),
                move |_, _, _, cx| SplitReport::caption_painted(cx, name, is_lit),
            )
            .absolute()
            .size_full(),
        )
}
