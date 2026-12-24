//! Visual canvas exporter: turns a settled canvas `Frame` into a crisp,
//! self-contained SVG or a full-canvas PNG (via `resvg` + `tiny-skia`).
//!
//! Preserves everything shown on a note space: text boxes, inline formatting,
//! headings, lists, checklists, syntax-highlighted code blocks, flashcards,
//! box borders and backgrounds, embedded images, freehand ink (including
//! variable-width pen strokes), `roughr` shapes with fills, hatching, and
//! gradients, frames with their titles, and connectors with arrowheads and
//! labels.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::{Arc, OnceLock};

use ::image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};
use base64::Engine as _;
use flumen_model::{
    Block, BlockKind, BoxFill, CodeLang, Document, Fill, GradientDir, ImageHash, Mark, Marker,
    Shape, Stroke, Tint,
};
use gpui::{Bounds, FontWeight, Hsla, Pixels, TextRun, WindowTextSystem, font, px};
use resvg::{tiny_skia, usvg};

use super::connect::{self, ExportLine};
use super::drawings::place_document;
use super::drawn;
use super::embed::CardShows;
use super::image::upright;
use super::ink;
use super::layout::{BlockLayout, RowInk};
use super::painter;
use super::picks::placed_shape;
use super::surface::{
    BOX_FILL_ALPHA, CARD_BELOW_SIZE, CARD_FADE, CARD_LETTER_SIZE, CARD_LETTER_X, CARD_RADIUS,
    CARD_TINT_ALPHA, CardLook, Column, FRAME_FILL_ALPHA, FRAME_RADIUS, FRAME_TAB_ALPHA,
    FRAME_TAB_RADIUS, FRAME_TINT_ALPHA, FRAME_TITLE_SIZE, Frame, LINE_LABEL_HEIGHT, LINE_LABEL_PAD,
    LINE_LABEL_SIZE, PANEL_RADIUS, PagePoint, PageRect, frame_title_band,
};
use crate::highlight::{self, Span};
use crate::platform::{MONO_FONT, PICTURE_FONT, SVG_FONTS, UI_FONT};
use crate::theme::Theme;

/// Breathing room around the exported canvas content, in canvas units.
const EXPORT_PAD: f32 = 24.0;
/// Pixels per canvas unit for PNG export before any cap scaling.
const PNG_SCALE: f32 = 2.0;
/// Longest side of an exported PNG in pixels; larger canvases scale down.
const MAX_PNG_SIDE: u32 = 8192;
/// Default dimensions when exporting an empty canvas.
const EMPTY_SIZE: [f32; 2] = [320.0, 200.0];
/// Steps per semicircular end cap on a variable-width pen stroke outline.
const CAP_STEPS: usize = 6;

/// Background and adaptive palette choice for visual canvas export.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum CanvasBackground {
    /// White paper background with the light theme's dark ink and accents.
    #[default]
    Light,
    /// Dark canvas background with the dark theme's light ink and accents.
    Dark,
    /// No background fill, using the light theme's dark ink for clarity on
    /// documents, slides, and light viewers.
    Transparent,
}

impl CanvasBackground {
    pub const ALL: [CanvasBackground; 3] = [
        CanvasBackground::Light,
        CanvasBackground::Dark,
        CanvasBackground::Transparent,
    ];

    pub fn key(self) -> &'static str {
        match self {
            CanvasBackground::Light => "light",
            CanvasBackground::Dark => "dark",
            CanvasBackground::Transparent => "transparent",
        }
    }

    fn theme(self) -> Theme {
        match self {
            CanvasBackground::Light | CanvasBackground::Transparent => Theme::light(),
            CanvasBackground::Dark => Theme::dark(),
        }
    }
}

/// Exports `document` as a self-contained SVG string, laying out every block
/// with `text_system` so wrapped lines, cards, code blocks, and anchored ink
/// match the editor.
pub fn canvas_svg(
    document: &Document,
    text_system: &WindowTextSystem,
    background: CanvasBackground,
    cards: &CardsShown,
    image_bytes: impl Fn(ImageHash) -> Option<Vec<u8>>,
) -> String {
    let frame = place_document(document, text_system);
    svg_and_bounds(
        document,
        &frame,
        text_system,
        background,
        cards,
        image_bytes,
    )
    .0
}

/// What each note card shows, by the note it shows; a card to a note not
/// here shows "Note card" alone.
pub type CardsShown = HashMap<flumen_model::SpaceId, CardShows>;

/// Exports `document` as a full-canvas PNG by rendering `canvas_svg` through
/// `resvg` + `tiny-skia`.
pub fn canvas_png(
    document: &Document,
    text_system: &WindowTextSystem,
    background: CanvasBackground,
    cards: &CardsShown,
    image_bytes: impl Fn(ImageHash) -> Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let svg = canvas_svg(document, text_system, background, cards, image_bytes);
    svg_to_png_with_bg(&svg, background)
}

/// A canvas drawn to fit a size: the PNG, its pixel size, the pixels per
/// canvas unit, and the canvas rectangle it shows (`[x, y, width, height]`).
pub struct FitPng {
    pub png: Vec<u8>,
    pub pixels: [u32; 2],
    pub scale: f32,
    pub bounds: [f32; 4],
}

/// Renders `document` as `canvas_png` does, but with its longest side at
/// most `max_side` pixels. It is never drawn larger than the 2x export.
pub fn canvas_png_fit(
    document: &Document,
    text_system: &WindowTextSystem,
    background: CanvasBackground,
    cards: &CardsShown,
    image_bytes: impl Fn(ImageHash) -> Option<Vec<u8>>,
    max_side: u32,
) -> Result<FitPng, String> {
    let frame = place_document(document, text_system);
    let (svg, bounds) = svg_and_bounds(
        document,
        &frame,
        text_system,
        background,
        cards,
        image_bytes,
    );
    let (png, pixels, scale) = svg_to_png_sized(&svg, background, max_side)?;
    Ok(FitPng {
        png,
        pixels,
        scale,
        bounds,
    })
}

fn svg_to_png_with_bg(svg: &str, background: CanvasBackground) -> Result<Vec<u8>, String> {
    svg_to_png_sized(svg, background, MAX_PNG_SIDE).map(|(png, _, _)| png)
}

/// The PNG, its pixel size, and its pixels per SVG unit.
fn svg_to_png_sized(
    svg: &str,
    background: CanvasBackground,
    max_side: u32,
) -> Result<(Vec<u8>, [u32; 2], f32), String> {
    let max_side = max_side.clamp(1, MAX_PNG_SIDE);
    let options = usvg::Options {
        fontdb: system_fontdb(),
        font_family: PICTURE_FONT.to_owned(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &options)
        .map_err(|err| format!("failed to parse exported SVG: {err}"))?;
    let size = tree.size();
    let width_units = size.width().max(1.0);
    let height_units = size.height().max(1.0);
    let longest = width_units.max(height_units);
    let scale = if longest * PNG_SCALE > max_side as f32 {
        max_side as f32 / longest
    } else {
        PNG_SCALE
    };
    let width = ((width_units * scale).ceil() as u32).clamp(1, max_side);
    let height = ((height_units * scale).ceil() as u32).clamp(1, max_side);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| format!("invalid PNG dimensions {width}x{height}"))?;
    // Pre-fill opaque backgrounds so a fractional downscaled `ceil()` pixel on
    // the right/bottom edge never shows a 1px semi-transparent fringe.
    if background != CanvasBackground::Transparent {
        let rgba = background.theme().surface.to_rgb();
        let color = tiny_skia::Color::from_rgba(
            rgba.r.clamp(0.0, 1.0),
            rgba.g.clamp(0.0, 1.0),
            rgba.b.clamp(0.0, 1.0),
            1.0,
        )
        .unwrap_or(tiny_skia::Color::WHITE);
        pixmap.fill(color);
    }
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let png = pixmap
        .encode_png()
        .map_err(|err| format!("failed to encode PNG: {err}"))?;
    Ok((png, [width, height], scale))
}

/// Cached system font database so repeated PNG exports don't re-scan Windows
/// fonts on every save.
fn system_fontdb() -> Arc<usvg::fontdb::Database> {
    static FONTDB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTDB
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            // A Mac has a font with a box for every character there is. The
            // renderer would take it for one it finds nowhere else, and for
            // the rest of the line too.
            #[cfg(target_os = "macos")]
            {
                let boxes = |face: &&usvg::fontdb::FaceInfo| {
                    face.families
                        .iter()
                        .any(|(name, _)| name.ends_with("LastResort"))
                };
                let boxes: Vec<_> = db.faces().filter(boxes).map(|face| face.id).collect();
                for id in boxes {
                    db.remove_face(id);
                }
            }
            db.set_sans_serif_family(PICTURE_FONT);
            db.set_monospace_family(MONO_FONT);
            Arc::new(db)
        })
        .clone()
}

/// One vector item in the bare-canvas overlay layer, painted in `seq` order.
enum CanvasOverlay<'a> {
    Stroke {
        stroke: &'a Stroke,
        origin: PagePoint,
    },
    Shape {
        shape: &'a Shape,
        placed: drawn::Placed,
        sketch: super::sketch::Sketch,
    },
    Line(ExportLine),
}

struct LineLabel {
    text: String,
    middle: [f32; 2],
    width: f32,
    color: Hsla,
}

/// A frame as the export paints it, under everything: its rectangle, its
/// shape for the look, and how wide its title runs.
struct FrameArt<'a> {
    shape: &'a Shape,
    rect: Bounds<Pixels>,
    title_width: f32,
}

