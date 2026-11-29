//! The toolbar's drawn icons: one set of shapes in a 24-unit box, painted
//! as paths in one stroke weight with round ends, for the Dock, the
//! Ribbon, the undo and zoom buttons, and the settings rows. Each is an SVG
//! path's text, read by `trace`, so a shape is written once and drawn at
//! any size.

use gpui::{
    AnyElement, Bounds, Hsla, PathBuilder, PathStyle, Pixels, Point, StrokeOptions, canvas, point,
    prelude::*, px,
};
use lyon::tessellation::{LineCap, LineJoin};

/// An icon: the path its outline is stroked along, and one it fills.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Glyph {
    pub stroke: &'static str,
    pub fill: &'static str,
}

const fn glyph(stroke: &'static str) -> Glyph {
    Glyph { stroke, fill: "" }
}

const fn filled(stroke: &'static str, fill: &'static str) -> Glyph {
    Glyph { stroke, fill }
}

/// The stroke weight, in the icon's 24 units.
pub const WEIGHT: f32 = 1.7;

pub const HAND: Glyph = glyph(
    "M8 12V6.5a1.5 1.5 0 0 1 3 0V11M11 11V5a1.5 1.5 0 0 1 3 0v6M14 11V6.5a1.5 1.5 0 0 1 3 0V14c0 3.9-2.7 6-6 6-2.4 0-3.7-1.2-5-3l-2-3.2a1.4 1.4 0 0 1 2.3-1.6L8 14",
);
pub const SELECT: Glyph = glyph("M6.5 4.5l11 6.3-5 1.4-2.3 4.8z");
pub const TEXT: Glyph = glyph("M6 6.5h12M12 6.5V19M9.5 19h5");
pub const CARD: Glyph = glyph(
    "M6.5 9h10a1.5 1.5 0 0 1 1.5 1.5v7a1.5 1.5 0 0 1-1.5 1.5h-10A1.5 1.5 0 0 1 5 17.5v-7A1.5 1.5 0 0 1 6.5 9zM8.5 6h10A1.5 1.5 0 0 1 20 7.5V15",
);
pub const DRAW: Glyph = glyph(
    "M3.5 18.5c2.5-2 4-2 5.5 0s3 2 5.5 0M12.5 11.5l5.8-5.8a1.6 1.6 0 0 1 2.3 2.3l-5.8 5.8-3.1.8z",
);
pub const IMAGE: Glyph = glyph(
    "M5 5.5h14a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1v-11a1 1 0 0 1 1-1zM4 16l4.5-4.5 4 4 2.5-2.5L20 18M14 9.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0",
);
pub const PARAGRAPH: Glyph = glyph("M11 19V5M15 19V5M17.5 5H9.5a4 4 0 0 0 0 8H11");
/// A note card: a page with its corner turned down and two lines on it.
pub const NOTE_CARD: Glyph =
    glyph("M6 4.5h8.5l3.5 3.5v11.5H6zM14.5 4.5V8H18M8.5 12h7M8.5 15.5h4.5");
/// Opens what a card shows: an arrow out of a box.
pub const OPEN: Glyph = glyph(
    "M13 5h6v6M19 5l-8 8M17 14v4.5a.5.5 0 0 1-.5.5h-11a.5.5 0 0 1-.5-.5v-11a.5.5 0 0 1 .5-.5H10",
);
pub const HEADING: Glyph = glyph("M7 5.5v13M17 5.5v13M7 12h10");
pub const LIST: Glyph = filled(
    "M10 7h10M10 12h10M10 17h10",
    "M4 7a1.2 1.2 0 1 0 2.4 0a1.2 1.2 0 1 0-2.4 0M4 12a1.2 1.2 0 1 0 2.4 0a1.2 1.2 0 1 0-2.4 0M4 17a1.2 1.2 0 1 0 2.4 0a1.2 1.2 0 1 0-2.4 0",
);
pub const CHECK: Glyph = glyph("M4 7.5l1.8 1.8L9 6M4 16.5l1.8 1.8L9 15M12.5 8h7.5M12.5 17h7.5");
pub const QUOTE: Glyph =
    glyph("M5 17.5c2.2-1 3.5-3 3.5-6.5V7H5v4.5h3.5M13.5 17.5c2.2-1 3.5-3 3.5-6.5V7h-3.5v4.5H17");
