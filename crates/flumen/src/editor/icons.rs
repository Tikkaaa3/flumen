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

/// The stroke weight, in the icon's 24 units: 1.6, so about 1.07 px at
/// 16 px, growing with the icon.
pub const WEIGHT: f32 = 1.6;

pub const HAND: Glyph = glyph(
    "M8 12V6.5a1.5 1.5 0 0 1 3 0V11M11 10.5V5a1.5 1.5 0 0 1 3 0v5.5M14 10.5V6.5a1.5 1.5 0 0 1 3 0V13M17 10a1.5 1.5 0 0 1 3 0v5a6 6 0 0 1-6 6h-1.5a6 6 0 0 1-4.8-2.4L4.6 15a1.5 1.5 0 0 1 2.4-1.8l1 1.3",
);
pub const SELECT: Glyph = glyph("M5 4l5.5 15 2.3-6.2L19 10.5z");
pub const TEXT: Glyph = glyph("M5 6.5V4.5h14v2M12 4.5v15M9 19.5h6");
pub const CARD: Glyph = glyph(
    "M5.5 8.5h10a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-6.5a2 2 0 0 1 2-2zM7 8.5V7a2 2 0 0 1 2-2h9.5a2 2 0 0 1 2 2v6.5a2 2 0 0 1-2 2h-1",
);
pub const DRAW: Glyph =
    glyph("M4 20c2.5-.2 3.3-2 5-2M12 17l-3.5 1 1-3.5L18 6a1.8 1.8 0 0 1 2.5 2.5z");
pub const IMAGE: Glyph = glyph(
    "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5zM9 8.4a1.6 1.6 0 1 0 0 3.2 1.6 1.6 0 0 0 0-3.2zM4 17l4.5-4.5 3.5 3.5 3-3 5 5",
);
pub const PARAGRAPH: Glyph = glyph("M17 4h-7a4 4 0 0 0 0 8h3M13 4v16M17 4v16");
/// A note card: a page with its corner turned down and two lines on it.
pub const NOTE_CARD: Glyph =
    glyph("M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5M9 13h6M9 17h4");
/// Opens what a card shows: an arrow out of a box.
pub const OPEN: Glyph = glyph(
    "M13 5h6v6M19 5l-8 8M17 14v4.5a.5.5 0 0 1-.5.5h-11a.5.5 0 0 1-.5-.5v-11a.5.5 0 0 1 .5-.5H10",
);
pub const HEADING: Glyph = glyph("M6 5v14M18 5v14M6 12h12");
pub const LIST: Glyph = glyph("M9 6h11M9 12h11M9 18h11M4.5 6h.2M4.5 12h.2M4.5 18h.2");
pub const CHECK: Glyph = glyph("M3.5 6l1.5 1.5L8 4.5M3.5 16.5L5 18l3-3M12 6h8.5M12 17h8.5");
pub const QUOTE: Glyph = glyph("M5 17v-4a5 5 0 0 1 5-5M14 17v-4a5 5 0 0 1 5-5");
pub const BOLD: Glyph =
    glyph("M7.5 5h5.5a3.5 3.5 0 0 1 0 7H7.5zM7.5 12h6.5a3.5 3.5 0 0 1 0 7H7.5z");
pub const ITALIC: Glyph = glyph("M10.5 5H18M6 19h7.5M14.5 5l-5 14");
pub const LINK: Glyph = glyph(
    "M10.5 13.5a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1.2 1.2M13.5 10.5a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1.2-1.2",
);
pub const CODE: Glyph = glyph("M8.5 7l-5 5 5 5M15.5 7l5 5-5 5");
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
pub const FRAME: Glyph = glyph("M8 3v18M16 3v18M3 8h18M3 16h18");
pub const LINE: Glyph = glyph("M5 19L19 5");
pub const ARROW: Glyph = glyph("M5 19L19 5M10.5 5H19v8.5");
pub const UNDO: Glyph = glyph("M8 5L4 9l4 4M4 9h10a6 6 0 0 1 0 12h-3");
pub const REDO: Glyph = glyph("M16 5l4 4-4 4M20 9H10a6 6 0 0 0 0 12h3");
/// Zoom to what is picked: a lens over a box.
pub const ZOOM_TO: Glyph =
    glyph("M4 10.5a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0M15.3 15.3L20 20M8.5 8.5h4v4h-4z");
