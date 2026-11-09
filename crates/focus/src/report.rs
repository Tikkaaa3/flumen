//! Numbers `--report-latency`, `--report-pages`, `--report-ink`, and
//! `--report-canvas` print when the app quits.

use std::ops::Range;
use std::time::{Duration, Instant};

use focus_model::{BlockId, BlockKind, BoxId, HeadingLevel};
use gpui::{App, Global};

/// Present only under `--report-latency`.
#[derive(Default)]
pub struct Report {
    /// The background pass that shaped every block of the first document.
    pub measured: Option<Measured>,
    /// Per edit, from the input reaching the editor to the start of the
    /// frame after the one that drew it, as M0 measured.
    pub latencies: Vec<Duration>,
    /// Per editor frame, the time its prepaint and paint took.
    pub frames: Vec<Duration>,
    /// From the start of an editor frame that asked for the next one to
    /// the start of that next frame. A frame that runs long shows here.
    pub gaps: Vec<Duration>,
    /// The time each frame drawn after a wheel turn took, as `frames`. On
    /// a canvas, only turns that pan.
    pub scroll_frames: Vec<Duration>,
    /// From the start of one frame drawn after a wheel turn to the start of
    /// the next, when that one follows a wheel turn too: the frame interval
    /// while the wheel keeps turning.
    pub scroll_gaps: Vec<Duration>,
    /// The same two for a canvas's `Ctrl`+wheel and pinch, which zoom.
    pub zoom_frames: Vec<Duration>,
    pub zoom_gaps: Vec<Duration>,
    /// The zoom each of `zoom_gaps` ended at, in the same order.
    pub zoom_gap_zooms: Vec<f32>,
    /// For each of `scroll_gaps` and `zoom_gaps`, how many frames were
    /// recorded when it ended: the frame it spans is the one before.
    pub scroll_gap_frames: Vec<usize>,
    pub zoom_gap_frames: Vec<usize>,
    pub zoom_steps: Vec<f32>,
    /// Per editor frame, the three parts of `frames` that the editor's own
    /// work fills: placing the document, placing its ink and what paints
    /// over the text, and painting the frame.
    pub prepares: Vec<Duration>,
    pub inks: Vec<Duration>,
    pub paints: Vec<Duration>,
    /// The part of each of `paints` a canvas spent on ink.
    pub ink_paints: Vec<Duration>,
    /// The part a canvas spent on its boxes and their text.
    pub text_paints: Vec<Duration>,
    /// Frames in which a row of text waited for the next to rasterize.
    pub text_deferred: usize,
    /// What drew each frame on a canvas: its zoom and what moved it.
    pub frame_kinds: Vec<(f32, &'static str)>,
    /// When a canvas's view changed, and when each canvas frame placed its
    /// ink and whether it painted everything in view as its drawing asks.
    pub view_changes: Vec<Instant>,
    /// The zoom each of `view_changes` moved to, in the same order.
    pub view_zooms: Vec<f32>,
    pub canvas_frames: Vec<(Instant, bool)>,
}

/// How long a canvas view must stay before it counts as settled, and the
/// longest it may then take to fill in.
pub const SETTLED: Duration = Duration::from_millis(250);

pub struct Measured {
    pub blocks: usize,
    pub pages: usize,
    pub shaping: Duration,
    pub passes: u32,
    pub wall: Duration,
}

impl Global for Report {}

impl Report {
    pub fn record(cx: &mut App, update: impl FnOnce(&mut Report)) {
        if cx.has_global::<Report>() {
            update(cx.global_mut::<Report>());
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let mut lines = vec![];
        if let Some(m) = &self.measured {
            lines.push(format!(
                "measure-all blocks={} pages={} shape-ms={:.1} passes={} wall-ms={:.1}",
                m.blocks,
                m.pages,
                ms(m.shaping),
                m.passes,
                ms(m.wall)
            ));
        }
        if !self.zoom_steps.is_empty() {
            lines.push(format!(
                "zoom-steps values={}",
                self.zoom_steps
                    .iter()
                    .map(|z| format!("{z:.6}"))
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        if !self.scroll_gaps.is_empty() {
            let mut worst: Vec<(usize, Duration)> =
                self.scroll_gaps.iter().copied().enumerate().collect();
            worst.sort_by_key(|w| std::cmp::Reverse(w.1));
            let worst: Vec<String> = worst
                .iter()
                .take(3)
                .map(|(ix, gap)| {
                    let spans = self.scroll_gap_frames.get(*ix).copied();
                    format!("{:.2}@{ix}{}", ms(*gap), self.spanned(spans))
                })
                .collect();
            lines.push(format!(
                "scroll-gap-worst of={} {}",
                self.scroll_gaps.len(),
                worst.join(" ")
            ));
        }
        if self.frame_kinds.len() == self.text_paints.len() && !self.text_paints.is_empty() {
            let mut worst: Vec<usize> = (0..self.text_paints.len()).collect();
            worst.sort_by_key(|&ix| std::cmp::Reverse(self.text_paints[ix]));
            let worst: Vec<String> = worst
                .iter()
                .take(5)
                .map(|&ix| {
                    let (zoom, kind) = self.frame_kinds[ix];
                    format!("{:.2}@{ix}:{kind}:{zoom:.3}", ms(self.text_paints[ix]))
                })
                .collect();
            lines.push(format!("paint-boxes-worst {}", worst.join(" ")));
        }
        if self.text_deferred > 0 {
            lines.push(format!("text-deferred frames={}", self.text_deferred));
        }
        if !self.zoom_gap_zooms.is_empty() {
            let mut worst: Vec<(usize, Duration, f32)> = self
                .zoom_gaps
                .iter()
                .copied()
                .zip(self.zoom_gap_zooms.iter().copied())
                .enumerate()
                .map(|(ix, (gap, zoom))| (ix, gap, zoom))
                .collect();
            worst.sort_by_key(|w| std::cmp::Reverse(w.1));
            let worst: Vec<String> = worst
                .iter()
                .take(3)
                .map(|(ix, gap, zoom)| {
                    let spans = self.zoom_gap_frames.get(*ix).copied();
                    format!("{:.2}@{zoom:.6}{}", ms(*gap), self.spanned(spans))
                })
                .collect();
            lines.push(format!("zoom-gap-worst {}", worst.join(" ")));
        }
        // Every frame after the opening one, which also makes the first
        // paint of the text and is left out of the 16 ms rule.
        let later = self.frames.get(1..).unwrap_or_default();
        for (name, samples) in [
            ("edit-latency", &self.latencies[..]),
            ("editor-frame-ms", &self.frames[..]),
            ("later-frame-ms", later),
            ("frame-gap-ms", &self.gaps[..]),
            ("scroll-frame-ms", &self.scroll_frames[..]),
            ("scroll-gap-ms", &self.scroll_gaps[..]),
            ("zoom-frame-ms", &self.zoom_frames[..]),
            ("zoom-gap-ms", &self.zoom_gaps[..]),
            ("paint-ink-ms", &self.ink_paints[..]),
            ("paint-boxes-ms", &self.text_paints[..]),
            ("prepare-ms", &self.prepares[..]),
            ("ink-ms", &self.inks[..]),
            ("paint-ms", &self.paints[..]),
        ] {
            if samples.is_empty() {
                continue;
            }
            let mut sorted = samples.to_vec();
            sorted.sort();
            let at = |q: f64| ms(sorted[((sorted.len() - 1) as f64 * q).round() as usize]);
            lines.push(format!(
                "{name} n={} p50={:.2} p95={:.2} max={:.2}",
                sorted.len(),
                at(0.5),
                at(0.95),
                at(1.0)
            ));
        }
        if !self.view_changes.is_empty() {
            let (views, fills) = self.fills();
            lines.push(format!("canvas-fill views={views} filled={}", fills.len()));
            let unfilled = self.unfilled();
            if !unfilled.is_empty() {
                let zooms: Vec<String> = unfilled.iter().map(|z| format!("{z:.6}")).collect();
                lines.push(format!("canvas-unfilled zooms={}", zooms.join(",")));
            }
            if !fills.is_empty() {
                let mut sorted = fills;
                sorted.sort();
                let at = |q: f64| ms(sorted[((sorted.len() - 1) as f64 * q).round() as usize]);
                lines.push(format!(
                    "fill-ms n={} p50={:.2} p95={:.2} max={:.2}",
                    sorted.len(),
                    at(0.5),
                    at(0.95),
                    at(1.0)
                ));
            }
        }
        lines
    }

    /// The canvas views that settled, and for each that filled in, the
    /// time from its change to the first frame that painted everything in
    /// it. A view settled when it filled in before the next change, or
    /// stayed `SETTLED` or longer, or was the last.
    /// What the editor spent on the frame a gap spans, the one before the
    /// `frames`-th: all of it, then preparing, ink, and painting.
    fn spanned(&self, frames: Option<usize>) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let Some(ix) = frames.and_then(|n| n.checked_sub(1)) else {
            return String::new();
        };
        let part = |v: &[Duration]| v.get(ix).map_or(-1., |d| ms(*d));
        format!(
            "[cpu={:.2} prepare={:.2} ink={:.2} paint={:.2} paint-ink={:.2} paint-boxes={:.2}]",
            part(&self.frames),
            part(&self.prepares),
            part(&self.inks),
            part(&self.paints),
            part(&self.ink_paints),
            part(&self.text_paints)
        )
    }

    /// The zoom of each view that settled and never filled in.
    fn unfilled(&self) -> Vec<f32> {
        let mut zooms = vec![];
        for (ix, &changed) in self.view_changes.iter().enumerate() {
            let next = self.view_changes.get(ix + 1).copied();
            let filled = self
                .canvas_frames
                .iter()
                .any(|(at, all)| *all && *at >= changed && next.is_none_or(|next| *at < next));
            if !filled && next.is_none_or(|next| next - changed >= SETTLED) {
                zooms.extend(self.view_zooms.get(ix).copied());
            }
        }
        zooms
    }

    fn fills(&self) -> (usize, Vec<Duration>) {
        let mut views = 0;
        let mut fills = vec![];
        for (ix, &changed) in self.view_changes.iter().enumerate() {
            let next = self.view_changes.get(ix + 1).copied();
            let filled = self
                .canvas_frames
                .iter()
                .find(|(at, all)| *all && *at >= changed && next.is_none_or(|next| *at < next));
            if let Some((at, _)) = filled {
                fills.push(*at - changed);
            }
            if filled.is_some() || next.is_none_or(|next| next - changed >= SETTLED) {
                views += 1;
            }
        }
        (views, fills)
    }
}

/// Present only under `--report-pages`. Recording only keeps values in
/// memory, so it adds no I/O to a frame.
#[derive(Default)]
pub struct PageReport {
    /// Each settled placement that differs from the one before it, in
    /// order.
    pub snapshots: Vec<PageSnapshot>,
    /// The shape count at the first settled placement, and the latest one.
    pub shapes: Option<(u64, u64)>,
}

/// One placement with every block measured and none stale, so every break
/// is final. Blocks are by index in the document, with the id for starts.
#[derive(Clone, PartialEq, Debug)]
pub struct PageSnapshot {
    /// Each page's first row: block index, block id, and byte offset.
    pub starts: Vec<(usize, BlockId, u32)>,
    pub zoom: f32,
    /// From 0.
    pub caret_page: usize,
    /// The page the page indicator shows, from 0.
    pub view_page: usize,
    pub anchor: (usize, u32),
    pub head: (usize, u32),
}

impl Global for PageReport {}

impl PageReport {
    pub fn observe(cx: &mut App, snapshot: PageSnapshot, shapes: u64) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let report = cx.global_mut::<PageReport>();
        if report.snapshots.last() != Some(&snapshot) {
            report.snapshots.push(snapshot);
        }
        let first = report.shapes.map_or(shapes, |(first, _)| first);
        report.shapes = Some((first, shapes));
    }

    /// One line per snapshot, with pages counted from 1, then the blocks
    /// shaped after the first settled placement.
    pub fn lines(&self) -> Vec<String> {
        let at = |(block, offset): (usize, u32)| format!("{block}:{offset}");
        let mut lines: Vec<String> = self
            .snapshots
            .iter()
            .map(|s| {
                let starts: Vec<String> = s
                    .starts
                    .iter()
                    .map(|(block, id, offset)| format!("{block}:{offset}:{id}"))
                    .collect();
                format!(
                    "pages count={} zoom={:.3} caret-page={} view-page={} anchor={} head={} starts={}",
                    s.starts.len(),
                    s.zoom,
                    s.caret_page + 1,
                    s.view_page + 1,
                    at(s.anchor),
                    at(s.head),
                    starts.join(" ")
                )
            })
            .collect();
        if let Some((first, last)) = self.shapes {
            lines.push(format!("shapes-after-settle={}", last - first));
        }
        lines
    }
}

/// Present only under `--report-ink`. Like `PageReport`, it keeps values
/// in memory until quit.
#[derive(Default)]
pub struct InkReport {
    /// Every stroke at each settled placement that differs from the one
    /// before it, in order.
    pub snapshots: Vec<Vec<InkLine>>,
    /// Per editor frame, the strokes it painted and whether it left some
    /// for the next frame because making their paths ran past the budget.
    pub paints: Vec<(usize, bool)>,
    /// Per canvas frame, how it drew what was in view.
    pub canvas: Vec<CanvasPaint>,
}

/// How one canvas frame drew the ink and the text in view.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct CanvasPaint {
    pub view: [f32; 4],
    pub zoom: f32,
    /// The strokes in view, those painted at all, and of those the dots.
    pub in_view: usize,
    pub painted: usize,
    pub dots: usize,
    /// The vertices the full paths in view would take, and those painted.
    pub full_vertices: usize,
    pub vertices: usize,
    /// How far coarse paths may stray from their strokes, in page units,
    /// or `None` for full paths.
    pub coarse: Option<f32>,
    /// Whether text painted as bars.
    pub bars: bool,
    /// Whether some stroke painted with another path than the frame's
    /// drawing asks for, or not at all, because its path waits.
    pub deferred: bool,
}

/// One stroke as a settled frame resolves it. Positions are in page units
/// from the top-left corner of the stroke's sheet.
#[derive(Clone, PartialEq, Debug)]
pub struct InkLine {
    pub seq: u64,
    pub margin: bool,
    /// The anchor's block, by index in the document.
    pub block: usize,
    pub at: u32,
    /// From 0.
    pub sheet: usize,
    pub origin: [f32; 2],
    /// Left, top, right, and bottom of the stroke's points.
    pub bounds: [f32; 4],
}

impl Global for InkReport {}

impl InkReport {
    pub fn observe(cx: &mut App, strokes: Vec<InkLine>) {
        if !cx.has_global::<InkReport>() {
            return;
        }
        let report = cx.global_mut::<InkReport>();
        if report.snapshots.last() != Some(&strokes) {
            report.snapshots.push(strokes);
        }
    }