pub const BOLD: Glyph =
    glyph("M7.5 5h5.5a3.5 3.5 0 0 1 0 7H7.5zM7.5 12h6.5a3.5 3.5 0 0 1 0 7H7.5z");
pub const ITALIC: Glyph = glyph("M10.5 5H18M6 19h7.5M14.5 5l-5 14");
pub const LINK: Glyph = glyph(
    "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
);
pub const CODE: Glyph = glyph("M9 7.5L4.5 12 9 16.5M15 7.5l4.5 4.5-4.5 4.5");
/// Highlight: a letter over a marker's band, apart from the highlighter pen.
pub const HIGHLIGHT: Glyph = filled("M7.5 15.5L12 4.5l4.5 11M9.2 11.5h5.6", "M4 17.5h16V21H4z");
pub const STRIKE: Glyph = glyph(
    "M5 12h14M15.8 7.6C15.2 5.8 13.8 5 12 5c-2.4 0-4 1.2-4 3 0 1.2.7 2 2 2.6M8.2 16.4c.6 1.8 2 2.6 3.8 2.6 2.4 0 4-1.2 4-3 0-.6-.1-1-.4-1.5",
);
pub const LOCK: Glyph = glyph(
    "M7 11h10a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1zM9 11V8a3 3 0 0 1 6 0v3",
);
pub const PEN: Glyph = glyph("M4.5 19.5l1-4L15.8 5.2a2 2 0 0 1 2.9 2.9L8.5 18.5zM13.8 7.2l3 3");
pub const HIGHLIGHTER: Glyph =
    glyph("M4 20h7M7.5 17l-2 2M7 12.5L15 4.5l4.5 4.5-8 8zM7 12.5l4.5 4.5");
pub const ERASER: Glyph =
    glyph("M4.5 15.5l9-9a2 2 0 0 1 2.8 0l2.7 2.7a2 2 0 0 1 0 2.8L12 19H8zM9 11l5.5 5.5M12 19h8");
pub const STROKE_ERASER: Glyph =
    glyph("M3.5 15c2.5-4 4.5-4 6.5-1.5s4 2.5 6.5-1.5M14.5 4.5l5 5M19.5 4.5l-5 5");
pub const LASSO: Glyph = glyph(
    "M12 4.5c4.4 0 8 2.1 8 4.8S16.4 14 12 14s-8-2.1-8-4.7S7.6 4.5 12 4.5zM7.5 13c-1.2 1.8-.6 3.8 1.5 3.8 1.6 0 2 1.4.5 3.2",
);
pub const RECTANGLE: Glyph = glyph(
    "M5.5 6h13A1.5 1.5 0 0 1 20 7.5v9a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 16.5v-9A1.5 1.5 0 0 1 5.5 6z",
);
pub const DIAMOND: Glyph = glyph("M12 3.8l8.2 8.2-8.2 8.2L3.8 12z");
pub const ELLIPSE: Glyph = glyph("M4 12a8 6 0 1 0 16 0a8 6 0 1 0-16 0");
pub const FRAME: Glyph = glyph("M4 8.5h16v11H4zM4 5h6");
pub const LINE: Glyph = glyph("M5 19L19 5");
pub const ARROW: Glyph = glyph("M5 19L19 5M10.5 5H19v8.5");
pub const UNDO: Glyph = glyph("M9 14.5L4.5 10 9 5.5M4.5 10H14a5.5 5.5 0 0 1 0 11h-3");
pub const REDO: Glyph = glyph("M15 14.5l4.5-4.5L15 5.5M19.5 10H10a5.5 5.5 0 0 0 0 11h3");
pub const ZOOM_IN: Glyph =
    glyph("M4 10.5a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0M15.3 15.3L20 20M8 10.5h5M10.5 8v5");
