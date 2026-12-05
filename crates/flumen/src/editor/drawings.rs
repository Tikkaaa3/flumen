//! Rasterizes a Space's ink strokes into PNG drawings for Markdown export:
//! one PNG per block on Pages (`after: Some(block)`), or one PNG of the whole
//! canvas's ink over its images (`after: None`).

use std::collections::HashMap;
use std::io::Cursor;
use std::ops::Range;
use std::rc::Rc;

use ::image::imageops::{FilterType, resize};
use ::image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use flumen_model::{
    BlockId, BoxId, ConnectionId, Document, ImageHash, InkColor, Layout, Shape, ShapeId, ShapeKind,
    Stroke, StrokeId, TagColor, Tint,
};
use gpui::{Bounds, Pixels, WindowTextSystem, px};

use super::connect::{self, ExportLine};
use super::drawn;
use super::image::upright;
use super::ink;
use super::layout;
use super::picks::placed_shape;
use super::surface::{self, Frame, InkOn, Metrics, PagePoint, PageRect, Placed, Shown, Surface};

/// Pixels per page unit before any cap scaling.
const SCALE: f32 = 2.0;
/// Breathing room around the cropped strokes or canvas content, in page units.
const PAD: f32 = 8.0;
/// Longest side of an exported PNG in pixels; larger drawings scale down.
const MAX_SIDE: u32 = 8192;

#[allow(dead_code)]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Drawing {
    pub after: Option<BlockId>,
    pub png: Vec<u8>,
}

/// Renders the PNG drawings a Markdown export links for `document`, placing
/// blocks with `text_system` so strokes on wrapped rows and characters resolve
/// where the editor puts them without needing an open window. Reads canvas
/// images with `image_bytes`, so an export can call it off the main thread.
pub fn drawings(
    document: &Document,
    text_system: &WindowTextSystem,
    image_bytes: impl Fn(ImageHash) -> Option<Vec<u8>>,
) -> Vec<Drawing> {
    if document.strokes().len() == 0
        && document.shapes().len() == 0
        && document.connections().len() == 0
    {
        return vec![];
    }
    let frame = place_document(document, text_system);
    drawings_in_frame(document, &frame, image_bytes)
}

/// Places every block of `document` into a settled `Frame` using the same
/// layout and surface rules `DocumentEditor` uses.
pub(crate) fn place_document(document: &Document, text_system: &WindowTextSystem) -> Frame {
    let markers = document.markers();
    match document.layout() {
        Layout::Pages => {
            let surface = Surface::a4();
            let room = surface.room();
            let placed = document
                .iter()
                .zip(markers)
                .map(|((block, _), marker)| {
                    let layout = layout::image(block, room)
                        .unwrap_or_else(|| layout::shape_with(block, room, text_system));
                    Placed {
                        id: block.id(),
                        metrics: Metrics::Measured(Rc::new(layout)),
                        marker,
                        spare: false,
                    }
                })
                .collect();
            surface.place(placed)
        }
        // A PDF note's marks sit on its pages as a note space's do.
        Layout::Canvas | Layout::Pdf => {
            let mut runs: Vec<(Shown, Range<usize>)> = vec![];
            let labels = flumen_model::shape_labels(document);
            let mut placed = Vec::with_capacity(document.iter().len());
            let spare = super::canvas::spare_lines(document, None);
            for (ix, ((block, _), marker)) in document.iter().zip(markers).enumerate() {
                let textbox = block
                    .textbox()
                    .and_then(|id| document.textbox(id))
                    .expect("every block of a canvas is in a box it holds");
                let room = surface::box_room(px(textbox.width()), textbox.text());
                let layout = layout::image(block, room)
                    .unwrap_or_else(|| layout::shape_with(block, room, text_system));
                placed.push(Placed {
                    id: block.id(),
                    metrics: Metrics::Measured(Rc::new(layout)),
                    marker,
                    spare: spare[ix],
                });
                match runs.last_mut() {
                    Some((last, run)) if last.id == textbox.id() => run.end = ix + 1,
                    _ => runs.push((
                        surface::shown_on(
                            Shown::from(textbox),
                            document.layout(),
                            labels.contains(&textbox.id()),
                        ),
                        ix..ix + 1,
                    )),
                }
            }
            surface::place_canvas(placed, runs)
        }
    }
}

/// Box `id` of a note space placed alone, as `place_document` places it,
/// which shapes no other box's text. `None` for a box the note lacks.
pub(crate) fn place_box(
    document: &Document,
    id: BoxId,
    text_system: &WindowTextSystem,
) -> Option<Frame> {
    let textbox = document.textbox(id)?;
    let run = document.box_blocks(id)?;
    let spare = super::canvas::spare_lines(document, None);
    let room = surface::box_room(px(textbox.width()), textbox.text());
    let placed: Vec<Placed> = document
        .markers()
        .into_iter()
        .enumerate()
        .filter(|(ix, _)| run.contains(ix))
        .map(|(ix, marker)| {
            let block = document.get(ix)?;
            let layout = layout::image(block, room)
                .unwrap_or_else(|| layout::shape_with(block, room, text_system));
            Some(Placed {
                id: block.id(),
                metrics: Metrics::Measured(Rc::new(layout)),
                marker,
                spare: spare[ix],
            })
        })
        .collect::<Option<_>>()?;
    let blocks = 0..placed.len();
    Some(surface::place_canvas(
        placed,
        vec![(
            surface::shown_on(
                Shown::from(textbox),
                document.layout(),
                flumen_model::label_shape(document, id).is_some(),
            ),
            blocks,
        )],
    ))
}

pub(crate) fn drawings_in_frame(
    document: &Document,
    frame: &Frame,
    image_bytes: impl Fn(ImageHash) -> Option<Vec<u8>>,
) -> Vec<Drawing> {
    match document.layout() {
        Layout::Pages => pages_drawings(document, frame),
        Layout::Canvas | Layout::Pdf => canvas_drawing(document, frame, image_bytes)
            .into_iter()
            .collect(),
    }
}

/// One thing an image draws, by paint order, in page units.
enum Art {
    /// A line of one width, or of one width per point.
    Line {
        points: Vec<[f32; 2]>,
        width: f32,
        pace: Vec<f32>,
        color: InkColor,
        opacity: u8,
    },
    /// The inside of a closed ring.
    Fill {
        ring: Vec<[f32; 2]>,
        color: InkColor,
        opacity: u8,
    },
}

