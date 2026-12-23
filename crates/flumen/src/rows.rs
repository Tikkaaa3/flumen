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
    /// the row's left edge. The last one is the row's end. In a row with
    /// right-to-left text the x don't rise with the bytes.
    pub stops: Vec<(u32, Pixels)>,
    /// Only for a row with right-to-left text: each cluster's first byte
    /// and its x range, left to right, so a selection can cover the
    /// clusters it holds wherever they stand. Empty in any other row, where
    /// a selection runs from one stop to another.
    pub cells: Vec<(u32, Range<Pixels>)>,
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
    // In a row with right-to-left text two offsets can share an x where the
    // direction changes; the one that bounds the cluster under `x` wins, as
    // Windows hit-tests it.
    let cells = &rows[row].cells;
    let hit = cells
        .iter()
        .find(|(_, span)| span.start <= x && x < span.end)
        .map(|&(byte, _)| {
            let after = cells
                .iter()
                .map(|(other, _)| *other)
                .filter(|other| *other > byte)
                .min()
                .unwrap_or(rows[row].bytes.end);
            (byte, after)
        });
    let rank = |&(byte, at): &(u32, Pixels)| {
        let bounds_hit = hit.is_some_and(|(first, after)| byte == first || byte == after);
        (f32::from((at - x).abs()), !bounds_hit)
    };
    let (offset, _) = stops
        .iter()
        .min_by(|a, b| {
            let (da, ha) = rank(a);
            let (db, hb) = rank(b);
            if hit.is_some() && (da - db).abs() < 0.01 {
                ha.cmp(&hb)
            } else {
                da.total_cmp(&db)
            }
        })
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
    if glyphs.windows(2).any(|pair| pair[1].0 < pair[0].0) {
        return mixed_line_rows(layout, wraps, &glyphs, line, start);
    }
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
            cells: vec![],
        });
    }
    rows
}

/// `line_rows` for a line with right-to-left text, whose glyphs (left to
/// right) don't keep to byte order. The framework (vendor/gpui-pre, see
/// its `line_layout_bidi`) wraps such a line in typing order, lays each
/// row out on its own and starts each wrapped row with an inkless marker
/// glyph holding the row's first byte at its left edge; its
/// `x_for_index` stands a caret where Windows would. Each stop is that x;
/// a row's end is its right edge, or for the last row the trailing edge of
/// the last character typed.
fn mixed_line_rows(
    layout: &LineLayout,
    wraps: &[WrapBoundary],
    glyphs: &[(u32, Pixels)],
    line: usize,
    start: u32,
) -> Vec<Row> {
    // Clusters left to right: first byte, left and right x.
    let mut clusters: Vec<(u32, Pixels, Pixels)> = vec![];
    for &(byte, x) in glyphs {
        if clusters.last().is_some_and(|(last, ..)| *last == byte) {
            continue;
        }
        if let Some(last) = clusters.last_mut() {
            last.2 = x;
        }
        clusters.push((byte, x, x));
    }
    if let Some(last) = clusters.last_mut() {
        last.2 = layout.width;
    }
    let mut starts = vec![(0u32, px(0.))];
    starts.extend(wraps.iter().map(|boundary| {
        let glyph = &layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
        (glyph.index as u32, glyph.position.x)
    }));
    let mut rows = vec![];
    for (ix, &(from, from_x)) in starts.iter().enumerate() {
        let last = ix + 1 == starts.len();
        let (to, to_x) = starts
            .get(ix + 1)
            .copied()
            .unwrap_or((layout.len as u32, layout.width));
        let cells: Vec<(u32, Range<Pixels>)> = clusters
            .iter()
            .filter(|(byte, left, right)| {
                *byte >= from && *byte < to && *left >= from_x && *left < to_x && right > left
            })
            .map(|(byte, left, right)| (start + byte, *left - from_x..*right - from_x))
            .collect();
        let mut bytes: Vec<u32> = cells.iter().map(|(byte, _)| *byte - start).collect();
        bytes.push(from);
        bytes.sort_unstable();
        bytes.dedup();
        let mut stops: Vec<(u32, Pixels)> = bytes
            .into_iter()
            .map(|byte| (start + byte, layout.x_for_index(byte as usize) - from_x))
            .collect();
        let end_x = if last {
            layout.x_for_index(to as usize)
        } else {
            to_x
        };
        stops.push((start + to, end_x - from_x));
        rows.push(Row {
            line,
            bytes: start + from..start + to,
            stops,
            cells,
        });
    }
    rows
}

