//! A PDF note's marks between Flumen and its file: where each page sits in
//! the canvas units the editor draws in, what each mark becomes as a PDF
//! annotation, and the payload in that annotation that opens it again as
//! editable ink, a shape, a line, or a note.
//!
//! The pages stack top to bottom in canvas units, `PX_PER_PT` to a point,
//! with `GAP` between them, each centred on the widest. A page never
//! reflows, so a mark keeps its place on its page.

use flumen_model::{
    Block, BlockId, BlockKind, BoxId, BoxSide, Connection, ConnectionId, Dash, Document, End,
    EndAt, Fill, GroupId, Head, InkAnchor, InkColor, InkWidth, LineStyle, Look, Marks, Markup,
    MarkupKind, OrderKey, PenKind, Rough, Shape, ShapeId, ShapeKind, SpaceId, Stroke, StrokeId,
    StrokeLook, TextBox, Tint,
};

use super::annots::{Annot, Kind, Paint};
use super::engine::PageSize;
use super::view::PX_PER_PT;
use crate::editor::{ArtKind, ArtPaint, MarkArt, Record};

/// Between two pages, in canvas units.
pub const GAP: f32 = 16.;
/// What a payload starts with, so a later Flumen can tell its format.
const VERSION: &str = "focus1";

/// Where each page sits in canvas units.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Pages {
    /// Each page's top-left corner and its size, in canvas units.
    rects: Vec<([f32; 2], [f32; 2])>,
}

impl Pages {
    pub fn new(sizes: &[PageSize]) -> Pages {
        let widest = sizes.iter().map(|p| p.width).fold(1., f32::max) * PX_PER_PT;
        let mut y = 0.;
        let rects = sizes
            .iter()
            .map(|page| {
                let size = [page.width * PX_PER_PT, page.height * PX_PER_PT];
                let at = [(widest - size[0]) / 2., y];
                y += size[1] + GAP;
                (at, size)
            })
            .collect();
        Pages { rects }
    }

    pub fn len(&self) -> usize {
        self.rects.len()
    }

    /// Page `ix`'s top-left corner and size, in canvas units.
    pub fn rect(&self, ix: usize) -> Option<([f32; 2], [f32; 2])> {
        self.rects.get(ix).copied()
    }

    /// The whole stack's width and height.
    pub fn extent(&self) -> [f32; 2] {
        let width = self
            .rects
            .iter()
            .map(|(at, s)| at[0] * 2. + s[0])
            .fold(0., f32::max);
        let height = self.rects.last().map_or(0., |(at, s)| at[1] + s[1]);
        [width, height]
    }

    /// The page a canvas place is on or nearest, by its height.
    pub fn page_at(&self, [_, y]: [f32; 2]) -> Option<usize> {
        if self.rects.is_empty() {
            return None;
        }
        let ix = self.rects.partition_point(|(at, _)| at[1] <= y);
        let ix = ix.saturating_sub(1);
        // In the gap below a page, the nearer page.
        let (at, size) = self.rects[ix];
        if y > at[1] + size[1] && ix + 1 < self.rects.len() {
            let next = self.rects[ix + 1].0[1];
            if next - y < y - (at[1] + size[1]) {
                return Some(ix + 1);
            }
        }
        Some(ix)
    }

    /// A canvas place in points on page `ix`, from its top-left corner.
    pub fn to_page(&self, ix: usize, [x, y]: [f32; 2]) -> [f32; 2] {
        let (at, _) = self.rects.get(ix).copied().unwrap_or_default();
        [(x - at[0]) / PX_PER_PT, (y - at[1]) / PX_PER_PT]
    }

    fn origin(&self, ix: usize) -> [f32; 2] {
        self.rects.get(ix).map_or([0., 0.], |(at, _)| *at)
    }
}