impl Art {
    fn bounds(&self) -> Option<PageRect> {
        let (points, grow): (&[[f32; 2]], f32) = match self {
            Art::Line {
                points,
                width,
                pace,
                ..
            } => {
                let widest = pace.iter().copied().fold(1f32, f32::max);
                (points, width * widest / 2.)
            }
            Art::Fill { ring, .. } => (ring, 0.),
        };
        let rect = PageRect::around(points.iter().map(|[x, y]| PagePoint::new(*x, *y)))?;
        Some(rect.grow(grow))
    }
}

fn stroke_art(stroke: &Stroke, origin: PagePoint) -> Art {
    let [ox, oy] = origin.coords();
    let width = ink::drawn_width(stroke);
    // A highlighter follows the smoothed line it paints along, at one width.
    let highlighter = stroke.pen() == flumen_model::PenKind::Highlighter;
    let points = match highlighter {
        true => ink::band_line(stroke.points(), width),
        false => stroke.points().to_vec(),
    };
    Art::Line {
        points: points.iter().map(|[x, y]| [x + ox, y + oy]).collect(),
        width,
        pace: match highlighter {
            true => vec![],
            false => stroke.look().pace.clone(),
        },
        color: stroke.color(),
        opacity: stroke.opacity(),
    }
}

/// What a shape draws: its fill, then its hatching, then its outline.
fn shape_art(shape: &Shape, placed: &drawn::Placed) -> Vec<Art> {
    let sketch = drawn::sketch_of(shape, placed, false);
    let look = shape.look();
    let [x, y] = placed.at;
    let moved = |line: &Vec<[f32; 2]>| -> Vec<[f32; 2]> {
        line.iter().map(|[px, py]| [px + x, py + y]).collect()
    };
    let width = look.width.page_units();
    let line = |points: Vec<[f32; 2]>, width: f32, color: InkColor| Art::Line {
        points,
        width,
        pace: vec![],
        color,
        opacity: look.opacity,
    };
    let mut art = vec![];
    if let Some(solid) = &sketch.solid {
        art.push(Art::Fill {
            ring: moved(solid),
            color: look.fill_color,
            opacity: look.opacity,
        });
    }
    art.extend(
        sketch
            .hatch
            .iter()
            .map(|points| line(moved(points), (width * 0.5).max(0.75), look.fill_color)),
    );
    art.extend(
        sketch
            .outline
            .iter()
            .map(|points| line(moved(points), width, look.stroke)),
    );
    art
}

fn line_art(line: ExportLine) -> Vec<Art> {
    let ExportLine {
        lines,
        heads,
        width,
        color,
        opacity,
        ..
    } = line;
    lines
        .into_iter()
        .map(|points| Art::Line {
            points,
            width,
            pace: vec![],
            color,
            opacity,
        })
        .chain(heads.into_iter().map(|ring| Art::Fill {
            ring: ring.to_vec(),
            color,
            opacity,
        }))
        .collect()
}

fn pages_drawings(document: &Document, frame: &Frame) -> Vec<Drawing> {
    let mut lines: Vec<ExportLine> = connect::export_lines(frame, document);
    let mut out = vec![];
    for (ix, (block, _)) in document.iter().enumerate() {
        let mut art: Vec<(u64, Art)> = document
            .strokes_in(block.id())
            .filter_map(|stroke| {
                let origin = frame.ink_origin(ink::spot(stroke.anchor(), ix))?;
                Some((stroke.seq(), stroke_art(stroke, origin.at)))
            })
            .collect();
        for shape in document.shapes_in(block.id()) {
            if let Some(placed) = placed_shape(frame, shape) {
                art.extend(
                    shape_art(shape, &placed)
                        .into_iter()
                        .map(|a| (shape.seq(), a)),
                );
            }
        }
        let (here, rest): (Vec<_>, Vec<_>) = lines
            .into_iter()
            .partition(|line| line.block == Some(block.id()));
        lines = rest;
        for line in here {
            let seq = line.seq;
            art.extend(line_art(line).into_iter().map(|a| (seq, a)));
        }
        if art.is_empty() {
            continue;
        }
        art.sort_by_key(|(seq, _)| *seq);
        let art: Vec<Art> = art.into_iter().map(|(_, art)| art).collect();
        let bounds = art
            .iter()
            .filter_map(Art::bounds)
            .reduce(PageRect::union)
            .expect("non-empty art")
            .grow(PAD);
        let png = render_png(bounds, &[], &art);
        out.push(Drawing {
            after: Some(block.id()),
            png,
        });
    }
    out
}

fn canvas_drawing(
    document: &Document,
    frame: &Frame,
    image_bytes: impl Fn(ImageHash) -> Option<Vec<u8>>,
) -> Option<Drawing> {
    // Ink on a box's text paints with that box, at the box's place in the
    // one paint order the bare canvas's drawings share with the boxes.
    let mut art: Vec<((u64, u64), Art)> = document
        .strokes()
        .filter_map(|stroke| {
            let origin = ink::origin_of(frame, stroke.anchor())?;
            let layer = match origin.on {
                InkOn::Box(ix) => (frame.boxes()[ix].seq, stroke.seq() + 1),
                _ => (stroke.seq(), 0),
            };
            Some((layer, stroke_art(stroke, origin.at)))
        })
        .collect();
    for shape in document.shapes() {
        if let Some(placed) = placed_shape(frame, shape) {
            let layer = (shape.seq(), 0);
            art.extend(shape_art(shape, &placed).into_iter().map(|a| (layer, a)));
        }
    }
    for line in connect::export_lines(frame, document) {
        let layer = (line.seq, 0);
        art.extend(line_art(line).into_iter().map(|a| (layer, a)));
    }
    if art.is_empty() {
        return None;
    }
    art.sort_by_key(|(layer, _)| *layer);
    let art: Vec<Art> = art.into_iter().map(|(_, art)| art).collect();

    let mut pieces = frame.image_pieces();
    pieces.sort_by_key(|piece| frame.boxes()[piece.on].seq);
    let mut decoded_cache: HashMap<ImageHash, Option<Rc<DynamicImage>>> = HashMap::new();
    let mut images: Vec<(Bounds<Pixels>, Rc<DynamicImage>)> = vec![];
    for piece in pieces {
        let decoded = decoded_cache
            .entry(piece.hash)
            .or_insert_with(|| {
                let bytes = image_bytes(piece.hash)?;
                upright(&bytes).ok().map(Rc::new)
            })
            .clone();
        if let Some(image) = decoded {
            images.push((piece.bounds, image));
        }
    }

    let art_bounds = art.iter().filter_map(Art::bounds).reduce(PageRect::union)?;
    let bounds = images
        .iter()
        .fold(art_bounds, |acc, (rect, _)| acc.union(PageRect::of(*rect)))
        .grow(PAD);
    let png = render_png(bounds, &images, &art);
    Some(Drawing { after: None, png })
}

