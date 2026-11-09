//! Numbers `--report-latency`, `--report-pages`, and `--report-ink` print
//! when the app quits.

use std::time::Duration;

use focus_model::BlockId;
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
    /// The time each frame drawn after a wheel turn took, as `frames`.
    pub scroll_frames: Vec<Duration>,
    /// From the start of one frame drawn after a wheel turn to the start of
    /// the next, when that one follows a wheel turn too: the frame interval
    /// while the wheel keeps turning.
    pub scroll_gaps: Vec<Duration>,
}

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
        lines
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

    /// A header line per snapshot, counted from 1, then one line per
    /// stroke in paint order, sheets counted from 1, then what the frames
    /// painted: the first frame, the last, and how many left strokes for
    /// later.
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
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            ..Report::default()
        };
        assert_eq!(
            scrolled.lines(),
            [
                "editor-frame-ms n=2 p50=9.00 p95=9.00 max=9.00",
                "later-frame-ms n=1 p50=9.00 p95=9.00 max=9.00",
                "scroll-frame-ms n=1 p50=9.00 p95=9.00 max=9.00",
                "scroll-gap-ms n=1 p50=6.95 p95=6.95 max=6.95",
            ],
            "the wheel's lines follow the frame lines"
        );
    }
}