    pub fn painted(cx: &mut App, strokes: usize, deferred: bool) {
        if cx.has_global::<InkReport>() {
            cx.global_mut::<InkReport>()
                .paints
                .push((strokes, deferred));
        }
    }

    pub fn canvas_painted(cx: &mut App, paint: CanvasPaint) {
        if cx.has_global::<InkReport>() {
            cx.global_mut::<InkReport>().canvas.push(paint);
        }
    }

    /// A header line per snapshot, counted from 1, then one line per
    /// stroke in paint order, sheets counted from 1, then what the frames
    /// painted: the first frame, the last, and how many left strokes for
    /// later. On a canvas, one more line for each run of frames that drew
    /// at one zoom the same way: how many frames and how many deferred,
    /// the drawing, and what the run's last frame painted, which
    /// `filled=yes` says was everything in view at that drawing.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        for (n, strokes) in self.snapshots.iter().enumerate() {
            lines.push(format!("ink snapshot={} strokes={}", n + 1, strokes.len()));
            for s in strokes {
                let [x, y] = s.origin;
                let [l, t, r, b] = s.bounds;
                lines.push(format!(
                    "ink-stroke seq={} anchor={} block={} at={} sheet={} origin={x:.2},{y:.2} bounds={l:.2},{t:.2},{r:.2},{b:.2}",
                    s.seq,
                    if s.margin { "margin" } else { "text" },
                    s.block,
                    s.at,
                    s.sheet + 1,
                ));
            }
        }
        if let (Some(first), Some(last)) = (self.paints.first(), self.paints.last()) {
            lines.push(format!(
                "ink-paint frames={} deferred={} first={} last={}",
                self.paints.len(),
                self.paints.iter().filter(|(_, deferred)| *deferred).count(),
                first.0,
                last.0,
            ));
        }
        let same = |a: &CanvasPaint, b: &CanvasPaint| {
            (a.zoom, a.coarse, a.bars, a.view) == (b.zoom, b.coarse, b.bars, b.view)
        };
        for run in self.canvas.chunk_by(same) {
            let last = run[run.len() - 1];
            let ink = match last.coarse {
                Some(tolerance) => format!("coarse:{tolerance:.2}"),
                None => "full".to_owned(),
            };
            lines.push(format!(
                "canvas-paint zoom={:.6} frames={} deferred={} ink={ink} text={} in-view={} \
                 painted={} dots={} full-vertices={} vertices={} filled={} view={:.4},{:.4},{:.4},{:.4}",
                last.zoom,
                run.len(),
                run.iter().filter(|paint| paint.deferred).count(),
                if last.bars { "bars" } else { "glyphs" },
                last.in_view,
                last.painted,
                last.dots,
                last.full_vertices,
                last.vertices,
                if !last.deferred && last.painted == last.in_view {
                    "yes"
                } else {
                    "no"
                },
                last.view[0], last.view[1], last.view[2], last.view[3],
            ));
        }
        lines
    }
}