fn render_png(
    bounds: PageRect,
    images: &[(Bounds<Pixels>, Rc<DynamicImage>)],
    art: &[Art],
) -> Vec<u8> {
    let [left, top] = bounds.origin().coords();
    let width_units = f32::from(bounds.width()).max(1.0);
    let height_units = f32::from(bounds.height()).max(1.0);
    let longest = width_units.max(height_units);
    let scale = if longest * SCALE > MAX_SIDE as f32 {
        MAX_SIDE as f32 / longest
    } else {
        SCALE
    };
    let width = ((width_units * scale).ceil() as u32).clamp(1, MAX_SIDE);
    let height = ((height_units * scale).ceil() as u32).clamp(1, MAX_SIDE);

    let mut raster = Raster::new(width, height);
    for (rect, image) in images {
        raster.draw_image(*rect, image, [left, top], scale);
    }
    let at = |[x, y]: [f32; 2]| [(x - left) * scale, (y - top) * scale];
    for item in art {
        match item {
            Art::Line {
                points,
                width,
                pace,
                color,
                opacity,
            } => {
                let points: Vec<[f32; 2]> = points.iter().copied().map(at).collect();
                let radius = width * scale * 0.5;
                let alpha = f32::from(*opacity) / 100.;
                if pace.len() == points.len() && points.len() > 1 {
                    for (pair, widths) in points.windows(2).zip(pace.windows(2)) {
                        let radius = radius * (widths[0] + widths[1]) / 2.;
                        raster.draw_stroke(pair, radius, ink_rgb(*color), alpha);
                    }
                } else {
                    raster.draw_stroke(&points, radius, ink_rgb(*color), alpha);
                }
            }
            Art::Fill {
                ring,
                color,
                opacity,
            } => {
                let ring: Vec<[f32; 2]> = ring.iter().copied().map(at).collect();
                raster.fill_ring(&ring, ink_rgb(*color), f32::from(*opacity) / 100.);
            }
        }
    }
    raster.into_png()
}

/// Light-palette ink colours so `InkColor::Ink` and the three accents read
/// on the exported PNG's white background regardless of the window theme.
/// The colour a drawing image shows, in the light palette, since an exported
/// file has no theme of its own.
pub(crate) fn ink_rgb(color: InkColor) -> [u8; 3] {
    match color {
        InkColor::Ink => [0x29, 0x25, 0x24],
        InkColor::Red => [0xc4, 0x30, 0x2b],
        InkColor::Blue => [0x1f, 0x4f, 0xbf],
        InkColor::Green => [0x2f, 0x7d, 0x32],
        InkColor::Tint(Tint::Text) => [0x29, 0x25, 0x24],
        InkColor::Tint(Tint::Tag(color)) => match color {
            TagColor::Red => [0x9b, 0x2c, 0x2c],
            TagColor::Orange => [0x8a, 0x4a, 0x16],
            TagColor::Yellow => [0x6e, 0x54, 0x0a],
            TagColor::Green => [0x2f, 0x6b, 0x30],
            TagColor::Teal => [0x1f, 0x63, 0x66],
            TagColor::Blue => [0x2b, 0x4f, 0x9b],
            TagColor::Purple => [0x6b, 0x3f, 0x97],
            TagColor::Pink => [0x96, 0x3a, 0x68],
        },
        InkColor::Custom(rgb) | InkColor::Tint(Tint::Hex(rgb)) => rgb,
    }
}

struct Raster {
    image: RgbaImage,
    mask: Vec<u8>,
    touched: Vec<usize>,
}

impl Raster {
    fn new(width: u32, height: u32) -> Self {
        let len = width as usize * height as usize;
        Self {
            image: RgbaImage::from_pixel(width, height, Rgba([255, 255, 255, 255])),
            mask: vec![0; len],
            touched: Vec::new(),
        }
    }

    fn draw_image(
        &mut self,
        bounds: Bounds<Pixels>,
        image: &DynamicImage,
        crop_origin: [f32; 2],
        scale: f32,
    ) {
        let x0 = ((f32::from(bounds.left()) - crop_origin[0]) * scale).round() as i64;
        let y0 = ((f32::from(bounds.top()) - crop_origin[1]) * scale).round() as i64;
        let x1 = ((f32::from(bounds.right()) - crop_origin[0]) * scale).round() as i64;
        let y1 = ((f32::from(bounds.bottom()) - crop_origin[1]) * scale).round() as i64;
        let dst_w = (x1 - x0).max(1) as u32;
        let dst_h = (y1 - y0).max(1) as u32;
        let rgba = image.to_rgba8();
        let scaled = if rgba.dimensions() == (dst_w, dst_h) {
            rgba
        } else {
            resize(&rgba, dst_w, dst_h, FilterType::Triangle)
        };
        let width = self.image.width() as i64;
        let height = self.image.height() as i64;
        let dst_pixels = self.image.as_mut();
        for dy in 0..dst_h {
            let py = y0 + dy as i64;
            if py < 0 || py >= height {
                continue;
            }
            for dx in 0..dst_w {
                let px = x0 + dx as i64;
                if px < 0 || px >= width {
                    continue;
                }
                let src = scaled.get_pixel(dx, dy).0;
                let a = src[3] as u32;
                if a == 0 {
                    continue;
                }
                let base = (py as usize * width as usize + px as usize) * 4;
                for c in 0..3 {
                    let dst = dst_pixels[base + c] as u32;
                    dst_pixels[base + c] =
                        ((src[c] as u32 * a + dst * (255 - a) + 127) / 255) as u8;
                }
            }
        }
    }

