//! Numbers `--report-latency` and `--report-pages` print when the app
//! quits.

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
        for (name, samples) in [
            ("edit-latency", &self.latencies),
            ("editor-frame-ms", &self.frames),
            ("frame-gap-ms", &self.gaps),
        ] {
            if samples.is_empty() {
                continue;
            }
            let mut sorted = samples.clone();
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