/// Present only under `--report-canvas`. Like `PageReport`, it keeps
/// values in memory until quit.
#[derive(Default)]
pub struct CanvasReport {
    /// Each settled frame that differs from the one before it, in order.
    pub snapshots: Vec<CanvasSnapshot>,
}

/// A canvas frame with every block measured, so every box's height is
/// final. Positions and sizes are in canvas units.
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasSnapshot {
    /// The canvas point at the view's top-left corner.
    pub corner: [f32; 2],
    pub zoom: f32,
    /// The view's size in window pixels.
    pub size: [f32; 2],
    pub pointer: &'static str,
    /// The anchor and the head, each as a block index and a byte offset.
    pub caret: Option<((usize, u32), (usize, u32))>,
    /// The seqs of the picked boxes and of the picked strokes, in order.
    pub picked: Vec<u64>,
    pub picked_strokes: Vec<u64>,
    pub ime: ImeState,
    /// In block order.
    pub boxes: Vec<BoxLine>,
    /// In seq order.
    pub strokes: Vec<StrokeLine>,
}

/// One stroke as a settled canvas frame resolves it, in canvas units.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokeLine {
    pub seq: u64,
    /// The block, by index in the document, and the byte offset a `Text`
    /// anchor follows. `None` for a `Canvas` anchor.
    pub text: Option<(usize, u32)>,
    pub origin: [f32; 2],
    /// Left, top, right, and bottom of the stroke's points.
    pub bounds: [f32; 4],
}