    /// Round-capped, round-joined polyline coverage rasterizer. The distance
    /// from a pixel centre to the polyline is the minimum distance to its
    /// segments, so taking the maximum capsule coverage across segments gives
    /// exact round caps and round joins without double-darkening overlaps.
    fn draw_stroke(&mut self, points: &[[f32; 2]], radius: f32, color: [u8; 3], alpha: f32) {
        if points.is_empty() {
            return;
        }
        let width = self.image.width();
        let height = self.image.height();
        if width == 0 || height == 0 {
            return;
        }
        let r = radius.max(0.5);
        let reach = r + 0.5;
        let mut segment = |a: [f32; 2], b: [f32; 2]| {
            let min_x = (a[0].min(b[0]) - reach).floor().max(0.0) as u32;
            let max_x = ((a[0].max(b[0]) + reach).ceil().max(0.0) as u32).min(width);
            let min_y = (a[1].min(b[1]) - reach).floor().max(0.0) as u32;
            let max_y = ((a[1].max(b[1]) + reach).ceil().max(0.0) as u32).min(height);
            for y in min_y..max_y {
                let py = y as f32 + 0.5;
                let row = y as usize * width as usize;
                for x in min_x..max_x {
                    let px = x as f32 + 0.5;
                    let d = dist_to_segment([px, py], a, b);
                    if d < reach {
                        let cov = ((reach - d).clamp(0.0, 1.0) * 255.0).round() as u8;
                        if cov > 0 {
                            let idx = row + x as usize;
                            if self.mask[idx] == 0 {
                                self.touched.push(idx);
                            }
                            if cov > self.mask[idx] {
                                self.mask[idx] = cov;
                            }
                        }
                    }
                }
            }
        };
        if let [dot] = points {
            segment(*dot, *dot);
        } else {
            for pair in points.windows(2) {
                segment(pair[0], pair[1]);
            }
        }
        let pixels = self.image.as_mut();
        for idx in self.touched.drain(..) {
            let a = (f32::from(self.mask[idx]) * alpha).round() as u32;
            self.mask[idx] = 0;
            let base = idx * 4;
            for c in 0..3 {
                let dst = pixels[base + c] as u32;
                pixels[base + c] = ((color[c] as u32 * a + dst * (255 - a) + 127) / 255) as u8;
            }
        }
    }

    /// Fills the closed ring `ring` by the even-odd rule, a row of pixels at
    /// a time.
    fn fill_ring(&mut self, ring: &[[f32; 2]], color: [u8; 3], alpha: f32) {
        let (width, height) = (self.image.width(), self.image.height());
        if ring.len() < 3 || width == 0 || height == 0 {
            return;
        }
        let top = ring
            .iter()
            .map(|p| p[1])
            .fold(f32::MAX, f32::min)
            .floor()
            .max(0.) as u32;
        let bottom = (ring
            .iter()
            .map(|p| p[1])
            .fold(f32::MIN, f32::max)
            .ceil()
            .max(0.) as u32)
            .min(height);
        let a = (alpha * 255.).round() as u32;
        let pixels = self.image.as_mut();
        for y in top..bottom {
            let py = y as f32 + 0.5;
            let mut crossings: Vec<f32> = ring
                .iter()
                .zip(ring.iter().cycle().skip(1))
                .filter(|(p, q)| (p[1] > py) != (q[1] > py))
                .map(|(p, q)| p[0] + (py - p[1]) * (q[0] - p[0]) / (q[1] - p[1]))
                .collect();
            crossings.sort_by(f32::total_cmp);
            for span in crossings.chunks_exact(2) {
                let from = span[0].max(0.).round() as u32;
                let to = (span[1].max(0.).round() as u32).min(width);
                for x in from..to {
                    let base = (y as usize * width as usize + x as usize) * 4;
                    for c in 0..3 {
                        let dst = pixels[base + c] as u32;
                        pixels[base + c] =
                            ((color[c] as u32 * a + dst * (255 - a) + 127) / 255) as u8;
                    }
                }
            }
        }
    }

    fn into_png(self) -> Vec<u8> {
        let mut png = Vec::new();
        self.image
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .expect("encoding RGBA image to in-memory PNG");
        png
    }
}

fn dist_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0)
    };
    let (nx, ny) = (a[0] + t * dx - p[0], a[1] + t * dy - p[1]);
    (nx * nx + ny * ny).sqrt()
}

// ---- A PDF note's marks ------------------------------------------------

/// Which record a mark on a PDF page is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Record {
    Stroke(StrokeId),
    Shape(ShapeId),
    Line(ConnectionId),
    Note(BoxId),
}

/// What kind of annotation a mark becomes.
#[derive(Clone, PartialEq, Debug)]
pub enum ArtKind {
    /// A stroke, along its points.
    Ink(Vec<[f32; 2]>),
    Shape(ShapeKind),
    Line,
    /// A text box: its lines from the top, its text's size, and its
    /// top-left corner.
    Note {
        lines: Vec<String>,
        size: f32,
        at: [f32; 2],
    },
}

/// One thing a mark paints, in canvas units.
#[derive(Clone, PartialEq, Debug)]
pub enum ArtPaint {
    Line {
        points: Vec<[f32; 2]>,
        width: f32,
        color: [u8; 3],
    },
    Fill {
        ring: Vec<[f32; 2]>,
        color: [u8; 3],
    },
}

/// One stroke, shape, line, or text box of a PDF note, as its appearance
/// in the file paints it, in the light palette, since a page is paper.
#[derive(Clone, PartialEq, Debug)]
pub struct MarkArt {
    pub record: Record,
    pub seq: u64,
    pub kind: ArtKind,
    pub paints: Vec<ArtPaint>,
    pub color: [u8; 3],
    /// In percent.
    pub opacity: u8,
}

fn paints_of(art: Vec<Art>) -> Vec<ArtPaint> {
    art.into_iter()
        .flat_map(|art| match art {
            // A speed-varied pen goes into the file one segment at a time,
            // each at the width its two points have between them, as the
            // page draws it. Only an opaque one: a see-through pen's round
            // ends would overlap darker at every joint.
            Art::Line {
                points,
                width,
                pace,
                color,
                opacity,
            } if pace.len() == points.len() && points.len() > 1 && opacity >= 100 => points
                .windows(2)
                .zip(pace.windows(2))
                .map(|(ends, paces)| ArtPaint::Line {
                    points: ends.to_vec(),
                    width: width * (paces[0] + paces[1]) / 2.,
                    color: ink_rgb(color),
                })
                .collect::<Vec<_>>(),
            Art::Line {
                points,
                width,
                color,
                ..
            } => vec![ArtPaint::Line {
                points,
                width,
                color: ink_rgb(color),
            }],
            Art::Fill { ring, color, .. } => vec![ArtPaint::Fill {
                ring,
                color: ink_rgb(color),
            }],
        })
        .collect()
}

/// The size a text box's text takes in a PDF note's file, in canvas units:
/// a paragraph's.
pub const NOTE_TEXT: f32 = 16.;

