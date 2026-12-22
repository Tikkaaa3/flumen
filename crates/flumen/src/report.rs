//! Numbers `--report-latency`, `--report-pages`, `--report-ink`,
//! `--report-canvas`, `--report-focus`, and `--report-code` print when the
//! app quits.

use std::ops::Range;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flumen_model::{
    BlockId, BlockKind, BoxId, CodeLang, Day, HeadingLevel, SpaceId, StrokeId, TasksView, Timestamp,
};
use gpui::{App, EntityId, Global, SharedString};

use crate::highlight::Token;
use crate::ticker::Ring;

/// Present only under `--report-latency`.
#[derive(Default)]
pub struct Report {
    /// The background pass that shaped every block of the first document.
    pub measured: Option<Measured>,
    /// Per edit, from the input reaching the editor to the start of the
    /// frame after the one that drew it, as the first measurements did.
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
    /// Per code block highlighted, the time its spans took.
    pub highlights: Vec<Duration>,
    /// Per image file decoded, the time its decode took on the background
    /// executor, and how many decodes ran on the main thread instead.
    pub image_decodes: Vec<Duration>,
    pub image_decodes_on_main: usize,
    pub image_paints: Vec<Duration>,
    /// Whether an editor ever showed an image, and the frames that painted
    /// an image for the first time, with the most in one frame.
    pub images_shown: bool,
    pub image_upload_frames: usize,
    pub image_uploads_most: usize,
    /// Per tab switch, from the key or click to the start of the frame
    /// after the one that drew the other tab.
    pub tab_switches: Vec<Duration>,
    /// A tab switch whose frame has started to draw: when its key or click
    /// came, and when that frame's render began.
    pub switch_pending: Option<(Instant, Instant)>,
    /// Per tab switch, from the key or click to the render of the frame
    /// that draws the other note, and to the end of that note's paint.
    pub tab_switch_draws: Vec<(Duration, Duration)>,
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
        if !self.tab_switch_draws.is_empty() {
            lines.push(format!(
                "tab-switch-draw-ms values={}",
                self.tab_switch_draws
                    .iter()
                    .map(|(render, painted)| format!("{:.2}/{:.2}", ms(*render), ms(*painted)))
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        if !self.tab_switches.is_empty() {
            lines.push(format!(
                "tab-switch-ms values={}",
                self.tab_switches
                    .iter()
                    .map(|d| format!("{:.2}", ms(*d)))
                    .collect::<Vec<_>>()
                    .join(",")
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
            ("highlight-ms", &self.highlights[..]),
            ("image-decode-ms", &self.image_decodes[..]),
            ("paint-images-ms", &self.image_paints[..]),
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
        if self.images_shown {
            lines.push(format!(
                "image-uploads frames={} max-per-frame={}",
                self.image_upload_frames, self.image_uploads_most
            ));
            lines.push(format!(
                "image-decodes n={} on-main={}",
                self.image_decodes.len(),
                self.image_decodes_on_main
            ));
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
    /// Each settled placement's card pieces that differ from the ones
    /// before them, in order. Empty while the document has no card.
    pub cards: Vec<Vec<CardPieceLine>>,
    /// Each settled placement's card faces that differ from the ones before
    /// them, in order.
    pub faces: Vec<Vec<CardFaceLine>>,
    pub images: Vec<Vec<ImagePieceLine>>,
    /// Each picked image the editor draws, or `None` once none is, from
    /// the first pick on.
    pub picks: Vec<Option<ImagePickLine>>,
    pub copies: Vec<ImageCopiedLine>,
    /// Each place a dragged Pages image would land, as the index of the
    /// block it would go before, the block count for the end, in order.
    pub drops: Vec<usize>,
    /// Where frames put a note page's first line in the window, and how big
    /// its pane is, as `pages-layout first-line=<y> pane=<w>x<h>`, each
    /// that differs from the one before it.
    pub layout: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ImagePickLine {
    pub block: usize,
    pub size: [f32; 2],
    /// Whether its corner is being dragged, so `size` is the preview's.
    pub resizing: bool,
}

/// An image file a copy wrote to the clipboard. Under a replay it is
/// recorded and the clipboard is left alone.
#[derive(Clone, PartialEq, Debug)]
pub struct ImageCopiedLine {
    /// The first 8 hex digits of its hash.
    pub hash: String,
    /// The file's own format, by its extension.
    pub format: &'static str,
    pub bytes: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ImagePieceLine {
    pub block: usize,
    pub page: usize,
    /// From its sheet's top-left corner.
    pub origin: [f32; 2],
    pub size: [f32; 2],
    /// The first 8 hex digits of its file's hash.
    pub hash: String,
    /// `ready`, `waiting`, `missing`, or `undecodable`.
    pub paint: &'static str,
}

/// One piece of a card as the editor draws it. `top` and `bottom` say
/// whether the piece holds the card's own edge, framed and rounded, or a
/// page break's cut, left open.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CardPieceLine {
    pub block: usize,
    pub page: usize,
    pub rows: Range<usize>,
    pub top: bool,
    pub bottom: bool,
    pub question: PartShown,
    pub answer: PartShown,
}

/// A card's face on one piece. On a note space `page` is the box's place.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CardFaceLine {
    pub block: usize,
    pub page: usize,
    pub rows: Range<usize>,
    /// It shows its answer.
    pub answer: bool,
    /// The side it shows has no text yet.
    pub blank: bool,
    /// The keys act on it.
    pub picked: bool,
    /// On a page, the row of the band that shows or hides its answer.
    pub band: Option<usize>,
}

/// What a card piece paints of one part of its card. A piece that holds
/// the part's first row paints its letter there, and its name too while
/// the part is empty. The answer's first row also carries the divider.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PartShown {
    Absent,
    Letter,
    Placeholder,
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
    pub fn observe(cx: &mut App, snapshot: PageSnapshot, cards: Vec<CardPieceLine>, shapes: u64) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let report = cx.global_mut::<PageReport>();
        if report.snapshots.last() != Some(&snapshot) {
            report.snapshots.push(snapshot);
        }
        let last = report.cards.last().map_or(&[][..], |last| &last[..]);
        if last != &cards[..] {
            report.cards.push(cards);
        }
        let first = report.shapes.map_or(shapes, |(first, _)| first);
        report.shapes = Some((first, shapes));
    }

    pub fn observe_faces(cx: &mut App, faces: Vec<CardFaceLine>) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let report = cx.global_mut::<PageReport>();
        let last = report.faces.last().map_or(&[][..], |last| &last[..]);
        if last != &faces[..] {
            report.faces.push(faces);
        }
    }

    pub fn observe_images(cx: &mut App, images: Vec<ImagePieceLine>) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let report = cx.global_mut::<PageReport>();
        let last = report.images.last().map_or(&[][..], |last| &last[..]);
        if last != &images[..] {
            report.images.push(images);
        }
    }

    /// Where a note page's sheet is across its pane, in page units, as
    /// `pages-across left=<x> most=<x> from=<x> to=<x>` while it is wider
    /// than the pane, `most` being the furthest right the left edge goes,
    /// or `pages-across centred`, each that differs from the one before.
    pub fn observe_across(cx: &mut App, across: Option<crate::sideways::Across>) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let line = match across {
            Some(a) => format!(
                "pages-across left={:.1} most={:.1} from={:.1} to={:.1}",
                a.left,
                a.to - a.span,
                a.from,
                a.to
            ),
            None => "pages-across centred".to_owned(),
        };
        let layout = &mut cx.global_mut::<PageReport>().layout;
        if layout.iter().rev().find(|l| l.starts_with("pages-across")) != Some(&line) {
            layout.push(line);
        }
    }

    /// A dragged Pages image's drop line moved to the gap before block
    /// `before`.
    pub fn image_drop(cx: &mut App, before: usize) {
        if cx.has_global::<PageReport>() {
            cx.global_mut::<PageReport>().drops.push(before);
        }
    }

    pub fn observe_pick(cx: &mut App, pick: Option<ImagePickLine>) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let report = cx.global_mut::<PageReport>();
        let last = report.picks.last().cloned().flatten();
        if last != pick && (pick.is_some() || !report.picks.is_empty()) {
            report.picks.push(pick);
        }
    }

    /// Where a note page's first line is in the window and how big its
    /// pane is, in logical pixels.
    /// `zoom` is the zoom shown, `own` the note's, and `fitted` whether the
    /// pane shows it at fit width.
    pub fn observe_layout(
        cx: &mut App,
        first_line: f32,
        pane: (f32, f32),
        zoom: f32,
        (own, fitted): (f32, bool),
    ) {
        if !cx.has_global::<PageReport>() {
            return;
        }
        let line = format!(
            "pages-layout first-line={first_line:.0} pane={:.0}x{:.0} zoom={zoom:.3} own={own:.3} fit={}",
            pane.0,
            pane.1,
            if fitted { "yes" } else { "no" }
        );
        let layout = &mut cx.global_mut::<PageReport>().layout;
        if layout.iter().rev().find(|l| l.starts_with("pages-layout")) != Some(&line) {
            layout.push(line);
        }
    }

    pub fn copied_image(cx: &mut App, copied: ImageCopiedLine) {
        if cx.has_global::<PageReport>() {
            cx.global_mut::<PageReport>().copies.push(copied);
        }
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
        lines.extend(self.layout.iter().cloned());
        let edge = |own: bool| if own { "edge" } else { "cut" };
        let named = |parts: [(bool, &str); 2]| {
            let shown: Vec<&str> = parts
                .into_iter()
                .filter_map(|(shows, name)| shows.then_some(name))
                .collect();
            if shown.is_empty() {
                "-".to_owned()
            } else {
                shown.join(",")
            }
        };
        for (k, pieces) in self.cards.iter().enumerate() {
            lines.push(format!("cards snapshot={k} pieces={}", pieces.len()));
            for piece in pieces {
                let (q, a) = (piece.question, piece.answer);
                let placeholder = |part| part == PartShown::Placeholder;
                let letter = |part| part != PartShown::Absent;
                lines.push(format!(
                    "card-piece block={} page={} rows={}..{} top={} bottom={} divider={} placeholder={} letters={}",
                    piece.block,
                    piece.page + 1,
                    piece.rows.start,
                    piece.rows.end,
                    edge(piece.top),
                    edge(piece.bottom),
                    letter(a),
                    named([(placeholder(q), "question"), (placeholder(a), "answer")]),
                    named([(letter(q), "q"), (letter(a), "a")]),
                ));
            }
        }
        for (k, faces) in self.faces.iter().enumerate() {
            lines.push(format!("faces snapshot={k} count={}", faces.len()));
            for face in faces {
                lines.push(format!(
                    "card-face block={} page={} rows={}..{} side={} blank={} picked={}{}",
                    face.block,
                    face.page + 1,
                    face.rows.start,
                    face.rows.end,
                    if face.answer { "answer" } else { "question" },
                    face.blank,
                    face.picked,
                    face.band
                        .map_or(String::new(), |band| format!(" band={band}")),
                ));
            }
        }
        for (k, pieces) in self.images.iter().enumerate() {
            lines.push(format!("images snapshot={k} pieces={}", pieces.len()));
            for piece in pieces {
                let ([x, y], [w, h]) = (piece.origin, piece.size);
                lines.push(format!(
                    "image-piece block={} page={} x={x:.1} y={y:.1} w={w:.1} h={h:.1} hash={} paint={}",
                    piece.block,
                    piece.page + 1,
                    piece.hash,
                    piece.paint,
                ));
            }
        }
        for (k, pick) in self.picks.iter().enumerate() {
            lines.push(match pick {
                Some(pick) => format!(
                    "image-pick snapshot={k} block={} w={:.1} h={:.1} resizing={}",
                    pick.block, pick.size[0], pick.size[1], pick.resizing
                ),
                None => format!("image-pick snapshot={k} block=-"),
            });
        }
        if !self.drops.is_empty() {
            let drops: Vec<String> = self.drops.iter().map(usize::to_string).collect();
            lines.push(format!("image-drops before={}", drops.join(",")));
        }
        for copied in &self.copies {
            lines.push(format!(
                "image-copied hash={} format={} bytes={}",
                copied.hash, copied.format, copied.bytes
            ));
        }
        lines
    }
}

/// Present under `--report-pages`, beside `PageReport`: whether what a
/// pane draws over its note is placed in the frame that draws the note,
/// each press of Split, and what the presses leave alive.
#[derive(Default)]
pub struct SplitReport {
    /// When Split was last pressed, and how many presses there were.
    pub pressed_at: Option<Instant>,
    pub presses: usize,
    /// Each note page's sheet head in this frame, in the window, from its
    /// editor's prepaint, by the note's id.
    pub heads: Vec<(SpaceId, f32, f32)>,
    /// Frames that drew a note page's name, those that drew it somewhere
    /// else than its sheet's head, and how long after a press the last of
    /// those came.
    pub head_frames: usize,
    pub head_stale: usize,
    pub head_stale_ms: f64,
    /// The same for a PDF's pages, placed for other bounds than the pane's.
    pub pdf_frames: usize,
    pub pdf_stale: usize,
    pub pdf_stale_ms: f64,
    /// After each press, once its frame has drawn: the editors, the PDF
    /// panes, and the renders asked for and not yet back.
    pub live: Vec<(usize, usize, usize)>,
    /// When the window's frame began, and each press's first frame's time,
    /// from the start of its render to the end of its paint.
    pub frame_started: Option<Instant>,
    pub press_frame_pending: bool,
    pub press_frames: Vec<Duration>,
    /// The title bar's caption buttons: when the pointer last moved, the
    /// buttons lit in the frame being painted, and each change of what
    /// was lit with how long after the pointer's move its frame painted.
    pub moved_at: Option<Instant>,
    pub caption_frame: Vec<&'static str>,
    pub caption_shown: Option<String>,
    pub caption: Vec<(String, f64)>,
}

impl Global for SplitReport {}

/// Editors and PDF panes alive, for `SplitReport::live`.
pub static LIVE_EDITORS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static LIVE_PDF_VIEWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static PDF_RENDERS_ASKED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

impl SplitReport {
    pub fn with(cx: &mut App, f: impl FnOnce(&mut SplitReport)) {
        if cx.has_global::<SplitReport>() {
            f(cx.global_mut::<SplitReport>());
        }
    }

    pub fn pressed(cx: &mut App) {
        Self::with(cx, |r| {
            r.pressed_at = Some(Instant::now());
            r.presses += 1;
            r.press_frame_pending = true;
        });
    }

    fn since_press(&self) -> f64 {
        self.pressed_at
            .map_or(0., |at| at.elapsed().as_secs_f64() * 1000.)
    }