pub const TRASH: Glyph = glyph(
    "M4.5 7h15M9.5 7V5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v2M6.5 7l.8 11.2a2 2 0 0 0 2 1.8h5.4a2 2 0 0 0 2-1.8L17.5 7M10 11v5M14 11v5",
);
pub const PLUS: Glyph = glyph("M12 5v14M5 12h14");
/// A close or remove `×`.
pub const CLOSE: Glyph = glyph("M6 6l12 12M18 6L6 18");
/// Two arrows round a circle: turn a card over.
pub const FLIP: Glyph =
    glyph("M4 12a8 8 0 0 1 14-5.3L20 9M20 4v5h-5M20 12a8 8 0 0 1-14 5.3L4 15M4 20v-5h5");
pub const NONE: Glyph = glyph("M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM6.4 17.6L17.6 6.4");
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
pub const CHEVRON_DOWN: Glyph = glyph("M6 9.5l6 6 6-6");
pub const CHEVRON_UP: Glyph = glyph("M6 14.5l6-6 6 6");
pub const CHEVRON_RIGHT: Glyph = glyph("M9.5 6l6 6-6 6");
/// The design's back chevron, before the text row's Done.
pub const CHEVRON_LEFT: Glyph = glyph("M14.5 6l-6 6 6 6");
/// The Callout button: a band with a mark before its title line.
pub const CALLOUT: Glyph = filled(
    "M6 5.5h12A1.5 1.5 0 0 1 19.5 7v10a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 17V7A1.5 1.5 0 0 1 6 5.5zM11 10h5.5M8 14.5h8.5",
    "M7.6 10a1.1 1.1 0 1 0 2.2 0a1.1 1.1 0 1 0-2.2 0",
);
/// The Table button: a frame with a header line, a row line, and a
/// column line.
pub const TABLE: Glyph = glyph(
    "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5zM3.5 10h17M3.5 15h17M10 4.5v15",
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

// The Focus, Study, Tasks and Settings views' icons, as the design draws
// them.
/// Start and Resume: a filled triangle.
pub const PLAY: Glyph = filled("M8 5.5v13l10.5-6.5z", "M8 5.5v13l10.5-6.5z");
pub const PAUSE: Glyph = glyph("M8 5.5v13M16 5.5v13");
/// End session: a filled square.
pub const STOP: Glyph = filled("M7 7h10v10H7z", "M7 7h10v10H7z");
/// Reset the interval: an arrow round to its start.
pub const RESTART: Glyph = glyph("M3 11a9 9 0 1 1 2 7M3 4v7h7");
/// Quiet view: four corners.
pub const EXPAND: Glyph = glyph(
    "M4 9V6a2 2 0 0 1 2-2h3M15 4h3a2 2 0 0 1 2 2v3M20 15v3a2 2 0 0 1-2 2h-3M9 20H6a2 2 0 0 1-2-2v-3",
);
/// The timer's settings: a gear.
pub const GEAR: Glyph = glyph(
    "M21.19 10.55L21.19 13.45L18.75 13.87L18.09 15.45L19.52 17.47L17.47 19.52L15.45 18.09L13.87 18.75L13.45 21.19L10.55 21.19L10.13 18.75L8.55 18.09L6.53 19.52L4.48 17.47L5.91 15.45L5.25 13.87L2.81 13.45L2.81 10.55L5.25 10.13L5.91 8.55L4.48 6.53L6.53 4.48L8.55 5.91L10.13 5.25L10.55 2.81L13.45 2.81L13.87 5.25L15.45 5.91L17.47 4.48L19.52 6.53L18.09 8.55L18.75 10.13ZM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
);
/// A task: a box with a tick out of it.
pub const TASK: Glyph = glyph(
    "M7 4h10a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3zM8.3 12.2l2.5 2.5 4.9-5.2",
);
/// A note page with a folded corner.
pub const NOTE_PAGE: Glyph =
    glyph("M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5M9 13h6M9 17h4");
/// Study: a card over another.
pub const STUDY: Glyph = glyph(
    "M5.5 8.5h10a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-6.5a2 2 0 0 1 2-2zM7 8.5V7a2 2 0 0 1 2-2h9.5a2 2 0 0 1 2 2v6.5a2 2 0 0 1-2 2h-1",
);
/// What AI apps see: a sparkle.
pub const SPARKLE: Glyph =
    glyph("M11 3.5l1.9 5.6L18.5 11l-5.6 1.9L11 18.5l-1.9-5.6L3.5 11l5.6-1.9zM18.5 16v4M16.5 18h4");
pub const MORE: Glyph = glyph("M6 12h.2M12 12h.2M18 12h.2");
/// Edit: a pencil.
pub const EDIT: Glyph = glyph("M4 20l1-4L16.5 4.5a2.1 2.1 0 0 1 3 3L8 19zM14.5 6.5l3 3");
pub const CALENDAR: Glyph = glyph(
    "M6 5h12a2.5 2.5 0 0 1 2.5 2.5V18a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 18V7.5A2.5 2.5 0 0 1 6 5zM3.5 10h17M8 3v4M16 3v4",
);
/// The Focus timer: a stopwatch.
pub const STOPWATCH: Glyph =
    glyph("M12 5.5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15zM12 9v4l2.5 1.5M9.5 2.5h5");
pub const FOLDER: Glyph =
    glyph("M3.5 7a2 2 0 0 1 2-2h4l2 2.2h7a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z");
/// Storage: stacked layers.
pub const LAYERS: Glyph =
    glyph("M12 3.5l8.5 4.5-8.5 4.5L3.5 8zM3.5 12.5l8.5 4.5 8.5-4.5M3.5 16.5L12 21l8.5-4.5");

/// The menus' icons, as the design draws each menu item's: the note,
/// tab, folder, sort, New and filter menus. The paths are the design's own.
/// Some wait for the views that draw the design's icons next.
#[allow(dead_code)]
pub mod menu {
    use super::{Glyph, glyph};

    pub const NOTE: Glyph = glyph(
        "M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5M9 13h6M9 17h4",
    );
    pub const CANVAS: Glyph = glyph(
        "M5 4h5a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM16 4h3a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM5 13h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1zM16 17h3a1 1 0 0 1 1 1v1a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1v-1a1 1 0 0 1 1-1z",
    );
    pub const FILE: Glyph = glyph(
        "M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5M8.5 13.5h7v4h-7z",
    );
    pub const PANEL: Glyph = glyph(
        "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5zM9.5 4.5v15",
    );
    pub const SPLIT: Glyph = glyph(
        "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5zM12 4.5v15",
    );
    pub const TASKS: Glyph = glyph(
        "M7 4h10a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3zM8.3 12.2l2.5 2.5 4.9-5.2",
    );
    pub const SEARCH: Glyph = glyph("M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM16 16l4.5 4.5");
    pub const PLUS: Glyph = glyph("M12 5v14M5 12h14");
    pub const MINUS: Glyph = glyph("M5 12h14");
    pub const CLOSE: Glyph = glyph("M6 6l12 12M18 6L6 18");
    pub const MORE: Glyph = glyph("M6 12h.2M12 12h.2M18 12h.2");
    pub const FOLDER: Glyph =
        glyph("M3.5 7a2 2 0 0 1 2-2h4l2 2.2h7a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z");
    pub const PEN: Glyph = glyph("M4 20l1-4L16.5 4.5a2.1 2.1 0 0 1 3 3L8 19zM14.5 6.5l3 3");
    pub const CHECK: Glyph = glyph("M5 12.5l4.5 4.5L19 7.5");
    pub const STAR: Glyph = glyph(
        "M12.00 3.80L14.29 9.44L20.37 9.88L15.71 13.81L17.17 19.72L12.00 16.50L6.83 19.72L8.29 13.81L3.63 9.88L9.71 9.44Z",
    );
    pub const EXPAND: Glyph = glyph(
        "M4 9V6a2 2 0 0 1 2-2h3M15 4h3a2 2 0 0 1 2 2v3M20 15v3a2 2 0 0 1-2 2h-3M9 20H6a2 2 0 0 1-2-2v-3",
    );
    /// The dot grid, nine dots drawn as `MORE`'s are.
    pub const DOTS: Glyph =
        glyph("M5 5h.2M12 5h.2M19 5h.2M5 12h.2M12 12h.2M19 12h.2M5 19h.2M12 19h.2M19 19h.2");
    pub const TRASH: Glyph = glyph(
        "M4.5 7h15M9.5 7V5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v2M6.5 7l.8 11.2a2 2 0 0 0 2 1.8h5.4a2 2 0 0 0 2-1.8L17.5 7M10 11v5M14 11v5",
    );
    pub const LAYERS: Glyph =
        glyph("M12 3.5l8.5 4.5-8.5 4.5L3.5 8zM3.5 12.5l8.5 4.5 8.5-4.5M3.5 16.5L12 21l8.5-4.5");
    pub const FILTER: Glyph = glyph("M4 5.5h16l-6.2 7.3v5.2l-3.6 1.8v-7z");
    pub const UNDO: Glyph = glyph("M8 5L4 9l4 4M4 9h10a6 6 0 0 1 0 12h-3");
    pub const TAG: Glyph = glyph(
        "M3.5 12.2V5.5a2 2 0 0 1 2-2h6.7l8 8a2 2 0 0 1 0 2.8l-5.7 5.7a2 2 0 0 1-2.8 0zM8 8h.2",
    );
    pub const AI: Glyph = glyph(
        "M11 3.5l1.9 5.6L18.5 11l-5.6 1.9L11 18.5l-1.9-5.6L3.5 11l5.6-1.9zM18.5 16v4M16.5 18h4",
    );
    pub const STUDY: Glyph = glyph(
        "M5.5 8.5h10a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-6.5a2 2 0 0 1 2-2zM7 8.5V7a2 2 0 0 1 2-2h9.5a2 2 0 0 1 2 2v6.5a2 2 0 0 1-2 2h-1",
    );
    pub const FLASH: Glyph =
        glyph("M4 5H20Q22 5 22 7V17Q22 19 20 19H4Q2 19 2 17V7Q2 5 4 5Z M9 12H15 M12 9V15");
    pub const DOWN: Glyph = glyph("M6 9.5l6 6 6-6");
    pub const RIGHT: Glyph = glyph("M9.5 6l6 6-6 6");
    pub const BACK: Glyph = glyph("M14.5 6l-6 6 6 6");
    pub const SETTINGS: Glyph = glyph(
        "M21.19 10.55L21.19 13.45L18.75 13.87L18.09 15.45L19.52 17.47L17.47 19.52L15.45 18.09L13.87 18.75L13.45 21.19L10.55 21.19L10.13 18.75L8.55 18.09L6.53 19.52L4.48 17.47L5.91 15.45L5.25 13.87L2.81 13.45L2.81 10.55L5.25 10.13L5.91 8.55L4.48 6.53L6.53 4.48L8.55 5.91L10.13 5.25L10.55 2.81L13.45 2.81L13.87 5.25L15.45 5.91L17.47 4.48L19.52 6.53L18.09 8.55L18.75 10.13ZM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
    );
    pub const FOCUS: Glyph =
        glyph("M12 5.5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15zM12 9v4l2.5 1.5M9.5 2.5h5");
    pub const CALENDAR: Glyph = glyph(
        "M6 5h12a2.5 2.5 0 0 1 2.5 2.5V18a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 18V7.5A2.5 2.5 0 0 1 6 5zM3.5 10h17M8 3v4M16 3v4",
    );
    pub const IMAGE: Glyph = glyph(
        "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5zM9 8.4a1.6 1.6 0 1 0 0 3.2 1.6 1.6 0 0 0 0-3.2zM4 17l4.5-4.5 3.5 3.5 3-3 5 5",
    );

    // The redesign's further icons, one style with the rest.
    pub const DOC: Glyph =
        glyph("M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5");
    pub const REDO: Glyph = glyph("M16 5l4 4-4 4M20 9H10a6 6 0 0 0 0 12h3");
    pub const LINK: Glyph = glyph(
        "M10.5 13.5a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1.2 1.2M13.5 10.5a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1.2-1.2",
    );
    pub const INFO: Glyph = glyph("M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM12 11v5M12 8h.2");
    pub const BELL: Glyph = glyph("M6 16v-5a6 6 0 0 1 12 0v5l1.5 2h-15zM10 20.5a2 2 0 0 0 4 0");
    pub const KEYBOARD: Glyph = glyph(
        "M5 6h14a2.5 2.5 0 0 1 2.5 2.5v7A2.5 2.5 0 0 1 19 18H5a2.5 2.5 0 0 1-2.5-2.5v-7A2.5 2.5 0 0 1 5 6zM6.5 10h.2M10 10h.2M13.5 10h.2M17 10h.2M7.5 14h9",
    );
    pub const EXPORT: Glyph =
        glyph("M12 15V4M8 8l4-4 4 4M5 14v4a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-4");
    pub const HISTORY: Glyph = glyph("M4 12a8 8 0 1 0 2.5-5.8L4 8.5M4 4v4.5h4.5M12 8v4l3 2");
    pub const CLOCK: Glyph = glyph("M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM12 7.5V12l3 2");
    pub const SUN: Glyph = glyph(
        "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM18.60 12.00L21.00 12.00M16.67 16.67L18.36 18.36M12.00 18.60L12.00 21.00M7.33 16.67L5.64 18.36M5.40 12.00L3.00 12.00M7.33 7.33L5.64 5.64M12.00 5.40L12.00 3.00M16.67 7.33L18.36 5.64",
    );
    pub const MOON: Glyph = glyph("M20 14.5A8.5 8.5 0 1 1 9.5 4 7 7 0 0 0 20 14.5z");
    pub const EYE_OFF: Glyph = glyph(
        "M4 4l16 16M9.9 6.3A9.8 9.8 0 0 1 12 6c5 0 8.5 6 8.5 6a15 15 0 0 1-2.6 3.3M14.5 14.6A3.5 3.5 0 0 1 9.4 9.5M6.5 8.3A15 15 0 0 0 3.5 12s3.5 6 8.5 6c.8 0 1.6-.1 2.3-.4",
    );
    pub const SAVE: Glyph = glyph("M5 4h11l3 3v13H5zM8 4v5h7M8 20v-6h8v6");
    pub const ARROW_RIGHT: Glyph = glyph("M5 12h14M13 6l6 6-6 6");
    pub const FOLDER_PLUS: Glyph = glyph(
        "M3.5 7a2 2 0 0 1 2-2h4l2 2.2h7a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2zM12 10.5v5M9.5 13h5",
    );
    pub const SIDEBAR: Glyph = glyph(
        "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5zM9.5 4.5v15",
    );
    pub const SKIP: Glyph = glyph("M6.5 6v12l8.5-6zM18 6v12");
    pub const STOP: Glyph = glyph("M7 7h10v10H7z");
    pub const PAUSE: Glyph = glyph("M8 5.5v13M16 5.5v13");
    pub const REPEAT: Glyph =
        glyph("M17 3l3 3-3 3M4 11V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3M20 13v2a3 3 0 0 1-3 3H4");
    pub const UP: Glyph = glyph("M6 14.5l6-6 6 6");
    /// Two chevrons meeting: fold every folder.
    pub const COLLAPSE: Glyph = glyph("M7 4.5l5 5 5-5M7 19.5l5-5 5 5");
    pub const HAND: Glyph = glyph(
        "M8 12V6.5a1.5 1.5 0 0 1 3 0V11M11 10.5V5a1.5 1.5 0 0 1 3 0v5.5M14 10.5V6.5a1.5 1.5 0 0 1 3 0V13M17 10a1.5 1.5 0 0 1 3 0v5a6 6 0 0 1-6 6h-1.5a6 6 0 0 1-4.8-2.4L4.6 15a1.5 1.5 0 0 1 2.4-1.8l1 1.3",
    );
    pub const CURSOR: Glyph = glyph("M5 4l5.5 15 2.3-6.2L19 10.5z");
    pub const TEXT: Glyph = glyph("M5 6.5V4.5h14v2M12 4.5v15M9 19.5h6");
    pub const DRAW: Glyph =
        glyph("M4 20c2.5-.2 3.3-2 5-2M12 17l-3.5 1 1-3.5L18 6a1.8 1.8 0 0 1 2.5 2.5z");
    pub const PAGE: Glyph = glyph(
        "M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5M9 13h6M9 17h4",
    );
    pub const SPACE: Glyph = glyph(
        "M5 4h5a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM16 4h3a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM5 13h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1zM16 17h3a1 1 0 0 1 1 1v1a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1v-1a1 1 0 0 1 1-1z",
    );
    pub const PDF: Glyph = glyph(
        "M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5M8.5 13.5h7v4h-7z",
    );
    pub const TIMER: Glyph =
        glyph("M12 5.5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15zM12 9v4l2.5 1.5M9.5 2.5h5");
    pub const GEAR: Glyph = glyph(
        "M21.19 10.55L21.19 13.45L18.75 13.87L18.09 15.45L19.52 17.47L17.47 19.52L15.45 18.09L13.87 18.75L13.45 21.19L10.55 21.19L10.13 18.75L8.55 18.09L6.53 19.52L4.48 17.47L5.91 15.45L5.25 13.87L2.81 13.45L2.81 10.55L5.25 10.13L5.91 8.55L4.48 6.53L6.53 4.48L8.55 5.91L10.13 5.25L10.55 2.81L13.45 2.81L13.87 5.25L15.45 5.91L17.47 4.48L19.52 6.53L18.09 8.55L18.75 10.13ZM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
    );
    pub const CARDS: Glyph = glyph(
        "M5.5 8.5h10a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-6.5a2 2 0 0 1 2-2zM7 8.5V7a2 2 0 0 1 2-2h9.5a2 2 0 0 1 2 2v6.5a2 2 0 0 1-2 2h-1",
    );
    pub const FIT: Glyph = glyph(
        "M4 9V6a2 2 0 0 1 2-2h3M15 4h3a2 2 0 0 1 2 2v3M20 15v3a2 2 0 0 1-2 2h-3M9 20H6a2 2 0 0 1-2-2v-3",
    );
    pub const QUOTE: Glyph = glyph("M5 17v-4a5 5 0 0 1 5-5M14 17v-4a5 5 0 0 1 5-5");
    pub const LIST: Glyph = glyph("M9 6h11M9 12h11M9 18h11M4.5 6h.2M4.5 12h.2M4.5 18h.2");
    pub const CHECKLIST: Glyph = glyph("M3.5 6l1.5 1.5L8 4.5M3.5 16.5L5 18l3-3M12 6h8.5M12 17h8.5");
    pub const TABLE: Glyph = glyph(
        "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5zM3.5 10h17M3.5 15h17M10 4.5v15",
    );
    pub const CODE: Glyph = glyph("M8.5 7l-5 5 5 5M15.5 7l5 5-5 5");
    pub const HEADING: Glyph = glyph("M6 5v14M18 5v14M6 12h12");
    pub const PILCROW: Glyph = glyph("M17 4h-7a4 4 0 0 0 0 8h3M13 4v16M17 4v16");
    pub const FLIP: Glyph =
        glyph("M4 12a8 8 0 0 1 14-5.3L20 9M20 4v5h-5M20 12a8 8 0 0 1-14 5.3L4 15M4 20v-5h5");
    pub const SPARKLE: Glyph = glyph(
        "M11 3.5l1.9 5.6L18.5 11l-5.6 1.9L11 18.5l-1.9-5.6L3.5 11l5.6-1.9zM18.5 16v4M16.5 18h4",
    );
    pub const MINUS_ZOOM: Glyph =
        glyph("M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM16 16l4.5 4.5M11 8.5v5M8.5 11h5");
    pub const PLAY: Glyph = super::filled("M8 5.5v13l10.5-6.5z", "M8 5.5v13l10.5-6.5z");

    /// The design's stroke weight for its menu icons, in 24 units; the
    /// `...` is drawn heavier, as dots.
    pub const WEIGHT: f32 = super::WEIGHT;
    pub const MORE_WEIGHT: f32 = 2.6;
}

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

/// `glyph`, `size` pixels square, in the text colour of the element it
/// is drawn in, read as it paints: a control's hover and selected text
/// colours reach the icon too.
pub fn inked(glyph: Glyph, size: f32) -> AnyElement {
    // The `...` and the dot grid's dots are drawn heavier, so they read.
    let weight = match glyph == MORE || glyph == menu::MORE || glyph == menu::DOTS {
        true => menu::MORE_WEIGHT,
        false => WEIGHT,
    };
    let pen = Pen {
        size,
        weight,
        dash: None,
    };
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let color = window.text_style().color;
            paint(glyph, pen, color, bounds, window)
        },
    )
    .flex_none()
    .size(px(size))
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