/// Every mark of a PDF note's `document`, placed as the editor places them,
/// in paint order.
pub fn pdf_art(document: &Document, text_system: &WindowTextSystem) -> Vec<MarkArt> {
    let frame = place_document(document, text_system);
    let mut out = vec![];
    for stroke in document.strokes() {
        let Some(origin) = ink::origin_of(&frame, stroke.anchor()) else {
            continue;
        };
        let art = stroke_art(stroke, origin.at);
        // The stroke's own points, which a highlighter's art smooths only
        // for how it looks.
        let [ox, oy] = origin.at.coords();
        let points = stroke
            .points()
            .iter()
            .map(|[x, y]| [x + ox, y + oy])
            .collect();
        out.push(MarkArt {
            record: Record::Stroke(stroke.id()),
            seq: stroke.seq(),
            kind: ArtKind::Ink(points),
            paints: paints_of(vec![art]),
            color: ink_rgb(stroke.color()),
            opacity: stroke.opacity(),
        });
    }
    for shape in document.shapes() {
        let Some(placed) = placed_shape(&frame, shape) else {
            continue;
        };
        out.push(MarkArt {
            record: Record::Shape(shape.id()),
            seq: shape.seq(),
            kind: ArtKind::Shape(shape.kind()),
            paints: paints_of(shape_art(shape, &placed)),
            color: ink_rgb(shape.look().stroke),
            opacity: shape.look().opacity,
        });
    }
    let ids: Vec<ConnectionId> = document.connections().map(|line| line.id()).collect();
    let seqs: Vec<u64> = document.connections().map(|line| line.seq()).collect();
    for line in connect::export_lines(&frame, document) {
        let Some(at) = seqs.iter().position(|seq| *seq == line.seq) else {
            continue;
        };
        let (color, opacity) = (ink_rgb(line.color), line.opacity);
        out.push(MarkArt {
            record: Record::Line(ids[at]),
            seq: line.seq,
            kind: ArtKind::Line,
            paints: paints_of(line_art(line)),
            color,
            opacity,
        });
    }
    for textbox in document.boxes() {
        let Some(blocks) = document.box_blocks(textbox.id()) else {
            continue;
        };
        // About half an em a character, as Helvetica sets plain text.
        let per_line = ((textbox.width() / (NOTE_TEXT * 0.5)).floor() as usize).max(8);
        let mut lines = vec![];
        for ix in blocks {
            let Some(block) = document.get(ix) else {
                continue;
            };
            for paragraph in block.text().split('\n') {
                lines.extend(wrap(paragraph, per_line));
            }
        }
        out.push(MarkArt {
            record: Record::Note(textbox.id()),
            seq: textbox.seq(),
            kind: ArtKind::Note {
                lines,
                size: NOTE_TEXT,
                at: textbox.origin(),
            },
            paints: vec![],
            color: ink_rgb(InkColor::Ink),
            opacity: 100,
        });
    }
    out.sort_by_key(|mark| mark.seq);
    out
}