/// The text input handler's answers, in UTF-16 offsets within the string
/// the IME sees: the whole document on Pages, the caret's box on a canvas.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ImeState {
    pub len: usize,
    pub selected: Option<Range<usize>>,
    pub marked: Option<Range<usize>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct BoxLine {
    pub seq: u64,
    pub id: BoxId,
    pub origin: [f32; 2],
    pub width: f32,
    pub height: f32,
    /// Its blocks, by index in the document.
    pub blocks: Range<usize>,
    /// Per block: its kind, its row count, and how far its widest row
    /// reaches from the box's left edge.
    pub rows: Vec<(BlockKind, usize, f32)>,
}

impl Global for CanvasReport {}

impl CanvasReport {
    pub fn observe(cx: &mut App, snapshot: CanvasSnapshot) {
        if !cx.has_global::<CanvasReport>() {
            return;
        }
        let report = cx.global_mut::<CanvasReport>();
        if report.snapshots.last() != Some(&snapshot) {
            report.snapshots.push(snapshot);
        }
    }

    /// A header line per snapshot, counted from 1, then one line per box
    /// in block order when the boxes differ from the last snapshot that
    /// printed them, and one line per stroke in seq order when the strokes
    /// do. Kinds are named as `dump` names them. A caret prints as
    /// `block:offset-block:offset`, anchor first, the pick as box seqs and
    /// stroke seqs, and the IME as its length, its selected range, and its
    /// composition. `-` is none. A stroke prints its anchor, the origin it
    /// resolves to, and its points' bounds there.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        let mut printed: Option<&[BoxLine]> = None;
        let mut printed_strokes: Option<&[StrokeLine]> = None;
        let range = |r: &Option<Range<usize>>| {
            r.as_ref()
                .map_or("-".to_owned(), |r| format!("{}..{}", r.start, r.end))
        };
        let seqs = |seqs: &[u64]| match seqs {
            [] => "-".to_owned(),
            seqs => seqs
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(","),
        };
        for (n, s) in self.snapshots.iter().enumerate() {
            let [x, y] = s.corner;
            let [w, h] = s.size;
            let caret = s.caret.map_or("-".to_owned(), |((ab, ao), (hb, ho))| {
                format!("{ab}:{ao}-{hb}:{ho}")
            });
            lines.push(format!(
                "canvas snapshot={} view={x:.2},{y:.2} zoom={:.6} size={w:.2},{h:.2} pointer={} \
                 boxes={} caret={caret} picked={} picked-strokes={} ime={}:{} marked={}",
                n + 1,
                s.zoom,
                s.pointer,
                s.boxes.len(),
                seqs(&s.picked),
                seqs(&s.picked_strokes),
                s.ime.len,
                range(&s.ime.selected),
                range(&s.ime.marked),
            ));
            if printed != Some(&s.boxes[..]) {
                lines.extend(box_lines(&s.boxes));
                printed = Some(&s.boxes);
            }
            if printed_strokes != Some(&s.strokes[..]) {
                lines.extend(s.strokes.iter().map(stroke_line));
                printed_strokes = Some(&s.strokes);
            }
        }
        lines
    }
}

