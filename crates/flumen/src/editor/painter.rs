//! Paints compiled rows through `Window::paint_glyph`. Every length comes
//! from the one shaping and is multiplied by `zoom`, so a row paints the
//! same glyphs at every size.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Corners, FontId, GlyphId, Hsla, Pixels, Point, StrikethroughStyle, UnderlineStyle,
    Window, fill, point, px, size,
};

use super::layout::{Chip, RowInk};

/// Where a row paints: the top-left of its line box in window pixels, its
/// line height in page units, and the page-to-window scale.
#[derive(Clone, Copy)]
pub struct Place {
    pub origin: Point<Pixels>,
    pub line_height: Pixels,
    pub zoom: f32,
    /// The scale glyphs rasterize at, which is `zoom` except during a pinch
    /// on a canvas.
    pub text_zoom: f32,
}

/// How a row's text looks.
pub struct Ink<'a> {
    pub text: Hsla,
    pub strike: Hsla,
    /// The IME composition's x range on this row.
    pub underline: Option<Range<Pixels>>,
    /// Each link's x range on this row and its colour, underlined.
    pub links: &'a [(Range<Pixels>, Hsla)],
    /// The x ranges of links to notes deleted for good, struck through in
    /// `strike`.
    pub struck: &'a [Range<Pixels>],
    /// The x ranges of text with the strikethrough mark, struck through in
    /// `text`.
    pub strikes: &'a [Range<Pixels>],
    /// Colours by byte of the block's text, sorted and disjoint. A glyph
    /// outside them, or from a byte past a range left over from older
    /// text, takes `text`.
    pub colors: &'a [(Range<u32>, Hsla)],
}

impl Ink<'_> {
    fn color_at(&self, byte: u32) -> Hsla {
        let ix = self.colors.partition_point(|(bytes, _)| bytes.end <= byte);
        match self.colors.get(ix) {
            Some((bytes, color)) if bytes.start <= byte => *color,
            _ => self.text,
        }
    }
}

/// The highlight mark behind `xs` of a row, in `color`: from a little
/// above the capitals down past the descenders, with rounded corners, so
/// lines in a row of highlights don't touch.
pub fn highlight(
    row: &RowInk,
    font_size: Pixels,
    at: Place,
    xs: &[Range<Pixels>],
    color: Hsla,
    window: &mut Window,
) {
    let zoom = at.zoom;
    let top = at.origin.y + (row.baseline - font_size * 0.95) * zoom;
    let height = font_size * 1.25 * zoom;
    for x in xs {
        let bounds = Bounds::new(
            point(at.origin.x + (x.start - px(1.)) * zoom, top),
            size((x.end - x.start + px(2.)) * zoom, height),
        );
        window.paint_quad(fill(bounds, color).corner_radii(px(2.) * zoom));
    }
}

/// How far an inline code chip reaches past its text at each true end, and
/// how round those ends are, in page units.
pub const CHIP_PAD: Pixels = px(3.);
pub const CHIP_RADIUS: Pixels = px(3.);

/// The span of inline code a chip covers on its row, from the text's left
/// edge: its text, `CHIP_PAD` wider at each true end, and its top and
/// height from the line box's top, as tall as a highlight.
pub fn chip_box(row: &RowInk, chip: &Chip, font_size: Pixels) -> (Range<Pixels>, Pixels, Pixels) {
    let pad = |open: bool| if open { px(0.) } else { CHIP_PAD };
    let x = chip.x.start - pad(chip.from_before)..chip.x.end + pad(chip.to_next);
    (x, row.baseline - font_size * 0.95, font_size * 1.25)
}

/// Inline code behind a row, as rounded chips. A chip that wraps is
/// square where it goes on to the next row or comes from the one before.
pub fn chips(row: &RowInk, font_size: Pixels, at: Place, color: Hsla, window: &mut Window) {
    let zoom = at.zoom;
    for chip in &row.backgrounds {
        let (x, top, height) = chip_box(row, chip, font_size);
        let bounds = Bounds::new(
            point(at.origin.x + x.start * zoom, at.origin.y + top * zoom),
            size((x.end - x.start) * zoom, height * zoom),
        );
        let round = |open: bool| if open { px(0.) } else { CHIP_RADIUS * zoom };
        let corners = Corners {
            top_left: round(chip.from_before),
            bottom_left: round(chip.from_before),
            top_right: round(chip.to_next),
            bottom_right: round(chip.to_next),
        };
        window.paint_quad(fill(bounds, color).corner_radii(corners));
    }
}