    /// A note page's sheet head this frame, in the window.
    pub fn head(cx: &mut App, note: SpaceId, x: f32, y: f32) {
        Self::with(cx, |r| {
            r.heads.retain(|(id, _, _)| *id != note);
            r.heads.push((note, x, y));
        });
    }

    /// Where a note page's name painted: stale when its sheet's head is
    /// elsewhere in the same frame.
    pub fn heading_painted(cx: &mut App, note: SpaceId, x: f32, y: f32) {
        Self::with(cx, |r| {
            let Some(&(_, hx, hy)) = r.heads.iter().find(|(id, _, _)| *id == note) else {
                return;
            };
            r.head_frames += 1;
            if (hx - x).abs() > 0.5 || (hy - y).abs() > 0.5 {
                r.head_stale += 1;
                r.head_stale_ms = r.head_stale_ms.max(r.since_press());
            }
        });
    }

    /// A PDF's pages painted, placed for `laid_out` in a pane at `bounds`.
    pub fn pdf_painted(cx: &mut App, stale: bool) {
        Self::with(cx, |r| {
            r.pdf_frames += 1;
            if stale {
                r.pdf_stale += 1;
                r.pdf_stale_ms = r.pdf_stale_ms.max(r.since_press());
            }
        });
    }

    pub fn frame_began(cx: &mut App) {
        Self::with(cx, |r| r.frame_started = Some(Instant::now()));
    }

    /// The window's frame is painted: a press's first frame records its
    /// time and what is alive after it.
    pub fn frame_painted(cx: &mut App) {
        use std::sync::atomic::Ordering::Relaxed;
        Self::with(cx, |r| {
            if !std::mem::take(&mut r.press_frame_pending) {
                return;
            }
            if let Some(at) = r.frame_started {
                r.press_frames.push(at.elapsed());
            }
            r.live.push((
                LIVE_EDITORS.load(Relaxed),
                LIVE_PDF_VIEWS.load(Relaxed),
                PDF_RENDERS_ASKED.load(Relaxed),
            ));
        });
    }

    /// The window dispatched a pointer move.
    pub fn pointer_moved(cx: &mut App) {
        Self::with(cx, |r| r.moved_at = Some(Instant::now()));
    }

    /// A caption button painted, lit or not.
    pub fn caption_painted(cx: &mut App, name: &'static str, lit: bool) {
        Self::with(cx, |r| {
            if lit {
                r.caption_frame.push(name);
            }
        });
    }