/// The x ranges on `row` a selection of `lo..hi` covers, left to right:
/// from the caret at `lo` to the caret at `hi`, or in a row with
/// right-to-left text each run of selected clusters that stand together.
pub fn spans(rows: &[Row], row: usize, lo: u32, hi: u32) -> Vec<Range<Pixels>> {
    if rows[row].cells.is_empty() {
        return vec![x_for(rows, row, lo)..x_for(rows, row, hi)];
    }
    let mut spans: Vec<Range<Pixels>> = vec![];
    for (byte, x) in &rows[row].cells {
        if *byte < lo || *byte >= hi {
            continue;
        }
        match spans.last_mut() {
            Some(span) if (span.end - x.start).abs() < px(0.5) => span.end = x.end,
            _ => spans.push(x.clone()),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    //! Right-to-left text. These also test the framework patch the rows
    //! rely on (vendor/gpui-pre `line_layout_bidi`, vendor/gpui-pre-windows
    //! `place_glyph_run`): if a framework upgrade drops it, they fail.
    use std::sync::{Arc, OnceLock};

    use gpui::{
        FontId, GlyphId, LineLayout, ShapedGlyph, ShapedRun, TextRun, TextSystem, WindowTextSystem,
        black, font, point, px,
    };

    use super::*;

    /// A line from glyphs given as (byte index, x), left to right.
    fn line(glyphs: &[(usize, f32)], width: f32, len: usize) -> LineLayout {
        LineLayout {
            font_size: px(14.),
            width: px(width),
            ascent: px(10.),
            descent: px(4.),
            runs: vec![ShapedRun {
                font_id: FontId(0),
                glyphs: glyphs
                    .iter()
                    .map(|&(index, x)| ShapedGlyph {
                        id: GlyphId(1),
                        position: point(px(x), px(0.)),
                        index,
                        is_emoji: false,
                    })
                    .collect(),
            }],
            len,
        }
    }

    /// "ab", three two-byte right-to-left letters X Y Z (bytes 2, 4, 6)
    /// drawn Z Y X, then "c": `a b Z Y X c`, each 10 px wide.
    fn mixed() -> LineLayout {
        line(
            &[(0, 0.), (1, 10.), (6, 20.), (4, 30.), (2, 40.), (8, 50.)],
            60.,
            9,
        )
    }

    #[test]
    fn caret_stands_where_windows_puts_it_in_a_mixed_line() {
        let layout = mixed();
        let x = |index| f32::from(layout.x_for_index(index));
        assert_eq!(x(0), 0.);
        assert_eq!(x(1), 10.);
        // After b, before X: b's right edge, where the caret stands after
        // typing b.
        assert_eq!(x(2), 20.);
        // Inside the right-to-left run: X's left edge, which is Y's right.
        assert_eq!(x(4), 40.);
        assert_eq!(x(6), 30.);
        // After Z, typed last in the run, before c: Z's left edge.
        assert_eq!(x(8), 20.);
        assert_eq!(x(9), 60.);
    }

    #[test]
    fn caret_in_a_right_to_left_line() {
        let layout = line(&[(4, 0.), (2, 10.), (0, 20.)], 30., 6);
        let x = |index| f32::from(layout.x_for_index(index));
        assert_eq!(x(0), 30., "before the first letter: its right edge");
        assert_eq!(x(2), 20.);
        assert_eq!(x(4), 10.);
        assert_eq!(x(6), 0., "after the last letter typed: its left edge");
    }

    #[test]
    fn a_click_finds_the_nearest_caret_position() {
        let layout = mixed();
        assert_eq!(layout.closest_index_for_x(px(1.)), 0);
        assert_eq!(layout.closest_index_for_x(px(39.)), 4);
        assert_eq!(layout.closest_index_for_x(px(31.)), 6);
        assert_eq!(layout.closest_index_for_x(px(59.)), 9);
        // Bytes 2 and 8 both stand at x 20, b's right edge and Z's left:
        // a click on b's side gives 2, on Z's side 8, after Z.
        assert_eq!(layout.closest_index_for_x(px(19.)), 2);
        assert_eq!(layout.closest_index_for_x(px(21.)), 8);
        let rows = line_rows(&layout, &[], 0, 100);
        assert_eq!(offset_at(&rows, 0, px(19.)).0, 102);
        assert_eq!(offset_at(&rows, 0, px(21.)).0, 108);
        assert_eq!(offset_at(&rows, 0, px(39.)).0, 104);
    }

    #[test]
    fn left_to_right_lines_answer_as_upstream() {
        let layout = line(&[(0, 0.), (1, 10.), (2, 20.)], 30., 3);
        assert_eq!(layout.x_for_index(1), px(10.));
        assert_eq!(layout.x_for_index(3), px(30.));
        assert_eq!(layout.closest_index_for_x(px(12.)), 1);
        let rows = line_rows(&layout, &[], 0, 0);
        assert!(rows[0].cells.is_empty());
        assert_eq!(spans(&rows, 0, 1, 3), vec![px(10.)..px(30.)]);
    }

    #[test]
    fn rows_of_a_mixed_line() {
        let rows = line_rows(&mixed(), &[], 0, 100);
        let row = &rows[0];
        assert_eq!(row.bytes, 100..109);
        let stops: Vec<(u32, f32)> = row.stops.iter().map(|(b, x)| (*b, f32::from(*x))).collect();
        assert_eq!(
            stops,
            vec![
                (100, 0.),
                (101, 10.),
                (102, 20.),
                (104, 40.),
                (106, 30.),
                (108, 20.),
                (109, 60.)
            ]
        );
        // Selecting "bX" covers b and X, which stand apart.
        assert_eq!(
            spans(&rows, 0, 101, 104),
            vec![px(10.)..px(20.), px(40.)..px(50.)]
        );
        // Selecting "XYZ" covers the run whole.
        assert_eq!(spans(&rows, 0, 102, 108), vec![px(20.)..px(50.)]);
    }

    fn text_system() -> WindowTextSystem {
        static TEXT_SYSTEM: OnceLock<Arc<TextSystem>> = OnceLock::new();
        let text_system = TEXT_SYSTEM
            .get_or_init(|| Arc::new(TextSystem::new(crate::platform::text_system())))
            .clone();
        WindowTextSystem::new(text_system)
    }

    fn shape(text: &str, wrap: Option<f32>) -> Vec<WrappedLine> {
        let run = TextRun {
            len: text.len(),
            font: font(crate::platform::UI_FONT),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        text_system()
            .shape_text(text.to_string().into(), px(14.), &[run], wrap.map(px), None)
            .expect("shapes")
            .into_iter()
            .collect()
    }

    fn glyphs(layout: &LineLayout) -> Vec<(usize, f32)> {
        layout
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .map(|glyph| (glyph.index, f32::from(glyph.position.x)))
            .collect()
    }

    #[test]
    fn arabic_is_drawn_right_to_left() {
        // "Study 3": the digit stands left of the word, as Windows puts it.
        let text = "الدراسة 3";
        let lines = shape(text, None);
        let layout = &lines[0].unwrapped_layout;
        let glyphs = glyphs(layout);
        assert!(glyphs.windows(2).all(|pair| pair[0].1 <= pair[1].1 + 0.01));
        let digit = text.find('3').unwrap();
        assert_eq!(glyphs[0].0, digit, "the digit comes first from the left");
        // The word's first letter is its rightmost glyph.
        assert_eq!(glyphs.last().unwrap().0, 0);
        assert!(layout.width > px(40.));
    }

    /// The text's characters as they stand from left to right.
    fn seen(text: &str, wrap: Option<f32>) -> Vec<String> {
        wrapped_rows(&shape(text, wrap))
            .iter()
            .map(|row| {
                let mut cells = row.cells.clone();
                cells.sort_by(|a, b| f32::from(a.1.start).total_cmp(&f32::from(b.1.start)));
                cells
                    .iter()
                    .map(|(byte, _)| text[*byte as usize..].chars().next().unwrap())
                    .collect()
            })
            .collect()
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "right-to-left text isn't placed right on a Mac yet"
    )]
    fn a_line_that_starts_in_arabic_runs_right_to_left_as_a_whole() {
        // Closing punctuation stands left of the last word, a Latin word
        // left of the Arabic before it, and a count right of what it counts.
        assert_eq!(seen("نقل.", None), [".".to_string() + "لقن"]);
        assert_eq!(seen("نقل...", None), ["...".to_string() + "لقن"]);
        assert_eq!(seen("نقل Ab.", None), [".Ab ".to_string() + "لقن"]);
        assert_eq!(
            seen("2 نقل · 3 مع", None),
            ["عم".to_string() + " 3 · " + "لقن" + " 2"]
        );
        // One that starts in Latin letters keeps running left to right.
        assert_eq!(seen("Ab نقل.", None), ["Ab ".to_string() + "لقن" + "."]);
        // The line starts at its left edge, wherever its spaces stand.
        for text in ["نقل.", "نقل Ab ", "2 نقل"] {
            let lines = shape(text, None);
            let glyphs = glyphs(&lines[0].unwrapped_layout);
            assert!(glyphs[0].1.abs() < 1.5, "{text}: starts at {}", glyphs[0].1);
            let width = f32::from(lines[0].unwrapped_layout.width);
            assert!(glyphs.iter().all(|g| g.1 <= width), "{text}");
        }
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "right-to-left text isn't placed right on a Mac yet"
    )]
    fn every_row_of_a_paragraph_runs_the_way_the_paragraph_does() {
        // The second row starts with a Latin word and still runs right to
        // left, and the space each row breaks at doesn't push it in.
        let text = "نقل نقل نقل نقل نقل نقل Windows نقل.";
        let width = f32::from(
            shape("نقل نقل نقل نقل نقل نقل ", None)[0]
                .unwrapped_layout
                .width,
        );
        let rows = seen(text, Some(width + 6.));
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows[0].starts_with('ل'), "{rows:?}");
        assert!(
            rows[1].starts_with('.') && rows[1].ends_with("Windows"),
            "{rows:?}"
        );
    }

    #[test]
    fn hebrew_is_drawn_right_to_left() {
        let text = "שלום";
        let lines = shape(text, None);
        let indices: Vec<usize> = glyphs(&lines[0].unwrapped_layout)
            .iter()
            .map(|g| g.0)
            .collect();
        assert_eq!(indices, vec![6, 4, 2, 0]);
    }

    #[test]
    fn left_to_right_text_keeps_byte_order() {
        for text in [
            "Weekly planning",
            "Fälligkeitsdatum",
            "कोई तारीख नहीं",
            "日本語のテキスト",
            "Tiếng Việt",
        ] {
            let lines = shape(text, None);
            let glyphs = glyphs(&lines[0].unwrapped_layout);
            assert!(
                glyphs.windows(2).all(|pair| pair[0].0 <= pair[1].0),
                "{text}"
            );
            assert!(
                glyphs.windows(2).all(|pair| pair[0].1 <= pair[1].1),
                "{text}"
            );
        }
    }

    #[test]
    fn a_wrapped_arabic_paragraph_breaks_in_typing_order() {
        let text = "المجلد الذي يعمل فيه هذا التطبيق. تُنشأ الملاحظات الجديدة فيه، ويبدأ الاستعراض والبحث منه.";
        let lines = shape(text, Some(200.));
        let rows = wrapped_rows(&lines);
        assert!(rows.len() >= 3, "{} rows", rows.len());
        assert_eq!(rows[0].bytes.start, 0);
        for pair in rows.windows(2) {
            assert_eq!(pair[0].bytes.end, pair[1].bytes.start, "rows follow on");
            // Rows break between words, after a space.
            assert!(text[..pair[1].bytes.start as usize].ends_with(' '));
        }
        assert_eq!(rows.last().unwrap().bytes.end as usize, text.len());
        for row in &rows {
            assert!(!row.cells.is_empty());
            for (_, x) in &row.stops {
                assert!(*x >= px(0.) && *x <= px(201.), "stop at {x:?}");
            }
            // The row's first byte is its rightmost letter: the row reads
            // right to left from there.
            let first = row
                .cells
                .iter()
                .find(|(byte, _)| *byte == row.bytes.start)
                .unwrap();
            let letters = row.cells.iter().filter(|(byte, _)| {
                text[*byte as usize..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphabetic)
            });
            assert!(letters.clone().count() > 3);
            assert!(letters.into_iter().all(|(_, x)| x.start <= first.1.start));
        }
        // Each row is laid out as a line of its own and painted from its
        // left edge: position_for_index stays within the row.
        let line = &lines[0];
        for row in &rows {
            let at = line
                .position_for_index(row.bytes.start as usize, px(20.))
                .unwrap();
            assert!(at.x >= px(0.) && at.x <= px(201.));
        }
    }
}