/// How long one frame may spend painting rows with glyphs not painted
/// before at their size. GPUI rasterizes a glyph inside the frame that
/// first paints it, so a zoom to a new step or a scroll into new text
/// could spend 10 ms on it at once. Past the budget, such a row paints as
/// a bar and fills in over the next frames, as new ink does.
pub const RASTER_BUDGET: Duration = Duration::from_millis(1);

/// The glyphs painted so far at each size, and this frame's budget for new
/// ones. GPUI keeps a glyph's raster for the window's life, and Flumen
/// paints on one thread, so one set serves every frame.
#[derive(Default)]
struct Raster {
    seen: HashSet<(FontId, GlyphId, u32)>,
    /// Set by `begin_frame`; `None` paints every row, as tests do.
    budget: Option<Duration>,
    /// When the frame's budget ends, from its first new row.
    until: Option<Instant>,
    deferred: bool,
}

thread_local! {
    static RASTER: RefCell<Raster> = RefCell::new(Raster::default());
}

/// Starts a frame's budget for new glyphs.
pub fn begin_frame(budget: Duration) {
    RASTER.with_borrow_mut(|raster| {
        raster.budget = Some(budget);
        raster.until = None;
        raster.deferred = false;
    });
}

/// Ends the frame's budget, and says whether a row waited for the next.
pub fn end_frame() -> bool {
    RASTER.with_borrow_mut(|raster| {
        raster.budget = None;
        raster.deferred
    })
}

/// Whether `row` may paint its glyphs at `size` this frame: always when
/// they were all painted at that size before, and otherwise while the
/// frame's budget lasts, at least one row a frame.
fn may_paint(row: &RowInk, size: Pixels) -> bool {
    let size = f32::from(size).to_bits();
    RASTER.with_borrow_mut(|raster| {
        let new = |raster: &Raster| {
            row.glyphs
                .iter()
                .any(|glyph| !raster.seen.contains(&(glyph.font, glyph.id, size)))
        };
        if !new(raster) {
            return true;
        }
        if let (Some(budget), now) = (raster.budget, Instant::now()) {
            match raster.until {
                None => raster.until = Some(now + budget),
                Some(until) if now >= until => {
                    raster.deferred = true;
                    return false;
                }
                Some(_) => {}
            }
        }
        for glyph in &row.glyphs {
            raster.seen.insert((glyph.font, glyph.id, size));
        }
        true
    })
}

/// One layer per row, as GPUI's `paint_line` uses one per line, so the
/// scene orders the row once instead of once per glyph. The layer reaches a
/// line into the rows above and below. GPUI sorts sprites that share an
/// order by atlas texture, which depends on what was rasterized before, so
/// two touching rows with one order could blend an overlapping descender
/// differently from one launch to the next. Overlapping layers get rising
/// orders instead.
///
/// A row whose new glyphs must wait for the next frame paints as a bar.
pub fn text(row: &RowInk, font_size: Pixels, at: Place, ink: &Ink, window: &mut Window) {
    if !may_paint(row, font_size * at.text_zoom) {
        bar(row, font_size, at, ink.text, window);
        return;
    }
    let zoom = at.zoom;
    let height = at.line_height * zoom;
    let bounds = Bounds::new(
        point(at.origin.x, at.origin.y - height),
        size(row.width * zoom, height * 3.),
    );
    window.paint_layer(bounds, |window| glyphs(row, font_size, at, ink, window));
}

/// A row's text as one bar in `color` as wide as the row, rounded at its
/// ends, where its lowercase letters would stand: from half the font size
/// above the baseline down to it.
pub fn bar(row: &RowInk, font_size: Pixels, at: Place, color: Hsla, window: &mut Window) {
    if row.width <= px(0.) {
        return;
    }
    let zoom = at.zoom;
    let height = font_size * 0.5 * zoom;
    let bounds = Bounds::new(
        point(at.origin.x, at.origin.y + row.baseline * zoom - height),
        size(row.width * zoom, height),
    );
    window.paint_quad(fill(bounds, color).corner_radii(height / 2.));
}