/// Exports `document` from an already-settled `Frame` as a self-contained SVG.
/// The SVG, and the canvas rectangle it shows (`[x, y, width, height]`).
fn svg_and_bounds(
    document: &Document,
    frame: &Frame,
    text_system: &WindowTextSystem,
    background: CanvasBackground,
    cards: &CardsShown,
    image_bytes: impl Fn(ImageHash) -> Option<Vec<u8>>,
) -> (String, [f32; 4]) {
    let theme = background.theme();
    let boxes = frame.boxes();

    // Gather every stroke, the bare canvas's and that on a box's text alike,
    // shapes, and connectors into a unified seq-sorted overlay layer, as the
    // editor paints them.
    let mut overlays: Vec<(u64, CanvasOverlay<'_>)> = Vec::new();
    let mut labels: Vec<LineLabel> = Vec::new();

    for stroke in document.strokes() {
        let Some(origin) = ink::origin_of(frame, stroke.anchor()) else {
            continue;
        };
        overlays.push((
            stroke.seq(),
            CanvasOverlay::Stroke {
                stroke,
                origin: origin.at,
            },
        ));
    }

    let mut frames: Vec<FrameArt<'_>> = Vec::new();
    for shape in document.shapes() {
        let Some(placed) = placed_shape(frame, shape) else {
            continue;
        };
        if shape.kind().is_frame() {
            let [l, t, r, b] = placed.bounds();
            if let Some(rect) = PageRect::around([PagePoint::new(l, t), PagePoint::new(r, b)]) {
                let title_width = match shape.title() {
                    "" => 0.,
                    title => measure_text_width(title, FRAME_TITLE_SIZE, text_system),
                };
                frames.push(FrameArt {
                    shape,
                    rect: rect.bounds(),
                    title_width,
                });
            }
            continue;
        }
        let sketch = drawn::sketch_of(shape, &placed, false);
        overlays.push((
            shape.seq(),
            CanvasOverlay::Shape {
                shape,
                placed,
                sketch,
            },
        ));
    }

    for line in connect::export_lines(frame, document) {
        if !line.label.is_empty() {
            let label_width = measure_label_width(&line.label, text_system);
            labels.push(LineLabel {
                text: line.label.clone(),
                middle: line.middle,
                width: label_width + f32::from(LINE_LABEL_PAD) * 2.0,
                color: theme.ink(line.color),
            });
        }
        let seq = line.seq;
        overlays.push((seq, CanvasOverlay::Line(line)));
    }
    overlays.sort_by_key(|(seq, _)| *seq);
    frames.sort_by_key(|art| art.shape.seq());

    // Compute tight content bounds across every box, stroke, shape, connector,
    // and connector label.
    let mut bounds: Option<PageRect> = None;
    let mut include = |rect: PageRect| {
        bounds = Some(match bounds {
            Some(acc) => acc.union(rect),
            None => rect,
        });
    };

    for column in boxes {
        include(PageRect::of(column.outline()));
    }
    for art in &frames {
        include(PageRect::of(art.rect));
        if art.title_width > 0. {
            include(PageRect::of(frame_title_band(
                art.rect,
                Pixels::from(art.title_width),
            )));
        }
    }
    for (_, item) in &overlays {
        match item {
            CanvasOverlay::Stroke { stroke, origin } => {
                if let Some(rect) = stroke_bounds(stroke, *origin) {
                    include(rect);
                }
            }
            CanvasOverlay::Shape {
                shape,
                placed,
                sketch,
            } => {
                if let Some(rect) =
                    sketch_bounds(sketch, placed.at, shape.look().width.page_units())
                {
                    include(rect);
                }
            }
            CanvasOverlay::Line(line) => {
                if let Some(rect) = line_bounds(line) {
                    include(rect);
                }
            }
        }
    }
    for label in &labels {
        let half_w = label.width / 2.0;
        let half_h = f32::from(LINE_LABEL_HEIGHT) / 2.0;
        if let Some(rect) = PageRect::around([
            PagePoint::new(label.middle[0] - half_w, label.middle[1] - half_h),
            PagePoint::new(label.middle[0] + half_w, label.middle[1] + half_h),
        ]) {
            include(rect);
        }
    }

    let (origin_x, origin_y, width, height) = match bounds {
        Some(rect) => {
            let padded = rect.grow(EXPORT_PAD);
            let [l, t] = padded.origin().coords();
            (
                l,
                t,
                f32::from(padded.width()).ceil().max(1.0),
                f32::from(padded.height()).ceil().max(1.0),
            )
        }
        None => (0.0, 0.0, EMPTY_SIZE[0], EMPTY_SIZE[1]),
    };

    // Cache encoded PNG data URIs per image hash so repeated images encode once.
    let mut image_cache: HashMap<ImageHash, Option<String>> = HashMap::new();
    let mut image_uri = |hash: ImageHash| -> Option<String> {
        image_cache
            .entry(hash)
            .or_insert_with(|| {
                let raw = image_bytes(hash)?;
                encode_image_data_uri(&raw)
            })
            .clone()
    };

    let mut svg = String::with_capacity(8192);
    let _ = writeln!(svg, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {} {}">"#,
        fmt_f(width),
        fmt_f(height),
        fmt_f(width),
        fmt_f(height),
    );

    if background != CanvasBackground::Transparent {
        // The canvas's ground in the app: the sheet.
        let (fill, _) = hsla_hex(theme.sheet);
        let _ = writeln!(
            svg,
            r#"  <rect x="0" y="0" width="{}" height="{}" fill="{fill}"/>"#,
            fmt_f(width),
            fmt_f(height),
        );
    }

    let _ = writeln!(
        svg,
        r#"  <g transform="translate({}, {})">"#,
        fmt_f(-origin_x),
        fmt_f(-origin_y),
    );

    // 0. Paint the frames under everything, oldest first.
    for art in &frames {
        emit_frame(&mut svg, art, &theme);
    }

    // 1. Paint text boxes and bare-canvas ink, roughr shapes, and connectors
    //    in one seq order (oldest first), as the editor does, each box with
    //    its border; ink on a box's text takes its own place in that order.
    let mut box_order: Vec<usize> = (0..boxes.len()).collect();
    box_order.sort_by_key(|&ix| boxes[ix].seq);
    let mut overlays = overlays.into_iter().peekable();

    for ix in box_order {
        let column = &boxes[ix];
        while let Some((_, item)) = overlays.next_if(|(seq, _)| *seq < column.seq) {
            emit_overlay(&mut svg, item, &theme);
        }
        if column.card() {
            emit_card(&mut svg, column, &theme);
        } else if let Some(fill) = column.fill {
            emit_box_fill(&mut svg, column, fill, &theme);
        }
        emit_column(
            &mut svg,
            document,
            frame,
            text_system,
            column,
            background,
            &theme,
            &mut image_uri,
        );
        if let Some(card) = document
            .get(column.blocks.start)
            .filter(|b| b.kind().is_embed())
        {
            emit_card_shows(&mut svg, frame, column, card, cards, text_system, &theme);
        }
        // A card always has its border, in the theme's colour until it has
        // one of its own; a plain box only once it has one.
        let edge = match (column.border, column.card()) {
            (Some(tint), _) => Some(theme.tint(tint)),
            (None, true) => Some(theme.border),
            (None, false) => None,
        };
        if let Some(edge) = edge {
            let outline = column.outline();
            let (stroke_hex, opacity) = hsla_hex(edge);
            let _ = writeln!(
                svg,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="none" stroke="{stroke_hex}" stroke-width="1"{}/>"#,
                fmt_f(f32::from(outline.left())),
                fmt_f(f32::from(outline.top())),
                fmt_f(f32::from(outline.size.width)),
                fmt_f(f32::from(outline.size.height)),
                box_rx(column),
                stroke_opacity_attr(opacity),
            );
        }
    }

    // 2. Paint what is drawn above the newest box.
    for (_, item) in overlays {
        emit_overlay(&mut svg, item, &theme);
    }

    // 3. Paint connector labels on top so they read cleanly over curves & boxes.
    for label in &labels {
        emit_line_label(&mut svg, label, background, &theme);
    }

    svg.push_str("  </g>\n</svg>\n");
    (svg, [origin_x, origin_y, width, height])
}

/// A `<linearGradient>` named `id` from `from` into `to` the way `dir`
/// runs across the box of what uses it, and the `fill` that names it.
fn emit_gradient(svg: &mut String, id: &str, dir: GradientDir, from: Hsla, to: Hsla) -> String {
    let ([x1, y1], [x2, y2]) = dir.ends();
    let (from_hex, from_a) = hsla_hex(from);
    let (to_hex, to_a) = hsla_hex(to);
    let _ = writeln!(
        svg,
        r#"    <defs><linearGradient id="{id}" x1="{}" y1="{}" x2="{}" y2="{}"><stop offset="0" stop-color="{from_hex}" stop-opacity="{}"/><stop offset="1" stop-color="{to_hex}" stop-opacity="{}"/></linearGradient></defs>"#,
        fmt_f(x1),
        fmt_f(y1),
        fmt_f(x2),
        fmt_f(y2),
        fmt_f(from_a),
        fmt_f(to_a),
    );
    format!("url(#{id})")
}

/// The corner radius of a box's frame, as the canvas paints it: a card's,
/// or a plain box's thin outline's.
fn box_rx(column: &Column) -> String {
    match column.card() {
        true => fmt_f(f32::from(CARD_RADIUS)),
        false => "3".to_owned(),
    }
}

/// A card's panel under its text: the theme's card fill, then its
/// background, or its border's colour faintly, as `surface::card_tint`
/// paints it.
fn emit_card(svg: &mut String, column: &Column, theme: &Theme) {
    let outline = column.outline();
    let rect = |svg: &mut String, paint: String| {
        let _ = writeln!(
            svg,
            r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" {paint}/>"#,
            fmt_f(f32::from(outline.left())),
            fmt_f(f32::from(outline.top())),
            fmt_f(f32::from(outline.size.width)),
            fmt_f(f32::from(outline.size.height)),
            box_rx(column),
        );
    };
    let (hex, alpha) = hsla_hex(theme.card);
    rect(svg, format!(r#"fill="{hex}"{}"#, fill_opacity_attr(alpha)));
    match (column.fill, column.border) {
        (Some(fill), _) => emit_box_fill(svg, column, fill, theme),
        (None, Some(tint)) => {
            let (hex, alpha) = hsla_hex(theme.tint(tint).opacity(CARD_TINT_ALPHA));
            rect(svg, format!(r#"fill="{hex}"{}"#, fill_opacity_attr(alpha)));
        }
        (None, None) => {}
    }
}

/// What a note card or a link card shows besides its text, as the editor
/// paints it: a note card's title on its first row, the muted line under
/// it, and a page's first blocks under that, cut off at the box's foot and
/// fading into it. A card to a note `cards` doesn't hold reads "Note card".
fn emit_card_shows(
    svg: &mut String,
    frame: &Frame,
    column: &Column,
    card: &Block,
    cards: &CardsShown,
    text_system: &WindowTextSystem,
    theme: &Theme,
) {
    let ix = column.blocks.start;
    let (Some(origin), Some(layout)) = (frame.piece_origin(ix), frame.layout(ix)) else {
        return;
    };
    let style = layout.style;
    let shows = card
        .kind()
        .card_target()
        .and_then(|target| cards.get(&target));
    let (left, width) = (
        f32::from(column.bounds.left()),
        f32::from(column.bounds.size.width),
    );
    let line = f32::from(style.line_height);
    let label = |svg: &mut String,
                 text: &str,
                 y: f32,
                 height: f32,
                 size: f32,
                 weight,
                 color,
                 struck| {
        let text = fit_text(text, px(size), weight, width, text_system);
        let (hex, alpha) = hsla_hex(color);
        let decoration = match struck {
            true => r#" text-decoration="line-through""#,
            false => "",
        };
        let _ = writeln!(
            svg,
            r#"    <text x="{}" y="{}" font-family="{SVG_FONTS}" font-size="{}" font-weight="{}" fill="{hex}"{}{decoration} xml:space="preserve">{}</text>"#,
            fmt_f(left),
            fmt_f(y + (height + size * 0.72) / 2.0),
            fmt_f(size),
            font_weight_num(weight),
            fill_opacity_attr(alpha),
            xml_escape_text(&text),
        );
    };
    let top = f32::from(origin.y);
    let font_size = f32::from(style.font_size);
    if matches!(card.kind(), BlockKind::NoteCard { .. }) {
        let (title, color, struck) = match shows {
            Some(shows) => (
                shows.title.as_str(),
                match shows.look {
                    CardLook::Live => theme.text,
                    CardLook::Muted | CardLook::Gone => theme.muted,
                },
                shows.look == CardLook::Gone,
            ),
            None => ("Note card", theme.muted, false),
        };
        label(
            svg,
            title,
            top,
            line,
            font_size,
            style.weight,
            color,
            struck,
        );
    }
    let rows = layout.rows().len().max(1) as f32;
    let mut y = top + line * rows;
    let below = match card.kind() {
        BlockKind::LinkCard => card.url().map(str::to_owned),
        _ => shows.and_then(|shows| shows.below.clone()),
    };
    let size = f32::from(CARD_BELOW_SIZE) * style.scale;
    if let Some(below) = below {
        let height = f32::from(style.below);
        label(
            svg,
            &below,
            y,
            height,
            size,
            FontWeight::NORMAL,
            theme.muted,
            false,
        );
        y += height;
    }
    let Some(page) = shows.and_then(|shows| shows.page.as_ref()) else {
        return;
    };
    let title = shows.map_or("", |shows| shows.title.as_str());
    let Some(preview) =
        super::embed::preview_frame(page, title, column.id, width, column.text, text_system)
    else {
        return;
    };
    let y = y + 2. * style.scale;
    let bottom = f32::from(column.bounds.bottom());
    if bottom <= y {
        return;
    }
    let clip = format!("card-{}", column.id);
    let _ = writeln!(
        svg,
        r#"    <clipPath id="{clip}"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath>"#,
        fmt_f(left),
        fmt_f(y),
        fmt_f(width),
        fmt_f(bottom - y),
    );
    let _ = writeln!(svg, r#"    <g clip-path="url(#{clip})">"#);
    let quiet = Theme {
        text: theme.muted,
        ..*theme
    };
    for block_ix in 0..preview.len() {
        let (Some(at), Some(layout), Some(block)) = (
            preview.piece_origin(block_ix),
            preview.layout(block_ix),
            page.block(preview.id(block_ix)),
        ) else {
            continue;
        };
        if f32::from(at.y) > bottom - y {
            break;
        }
        // A callout keeps its tint, as the card on screen shows it.
        if let BlockKind::Callout(callout) = block.kind()
            && let Some(panel) = preview.block_panel(block_ix)
        {
            let (band, _) = super::callout::colors(callout.look, theme);
            let (fill, fill_a) = hsla_hex(band);
            let _ = writeln!(
                svg,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}"{}/>"#,
                fmt_f(f32::from(panel.left()) + left),
                fmt_f(f32::from(panel.top()) + y),
                fmt_f(f32::from(panel.size.width)),
                fmt_f(f32::from(panel.size.height)),
                fmt_f(f32::from(PANEL_RADIUS)),
                fill_opacity_attr(fill_a),
            );
        }
        let at = gpui::point(at.x + px(left), at.y + px(y));
        emit_text_block(svg, block, at, layout, None, &quiet);
    }
    svg.push_str("    </g>\n");
    let fade = format!("fade-{}", column.id);
    let (hex, _) = hsla_hex(theme.card);
    let _ = writeln!(
        svg,
        r#"    <linearGradient id="{fade}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{hex}" stop-opacity="0"/><stop offset="1" stop-color="{hex}" stop-opacity="1"/></linearGradient>"#,
    );
    let from = (bottom - f32::from(CARD_FADE)).max(y);
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" fill="url(#{fade})"/>"#,
        fmt_f(left),
        fmt_f(from),
        fmt_f(width),
        fmt_f(bottom - from + 1.),
    );
}

/// `text` cut with an ellipsis to fit `width` at `size` and `weight`.
fn fit_text(
    text: &str,
    size: Pixels,
    weight: FontWeight,
    width: f32,
    text_system: &WindowTextSystem,
) -> String {
    let wide = |text: &str| {
        let run = TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..font(UI_FONT)
            },
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        f32::from(
            text_system
                .shape_line(text.to_owned().into(), size, &[run], None)
                .width,
        )
    };
    if wide(text) <= width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len();
    while keep > 0 {
        keep -= 1;
        let cut: String = chars[..keep].iter().collect();
        let cut = format!("{}\u{2026}", cut.trim_end());
        if wide(&cut) <= width {
            return cut;
        }
    }
    "\u{2026}".to_owned()
}

/// A box's background under its text, on its outline.
fn emit_box_fill(svg: &mut String, column: &Column, fill: BoxFill, theme: &Theme) {
    let outline = column.outline();
    let color = |tint: Tint| theme.tint(tint).opacity(BOX_FILL_ALPHA);
    let paint = match fill.gradient {
        Some((to, dir)) => {
            let id = format!("bg-{}", column.id);
            let url = emit_gradient(svg, &id, dir, color(fill.color), color(to));
            format!(r#"fill="{url}""#)
        }
        None => {
            let (hex, alpha) = hsla_hex(color(fill.color));
            format!(r#"fill="{hex}"{}"#, fill_opacity_attr(alpha))
        }
    };
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" {paint}/>"#,
        fmt_f(f32::from(outline.left())),
        fmt_f(f32::from(outline.top())),
        fmt_f(f32::from(outline.size.width)),
        fmt_f(f32::from(outline.size.height)),
        box_rx(column),
    );
}

/// A frame: its fill, its edge, and its title over its top-left corner.
fn emit_frame(svg: &mut String, art: &FrameArt<'_>, theme: &Theme) {
    let look = art.shape.look();
    let alpha = f32::from(look.opacity) / 100.;
    let rect = art.rect;
    let inside = |color| theme.ink(color).opacity(alpha * FRAME_FILL_ALPHA);
    let coloured = !matches!(
        look.stroke,
        flumen_model::InkColor::Ink | flumen_model::InkColor::Tint(Tint::Text)
    );
    let fill = match (look.fill, look.shown_gradient()) {
        // A coloured frame with no fill tints what it holds faintly, as
        // `surface::frame_tint` paints it.
        (Fill::None, _) if coloured => {
            let (hex, a) = hsla_hex(theme.ink(look.stroke).opacity(alpha * FRAME_TINT_ALPHA));
            format!(r#"fill="{hex}"{}"#, fill_opacity_attr(a))
        }
        (Fill::None, _) => r#"fill="none""#.to_owned(),
        (_, Some(g)) => {
            let id = format!("frame-{}", art.shape.id());
            let url = emit_gradient(svg, &id, g.dir, inside(look.fill_color), inside(g.to));
            format!(r#"fill="{url}""#)
        }
        (_, None) => {
            let (hex, a) = hsla_hex(inside(look.fill_color));
            format!(r#"fill="{hex}"{}"#, fill_opacity_attr(a))
        }
    };
    let (edge_hex, edge_a) = hsla_hex(theme.ink(look.stroke).opacity(alpha));
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" {fill} stroke="{edge_hex}" stroke-width="1.5"{}/>"#,
        fmt_f(f32::from(rect.left())),
        fmt_f(f32::from(rect.top())),
        fmt_f(f32::from(rect.size.width)),
        fmt_f(f32::from(rect.size.height)),
        fmt_f(f32::from(FRAME_RADIUS)),
        stroke_opacity_attr(edge_a),
    );
    if art.title_width <= 0. {
        return;
    }
    let band = frame_title_band(rect, Pixels::from(art.title_width));
    let (tab_hex, tab_a) = hsla_hex(theme.ink(look.stroke).opacity(alpha * FRAME_TAB_ALPHA));
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{tab_hex}"{}/>"#,
        fmt_f(f32::from(band.left())),
        fmt_f(f32::from(band.top())),
        fmt_f(f32::from(band.size.width)),
        fmt_f(f32::from(band.size.height)),
        fmt_f(f32::from(FRAME_TAB_RADIUS)),
        fill_opacity_attr(tab_a),
    );
    let h = f32::from(LINE_LABEL_HEIGHT);
    let font_size = f32::from(FRAME_TITLE_SIZE);
    let baseline = f32::from(band.top()) + (h + font_size * 0.72) / 2.0;
    let _ = writeln!(
        svg,
        r#"    <text x="{}" y="{}" font-family="{SVG_FONTS}" font-size="{}" fill="{edge_hex}"{} xml:space="preserve">{}</text>"#,
        fmt_f(f32::from(band.left() + LINE_LABEL_PAD)),
        fmt_f(baseline),
        fmt_f(font_size),
        fill_opacity_attr(edge_a),
        xml_escape(art.shape.title()),
    );
}

/// One stroke, shape, or connector on the bare canvas.
fn emit_overlay(svg: &mut String, item: CanvasOverlay<'_>, theme: &Theme) {
    match item {
        CanvasOverlay::Stroke { stroke, origin } => emit_stroke(svg, stroke, origin, theme),
        CanvasOverlay::Shape {
            shape,
            placed,
            sketch,
        } => emit_shape(svg, shape, &placed, &sketch, theme),
        CanvasOverlay::Line(line) => emit_line(svg, &line, theme),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_column(
    svg: &mut String,
    document: &Document,
    frame: &Frame,
    text_system: &WindowTextSystem,
    column: &Column,
    background: CanvasBackground,
    theme: &Theme,
    image_uri: &mut impl FnMut(ImageHash) -> Option<String>,
) {
    let active_blocks = column.blocks.start..column.spare.start;

    // Pass A: Panels (cards and code block backgrounds).
    let mut code_badges: Vec<(Bounds<Pixels>, CodeLang)> = Vec::new();
    for block_ix in active_blocks.clone() {
        let Some(block) = document.get(block_ix) else {
            continue;
        };
        let Some(layout) = frame.layout(block_ix) else {
            continue;
        };
        if let Some(card) = frame.block_card(block_ix) {
            emit_card_panel(svg, &card, layout, theme);
        } else if let BlockKind::Callout(callout) = block.kind()
            && let Some(panel) = frame.block_panel(block_ix)
        {
            let (band, _) = super::callout::colors(callout.look, theme);
            let (fill, fill_a) = hsla_hex(band);
            let _ = writeln!(
                svg,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}"{}/>"#,
                fmt_f(f32::from(panel.left())),
                fmt_f(f32::from(panel.top())),
                fmt_f(f32::from(panel.size.width)),
                fmt_f(f32::from(panel.size.height)),
                fmt_f(f32::from(PANEL_RADIUS)),
                fill_opacity_attr(fill_a),
            );
        } else if let BlockKind::Code(lang) = block.kind()
            && let Some(panel) = frame.block_panel(block_ix)
        {
            emit_code_panel(svg, panel, theme);
            if lang != CodeLang::Plain {
                code_badges.push((panel, lang));
            }
        }
    }

    // Pass B: Embedded images.
    for block_ix in active_blocks.clone() {
        let Some(layout) = frame.layout(block_ix) else {
            continue;
        };
        let Some(image) = layout.image() else {
            continue;
        };
        let Some(origin) = frame.piece_origin(block_ix) else {
            continue;
        };
        let x = f32::from(origin.x);
        let y = f32::from(origin.y);
        let w = f32::from(image.size.width);
        let h = f32::from(image.size.height);
        if let Some(uri) = image_uri(image.hash) {
            let _ = writeln!(
                svg,
                r#"    <image x="{}" y="{}" width="{}" height="{}" href="{uri}" preserveAspectRatio="none"/>"#,
                fmt_f(x),
                fmt_f(y),
                fmt_f(w),
                fmt_f(h),
            );
        } else {
            let (fill, _) = hsla_hex(theme.chrome);
            let (stroke, _) = hsla_hex(theme.muted);
            let _ = writeln!(
                svg,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" fill="{fill}" stroke="{stroke}" stroke-width="1"/>"#,
                fmt_f(x),
                fmt_f(y),
                fmt_f(w),
                fmt_f(h),
            );
        }
    }

    // Pass C: Inline code backgrounds.
    let (sel_hex, sel_alpha) = hsla_hex(theme.selected);
    for block_ix in active_blocks.clone() {
        let Some(layout) = frame.layout(block_ix) else {
            continue;
        };
        if layout.image().is_some() {
            continue;
        }
        let Some(origin) = frame.piece_origin(block_ix) else {
            continue;
        };
        let inset = f32::from(layout.style.inset);
        let font_size = layout.style.font_size;
        for row_ix in 0..layout.rows().len() {
            let row_ink = layout.ink(row_ix);
            let row_y = f32::from(origin.y) + f32::from(layout.row_top(row_ix));
            for chip in &row_ink.backgrounds {
                let (xs, top, height) = painter::chip_box(row_ink, chip, font_size);
                let x = f32::from(origin.x) + inset + f32::from(layout.shift(row_ix) + xs.start);
                let w = f32::from(xs.end - xs.start);
                if w > 0.0 {
                    let rect = ChipRect {
                        x,
                        y: row_y + f32::from(top),
                        w,
                        h: f32::from(height),
                        r: f32::from(painter::CHIP_RADIUS),
                        left: !chip.from_before,
                        right: !chip.to_next,
                    };
                    let _ = writeln!(
                        svg,
                        r#"    {} fill="{sel_hex}"{}/>"#,
                        rect.svg(),
                        fill_opacity_attr(sel_alpha),
                    );
                }
            }
        }
    }

    // Pass D: Markers (bullets, numbers, checkboxes) and formatted text rows.
    for block_ix in active_blocks {
        let Some(block) = document.get(block_ix) else {
            continue;
        };
        let Some(layout) = frame.layout(block_ix) else {
            continue;
        };
        if layout.image().is_some() {
            continue;
        }
        let Some(origin) = frame.piece_origin(block_ix) else {
            continue;
        };
        let tint = frame.block_tint(block_ix).map(|tint| theme.tint(tint));
        emit_marker(
            svg,
            frame,
            block_ix,
            origin,
            layout,
            (frame.block_marker(block_ix), tint),
            background,
            theme,
        );
        if block.kind() == BlockKind::Divider {
            let (line, line_a) = hsla_hex(theme.border);
            let y = f32::from(origin.y) + f32::from(layout.line_height()) / 2.;
            let _ = writeln!(
                svg,
                r#"    <rect x="{}" y="{}" width="{}" height="1" fill="{line}"{}/>"#,
                fmt_f(f32::from(origin.x)),
                fmt_f(y - 0.5),
                fmt_f(f32::from(column.bounds.size.width)),
                fill_opacity_attr(line_a),
            );
            continue;
        }
        if let BlockKind::Callout(callout) = block.kind() {
            emit_callout_title(svg, callout, block.text(), origin, layout, theme);
        }
        if let Some(grid) = frame.block_table_grid(block_ix) {
            emit_table_grid(svg, &grid, theme);
        }
        if block.kind() == BlockKind::Quote {
            let (bar, bar_a) = hsla_hex(tint.map_or(theme.border, |tint| tint.opacity(0.5)));
            let rows = layout.rows().len().max(1) as f32;
            let _ = writeln!(
                svg,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{bar}"{}/>"#,
                fmt_f(f32::from(origin.x) + 4.0 * layout.style.scale),
                fmt_f(f32::from(origin.y)),
                fmt_f(3.0 * layout.style.scale),
                fmt_f(f32::from(layout.line_height()) * rows),
                fmt_f(1.5 * layout.style.scale),
                fill_opacity_attr(bar_a),
            );
        }
        emit_text_block(svg, block, origin, layout, tint, theme);
    }

    // Pass E: Code block language badges painted over code text on an opaque
    // `theme.chrome` pill so a long first line never collides with the label.
    for (panel, lang) in code_badges {
        emit_code_badge(svg, panel, lang, text_system, theme);
    }
}

/// A table's grid, as the page paints it: a faint fill under its header,
/// and one-unit lines round it, between its rows, and between its columns.
fn emit_table_grid(svg: &mut String, grid: &super::surface::TableGrid, theme: &Theme) {
    let (Some(first), Some(last)) = (grid.bands.first(), grid.bands.last()) else {
        return;
    };
    let (left, top) = (f32::from(first.left()), f32::from(first.top()));
    let (width, bottom) = (f32::from(first.size.width), f32::from(last.bottom()));
    if grid.header {
        let (fill, fill_a) = hsla_hex(theme.code);
        let _ = writeln!(
            svg,
            r#"    <rect x="{}" y="{}" width="{}" height="{}" fill="{fill}"{}/>"#,
            fmt_f(left),
            fmt_f(top),
            fmt_f(width),
            fmt_f(f32::from(first.size.height)),
            fill_opacity_attr(fill_a),
        );
    }
    let (line, line_a) = hsla_hex(theme.border);
    let mut rule = |x: f32, y: f32, w: f32, h: f32| {
        let _ = writeln!(
            svg,
            r#"    <rect x="{}" y="{}" width="{}" height="{}" fill="{line}"{}/>"#,
            fmt_f(x),
            fmt_f(y),
            fmt_f(w),
            fmt_f(h),
            fill_opacity_attr(line_a),
        );
    };
    for band in grid.bands.iter().skip(1) {
        rule(left, f32::from(band.top()) - 0.5, width, 1.);
    }
    for x in &grid.cols {
        rule(f32::from(*x) - 0.5, top, 1., bottom - top);
    }
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{line}" stroke-width="1"{}/>"#,
        fmt_f(left),
        fmt_f(top),
        fmt_f(width),
        fmt_f(bottom - top),
        stroke_opacity_attr(line_a),
    );
}

/// A callout's icon in its look's colour on its title's first row, and
/// its type's own word, muted, for a title left empty.
fn emit_callout_title(
    svg: &mut String,
    callout: flumen_model::Callout,
    text: &str,
    origin: gpui::Point<Pixels>,
    layout: &BlockLayout,
    theme: &Theme,
) {
    let style = &layout.style;
    let (_, ink) = super::callout::colors(callout.look, theme);
    let (ink, ink_a) = hsla_hex(ink);
    let side = f32::from(super::callout::ICON * style.scale);
    let x = f32::from(origin.x + super::callout::ICON_X * style.scale);
    let y = f32::from(origin.y) + (f32::from(style.line_height) - side) / 2.;
    let glyph = super::callout::icon(callout);
    let _ = writeln!(
        svg,
        r#"    <path d="{}" transform="translate({} {}) scale({})" fill="none" stroke="{ink}"{} stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
        glyph.stroke,
        fmt_f(x),
        fmt_f(y),
        fmt_f(side / 24.),
        stroke_opacity_attr(ink_a),
        fmt_f(super::icons::WEIGHT),
    );
    if !flumen_model::callout_parts(text).0.is_empty() {
        return;
    }
    let (muted, muted_a) = hsla_hex(theme.muted);
    let baseline = (f32::from(style.line_height) + f32::from(style.font_size) * 0.72) / 2.0;
    let _ = writeln!(
        svg,
        r#"    <text x="{}" y="{}" font-family="{SVG_FONTS}" font-size="{}" fill="{muted}"{}>{}</text>"#,
        fmt_f(f32::from(origin.x + style.inset)),
        fmt_f(f32::from(origin.y) + baseline),
        fmt_f(f32::from(style.font_size)),
        fill_opacity_attr(muted_a),
        callout.default_title(),
    );
}

fn emit_card_panel(
    svg: &mut String,
    card: &super::surface::CardExport,
    layout: &BlockLayout,
    theme: &Theme,
) {
    let rect = card.frame;
    let r = f32::from(PANEL_RADIUS);
    let (fill, fill_a) = hsla_hex(theme.card);
    let (border, border_a) = hsla_hex(theme.border);
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}"{} stroke="{border}" stroke-width="1"{}/>"#,
        fmt_f(f32::from(rect.left())),
        fmt_f(f32::from(rect.top())),
        fmt_f(f32::from(rect.size.width)),
        fmt_f(f32::from(rect.size.height)),
        fmt_f(r),
        fill_opacity_attr(fill_a),
        stroke_opacity_attr(border_a),
    );
    let left = f32::from(rect.left() + layout.style.inset);
    let right = f32::from(rect.right() - layout.style.right);
    if let Some(y) = card.divider {
        let _ = writeln!(
            svg,
            r#"    <line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{border}" stroke-width="1"{}/>"#,
            fmt_f(left),
            fmt_f(f32::from(y)),
            fmt_f(right),
            fmt_f(f32::from(y)),
            stroke_opacity_attr(border_a),
        );
    }
    let (muted, muted_a) = hsla_hex(theme.muted);
    let letter_x = f32::from(rect.left() + CARD_LETTER_X * layout.style.scale);
    let letter_size = f32::from(CARD_LETTER_SIZE * layout.style.scale);
    let text_size = f32::from(layout.style.font_size);
    let line_height = f32::from(layout.style.line_height);
    for part in &card.parts {
        let baseline = layout
            .rows()
            .get(part.row)
            .map(|_| f32::from(layout.ink(part.row).baseline))
            .filter(|b| *b > 0.0)
            .unwrap_or((line_height + text_size * 0.72) / 2.0);
        let y = f32::from(part.top) + baseline;
        let _ = writeln!(
            svg,
            r#"    <text x="{}" y="{}" font-family="{SVG_FONTS}" font-size="{}" fill="{muted}"{}>{}</text>"#,
            fmt_f(letter_x),
            fmt_f(y),
            fmt_f(letter_size),
            fill_opacity_attr(muted_a),
            part.letter,
        );
        if part.blank {
            let _ = writeln!(
                svg,
                r#"    <text x="{}" y="{}" font-family="{SVG_FONTS}" font-size="{}" fill="{muted}"{}>{}</text>"#,
                fmt_f(left),
                fmt_f(y),
                fmt_f(text_size),
                fill_opacity_attr(muted_a),
                part.placeholder,
            );
        }
    }
}

/// An inline code chip in SVG: a rect when both ends are round, else a
/// path round only at its true ends.
struct ChipRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    left: bool,
    right: bool,
}

impl ChipRect {
    /// The element without its fill and closing, for the caller to add.
    fn svg(&self) -> String {
        let (x, y, w, h) = (self.x, self.y, self.w, self.h);
        let r = self.r.min(w / 2.).min(h / 2.);
        if self.left && self.right {
            return format!(
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}""#,
                fmt_f(x),
                fmt_f(y),
                fmt_f(w),
                fmt_f(h),
                fmt_f(r),
            );
        }
        let (l, rr) = (
            if self.left { r } else { 0. },
            if self.right { r } else { 0. },
        );
        let (x2, y2) = (x + w, y + h);
        format!(
            r#"<path d="M{} {}H{}A{} {} 0 0 1 {} {}V{}A{} {} 0 0 1 {} {}H{}A{} {} 0 0 1 {} {}V{}A{} {} 0 0 1 {} {}Z""#,
            fmt_f(x + l),
            fmt_f(y),
            fmt_f(x2 - rr),
            fmt_f(rr),
            fmt_f(rr),
            fmt_f(x2),
            fmt_f(y + rr),
            fmt_f(y2 - rr),
            fmt_f(rr),
            fmt_f(rr),
            fmt_f(x2 - rr),
            fmt_f(y2),
            fmt_f(x + l),
            fmt_f(l),
            fmt_f(l),
            fmt_f(x),
            fmt_f(y2 - l),
            fmt_f(y + l),
            fmt_f(l),
            fmt_f(l),
            fmt_f(x + l),
            fmt_f(y),
        )
    }
}

fn emit_code_panel(svg: &mut String, panel: Bounds<Pixels>, theme: &Theme) {
    let r = f32::from(PANEL_RADIUS);
    let (fill, fill_a) = hsla_hex(theme.code);
    let (stroke, _) = hsla_hex(theme.code_border);
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}"{} stroke="{stroke}" stroke-width="1"/>"#,
        fmt_f(f32::from(panel.left())),
        fmt_f(f32::from(panel.top())),
        fmt_f(f32::from(panel.size.width)),
        fmt_f(f32::from(panel.size.height)),
        fmt_f(r),
        fill_opacity_attr(fill_a),
    );
}

