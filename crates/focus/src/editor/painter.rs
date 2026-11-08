//! Paints compiled rows through `Window::paint_glyph`. Every length comes
//! from the one shaping and is multiplied by `zoom`, so a row paints the
//! same glyphs at every size.

use std::ops::Range;

use gpui::{
    Bounds, Hsla, Pixels, Point, StrikethroughStyle, UnderlineStyle, Window, fill, point, px, size,
};

use super::layout::RowInk;

/// Where a row paints: the top-left of its line box in window pixels, its
/// line height in page units, and the page-to-window scale.
#[derive(Clone, Copy)]
pub struct Place {
    pub origin: Point<Pixels>,
    pub line_height: Pixels,
    pub zoom: f32,
}

/// How a row's text looks.
pub struct Ink {
    pub text: Hsla,
    pub strike: Hsla,
    /// The IME composition's x range on this row.
    pub underline: Option<Range<Pixels>>,
}

pub fn backgrounds(row: &RowInk, at: Place, color: Hsla, window: &mut Window) {
    for x in &row.backgrounds {
        let bounds = Bounds::new(
            point(at.origin.x + x.start * at.zoom, at.origin.y),
            size((x.end - x.start) * at.zoom, at.line_height * at.zoom),
        );
        window.paint_quad(fill(bounds, color));
    }
}

/// One layer per row, as GPUI's `paint_line` uses one per line, so the
/// scene orders the row once instead of once per glyph. The layer reaches a
/// line into the rows above and below. GPUI sorts sprites that share an
/// order by atlas texture, which depends on what was rasterized before, so
/// two touching rows with one order could blend an overlapping descender
/// differently from one launch to the next. Overlapping layers get rising
/// orders instead.
pub fn text(row: &RowInk, font_size: Pixels, at: Place, ink: &Ink, window: &mut Window) {
    let zoom = at.zoom;
    let height = at.line_height * zoom;
    let bounds = Bounds::new(
        point(at.origin.x, at.origin.y - height),
        size(row.width * zoom, height * 3.),
    );
    window.paint_layer(bounds, |window| glyphs(row, font_size, at, ink, window));
}

fn glyphs(row: &RowInk, font_size: Pixels, at: Place, ink: &Ink, window: &mut Window) {
    let zoom = at.zoom;
    let font_size = font_size * zoom;
    let baseline = at.origin.y + row.baseline * zoom;
    let mut x = at.origin.x;
    for glyph in &row.glyphs {
        x += glyph.advance * zoom;
        let origin = point(x, baseline + glyph.rise * zoom);
        let _ = if glyph.emoji {
            window.paint_emoji(origin, glyph.font, glyph.id, font_size)
        } else {
            window.paint_glyph(origin, glyph.font, glyph.id, font_size, ink.text)
        };
    }
    if let Some(stroke) = &row.strike {
        window.paint_strikethrough(
            point(
                at.origin.x + stroke.x.start * zoom,
                at.origin.y + stroke.y * zoom,
            ),
            (stroke.x.end - stroke.x.start) * zoom,
            &StrikethroughStyle {
                thickness: px(zoom),
                color: Some(ink.strike),
            },
        );
    }
    if let Some(x) = &ink.underline {
        window.paint_underline(
            point(
                at.origin.x + x.start * zoom,
                at.origin.y + row.underline_y * zoom,
            ),
            (x.end - x.start) * zoom,
            &UnderlineStyle {
                thickness: px(zoom),
                color: Some(ink.text),
                wavy: false,
            },
        );
    }
}