pub const ZOOM_OUT: Glyph =
    glyph("M4 10.5a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0M15.3 15.3L20 20M8 10.5h5");
pub const FIT: Glyph = glyph("M4 9V5h4M16 5h4v4M20 15v4h-4M8 19H4v-4");
/// Zoom to what is picked: a lens over a box.
pub const ZOOM_TO: Glyph =
    glyph("M4 10.5a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0M15.3 15.3L20 20M8.5 8.5h4v4h-4z");
pub const TRASH: Glyph = glyph("M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12M10.5 10.5v5.5M13.5 10.5v5.5");
pub const PLUS: Glyph = glyph("M12 6v12M6 12h12");
pub const NONE: Glyph = glyph("M5 12a7 7 0 1 0 14 0a7 7 0 1 0-14 0M7.1 16.9l9.8-9.8");
pub const HATCH: Glyph = glyph("M5 5h14v14H5zM5 11l6-6M5 17L17 5M11 19l8-8");
pub const CROSS: Glyph =
    glyph("M5 5h14v14H5zM5 11l6-6M5 17L17 5M11 19l8-8M13 5l6 6M5 7l12 12M5 13l6 6");
pub const SOLID: Glyph = filled("M5 5h14v14H5z", "M5 5h14v14H5z");
/// A line across, for a width or a dash, drawn in that weight or dash.
pub const ACROSS: Glyph = glyph("M5 12h14");
pub const ROUGH_NONE: Glyph = glyph("M5 18c0-7 5-12 13-12");
pub const ROUGH_SOME: Glyph = glyph("M5 18c1-3 2-5 4-6.5s2.5-1.2 4-3S16.5 6 18.5 6");
pub const ROUGH_FULL: Glyph = glyph(
    "M4.5 17c1.5-4 3-2 4.5-5s2.5 1 4-2.5 2.5 0 4.5-3.5M5.5 19.5c2-4 3.5-1 5-4s3 0 4.5-3 2-.5 4-2.5",
);
pub const SHARP: Glyph = glyph("M6 18V6h12");
pub const ROUND: Glyph = glyph("M6 18v-8a4 4 0 0 1 4-4h8");
pub const STRAIGHT: Glyph = glyph("M5 19L19 5");
pub const CURVE: Glyph = glyph("M5 19c0-8 14-6 14-14");
pub const ELBOW: Glyph = glyph("M5 19v-7h14V5");
pub const HEAD_START: Glyph = glyph("M4 12h16M8.5 7.5L4 12l4.5 4.5");
pub const HEAD_END: Glyph = glyph("M4 12h16M15.5 7.5L20 12l-4.5 4.5");
pub const HEAD_BOTH: Glyph = glyph("M4 12h16M8.5 7.5L4 12l4.5 4.5M15.5 7.5L20 12l-4.5 4.5");
pub const GRADIENT_DOWN: Glyph = glyph("M5 5h14v14H5zM12 8.5v7M9 12.5l3 3 3-3");
pub const GRADIENT_RIGHT: Glyph = glyph("M5 5h14v14H5zM8.5 12h7M12.5 9l3 3-3 3");
pub const GRADIENT_TOP_LEFT: Glyph = glyph("M5 5h14v14H5zM8.5 8.5l7 7M15.5 11v4.5H11");
pub const GRADIENT_BOTTOM_LEFT: Glyph = glyph("M5 5h14v14H5zM8.5 15.5l7-7M11 8.5h4.5V13");
pub const BOX: Glyph = glyph("M5 5h14v14H5z");
/// A box's frame: a card, its text in a rounded panel, or plain text.
pub const CARD_FRAME: Glyph =
    glyph("M7 5h10a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3zM8 10.5h8M8 14h5");