/// Every mark as the annotation it is written as: the drawn ones from
/// `art`, and the text markups.
pub fn annots(
    art: &[MarkArt],
    document: &Document,
    pages: &Pages,
    markups: &[Markup],
) -> Vec<Annot> {
    let mut out = vec![];
    for mark in art {
        let Some(page) = page_of(mark, pages) else {
            continue;
        };
        let to_page = |p: &[f32; 2]| pages.to_page(page, *p);
        let paints: Vec<Paint> = mark
            .paints
            .iter()
            .map(|paint| match paint {
                ArtPaint::Line {
                    points,
                    width,
                    color,
                } => Paint::Line {
                    points: points.iter().map(to_page).collect(),
                    width: width / PX_PER_PT,
                    color: *color,
                },
                ArtPaint::Fill { ring, color } => Paint::Fill {
                    ring: ring.iter().map(to_page).collect(),
                    color: *color,
                },
            })
            .collect();
        let (kind, contents) = match &mark.kind {
            ArtKind::Ink(points) => (
                Kind::Ink(points.iter().map(to_page).collect()),
                String::new(),
            ),
            ArtKind::Shape(ShapeKind::Rectangle | ShapeKind::Frame) => {
                (Kind::Square, String::new())
            }
            ArtKind::Shape(ShapeKind::Ellipse) => (Kind::Circle, String::new()),
            ArtKind::Shape(ShapeKind::Diamond) => (Kind::Polygon, String::new()),
            ArtKind::Line => (Kind::PolyLine, line_label(mark, document)),
            ArtKind::Note { lines, size, at } => (
                Kind::Note {
                    lines: lines.clone(),
                    size: size / PX_PER_PT,
                    at: to_page(at),
                },
                lines.join("\n"),
            ),
        };
        let Some(payload) = encode(mark.record, document, pages.origin(page)) else {
            continue;
        };
        out.push(Annot {
            page: page as u32,
            kind,
            color: mark.color,
            opacity: f32::from(mark.opacity) / 100.,
            paints,
            contents,
            payload,
            name: format!("focus-{}", record_id(mark.record)),
        });
    }
    for markup in markups {
        let rects = markup.rects().to_vec();
        let kind = match markup.kind() {
            MarkupKind::Highlight => Kind::Highlight(rects),
            MarkupKind::Underline => Kind::Underline(rects),
            MarkupKind::Strike => Kind::Strike(rects),
        };
        let opacity = match markup.kind() {
            MarkupKind::Highlight => 0.4,
            _ => 1.,
        };
        out.push(Annot {
            page: markup.page(),
            kind,
            color: markup.color(),
            opacity,
            paints: vec![],
            contents: markup.text().to_owned(),
            payload: encode_markup(markup),
            name: format!("focus-{}", hex(&markup.id().to_bytes())),
        });
    }
    out
}