    /// The caption buttons of this frame are painted.
    pub fn caption_done(cx: &mut App) {
        Self::with(cx, |r| {
            let lit = match r.caption_frame.is_empty() {
                true => "-".to_owned(),
                false => r.caption_frame.join("+"),
            };
            r.caption_frame.clear();
            // Nothing lit is where every run starts, so a run that never
            // goes near the buttons prints no line.
            if r.caption_shown.as_deref().unwrap_or("-") != lit {
                let after = r
                    .moved_at
                    .map_or(-1., |at| at.elapsed().as_secs_f64() * 1000.);
                r.caption.push((lit.clone(), after));
                r.caption_shown = Some(lit);
            }
        });
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .caption
            .iter()
            .map(|(lit, after)| format!("caption-lit buttons={lit} after-move-ms={after:.1}"))
            .collect();
        if self.presses == 0 {
            return lines;
        }
        let ms = |d: &Duration| format!("{:.2}", d.as_secs_f64() * 1000.);
        lines.extend([
            format!(
                "split-heading frames={} stale={} stale-ms={:.0}",
                self.head_frames, self.head_stale, self.head_stale_ms
            ),
            format!(
                "split-pdf frames={} stale={} stale-ms={:.0}",
                self.pdf_frames, self.pdf_stale, self.pdf_stale_ms
            ),
            format!(
                "split-live presses={} values={}",
                self.presses,
                self.live
                    .iter()
                    .map(|(e, p, r)| format!("{e}/{p}/{r}"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            format!(
                "split-frame-ms values={}",
                self.press_frames
                    .iter()
                    .map(ms)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ]);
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
    /// Each stroke drawn and committed, until an editor frame paints it.
    pub waiting: Vec<Waiting>,
    /// Each committed stroke once a frame painted it, in order.
    pub landed: Vec<Landed>,
}

/// A stroke committed at pen-up that no editor frame has painted yet.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Waiting {
    pub editor: EntityId,
    pub id: StrokeId,
    pub seq: u64,
    pub at: Instant,
    /// Editor frames painted since the commit.
    pub frames: u32,
    /// Whether a press came before a frame painted it.
    pub late: bool,
}

/// A committed stroke and the first editor frame that painted it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Landed {
    pub seq: u64,
    /// 1 when the first editor frame after the commit painted it, `None`
    /// when none did before the app quit.
    pub frames: Option<u32>,
    pub ms: f32,
    pub late: bool,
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

    /// A stroke drawn by hand was committed at pen-up.
    pub fn committed(cx: &mut App, editor: EntityId, id: StrokeId, seq: u64) {
        if !cx.has_global::<InkReport>() {
            return;
        }
        cx.global_mut::<InkReport>().waiting.push(Waiting {
            editor,
            id,
            seq,
            at: Instant::now(),
            frames: 0,
            late: false,
        });
    }

    /// A frame of `editor` painted the strokes `painted` says it did.
    pub fn painted_strokes(cx: &mut App, editor: EntityId, painted: impl Fn(StrokeId) -> bool) {
        if cx.has_global::<InkReport>() {
            cx.global_mut::<InkReport>().frame_of(editor, painted);
        }
    }

    /// Counts a frame of `editor` for each stroke it waits on, and lands
    /// those the frame painted. Other editors' strokes wait on.
    fn frame_of(&mut self, editor: EntityId, painted: impl Fn(StrokeId) -> bool) {
        let mut landed = vec![];
        self.waiting.retain_mut(|waiting| {
            if waiting.editor != editor {
                return true;
            }
            waiting.frames += 1;
            if !painted(waiting.id) {
                return true;
            }
            landed.push(Landed {
                seq: waiting.seq,
                frames: Some(waiting.frames),
                ms: waiting.at.elapsed().as_secs_f32() * 1000.,
                late: waiting.late,
            });
            false
        });
        self.landed.extend(landed);
    }

    /// A press reached an editor: every stroke still waiting is late.
    pub fn pressed(cx: &mut App) {
        if !cx.has_global::<InkReport>() {
            return;
        }
        for waiting in &mut cx.global_mut::<InkReport>().waiting {
            waiting.late = true;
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
        let never = self.waiting.iter().map(|waiting| Landed {
            seq: waiting.seq,
            frames: None,
            ms: waiting.at.elapsed().as_secs_f32() * 1000.,
            late: waiting.late,
        });
        for landed in self.landed.iter().copied().chain(never) {
            lines.push(format!(
                "ink-landed seq={} frames={} ms={:.1} late={}",
                landed.seq,
                landed.frames.map_or("never".to_owned(), |n| n.to_string()),
                landed.ms,
                if landed.late { "yes" } else { "no" },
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
    /// Each settled frame's image boxes that differ from the ones before
    /// them, with the snapshot they print under.
    pub images: Vec<(usize, Vec<CanvasImageLine>)>,
    /// The connection handles each settled frame shows, when they differ
    /// from the ones before, with the snapshot they print under, so a check
    /// sees them stay or hide as the pointer moves.
    pub connectors: Vec<(usize, ConnectorsLine)>,
}

/// The boxes that show the handles a connection starts from, each with
/// where its top, right, bottom, and left handle is drawn, in canvas units,
/// and the box and side a connection being made would land on.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ConnectorsLine {
    pub boxes: Vec<(u64, [[f32; 2]; 4])>,
    pub target: Option<(u64, Option<&'static str>)>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CanvasImageLine {
    pub box_seq: u64,
    pub block: usize,
    pub size: [f32; 2],
    /// The first 8 hex digits of its file's hash.
    pub hash: String,
    pub paint: &'static str,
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
    /// In seq order.
    pub connections: Vec<ConnectionLine>,
    /// The seq of the picked connection.
    pub picked_line: Option<u64>,
    /// Each box with a border, by seq, and its colour.
    pub borders: Vec<(u64, &'static str)>,
}

/// One connection as a settled canvas frame shows it, in canvas units.
#[derive(Clone, PartialEq, Debug)]
pub struct ConnectionLine {
    pub seq: u64,
    /// The box's seq, the side, and the arrowhead at each end.
    pub from: (u64, &'static str, &'static str),
    pub to: (u64, &'static str, &'static str),
    pub tint: &'static str,
    pub label: String,
    /// Where the curve leaves its first box and enters its second.
    pub start: [f32; 2],
    pub end: [f32; 2],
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
    /// Left, top, right, and bottom of the outline its border and its pick
    /// draw, and of each card's frame in it.
    pub outline: [f32; 4],
    pub cards: Vec<[f32; 4]>,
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

    pub fn observe_connectors(cx: &mut App, connectors: ConnectorsLine) {
        if !cx.has_global::<CanvasReport>() {
            return;
        }
        let report = cx.global_mut::<CanvasReport>();
        let Some(snapshot) = report.snapshots.len().checked_sub(1) else {
            return;
        };
        let last = report.connectors.last().map(|(_, last)| last);
        let changed = match last {
            Some(last) => *last != connectors,
            None => connectors != ConnectorsLine::default(),
        };
        if changed {
            report.connectors.push((snapshot, connectors));
        }
    }

    pub fn observe_images(cx: &mut App, images: Vec<CanvasImageLine>) {
        if !cx.has_global::<CanvasReport>() {
            return;
        }
        let report = cx.global_mut::<CanvasReport>();
        let Some(snapshot) = report.snapshots.len().checked_sub(1) else {
            return;
        };
        let last = report.images.last().map_or(&[][..], |(_, last)| &last[..]);
        if last != &images[..] {
            report.images.push((snapshot, images));
        }
    }

    /// A header line per snapshot, counted from 1, then one line per box
    /// in block order when the boxes differ from the last snapshot that
    /// printed them, and one line per stroke in seq order when the strokes
    /// do. Kinds are named as `dump` names them. A caret prints as
    /// `block:offset-block:offset`, anchor first, the pick as box seqs and
    /// stroke seqs, and the IME as its length, its selected range, and its
    /// composition. `-` is none. A stroke prints its anchor, the origin it
    /// resolves to, and its points' bounds there. A box holding a card
    /// prints its outline and its cards' frames after it. The connection
    /// handles print under the snapshot they first showed in, each time
    /// they change, but not before they first show.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        let mut printed: Option<&[BoxLine]> = None;
        let mut printed_strokes: Option<&[StrokeLine]> = None;
        let mut printed_lines: Option<Wiring> = None;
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
            let wired = (&s.connections[..], s.picked_line, &s.borders[..]);
            if printed_lines != Some(wired) {
                if !(s.connections.is_empty() && s.borders.is_empty() && printed_lines.is_none()) {
                    lines.push(format!(
                        "canvas-wiring connections={} picked={} borders={}",
                        s.connections.len(),
                        s.picked_line.map_or("-".to_owned(), |seq| seq.to_string()),
                        s.borders
                            .iter()
                            .map(|(seq, tint)| format!("{seq}:{tint}"))
                            .collect::<Vec<_>>()
                            .join(",")
                    ));
                    lines.extend(s.connections.iter().map(connection_line));
                }
                printed_lines = Some(wired);
            }
            for (_, shown) in self.connectors.iter().filter(|(at, _)| *at == n) {
                lines.extend(connector_lines(shown));
            }
            for (_, images) in self.images.iter().filter(|(at, _)| *at == n) {
                lines.extend(images.iter().map(|i| {
                    let [w, h] = i.size;
                    format!(
                        "canvas-image box={} block={} w={w:.2} h={h:.2} hash={} paint={}",
                        i.box_seq, i.block, i.hash, i.paint
                    )
                }));
            }
        }
        lines
    }
}

/// What the wiring lines of a snapshot print from.
type Wiring<'a> = (&'a [ConnectionLine], Option<u64>, &'a [(u64, &'static str)]);

fn connection_line(c: &ConnectionLine) -> String {
    let [sx, sy] = c.start;
    let [ex, ey] = c.end;
    format!(
        "canvas-connection seq={} from={}:{}:{} to={}:{}:{} tint={} start={sx:.2},{sy:.2} \
         end={ex:.2},{ey:.2} label={:?}",
        c.seq, c.from.0, c.from.1, c.from.2, c.to.0, c.to.1, c.to.2, c.tint, c.label
    )
}

fn connector_lines(shown: &ConnectorsLine) -> Vec<String> {
    let seqs: Vec<String> = shown.boxes.iter().map(|(seq, _)| seq.to_string()).collect();
    let target = shown
        .target
        .map_or("-".to_owned(), |(seq, side)| match side {
            Some(side) => format!("{seq}:{side}"),
            None => seq.to_string(),
        });
    let mut lines = vec![format!(
        "canvas-connectors boxes={} target={target}",
        if seqs.is_empty() {
            "-".to_owned()
        } else {
            seqs.join(",")
        }
    )];
    lines.extend(shown.boxes.iter().map(|(seq, spots)| {
        let [t, r, b, l] = spots.map(|[x, y]| format!("{x:.2},{y:.2}"));
        format!("canvas-connector box={seq} top={t} right={r} bottom={b} left={l}")
    }));
    lines
}

fn edges_text([l, t, r, b]: [f32; 4]) -> String {
    format!("{l:.2},{t:.2},{r:.2},{b:.2}")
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
        .flat_map(|b| {
            let [x, y] = b.origin;
            let rows: Vec<String> = b
                .rows
                .iter()
                .map(|(kind, rows, widest)| format!("{}:{rows}:{widest:.2}", kind_name(*kind)))
                .collect();
            let line = format!(
                "canvas-box seq={} id={} origin={x:.2},{y:.2} width={:.2} height={:.2} blocks={}..{} rows={}",
                b.seq,
                b.id,
                b.width,
                b.height,
                b.blocks.start,
                b.blocks.end,
                rows.join(",")
            );
            let cards: Vec<String> = b.cards.iter().copied().map(edges_text).collect();
            let outline = (!cards.is_empty()).then(|| {
                format!(
                    "canvas-outline seq={} outline={} cards={}",
                    b.seq,
                    edges_text(b.outline),
                    cards.join(";")
                )
            });
            std::iter::once(line).chain(outline)
        })
        .collect()
}

fn kind_name(kind: BlockKind) -> String {
    let name = match kind {
        BlockKind::Paragraph => "p",
        BlockKind::Heading(HeadingLevel::One) => "h1",
        BlockKind::Heading(HeadingLevel::Two) => "h2",
        BlockKind::Heading(HeadingLevel::Three) => "h3",
        BlockKind::Bulleted => "bullet",
        BlockKind::Numbered => "number",
        BlockKind::Check { done: false } => "check",
        BlockKind::Check { done: true } => "done",
        BlockKind::Card => "card",
        BlockKind::Quote => "quote",
        BlockKind::Divider => "divider",
        BlockKind::Image { .. } => "image",
        BlockKind::NoteCard { .. } => "note-card",
        BlockKind::LinkCard => "link-card",
        BlockKind::Code(lang) => return format!("code:{}", lang.key()),
        BlockKind::Callout(callout) => {
            let fold = if callout.folded { "-" } else { "" };
            return format!("callout:{}{fold}", callout.look.key());
        }
        BlockKind::Table(table) => {
            let header = if table.header { "h" } else { "" };
            return format!("table:{}{header}", table.cols());
        }
    };
    name.to_owned()
}

/// Present only under `--report-focus`. Like `CanvasReport`, it keeps each
/// settled state of the Tasks page that differs from the one before, in
/// memory until quit, with the wall clock in ms when it was first drawn, so
/// a check can time a linger against the replay's steps.
#[derive(Default)]
pub struct FocusReport {
    pub tasks: Vec<(u128, TasksSnapshot)>,
    pub boards: Vec<(u128, BoardSnapshot)>,
    pub lines: Vec<(u128, LinesSnapshot)>,
    pub spaces: Vec<(u128, SpacesSnapshot)>,
    pub inbox: Vec<(u128, InboxSnapshot)>,
    pub linked: Vec<(u128, LinkedSnapshot)>,
    pub review: Vec<(u128, ReviewSnapshot)>,
    pub space_tags: Vec<(u128, SpaceTagsSnapshot)>,
    pub timer: Vec<(u128, TimerSnapshot)>,
    pub faces: Vec<(u128, FaceSnapshot)>,
    /// Where the Focus page put its card and its History line.
    pub focus_layout: Vec<(u128, FocusLayout)>,
    pub history: Vec<(u128, HistorySnapshot)>,
    pub search: Vec<(u128, SearchSnapshot)>,
    pub tabs: Vec<(u128, TabsSnapshot)>,
    pub session: Vec<(u128, SessionSnapshot)>,
    /// Per search whose answer was drawn: its query, from the keystroke
    /// reaching the field to the start of the frame after the one that drew
    /// the answer, and from the keystroke to the reply.
    pub search_latency: Vec<(u128, String, Duration, Duration)>,
    /// The verb that found an interval ended, each time the chime would
    /// play.
    pub sounds: Vec<(u128, &'static str)>,
    /// The verb, the title, and the line of each toast the app would show.
    pub toasts: Vec<(u128, &'static str, &'static str, &'static str)>,
    /// Each place calendars show, by its key: `tasks`, `focus`, or
    /// `settings`, with one line per thing it showed.
    pub calendars: Vec<(u128, CalendarSnapshot)>,
}

/// What one place showed of the calendars: `tasks` prints a line per event
/// in the day strips, `focus` the next event, `settings` each calendar and
/// the Google status.
#[derive(Clone, PartialEq, Debug)]
pub struct CalendarSnapshot {
    pub place: &'static str,
    pub lines: Vec<String>,
}

/// The tabs as the title bar last drew them: each tab's name, the active
/// one, the note to the side, what the content area shows (`note`, `new`,
/// or a page's key), and which pane holds the keys.
#[derive(Clone, PartialEq, Debug)]
pub struct TabsSnapshot {
    pub tabs: Vec<String>,
    pub active: usize,
    pub side: Option<String>,
    pub view: &'static str,
    pub keys: &'static str,
    /// Whether the notes bar shows.
    pub bar: bool,
    /// Each tab's accessible name, which says its pane while split.
    pub labels: Vec<String>,
}

/// The focus session as the title bar last drew it: whether one is on and
/// restricts what opens, the tabs it hid, and the message it shows.
#[derive(Clone, PartialEq, Debug)]
pub struct SessionSnapshot {
    pub run: &'static str,
    pub hidden: Vec<String>,
    pub blocked: Option<String>,
}

/// The clock when a time was read off it to be shown. It never sets two
/// snapshots apart, so a redraw of the same second adds no line.
#[derive(Clone, Copy, Debug)]
pub struct ReadAt(pub Timestamp);

impl PartialEq for ReadAt {
    fn eq(&self, _: &ReadAt) -> bool {
        true
    }
}

/// The timer as the ticker last showed it, on the Focus page and in the
/// window title.
#[derive(Clone, PartialEq, Debug)]
pub struct TimerSnapshot {
    pub state: &'static str,
    pub mode: &'static str,
    /// The running or paused phase, or the one `Waiting` waits for.
    pub phase: Option<&'static str>,
    pub shown: String,
    pub title: String,
    pub task: Option<String>,
    pub spaces: Vec<String>,
    /// Pomodoro focus intervals finished since the last long break.
    pub cycle: u8,
    /// When a running interval with a length reaches it.
    pub ends: Option<Timestamp>,
    pub read: ReadAt,
}

/// The time as the Focus page last drew it, which only a redraw of the
/// page changes, unlike the ticker's `TimerSnapshot`.
#[derive(Clone, PartialEq, Debug)]
pub struct FaceSnapshot {
    pub state: &'static str,
    pub shown: String,
}

/// The Focus page's layout, in logical pixels as laid out: its size, its
/// card's, and where the History line's top and bottom are, down from the
/// page's top, with the window's scale. Layout snaps edges to device pixels,
/// so off 100% these are fractions, each within one device pixel (1/scale)
/// of the whole pixel it was asked for. The card fills the page when the
/// line ends at the page's foot.
#[derive(Clone, PartialEq, Debug)]
pub struct FocusLayout {
    pub page: (f32, f32),
    pub card: (f32, f32),
    pub line_top: f32,
    pub line_bottom: f32,
    pub scale: f32,
}

/// The Focus page's history, newest day first.
#[derive(Clone, PartialEq, Debug)]
pub struct HistorySnapshot {
    pub days: Vec<HistoryDayLine>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct HistoryDayLine {
    pub heading: String,
    pub total: String,
    pub total_ms: i64,
    pub rows: Vec<HistoryRowLine>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct HistoryRowLine {
    /// The time of day it started.
    pub time: String,
    pub focused: String,
    pub worked_ms: i64,
    pub mode: &'static str,
    pub ending: &'static str,
    pub task: Option<String>,
    /// Each Space chip's title and whether that Space is in the Trash.
    pub spaces: Vec<(String, bool)>,
}

/// The open editor's checklist lines in view, as one frame drew them.
#[derive(Clone, PartialEq, Debug)]
pub struct LinesSnapshot {
    pub space: String,
    /// The caret's block index and byte offset.
    pub caret: Option<(usize, u32)>,
    /// The lines showing the task button, by block index.
    pub buttons: Vec<usize>,
    /// The tracked lines showing the task mark.
    pub marks: Vec<MarkLine>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct MarkLine {
    pub block: usize,
    pub task: String,
    pub done: bool,
}

/// The Spaces list or the Trash as one frame drew it.
#[derive(Clone, PartialEq, Debug)]
pub struct SpacesSnapshot {
    /// Whether the notes bar lists the Trash.
    pub trash: bool,
    /// How many notes the Trash holds.
    pub trashed: usize,
    /// The bar's order: `opened`, `changed`, `created`, or `name`.
    pub sort: &'static str,
    /// The rest of the filter, as `kind=- favorites=false scratch=false
    /// query=""`.
    pub filter: String,
    /// Each filter chip's tag name, whether it is picked, and its colour.
    pub tags: Vec<(String, bool, &'static str)>,
    /// The listed Spaces, in order.
    pub rows: Vec<SpaceRowLine>,
    /// What the list says in place of rows, when it lists none.
    pub empty: Option<&'static str>,
    /// The open popover or field, such as `menu:"Work"`, `manage`,
    /// `rename:"Work"`, or `delete:"Work":3` with how many Spaces carry
    /// the tag. A row's are `row-menu:"Plan":rename,star,tags,keep-copy,beside,trash` with
    /// its items in order, `row-rename:"Plan"`, and `row-tags:"Plan"`.
    /// `-` is none.
    pub popover: String,
    /// The row's tag picker's query and its rows, each with whether it
    /// shows checked, while it is open.
    pub picker: Option<(String, Vec<(String, bool)>)>,
    /// What the line under the filter row says, such as what a merge
    /// merged.
    pub notice: String,
    /// The page's control that has the keys, such as `tab:all` or
    /// `tag:"Work"`. `-` is none of them.
    pub focus: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SpaceRowLine {
    pub title: String,
    /// `page` or `space`.
    pub kind: &'static str,
    pub star: bool,
    /// The tag names the row shows, in the order it shows them.
    pub tags: Vec<String>,
    /// Whether a task or a session links to the note.
    pub linked: bool,
}

/// The open Space's star and tag row as one frame drew them.
#[derive(Clone, PartialEq, Debug)]
pub struct SpaceTagsSnapshot {
    pub space: String,
    /// Whether the Space shows the star and the tag row, which the Inbox
    /// doesn't.
    pub row: bool,
    pub star: bool,
    pub tags: Vec<String>,
    /// The tag picker's query and its rows, each with whether it shows
    /// checked, while it is open.
    pub picker: Option<(String, Vec<(String, bool)>)>,
    /// As `SpacesSnapshot::focus`, with `title`, `editor`, and `picker`,
    /// and the details panel's fields, `details-name`, `details-add`, and
    /// `details-value`.
    pub focus: String,
    /// Its other names and its details, each `key: value`, which a line of
    /// their own shows when there are any.
    pub names: Vec<String>,
    pub details: Vec<String>,
}

/// The open Inbox as one frame drew it.
#[derive(Clone, PartialEq, Debug)]
pub struct InboxSnapshot {
    /// Every capture the Inbox holds, in order.
    pub captures: Vec<CaptureLine>,
    /// The captures showing their button, each by the block it sits on,
    /// which is the capture's last.
    pub buttons: Vec<usize>,
    /// The open menu: the block it is pinned to, the time its first line
    /// says, and whether it shows the Space picker in place of its items.
    pub menu: Option<(usize, String, bool)>,
    /// The rows the Space picker lists, each with its title and what tells
    /// it apart, and how many more match.
    pub picks: Vec<(String, String)>,
    pub more: usize,
    /// What the foot says the last action did, empty when it says nothing.
    pub status: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CaptureLine {
    pub blocks: std::ops::Range<usize>,
    /// When it was made, in ms. `None` for a block stored without a time.
    pub at: Option<i64>,
    /// Its first line.
    pub text: String,
}

/// The open Space's Linked button and panel.
#[derive(Clone, PartialEq, Debug)]
pub struct LinkedSnapshot {
    pub space: String,
    /// What the header button counts, 0 while it is hidden.
    pub count: usize,
    pub open: bool,
    /// The panel's tasks with their done state, while it is open.
    pub tasks: Vec<(String, bool)>,
    /// The panel's ended sessions, newest first, while it is open.
    pub sessions: Vec<LinkedSessionLine>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct LinkedSessionLine {
    /// The day and the time of day it started, such as `Today 14:05`.
    pub when: String,
    pub focused: String,
    pub mode: &'static str,
    pub task: Option<String>,
}

/// The open Space's Review button and what the review overlay shows.
#[derive(Clone, PartialEq, Debug)]
pub struct ReviewSnapshot {
    pub space: String,
    /// What the Review button counts, 0 while it is hidden.
    pub cards: usize,
    pub shows: ReviewShows,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ReviewShows {
    Closed,
    Question(ReviewProgress),
    Answer(ReviewProgress),
    Done { total: u32, needed_again: u32 },
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReviewProgress {
    pub question: String,
    pub left: u32,
    pub again: u32,
    pub total: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct TasksSnapshot {
    pub view: TasksView,
    /// All's Done group: whether it is open, and how many tasks it holds.
    pub done_group: Option<(bool, usize)>,
    /// The title the status line offers to bring back.
    pub undo: Option<String>,
    /// The row shown from elsewhere, while it is highlighted.
    pub highlight: Option<usize>,
    /// The visible rows, in order, the Done group's last.
    pub rows: Vec<TaskLine>,
    /// Upcoming's faded next times of repeating tasks, by day.
    pub faded: Vec<FadedLine>,
    /// The checks of repeating tasks the open Done group lists, latest first.
    pub completions: Vec<CompletionLine>,
    /// Why the open row menu can't offer a repeat.
    pub refused: Option<String>,
}

/// A board column as drawn: its name, whether it counts as done, and its
/// cards top to bottom with whether each is checked.
/// A column's name, whether it is done, and each card shown: its title,
/// whether it is checked, and what its face shows besides.
pub type BoardColumnLine = (String, bool, Vec<(String, bool, String)>);

/// The Tasks page's board as it was drawn.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct BoardSnapshot {
    /// Each column left to right.
    pub columns: Vec<BoardColumnLine>,
    /// What the status line offers to take back.
    pub undo: Option<String>,
    /// The column whose delete question is open.
    pub deleting: Option<String>,
}

/// A later time of a repeating task, which is no row of its own.
#[derive(Clone, PartialEq, Debug)]
pub struct FadedLine {
    pub heading: Option<String>,
    pub title: String,
    pub day: Day,
}

/// One check of a repeating task in the Done group.
#[derive(Clone, PartialEq, Debug)]
pub struct CompletionLine {
    pub title: String,
    pub day: Day,
    /// Whether its box takes the check back.
    pub undoable: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct TaskLine {
    /// Upcoming's day heading over the row, or "Done".
    pub heading: Option<String>,
    pub title: String,
    pub done: bool,
    pub due: Option<Day>,
    pub overdue: bool,
    /// Joined to a checklist line.
    pub line: bool,
    /// Joined to a line in a trashed Space, so it can't change.
    pub read_only: bool,
    /// Each chip's Space title and whether that Space is in the Trash.
    pub links: Vec<(String, bool)>,
    /// The time worked beside the estimate, such as "25 of 40 min".
    pub estimate: Option<String>,
    /// How the task repeats, in words.
    pub repeat: Option<String>,
}

/// The `Ctrl+K` search as one frame drew it.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SearchSnapshot {
    pub open: bool,
    /// What the field holds.
    pub query: String,
    /// The query the rows answer, `None` while they are the recent Spaces.
    /// It lags `query` while a search is on its way.
    pub shows: Option<String>,
    pub selected: Option<usize>,
    pub rows: Vec<SearchRowLine>,
    /// What the list says in place of rows, when it lists none.
    pub empty: Option<String>,
    /// The tag suggestions shown in the rows' place, by name.
    pub tags: Vec<String>,
    /// The suggestion `Enter` takes, `None` while none shows.
    pub tag_selected: Option<usize>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SearchRowLine {
    /// `pages`, `canvas`, `inbox`, or `task`.
    pub kind: &'static str,
    pub id: String,
    pub title: String,
    /// `title`, `block:<id>`, or `-` for a recent Space.
    pub at: String,
    /// The hit's snippet with each matched run in brackets.
    pub snippet: Option<String>,
}

impl Global for FocusReport {}

/// The wall clock, which the replay's step lines print too.
pub fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

impl FocusReport {
    pub fn observe_tasks(cx: &mut App, snapshot: TasksSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().tasks, snapshot);
        }
    }

    pub fn observe_board(cx: &mut App, snapshot: BoardSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().boards, snapshot);
        }
    }

    pub fn observe_lines(cx: &mut App, snapshot: LinesSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().lines, snapshot);
        }
    }

    pub fn observe_spaces(cx: &mut App, snapshot: SpacesSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().spaces, snapshot);
        }
    }

    pub fn observe_inbox(cx: &mut App, snapshot: InboxSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().inbox, snapshot);
        }
    }

    pub fn observe_linked(cx: &mut App, snapshot: LinkedSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().linked, snapshot);
        }
    }

    pub fn observe_review(cx: &mut App, snapshot: ReviewSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().review, snapshot);
        }
    }

    pub fn observe_space_tags(cx: &mut App, snapshot: SpaceTagsSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().space_tags, snapshot);
        }
    }

