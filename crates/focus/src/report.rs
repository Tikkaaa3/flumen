//! Numbers `--report-latency` prints when the app quits.

use std::time::Duration;

use gpui::{App, Global};

/// Present only under `--report-latency`.
#[derive(Default)]
pub struct Report {
    /// The background pass that shaped every block of the first document.
    pub measured: Option<Measured>,
    /// Per edit, from the input reaching the editor to the start of the
    /// frame after the one that drew it, as M0 measured.
    pub latencies: Vec<Duration>,
}

pub struct Measured {
    pub blocks: usize,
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
                "measure-all blocks={} shape-ms={:.1} passes={} wall-ms={:.1}",
                m.blocks,
                ms(m.shaping),
                m.passes,
                ms(m.wall)
            ));
        }
        if !self.latencies.is_empty() {
            let mut sorted = self.latencies.clone();
            sorted.sort();
            let at = |q: f64| ms(sorted[((sorted.len() - 1) as f64 * q).round() as usize]);
            lines.push(format!(
                "edit-latency n={} p50={:.2} p95={:.2} max={:.2}",
                sorted.len(),
                at(0.5),
                at(0.95),
                at(1.0)
            ));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_line_reads_nearest_rank_percentiles() {
        let report = Report {
            measured: None,
            latencies: (1..=20).rev().map(Duration::from_millis).collect(),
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