pub const PLAIN_FRAME: Glyph = glyph("M5 8h14M5 12h14M5 16h9");
pub const ALIGN_LEFT: Glyph = glyph("M4.5 4v16M7.5 7h11v4h-11zM7.5 14h7v4h-7z");
pub const ALIGN_CENTRE: Glyph = glyph("M12 4v16M6.5 7h11v4h-11zM8.5 14h7v4h-7z");
pub const ALIGN_RIGHT: Glyph = glyph("M19.5 4v16M5.5 7h11v4h-11zM9.5 14h7v4h-7z");
pub const ALIGN_TOP: Glyph = glyph("M4 4.5h16M7 7.5v11h4v-11zM14 7.5v7h4v-7z");
pub const ALIGN_MIDDLE: Glyph = glyph("M4 12h16M7 6h4v12H7zM14 8h4v8h-4z");
pub const ALIGN_BOTTOM: Glyph = glyph("M4 19.5h16M7 5.5h4v11H7zM14 9.5h4v7h-4z");
pub const SPREAD_ACROSS: Glyph = glyph("M4.5 4v16M19.5 4v16M10 8h4v8h-4z");
pub const SPREAD_DOWN: Glyph = glyph("M4 4.5h16M4 19.5h16M8 10h8v4H8z");
pub const TEXT_LEFT: Glyph = glyph("M4 6h16M4 10h10M4 14h16M4 18h10");
pub const TEXT_CENTRE: Glyph = glyph("M4 6h16M7 10h10M4 14h16M7 18h10");
pub const TEXT_RIGHT: Glyph = glyph("M4 6h16M10 10h10M4 14h16M10 18h10");
/// The pen's speed switch: a gauge.
pub const SPEED: Glyph = glyph("M5 16a7 7 0 1 1 14 0M12 16l3.5-4.5");
pub const CHEVRON_DOWN: Glyph = glyph("M7 10l5 5 5-5");
pub const CHEVRON_UP: Glyph = glyph("M7 14l5-5 5 5");
pub const CHEVRON_RIGHT: Glyph = glyph("M10 7l5 5-5 5");
/// The Callout button: a band with a mark before its title line.
pub const CALLOUT: Glyph = filled(
    "M6 5.5h12A1.5 1.5 0 0 1 19.5 7v10a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 17V7A1.5 1.5 0 0 1 6 5.5zM11 10h5.5M8 14.5h8.5",
    "M7.6 10a1.1 1.1 0 1 0 2.2 0a1.1 1.1 0 1 0-2.2 0",
);
/// The Table button: a frame with a header line, a row line, and a
/// column line.
pub const TABLE: Glyph = glyph(
    "M5.5 5h13A1.5 1.5 0 0 1 20 6.5v11a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5v-11A1.5 1.5 0 0 1 5.5 5zM4 9.5h16M4 14.2h16M10 9.5V19",
);
/// A callout's icon for each look: a note, a tip, a warning, danger, and
/// a question.
pub const CALLOUT_NOTE: Glyph = glyph("M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16zM12 11v5M12 8v.01");
pub const CALLOUT_TIP: Glyph = glyph(
    "M9.5 18h5M10.5 21h3M12 3.5a5.5 5.5 0 0 0-3.3 9.9c.5.4.8 1 .8 1.6v.5h5V15c0-.6.3-1.2.8-1.6A5.5 5.5 0 0 0 12 3.5z",
);
pub const CALLOUT_WARNING: Glyph = glyph("M12 4.5L3.5 19h17zM12 10v4M12 16.5v.01");
pub const CALLOUT_DANGER: Glyph =
    glyph("M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16zM9.5 9.5l5 5M14.5 9.5l-5 5");