    pub fn observe_timer(cx: &mut App, snapshot: TimerSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().timer, snapshot);
        }
    }

    pub fn observe_face(cx: &mut App, snapshot: FaceSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().faces, snapshot);
        }
    }

    pub fn observe_focus_layout(cx: &mut App, layout: FocusLayout) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().focus_layout, layout);
        }
    }

    pub fn observe_history(cx: &mut App, snapshot: HistorySnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().history, snapshot);
        }
    }

    pub fn observe_tabs(cx: &mut App, snapshot: impl FnOnce() -> TabsSnapshot) {
        if cx.has_global::<FocusReport>() {
            let snapshot = snapshot();
            keep_changed(&mut cx.global_mut::<FocusReport>().tabs, snapshot);
        }
    }

    /// Keeps a place's calendar lines when they differ from that place's
    /// last ones.
    pub fn observe_calendars(cx: &mut App, snapshot: CalendarSnapshot) {
        if cx.has_global::<FocusReport>() {
            let kept = &mut cx.global_mut::<FocusReport>().calendars;
            let last = kept.iter().rev().find(|(_, s)| s.place == snapshot.place);
            if last.map(|(_, s)| s) != Some(&snapshot) {
                kept.push((unix_ms(), snapshot));
            }
        }
    }

    pub fn observe_session(cx: &mut App, snapshot: SessionSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().session, snapshot);
        }
    }

    pub fn observe_search(cx: &mut App, snapshot: SearchSnapshot) {
        if cx.has_global::<FocusReport>() {
            keep_changed(&mut cx.global_mut::<FocusReport>().search, snapshot);
        }
    }

    pub fn search_latency(cx: &mut App, query: String, drawn: Duration, replied: Duration) {
        if cx.has_global::<FocusReport>() {
            cx.global_mut::<FocusReport>()
                .search_latency
                .push((unix_ms(), query, drawn, replied));
        }
    }

    pub fn sound(cx: &mut App, verb: &'static str) {
        if cx.has_global::<FocusReport>() {
            cx.global_mut::<FocusReport>()
                .sounds
                .push((unix_ms(), verb));
        }
    }

    pub fn toast(cx: &mut App, verb: &'static str, title: &'static str, body: &'static str) {
        if cx.has_global::<FocusReport>() {
            cx.global_mut::<FocusReport>()
                .toasts
                .push((unix_ms(), verb, title, body));
        }
    }

    /// A header line per snapshot, counted from 1, then a line per row and
    /// a line per chip under it. Titles are quoted as Rust quotes them, and
    /// a day prints as `YYYY-MM-DD`. `-` is none.
    ///
    /// The search prints `search snapshot= open= query= shows= selected=
    /// rows= empty= tags= tag-selected=`, where `shows` is the query the
    /// rows answer, which lags `query` while a search is on its way and is
    /// `-` while the rows are the recent Spaces. A `search-row ix= kind= id=
    /// title= at= snippet=` line follows per row: `kind` is `pages`,
    /// `canvas`, `inbox`, or `task`, `at` is `title`, `block:<id>`, or `-`
    /// for a recent Space, and the snippet puts each matched run in
    /// brackets. `tags` counts the tag suggestions shown in the rows'
    /// place, each on a `search-tag ix= name= selected=` line.
    /// Then one `search-latency-ms query= ms= reply-ms=` line per search
    /// whose answer was drawn: `ms` from the keystroke reaching the field
    /// to the start of the frame after the one that drew the answer, as
    /// `edit-latency` is timed, and `reply-ms` from the keystroke to the
    /// store's reply. A search a newer one replaced before its reply came
    /// prints no line.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        let or_dash = |text: &Option<String>| {
            text.as_ref()
                .map_or("-".to_owned(), |text| format!("{text:?}"))
        };
        for (n, (at, s)) in self.tasks.iter().enumerate() {
            let group = match s.done_group {
                None => "-".to_owned(),
                Some((open, count)) => {
                    format!("{}:{count}", if open { "open" } else { "closed" })
                }
            };
            let undo = s.undo.as_ref().map_or("-".to_owned(), |t| format!("{t:?}"));
            let highlight = s.highlight.map_or("-".to_owned(), |ix| ix.to_string());
            lines.push(format!(
                "tasks snapshot={} view={} rows={} done-group={group} undo={undo} \
                 highlight={highlight} unix-ms={at}",
                n + 1,
                s.view.key(),
                s.rows.len(),
            ));
            for (ix, row) in s.rows.iter().enumerate() {
                let heading = row
                    .heading
                    .as_ref()
                    .map_or("-".to_owned(), |h| format!("{h:?}"));
                let due = row.due.map_or("-".to_owned(), |due| {
                    let (y, m, d) = due.civil();
                    format!("{y:04}-{m:02}-{d:02}")
                });
                lines.push(format!(
                    "task-row ix={ix} heading={heading} title={:?} done={} due={due} overdue={} \
                     line={} read-only={} links={}",
                    row.title,
                    row.done,
                    row.overdue,
                    row.line,
                    row.read_only,
                    row.links.len()
                ));
                for (space, trashed) in &row.links {
                    lines.push(format!(
                        "task-link row={ix} space={space:?} trashed={trashed}"
                    ));
                }
                if row.estimate.is_some() || row.repeat.is_some() {
                    lines.push(format!(
                        "task-plan row={ix} estimate={} repeat={}",
                        or_dash(&row.estimate),
                        or_dash(&row.repeat)
                    ));
                }
            }
            let date = |day: Day| {
                let (y, m, d) = day.civil();
                format!("{y:04}-{m:02}-{d:02}")
            };
            for (ix, faded) in s.faded.iter().enumerate() {
                lines.push(format!(
                    "task-faded ix={ix} heading={} title={:?} day={}",
                    or_dash(&faded.heading),
                    faded.title,
                    date(faded.day)
                ));
            }
            for (ix, done) in s.completions.iter().enumerate() {
                lines.push(format!(
                    "task-completion ix={ix} title={:?} day={} undoable={}",
                    done.title,
                    date(done.day),
                    done.undoable
                ));
            }
            if let Some(reason) = &s.refused {
                lines.push(format!("task-menu refused={reason:?}"));
            }
        }
        for (n, (at, s)) in self.boards.iter().enumerate() {
            lines.push(format!(
                "board snapshot={} columns={} undo={} deleting={} unix-ms={at}",
                n + 1,
                s.columns.len(),
                or_dash(&s.undo),
                or_dash(&s.deleting),
            ));
            for (ix, (title, done, cards)) in s.columns.iter().enumerate() {
                lines.push(format!(
                    "board-column ix={ix} title={title:?} done={done} cards={}",
                    cards.len()
                ));
                for (k, (card, checked, face)) in cards.iter().enumerate() {
                    lines.push(format!(
                        "board-card column={ix} ix={k} title={card:?} done={checked} face={face:?}"
                    ));
                }
            }
        }
        for (n, (at, s)) in self.lines.iter().enumerate() {
            let caret = s.caret.map_or("-".to_owned(), |(block, offset)| {
                format!("{block}:{offset}")
            });
            let buttons = match &s.buttons[..] {
                [] => "-".to_owned(),
                blocks => blocks
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            };
            lines.push(format!(
                "space-lines snapshot={} space={:?} caret={caret} buttons={buttons} marks={} \
                 unix-ms={at}",
                n + 1,
                s.space,
                s.marks.len()
            ));
            for mark in &s.marks {
                lines.push(format!(
                    "line-mark block={} task={:?} done={}",
                    mark.block, mark.task, mark.done
                ));
            }
        }
        for (n, (at, s)) in self.spaces.iter().enumerate() {
            let picker = s
                .picker
                .as_ref()
                .map_or("-".to_owned(), |(query, _)| format!("{query:?}"));
            lines.push(format!(
                "spaces-list snapshot={} view={} rows={} trashed={} sort={} {} \
                 picked={} popover={} picker={picker} notice={:?} empty={} focus={} unix-ms={at}",
                n + 1,
                if s.trash { "trash" } else { "spaces" },
                s.rows.len(),
                s.trashed,
                s.sort,
                s.filter,
                s.tags.iter().filter(|(_, picked, _)| *picked).count(),
                s.popover,
                s.notice,
                s.empty.map_or("-".to_owned(), |empty| format!("{empty:?}")),
                s.focus,
            ));
            for (ix, (name, picked, color)) in s.tags.iter().enumerate() {
                lines.push(format!(
                    "spaces-tag ix={ix} name={name:?} picked={picked} color={color}"
                ));
            }
            for (ix, row) in s.rows.iter().enumerate() {
                lines.push(format!(
                    "spaces-row ix={ix} title={:?} kind={} star={} tags={:?} linked={}",
                    row.title, row.kind, row.star, row.tags, row.linked
                ));
            }
            for (ix, (title, checked)) in s.picker.iter().flat_map(|(_, rows)| rows).enumerate() {
                lines.push(format!(
                    "spaces-pick ix={ix} title={title:?} checked={checked}"
                ));
            }
        }
        for (n, (at, s)) in self.space_tags.iter().enumerate() {
            let picker = s
                .picker
                .as_ref()
                .map_or("-".to_owned(), |(query, _)| format!("{query:?}"));
            lines.push(format!(
                "space-tags snapshot={} space={:?} row={} star={} picker={picker} focus={} \
                 tags={:?} unix-ms={at}",
                n + 1,
                s.space,
                s.row,
                s.star,
                s.focus,
                s.tags,
            ));
            if !s.names.is_empty() || !s.details.is_empty() {
                lines.push(format!(
                    "space-details snapshot={} names={:?} details={:?} unix-ms={at}",
                    n + 1,
                    s.names,
                    s.details,
                ));
            }
            for (ix, (title, checked)) in s.picker.iter().flat_map(|(_, rows)| rows).enumerate() {
                lines.push(format!(
                    "tag-pick ix={ix} title={title:?} checked={checked}"
                ));
            }
        }
        for (n, (at, s)) in self.inbox.iter().enumerate() {
            let buttons = match &s.buttons[..] {
                [] => "-".to_owned(),
                blocks => blocks
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            };
            let (menu, time, picker) = match &s.menu {
                None => ("-".to_owned(), "", false),
                Some((block, time, picker)) => (block.to_string(), time.as_str(), *picker),
            };
            lines.push(format!(
                "inbox snapshot={} captures={} button={buttons} menu={menu} time={time:?} \
                 picker={picker} status={:?} unix-ms={at}",
                n + 1,
                s.captures.len(),
                s.status
            ));
            for (ix, (title, detail)) in s.picks.iter().enumerate() {
                lines.push(format!("pick ix={ix} title={title:?} detail={detail:?}"));
            }
            if s.more > 0 {
                lines.push(format!("pick-more count={}", s.more));
            }
            for (ix, capture) in s.captures.iter().enumerate() {
                lines.push(format!(
                    "capture ix={ix} blocks={}..{} at={} text={:?}",
                    capture.blocks.start,
                    capture.blocks.end,
                    capture.at.map_or("-".to_owned(), |at| at.to_string()),
                    capture.text
                ));
            }
        }
        for (n, (at, s)) in self.review.iter().enumerate() {
            let (state, question, left, again, total) = match &s.shows {
                ReviewShows::Closed => ("closed", None, 0, 0, 0),
                ReviewShows::Question(p) => {
                    ("question", Some(&p.question), p.left, p.again, p.total)
                }
                ReviewShows::Answer(p) => ("answer", Some(&p.question), p.left, p.again, p.total),
                ReviewShows::Done {
                    total,
                    needed_again,
                } => ("done", None, 0, *needed_again, *total),
            };
            lines.push(format!(
                "review snapshot={} space={:?} cards={} state={state} question={} left={left} \
                 again={again} total={total} unix-ms={at}",
                n + 1,
                s.space,
                s.cards,
                question.map_or("-".to_owned(), |q| format!("{q:?}")),
            ));
        }
        for (n, (at, s)) in self.tabs.iter().enumerate() {
            lines.push(format!(
                "tabs snapshot={} view={} tabs=[{}] active={} side={} keys={} bar={} unix-ms={at}",
                n + 1,
                s.view,
                s.tabs
                    .iter()
                    .map(|name| format!("{name:?}"))
                    .collect::<Vec<_>>()
                    .join(","),
                s.active,
                s.side
                    .as_ref()
                    .map_or("-".to_owned(), |side| format!("{side:?}")),
                s.keys,
                if s.bar { "open" } else { "closed" },
            ));
            lines.push(format!(
                "tab-labels snapshot={} labels=[{}] unix-ms={at}",
                n + 1,
                s.labels
                    .iter()
                    .map(|name| format!("{name:?}"))
                    .collect::<Vec<_>>()
                    .join(","),
            ));
        }
        for (n, (at, s)) in self.session.iter().enumerate() {
            lines.push(format!(
                "session snapshot={} run={} hidden=[{}] blocked={} unix-ms={at}",
                n + 1,
                s.run,
                s.hidden
                    .iter()
                    .map(|name| format!("{name:?}"))
                    .collect::<Vec<_>>()
                    .join(","),
                s.blocked
                    .as_ref()
                    .map_or("-".to_owned(), |text| format!("{text:?}")),
            ));
        }
        for (n, (at, s)) in self.linked.iter().enumerate() {
            lines.push(format!(
                "linked snapshot={} space={:?} count={} open={} unix-ms={at}",
                n + 1,
                s.space,
                s.count,
                s.open
            ));
            for (ix, (title, done)) in s.tasks.iter().enumerate() {
                lines.push(format!("linked-task ix={ix} title={title:?} done={done}"));
            }
            for (ix, session) in s.sessions.iter().enumerate() {
                lines.push(format!(
                    "linked-session ix={ix} when={:?} focused={:?} mode={} task={}",
                    session.when,
                    session.focused,
                    session.mode,
                    session
                        .task
                        .as_ref()
                        .map_or("-".to_owned(), |t| format!("{t:?}"))
                ));
            }
        }
        let quoted =
            |text: &Option<String>| text.as_ref().map_or("-".to_owned(), |t| format!("{t:?}"));
        for (n, (at, s)) in self.timer.iter().enumerate() {
            lines.push(format!(
                "timer snapshot={} state={} mode={} phase={} shown={} title={:?} task={} \
                 spaces={} cycle={} ends={} clock={} unix-ms={at}",
                n + 1,
                s.state,
                s.mode,
                s.phase.unwrap_or("-"),
                s.shown,
                s.title,
                quoted(&s.task),
                s.spaces.len(),
                s.cycle,
                s.ends
                    .map_or("-".to_owned(), |ends| ends.as_millis().to_string()),
                s.read.0.as_millis(),
            ));
            for space in &s.spaces {
                lines.push(format!("timer-pick space={space:?}"));
            }
        }
        for (n, (at, s)) in self.faces.iter().enumerate() {
            lines.push(format!(
                "focus-face snapshot={} state={} shown={} unix-ms={at}",
                n + 1,
                s.state,
                s.shown
            ));
        }
        for (at, l) in &self.focus_layout {
            lines.push(format!(
                "focus-layout page={:.2}x{:.2} card={:.2}x{:.2} line-top={:.2} line-bottom={:.2} \
                 scale={:.2} unix-ms={at}",
                l.page.0, l.page.1, l.card.0, l.card.1, l.line_top, l.line_bottom, l.scale
            ));
        }
        for (n, (at, s)) in self.history.iter().enumerate() {
            let rows: usize = s.days.iter().map(|day| day.rows.len()).sum();
            lines.push(format!(
                "history snapshot={} days={} rows={rows} unix-ms={at}",
                n + 1,
                s.days.len()
            ));
            let mut row_ix = 0;
            for (ix, day) in s.days.iter().enumerate() {
                lines.push(format!(
                    "history-day ix={ix} heading={:?} total={:?} total-ms={} rows={}",
                    day.heading,
                    day.total,
                    day.total_ms,
                    day.rows.len()
                ));
                for row in &day.rows {
                    lines.push(format!(
                        "history-row ix={row_ix} day={ix} time={} focused={:?} worked-ms={} \
                         mode={} ending={} task={} links={}",
                        row.time,
                        row.focused,
                        row.worked_ms,
                        row.mode,
                        row.ending,
                        quoted(&row.task),
                        row.spaces.len()
                    ));
                    for (space, trashed) in &row.spaces {
                        lines.push(format!(
                            "history-link row={row_ix} space={space:?} trashed={trashed}"
                        ));
                    }
                    row_ix += 1;
                }
            }
        }
        for (n, (at, s)) in self.search.iter().enumerate() {
            lines.push(format!(
                "search snapshot={} open={} query={:?} shows={} selected={} rows={} empty={} \
                 tags={} tag-selected={} unix-ms={at}",
                n + 1,
                s.open,
                s.query,
                quoted(&s.shows),
                s.selected.map_or("-".to_owned(), |ix| ix.to_string()),
                s.rows.len(),
                quoted(&s.empty),
                s.tags.len(),
                s.tag_selected.map_or("-".to_owned(), |ix| ix.to_string()),
            ));
            for (ix, name) in s.tags.iter().enumerate() {
                lines.push(format!(
                    "search-tag ix={ix} name={name:?} selected={}",
                    s.tag_selected == Some(ix)
                ));
            }
            for (ix, row) in s.rows.iter().enumerate() {
                lines.push(format!(
                    "search-row ix={ix} kind={} id={} title={:?} at={} snippet={}",
                    row.kind,
                    row.id,
                    row.title,
                    row.at,
                    quoted(&row.snippet)
                ));
            }
        }
        let ms = |d: &Duration| d.as_secs_f64() * 1000.0;
        for (at, query, drawn, replied) in &self.search_latency {
            lines.push(format!(
                "search-latency-ms query={query:?} ms={:.2} reply-ms={:.2} unix-ms={at}",
                ms(drawn),
                ms(replied)
            ));
        }
        for (at, verb) in &self.sounds {
            lines.push(format!("sound verb={verb} unix-ms={at}"));
        }
        for (at, verb, title, body) in &self.toasts {
            lines.push(format!(
                "toast verb={verb} title={title:?} body={body:?} unix-ms={at}"
            ));
        }
        for (n, (at, s)) in self.calendars.iter().enumerate() {
            lines.push(format!(
                "calendars snapshot={} place={} lines={} unix-ms={at}",
                n + 1,
                s.place,
                s.lines.len()
            ));
            for line in &s.lines {
                lines.push(format!("calendar-{} {line}", s.place));
            }
        }
        lines
    }
}