fn line_label(mark: &MarkArt, document: &Document) -> String {
    match mark.record {
        Record::Line(id) => document
            .connection(id)
            .map(|line| line.label().to_owned())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The page a mark is on: the one under the middle of what it paints.
fn page_of(mark: &MarkArt, pages: &Pages) -> Option<usize> {
    let mut points: Vec<[f32; 2]> = vec![];
    for paint in &mark.paints {
        match paint {
            ArtPaint::Line { points: p, .. } => points.extend(p),
            ArtPaint::Fill { ring, .. } => points.extend(ring),
        }
    }
    if let ArtKind::Note { at, .. } = &mark.kind {
        points.push(*at);
    }
    let first = *points.first()?;
    let (mut lo, mut hi) = (first, first);
    for p in &points {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    let middle = match &mark.kind {
        ArtKind::Note { at, .. } => *at,
        _ => [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.],
    };
    pages.page_at(middle)
}

fn record_id(record: Record) -> String {
    match record {
        Record::Stroke(id) => hex(&id.to_bytes()),
        Record::Shape(id) => hex(&id.to_bytes()),
        Record::Line(id) => hex(&id.to_bytes()),
        Record::Note(id) => hex(&id.to_bytes()),
    }
}

// ---- Payloads ------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// Text that holds no tab or line break.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn pair([x, y]: [f32; 2]) -> String {
    format!("{x},{y}")
}

fn unpair(text: &str) -> Option<[f32; 2]> {
    let (x, y) = text.split_once(',')?;
    let p = [x.parse().ok()?, y.parse().ok()?];
    p.iter().all(|v: &f32| v.is_finite()).then_some(p)
}

fn group(group: Option<GroupId>) -> String {
    group.map_or("-".into(), |g| hex(&g.to_bytes()))
}

fn ungroup(text: &str) -> Option<Option<GroupId>> {
    if text == "-" {
        return Some(None);
    }
    Some(Some(GroupId::from_bytes(&unhex(text)?)?))
}

fn look(look: Look) -> String {
    format!(
        "{},{},{},{},{},{},{},{}",
        look.stroke.key(),
        look.fill.key(),
        look.fill_color.key(),
        look.width.key(),
        look.dash.key(),
        look.rough.key(),
        u8::from(look.round),
        look.opacity
    )
}

fn unlook(text: &str) -> Option<Look> {
    let f: Vec<&str> = text.split(',').collect();
    if f.len() != 8 {
        return None;
    }
    Some(Look {
        stroke: InkColor::from_key(f[0])?,
        fill: Fill::from_key(f[1])?,
        fill_color: InkColor::from_key(f[2])?,
        width: InkWidth::from_key(f[3])?,
        dash: Dash::from_key(f[4])?,
        rough: Rough::from_key(f[5])?,
        round: f[6] == "1",
        opacity: f[7].parse().ok()?,
        gradient: None,
    })
}

/// A canvas anchor's origin moved to be from the page's corner, or back.
fn shifted(anchor: InkAnchor, by: [f32; 2], sign: f32) -> Option<[f32; 2]> {
    match anchor {
        InkAnchor::Canvas { origin } => Some([origin[0] + sign * by[0], origin[1] + sign * by[1]]),
        _ => None,
    }
}

fn end(end: End) -> String {
    let at = match end.at {
        EndAt::Box { textbox, side } => format!("box:{}:{}", hex(&textbox.to_bytes()), side.key()),
        EndAt::Shape { shape, side } => format!("shape:{}:{}", hex(&shape.to_bytes()), side.key()),
        EndAt::Free { at } => format!("free:{}", pair(at)),
    };
    format!("{at}:{}", end.head.key())
}

fn unend(text: &str) -> Option<End> {
    let parts: Vec<&str> = text.split(':').collect();
    let (at, head) = match parts.as_slice() {
        ["box", id, side, head] => (
            EndAt::Box {
                textbox: BoxId::from_bytes(&unhex(id)?)?,
                side: BoxSide::from_key(side)?,
            },
            head,
        ),
        ["shape", id, side, head] => (
            EndAt::Shape {
                shape: ShapeId::from_bytes(&unhex(id)?)?,
                side: BoxSide::from_key(side)?,
            },
            head,
        ),
        ["free", at, head] => (EndAt::Free { at: unpair(at)? }, head),
        _ => return None,
    };
    Some(End {
        at,
        head: Head::from_key(head)?,
    })
}

/// The payload of one record, with its place from the corner of the page
/// whose top-left sits at `page` in canvas units.
pub fn encode(record: Record, document: &Document, page: [f32; 2]) -> Option<String> {
    let fields: Vec<String> = match record {
        Record::Stroke(id) => {
            let s = document.stroke(id)?;
            let look = s.look();
            vec![
                "stroke".into(),
                hex(&id.to_bytes()),
                s.width().key().into(),
                s.color().key(),
                look.pen.key().into(),
                look.opacity.to_string(),
                group(look.group),
                pair(shifted(s.anchor(), page, -1.)?),
                s.points()
                    .iter()
                    .map(|p| pair(*p))
                    .collect::<Vec<_>>()
                    .join(";"),
                look.pace
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(";"),
            ]
        }
        Record::Shape(id) => {
            let s = document.shape(id)?;
            vec![
                "shape".into(),
                hex(&id.to_bytes()),
                s.kind().key().into(),
                pair(shifted(s.anchor(), page, -1.)?),
                pair(s.at()),
                pair(s.size()),
                s.angle().to_string(),
                look(s.look()),
                group(s.group()),
            ]
        }
        Record::Line(id) => {
            let l = document.connection(id)?;
            let mut fields = vec![
                "line".into(),
                hex(&id.to_bytes()),
                end(l.from()),
                end(l.to()),
                l.tint().key().into(),
                escape(l.label()),
                l.line().key().into(),
                look(l.look()),
                pair(shifted(l.anchor(), page, -1.)?),
                group(l.group()),
            ];
            // A bend is a field more, which only a bent line writes, so the
            // payload of a line that runs as its style does stays as it was.
            fields.extend(l.bend().map(pair));
            fields
        }
        Record::Note(id) => {
            let b = document.textbox(id)?;
            let mut fields = vec![
                "note".into(),
                hex(&id.to_bytes()),
                pair([b.origin()[0] - page[0], b.origin()[1] - page[1]]),
                b.width().to_string(),
                b.border().map_or("-".into(), |t| t.key().to_owned()),
                group(b.group()),
            ];
            for ix in document.box_blocks(id)? {
                let block = document.get(ix)?;
                fields.push(format!(
                    "{}:{}:{}",
                    hex(&block.id().to_bytes()),
                    hex(block.order().as_bytes()),
                    escape(block.text())
                ));
            }
            fields
        }
    };
    Some(format!("{VERSION}\t{}", fields.join("\t")))
}

fn encode_markup(markup: &Markup) -> String {
    let rects: Vec<String> = markup
        .rects()
        .iter()
        .map(|r| format!("{},{},{},{}", r[0], r[1], r[2], r[3]))
        .collect();
    format!(
        "{VERSION}\tmarkup\t{}\t{}\t{}\t{}\t{}",
        hex(&markup.id().to_bytes()),
        markup.kind().key(),
        flumen_model::hex(markup.color()),
        rects.join(";"),
        escape(markup.text())
    )
}

/// What a payload is, `stroke`, `shape`, `line`, `note`, or `markup`, and
/// the id of the record it holds. `None` for one that isn't Flumen's.
pub fn payload_id(payload: &str) -> Option<(&str, [u8; 16])> {
    let mut f = payload.split('\t');
    if f.next()? != VERSION {
        return None;
    }
    let kind = f.next()?;
    let id: [u8; 16] = unhex(f.next()?)?.try_into().ok()?;
    Some((kind, id))
}

/// The records a file's payloads give back, for a note that holds none.
#[derive(Default)]
pub struct Decoded {
    pub strokes: Vec<Stroke>,
    pub shapes: Vec<Shape>,
    pub lines: Vec<Connection>,
    pub boxes: Vec<TextBox>,
    pub blocks: Vec<Block>,
    pub markups: Vec<Markup>,
}

impl Decoded {
    /// The document the drawn ones make. Lines whose ends are gone are left
    /// out, as loading leaves them out.
    pub fn document(&mut self, space: SpaceId) -> Option<Document> {
        let doc = Document::pdf(
            space,
            None,
            std::mem::take(&mut self.boxes),
            std::mem::take(&mut self.blocks),
            std::mem::take(&mut self.strokes),
        )
        .ok()?;
        Some(
            doc.with_shapes(std::mem::take(&mut self.shapes))
                .with_connections(std::mem::take(&mut self.lines)),
        )
    }
}

/// Reads each `(page, payload)` back into records of `space`, placed on
/// `pages` as they are now. One that doesn't parse is left out, and so is
/// one whose id an earlier one has: another viewer's copy and paste can
/// repeat an annotation, and one id makes one record.
pub fn decode(payloads: &[(u32, String)], space: SpaceId, pages: &Pages) -> Decoded {
    let mut out = Decoded::default();
    // Every id read so far, of any kind, as its bytes.
    let mut seen: std::collections::HashSet<[u8; 16]> = std::collections::HashSet::new();
    for (n, (page, payload)) in payloads.iter().enumerate() {
        let seq = n as u64 + 1;
        let page = *page as usize;
        if page >= pages.len() {
            continue;
        }
        let corner = pages.origin(page);
        let f: Vec<&str> = payload.split('\t').collect();
        if f.first() != Some(&VERSION) {
            continue;
        }
        let at = |text: &str| unpair(text).map(|[x, y]| [x + corner[0], y + corner[1]]);
        let _ = (|| -> Option<()> {
            match f.get(1).copied()? {
                "stroke" if f.len() == 11 => {
                    let points: Vec<[f32; 2]> =
                        f[9].split(';').map(unpair).collect::<Option<_>>()?;
                    let pace: Vec<f32> = match f[10] {
                        "" => vec![],
                        p => p
                            .split(';')
                            .map(|v| v.parse().ok())
                            .collect::<Option<_>>()?,
                    };
                    let stroke = Stroke::from_stored(
                        StrokeId::from_bytes(&unhex(f[2])?)?,
                        space,
                        InkAnchor::Canvas { origin: at(f[8])? },
                        InkWidth::from_key(f[3])?,
                        InkColor::from_key(f[4])?,
                        seq,
                        points,
                    )
                    .ok()?
                    .with_look(StrokeLook {
                        pen: PenKind::from_key(f[5])?,
                        opacity: f[6].parse().ok()?,
                        pace,
                        group: ungroup(f[7])?,
                    });
                    if seen.insert(stroke.id().to_bytes()) {
                        out.strokes.push(stroke);
                    }
                }
                "shape" if f.len() == 10 => {
                    let shape = Shape::from_stored(
                        ShapeId::from_bytes(&unhex(f[2])?)?,
                        space,
                        ShapeKind::from_key(f[3]).filter(|kind| !kind.is_frame())?,
                        InkAnchor::Canvas { origin: at(f[4])? },
                        unpair(f[5])?,
                        unpair(f[6])?,
                        f[7].parse().ok()?,
                        unlook(f[8])?,
                        seq,
                        ungroup(f[9])?,
                    )
                    .ok()?;
                    if seen.insert(shape.id().to_bytes()) {
                        out.shapes.push(shape);
                    }
                }
                "line" if f.len() == 11 || f.len() == 12 => {
                    let line = Connection::from_stored(
                        ConnectionId::from_bytes(&unhex(f[2])?)?,
                        space,
                        unend(f[3])?,
                        unend(f[4])?,
                        Tint::from_key(f[5])?,
                        &unescape(f[6]),
                        LineStyle::from_key(f[7])?,
                        seq,
                    )?
                    .styled(
                        unlook(f[8])?,
                        InkAnchor::Canvas { origin: at(f[9])? },
                        ungroup(f[10])?,
                    )
                    .with_bend(f.get(11).and_then(|bend| unpair(bend)));
                    if seen.insert(line.id().to_bytes()) {
                        out.lines.push(line);
                    }
                }
                "note" if f.len() >= 7 => {
                    let id = BoxId::from_bytes(&unhex(f[2])?)?;
                    let border = match f[5] {
                        "-" => None,
                        key => Some(Tint::from_key(key)?),
                    };
                    let textbox =
                        TextBox::from_stored(id, space, at(f[3])?, f[4].parse().ok()?, seq)
                            .ok()?
                            .with_border(border)
                            .with_group(ungroup(f[6])?);
                    let mut blocks = vec![];
                    for field in &f[7..] {
                        let mut parts = field.splitn(3, ':');
                        let block = BlockId::from_bytes(&unhex(parts.next()?)?)?;
                        let order = OrderKey::from_bytes(unhex(parts.next()?)?)?;
                        let text = unescape(parts.next()?).replace('\n', " ");
                        let marks = Marks::from_spans(&text, &[]).ok()?;
                        blocks.push(
                            Block::from_stored(
                                block,
                                space,
                                Some(id),
                                order,
                                BlockKind::Paragraph,
                                text,
                                marks,
                                None,
                            )
                            .ok()?,
                        );
                    }
                    let fresh = !seen.contains(&id.to_bytes())
                        && blocks.iter().all(|b| !seen.contains(&b.id().to_bytes()))
                        && blocks
                            .iter()
                            .map(|b| b.id().to_bytes())
                            .collect::<std::collections::HashSet<_>>()
                            .len()
                            == blocks.len();
                    if blocks.is_empty() || !fresh {
                        return None;
                    }
                    seen.insert(id.to_bytes());
                    seen.extend(blocks.iter().map(|b| b.id().to_bytes()));
                    out.boxes.push(textbox);
                    out.blocks.extend(blocks);
                }
                "markup" if f.len() == 7 => {
                    let rects: Vec<[f32; 4]> = f[5]
                        .split(';')
                        .map(|r| {
                            let v: Vec<f32> = r.split(',').filter_map(|v| v.parse().ok()).collect();
                            (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
                        })
                        .collect::<Option<_>>()?;
                    let markup = Markup::from_stored(
                        flumen_model::MarkupId::from_bytes(&unhex(f[2])?)?,
                        page as u32,
                        MarkupKind::from_key(f[3])?,
                        flumen_model::parse_hex(f[4])?,
                        rects,
                        unescape(f[6]),
                    )?;
                    if seen.insert(markup.id().to_bytes()) {
                        out.markups.push(markup);
                    }
                }
                _ => {}
            }
            Some(())
        })();
    }
    // In the order the note held them, which keeps each box's run whole.
    out.blocks.sort_by(|a, b| {
        a.order()
            .as_bytes()
            .cmp(b.order().as_bytes())
            .then_with(|| a.id().to_bytes().cmp(&b.id().to_bytes()))
    });
    out
}

#[cfg(test)]
mod tests {
    use flumen_model::{Fill, Head, LineStyle, Look};

    use super::*;

    fn id<K>(n: u8) -> flumen_model::Id<K> {
        let mut bytes = [n; 16];
        // A UUIDv7's version and variant.
        bytes[6] = 0x70 | (n & 0x0f);
        bytes[8] = 0x80 | (n & 0x3f);
        flumen_model::Id::from_bytes(&bytes).unwrap()
    }

    fn letter(n: usize) -> PageSize {
        let _ = n;
        PageSize {
            width: 612.,
            height: 792.,
        }
    }

    /// A note with one of each drawn mark, on pages two and three.
    fn marked(space: SpaceId, pages: &Pages) -> Document {
        let second = pages.rect(1).unwrap().0;
        let third = pages.rect(2).unwrap().0;
        let at = |page: [f32; 2], x: f32, y: f32| [page[0] + x, page[1] + y];
        let stroke = Stroke::from_stored(
            id(2),
            space,
            InkAnchor::Canvas {
                origin: at(second, 120., 300.),
            },
            InkWidth::Bold,
            InkColor::Red,
            1,
            vec![[0., 0.], [10., 5.], [30., -4.]],
        )
        .unwrap()
        .with_look(StrokeLook {
            pen: PenKind::Highlighter,
            opacity: 40,
            pace: vec![],
            group: None,
        });
        let look = Look {
            stroke: InkColor::Blue,
            fill: Fill::Hatch,
            fill_color: InkColor::Custom([0x12, 0x34, 0x56]),
            width: InkWidth::Fine,
            dash: Dash::Dashed,
            rough: Rough::Full,
            round: true,
            opacity: 70,
            gradient: None,
        };
        let shape = Shape::from_stored(
            id(3),
            space,
            ShapeKind::Ellipse,
            InkAnchor::Canvas {
                origin: at(second, 50., 500.),
            },
            [5., 6.],
            [80., 40.],
            0.3,
            look,
            2,
            None,
        )
        .unwrap();
        let line = Connection::from_stored(
            id(4),
            space,
            End {
                at: EndAt::Shape {
                    shape: id(3),
                    side: BoxSide::Left,
                },
                head: Head::None,
            },
            End {
                at: EndAt::Free { at: [300., 20.] },
                head: Head::Arrow,
            },
            Tint::Text,
            "a label",
            LineStyle::Curve,
            3,
        )
        .unwrap()
        .styled(
            Look {
                opacity: 55,
                ..look
            },
            InkAnchor::Canvas {
                origin: at(second, 10., 600.),
            },
            None,
        )
        .with_bend(Some([-12.5, 40.]));
        let textbox = TextBox::from_stored(id(5), space, at(third, 60., 100.), 240., 4).unwrap();
        let text = "Typed\tnote: a b\\c";
        let block = Block::from_stored(
            id(6),
            space,
            Some(id(5)),
            OrderKey::from_bytes(vec![0x80]).unwrap(),
            BlockKind::Paragraph,
            text.into(),
            Marks::from_spans(text, &[]).unwrap(),
            None,
        )
        .unwrap();
        Document::pdf(space, None, vec![textbox], vec![block], vec![stroke])
            .unwrap()
            .with_shapes(vec![shape])
            .with_connections(vec![line])
    }

    fn payloads(doc: &Document, pages: &Pages) -> Vec<(u32, String)> {
        let records = [
            (Record::Stroke(id(2)), 1),
            (Record::Shape(id(3)), 1),
            (Record::Line(id(4)), 1),
            (Record::Note(id(5)), 2),
        ];
        records
            .into_iter()
            .map(|(record, page)| {
                let corner = pages.rect(page).unwrap().0;
                (page as u32, encode(record, doc, corner).unwrap())
            })
            .collect()
    }

    #[test]
    fn every_drawn_mark_reads_back_as_it_was_drawn() {
        let space = id(1);
        let pages = Pages::new(&(0..3).map(letter).collect::<Vec<_>>());
        let doc = marked(space, &pages);
        let mut decoded = decode(&payloads(&doc, &pages), space, &pages);
        let back = decoded.document(space).expect("the marks make a document");

        let (a, b) = (doc.stroke(id(2)).unwrap(), back.stroke(id(2)).unwrap());
        assert_eq!(a.anchor(), b.anchor(), "the stroke keeps its place");
        assert_eq!(a.points(), b.points());
        assert_eq!(
            (a.width(), a.color()),
            (b.width(), b.color()),
            "its width and colour"
        );
        assert_eq!(
            (a.pen(), a.opacity()),
            (b.pen(), b.opacity()),
            "its pen and opacity"
        );

        let (a, b) = (doc.shape(id(3)).unwrap(), back.shape(id(3)).unwrap());
        assert_eq!(
            (a.kind(), a.anchor(), a.at(), a.size(), a.angle(), a.look()),
            (b.kind(), b.anchor(), b.at(), b.size(), b.angle(), b.look()),
            "the shape keeps its place, size, turn, colours, width, dash, look, and opacity"
        );

        let (a, b) = (
            doc.connection(id(4)).unwrap(),
            back.connection(id(4)).unwrap(),
        );
        assert_eq!(
            (a.from(), a.to(), a.label(), a.line(), a.look(), a.anchor()),
            (b.from(), b.to(), b.label(), b.line(), b.look(), b.anchor()),
            "the arrow stays attached to its shape, with its head, label, and look"
        );
        assert_eq!(b.bend(), Some([-12.5, 40.]), "the arrow keeps its bend");

        let (a, b) = (doc.textbox(id(5)).unwrap(), back.textbox(id(5)).unwrap());
        assert_eq!(
            (a.origin(), a.width()),
            (b.origin(), b.width()),
            "the note's place"
        );
        let text = |d: &Document| {
            let ix = d.box_blocks(id(5)).unwrap().start;
            d.get(ix).unwrap().text().to_owned()
        };
        assert_eq!(
            text(&back),
            text(&doc),
            "and its text, tabs and backslashes too"
        );
    }

    #[test]
    fn a_mark_stays_on_its_page_where_the_pages_sit_otherwise() {
        let space = id(1);
        let pages = Pages::new(&(0..3).map(letter).collect::<Vec<_>>());
        let doc = marked(space, &pages);
        let found = payloads(&doc, &pages);
        // The same file opened beside a wider first page: each page moves,
        // and its marks with it.
        let mut sizes: Vec<PageSize> = (0..3).map(letter).collect();
        sizes[0].width = 900.;
        let wider = Pages::new(&sizes);
        let mut decoded = decode(&found, space, &wider);
        let back = decoded.document(space).unwrap();
        let shift = |page: usize| {
            let (a, b) = (pages.rect(page).unwrap().0, wider.rect(page).unwrap().0);
            [b[0] - a[0], b[1] - a[1]]
        };
        let InkAnchor::Canvas { origin: was } = doc.stroke(id(2)).unwrap().anchor() else {
            panic!()
        };
        let InkAnchor::Canvas { origin: now } = back.stroke(id(2)).unwrap().anchor() else {
            panic!()
        };
        let d = shift(1);
        assert!(
            (now[0] - was[0] - d[0]).abs() < 1e-3 && (now[1] - was[1] - d[1]).abs() < 1e-3,
            "the stroke moved with page two: {was:?} to {now:?}"
        );
        assert_eq!(
            pages.to_page(1, was),
            wider.to_page(1, now),
            "and sits at the same place on it"
        );
    }

    #[test]
    fn a_markup_reads_back_with_its_page_kind_colour_boxes_and_text() {
        let markup = Markup::new(
            2,
            MarkupKind::Underline,
            [0x1e, 0x6f, 0xd9],
            vec![[72., 100., 300., 114.], [72., 116.5, 180.25, 130.]],
            "two lines\tof text".into(),
        )
        .unwrap();
        let pages = Pages::new(&(0..3).map(letter).collect::<Vec<_>>());
        let decoded = decode(&[(2, encode_markup(&markup))], id(1), &pages);
        assert_eq!(decoded.markups, vec![markup]);
    }

    #[test]
    fn a_page_is_found_by_height_and_a_gap_goes_to_the_nearer_page() {
        let pages = Pages::new(&(0..3).map(letter).collect::<Vec<_>>());
        let (top, size) = pages.rect(1).unwrap();
        assert_eq!(pages.page_at([0., top[1] + 10.]), Some(1));
        assert_eq!(
            pages.page_at([0., top[1] - 2.]),
            Some(1),
            "just above it, in the gap"
        );
        assert_eq!(pages.page_at([0., top[1] - GAP + 2.]), Some(0));
        assert_eq!(pages.page_at([0., top[1] + size[1] + GAP * 5.]), Some(2));
        assert_eq!(pages.page_at([0., -50.]), Some(0));
        assert_eq!(
            pages.to_page(1, [top[0] + 72. * PX_PER_PT, top[1]]),
            [72., 0.]
        );
    }
}