pub const CALLOUT_QUESTION: Glyph = glyph(
    "M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16zM9.7 9.6a2.4 2.4 0 1 1 3.4 2.2c-.7.3-1.1.9-1.1 1.6v.3M12 16.5v.01",
);
/// A callout a file names `success`, `check`, or `done`: a check.
pub const CALLOUT_CHECK: Glyph = glyph("M4.5 12.8l4.8 4.7L19.5 7.5");

/// How one icon is drawn: its size in pixels, its weight in its 24 units,
/// and a dash in those units.
#[derive(Clone, Copy)]
pub struct Pen {
    pub size: f32,
    pub weight: f32,
    pub dash: Option<[f32; 2]>,
}

impl Pen {
    pub const fn sized(size: f32) -> Pen {
        Pen {
            size,
            weight: WEIGHT,
            dash: None,
        }
    }
}

/// `glyph`, `size` pixels square, in `color`.
pub fn icon(glyph: Glyph, size: f32, color: Hsla) -> AnyElement {
    drawn(glyph, Pen::sized(size), color)
}

/// `glyph` as `pen` draws it.
pub fn drawn(glyph: Glyph, pen: Pen, color: Hsla) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| paint(glyph, pen, color, bounds, window),
    )
    .flex_none()
    .size(px(pen.size))
    .into_any_element()
}

/// Paints `glyph` into `bounds`, its 24 units scaled to the box's width.
pub fn paint(
    glyph: Glyph,
    pen: Pen,
    color: Hsla,
    bounds: Bounds<Pixels>,
    window: &mut gpui::Window,
) {
    let scale = f32::from(bounds.size.width) / 24.;
    let origin = bounds.origin;
    let at = |x: f32, y: f32| point(origin.x + px(x * scale), origin.y + px(y * scale));
    if !glyph.stroke.is_empty() {
        let options = StrokeOptions::default()
            .with_line_width(pen.weight * scale)
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round);
        let mut path =
            PathBuilder::stroke(px(pen.weight * scale)).with_style(PathStyle::Stroke(options));
        if let Some([on, off]) = pen.dash {
            path = path.dash_array(&[px(on * scale), px(off * scale)]);
        }
        trace(glyph.stroke, &mut path, &at, scale);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
    if !glyph.fill.is_empty() {
        let mut path = PathBuilder::fill();
        trace(glyph.fill, &mut path, &at, scale);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

/// Reads an SVG path's text into `path`: moves, lines, horizontal and
/// vertical lines, cubic and quadratic curves with their smooth forms,
/// arcs, and closes, absolute and relative. `at` places a point of the
/// 24-unit box, and `scale` sizes an arc's radii the same way.
pub fn trace(d: &str, path: &mut PathBuilder, at: &dyn Fn(f32, f32) -> Point<Pixels>, scale: f32) {
    let mut tokens = Tokens::new(d);
    let (mut x, mut y) = (0f32, 0f32);
    let (mut start_x, mut start_y) = (0f32, 0f32);
    // The last control point, for a smooth curve's reflection.
    let mut last_cubic: Option<(f32, f32)> = None;
    let mut last_quad: Option<(f32, f32)> = None;
    let mut command = 'M';
    let mut open = false;
    while let Some(next) = tokens.command_or_repeat(command) {
        command = next;
        let rel = command.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0., 0.) };
        let mut cubic = None;
        let mut quad = None;
        match command.to_ascii_uppercase() {
            'M' => {
                let (Some(nx), Some(ny)) = (tokens.number(), tokens.number()) else {
                    return;
                };
                (x, y) = (ox + nx, oy + ny);
                (start_x, start_y) = (x, y);
                path.move_to(at(x, y));
                open = true;
                // Pairs after a move are lines.
                command = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let (Some(nx), Some(ny)) = (tokens.number(), tokens.number()) else {
                    return;
                };
                (x, y) = (ox + nx, oy + ny);
                path.line_to(at(x, y));
            }
            'H' => {
                let Some(nx) = tokens.number() else { return };
                x = ox + nx;
                path.line_to(at(x, y));
            }
            'V' => {
                let Some(ny) = tokens.number() else { return };
                y = oy + ny;
                path.line_to(at(x, y));
            }
            'C' | 'S' => {
                let (ax, ay) = match command.to_ascii_uppercase() {
                    'C' => {
                        let (Some(a), Some(b)) = (tokens.number(), tokens.number()) else {
                            return;
                        };
                        (ox + a, oy + b)
                    }
                    _ => match last_cubic {
                        Some((lx, ly)) => (2. * x - lx, 2. * y - ly),
                        None => (x, y),
                    },
                };
                let (Some(bx), Some(by), Some(nx), Some(ny)) = (
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                ) else {
                    return;
                };
                let (bx, by) = (ox + bx, oy + by);
                (x, y) = (ox + nx, oy + ny);
                path.cubic_bezier_to(at(x, y), at(ax, ay), at(bx, by));
                cubic = Some((bx, by));
            }
            'Q' | 'T' => {
                let (cx, cy) = match command.to_ascii_uppercase() {
                    'Q' => {
                        let (Some(a), Some(b)) = (tokens.number(), tokens.number()) else {
                            return;
                        };
                        (ox + a, oy + b)
                    }
                    _ => match last_quad {
                        Some((lx, ly)) => (2. * x - lx, 2. * y - ly),
                        None => (x, y),
                    },
                };
                let (Some(nx), Some(ny)) = (tokens.number(), tokens.number()) else {
                    return;
                };
                (x, y) = (ox + nx, oy + ny);
                path.curve_to(at(x, y), at(cx, cy));
                quad = Some((cx, cy));
            }
            'A' => {
                let (Some(rx), Some(ry), Some(turn), Some(large), Some(sweep), Some(nx), Some(ny)) = (
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                    tokens.flag(),
                    tokens.flag(),
                    tokens.number(),
                    tokens.number(),
                ) else {
                    return;
                };
                (x, y) = (ox + nx, oy + ny);
                path.arc_to(
                    point(px(rx * scale), px(ry * scale)),
                    px(turn),
                    large,
                    sweep,
                    at(x, y),
                );
            }
            'Z' => {
                if open {
                    path.close();
                    open = false;
                }
                (x, y) = (start_x, start_y);
            }
            _ => return,
        }
        last_cubic = cubic;
        last_quad = quad;
    }
}