fn emit_code_badge(
    svg: &mut String,
    panel: Bounds<Pixels>,
    lang: CodeLang,
    text_system: &WindowTextSystem,
    theme: &Theme,
) {
    const LABEL_FONT: f32 = 11.0;
    const LABEL_HEIGHT: f32 = 18.0;
    const LABEL_PAD: f32 = 6.0;
    const LABEL_INSET: f32 = 4.0;

    let name = lang.name();
    let text_w = measure_text_width(name, gpui::px(LABEL_FONT), text_system);
    let w = text_w + LABEL_PAD * 2.0;
    let x = f32::from(panel.right()) - LABEL_INSET - w;
    let y = f32::from(panel.top()) + LABEL_INSET;
    let (bg_hex, bg_a) = hsla_hex(theme.code);
    let (muted, muted_a) = hsla_hex(theme.muted);
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{bg_hex}"{}/>"#,
        fmt_f(x),
        fmt_f(y),
        fmt_f(w),
        fmt_f(LABEL_HEIGHT),
        fmt_f(LABEL_HEIGHT / 4.0),
        fill_opacity_attr(bg_a),
    );
    let baseline = y + (LABEL_HEIGHT + LABEL_FONT * 0.72) / 2.0;
    let _ = writeln!(
        svg,
        r#"    <text x="{}" y="{}" text-anchor="middle" font-family="{SVG_FONTS}" font-size="{}" fill="{muted}"{}>{}</text>"#,
        fmt_f(x + w / 2.0),
        fmt_f(baseline),
        fmt_f(LABEL_FONT),
        fill_opacity_attr(muted_a),
        xml_escape(name),
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_marker(
    svg: &mut String,
    frame: &Frame,
    block_ix: usize,
    origin: gpui::Point<Pixels>,
    layout: &BlockLayout,
    (marker, tint): (Marker, Option<Hsla>),
    background: CanvasBackground,
    theme: &Theme,
) {
    let style = &layout.style;
    let line_height = f32::from(style.line_height);
    match marker {
        Marker::None => {}
        Marker::Bullet(depth) => {
            let (fill, fill_a) = hsla_hex(tint.unwrap_or(theme.text));
            let cx = f32::from(origin.x + style.indent) + 13.0 * style.scale;
            let cy = f32::from(origin.y) + line_height / 2.0;
            let r = 3.0 * style.scale;
            let shape = match super::surface::bullet(depth) {
                super::surface::Bullet::Disc => format!(
                    r#"<circle cx="{}" cy="{}" r="{}" fill="{fill}"{}/>"#,
                    fmt_f(cx),
                    fmt_f(cy),
                    fmt_f(r),
                    fill_opacity_attr(fill_a),
                ),
                super::surface::Bullet::Circle => format!(
                    r#"<circle cx="{}" cy="{}" r="{}" fill="none" stroke="{fill}" stroke-width="{}"{}/>"#,
                    fmt_f(cx),
                    fmt_f(cy),
                    fmt_f(r - 0.6 * style.scale),
                    fmt_f(1.25 * style.scale),
                    stroke_opacity_attr(fill_a),
                ),
                super::surface::Bullet::Square => format!(
                    r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{fill}"{}/>"#,
                    fmt_f(cx - r),
                    fmt_f(cy - r),
                    fmt_f(2.0 * r),
                    fmt_f(2.0 * r),
                    fill_opacity_attr(fill_a),
                ),
            };
            let _ = writeln!(svg, "    {shape}");
        }
        Marker::Number(n, depth) => {
            let label = Marker::number_label(n, depth);
            let (muted, muted_a) = hsla_hex(theme.muted);
            let x = f32::from(origin.x + style.inset) - 6.0 * style.scale;
            let baseline = f32::from(layout.ink(0).baseline);
            let baseline = if baseline > 0.0 {
                baseline
            } else {
                (line_height + f32::from(style.font_size) * 0.72) / 2.0
            };
            let y = f32::from(origin.y) + baseline;
            let _ = writeln!(
                svg,
                r#"    <text x="{}" y="{}" text-anchor="end" font-family="{SVG_FONTS}" font-size="{}" fill="{muted}"{}>{label}</text>"#,
                fmt_f(x),
                fmt_f(y),
                fmt_f(f32::from(style.font_size)),
                fill_opacity_attr(muted_a),
            );
        }
        Marker::Check { done } => {
            let Some(bounds) = frame.block_checkbox(block_ix) else {
                return;
            };
            let x = f32::from(bounds.left());
            let y = f32::from(bounds.top());
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if done {
                let (accent, accent_a) = hsla_hex(theme.accent);
                let (tick, tick_a) = hsla_hex(theme.on_accent);
                let _ = writeln!(
                    svg,
                    r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="3" fill="{accent}"{}/>"#,
                    fmt_f(x),
                    fmt_f(y),
                    fmt_f(w),
                    fmt_f(h),
                    fill_opacity_attr(accent_a),
                );
                let _ = writeln!(
                    svg,
                    r#"    <path d="M {} {} L {} {} L {} {}" fill="none" stroke="{tick}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"{}/>"#,
                    fmt_f(x + w * 0.24),
                    fmt_f(y + h * 0.52),
                    fmt_f(x + w * 0.43),
                    fmt_f(y + h * 0.71),
                    fmt_f(x + w * 0.77),
                    fmt_f(y + h * 0.31),
                    stroke_opacity_attr(tick_a),
                );
            } else {
                let (muted, muted_a) = hsla_hex(theme.muted);
                let fill_attr = if background == CanvasBackground::Transparent {
                    "none".to_owned()
                } else {
                    hsla_hex(theme.surface).0
                };
                let _ = writeln!(
                    svg,
                    r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="3" fill="{fill_attr}" stroke="{muted}" stroke-width="1.5"{}/>"#,
                    fmt_f(x),
                    fmt_f(y),
                    fmt_f(w),
                    fmt_f(h),
                    stroke_opacity_attr(muted_a),
                );
            }
        }
    }
}

fn emit_text_block(
    svg: &mut String,
    block: &Block,
    origin: gpui::Point<Pixels>,
    layout: &BlockLayout,
    tint: Option<Hsla>,
    theme: &Theme,
) {
    let style = &layout.style;
    let line_height = f32::from(style.line_height);
    let font_size = f32::from(style.font_size);
    let inset = f32::from(style.inset);
    let base_weight = font_weight_num(style.weight);
    let base_family = if style.mono {
        format!("{MONO_FONT}, monospace")
    } else {
        SVG_FONTS.to_owned()
    };
    let base_color = if layout.muted() {
        theme.muted
    } else {
        tint.unwrap_or(theme.text)
    };
    let (base_hex, base_a) = hsla_hex(base_color);

    let syntax_spans: Vec<Span> = match block.kind() {
        BlockKind::Code(lang) => highlight::grammar_now(lang)
            .map(|grammar| highlight::spans(grammar, block.text()))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mark_runs: Vec<(std::ops::Range<u32>, flumen_model::MarkSet)> =
        block.marks().runs().collect();
    let links: Vec<std::ops::Range<u32>> = match block.kind() {
        BlockKind::Code(_) => Vec::new(),
        _ => block
            .marks()
            .links()
            .iter()
            .map(|link| link.range())
            .collect(),
    };
    let text = block.text();
    // A table's header row is bold, as the page sets it.
    let header_end = match block.kind() {
        BlockKind::Table(table) if table.header => text.find('\n').unwrap_or(text.len()) as u32,
        _ => 0,
    };

    for (row_ix, row) in layout.rows().iter().enumerate() {
        let row_ink = layout.ink(row_ix);
        let row_y = f32::from(origin.y) + f32::from(layout.row_top(row_ix));
        let baseline = f32::from(row_ink.baseline);
        let baseline_y = row_y
            + if baseline > 0.0 {
                baseline
            } else {
                (line_height + font_size * 0.72) / 2.0
            };
        let x = f32::from(origin.x) + inset + f32::from(layout.shift(row_ix));

        let lo = (row.bytes.start as usize).min(text.len());
        let hi = (row.bytes.end as usize).min(text.len());
        if lo < hi && text.is_char_boundary(lo) && text.is_char_boundary(hi) {
            let mut cuts: Vec<u32> = vec![lo as u32, hi as u32];
            for (range, _) in &mark_runs {
                if range.start > lo as u32 && range.start < hi as u32 {
                    cuts.push(range.start);
                }
                if range.end > lo as u32 && range.end < hi as u32 {
                    cuts.push(range.end);
                }
            }
            for span in &syntax_spans {
                if span.bytes.start > lo as u32 && span.bytes.start < hi as u32 {
                    cuts.push(span.bytes.start);
                }
                if span.bytes.end > lo as u32 && span.bytes.end < hi as u32 {
                    cuts.push(span.bytes.end);
                }
            }
            for link in &links {
                for edge in [link.start, link.end] {
                    if edge > lo as u32 && edge < hi as u32 {
                        cuts.push(edge);
                    }
                }
            }
            if on_other_face() {
                cuts.extend(emoji_edges(row_ink).filter(|cut| {
                    (lo as u32..hi as u32).contains(cut) && text.is_char_boundary(*cut as usize)
                }));
            }
            cuts.sort_unstable();
            cuts.dedup();

            // Write the entire `<text>...</text>` on a single line so
            // `xml:space="preserve"` never introduces phantom indentation.
            let _ = write!(
                svg,
                r#"    <text x="{}" y="{}" font-family="{base_family}" font-size="{}" font-weight="{base_weight}" fill="{base_hex}"{} xml:space="preserve">"#,
                fmt_f(x),
                fmt_f(baseline_y),
                fmt_f(font_size),
                fill_opacity_attr(base_a),
            );

            for pair in cuts.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if a >= b
                    || !text.is_char_boundary(a as usize)
                    || !text.is_char_boundary(b as usize)
                {
                    continue;
                }
                let slice = &text[a as usize..b as usize];
                let escaped = xml_escape_text(slice);
                if escaped.is_empty() {
                    continue;
                }
                let mark_set = mark_at(&mark_runs, a);
                // A link is drawn in the link colour and underlined, as
                // the note shows it.
                let linked = links.iter().any(|link| link.start <= a && a < link.end);
                let token_color = token_at(&syntax_spans, a)
                    .map(|tok| theme.token(tok))
                    .or(linked.then_some(theme.link));

                let seg_weight = if mark_set.contains(Mark::Bold) || a < header_end {
                    700
                } else {
                    base_weight
                };
                let seg_italic = mark_set.contains(Mark::Italic);
                let seg_mono = !style.mono && mark_set.contains(Mark::Code);

                // A row of one run starts where the row does, and code has
                // the font it has on screen.
                let place = (on_other_face() && !style.mono && cuts.len() > 2)
                    .then(|| run_on_screen(row_ink, a..b))
                    .flatten();
                let needs_tspan = seg_weight != base_weight
                    || seg_italic
                    || seg_mono
                    || linked
                    || token_color.is_some()
                    || place.is_some();
                if needs_tspan {
                    svg.push_str("<tspan");
                    if let Some(run) = place {
                        let _ = write!(svg, r#" x="{}""#, fmt_f(x + run.x.start));
                        if run.whole && !seg_mono && can_be_spaced(slice) {
                            let width = run.x.end - run.x.start;
                            let _ = write!(svg, r#" textLength="{}""#, fmt_f(width));
                        }
                    }
                    if seg_mono {
                        let _ = write!(svg, r#" font-family="{MONO_FONT}, monospace""#);
                    }
                    if seg_weight != base_weight {
                        let _ = write!(svg, r#" font-weight="{seg_weight}""#);
                    }
                    if seg_italic {
                        svg.push_str(r#" font-style="italic""#);
                    }
                    if linked {
                        svg.push_str(r#" text-decoration="underline""#);
                    }
                    if let Some(col) = token_color {
                        let (hex, alpha) = hsla_hex(col);
                        let _ = write!(svg, r#" fill="{hex}"{}"#, fill_opacity_attr(alpha));
                    }
                    svg.push('>');
                    svg.push_str(&escaped);
                    svg.push_str("</tspan>");
                } else {
                    svg.push_str(&escaped);
                }
            }
            svg.push_str("</text>\n");
        }

        if let Some(strike) = &row_ink.strike {
            let (muted, muted_a) = hsla_hex(theme.muted);
            let _ = writeln!(
                svg,
                r#"    <line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{muted}" stroke-width="1"{}/>"#,
                fmt_f(x + f32::from(strike.x.start)),
                fmt_f(row_y + f32::from(strike.y)),
                fmt_f(x + f32::from(strike.x.end)),
                fmt_f(row_y + f32::from(strike.y)),
                stroke_opacity_attr(muted_a),
            );
        }
    }
}

/// Whether a picture shows text in another font than the screen does, as on
/// a Mac. In a row of several runs, each is then placed where the screen has
/// it and made as wide, so what is drawn behind the text still fits it.
fn on_other_face() -> bool {
    PICTURE_FONT != UI_FONT
}

/// A run of a row as the screen has it, from the row's left edge.
struct ScreenRun {
    x: std::ops::Range<f32>,
    /// Nothing else stands between its letters, as a word of the other
    /// direction can.
    whole: bool,
}

/// Where the text of `bytes` is on screen, or `None` when it shows nothing.
fn run_on_screen(ink: &RowInk, bytes: std::ops::Range<u32>) -> Option<ScreenRun> {
    let mut at = 0.;
    let lefts: Vec<f32> = (ink.glyphs.iter())
        .map(|glyph| {
            at += f32::from(glyph.advance);
            at
        })
        .collect();
    let of_run = |n: &usize| bytes.contains(&ink.glyphs[*n].byte);
    let first = (0..lefts.len()).find(of_run)?;
    let last = (0..lefts.len()).rfind(of_run)?;
    let end = lefts.get(last + 1).copied();
    Some(ScreenRun {
        x: lefts[first]..end.unwrap_or(f32::from(ink.width)),
        whole: (first..=last).all(|n| of_run(&n)),
    })
}

/// The bytes where a row goes over to emoji or back. The renderer finds an
/// emoji of several signs, such as a flag, only in a run of its own.
fn emoji_edges(ink: &RowInk) -> impl Iterator<Item = u32> {
    (ink.glyphs.windows(2))
        .filter(|pair| pair[0].emoji != pair[1].emoji)
        .map(|pair| pair[0].byte.max(pair[1].byte))
}

/// Whether room between its letters leaves `text` readable. The letters of
/// Arabic, Hindi and the scripts beside them join or stack.
fn can_be_spaced(text: &str) -> bool {
    !text.contains(|c| matches!(c, '\u{590}'..='\u{109f}' | '\u{1780}'..='\u{18af}'))
}

fn emit_stroke(svg: &mut String, stroke: &Stroke, origin: PagePoint, theme: &Theme) {
    let [ox, oy] = origin.coords();
    let points: Vec<[f32; 2]> = stroke
        .points()
        .iter()
        .map(|[x, y]| [x + ox, y + oy])
        .collect();
    if points.is_empty() {
        return;
    }
    let width = ink::drawn_width(stroke);
    let (color_hex, color_a) = hsla_hex(theme.ink(stroke.color()));
    let alpha = color_a * (f32::from(stroke.opacity()) / 100.0);
    let pace = &stroke.look().pace;
    // A highlighter follows the smoothed line it paints along, at one width.
    let highlighter = stroke.pen() == flumen_model::PenKind::Highlighter;
    let points = match highlighter {
        true => ink::band_line(&points, width),
        false => points,
    };
    let pace: &[f32] = if highlighter { &[] } else { pace };

    if pace.len() == points.len() && points.len() >= 2 {
        let widths: Vec<f32> = pace.iter().map(|p| (p * width).max(0.5)).collect();
        match variable_width_outline(&points, &widths) {
            PacedOutline::Path(path_d) => {
                let _ = writeln!(
                    svg,
                    r#"    <path d="{path_d}" fill="{color_hex}"{}/>"#,
                    fill_opacity_attr(alpha),
                );
                return;
            }
            PacedOutline::Dot { center, radius } => {
                let _ = writeln!(
                    svg,
                    r#"    <circle cx="{}" cy="{}" r="{}" fill="{color_hex}"{}/>"#,
                    fmt_f(center[0]),
                    fmt_f(center[1]),
                    fmt_f(radius.max(0.5)),
                    fill_opacity_attr(alpha),
                );
                return;
            }
        }
    }

    if let [dot] = points.as_slice() {
        let _ = writeln!(
            svg,
            r#"    <circle cx="{}" cy="{}" r="{}" fill="{color_hex}"{}/>"#,
            fmt_f(dot[0]),
            fmt_f(dot[1]),
            fmt_f((width / 2.0).max(0.5)),
            fill_opacity_attr(alpha),
        );
        return;
    }

    let d = polyline_path(&[points]);
    let _ = writeln!(
        svg,
        r#"    <path d="{d}" fill="none" stroke="{color_hex}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"{}/>"#,
        fmt_f(width),
        stroke_opacity_attr(alpha),
    );
}

fn emit_shape(
    svg: &mut String,
    shape: &Shape,
    placed: &drawn::Placed,
    sketch: &super::sketch::Sketch,
    theme: &Theme,
) {
    let look = shape.look();
    let [ox, oy] = placed.at;
    let moved = |line: &Vec<[f32; 2]>| -> Vec<[f32; 2]> {
        line.iter().map(|[x, y]| [x + ox, y + oy]).collect()
    };
    let width = look.width.page_units();
    let alpha_scale = f32::from(look.opacity) / 100.0;

    if let Some(solid) = &sketch.solid {
        let ring = moved(solid);
        if ring.len() >= 3 {
            let d = closed_ring_path(&ring);
            match look.shown_gradient() {
                Some(g) => {
                    let from = theme.ink(look.fill_color).opacity(alpha_scale);
                    let to = theme.ink(g.to).opacity(alpha_scale);
                    let id = format!("fill-{}", shape.id());
                    let paint = emit_gradient(svg, &id, g.dir, from, to);
                    let _ = writeln!(
                        svg,
                        r#"    <path d="{d}" fill="{paint}" fill-rule="evenodd"/>"#,
                    );
                }
                None => {
                    let (fill_hex, fill_a) = hsla_hex(theme.ink(look.fill_color));
                    let _ = writeln!(
                        svg,
                        r#"    <path d="{d}" fill="{fill_hex}" fill-rule="evenodd"{}/>"#,
                        fill_opacity_attr(fill_a * alpha_scale),
                    );
                }
            }
        }
    }

    if !sketch.hatch.is_empty() {
        let lines: Vec<Vec<[f32; 2]>> = sketch.hatch.iter().map(moved).collect();
        let d = polyline_path(&lines);
        if !d.is_empty() {
            let (fill_hex, fill_a) = hsla_hex(theme.ink(look.fill_color));
            let hatch_width = (width * 0.5).max(0.75);
            let _ = writeln!(
                svg,
                r#"    <path d="{d}" fill="none" stroke="{fill_hex}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"{}/>"#,
                fmt_f(hatch_width),
                stroke_opacity_attr(fill_a * alpha_scale),
            );
        }
    }

    if !sketch.outline.is_empty() {
        let lines: Vec<Vec<[f32; 2]>> = sketch.outline.iter().map(moved).collect();
        let d = polyline_path(&lines);
        if !d.is_empty() {
            let (stroke_hex, stroke_a) = hsla_hex(theme.ink(look.stroke));
            let _ = writeln!(
                svg,
                r#"    <path d="{d}" fill="none" stroke="{stroke_hex}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"{}/>"#,
                fmt_f(width),
                stroke_opacity_attr(stroke_a * alpha_scale),
            );
        }
    }
}

fn emit_line(svg: &mut String, line: &ExportLine, theme: &Theme) {
    let (color_hex, color_a) = hsla_hex(theme.ink(line.color));
    let alpha = color_a * (f32::from(line.opacity) / 100.0);
    let grouped = alpha < 0.999;

    if grouped {
        let _ = writeln!(svg, r#"    <g opacity="{}">"#, fmt_f(alpha.clamp(0.0, 1.0)));
    }
    let indent = if grouped { "      " } else { "    " };

    if !line.lines.is_empty() {
        let d = polyline_path(&line.lines);
        if !d.is_empty() {
            let _ = writeln!(
                svg,
                r#"{indent}<path d="{d}" fill="none" stroke="{color_hex}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                fmt_f(line.width),
            );
        }
    }

    for head in &line.heads {
        let _ = writeln!(
            svg,
            r#"{indent}<polygon points="{},{} {},{} {},{}" fill="{color_hex}"/>"#,
            fmt_f(head[0][0]),
            fmt_f(head[0][1]),
            fmt_f(head[1][0]),
            fmt_f(head[1][1]),
            fmt_f(head[2][0]),
            fmt_f(head[2][1]),
        );
    }

    if grouped {
        svg.push_str("    </g>\n");
    }
}

fn emit_line_label(
    svg: &mut String,
    label: &LineLabel,
    background: CanvasBackground,
    theme: &Theme,
) {
    let h = f32::from(LINE_LABEL_HEIGHT);
    let x = label.middle[0] - label.width / 2.0;
    let y = label.middle[1] - h / 2.0;
    let (bg_hex, bg_a) = if background == CanvasBackground::Transparent {
        (hsla_hex(theme.surface).0, 0.92)
    } else {
        hsla_hex(theme.surface)
    };
    let _ = writeln!(
        svg,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" rx="4" fill="{bg_hex}"{}/>"#,
        fmt_f(x),
        fmt_f(y),
        fmt_f(label.width),
        fmt_f(h),
        fill_opacity_attr(bg_a),
    );
    let (color_hex, color_a) = hsla_hex(label.color);
    let font_size = f32::from(LINE_LABEL_SIZE);
    let baseline = y + (h + font_size * 0.72) / 2.0;
    let _ = writeln!(
        svg,
        r#"    <text x="{}" y="{}" text-anchor="middle" font-family="{SVG_FONTS}" font-size="{}" fill="{color_hex}"{} xml:space="preserve">{}</text>"#,
        fmt_f(label.middle[0]),
        fmt_f(baseline),
        fmt_f(font_size),
        fill_opacity_attr(color_a),
        xml_escape(&label.text),
    );
}

pub(super) fn measure_label_width(text: &str, text_system: &WindowTextSystem) -> f32 {
    measure_text_width(text, LINE_LABEL_SIZE, text_system)
}

fn measure_text_width(text: &str, font_size: Pixels, text_system: &WindowTextSystem) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font(UI_FONT),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = text_system.shape_line(text.to_owned().into(), font_size, &[run], None);
    f32::from(shaped.width)
}

enum PacedOutline {
    Path(String),
    Dot { center: [f32; 2], radius: f32 },
}

/// Builds a closed outline SVG path for a variable-width stroke with smooth
/// semicircular end caps, matching `drawn::paced`'s per-point widths.
fn variable_width_outline(points: &[[f32; 2]], widths: &[f32]) -> PacedOutline {
    let mut clean_pts: Vec<[f32; 2]> = Vec::with_capacity(points.len());
    let mut clean_w: Vec<f32> = Vec::with_capacity(widths.len());
    for (&pt, &w) in points.iter().zip(widths.iter()) {
        if let Some(&prev) = clean_pts.last()
            && (pt[0] - prev[0]).hypot(pt[1] - prev[1]) < 1e-3
        {
            if let Some(last_w) = clean_w.last_mut() {
                *last_w = last_w.max(w);
            }
            continue;
        }
        clean_pts.push(pt);
        clean_w.push(w);
    }
    let n = clean_pts.len();
    if n < 2 {
        return PacedOutline::Dot {
            center: clean_pts.first().copied().unwrap_or(points[0]),
            radius: clean_w.first().copied().unwrap_or(widths[0]) * 0.5,
        };
    }

    let normal = |ix: usize| -> [f32; 2] {
        let a = clean_pts[ix.saturating_sub(1)];
        let b = clean_pts[(ix + 1).min(n - 1)];
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy);
        if len > 1e-6 {
            return [-dy / len, dx / len];
        }
        // 180-degree reversal (`clean_pts[ix - 1] == clean_pts[ix + 1]`): fall
        // back to the incoming segment direction so the ribbon never twists.
        if ix > 0 {
            let prev = clean_pts[ix - 1];
            let curr = clean_pts[ix];
            let (pdx, pdy) = (curr[0] - prev[0], curr[1] - prev[1]);
            let plen = pdx.hypot(pdy);
            if plen > 1e-6 {
                return [-pdy / plen, pdx / plen];
            }
        }
        [0.0, 1.0]
    };

    let mut left: Vec<[f32; 2]> = Vec::with_capacity(n);
    let mut right: Vec<[f32; 2]> = Vec::with_capacity(n);
    for ix in 0..n {
        let [nx, ny] = normal(ix);
        let half = clean_w[ix] * 0.5;
        let [px, py] = clean_pts[ix];
        left.push([px + nx * half, py + ny * half]);
        right.push([px - nx * half, py - ny * half]);
    }

    let mut ring: Vec<[f32; 2]> = Vec::with_capacity(n * 2 + CAP_STEPS * 2);
    ring.extend_from_slice(&left);

    // Semicircular cap around the end point from left[n-1] to right[n-1].
    let end_center = clean_pts[n - 1];
    let end_r = clean_w[n - 1] * 0.5;
    let end_start_angle = (left[n - 1][1] - end_center[1]).atan2(left[n - 1][0] - end_center[0]);
    for step in 1..CAP_STEPS {
        let a = end_start_angle - std::f32::consts::PI * (step as f32 / CAP_STEPS as f32);
        ring.push([
            end_center[0] + end_r * a.cos(),
            end_center[1] + end_r * a.sin(),
        ]);
    }

    ring.extend(right.iter().rev().copied());

    // Semicircular cap around the start point from right[0] to left[0].
    let start_center = clean_pts[0];
    let start_r = clean_w[0] * 0.5;
    let start_angle = (right[0][1] - start_center[1]).atan2(right[0][0] - start_center[0]);
    for step in 1..CAP_STEPS {
        let a = start_angle - std::f32::consts::PI * (step as f32 / CAP_STEPS as f32);
        ring.push([
            start_center[0] + start_r * a.cos(),
            start_center[1] + start_r * a.sin(),
        ]);
    }

    PacedOutline::Path(closed_ring_path(&ring))
}

fn polyline_path(lines: &[Vec<[f32; 2]>]) -> String {
    let mut d = String::new();
    for line in lines {
        let mut iter = line.iter();
        let Some(&first) = iter.next() else {
            continue;
        };
        if !d.is_empty() {
            d.push(' ');
        }
        let _ = write!(d, "M {} {}", fmt_f(first[0]), fmt_f(first[1]));
        for &pt in iter {
            let _ = write!(d, " L {} {}", fmt_f(pt[0]), fmt_f(pt[1]));
        }
    }
    d
}

fn closed_ring_path(ring: &[[f32; 2]]) -> String {
    let mut d = String::new();
    let Some(&first) = ring.first() else {
        return d;
    };
    let _ = write!(d, "M {} {}", fmt_f(first[0]), fmt_f(first[1]));
    for &pt in &ring[1..] {
        let _ = write!(d, " L {} {}", fmt_f(pt[0]), fmt_f(pt[1]));
    }
    d.push_str(" Z");
    d
}

/// Everything a canvas holds, as zoom to fit shows it: its boxes, strokes,
/// shapes, and lines. `None` for an empty canvas.
pub(super) fn content_bounds(document: &Document, frame: &Frame) -> Option<PageRect> {
    let mut all: Option<PageRect> = None;
    let mut include = |rect: PageRect| all = Some(all.map_or(rect, |acc| acc.union(rect)));
    for column in frame.boxes() {
        include(PageRect::of(column.outline()));
    }
    for stroke in document.strokes() {
        if let Some(origin) = ink::origin_of(frame, stroke.anchor())
            && let Some(rect) = stroke_bounds(stroke, origin.at)
        {
            include(rect);
        }
    }
    for shape in document.shapes() {
        if let Some(placed) = placed_shape(frame, shape) {
            let half = shape.look().width.page_units() * 0.5;
            let [l, t, r, b] = placed.bounds();
            if let Some(rect) = PageRect::around([PagePoint::new(l, t), PagePoint::new(r, b)]) {
                include(rect.grow(half));
            }
        }
    }
    for line in connect::export_lines(frame, document) {
        if let Some(rect) = line_bounds(&line) {
            include(rect);
        }
    }
    all
}

fn stroke_bounds(stroke: &Stroke, origin: PagePoint) -> Option<PageRect> {
    let [ox, oy] = origin.coords();
    let widest = stroke.look().pace.iter().copied().fold(1.0f32, f32::max);
    let pad = ink::drawn_width(stroke) * widest * 0.5;
    let rect = PageRect::around(
        stroke
            .points()
            .iter()
            .map(|[x, y]| PagePoint::new(x + ox, y + oy)),
    )?;
    Some(rect.grow(pad))
}

fn sketch_bounds(sketch: &super::sketch::Sketch, at: [f32; 2], width: f32) -> Option<PageRect> {
    let pts = sketch
        .outline
        .iter()
        .flatten()
        .chain(sketch.hatch.iter().flatten())
        .chain(sketch.solid.iter().flatten())
        .map(|[x, y]| PagePoint::new(x + at[0], y + at[1]));
    let rect = PageRect::around(pts)?;
    Some(rect.grow(width * 0.5))
}

fn line_bounds(line: &ExportLine) -> Option<PageRect> {
    let pts = line
        .lines
        .iter()
        .flatten()
        .copied()
        .chain(line.heads.iter().flatten().copied())
        .map(|[x, y]| PagePoint::new(x, y));
    let rect = PageRect::around(pts)?;
    Some(rect.grow(line.width * 0.5))
}

/// Encodes raw image bytes into an embedded PNG `data:` URI. Valid PNGs with no
/// EXIF orientation transform are embedded directly; EXIF-rotated PNGs and
/// other formats go through `upright()` so orientation is always applied and
/// corrupt images return `None` (falling back to the missing-image frame).
fn encode_image_data_uri(raw: &[u8]) -> Option<String> {
    let png_bytes: std::borrow::Cow<'_, [u8]> = if is_valid_upright_png(raw) {
        std::borrow::Cow::Borrowed(raw)
    } else {
        let decoded = upright(raw).ok()?;
        let mut buf = Vec::new();
        decoded
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .ok()?;
        std::borrow::Cow::Owned(buf)
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes.as_ref());
    Some(format!("data:image/png;base64,{b64}"))
}

fn is_valid_upright_png(raw: &[u8]) -> bool {
    if flumen_model::sniff_ext(raw) != Some("png") {
        return false;
    }
    let Ok(mut decoder) =
        ImageReader::with_format(Cursor::new(raw), ImageFormat::Png).into_decoder()
    else {
        return false;
    };
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    if orientation != Orientation::NoTransforms {
        return false;
    }
    DynamicImage::from_decoder(decoder).is_ok()
}

fn mark_at(
    runs: &[(std::ops::Range<u32>, flumen_model::MarkSet)],
    byte: u32,
) -> flumen_model::MarkSet {
    let ix = runs.partition_point(|(range, _)| range.end <= byte);
    match runs.get(ix) {
        Some((range, set)) if range.start <= byte => *set,
        _ => flumen_model::MarkSet::EMPTY,
    }
}

fn token_at(spans: &[Span], byte: u32) -> Option<highlight::Token> {
    let ix = spans.partition_point(|span| span.bytes.end <= byte);
    match spans.get(ix) {
        Some(span) if span.bytes.start <= byte => Some(span.token),
        _ => None,
    }
}

fn font_weight_num(weight: FontWeight) -> u16 {
    weight.0.round() as u16
}

fn hsla_hex(color: Hsla) -> (String, f32) {
    let rgba = color.to_rgb();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    (format!("#{r:02x}{g:02x}{b:02x}"), rgba.a.clamp(0.0, 1.0))
}

fn fill_opacity_attr(alpha: f32) -> String {
    if alpha >= 0.999 {
        String::new()
    } else {
        format!(r#" fill-opacity="{}""#, fmt_f(alpha.clamp(0.0, 1.0)))
    }
}

fn stroke_opacity_attr(alpha: f32) -> String {
    if alpha >= 0.999 {
        String::new()
    } else {
        format!(r#" stroke-opacity="{}""#, fmt_f(alpha.clamp(0.0, 1.0)))
    }
}

fn fmt_f(v: f32) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    let rounded = (v * 100.0).round() / 100.0;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    let mut s = format!("{rounded:.2}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if is_valid_xml_char(c) => out.push(c),
            _ => {}
        }
    }
    out
}

fn xml_escape_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\t' => out.push_str("    "),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if is_valid_xml_char(c) => out.push(c),
            _ => {}
        }
    }
    out
}

fn is_valid_xml_char(c: char) -> bool {
    matches!(
        c as u32,
        0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::sync::{Arc, OnceLock};

    use ::image::{ImageFormat, Rgba, RgbaImage};
    use flumen_model::{
        Block, BlockId, BlockKind, BoxId, BoxSide, CodeLang, Connection, ConnectionId, Document,
        End, EndAt, Fill, Head, HeadingLevel, Image, ImageFit, ImageHash, InkAnchor, InkColor,
        InkWidth, LineStyle, Look, Mark, MarkSpan, Marks, OrderKey, PixelSize, Rough, Shape,
        ShapeId, ShapeKind, SpaceId, Stroke, StrokeId, StrokeLook, TagColor, TextBox, Tint,
    };
    use gpui::{TextSystem, WindowTextSystem};

    use super::*;

    fn test_text_system() -> WindowTextSystem {
        static TEXT_SYSTEM: OnceLock<Arc<TextSystem>> = OnceLock::new();
        let text_system = TEXT_SYSTEM
            .get_or_init(|| Arc::new(TextSystem::new(crate::platform::text_system())))
            .clone();
        WindowTextSystem::new(text_system)
    }

    fn space_id() -> SpaceId {
        SpaceId::from_bytes(&[1; 16]).unwrap()
    }

    fn block_id(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    fn box_id(n: u8) -> BoxId {
        BoxId::from_bytes(&[n; 16]).unwrap()
    }

    fn stroke_id(n: u8) -> StrokeId {
        StrokeId::from_bytes(&[n; 16]).unwrap()
    }

    fn make_block(n: u8, textbox: BoxId, kind: BlockKind, text: &str, spans: &[MarkSpan]) -> Block {
        Block::from_stored(
            block_id(n),
            space_id(),
            Some(textbox),
            OrderKey::from_bytes(vec![0x80 + n]).unwrap(),
            kind,
            text.into(),
            Marks::from_spans(text, spans).unwrap(),
            None,
        )
        .unwrap()
    }

    fn decode_png(bytes: &[u8]) -> RgbaImage {
        ::image::load_from_memory_with_format(bytes, ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    #[test]
    fn empty_canvas_exports_valid_svg_and_png_for_every_background() {
        let doc = Document::canvas(space_id(), None, vec![], vec![], vec![]).unwrap();
        let text_system = test_text_system();

        for bg in CanvasBackground::ALL {
            let svg = canvas_svg(&doc, &text_system, bg, &CardsShown::new(), |_| None);
            assert!(svg.starts_with("<?xml"), "{bg:?}");
            assert!(svg.contains("<svg "), "{bg:?}");
            let png = canvas_png(&doc, &text_system, bg, &CardsShown::new(), |_| None)
                .expect("png renders");
            let img = decode_png(&png);
            assert_eq!(img.dimensions(), (640, 400), "2x empty canvas size");
            let corner = img.get_pixel(4, 4).0;
            match bg {
                CanvasBackground::Light => assert_eq!(corner, [255, 255, 255, 255]),
                CanvasBackground::Dark => assert_eq!(corner, [0x1a, 0x1c, 0x24, 255]),
                CanvasBackground::Transparent => assert_eq!(corner[3], 0),
            }
        }
    }

    #[test]
    fn mixed_canvas_exports_all_elements_to_svg_and_png() {
        let text_system = test_text_system();
        let hash = ImageHash::from_bytes([0x55; 32]);
        let mut yellow_png = Vec::new();
        RgbaImage::from_pixel(60, 40, Rgba([245, 205, 30, 255]))
            .write_to(&mut Cursor::new(&mut yellow_png), ImageFormat::Png)
            .unwrap();

        // Box 1: heading, formatted paragraph (bold, italic, inline code),
        // checklist (checked & unchecked), bullet, numbered, and Rust code block.
        let tb1 = TextBox::from_stored(box_id(1), space_id(), [20.0, 20.0], 340.0, 0)
            .unwrap()
            .with_border(Some(Tint::Tag(TagColor::Blue)));
        // Box 2: flashcard.
        let tb2 = TextBox::from_stored(box_id(2), space_id(), [420.0, 20.0], 260.0, 1).unwrap();
        // Box 3: embedded image.
        let tb3 = TextBox::from_stored(box_id(3), space_id(), [420.0, 180.0], 120.0, 2).unwrap();

        let para_text = "Bold italic code";
        let para_marks = [
            MarkSpan {
                mark: Mark::Bold,
                start: 0,
                end: 4,
            },
            MarkSpan {
                mark: Mark::Italic,
                start: 5,
                end: 11,
            },
            MarkSpan {
                mark: Mark::Code,
                start: 12,
                end: 16,
            },
        ];

        let blocks = vec![
            make_block(
                1,
                box_id(1),
                BlockKind::Heading(HeadingLevel::One),
                "Design & Notes",
                &[],
            ),
            make_block(2, box_id(1), BlockKind::Paragraph, para_text, &para_marks),
            make_block(
                3,
                box_id(1),
                BlockKind::Check { done: true },
                "Done task",
                &[],
            ),
            make_block(
                4,
                box_id(1),
                BlockKind::Check { done: false },
                "Open task",
                &[],
            ),
            make_block(5, box_id(1), BlockKind::Bulleted, "Bullet item", &[]),
            make_block(6, box_id(1), BlockKind::Numbered, "First item", &[]),
            make_block(
                7,
                box_id(1),
                BlockKind::Code(CodeLang::Rust),
                "fn main() {\n    let s = \"hi\";\n}",
                &[],
            ),
            make_block(
                8,
                box_id(2),
                BlockKind::Card,
                "What is SVG?\nScalable Vector Graphics",
                &[],
            ),
            make_block(
                9,
                box_id(3),
                BlockKind::Image {
                    image: Image {
                        hash,
                        size: PixelSize {
                            width: NonZeroU32::new(60).unwrap(),
                            height: NonZeroU32::new(40).unwrap(),
                        },
                    },
                    fit: ImageFit::Box,
                },
                "",
                &[],
            ),
        ];

        // Variable-width ink stroke.
        let mut paced_stroke = Stroke::from_stored(
            stroke_id(1),
            space_id(),
            InkAnchor::Canvas {
                origin: [20.0, 420.0],
            },
            InkWidth::Medium,
            InkColor::Red,
            10,
            vec![[0.0, 0.0], [30.0, 10.0], [60.0, 0.0], [90.0, 12.0]],
        )
        .unwrap();
        let look = StrokeLook {
            pace: vec![1.2, 0.9, 0.7, 1.1],
            ..paced_stroke.look().clone()
        };
        paced_stroke = paced_stroke.with_look(look);

        // Roughr shape with hatching fill.
        let shape = Shape::from_stored(
            ShapeId::from_bytes(&[11; 16]).unwrap(),
            space_id(),
            ShapeKind::Rectangle,
            InkAnchor::Canvas {
                origin: [200.0, 400.0],
            },
            [0.0, 0.0],
            [140.0, 80.0],
            0.0,
            Look {
                stroke: InkColor::Blue,
                fill: Fill::Hatch,
                fill_color: InkColor::Green,
                rough: Rough::Some,
                ..Look::default()
            },
            11,
            None,
        )
        .unwrap();

        // Connector from Box 1 right side to Box 2 left side with arrow + label.
        let conn = Connection::from_stored(
            ConnectionId::from_bytes(&[12; 16]).unwrap(),
            space_id(),
            End {
                at: EndAt::Box {
                    textbox: box_id(1),
                    side: BoxSide::Right,
                },
                head: Head::None,
            },
            End {
                at: EndAt::Box {
                    textbox: box_id(2),
                    side: BoxSide::Left,
                },
                head: Head::Arrow,
            },
            Tint::Text,
            "links to",
            LineStyle::Curve,
            12,
        )
        .unwrap();

        let doc = Document::canvas(
            space_id(),
            None,
            vec![tb1, tb2, tb3],
            blocks,
            vec![paced_stroke],
        )
        .unwrap()
        .with_shapes(vec![shape])
        .with_connections(vec![conn]);

        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |asked| (asked == hash).then(|| yellow_png.clone()),
        );

        // Verify all semantic elements appear in the lossless SVG.
        assert!(svg.contains("Design &amp; Notes"), "XML-escaped heading");
        assert!(svg.contains(r#"font-weight="700""#), "bold mark");
        assert!(svg.contains(r#"font-style="italic""#), "italic mark");
        assert!(
            svg.contains(&format!("{MONO_FONT}, monospace")),
            "inline/block code font"
        );
        assert!(svg.contains("Done task"), "checked checklist text");
        assert!(svg.contains("Open task"), "unchecked checklist text");
        assert!(svg.contains("Bullet item"), "bullet item");
        assert!(svg.contains("1.</text>"), "numbered marker");
        assert!(svg.contains("Rust</text>"), "code language badge");
        // Rust syntax highlighting should color `fn` with light keyword color #8a3a9e.
        assert!(
            svg.contains("#8a3a9e"),
            "syntax-highlighted keyword color in code block"
        );
        assert!(svg.contains("What is SVG?"), "card question");
        assert!(svg.contains("Scalable Vector Graphics"), "card answer");
        assert!(
            svg.contains(">Q</text>") && svg.contains(">A</text>"),
            "card Q/A labels"
        );
        assert!(
            svg.contains("data:image/png;base64,"),
            "embedded base64 image"
        );
        assert!(svg.contains("<polygon "), "connector arrowhead");
        assert!(svg.contains("links to</text>"), "connector label");

        // Verify PNG rendering through resvg + tiny-skia produces crisp non-blank output
        // including the embedded yellow image and dark text/shapes.
        let png = canvas_png(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |asked| (asked == hash).then(|| yellow_png.clone()),
        )
        .expect("PNG renders");
        let img = decode_png(&png);
        assert!(
            img.width() > 800 && img.height() > 800,
            "{:?}",
            img.dimensions()
        );

        let yellow_pixels = img
            .pixels()
            .filter(|p| p.0[0] > 230 && p.0[1] > 190 && p.0[2] < 50)
            .count();
        assert!(
            yellow_pixels > 5000,
            "embedded image rendered into PNG ({yellow_pixels} yellow pixels)"
        );

        let dark_text_pixels = img
            .pixels()
            .filter(|p| p.0[0] < 60 && p.0[1] < 60 && p.0[2] < 65 && p.0[3] == 255)
            .count();
        assert!(
            dark_text_pixels > 1000,
            "vector text rendered into PNG ({dark_text_pixels} dark pixels)"
        );

        // Dark background mode adapts ink/text to light colors on dark ground.
        let dark_svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Dark,
            &CardsShown::new(),
            |asked| (asked == hash).then(|| yellow_png.clone()),
        );
        assert!(
            dark_svg.contains(r##"fill="#1a1c24""##),
            "dark canvas background"
        );
        assert!(dark_svg.contains("#eceef5"), "dark mode light text");
        assert!(dark_svg.contains("#c9a0dc"), "dark mode syntax keyword");

        // Transparent mode omits background rect and keeps alpha 0 outside content.
        let trans_png = canvas_png(
            &doc,
            &text_system,
            CanvasBackground::Transparent,
            &CardsShown::new(),
            |asked| (asked == hash).then(|| yellow_png.clone()),
        )
        .expect("transparent PNG renders");
        let trans_img = decode_png(&trans_png);
        assert_eq!(
            trans_img.get_pixel(2, 2).0[3],
            0,
            "transparent PNG margin has zero alpha"
        );
    }

    /// On a Mac a picture has another font than the screen, and Windows the
    /// same one, which needs no places.
    #[test]
    fn a_run_starts_where_the_screen_has_it_when_the_font_is_another() {
        let text_system = test_text_system();
        let textbox = TextBox::from_stored(box_id(1), space_id(), [0., 0.], 600., 0).unwrap();
        let text = "Some words and code, \u{1f1f9}\u{1f1f7} \u{0639}\u{0631}\u{0628}";
        let code = MarkSpan {
            mark: Mark::Code,
            start: 15,
            end: 19,
        };
        let block = make_block(1, box_id(1), BlockKind::Paragraph, text, &[code]);
        let doc = Document::canvas(space_id(), None, vec![textbox], vec![block], vec![]).unwrap();
        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
        );
        let runs = svg.matches("<tspan x=").count();
        if !on_other_face() {
            assert_eq!(runs, 0);
            return;
        }
        assert_eq!(runs, 5, "words, code, comma, flag, Arabic: {svg}");
    }

    #[test]
    fn code_language_badge_paints_after_code_text_on_pill_background() {
        let text_system = test_text_system();
        let tb = TextBox::from_stored(box_id(1), space_id(), [10.0, 10.0], 260.0, 0).unwrap();
        let code = make_block(
            1,
            box_id(1),
            BlockKind::Code(CodeLang::Python),
            "def very_long_first_line_name(alpha, beta): return alpha + beta",
            &[],
        );
        let doc = Document::canvas(space_id(), None, vec![tb], vec![code], vec![]).unwrap();
        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
        );
        let code_pos = svg.find("very_long_first_line_name").expect("code text");
        let badge_pos = svg.find(">Python</text>").expect("language badge");
        assert!(
            badge_pos > code_pos,
            "language badge must emit after code text so its pill masks long first lines"
        );
    }

    #[test]
    fn a_table_draws_its_grid_and_its_rows_by_their_bands() {
        let text_system = test_text_system();
        let tb = TextBox::from_stored(box_id(1), space_id(), [10.0, 10.0], 300.0, 0).unwrap();
        let kind = BlockKind::Table(flumen_model::Table::new(2, true));
        let table = make_block(1, box_id(1), kind, "Name\tRole\nAda\tEngineer", &[]);
        let doc = Document::canvas(space_id(), None, vec![tb], vec![table], vec![]).unwrap();
        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
        );
        assert!(
            svg.contains(r#"fill="none" stroke="#),
            "the table's outline"
        );
        let y_of = |word: &str| {
            let at = svg.find(&format!(">{word}<")).expect(word);
            let tag = &svg[svg[..at].rfind("<text").expect("its text tag")..at];
            let y = tag
                .split(" y=\"")
                .nth(1)
                .expect("a y")
                .split('"')
                .next()
                .unwrap();
            y.parse::<f32>().unwrap()
        };
        assert_eq!(
            y_of("Name"),
            y_of("Role"),
            "one row's cells sit side by side"
        );
        assert!(
            y_of("Ada") > y_of("Name") + 26.0,
            "the next row is below, past its padding"
        );
        let bold =
            &svg[svg.find(">Name<").unwrap().saturating_sub(200)..svg.find(">Name<").unwrap()];
        assert!(bold.contains("700"), "the header is bold");
    }

    #[test]
    fn corrupt_and_missing_images_fall_back_to_placeholder_frame() {
        let text_system = test_text_system();
        let corrupt_hash = ImageHash::from_bytes([0x66; 32]);
        let tb = TextBox::from_stored(box_id(1), space_id(), [10.0, 10.0], 100.0, 0).unwrap();
        let img_block = make_block(
            1,
            box_id(1),
            BlockKind::Image {
                image: Image {
                    hash: corrupt_hash,
                    size: PixelSize {
                        width: NonZeroU32::new(100).unwrap(),
                        height: NonZeroU32::new(60).unwrap(),
                    },
                },
                fit: ImageFit::Box,
            },
            "",
            &[],
        );
        let doc = Document::canvas(space_id(), None, vec![tb], vec![img_block], vec![]).unwrap();
        // Valid 8-byte PNG signature followed by garbage must not emit `<image>`.
        let corrupt_png = b"\x89PNG\r\n\x1a\nnot-a-valid-png".to_vec();
        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| Some(corrupt_png.clone()),
        );
        assert!(
            !svg.contains("<image "),
            "corrupt PNG must fall back to placeholder rect"
        );
        let (color, _) = hsla_hex(Theme::light().chrome);
        assert!(
            svg.contains(&format!(r#"fill="{color}""#)),
            "placeholder fill"
        );
    }

    #[test]
    fn edge_cases_strokes_translucent_connectors_rotated_shapes_and_clamped_png() {
        use flumen_model::Dash;
        let text_system = test_text_system();

        // 1. Paced stroke with all-duplicate points -> circle dot; 180-deg reversal -> valid path;
        //    single-point dot; translucent connector -> grouped `<g opacity=...>`; rotated solid shape.
        let mut dup = Stroke::from_stored(
            stroke_id(1),
            space_id(),
            InkAnchor::Canvas {
                origin: [10.0, 10.0],
            },
            InkWidth::Bold,
            InkColor::Blue,
            0,
            vec![[0.0, 0.0], [0.0, 0.0]],
        )
        .unwrap();
        let dup_look = StrokeLook {
            pace: vec![1.0, 1.3],
            ..dup.look().clone()
        };
        dup = dup.with_look(dup_look);

        let mut fold = Stroke::from_stored(
            stroke_id(2),
            space_id(),
            InkAnchor::Canvas {
                origin: [40.0, 10.0],
            },
            InkWidth::Medium,
            InkColor::Green,
            1,
            vec![[0.0, 0.0], [0.0, 30.0], [0.0, 0.0]],
        )
        .unwrap();
        let fold_look = StrokeLook {
            pace: vec![1.0, 1.0, 1.0],
            ..fold.look().clone()
        };
        fold = fold.with_look(fold_look);

        let shape = Shape::from_stored(
            ShapeId::from_bytes(&[20; 16]).unwrap(),
            space_id(),
            ShapeKind::Diamond,
            InkAnchor::Canvas {
                origin: [80.0, 20.0],
            },
            [0.0, 0.0],
            [90.5, 50.3],
            std::f32::consts::FRAC_PI_4,
            Look {
                stroke: InkColor::Red,
                fill: Fill::Solid,
                fill_color: InkColor::Custom([20, 120, 220]),
                dash: Dash::Dashed,
                rough: Rough::None,
                opacity: 75,
                ..Look::default()
            },
            2,
            None,
        )
        .unwrap();

        let conn = Connection::from_stored(
            ConnectionId::from_bytes(&[21; 16]).unwrap(),
            space_id(),
            End {
                at: EndAt::Free { at: [10.0, 90.0] },
                head: Head::None,
            },
            End {
                at: EndAt::Free { at: [150.0, 90.0] },
                head: Head::Arrow,
            },
            Tint::Text,
            "a  b",
            LineStyle::Elbow,
            3,
        )
        .unwrap()
        .styled(
            Look {
                opacity: 60,
                ..Look::default()
            },
            InkAnchor::Canvas { origin: [0.0, 0.0] },
            None,
        );

        // Blank card + spare trailing paragraph.
        let tb = TextBox::from_stored(box_id(1), space_id(), [10.0, 120.0], 200.0, 0).unwrap();
        let card = make_block(1, box_id(1), BlockKind::Card, "\n", &[]);
        let spare = make_block(2, box_id(1), BlockKind::Paragraph, "", &[]);

        let doc = Document::canvas(
            space_id(),
            None,
            vec![tb],
            vec![card, spare],
            vec![dup, fold],
        )
        .unwrap()
        .with_shapes(vec![shape])
        .with_connections(vec![conn]);

        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Dark,
            &CardsShown::new(),
            |_| None,
        );
        assert!(
            svg.contains("<circle "),
            "collapsed duplicate paced stroke emits dot"
        );
        assert!(
            svg.contains(r#"<g opacity="0.6">"#),
            "translucent connector grouped"
        );
        assert!(
            svg.contains("Question</text>") && svg.contains("Answer</text>"),
            "blank card placeholders"
        );
        assert!(
            svg.contains("a  b</text>"),
            "connector label spaces preserved"
        );
        assert!(!svg.contains("NaN"), "no NaN coordinates in SVG");

        // Opaque Dark PNG must have solid alpha=255 even on bottom-right edge pixel.
        let png = canvas_png(
            &doc,
            &text_system,
            CanvasBackground::Dark,
            &CardsShown::new(),
            |_| None,
        )
        .expect("dark PNG renders");
        let img = decode_png(&png);
        let br = img.get_pixel(img.width() - 1, img.height() - 1).0;
        assert_eq!(
            br,
            [0x1a, 0x1c, 0x24, 255],
            "opaque dark PNG has no edge fringe"
        );

        // Large canvas clamps cleanly to MAX_PNG_SIDE without losing opaque edge pixels.
        let huge_stroke = Stroke::from_stored(
            stroke_id(9),
            space_id(),
            InkAnchor::Canvas { origin: [0.0, 0.0] },
            InkWidth::Bold,
            InkColor::Ink,
            0,
            vec![[0.0, 0.0], [9500.3, 4100.7]],
        )
        .unwrap();
        let huge = Document::canvas(space_id(), None, vec![], vec![], vec![huge_stroke]).unwrap();
        let huge_png = canvas_png(
            &huge,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
        )
        .expect("huge PNG clamps");
        let huge_img = decode_png(&huge_png);
        assert_eq!(huge_img.width(), MAX_PNG_SIDE);
        assert_eq!(
            huge_img
                .get_pixel(huge_img.width() - 1, huge_img.height() - 1)
                .0,
            [255, 255, 255, 255],
            "clamped opaque light PNG has solid white right/bottom edge"
        );

        // A fitted render keeps to max_side, says how it maps to the canvas,
        // and is never drawn larger than the 2x export.
        let fit = canvas_png_fit(
            &huge,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
            1568,
        )
        .expect("fitted PNG renders");
        let fit_img = decode_png(&fit.png);
        assert_eq!([fit_img.width(), fit_img.height()], fit.pixels);
        assert_eq!(fit.pixels[0], 1568);
        let [x, y, width, _] = fit.bounds;
        assert!(x <= -EXPORT_PAD && y <= -EXPORT_PAD, "{x}, {y}");
        assert!(
            (width * fit.scale - 1568.0).abs() < 1.0,
            "{width} * {}",
            fit.scale
        );
        let small = canvas_png_fit(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
            4096,
        )
        .expect("small PNG renders");
        assert_eq!(small.scale, PNG_SCALE);
    }
    #[test]
    fn a_gradient_a_box_background_and_a_frame_show_in_the_svg_and_the_png() {
        use flumen_model::{BoxFill, Gradient, GradientDir};
        let text_system = test_text_system();
        let red = InkColor::Custom([255, 0, 0]);
        let blue = InkColor::Custom([0, 0, 255]);
        let shape = Shape::from_stored(
            ShapeId::from_bytes(&[30; 16]).unwrap(),
            space_id(),
            ShapeKind::Rectangle,
            InkAnchor::Canvas { origin: [0.0, 0.0] },
            [0.0, 0.0],
            [100.0, 100.0],
            0.0,
            Look {
                stroke: red,
                fill: Fill::Solid,
                fill_color: red,
                rough: Rough::None,
                gradient: Some(Gradient {
                    to: blue,
                    dir: GradientDir::Down,
                }),
                ..Look::default()
            },
            2,
            None,
        )
        .unwrap();
        let frame = Shape::from_stored(
            ShapeId::from_bytes(&[31; 16]).unwrap(),
            space_id(),
            ShapeKind::Frame,
            InkAnchor::Canvas { origin: [0.0, 0.0] },
            [-50.0, -50.0],
            [500.0, 300.0],
            0.0,
            Look::frame(),
            3,
            None,
        )
        .unwrap()
        .with_title("Group & A");
        let tb = TextBox::from_stored(box_id(1), space_id(), [200.0, 40.0], 200.0, 1)
            .unwrap()
            .with_fill(Some(BoxFill {
                color: Tint::Tag(TagColor::Teal),
                gradient: Some((Tint::Tag(TagColor::Pink), GradientDir::Right)),
            }));
        let block = make_block(1, box_id(1), BlockKind::Paragraph, "Boxed", &[]);
        let doc = Document::canvas(space_id(), None, vec![tb], vec![block], vec![])
            .unwrap()
            .with_shapes(vec![shape, frame]);

        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
        );
        assert!(
            svg.contains(r#"x1="0" y1="0" x2="0" y2="1""#),
            "the shape's gradient runs down: {svg}"
        );
        assert!(svg.contains("url(#fill-"), "the shape's inside names it");
        assert!(
            svg.contains(r#"x1="0" y1="0" x2="1" y2="0""#) && svg.contains("url(#bg-"),
            "the box's background runs right"
        );
        assert!(svg.contains(">Group &amp; A</text>"), "the frame's title");
        // A card's corners are 8 too, so the frame is found by its title,
        // which paints right after its rectangle.
        let frame_at = svg
            .find(">Group &amp; A</text>")
            .expect("the frame's title");
        let box_at = svg.find(">Boxed</text>").expect("the box's text");
        let shape_at = svg.find("url(#fill-").unwrap();
        assert!(
            frame_at < box_at && frame_at < shape_at,
            "the frame paints under everything, though it is the newest"
        );

        let fit = canvas_png_fit(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
            4096,
        )
        .expect("the PNG renders");
        let img = decode_png(&fit.png);
        let [x, y, ..] = fit.bounds;
        let pixel = |cx: f32, cy: f32| {
            img.get_pixel(((cx - x) * fit.scale) as u32, ((cy - y) * fit.scale) as u32)
                .0
        };
        let (top, bottom) = (pixel(50.0, 8.0), pixel(50.0, 92.0));
        assert!(top[0] > 200 && top[2] < 60, "red at the top: {top:?}");
        assert!(
            bottom[2] > 200 && bottom[0] < 60,
            "blue at the bottom: {bottom:?}"
        );
    }

    #[test]
    fn a_boxs_text_colour_size_and_alignment_show_in_the_svg() {
        use flumen_model::{BoxText, TextAlign, TextSize};
        let text_system = test_text_system();
        let pink = Tint::Tag(TagColor::Pink);
        let look = BoxText {
            color: pink,
            size: TextSize::Huge,
            align: TextAlign::Right,
        };
        let tb = TextBox::from_stored(box_id(1), space_id(), [0.0, 0.0], 400.0, 1)
            .unwrap()
            .with_text(look);
        let block = make_block(1, box_id(1), BlockKind::Paragraph, "Hi", &[]);
        let doc = Document::canvas(space_id(), None, vec![tb], vec![block], vec![]).unwrap();
        let svg = canvas_svg(
            &doc,
            &text_system,
            CanvasBackground::Light,
            &CardsShown::new(),
            |_| None,
        );
        let row = svg
            .lines()
            .find(|line| line.contains(">Hi</text>"))
            .expect("the box's text");
        let (pink_hex, _) = hsla_hex(CanvasBackground::Light.theme().tint(pink));
        assert!(row.contains(r#"font-size="36""#), "extra large: {row}");
        assert!(
            row.contains(&format!(r#"fill="{pink_hex}""#)),
            "pink: {row}"
        );
        let x: f32 = row
            .split(r#"<text x=""#)
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|x| x.parse().ok())
            .expect("the row's x");
        assert!(x > 300.0, "on the right of a 400 wide box: {row}");
    }

    #[test]
    fn a_note_card_draws_what_its_lookup_gives_and_a_link_card_its_address() {
        use super::super::embed::CardShows;
        let text_system = test_text_system();
        let shown = SpaceId::from_bytes(&[9; 16]).unwrap();
        let hidden = SpaceId::from_bytes(&[8; 16]).unwrap();
        let boxes: Vec<TextBox> = (1..=3)
            .map(|n| {
                TextBox::from_stored(
                    box_id(n),
                    space_id(),
                    [0.0, n as f32 * 200.],
                    280.0,
                    n as u64,
                )
                .unwrap()
            })
            .collect();
        let card = |n: u8, target| {
            make_block(n, box_id(n), BlockKind::NoteCard { target }, "", &[])
                .with_aside(&format!("Last title {n}"))
        };
        let link = make_block(3, box_id(3), BlockKind::LinkCard, "Docs", &[])
            .with_aside("https://example.com/docs");
        let doc = Document::canvas(
            space_id(),
            None,
            boxes,
            vec![card(1, shown), card(2, hidden), link],
            vec![],
        )
        .unwrap();
        let page = Document::pages(
            shown,
            vec![
                Block::from_stored(
                    block_id(7),
                    shown,
                    None,
                    OrderKey::from_bytes(vec![0x80]).unwrap(),
                    BlockKind::Paragraph,
                    "Book the flights".into(),
                    Marks::plain(16),
                    None,
                )
                .unwrap(),
            ],
            vec![],
        )
        .unwrap();
        let mut cards = CardsShown::new();
        cards.insert(
            shown,
            CardShows {
                title: "Lisbon plan".into(),
                below: None,
                look: CardLook::Live,
                page: Some(page),
            },
        );
        let svg = canvas_svg(&doc, &text_system, CanvasBackground::Light, &cards, |_| {
            None
        });
        assert!(
            svg.contains(">Lisbon plan</text>"),
            "the title the lookup gives: {svg}"
        );
        assert!(
            svg.contains(">Book the flights</text>"),
            "the page's first lines: {svg}"
        );
        assert!(
            svg.contains(">Note card</text>"),
            "a card the lookup leaves out: {svg}"
        );
        assert!(!svg.contains("Last title 2"), "never its last title: {svg}");
        assert!(svg.contains(">Docs</text>"), "a link card's title: {svg}");
        assert!(
            svg.contains(">https://example.com/docs</text>"),
            "and its address: {svg}"
        );
    }

    #[test]
    fn a_note_cards_callout_keeps_its_tint() {
        use super::super::embed::CardShows;
        let text_system = test_text_system();
        let shown = SpaceId::from_bytes(&[9; 16]).unwrap();
        let textbox = TextBox::from_stored(box_id(1), space_id(), [0.0, 0.0], 280.0, 1).unwrap();
        let card = make_block(1, box_id(1), BlockKind::NoteCard { target: shown }, "", &[]);
        let doc = Document::canvas(space_id(), None, vec![textbox], vec![card], vec![]).unwrap();
        let look = flumen_model::CalloutLook::Warning;
        let page = Document::pages(
            shown,
            vec![
                Block::from_stored(
                    block_id(7),
                    shown,
                    None,
                    OrderKey::from_bytes(vec![0x80]).unwrap(),
                    BlockKind::Callout(flumen_model::Callout::new(look)),
                    "Mind the gap".into(),
                    Marks::plain(12),
                    None,
                )
                .unwrap(),
            ],
            vec![],
        )
        .unwrap();
        let mut cards = CardsShown::new();
        cards.insert(
            shown,
            CardShows {
                title: "Trip".into(),
                below: None,
                look: CardLook::Live,
                page: Some(page),
            },
        );
        let svg = canvas_svg(&doc, &text_system, CanvasBackground::Light, &cards, |_| {
            None
        });
        let (band, _) = super::super::callout::colors(look, &Theme::light());
        let (hex, _) = hsla_hex(band);
        assert!(
            svg.contains(&format!(r#"fill="{hex}""#)),
            "the callout's band under its text: {svg}"
        );
    }
}