fn stroke_line(s: &StrokeLine) -> String {
    let anchor = match s.text {
        Some((block, at)) => format!("text block={block} at={at}"),
        None => "canvas".to_owned(),
    };
    let [x, y] = s.origin;
    let [l, t, r, b] = s.bounds;
    format!(
        "canvas-stroke seq={} anchor={anchor} origin={x:.2},{y:.2} bounds={l:.2},{t:.2},{r:.2},{b:.2}",
        s.seq
    )
}

fn box_lines(boxes: &[BoxLine]) -> Vec<String> {
    boxes
        .iter()
        .map(|b| {
            let [x, y] = b.origin;
            let rows: Vec<String> = b
                .rows
                .iter()
                .map(|(kind, rows, widest)| format!("{}:{rows}:{widest:.2}", kind_name(*kind)))
                .collect();
            format!(
                "canvas-box seq={} id={} origin={x:.2},{y:.2} width={:.2} height={:.2} blocks={}..{} rows={}",
                b.seq,
                b.id,
                b.width,
                b.height,
                b.blocks.start,
                b.blocks.end,
                rows.join(",")
            )
        })
        .collect()
}

fn kind_name(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Paragraph => "p",
        BlockKind::Heading(HeadingLevel::One) => "h1",
        BlockKind::Heading(HeadingLevel::Two) => "h2",
        BlockKind::Heading(HeadingLevel::Three) => "h3",
        BlockKind::Bulleted => "bullet",
        BlockKind::Numbered => "number",
        BlockKind::Check { done: false } => "check",
        BlockKind::Check { done: true } => "done",
        BlockKind::Code => "code",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_lines_print_boxes_and_strokes_only_when_they_change() {
        let line = |height: f32| BoxLine {
            seq: 3,
            id: BoxId::from_bytes(&[7; 16]).unwrap(),
            origin: [-12.5, 300.],
            width: 320.,
            height,
            blocks: 4..6,
            rows: vec![
                (BlockKind::Paragraph, 2, 301.256),
                (BlockKind::Code, 1, 90.),
            ],
        };
        let snapshot = |x: f32, pointer, height| CanvasSnapshot {
            corner: [x, -40.],
            zoom: 2f32.powf(1. / 8.),
            size: [1008., 642.],
            pointer,
            caret: None,
            picked: vec![],
            picked_strokes: vec![],
            ime: ImeState::default(),
            boxes: vec![line(height)],
            strokes: vec![
                StrokeLine {
                    seq: 0,
                    text: Some((4, 7)),
                    origin: [57.5, 300.],
                    bounds: [50., 290.5, 70.25, 310.],
                },
                StrokeLine {
                    seq: 2,
                    text: None,
                    origin: [-900., 1e5],
                    bounds: [-900., 1e5, -880., 100012.5],
                },
            ],
        };
        let editing = CanvasSnapshot {
            caret: Some(((4, 0), (5, 3))),
            ime: ImeState {
                len: 12,
                selected: Some(0..9),
                marked: Some(7..9),
            },
            ..snapshot(60., "editing", 104.)
        };
        let mut selected = CanvasSnapshot {
            picked: vec![2, 3],
            picked_strokes: vec![0, 2],
            ..snapshot(60., "selected", 104.)
        };
        selected.strokes[1].origin = [-890., 1e5];
        let report = CanvasReport {
            snapshots: vec![
                snapshot(-40., "idle", 82.),
                snapshot(60., "panning", 82.),
                snapshot(60., "idle", 104.),
                editing,
                selected,
            ],
        };
        let boxes = |height| {
            format!(
                "canvas-box seq=3 id=07070707-0707-0707-0707-070707070707 origin=-12.50,300.00 \
                 width=320.00 height={height} blocks=4..6 rows=p:2:301.26,code:1:90.00"
            )
        };
        let text_stroke = "canvas-stroke seq=0 anchor=text block=4 at=7 origin=57.50,300.00 \
                           bounds=50.00,290.50,70.25,310.00";
        let canvas_stroke = |x: &str| {
            format!(
                "canvas-stroke seq=2 anchor=canvas origin={x},100000.00 \
                 bounds=-900.00,100000.00,-880.00,100012.50"
            )
        };
        let rest = " caret=- picked=- picked-strokes=- ime=0:- marked=-";
        assert_eq!(
            report.lines(),
            [
                format!(
                    "canvas snapshot=1 view=-40.00,-40.00 zoom=1.090508 size=1008.00,642.00 \
                     pointer=idle boxes=1{rest}"
                ),
                boxes("82.00"),
                text_stroke.to_owned(),
                canvas_stroke("-900.00"),
                format!(
                    "canvas snapshot=2 view=60.00,-40.00 zoom=1.090508 size=1008.00,642.00 \
                     pointer=panning boxes=1{rest}"
                ),
                format!(
                    "canvas snapshot=3 view=60.00,-40.00 zoom=1.090508 size=1008.00,642.00 \
                     pointer=idle boxes=1{rest}"
                ),
                boxes("104.00"),
                "canvas snapshot=4 view=60.00,-40.00 zoom=1.090508 size=1008.00,642.00 \
                 pointer=editing boxes=1 caret=4:0-5:3 picked=- picked-strokes=- ime=12:0..9 \
                 marked=7..9"
                    .to_owned(),
                "canvas snapshot=5 view=60.00,-40.00 zoom=1.090508 size=1008.00,642.00 \
                 pointer=selected boxes=1 caret=- picked=2,3 picked-strokes=0,2 ime=0:- \
                 marked=-"
                    .to_owned(),
                text_stroke.to_owned(),
                canvas_stroke("-890.00"),
            ]
        );
    }

    #[test]
    fn ink_lines_follow_a_header_per_snapshot() {
        let line = |seq, margin| InkLine {
            seq,
            margin,
            block: 3,
            at: 12,
            sheet: 1,
            origin: [76., 102.5],
            bounds: [60.25, 98., 70., 130.126],
        };
        let report = InkReport {
            snapshots: vec![vec![], vec![line(0, false), line(4, true)]],
            paints: vec![(1, true), (2, false), (2, false)],
            canvas: vec![],
        };
        assert_eq!(
            report.lines(),
            [
                "ink snapshot=1 strokes=0",
                "ink snapshot=2 strokes=2",
                "ink-stroke seq=0 anchor=text block=3 at=12 sheet=2 origin=76.00,102.50 \
                 bounds=60.25,98.00,70.00,130.13",
                "ink-stroke seq=4 anchor=margin block=3 at=12 sheet=2 origin=76.00,102.50 \
                 bounds=60.25,98.00,70.00,130.13",
                "ink-paint frames=3 deferred=1 first=1 last=2",
            ]
        );
    }

    #[test]
    fn page_lines_count_pages_from_one() {
        let id = |n: u8| BlockId::from_bytes(&[n; 16]).unwrap();
        let report = PageReport {
            snapshots: vec![PageSnapshot {
                starts: vec![(0, id(1), 0), (3, id(2), 120)],
                zoom: 0.9,
                caret_page: 1,
                view_page: 0,
                anchor: (3, 4),
                head: (3, 130),
            }],
            shapes: Some((200, 203)),
        };
        assert_eq!(
            report.lines(),
            [
                "pages count=2 zoom=0.900 caret-page=2 view-page=1 anchor=3:4 head=3:130 \
                 starts=0:0:01010101-0101-0101-0101-010101010101 \
                 3:120:02020202-0202-0202-0202-020202020202",
                "shapes-after-settle=3",
            ]
        );
    }

    #[test]
    fn canvas_paint_lines_follow_runs_of_frames_drawn_alike() {
        let paint = |zoom, coarse, deferred, painted| CanvasPaint {
            view: [0., 0., 800., 600.],
            zoom,
            in_view: 10,
            painted,
            dots: 4,
            full_vertices: 660,
            vertices: 120,
            coarse,
            bars: coarse.is_some(),
            deferred,
        };
        let report = InkReport {
            snapshots: vec![],
            paints: vec![],
            canvas: vec![
                paint(1., None, false, 10),
                paint(0.25, Some(1.6), true, 7),
                paint(0.25, Some(1.6), false, 10),
                paint(0.105112, Some(3.81), true, 9),
            ],
        };
        assert_eq!(
            report.lines(),
            [
                "canvas-paint zoom=1.000000 frames=1 deferred=0 ink=full text=glyphs in-view=10 \
                 painted=10 dots=4 full-vertices=660 vertices=120 filled=yes view=0.0000,0.0000,800.0000,600.0000",
                "canvas-paint zoom=0.250000 frames=2 deferred=1 ink=coarse:1.60 text=bars in-view=10 \
                 painted=10 dots=4 full-vertices=660 vertices=120 filled=yes view=0.0000,0.0000,800.0000,600.0000",
                "canvas-paint zoom=0.105112 frames=1 deferred=1 ink=coarse:3.81 text=bars in-view=10 \
                 painted=9 dots=4 full-vertices=660 vertices=120 filled=no view=0.0000,0.0000,800.0000,600.0000",
            ]
        );
    }

    #[test]
    fn a_view_fills_in_at_the_first_frame_that_paints_all_of_it() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let report = Report {
            // Four views: one changed again after 100 ms, unfilled, which
            // never settled; one filled 40 ms after it changed; one that
            // stayed 300 ms and never filled; and the last, filled at 70.
            view_changes: vec![at(0), at(100), at(1000), at(1300)],
            view_zooms: vec![1., 0.5, 0.25, 0.125],
            canvas_frames: vec![
                (at(50), false),
                (at(120), false),
                (at(140), true),
                (at(160), true),
                (at(1100), false),
                (at(1350), false),
                (at(1370), true),
            ],
            ..Report::default()
        };
        assert_eq!(
            report.lines(),
            [
                "canvas-fill views=3 filled=2",
                "canvas-unfilled zooms=0.250000",
                "fill-ms n=2 p50=70.00 p95=70.00 max=70.00",
            ],
            "the view at 1000, at 25%, settled and never filled; the one at 0 didn't settle"
        );
    }

    #[test]
    fn latency_line_reads_nearest_rank_percentiles() {
        let report = Report {
            latencies: (1..=20).rev().map(Duration::from_millis).collect(),
            ..Report::default()
        };
        assert_eq!(
            report.lines(),
            ["edit-latency n=20 p50=11.00 p95=19.00 max=20.00"],
            "index round(19 * q) of the sorted list"
        );
        assert_eq!(
            Report::default().lines(),
            Vec::<String>::new(),
            "no edits, no line"
        );
        let scrolled = Report {
            frames: vec![Duration::from_millis(2), Duration::from_millis(9)],
            scroll_frames: vec![Duration::from_millis(9)],
            scroll_gaps: vec![Duration::from_micros(6950)],
            zoom_frames: vec![Duration::from_millis(2)],
            zoom_gaps: vec![Duration::from_micros(8330)],
            zoom_gap_zooms: vec![0.5],
            ..Report::default()
        };
        assert_eq!(
            scrolled.lines(),
            [
                "scroll-gap-worst of=1 6.95@0",
                "zoom-gap-worst 8.33@0.500000",
                "editor-frame-ms n=2 p50=9.00 p95=9.00 max=9.00",
                "later-frame-ms n=1 p50=9.00 p95=9.00 max=9.00",
                "scroll-frame-ms n=1 p50=9.00 p95=9.00 max=9.00",
                "scroll-gap-ms n=1 p50=6.95 p95=6.95 max=6.95",
                "zoom-frame-ms n=1 p50=2.00 p95=2.00 max=2.00",
                "zoom-gap-ms n=1 p50=8.33 p95=8.33 max=8.33",
            ],
            "the wheel's lines follow the frame lines, a zoom's after a pan's"
        );
    }
}