/// The numbers and command letters of a path's text.
struct Tokens<'a> {
    text: &'a [u8],
    at: usize,
}

impl<'a> Tokens<'a> {
    fn new(text: &'a str) -> Tokens<'a> {
        Tokens {
            text: text.as_bytes(),
            at: 0,
        }
    }

    fn skip(&mut self) {
        while self
            .text
            .get(self.at)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b',')
        {
            self.at += 1;
        }
    }

    /// The next command letter, or `repeat` again when numbers follow.
    fn command_or_repeat(&mut self, repeat: char) -> Option<char> {
        self.skip();
        let b = *self.text.get(self.at)?;
        if b.is_ascii_alphabetic() {
            self.at += 1;
            Some(b as char)
        } else if repeat.eq_ignore_ascii_case(&'z') {
            None
        } else {
            Some(repeat)
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.at;
        let mut seen_dot = false;
        let mut seen_digit = false;
        if matches!(self.text.get(self.at), Some(b'-' | b'+')) {
            self.at += 1;
        }
        while let Some(&b) = self.text.get(self.at) {
            match b {
                b'0'..=b'9' => seen_digit = true,
                b'.' if !seen_dot => seen_dot = true,
                b'e' | b'E' if seen_digit => {
                    self.at += 1;
                    if matches!(self.text.get(self.at), Some(b'-' | b'+')) {
                        self.at += 1;
                    }
                    continue;
                }
                _ => break,
            }
            self.at += 1;
        }
        if !seen_digit {
            self.at = start;
            return None;
        }
        std::str::from_utf8(&self.text[start..self.at])
            .ok()?
            .parse()
            .ok()
    }

    /// An arc's flag, which may run into the next number unspaced.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let b = *self.text.get(self.at)?;
        self.at += 1;
        match b {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_reads_its_numbers_however_they_are_run_together() {
        let mut tokens = Tokens::new("M4.5 19.5l1-4L15.8 5.2a2 2 0 0 1 2.9 2.9-.3.5");
        assert_eq!(tokens.command_or_repeat('M'), Some('M'));
        assert_eq!(tokens.number(), Some(4.5));
        assert_eq!(tokens.number(), Some(19.5));
        assert_eq!(tokens.command_or_repeat('L'), Some('l'));
        assert_eq!(tokens.number(), Some(1.));
        assert_eq!(tokens.number(), Some(-4.));
        assert_eq!(tokens.command_or_repeat('l'), Some('L'));
        tokens.number();
        tokens.number();
        assert_eq!(tokens.command_or_repeat('L'), Some('a'));
        assert_eq!(
            [tokens.number(), tokens.number(), tokens.number()],
            [Some(2.), Some(2.), Some(0.)]
        );
        assert_eq!([tokens.flag(), tokens.flag()], [Some(false), Some(true)]);
        assert_eq!(
            [
                tokens.number(),
                tokens.number(),
                tokens.number(),
                tokens.number()
            ],
            [Some(2.9), Some(2.9), Some(-0.3), Some(0.5)]
        );
        assert_eq!(tokens.command_or_repeat('a'), None);
    }

    #[test]
    fn every_icon_builds_a_path() {
        let all = [
            HAND,
            SELECT,
            TEXT,
            CARD,
            NOTE_CARD,
            OPEN,
            DRAW,
            IMAGE,
            PARAGRAPH,
            HEADING,
            LIST,
            CHECK,
            QUOTE,
            BOLD,
            ITALIC,
            LINK,
            CODE,
            HIGHLIGHT,
            STRIKE,
            LOCK,
            PEN,
            HIGHLIGHTER,
            ERASER,
            STROKE_ERASER,
            LASSO,
            RECTANGLE,
            DIAMOND,
            ELLIPSE,
            FRAME,
            LINE,
            ARROW,
            UNDO,
            REDO,
            ZOOM_IN,
            ZOOM_OUT,
            FIT,
            PLUS,
            NONE,
            HATCH,
            CROSS,
            SOLID,
            ACROSS,
            ROUGH_NONE,
            ROUGH_SOME,
            ROUGH_FULL,
            SHARP,
            ROUND,
            STRAIGHT,
            CURVE,
            ELBOW,
            HEAD_START,
            HEAD_END,
            HEAD_BOTH,
            GRADIENT_DOWN,
            GRADIENT_RIGHT,
            GRADIENT_TOP_LEFT,
            GRADIENT_BOTTOM_LEFT,
            BOX,
            ALIGN_LEFT,
            ALIGN_CENTRE,
            ALIGN_RIGHT,
            ALIGN_TOP,
            ALIGN_MIDDLE,
            ALIGN_BOTTOM,
            SPREAD_ACROSS,
            SPREAD_DOWN,
            TEXT_LEFT,
            TEXT_CENTRE,
            TEXT_RIGHT,
            SPEED,
            CHEVRON_DOWN,
            CHEVRON_UP,
            CALLOUT_CHECK,
        ];
        assert_ne!(
            HIGHLIGHT, HIGHLIGHTER,
            "highlight and the highlighter differ"
        );
        let at = |x: f32, y: f32| point(px(x), px(y));
        for glyph in all {
            for d in [glyph.stroke, glyph.fill] {
                if d.is_empty() {
                    continue;
                }
                let mut path = PathBuilder::stroke(px(1.));
                trace(d, &mut path, &at, 1.);
                assert!(path.build().is_ok(), "{d}");
            }
        }
    }
}
