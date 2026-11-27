//! The visual rows of wrapped text and where a caret sits on them, shared
//! by the editor's blocks and the multi-line text field.

use std::ops::Range;

use gpui::{LineLayout, Pixels, WrapBoundary, WrappedLine, px};

/// Which side of a soft wrap a caret sits on when its offset ends one row
/// and starts the next.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Affinity {
    /// At the start of the later row.
    #[default]
    Downstream,
    /// At the end of the earlier row, after End or a click past a row's end.
    Upstream,
}

/// One visual row of a text.
#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    /// The `'\n'`-separated line it belongs to.
    pub line: usize,
    pub bytes: Range<u32>,
    /// Caret positions in byte order: byte offset in the text and x from
    /// the row's left edge. The last one is the row's end.
    pub stops: Vec<(u32, Pixels)>,
}

/// The row a caret at `offset` is drawn on. `rows` isn't empty.
pub fn row_of(rows: &[Row], offset: u32, affinity: Affinity) -> usize {
    let last = rows.len() - 1;
    let ix = rows
        .iter()
        .position(|row| offset < row.bytes.end)
        .unwrap_or(last);
    let ix = if offset < rows[ix].bytes.start {
        ix.saturating_sub(1)
    } else {
        ix
    };
    if affinity == Affinity::Upstream
        && ix > 0
        && offset == rows[ix].bytes.start
        && rows[ix - 1].line == rows[ix].line
    {
        return ix - 1;
    }
    ix
}

/// The x of `offset` on `row`, from the text's left edge.
pub fn x_for(rows: &[Row], row: usize, offset: u32) -> Pixels {
    let stops = &rows[row].stops;
    stops
        .iter()
        .find(|(byte, _)| *byte >= offset)
        .or(stops.last())
        .map_or(px(0.), |(_, x)| *x)
}

/// The caret offset nearest `x` on `row`, with the affinity that keeps the
/// caret on that row.
pub fn offset_at(rows: &[Row], row: usize, x: Pixels) -> (u32, Affinity) {
    let stops = &rows[row].stops;
    let (offset, _) = stops
        .iter()
        .min_by(|(_, a), (_, b)| f32::from((*a - x).abs()).total_cmp(&f32::from((*b - x).abs())))
        .copied()
        .unwrap_or((rows[row].bytes.start, px(0.)));
    (offset, end_affinity(rows, row, offset))
}

/// Upstream for the end of a row that wraps onto the next, which is also
/// the next row's start.
pub fn end_affinity(rows: &[Row], row: usize, offset: u32) -> Affinity {
    let wraps = rows
        .get(row + 1)
        .is_some_and(|next| next.line == rows[row].line);
    if wraps && offset == rows[row].bytes.end {
        Affinity::Upstream
    } else {
        Affinity::Downstream
    }
}

/// The rows of a text shaped by `shape_text`, one `WrappedLine` per
/// `'\n'`-separated line.
pub fn wrapped_rows(lines: &[WrappedLine]) -> Vec<Row> {
    let mut rows = vec![];
    let mut start = 0u32;
    for (line_ix, line) in lines.iter().enumerate() {
        let layout = &line.unwrapped_layout;
        rows.extend(line_rows(layout, line.wrap_boundaries(), line_ix, start));
        start += layout.len as u32 + 1;
    }
    rows
}

/// The visual rows of one `'\n'`-separated line that starts at byte
/// `start` of its text, cut at its wrap boundaries.
pub fn line_rows(layout: &LineLayout, wraps: &[WrapBoundary], line: usize, start: u32) -> Vec<Row> {
    let glyphs: Vec<(u32, Pixels)> = layout
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter())
        .map(|glyph| (glyph.index as u32, glyph.position.x))
        .collect();
    let mut starts = vec![(0u32, px(0.))];
    starts.extend(wraps.iter().map(|boundary| {
        let glyph = &layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
        (glyph.index as u32, glyph.position.x)
    }));
    let mut rows = vec![];
    for (ix, &(from, from_x)) in starts.iter().enumerate() {
        let (to, to_x) = starts
            .get(ix + 1)
            .copied()
            .unwrap_or((layout.len as u32, layout.width));
        let mut stops: Vec<(u32, Pixels)> = vec![];
        for &(byte, x) in &glyphs {
            if byte >= from
                && byte < to
                && stops.last().is_none_or(|(last, _)| *last < start + byte)
            {
                stops.push((start + byte, x - from_x));
            }
        }
        if stops.first().is_none_or(|(first, _)| *first > start + from) {
            stops.insert(0, (start + from, px(0.)));
        }
        stops.push((start + to, to_x - from_x));
        rows.push(Row {
            line,
            bytes: start + from..start + to,
            stops,
        });
    }
    rows
}