/// What `--report-float` keeps of the floating companion until quit, with
/// the wall clock in ms when each was first seen. A snapshot is kept when
/// it differs from the one before. Events, captures, and foreground
/// returns are kept each time.
#[derive(Default)]
pub struct FloatReport {
    pub states: Vec<(u128, FloatSnapshot)>,
    pub icon: Vec<(u128, IconSnapshot)>,
    pub faces: Vec<(u128, FloatFace)>,
    pub events: Vec<(u128, &'static str)>,
    /// The outcome and the text of each capture the popup sent.
    pub captures: Vec<(u128, &'static str, String)>,
    /// What the companion did with the foreground as it closed, and whether
    /// Windows agreed, `None` when it asked nothing of Windows.
    pub foreground: Vec<(u128, &'static str, Option<bool>)>,
    /// Each event the controller did nothing with, and why.
    pub ignored: Vec<(u128, &'static str, &'static str)>,
    /// Each state of the companion's bar that differed from the one before.
    pub bars: Vec<(u128, BarSnapshot)>,
    /// What each save from the bar wrote, and where.
    pub saved: Vec<(u128, SavedLine)>,
    /// Each width the disc's window asked for, in logical pixels: wider
    /// than the disc while the pill shows.
    pub icon_widths: Vec<(u128, u16)>,
    /// Each change in whether the disc is lit, at full opacity, as it is
    /// while the pointer is on it, a press or drag holds it, or the bar is
    /// open; dimmed otherwise.
    pub icon_lit: Vec<(u128, bool)>,
}

/// The companion's bar as a frame drew it, in logical pixels, and its
/// window's shape in physical ones.
#[derive(Clone, PartialEq, Debug)]
pub struct BarSnapshot {
    /// `capture`, `timer`, or `confirm`.
    pub view: &'static str,
    /// The quick type's key.
    pub kind: &'static str,
    pub width: u32,
    pub height: u32,
    /// Whether the hint line shows.
    pub hints: bool,
    /// `none`, `types`, or `dest`.
    pub menu: &'static str,
    /// What the destination chip names, `-` with none.
    pub dest: String,
    /// What the card count, the pasted cards, or the date chip says, `-`
    /// with none.
    pub chip: String,
    /// The window's region as x, y, w, h, in physical pixels.
    pub shape: (i32, i32, i32, i32),
}

/// One save from the bar.
#[derive(Clone, PartialEq, Debug)]
pub struct SavedLine {
    /// `note`, `checklist`, `list`, `code`, `cards`, or `task`.
    pub kind: &'static str,
    /// `new`, `note`, or `tasks`.
    pub to: &'static str,
    /// The note's name, or the task's date.
    pub name: String,
    /// Blocks, cards, or 1 for a task.
    pub count: usize,
}

/// The companion's windows, the tray, and the hotkey, after an event.
#[derive(Clone, PartialEq, Debug)]
pub struct FloatSnapshot {
    /// `shown` or `hidden`.
    pub main: &'static str,
    /// `shown`, `hidden`, or `off`.
    pub icon: &'static str,
    /// `closed`, `capture`, or `timer`.
    pub popup: &'static str,
    /// `on`, `off`, or `pretend`.
    pub tray: &'static str,
    /// The hotkey as the model writes it, `None` when it is off.
    pub hotkey: Option<String>,
    /// `active`, `taken`, `pretend`, or `off`.
    pub hotkey_status: &'static str,
}

/// Where the icon is, in physical pixels on the virtual screen.
#[derive(Clone, PartialEq, Debug)]
pub struct IconSnapshot {
    pub monitor: String,
    /// Left, top, width, and height.
    pub rect: (i32, i32, i32, i32),
    pub dpi: u32,
    /// The top-left corner from the monitor's, in logical pixels.
    pub offset: (u16, u16),
}

/// The timer as the icon or the popup last drew it.
#[derive(Clone, PartialEq, Debug)]
pub struct FloatFace {
    /// `icon` or `popup`.
    pub place: &'static str,
    pub state: &'static str,
    pub shown: String,
    /// The progress ring: `-` with none, `whole` for a stopwatch, and
    /// otherwise how much of the interval has passed, from 0 to 1.
    pub ring: Ring,
    pub read: ReadAt,
}

impl Global for FloatReport {}

impl FloatReport {
    pub fn observe(cx: &mut App, snapshot: FloatSnapshot) {
        if cx.has_global::<FloatReport>() {
            keep_changed(&mut cx.global_mut::<FloatReport>().states, snapshot);
        }
    }

    pub fn observe_icon(cx: &mut App, snapshot: IconSnapshot) {
        if cx.has_global::<FloatReport>() {
            keep_changed(&mut cx.global_mut::<FloatReport>().icon, snapshot);
        }
    }

    pub fn observe_face(cx: &mut App, face: FloatFace) {
        if cx.has_global::<FloatReport>() {
            keep_face(&mut cx.global_mut::<FloatReport>().faces, face);
        }
    }

    /// An event the controller did nothing with, such as a click on the
    /// icon while the popup cannot open.
    pub fn ignored(cx: &mut App, kind: &'static str, why: &'static str) {
        if cx.has_global::<FloatReport>() {
            cx.global_mut::<FloatReport>()
                .ignored
                .push((unix_ms(), kind, why));
        }
    }

    /// An event the companion handled, such as `hotkey` or `tray-click`.
    pub fn event(cx: &mut App, kind: &'static str) {
        if cx.has_global::<FloatReport>() {
            cx.global_mut::<FloatReport>()
                .events
                .push((unix_ms(), kind));
        }
    }

    /// `outcome` is `saved`, `blank`, `discarded` (`Esc` threw it away),
    /// or `kept-as-draft`.
    pub fn capture(cx: &mut App, outcome: &'static str, text: &str) {
        if cx.has_global::<FloatReport>() {
            cx.global_mut::<FloatReport>()
                .captures
                .push((unix_ms(), outcome, text.to_owned()));
        }
    }

    pub fn observe_bar(cx: &mut App, snapshot: BarSnapshot) {
        if cx.has_global::<FloatReport>() {
            keep_changed(&mut cx.global_mut::<FloatReport>().bars, snapshot);
        }
    }

    pub fn icon_lit(cx: &mut App, lit: bool) {
        if cx.has_global::<FloatReport>() {
            keep_changed(&mut cx.global_mut::<FloatReport>().icon_lit, lit);
        }
    }

    pub fn icon_width(cx: &mut App, width: u16) {
        if cx.has_global::<FloatReport>() {
            cx.global_mut::<FloatReport>()
                .icon_widths
                .push((unix_ms(), width));
        }
    }

    pub fn saved(cx: &mut App, saved: SavedLine) {
        if cx.has_global::<FloatReport>() {
            cx.global_mut::<FloatReport>()
                .saved
                .push((unix_ms(), saved));
        }
    }

    /// `action` is `returned`, `left`, or `none`.
    pub fn foreground(cx: &mut App, action: &'static str, ok: Option<bool>) {
        if cx.has_global::<FloatReport>() {
            cx.global_mut::<FloatReport>()
                .foreground
                .push((unix_ms(), action, ok));
        }
    }
}

impl FloatReport {
    /// One line per kept value, by family: `float`, `float-icon`,
    /// `float-face`, `float-event`, `float-capture`, `float-foreground`,
    /// `float-ignored`.
    /// Snapshots count from 1, text is quoted as Rust quotes it, and `-` is
    /// none.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        for (n, (at, s)) in self.states.iter().enumerate() {
            lines.push(format!(
                "float snapshot={} main={} icon={} popup={} tray={} hotkey={} hotkey-status={} \
                 unix-ms={at}",
                n + 1,
                s.main,
                s.icon,
                s.popup,
                s.tray,
                s.hotkey.as_deref().unwrap_or("off"),
                s.hotkey_status,
            ));
        }
        for (n, (at, s)) in self.icon.iter().enumerate() {
            let (x, y, w, h) = s.rect;
            lines.push(format!(
                "float-icon snapshot={} monitor={:?} rect={x},{y},{w},{h} dpi={} offset={},{} \
                 unix-ms={at}",
                n + 1,
                s.monitor,
                s.dpi,
                s.offset.0,
                s.offset.1,
            ));
        }
        for (n, (at, s)) in self.faces.iter().enumerate() {
            let ring = match s.ring {
                Ring::Off => "-".to_owned(),
                Ring::Whole => "whole".to_owned(),
                Ring::Part(part) => format!("{part:.3}"),
            };
            lines.push(format!(
                "float-face snapshot={} where={} state={} shown={} ring={ring} clock={} \
                 unix-ms={at}",
                n + 1,
                s.place,
                s.state,
                s.shown,
                s.read.0.as_millis(),
            ));
        }
        for (at, kind) in &self.events {
            lines.push(format!("float-event kind={kind} unix-ms={at}"));
        }
        for (at, outcome, text) in &self.captures {
            lines.push(format!(
                "float-capture outcome={outcome} text={text:?} unix-ms={at}"
            ));
        }
        for (at, action, ok) in &self.foreground {
            let ok = ok.map_or("-".to_owned(), |ok| ok.to_string());
            lines.push(format!(
                "float-foreground action={action} ok={ok} unix-ms={at}"
            ));
        }
        for (at, kind, why) in &self.ignored {
            lines.push(format!(
                "float-ignored kind={kind} why={why:?} unix-ms={at}"
            ));
        }
        for (n, (at, b)) in self.bars.iter().enumerate() {
            let (x, y, w, h) = b.shape;
            lines.push(format!(
                "float-bar snapshot={} view={} kind={} size={}x{} hints={} menu={} dest={:?} \
                 chip={:?} shape={x},{y},{w},{h} unix-ms={at}",
                n + 1,
                b.view,
                b.kind,
                b.width,
                b.height,
                b.hints,
                b.menu,
                b.dest,
                b.chip,
            ));
        }
        for (at, width) in &self.icon_widths {
            lines.push(format!("float-icon-width width={width} unix-ms={at}"));
        }
        for (at, lit) in &self.icon_lit {
            lines.push(format!("float-icon-lit lit={lit} unix-ms={at}"));
        }
        for (at, s) in &self.saved {
            lines.push(format!(
                "float-saved kind={} to={} name={:?} count={} unix-ms={at}",
                s.kind, s.to, s.name, s.count
            ));
        }
        lines
    }
}

/// Keeps `face` with the time when it differs from the last one kept for
/// the same place. The icon and the popup redraw in turn, so comparing with
/// the last face of either would keep every redraw.
fn keep_face(kept: &mut Vec<(u128, FloatFace)>, face: FloatFace) {
    let last = kept.iter().rev().find(|(_, last)| last.place == face.place);
    if last.map(|(_, last)| last) != Some(&face) {
        kept.push((unix_ms(), face));
    }
}

/// Present only under `--report-code`. Like `PageReport`, it keeps each
/// state of the code blocks in view that differs from the one before, in
/// memory until quit.
#[derive(Default)]
pub struct CodeReport {
    pub snapshots: Vec<CodeSnapshot>,
    /// The frame, counted from its Space's first, at which the first editor
    /// painted every code block in view with current colours.
    pub colored: Option<u32>,
}

/// The code blocks in view and the language picker, as one frame drew
/// them.
#[derive(Clone, PartialEq, Debug)]
pub struct CodeSnapshot {
    pub blocks: Vec<CodeLine>,
    /// The picker's block, what is typed in it, and the names it lists.
    pub picker: Option<(usize, String, Vec<String>)>,
}

/// One code block in view: its index, its language, and how many bytes
/// each token class painted.
#[derive(Clone, PartialEq, Debug)]
pub struct CodeLine {
    pub block: usize,
    pub lang: CodeLang,
    pub classes: Vec<(Token, u32)>,
}

impl Global for CodeReport {}

impl CodeReport {
    pub fn observe(cx: &mut App, snapshot: CodeSnapshot, colored_at: Option<u32>) {
        if cx.has_global::<CodeReport>() {
            cx.global_mut::<CodeReport>().keep(snapshot, colored_at);
        }
    }