fn glyphs(row: &RowInk, font_size: Pixels, at: Place, ink: &Ink, window: &mut Window) {
    let zoom = at.zoom;
    // Through the middle of the lowercase letters, as a done line's strike.
    let struck_y = at.origin.y + (row.baseline - font_size * 0.3) * zoom;
    let font_size = font_size * at.text_zoom;
    let baseline = at.origin.y + row.baseline * zoom;
    let mut x = at.origin.x;
    for glyph in &row.glyphs {
        x += glyph.advance * zoom;
        let origin = point(x, baseline + glyph.rise * zoom);
        let _ = if glyph.emoji {
            window.paint_emoji(origin, glyph.font, glyph.id, font_size)
        } else {
            window.paint_glyph(
                origin,
                glyph.font,
                glyph.id,
                font_size,
                ink.color_at(glyph.byte),
            )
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
    for x in ink.strikes {
        window.paint_strikethrough(
            point(at.origin.x + x.start * zoom, struck_y),
            (x.end - x.start) * zoom,
            &StrikethroughStyle {
                thickness: px(zoom),
                color: Some(ink.text),
            },
        );
    }
    for x in ink.struck {
        window.paint_strikethrough(
            point(at.origin.x + x.start * zoom, struck_y),
            (x.end - x.start) * zoom,
            &StrikethroughStyle {
                thickness: px(zoom),
                color: Some(ink.strike),
            },
        );
    }
    for (x, color) in ink.links {
        window.paint_underline(
            point(
                at.origin.x + x.start * zoom,
                at.origin.y + row.underline_y * zoom,
            ),
            (x.end - x.start) * zoom,
            // The design's soft underline: the link's colour at 45%.
            &UnderlineStyle {
                thickness: px(zoom),
                color: Some(color.opacity(0.45)),
                wavy: false,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::layout::GlyphInk;

    fn row(ids: &[u32]) -> RowInk {
        RowInk {
            glyphs: ids
                .iter()
                .map(|&id| GlyphInk {
                    font: FontId(1),
                    id: GlyphId(id),
                    advance: px(8.),
                    rise: px(0.),
                    emoji: false,
                    byte: id,
                })
                .collect(),
            ..RowInk::default()
        }
    }

    #[test]
    fn new_glyphs_past_the_budget_wait_for_the_next_frame() {
        let (a, b) = (row(&[1, 2]), row(&[3]));
        begin_frame(Duration::ZERO);
        assert!(
            may_paint(&a, px(16.)),
            "the first row with new glyphs always paints"
        );
        assert!(
            !may_paint(&b, px(16.)),
            "with the budget spent, the next new row waits"
        );
        assert!(
            may_paint(&row(&[2, 1]), px(16.)),
            "glyphs painted before paint any time"
        );
        assert!(end_frame(), "the frame says a row waited");

        begin_frame(Duration::ZERO);
        assert!(
            may_paint(&b, px(16.)),
            "the waiting row paints first on the next frame"
        );
        assert!(
            !may_paint(&a, px(20.)),
            "the same glyphs at a new size are new"
        );
        assert!(end_frame());

        begin_frame(Duration::from_secs(60));
        assert!(may_paint(&a, px(20.)) && may_paint(&row(&[4]), px(20.)));
        assert!(!end_frame(), "within the budget no row waits");
        assert!(
            may_paint(&row(&[5]), px(20.)),
            "outside a frame every row paints"
        );
    }

    #[test]
    fn a_glyph_takes_the_colour_of_the_range_holding_its_byte() {
        let [text, red, blue] = [gpui::black(), gpui::red(), gpui::blue()];
        let colors = [(2..4, red), (4..5, blue), (8..20, red)];
        let ink = Ink {
            text,
            strike: text,
            underline: None,
            links: &[],
            struck: &[],
            strikes: &[],
            colors: &colors,
        };
        let at: Vec<Hsla> = [0, 1, 2, 3, 4, 5, 7, 8, 19, 20, 99]
            .map(|byte| ink.color_at(byte))
            .into();
        assert_eq!(
            at,
            [text, text, red, red, blue, text, text, red, red, text, text],
            "ranges are half open, and a byte past every range keeps the text colour"
        );
        let plain = Ink { colors: &[], ..ink };
        assert_eq!(plain.color_at(3), text);
    }
}