/// A paragraph broken at spaces into lines of at most `width` characters,
/// a longer word on a line of its own.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut line = String::new();
    for word in text.split(' ') {
        let fits = line.chars().count() + 1 + word.chars().count() <= width;
        if !line.is_empty() && !fits {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::sync::{Arc, OnceLock};

    use flumen_model::{
        Block, BlockKind, BoxId, Image, ImageFit, InkAnchor, InkWidth, Marker, Marks, OrderKey,
        PixelSize, SpaceId, StrokeId, TextBox,
    };
    use gpui::TextSystem;

    use super::*;
    use crate::editor::layout::{BlockLayout, BlockStyle, Row};

    #[test]
    fn a_speed_varied_pen_goes_to_a_pdf_at_each_segments_width() {
        let line = |opacity| Art::Line {
            points: vec![[0., 0.], [10., 0.], [20., 0.]],
            width: 4.,
            pace: vec![1.2, 0.8, 0.6],
            color: InkColor::Ink,
            opacity,
        };
        let widths = |paints: Vec<ArtPaint>| -> Vec<f32> {
            paints
                .iter()
                .map(|paint| match paint {
                    ArtPaint::Line { width, .. } => (width * 100.).round() / 100.,
                    ArtPaint::Fill { .. } => 0.,
                })
                .collect()
        };
        assert_eq!(widths(paints_of(vec![line(100)])), [4., 2.8]);
        assert_eq!(
            widths(paints_of(vec![line(60)])),
            [4.],
            "a see-through pen stays one line, so no joint shows darker"
        );
    }

    fn test_text_system() -> WindowTextSystem {
        static TEXT_SYSTEM: OnceLock<Arc<TextSystem>> = OnceLock::new();
        let text_system = TEXT_SYSTEM
            .get_or_init(|| {
                let platform = gpui_platform::current_platform(false);
                Arc::new(TextSystem::new(platform.text_system()))
            })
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

    fn text_block(n: u8, textbox: Option<BoxId>, text: &str) -> Block {
        Block::from_stored(
            block_id(n),
            space_id(),
            textbox,
            OrderKey::from_bytes(vec![0x80 + n]).unwrap(),
            BlockKind::Paragraph,
            text.into(),
            Marks::from_spans(text, &[]).unwrap(),
            None,
        )
        .unwrap()
    }

    fn make_stroke(
        n: u8,
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        seq: u64,
        points: Vec<[f32; 2]>,
    ) -> Stroke {
        Stroke::from_stored(stroke_id(n), space_id(), anchor, width, color, seq, points).unwrap()
    }

    fn decode_png(bytes: &[u8]) -> RgbaImage {
        ::image::load_from_memory_with_format(bytes, ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    fn card_block(n: u8, textbox: BoxId, text: &str) -> Block {
        Block::from_stored(
            block_id(n),
            space_id(),
            Some(textbox),
            OrderKey::from_bytes(vec![0x80 + n]).unwrap(),
            BlockKind::Card,
            text.into(),
            Marks::from_spans(text, &[]).unwrap(),
            None,
        )
        .unwrap()
    }

    fn on_line(n: u8, block: u8) -> Stroke {
        make_stroke(
            n,
            InkAnchor::Text {
                block: block_id(block),
                at: 0,
            },
            InkWidth::Medium,
            InkColor::Red,
            n as u64,
            vec![[0., 0.], [20., 0.]],
        )
    }

    /// A box at (40, 30) holding `blocks`, with `strokes`.
    fn boxed(blocks: Vec<Block>, strokes: Vec<Stroke>) -> Document {
        let textbox = TextBox::from_stored(box_id(1), space_id(), [40., 30.], 300., 0).unwrap();
        Document::canvas(space_id(), None, vec![textbox], blocks, strokes).unwrap()
    }

    #[test]
    fn an_empty_line_after_a_card_adds_no_height_unless_it_holds_text_or_ink() {
        let text_system = test_text_system();
        let card = || card_block(1, box_id(1), "fine\nanswer");
        let line = |text: &str| text_block(2, Some(box_id(1)), text);
        let placed = |doc: &Document| {
            let frame = place_document(doc, &text_system);
            let column = frame.boxes()[0].clone();
            (
                f32::from(column.bounds.size.height),
                column.lone_card,
                frame.card_frames(0),
            )
        };
        let (alone, lone, frames) = placed(&boxed(vec![card()], vec![]));
        assert!(lone);
        assert_eq!(frames.len(), 1);
        assert_eq!(
            f32::from(frames[0].size.height),
            alone,
            "the box is the card"
        );

        let empty = boxed(vec![card(), line("")], vec![]);
        assert_eq!(
            placed(&empty),
            (alone, true, frames.clone()),
            "an empty line after the card adds no height, and the box is still the card"
        );
        assert_eq!(empty.iter().count(), 2, "the line is still in the note");

        let (written, lone, _) = placed(&boxed(vec![card(), line("more")], vec![]));
        assert!(
            !lone && written >= alone + 8. + 26.,
            "a line with text counts ({written})"
        );
        let (inked, lone, _) = placed(&boxed(vec![card(), line("")], vec![on_line(5, 2)]));
        assert!(
            !lone && inked >= alone + 8. + 26.,
            "so does an empty line with ink on it ({inked})"
        );
    }

    #[test]
    fn a_spare_line_is_never_one_with_text_the_selection_or_ink() {
        let doc = boxed(
            vec![
                card_block(1, box_id(1), "fine\nanswer"),
                text_block(2, Some(box_id(1)), ""),
                text_block(3, Some(box_id(1)), "text"),
                text_block(4, Some(box_id(1)), ""),
                text_block(5, Some(box_id(1)), ""),
            ],
            vec![on_line(9, 4)],
        );
        let spare = |held: Option<[u8; 2]>| {
            super::super::canvas::spare_lines(&doc, held.map(|held| held.map(block_id)))
        };
        assert_eq!(
            spare(None),
            [false, true, false, false, true],
            "only the empty lines without ink, never the card or the line with text"
        );
        assert_eq!(
            spare(Some([5, 5])),
            [false, true, false, false, false],
            "the caret's line is not spare"
        );
        assert_eq!(
            spare(Some([2, 5])),
            [false, false, false, false, false],
            "nor is the line the selection is anchored on"
        );
    }

    #[test]
    fn rasterizer_paints_coloured_centre_white_outside_and_round_caps_and_joins() {
        let mut raster = Raster::new(80, 50);
        let red = ink_rgb(InkColor::Red);
        // Horizontal Bold stroke (6 page units -> radius 6 px at 2x) from (20, 20) to (50, 20),
        // then down to (50, 38) to form a 90-degree corner at (50, 20).
        raster.draw_stroke(&[[20.0, 20.0], [50.0, 20.0], [50.0, 38.0]], 6.0, red, 1.0);
        let img = decode_png(&raster.into_png());
        let expected_red = [red[0], red[1], red[2], 255];
        let white = [255, 255, 255, 255];

        // Centre of the horizontal segment is solid red.
        assert_eq!(img.get_pixel(35, 20).0, expected_red, "centre coloured");
        // Far outside the stroke is white.
        assert_eq!(img.get_pixel(5, 5).0, white, "outside white");
        assert_eq!(img.get_pixel(35, 10).0, white, "above stroke white");

        // Left cap at (20, 20), radius 6:
        // Inside the cap along the centerline at (15.5, 20.5) -> distance sqrt(4.5^2 + 0.5^2) = 4.53 < 5.5 -> red.
        assert_eq!(img.get_pixel(15, 20).0, expected_red, "inside round cap");
        // Corner of the cap's 6x6 bounding square at (14.5, 14.5) -> distance sqrt(5.5^2 + 5.5^2) = 7.78 > 6.5 -> white.
        assert_eq!(
            img.get_pixel(14, 14).0,
            white,
            "square corner of cap is white (round cap)"
        );

        // Join at (50, 20), radius 6:
        // Along the outer 45-degree diagonal at (53.5, 16.5) -> distance sqrt(3.5^2 + 3.5^2) = 4.95 < 5.5 -> red.
        assert_eq!(img.get_pixel(53, 16).0, expected_red, "inside round join");
        // Outer square corner of the join at (55.5, 14.5) -> distance sqrt(5.5^2 + 5.5^2) = 7.78 > 6.5 -> white.
        assert_eq!(
            img.get_pixel(55, 14).0,
            white,
            "miter corner of join is white (round join)"
        );

        // Anti-aliased edge on the curved cap at (14, 18): centre (14.5, 18.5) is at distance
        // sqrt(5.5^2 + 1.5^2) = 5.70 from (20, 20), strictly inside the (5.5, 6.5) AA band.
        let edge = img.get_pixel(14, 18).0;
        assert!(
            edge[0] > expected_red[0]
                && edge[0] < 255
                && edge[1] > expected_red[1]
                && edge[1] < 255,
            "edge pixel is anti-aliased between red and white: {edge:?}"
        );
    }

    #[test]
    fn an_empty_space_or_a_canvas_without_ink_gives_no_drawings() {
        let text_system = test_text_system();

        // Pages with blocks and no strokes.
        let pages_doc =
            Document::pages(space_id(), vec![text_block(1, None, "hello world")], vec![]).unwrap();
        let pages_frame = place_document(&pages_doc, &text_system);
        assert!(drawings_in_frame(&pages_doc, &pages_frame, |_| None).is_empty());

        // Empty canvas.
        let empty_canvas = Document::canvas(space_id(), None, vec![], vec![], vec![]).unwrap();
        let empty_frame = place_document(&empty_canvas, &text_system);
        assert!(drawings_in_frame(&empty_canvas, &empty_frame, |_| None).is_empty());

        // Canvas with a text box and an image box, but no ink.
        let tb1 = TextBox::from_stored(box_id(1), space_id(), [10.0, 20.0], 200.0, 0).unwrap();
        let tb2 = TextBox::from_stored(box_id(2), space_id(), [300.0, 20.0], 100.0, 1).unwrap();
        let img_block = Block::from_stored(
            block_id(2),
            space_id(),
            Some(box_id(2)),
            OrderKey::from_bytes(vec![0x82]).unwrap(),
            BlockKind::Image {
                image: Image {
                    hash: ImageHash::from_bytes([7; 32]),
                    size: PixelSize {
                        width: NonZeroU32::new(100).unwrap(),
                        height: NonZeroU32::new(80).unwrap(),
                    },
                },
                fit: ImageFit::Box,
            },
            String::new(),
            Marks::default(),
            None,
        )
        .unwrap();
        let canvas_no_ink = Document::canvas(
            space_id(),
            None,
            vec![tb1, tb2],
            vec![text_block(1, Some(box_id(1)), "note"), img_block],
            vec![],
        )
        .unwrap();
        let frame_no_ink = place_document(&canvas_no_ink, &text_system);
        assert!(drawings_in_frame(&canvas_no_ink, &frame_no_ink, |_| None).is_empty());
    }

    #[test]
    fn pages_groups_strokes_by_block_in_document_order_and_crops_with_pad_at_2x() {
        let b1 = text_block(1, None, "first block with two characters");
        let b2 = text_block(2, None, "middle block without ink");
        let b3 = text_block(3, None, "third block with margin ink");

        // Block 1 has two strokes anchored at byte 0 and byte 10; block 3 has one margin stroke.
        let s1 = make_stroke(
            1,
            InkAnchor::Text {
                block: block_id(1),
                at: 0,
            },
            InkWidth::Medium,
            InkColor::Ink,
            0,
            vec![[0.0, 0.0], [10.0, 0.0]],
        );
        let s2 = make_stroke(
            2,
            InkAnchor::Text {
                block: block_id(1),
                at: 10,
            },
            InkWidth::Medium,
            InkColor::Blue,
            1,
            vec![[0.0, 4.0], [10.0, 4.0]],
        );
        let s3 = make_stroke(
            3,
            InkAnchor::Margin {
                block: block_id(3),
                at: 0,
            },
            InkWidth::Bold,
            InkColor::Green,
            2,
            vec![[-20.0, 0.0], [-10.0, 0.0]],
        );

        let doc = Document::pages(space_id(), vec![b1, b2, b3], vec![s1, s2, s3]).unwrap();
        let text_system = test_text_system();
        let frame = place_document(&doc, &text_system);
        let rendered = drawings_in_frame(&doc, &frame, |_| None);

        assert_eq!(rendered.len(), 2, "one PNG per block that has ink");
        assert_eq!(rendered[0].after, Some(block_id(1)));
        assert_eq!(rendered[1].after, Some(block_id(3)));

        // Verify block 3's single stroke crop size:
        // Stroke points span 10 units wide by 0 tall, Bold width = 6 (radius 3) -> reach is 16 x 6 units.
        // Plus PAD (8 units on each side) -> 32 x 22 units -> 64 x 44 px at 2x.
        let img3 = decode_png(&rendered[1].png);
        assert_eq!(img3.dimensions(), (64, 44));
        let green = ink_rgb(InkColor::Green);
        assert_eq!(
            img3.get_pixel(32, 22).0,
            [green[0], green[1], green[2], 255],
            "centre of block 3's stroke is green"
        );
        assert_eq!(
            img3.get_pixel(2, 2).0,
            [255, 255, 255, 255],
            "padding around the cropped stroke is white"
        );

        // Verify block 1's two strokes resolved at different x positions from real text shaping:
        // Because s2 is anchored at byte 10 ("first bloc"), the combined drawing is wider than a
        // single 10-unit stroke (which would be (10 + 3 + 16) * 2 = 58 px).
        let img1 = decode_png(&rendered[0].png);
        assert!(
            img1.width() > 140,
            "stroke at byte 10 sits to the right of stroke at byte 0: width={}",
            img1.width()
        );
        let ink = ink_rgb(InkColor::Ink);
        let blue = ink_rgb(InkColor::Blue);
        // Left stroke (at byte 0, y=0) starts at pad+radius = (8 + 1.5)*2 = 19 px from left, y = 19 px.
        assert_eq!(img1.get_pixel(25, 19).0, [ink[0], ink[1], ink[2], 255]);
        // Right stroke (at byte 10, y=4 -> 8 px lower = y 27) sits near the right side of the cropped image.
        let right_x = img1.width() - 25;
        assert_eq!(
            img1.get_pixel(right_x, 27).0,
            [blue[0], blue[1], blue[2], 255]
        );
    }

    #[test]
    fn canvas_draws_images_under_ink_and_returns_one_drawing_at_end() {
        let tb_img = TextBox::from_stored(box_id(1), space_id(), [20.0, 20.0], 40.0, 0).unwrap();
        let hash = ImageHash::from_bytes([0x42; 32]);
        let img_block = Block::from_stored(
            block_id(1),
            space_id(),
            Some(box_id(1)),
            OrderKey::from_bytes(vec![0x81]).unwrap(),
            BlockKind::Image {
                image: Image {
                    hash,
                    size: PixelSize {
                        width: NonZeroU32::new(40).unwrap(),
                        height: NonZeroU32::new(20).unwrap(),
                    },
                },
                fit: ImageFit::Box,
            },
            String::new(),
            Marks::default(),
            None,
        )
        .unwrap();

        // A red stroke crossing horizontally across the middle of the 40x20 image at (20, 20)..(60, 40).
        let stroke = make_stroke(
            1,
            InkAnchor::Canvas {
                origin: [10.0, 30.0],
            },
            InkWidth::Bold,
            InkColor::Red,
            0,
            vec![[0.0, 0.0], [60.0, 0.0]],
        );

        let doc = Document::canvas(
            space_id(),
            None,
            vec![tb_img],
            vec![img_block],
            vec![stroke],
        )
        .unwrap();
        let text_system = test_text_system();
        let frame = place_document(&doc, &text_system);

        // Provide a solid yellow PNG for the canvas image.
        let yellow = [240u8, 200, 20, 255];
        let mut raw_png = Vec::new();
        RgbaImage::from_pixel(40, 20, Rgba(yellow))
            .write_to(&mut Cursor::new(&mut raw_png), ImageFormat::Png)
            .unwrap();

        let rendered = drawings_in_frame(&doc, &frame, |asked| {
            (asked == hash).then(|| raw_png.clone())
        });
        assert_eq!(rendered.len(), 1);
        assert_eq!(rendered[0].after, None);

        // Content bounds:
        // Stroke reach: x in [10 - 3, 70 + 3] = [7, 73], y in [30 - 3, 30 + 3] = [27, 33].
        // Image bounds: x in [20, 60], y in [20, 40].
        // Union: x in [7, 73], y in [20, 40].
        // With PAD = 8: left = -1, top = 12, right = 81, bottom = 48 -> 82 x 36 units -> 164 x 72 px.
        let out = decode_png(&rendered[0].png);
        assert_eq!(out.dimensions(), (164, 72));

        let red = ink_rgb(InkColor::Red);
        // At page point (40, 30) -> pixel ((40 - -1)*2, (30 - 12)*2) = (82, 36):
        // The stroke crosses over the image, so the pixel is red (ink over image).
        assert_eq!(
            out.get_pixel(82, 36).0,
            [red[0], red[1], red[2], 255],
            "ink paints over the canvas image"
        );
        // At page point (40, 23) -> pixel ((40 - -1)*2, (23 - 12)*2) = (82, 22):
        // Inside the image (y in 20..40) and above the stroke (y in 27..33), so the image's yellow shows.
        assert_eq!(
            out.get_pixel(82, 22).0,
            yellow,
            "the canvas image shows under the ink"
        );
        // At page point (2, 15) -> pixel (6, 6): outside both image and stroke -> white.
        assert_eq!(
            out.get_pixel(6, 6).0,
            [255, 255, 255, 255],
            "background outside image and ink is white"
        );
    }

    #[test]
    fn canvas_ink_on_box_text_resolves_through_the_box_placement() {
        let tb = TextBox::from_stored(box_id(1), space_id(), [40.0, 30.0], 300.0, 0).unwrap();
        let block = text_block(1, Some(box_id(1)), "abc def");
        let stroke = make_stroke(
            2,
            InkAnchor::Text {
                block: block_id(1),
                at: 4,
            },
            InkWidth::Bold,
            InkColor::Red,
            0,
            vec![[0.0, 0.0], [20.0, 0.0]],
        );
        let doc = Document::canvas(space_id(), None, vec![tb], vec![block], vec![stroke]).unwrap();
        let text_system = test_text_system();
        let frame = place_document(&doc, &text_system);

        let origin = ink::origin_of(
            &frame,
            InkAnchor::Text {
                block: block_id(1),
                at: 4,
            },
        )
        .unwrap();
        assert!(matches!(origin.on, InkOn::Box(0)));
        assert!(
            origin.at.coords()[0] > 40.0,
            "the anchor sits after the box's left edge"
        );
        assert_eq!(
            origin.at.coords()[1],
            30.0,
            "the anchor sits at the box's top"
        );

        let rendered = drawings_in_frame(&doc, &frame, |_| None);
        assert_eq!(rendered.len(), 1);
        assert_eq!(rendered[0].after, None);
        // Stroke 20 units long, Bold reach 3, PAD 8: 42 x 22 units, 84 x 44 px at 2x.
        let out = decode_png(&rendered[0].png);
        assert_eq!(out.dimensions(), (84, 44));
        let red = ink_rgb(InkColor::Red);
        // Page point origin + (10, 0) lands on pixel ((10 + 11) * 2, (0 + 11) * 2).
        assert_eq!(out.get_pixel(42, 22).0, [red[0], red[1], red[2], 255]);
    }

    #[test]
    fn a_shape_and_an_arrow_show_in_the_canvas_drawing() {
        use flumen_model::{Connection, End, EndAt, Fill, Head, InkAnchor, LineStyle, Look, Rough};
        let solid = Look {
            stroke: InkColor::Custom([200, 0, 0]),
            fill: Fill::Solid,
            fill_color: InkColor::Custom([0, 0, 200]),
            rough: Rough::None,
            ..Look::default()
        };
        let shape = Shape::from_stored(
            flumen_model::ShapeId::from_bytes(&[9; 16]).unwrap(),
            space_id(),
            flumen_model::ShapeKind::Rectangle,
            InkAnchor::Canvas { origin: [10., 10.] },
            [0., 0.],
            [100., 60.],
            0.,
            solid,
            0,
            None,
        )
        .unwrap();
        let end = |x: f32, head| End {
            at: EndAt::Free { at: [x, 120.] },
            head,
        };
        let arrow = Connection::from_stored(
            flumen_model::ConnectionId::from_bytes(&[8; 16]).unwrap(),
            space_id(),
            end(10., Head::None),
            end(110., Head::Arrow),
            flumen_model::Tint::Text,
            "",
            LineStyle::Straight,
            1,
        )
        .unwrap()
        .styled(
            Look {
                stroke: InkColor::Custom([0, 150, 0]),
                rough: Rough::None,
                ..Look::default()
            },
            InkAnchor::Canvas { origin: [0., 0.] },
            None,
        );
        let document = Document::canvas(space_id(), None, vec![], vec![], vec![])
            .unwrap()
            .with_shapes(vec![shape])
            .with_connections(vec![arrow]);
        let frame = place_canvas_without_boxes();
        let drawing = canvas_drawing(&document, &frame, |_| None).expect("the shapes draw");
        let img = decode_png(&drawing.png);
        let count = |want: [u8; 3]| {
            img.pixels()
                .filter(|p| p.0[0] == want[0] && p.0[1] == want[1] && p.0[2] == want[2])
                .count()
        };
        assert!(count([0, 0, 200]) > 1000, "the solid fill paints");
        assert!(count([200, 0, 0]) > 100, "the outline paints over it");
        assert!(count([0, 150, 0]) > 100, "the arrow paints");
    }

    #[test]
    fn huge_canvas_drawing_scales_down_to_max_side() {
        let stroke = make_stroke(
            1,
            InkAnchor::Canvas { origin: [0.0, 0.0] },
            InkWidth::Bold,
            InkColor::Ink,
            0,
            vec![[0.0, 0.0], [10_000.0, 5_000.0]],
        );
        let doc = Document::canvas(space_id(), None, vec![], vec![], vec![stroke]).unwrap();
        let frame = place_canvas_without_boxes();
        let rendered = drawings_in_frame(&doc, &frame, |_| None);
        assert_eq!(rendered.len(), 1);
        let out = decode_png(&rendered[0].png);
        assert_eq!(out.width(), MAX_SIDE);
        assert!(out.height() > 4000 && out.height() < 4200);
    }

    fn place_canvas_without_boxes() -> Frame {
        let _ = Marker::None;
        let _ = BlockLayout::from_rows(
            vec![Row {
                line: 0,
                bytes: 0..0,
                stops: vec![(0, px(0.))],
            }],
            BlockStyle::of(BlockKind::Paragraph),
        );
        surface::place_canvas(vec![], vec![])
    }
}