    fn keep(&mut self, snapshot: CodeSnapshot, colored_at: Option<u32>) {
        if self.snapshots.last() != Some(&snapshot) {
            self.snapshots.push(snapshot);
        }
        self.colored = self.colored.or(colored_at);
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        for (n, s) in self.snapshots.iter().enumerate() {
            lines.push(format!("code snapshot={} blocks={}", n + 1, s.blocks.len()));
            for block in &s.blocks {
                let classes: Vec<String> = block
                    .classes
                    .iter()
                    .map(|(token, bytes)| format!("{}:{bytes}", token.name()))
                    .collect();
                lines.push(format!(
                    "code-block block={} lang={} classes={}",
                    block.block,
                    block.lang.key(),
                    if classes.is_empty() {
                        "-".to_owned()
                    } else {
                        classes.join(",")
                    }
                ));
            }
            if let Some((block, query, rows)) = &s.picker {
                lines.push(format!(
                    "code-picker block={block} query={query:?} rows={}",
                    rows.join(",")
                ));
            }
        }
        if let Some(frames) = self.colored {
            lines.push(format!("code-colored frames={frames}"));
        }
        lines
    }
}

/// What `--report-toolbar` prints when the app quits: the editor's toolbar
/// each time a frame drew it differently, and each tooltip it showed, in
/// the order they happened.
#[derive(Default)]
pub struct ToolbarReport {
    pub entries: Vec<ToolbarEntry>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ToolbarEntry {
    Bar(ToolbarSnapshot),
    /// A tooltip as its view drew it, with the note an inert button adds.
    Tip {
        text: SharedString,
        note: Option<&'static str>,
    },
    /// A replayed press reached a pane's page: `canvas`, `pages`, or `pdf`.
    Pressed(&'static str),
}

/// Which row the bar showed, `text` or `draw`, and each of its buttons.
#[derive(Clone, PartialEq, Debug)]
pub struct ToolbarSnapshot {
    pub bar: &'static str,
    pub items: Vec<ToolbarItemLine>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ToolbarItemLine {
    pub id: &'static str,
    pub lit: bool,
    pub inert: bool,
    pub tip: SharedString,
}

impl Global for ToolbarReport {}

impl ToolbarReport {
    pub fn observe(cx: &mut App, snapshot: impl FnOnce() -> ToolbarSnapshot) {
        if cx.has_global::<ToolbarReport>() {
            let snapshot = snapshot();
            cx.global_mut::<ToolbarReport>().keep_bar(snapshot);
        }
    }

    /// Called each time a tooltip draws, which is every frame while it
    /// shows, so a tooltip is kept when it differs from the last one.
    pub fn tip(cx: &mut App, text: SharedString, note: Option<&'static str>) {
        if cx.has_global::<ToolbarReport>() {
            cx.global_mut::<ToolbarReport>().keep_tip(text, note);
        }
    }

    /// A press reached a pane's page, under whatever lies over it.
    pub fn pressed(cx: &mut App, surface: &'static str) {
        if cx.has_global::<ToolbarReport>() {
            cx.global_mut::<ToolbarReport>()
                .entries
                .push(ToolbarEntry::Pressed(surface));
        }
    }

    fn keep_bar(&mut self, snapshot: ToolbarSnapshot) {
        let last = self.entries.iter().rev().find_map(|entry| match entry {
            ToolbarEntry::Bar(bar) => Some(bar),
            _ => None,
        });
        if last != Some(&snapshot) {
            self.entries.push(ToolbarEntry::Bar(snapshot));
        }
    }

    fn keep_tip(&mut self, text: SharedString, note: Option<&'static str>) {
        let tip = ToolbarEntry::Tip { text, note };
        let last = self
            .entries
            .iter()
            .rev()
            .find(|entry| matches!(entry, ToolbarEntry::Tip { .. }));
        if last != Some(&tip) {
            self.entries.push(tip);
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        let mut snapshots = 0;
        for entry in &self.entries {
            match entry {
                ToolbarEntry::Bar(bar) => {
                    snapshots += 1;
                    lines.push(format!("toolbar snapshot={snapshots} bar={}", bar.bar));
                    for item in &bar.items {
                        lines.push(format!(
                            "toolbar-item id={} lit={} inert={} tip={:?}",
                            item.id, item.lit, item.inert, item.tip
                        ));
                    }
                }
                ToolbarEntry::Tip { text, note } => lines.push(match note {
                    Some(note) => format!("toolbar-tip text={text:?} note={note:?}"),
                    None => format!("toolbar-tip text={text:?} note=-"),
                }),
                ToolbarEntry::Pressed(surface) => {
                    lines.push(format!("pane-pressed surface={surface}"))
                }
            }
        }
        lines
    }
}

/// Keeps `snapshot` with the time when it differs from the last one kept.
fn keep_changed<T: PartialEq>(kept: &mut Vec<(u128, T)>, snapshot: T) {
    if kept.last().map(|(_, last)| last) != Some(&snapshot) {
        kept.push((unix_ms(), snapshot));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_lines_print_each_changed_bar_and_each_tooltip_once_per_showing() {
        let bar = |lit| ToolbarSnapshot {
            bar: "text",
            items: vec![ToolbarItemLine {
                id: "bar-bold",
                lit,
                inert: false,
                tip: "Bold (Ctrl+B)".into(),
            }],
        };
        let mut report = ToolbarReport::default();
        report.keep_bar(bar(false));
        report.keep_tip("Bold (Ctrl+B)".into(), None);
        report.keep_bar(bar(false));
        report.keep_tip("Bold (Ctrl+B)".into(), None);
        report.keep_bar(bar(true));
        report.keep_tip("Bold (Ctrl+B)".into(), None);
        report.keep_tip("Text".into(), Some("Click in a text box first"));
        assert_eq!(
            report.lines(),
            [
                "toolbar snapshot=1 bar=text",
                "toolbar-item id=bar-bold lit=false inert=false tip=\"Bold (Ctrl+B)\"",
                "toolbar-tip text=\"Bold (Ctrl+B)\" note=-",
                "toolbar snapshot=2 bar=text",
                "toolbar-item id=bar-bold lit=true inert=false tip=\"Bold (Ctrl+B)\"",
                "toolbar-tip text=\"Text\" note=\"Click in a text box first\"",
            ]
        );
    }

    #[test]
    fn code_lines_print_each_changed_snapshot_with_its_blocks_and_picker() {
        let rust = |classes: Vec<(Token, u32)>| CodeLine {
            block: 5,
            lang: CodeLang::Rust,
            classes,
        };
        let plain = CodeLine {
            block: 4,
            lang: CodeLang::Plain,
            classes: vec![],
        };
        let mut report = CodeReport::default();
        let snapshot = |blocks: Vec<CodeLine>, picker| CodeSnapshot { blocks, picker };
        for (s, colored) in [
            (snapshot(vec![plain.clone(), rust(vec![])], None), None),
            (snapshot(vec![plain.clone(), rust(vec![])], None), None),
            (
                snapshot(
                    vec![
                        plain.clone(),
                        rust(vec![(Token::Keyword, 5), (Token::String, 7)]),
                    ],
                    None,
                ),
                Some(3),
            ),
            (
                snapshot(vec![plain], Some((4, "py".into(), vec!["Python".into()]))),
                Some(9),
            ),
        ] {
            report.keep(s, colored);
        }
        assert_eq!(
            report.lines(),
            [
                "code snapshot=1 blocks=2",
                "code-block block=4 lang=plain classes=-",
                "code-block block=5 lang=rust classes=-",
                "code snapshot=2 blocks=2",
                "code-block block=4 lang=plain classes=-",
                "code-block block=5 lang=rust classes=keyword:5,string:7",
                "code snapshot=3 blocks=1",
                "code-block block=4 lang=plain classes=-",
                "code-picker block=4 query=\"py\" rows=Python",
                "code-colored frames=3",
            ]
        );
    }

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
                (BlockKind::Code(flumen_model::CodeLang::Plain), 1, 90.),
            ],
            outline: [-16.5, 296., 311.5, 304. + height],
            cards: vec![],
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
            connections: vec![],
            picked_line: None,
            borders: vec![],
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
            images: vec![],
            connectors: vec![],
        };
        let boxes = |height| {
            format!(
                "canvas-box seq=3 id=07070707-0707-0707-0707-070707070707 origin=-12.50,300.00 \
                 width=320.00 height={height} blocks=4..6 rows=p:2:301.26,code:plain:1:90.00"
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
            ..InkReport::default()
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
            cards: vec![vec![
                CardPieceLine {
                    block: 3,
                    page: 0,
                    rows: 0..5,
                    top: true,
                    bottom: false,
                    question: PartShown::Letter,
                    answer: PartShown::Absent,
                },
                CardPieceLine {
                    block: 3,
                    page: 1,
                    rows: 5..6,
                    top: false,
                    bottom: true,
                    question: PartShown::Absent,
                    answer: PartShown::Placeholder,
                },
            ]],
            ..PageReport::default()
        };
        assert_eq!(
            report.lines(),
            [
                "pages count=2 zoom=0.900 caret-page=2 view-page=1 anchor=3:4 head=3:130 \
                 starts=0:0:01010101-0101-0101-0101-010101010101 \
                 3:120:02020202-0202-0202-0202-020202020202",
                "shapes-after-settle=3",
                "cards snapshot=0 pieces=2",
                "card-piece block=3 page=1 rows=0..5 top=edge bottom=cut divider=false \
                 placeholder=- letters=q",
                "card-piece block=3 page=2 rows=5..6 top=cut bottom=edge divider=true \
                 placeholder=answer letters=a",
            ],
            "pages count from one, a cut is open, and the answer's first row carries \
             its letter, its divider, and its name while it is empty"
        );
    }

    #[test]
    fn image_pieces_print_after_the_cards_once_per_change() {
        let piece = |paint| ImagePieceLine {
            block: 2,
            page: 1,
            origin: [76., 76.],
            size: [242.75, 971.],
            hash: "1a2b3c4d".into(),
            paint,
        };
        let report = PageReport {
            images: vec![vec![piece("waiting")], vec![piece("ready")]],
            ..PageReport::default()
        };
        assert_eq!(
            report.lines(),
            [
                "images snapshot=0 pieces=1",
                "image-piece block=2 page=2 x=76.0 y=76.0 w=242.8 h=971.0 hash=1a2b3c4d \
                 paint=waiting",
                "images snapshot=1 pieces=1",
                "image-piece block=2 page=2 x=76.0 y=76.0 w=242.8 h=971.0 hash=1a2b3c4d \
                 paint=ready",
            ]
        );
    }

    #[test]
    fn a_pick_prints_each_change_and_a_copy_prints_its_file() {
        let pick = |w: f32, resizing| {
            Some(ImagePickLine {
                block: 3,
                size: [w, w * 0.75],
                resizing,
            })
        };
        let report = PageReport {
            picks: vec![pick(320., false), pick(400., true), None],
            copies: vec![ImageCopiedLine {
                hash: "1a2b3c4d".into(),
                format: "png",
                bytes: 2048,
            }],
            ..PageReport::default()
        };
        assert_eq!(
            report.lines(),
            [
                "image-pick snapshot=0 block=3 w=320.0 h=240.0 resizing=false",
                "image-pick snapshot=1 block=3 w=400.0 h=300.0 resizing=true",
                "image-pick snapshot=2 block=-",
                "image-copied hash=1a2b3c4d format=png bytes=2048",
            ]
        );
    }

    #[test]
    fn canvas_lines_print_a_cards_outline_and_the_handles_that_show() {
        let card = BoxLine {
            seq: 0,
            id: BoxId::from_bytes(&[7; 16]).unwrap(),
            origin: [160., 107.],
            width: 320.,
            height: 110.,
            blocks: 0..2,
            rows: vec![(BlockKind::Card, 3, 56.3), (BlockKind::Paragraph, 1, 0.)],
            outline: [160., 107., 480., 217.],
            cards: vec![[160., 107., 480., 217.]],
        };
        let text = BoxLine {
            seq: 1,
            id: BoxId::from_bytes(&[8; 16]).unwrap(),
            rows: vec![(BlockKind::Paragraph, 1, 40.)],
            cards: vec![],
            ..card.clone()
        };
        let snapshot = |pointer| CanvasSnapshot {
            corner: [0., 0.],
            zoom: 1.,
            size: [800., 600.],
            pointer,
            caret: None,
            picked: vec![],
            picked_strokes: vec![],
            ime: ImeState::default(),
            boxes: vec![card.clone(), text.clone()],
            strokes: vec![],
            connections: vec![],
            picked_line: None,
            borders: vec![],
        };
        let spots = [[320., 82.], [497., 162.], [320., 229.], [148., 162.]];
        let report = CanvasReport {
            snapshots: vec![snapshot("idle"), snapshot("connecting")],
            images: vec![],
            connectors: vec![
                (
                    0,
                    ConnectorsLine {
                        boxes: vec![(0, spots)],
                        target: None,
                    },
                ),
                (
                    1,
                    ConnectorsLine {
                        boxes: vec![(0, spots)],
                        target: Some((1, Some("top"))),
                    },
                ),
            ],
        };
        let rest = "boxes=2 caret=- picked=- picked-strokes=- ime=0:- marked=-";
        let id = |n: u8| BoxId::from_bytes(&[n; 16]).unwrap();
        let spot_line = "canvas-connector box=0 top=320.00,82.00 right=497.00,162.00 \
                         bottom=320.00,229.00 left=148.00,162.00";
        assert_eq!(
            report.lines(),
            [
                format!(
                    "canvas snapshot=1 view=0.00,0.00 zoom=1.000000 size=800.00,600.00 \
                     pointer=idle {rest}"
                ),
                format!(
                    "canvas-box seq=0 id={} origin=160.00,107.00 width=320.00 height=110.00 \
                     blocks=0..2 rows=card:3:56.30,p:1:0.00",
                    id(7)
                ),
                "canvas-outline seq=0 outline=160.00,107.00,480.00,217.00 \
                 cards=160.00,107.00,480.00,217.00"
                    .to_owned(),
                format!(
                    "canvas-box seq=1 id={} origin=160.00,107.00 width=320.00 height=110.00 \
                     blocks=0..2 rows=p:1:40.00",
                    id(8)
                ),
                "canvas-connectors boxes=0 target=-".to_owned(),
                spot_line.to_owned(),
                format!(
                    "canvas snapshot=2 view=0.00,0.00 zoom=1.000000 size=800.00,600.00 \
                     pointer=connecting {rest}"
                ),
                "canvas-connectors boxes=0 target=1:top".to_owned(),
                spot_line.to_owned(),
            ]
        );
    }

    #[test]
    fn canvas_images_print_under_the_snapshot_they_changed_in() {
        let snapshot = |pointer| CanvasSnapshot {
            corner: [0., 0.],
            zoom: 1.,
            size: [800., 600.],
            pointer,
            caret: None,
            picked: vec![],
            picked_strokes: vec![],
            ime: ImeState::default(),
            boxes: vec![],
            strokes: vec![],
            connections: vec![],
            picked_line: None,
            borders: vec![],
        };
        let image = |paint| CanvasImageLine {
            box_seq: 5,
            block: 7,
            size: [320., 240.],
            hash: "1a2b3c4d".into(),
            paint,
        };
        let report = CanvasReport {
            snapshots: vec![snapshot("idle"), snapshot("panning")],
            images: vec![(0, vec![image("waiting")]), (0, vec![image("ready")])],
            connectors: vec![],
        };
        let rest = "boxes=0 caret=- picked=- picked-strokes=- ime=0:- marked=-";
        assert_eq!(
            report.lines(),
            [
                format!(
                    "canvas snapshot=1 view=0.00,0.00 zoom=1.000000 size=800.00,600.00 \
                     pointer=idle {rest}"
                ),
                "canvas-image box=5 block=7 w=320.00 h=240.00 hash=1a2b3c4d paint=waiting"
                    .to_owned(),
                "canvas-image box=5 block=7 w=320.00 h=240.00 hash=1a2b3c4d paint=ready".to_owned(),
                format!(
                    "canvas snapshot=2 view=0.00,0.00 zoom=1.000000 size=800.00,600.00 \
                     pointer=panning {rest}"
                ),
            ]
        );
    }

    #[test]
    fn image_stats_print_only_once_an_image_showed() {
        let ms = Duration::from_millis;
        let report = Report {
            image_decodes: vec![ms(20), ms(48)],
            image_paints: vec![ms(1)],
            images_shown: true,
            image_upload_frames: 2,
            image_uploads_most: 1,
            ..Report::default()
        };
        assert_eq!(
            report.lines(),
            [
                "image-decode-ms n=2 p50=48.00 p95=48.00 max=48.00",
                "paint-images-ms n=1 p50=1.00 p95=1.00 max=1.00",
                "image-uploads frames=2 max-per-frame=1",
                "image-decodes n=2 on-main=0",
            ]
        );
        assert!(Report::default().lines().is_empty());
    }

    #[test]
    fn a_stroke_lands_in_the_frames_of_its_own_editor_and_says_when() {
        let (one, two) = (EntityId::from(1u64), EntityId::from(2u64));
        let mut report = InkReport::default();
        let wait = |editor, seq| Waiting {
            editor,
            id: StrokeId::from_bytes(&[seq as u8 + 1; 16]).unwrap(),
            seq,
            at: Instant::now(),
            frames: 0,
            late: false,
        };
        let (first, second) = (wait(one, 0), wait(one, 1));
        report.waiting = vec![first, second, wait(two, 2)];
        report.frame_of(one, |id| id == first.id);
        report.waiting.iter_mut().for_each(|w| w.late = true);
        report.frame_of(two, |_| false);
        report.frame_of(one, |id| id == second.id);
        let landed: Vec<(u64, Option<u32>, bool)> = report
            .landed
            .iter()
            .map(|l| (l.seq, l.frames, l.late))
            .collect();
        assert_eq!(
            landed,
            [(0, Some(1), false), (1, Some(2), true)],
            "each counts only its own editor's frames"
        );
        let lines: Vec<String> = report
            .lines()
            .into_iter()
            .filter(|line| line.starts_with("ink-landed"))
            .map(|line| {
                line.split(" ms=").next().unwrap().to_owned() + line.rsplit(' ').next().unwrap()
            })
            .collect();
        assert_eq!(
            lines,
            [
                "ink-landed seq=0 frames=1late=no",
                "ink-landed seq=1 frames=2late=yes",
                "ink-landed seq=2 frames=neverlate=yes",
            ],
            "and the one no frame painted says so"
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
            ..InkReport::default()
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

    #[test]
    fn spaces_lines_print_the_filter_the_rows_and_the_open_spaces_tags() {
        let mut report = FocusReport::default();
        report.spaces.push((
            600,
            SpacesSnapshot {
                trash: false,
                trashed: 1,
                sort: "name",
                filter: "kind=- favorites=true scratch=false query=\"\"".into(),
                tags: vec![
                    ("Deep \"work\"".into(), true, "teal"),
                    ("home".into(), false, "red"),
                ],
                rows: vec![SpaceRowLine {
                    title: "Plan".into(),
                    kind: "page",
                    star: true,
                    tags: vec!["Deep \"work\"".into(), "home".into()],
                    linked: true,
                }],
                empty: None,
                popover: "delete:\"home\":2".into(),
                picker: None,
                notice: "Merged \u{201c}Home\u{201d} into \u{201c}home\u{201d}.".into(),
                focus: "confirm-delete".into(),
            },
        ));
        report.spaces.push((
            610,
            SpacesSnapshot {
                trash: true,
                trashed: 0,
                sort: "opened",
                filter: "kind=- favorites=false scratch=false query=\"\"".into(),
                tags: vec![],
                rows: vec![],
                empty: Some("The Trash is empty."),
                popover: "-".into(),
                picker: None,
                notice: String::new(),
                focus: "-".into(),
            },
        ));
        report.spaces.push((
            620,
            SpacesSnapshot {
                trash: false,
                trashed: 0,
                sort: "opened",
                filter: "kind=spaces favorites=false scratch=true query=\"pl\"".into(),
                tags: vec![("home".into(), false, "red")],
                rows: vec![SpaceRowLine {
                    title: "Plan".into(),
                    kind: "space",
                    star: false,
                    tags: vec!["home".into()],
                    linked: false,
                }],
                empty: None,
                popover: "row-tags:\"Plan\"".into(),
                picker: Some((
                    "ho".into(),
                    vec![
                        ("Create tag \u{201c}ho\u{201d}".into(), false),
                        ("home".into(), true),
                    ],
                )),
                notice: String::new(),
                focus: "picker".into(),
            },
        ));
        report.space_tags.push((
            700,
            SpaceTagsSnapshot {
                space: "Inbox".into(),
                row: false,
                star: false,
                tags: vec![],
                picker: None,
                focus: "editor".into(),
                names: vec![],
                details: vec![],
            },
        ));
        report.space_tags.push((
            710,
            SpaceTagsSnapshot {
                space: "Plan".into(),
                row: true,
                star: true,
                tags: vec!["home".into()],
                picker: Some((
                    "wo".into(),
                    vec![
                        ("Create tag \u{201c}wo\u{201d}".into(), false),
                        ("home".into(), true),
                    ],
                )),
                focus: "picker".into(),
                names: vec![],
                details: vec![],
            },
        ));
        assert_eq!(
            report.lines(),
            vec![
                "spaces-list snapshot=1 view=spaces rows=1 trashed=1 sort=name kind=- \
                 favorites=true scratch=false query=\"\" \
                 picked=1 popover=delete:\"home\":2 picker=- notice=\"Merged \u{201c}Home\u{201d} into \
                 \u{201c}home\u{201d}.\" empty=- focus=confirm-delete unix-ms=600",
                "spaces-tag ix=0 name=\"Deep \\\"work\\\"\" picked=true color=teal",
                "spaces-tag ix=1 name=\"home\" picked=false color=red",
                "spaces-row ix=0 title=\"Plan\" kind=page star=true tags=[\"Deep \\\"work\\\"\", \"home\"] linked=true",
                "spaces-list snapshot=2 view=trash rows=0 trashed=0 sort=opened kind=- \
                 favorites=false scratch=false query=\"\" picked=0 \
                 popover=- picker=- notice=\"\" empty=\"The Trash is empty.\" focus=- unix-ms=610",
                "spaces-list snapshot=3 view=spaces rows=1 trashed=0 sort=opened kind=spaces \
                 favorites=false scratch=true query=\"pl\" picked=0 \
                 popover=row-tags:\"Plan\" picker=\"ho\" notice=\"\" empty=- focus=picker \
                 unix-ms=620",
                "spaces-tag ix=0 name=\"home\" picked=false color=red",
                "spaces-row ix=0 title=\"Plan\" kind=space star=false tags=[\"home\"] linked=false",
                "spaces-pick ix=0 title=\"Create tag \u{201c}ho\u{201d}\" checked=false",
                "spaces-pick ix=1 title=\"home\" checked=true",
                "space-tags snapshot=1 space=\"Inbox\" row=false star=false picker=- \
                 focus=editor tags=[] unix-ms=700",
                "space-tags snapshot=2 space=\"Plan\" row=true star=true picker=\"wo\" \
                 focus=picker tags=[\"home\"] unix-ms=710",
                "tag-pick ix=0 title=\"Create tag \u{201c}wo\u{201d}\" checked=false",
                "tag-pick ix=1 title=\"home\" checked=true",
            ]
        );
    }

    #[test]
    fn inbox_lines_print_each_snapshot_with_its_captures() {
        let mut report = FocusReport::default();
        report.inbox.push((
            700,
            InboxSnapshot {
                captures: vec![],
                buttons: vec![],
                menu: None,
                picks: vec![],
                more: 0,
                status: String::new(),
            },
        ));
        report.inbox.push((
            800,
            InboxSnapshot {
                captures: vec![
                    CaptureLine {
                        blocks: 0..1,
                        at: None,
                        text: "an \"old\" line".into(),
                    },
                    CaptureLine {
                        blocks: 2..5,
                        at: Some(1_762_000_000_000),
                        text: "talk ideas".into(),
                    },
                ],
                buttons: vec![0, 4],
                menu: Some((4, "Today 14:05".into(), true)),
                picks: vec![
                    ("Plan".into(), "Pages".into()),
                    ("Untitled".into(), "Canvas \u{b7} 3 Nov".into()),
                ],
                more: 2,
                status: "Moved to Plan".into(),
            },
        ));
        assert_eq!(
            report.lines(),
            vec![
                "inbox snapshot=1 captures=0 button=- menu=- time=\"\" picker=false status=\"\" \
                 unix-ms=700",
                "inbox snapshot=2 captures=2 button=0,4 menu=4 time=\"Today 14:05\" picker=true \
                 status=\"Moved to Plan\" unix-ms=800",
                "pick ix=0 title=\"Plan\" detail=\"Pages\"",
                "pick ix=1 title=\"Untitled\" detail=\"Canvas \u{b7} 3 Nov\"",
                "pick-more count=2",
                "capture ix=0 blocks=0..1 at=- text=\"an \\\"old\\\" line\"",
                "capture ix=1 blocks=2..5 at=1762000000000 text=\"talk ideas\"",
            ]
        );
    }

    #[test]
    fn tasks_lines_print_each_snapshot_with_its_rows_and_chips() {
        let row = |title: &str, done, due: Option<Day>, links: Vec<(String, bool)>| TaskLine {
            heading: None,
            title: title.into(),
            done,
            due,
            overdue: false,
            line: false,
            read_only: false,
            links,
            estimate: None,
            repeat: None,
        };
        let mut report = FocusReport::default();
        report.tasks.push((
            1_000,
            TasksSnapshot {
                view: TasksView::All,
                done_group: Some((false, 1)),
                undo: None,
                highlight: None,
                rows: vec![row(
                    "Buy \"milk\"",
                    false,
                    Day::from_civil(2026, 11, 9),
                    vec![("Notes".into(), false), ("Old".into(), true)],
                )],
                faded: vec![],
                completions: vec![],
                refused: None,
            },
        ));
        report.tasks.push((
            4_250,
            TasksSnapshot {
                view: TasksView::Upcoming,
                done_group: None,
                undo: Some("Gone".into()),
                highlight: Some(0),
                rows: vec![TaskLine {
                    heading: Some("Tomorrow".into()),
                    overdue: true,
                    line: true,
                    read_only: true,
                    ..row("", true, None, vec![])
                }],
                faded: vec![],
                completions: vec![],
                refused: None,
            },
        ));
        report.tasks.push((
            5_000,
            TasksSnapshot {
                view: TasksView::Upcoming,
                done_group: None,
                undo: None,
                highlight: None,
                rows: vec![TaskLine {
                    estimate: Some("25 of 40 min".into()),
                    repeat: Some("Every day".into()),
                    ..row("Water", false, None, vec![])
                }],
                faded: vec![FadedLine {
                    heading: Some("Tomorrow".into()),
                    title: "Water".into(),
                    day: Day::from_civil(2026, 11, 10).unwrap(),
                }],
                completions: vec![CompletionLine {
                    title: "Water".into(),
                    day: Day::from_civil(2026, 11, 9).unwrap(),
                    undoable: true,
                }],
                refused: Some("Set a due date first.".into()),
            },
        ));
        assert_eq!(
            report.lines(),
            vec![
                "tasks snapshot=1 view=all rows=1 done-group=closed:1 undo=- highlight=- unix-ms=1000",
                "task-row ix=0 heading=- title=\"Buy \\\"milk\\\"\" done=false due=2026-11-09 \
                 overdue=false line=false read-only=false links=2",
                "task-link row=0 space=\"Notes\" trashed=false",
                "task-link row=0 space=\"Old\" trashed=true",
                "tasks snapshot=2 view=upcoming rows=1 done-group=- undo=\"Gone\" highlight=0 \
                 unix-ms=4250",
                "task-row ix=0 heading=\"Tomorrow\" title=\"\" done=true due=- overdue=true \
                 line=true read-only=true links=0",
                "tasks snapshot=3 view=upcoming rows=1 done-group=- undo=- highlight=- unix-ms=5000",
                "task-row ix=0 heading=- title=\"Water\" done=false due=- overdue=false \
                 line=false read-only=false links=0",
                "task-plan row=0 estimate=\"25 of 40 min\" repeat=\"Every day\"",
                "task-faded ix=0 heading=\"Tomorrow\" title=\"Water\" day=2026-11-10",
                "task-completion ix=0 title=\"Water\" day=2026-11-09 undoable=true",
                "task-menu refused=\"Set a due date first.\"",
            ]
        );
    }
    #[test]
    fn space_lines_and_the_linked_panel_print_each_change() {
        let mut report = FocusReport::default();
        report.lines.push((
            2_000,
            LinesSnapshot {
                space: "Plan".into(),
                caret: Some((2, 14)),
                buttons: vec![2, 5],
                marks: vec![MarkLine {
                    block: 0,
                    task: "Buy \"bread\"".into(),
                    done: true,
                }],
            },
        ));
        report.lines.push((
            2_500,
            LinesSnapshot {
                space: "Board".into(),
                caret: None,
                buttons: vec![],
                marks: vec![],
            },
        ));
        report.linked.push((
            3_000,
            LinkedSnapshot {
                space: "Plan".into(),
                count: 2,
                open: true,
                tasks: vec![("Buy \"bread\"".into(), true), ("Call".into(), false)],
                sessions: vec![
                    LinkedSessionLine {
                        when: "Today 14:05".into(),
                        focused: "25 min".into(),
                        mode: "pomodoro",
                        task: Some("Buy \"bread\"".into()),
                    },
                    LinkedSessionLine {
                        when: "Wednesday 4 November 09:30".into(),
                        focused: "<1 min".into(),
                        mode: "stopwatch",
                        task: None,
                    },
                ],
            },
        ));
        report.linked.push((
            3_100,
            LinkedSnapshot {
                space: "Board".into(),
                count: 0,
                open: false,
                tasks: vec![],
                sessions: vec![],
            },
        ));
        assert_eq!(
            report.lines(),
            vec![
                "space-lines snapshot=1 space=\"Plan\" caret=2:14 buttons=2,5 marks=1 unix-ms=2000",
                "line-mark block=0 task=\"Buy \\\"bread\\\"\" done=true",
                "space-lines snapshot=2 space=\"Board\" caret=- buttons=- marks=0 unix-ms=2500",
                "linked snapshot=1 space=\"Plan\" count=2 open=true unix-ms=3000",
                "linked-task ix=0 title=\"Buy \\\"bread\\\"\" done=true",
                "linked-task ix=1 title=\"Call\" done=false",
                "linked-session ix=0 when=\"Today 14:05\" focused=\"25 min\" mode=pomodoro task=\"Buy \\\"bread\\\"\"",
                "linked-session ix=1 when=\"Wednesday 4 November 09:30\" focused=\"<1 min\" mode=stopwatch task=-",
                "linked snapshot=2 space=\"Board\" count=0 open=false unix-ms=3100",
            ]
        );
    }

    #[test]
    fn review_lines_print_what_the_overlay_shows() {
        let mut report = FocusReport::default();
        let progress = |question: &str, left| ReviewProgress {
            question: question.into(),
            left,
            again: 1,
            total: 3,
        };
        for (at, shows) in [
            (1_000, ReviewShows::Closed),
            (1_100, ReviewShows::Question(progress("Say \"hi\"", 3))),
            (1_200, ReviewShows::Answer(progress("Say \"hi\"", 3))),
            (
                1_300,
                ReviewShows::Done {
                    total: 3,
                    needed_again: 1,
                },
            ),
        ] {
            report.review.push((
                at,
                ReviewSnapshot {
                    space: "Deck".into(),
                    cards: 3,
                    shows,
                },
            ));
        }
        assert_eq!(
            report.lines(),
            vec![
                "review snapshot=1 space=\"Deck\" cards=3 state=closed question=- left=0 again=0 total=0 unix-ms=1000",
                "review snapshot=2 space=\"Deck\" cards=3 state=question question=\"Say \\\"hi\\\"\" left=3 again=1 total=3 unix-ms=1100",
                "review snapshot=3 space=\"Deck\" cards=3 state=answer question=\"Say \\\"hi\\\"\" left=3 again=1 total=3 unix-ms=1200",
                "review snapshot=4 space=\"Deck\" cards=3 state=done question=- left=0 again=1 total=3 unix-ms=1300",
            ]
        );
    }

    #[test]
    fn the_timer_history_and_sounds_print_each_change() {
        let mut report = FocusReport::default();
        report.timer.push((
            5_000,
            TimerSnapshot {
                state: "running",
                mode: "pomodoro",
                phase: Some("focus"),
                shown: "24:13".into(),
                title: "24:13 \u{b7} Flumen".into(),
                task: Some("Write \"it\"".into()),
                spaces: vec!["Plan".into(), "Board".into()],
                cycle: 1,
                ends: Some(Timestamp::from_millis(1_457_990)),
                read: ReadAt(Timestamp::from_millis(4_999)),
            },
        ));
        report.timer.push((
            6_000,
            TimerSnapshot {
                state: "idle",
                mode: "stopwatch",
                phase: None,
                shown: "00:00".into(),
                title: "Flumen".into(),
                task: None,
                spaces: vec![],
                cycle: 0,
                ends: None,
                read: ReadAt(Timestamp::from_millis(5_999)),
            },
        ));
        let row = |time: &str, task: Option<&str>, spaces: Vec<(String, bool)>| HistoryRowLine {
            time: time.into(),
            focused: "25 min".into(),
            worked_ms: 1_500_000,
            mode: "pomodoro",
            ending: "completed",
            task: task.map(Into::into),
            spaces,
        };
        report.history.push((
            7_000,
            HistorySnapshot {
                days: vec![
                    HistoryDayLine {
                        heading: "Today".into(),
                        total: "50 min".into(),
                        total_ms: 3_000_000,
                        rows: vec![
                            row("14:05", Some("Write"), vec![("Old".into(), true)]),
                            row("09:30", None, vec![]),
                        ],
                    },
                    HistoryDayLine {
                        heading: "Yesterday".into(),
                        total: "25 min".into(),
                        total_ms: 1_500_000,
                        rows: vec![row("23:59", None, vec![])],
                    },
                ],
            },
        ));
        report.faces.push((
            5_010,
            FaceSnapshot {
                state: "running",
                shown: "24:13".into(),
            },
        ));
        report.faces.push((
            6_010,
            FaceSnapshot {
                state: "idle",
                shown: "00:00".into(),
            },
        ));
        report.sounds.push((8_000, "tick"));
        report.sounds.push((9_000, "pause"));
        report.toasts.push((
            9_000,
            "pause",
            "Focus interval done",
            "Time for a short break.",
        ));
        assert_eq!(
            report.lines(),
            vec![
                "timer snapshot=1 state=running mode=pomodoro phase=focus shown=24:13 \
                 title=\"24:13 \u{b7} Flumen\" task=\"Write \\\"it\\\"\" spaces=2 cycle=1 ends=1457990 \
                 clock=4999 unix-ms=5000",
                "timer-pick space=\"Plan\"",
                "timer-pick space=\"Board\"",
                "timer snapshot=2 state=idle mode=stopwatch phase=- shown=00:00 title=\"Flumen\" \
                 task=- spaces=0 cycle=0 ends=- clock=5999 unix-ms=6000",
                "focus-face snapshot=1 state=running shown=24:13 unix-ms=5010",
                "focus-face snapshot=2 state=idle shown=00:00 unix-ms=6010",
                "history snapshot=1 days=2 rows=3 unix-ms=7000",
                "history-day ix=0 heading=\"Today\" total=\"50 min\" total-ms=3000000 rows=2",
                "history-row ix=0 day=0 time=14:05 focused=\"25 min\" worked-ms=1500000 \
                 mode=pomodoro ending=completed task=\"Write\" links=1",
                "history-link row=0 space=\"Old\" trashed=true",
                "history-row ix=1 day=0 time=09:30 focused=\"25 min\" worked-ms=1500000 \
                 mode=pomodoro ending=completed task=- links=0",
                "history-day ix=1 heading=\"Yesterday\" total=\"25 min\" total-ms=1500000 rows=1",
                "history-row ix=2 day=1 time=23:59 focused=\"25 min\" worked-ms=1500000 \
                 mode=pomodoro ending=completed task=- links=0",
                "sound verb=tick unix-ms=8000",
                "sound verb=pause unix-ms=9000",
                "toast verb=pause title=\"Focus interval done\" body=\"Time for a short break.\" unix-ms=9000",
            ]
        );
    }

    #[test]
    fn a_float_face_is_kept_when_its_own_place_changed() {
        let face = |at, place, shown: &str| FloatFace {
            place,
            state: "running",
            shown: shown.to_owned(),
            ring: Ring::Off,
            read: ReadAt(Timestamp::from_millis(at)),
        };
        let mut kept = vec![];
        for (at, (place, shown)) in (0..).zip([
            ("icon", "24:13"),
            ("popup", "24:13"),
            ("icon", "24:13"),
            ("popup", "24:13"),
            ("icon", "24:12"),
            ("popup", "24:13"),
            ("popup", "24:12"),
        ]) {
            keep_face(&mut kept, face(at, place, shown));
        }
        let kept: Vec<(&str, &str)> = kept
            .iter()
            .map(|(_, face)| (face.place, face.shown.as_str()))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("icon", "24:13"),
                ("popup", "24:13"),
                ("icon", "24:12"),
                ("popup", "24:12"),
            ]
        );
    }

    #[test]
    fn float_lines_print_each_family_with_its_time() {
        let state = |main, popup, hotkey: Option<&str>, status| FloatSnapshot {
            main,
            icon: "shown",
            popup,
            tray: "pretend",
            hotkey: hotkey.map(str::to_owned),
            hotkey_status: status,
        };
        let mut states = vec![];
        for snapshot in [
            state("shown", "closed", Some("Ctrl+Alt+N"), "pretend"),
            state("shown", "closed", Some("Ctrl+Alt+N"), "pretend"),
            state("hidden", "capture", None, "off"),
        ] {
            keep_changed(&mut states, snapshot);
        }
        let mut at = 1000;
        for (time, _) in &mut states {
            *time = at;
            at += 1000;
        }
        let report = FloatReport {
            states,
            icon: vec![(
                3000,
                IconSnapshot {
                    monitor: r"\\.\DISPLAY1".into(),
                    rect: (-1856, 600, 70, 70),
                    dpi: 120,
                    offset: (1480, 504),
                },
            )],
            faces: vec![
                (
                    4000,
                    FloatFace {
                        place: "popup",
                        state: "running",
                        shown: "24:13".into(),
                        ring: Ring::Part(0.25),
                        read: ReadAt(Timestamp::from_millis(3999)),
                    },
                ),
                (
                    4010,
                    FloatFace {
                        place: "icon",
                        state: "running",
                        shown: "03:10".into(),
                        ring: Ring::Whole,
                        read: ReadAt(Timestamp::from_millis(4009)),
                    },
                ),
                (
                    4020,
                    FloatFace {
                        place: "icon",
                        state: "idle",
                        shown: "00:00".into(),
                        ring: Ring::Off,
                        read: ReadAt(Timestamp::from_millis(4019)),
                    },
                ),
            ],
            events: vec![(5000, "hotkey"), (5100, "tray-menu-quit")],
            captures: vec![(6000, "saved", "Call \"Ann\"\nback".into())],
            foreground: vec![(7000, "returned", Some(true)), (7100, "none", None)],
            ignored: vec![(8000, "dismiss-escape", "the popup is closed")],
            bars: vec![(
                9000,
                BarSnapshot {
                    view: "capture",
                    kind: "card",
                    width: 720,
                    height: 48,
                    hints: true,
                    menu: "none",
                    dest: "Anatomy".into(),
                    chip: "3 in".into(),
                    shape: (0, 10, 900, 100),
                },
            )],
            icon_widths: vec![],
            icon_lit: vec![],
            saved: vec![(
                9100,
                SavedLine {
                    kind: "cards",
                    to: "note",
                    name: "Anatomy".into(),
                    count: 4,
                },
            )],
        };
        assert_eq!(
            report.lines(),
            [
                "float snapshot=1 main=shown icon=shown popup=closed tray=pretend \
                 hotkey=Ctrl+Alt+N hotkey-status=pretend unix-ms=1000",
                "float snapshot=2 main=hidden icon=shown popup=capture tray=pretend hotkey=off \
                 hotkey-status=off unix-ms=2000",
                r#"float-icon snapshot=1 monitor="\\\\.\\DISPLAY1" rect=-1856,600,70,70 dpi=120 offset=1480,504 unix-ms=3000"#,
                "float-face snapshot=1 where=popup state=running shown=24:13 ring=0.250 \
                 clock=3999 unix-ms=4000",
                "float-face snapshot=2 where=icon state=running shown=03:10 ring=whole \
                 clock=4009 unix-ms=4010",
                "float-face snapshot=3 where=icon state=idle shown=00:00 ring=- \
                 clock=4019 unix-ms=4020",
                "float-event kind=hotkey unix-ms=5000",
                "float-event kind=tray-menu-quit unix-ms=5100",
                r#"float-capture outcome=saved text="Call \"Ann\"\nback" unix-ms=6000"#,
                "float-foreground action=returned ok=true unix-ms=7000",
                "float-foreground action=none ok=- unix-ms=7100",
                r#"float-ignored kind=dismiss-escape why="the popup is closed" unix-ms=8000"#,
                r#"float-bar snapshot=1 view=capture kind=card size=720x48 hints=true menu=none dest="Anatomy" chip="3 in" shape=0,10,900,100 unix-ms=9000"#,
                r#"float-saved kind=cards to=note name="Anatomy" count=4 unix-ms=9100"#,
            ]
        );
    }
}
