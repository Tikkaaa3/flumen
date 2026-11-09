//! Text layout for one block, independent of where a surface places it.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::rc::Rc;

use focus_model::{Block, BlockId, BlockKind, HeadingLevel, Mark, Rev};
use gpui::{
    FontId, FontStyle, FontWeight, GlyphId, LineLayout, Pixels, SharedString, TextRun, Window,
    WrapBoundary, black, font, px, underline_y_offset,
};

use crate::platform::{MONO_FONT, UI_FONT};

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

/// One visual row of a block.
#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    /// The `'\n'`-separated line it belongs to.
    pub line: usize,
    pub bytes: Range<u32>,
    /// Caret positions in byte order: block byte offset and x from the row's
    /// left edge. The last one is the row's end.
    pub stops: Vec<(u32, Pixels)>,
}

/// How a kind looks, in pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BlockStyle {
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub weight: FontWeight,
    pub mono: bool,
    /// Room left of the text for a list marker or checkbox.
    pub inset: Pixels,
    /// Space above the block in a column.
    pub before: Pixels,
    /// Space inside the block above and below the text, for a code block's
    /// background.
    pub pad: Pixels,
}

impl BlockStyle {
    pub fn of(kind: BlockKind) -> BlockStyle {
        let text = BlockStyle {
            font_size: px(16.),
            line_height: px(26.),
            weight: FontWeight::NORMAL,
            mono: false,
            inset: px(0.),
            before: px(8.),
            pad: px(0.),
        };
        let heading = |size: f32, line: f32, before: f32, weight| BlockStyle {
            font_size: px(size),
            line_height: px(line),
            weight,
            before: px(before),
            ..text
        };
        match kind {
            BlockKind::Paragraph => text,
            BlockKind::Heading(HeadingLevel::One) => heading(28., 38., 20., FontWeight::BOLD),
            BlockKind::Heading(HeadingLevel::Two) => heading(22., 32., 16., FontWeight::BOLD),
            BlockKind::Heading(HeadingLevel::Three) => heading(18., 28., 12., FontWeight::SEMIBOLD),
            BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Check { .. } => BlockStyle {
                inset: px(28.),
                before: px(4.),
                ..text
            },
            BlockKind::Code => BlockStyle {
                font_size: px(14.),
                line_height: px(22.),
                mono: true,
                inset: px(12.),
                pad: px(8.),
                ..text
            },
        }
    }
}

/// What one visual row paints, copied out of the one shaping. x runs from
/// the row's left edge and y from its line-box top.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RowInk {
    pub glyphs: Vec<GlyphInk>,
    pub width: Pixels,
    pub baseline: Pixels,
    pub underline_y: Pixels,
    pub backgrounds: Vec<Range<Pixels>>,
    pub strike: Option<Stroke>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GlyphInk {
    pub font: FontId,
    pub id: GlyphId,
    /// x from the previous glyph of the row, or from the row's left edge
    /// for its first glyph. The painter adds these in order, as GPUI's
    /// `paint_line` does, so a glyph lands on the same subpixel.
    pub advance: Pixels,
    /// The glyph's own offset from the baseline.
    pub rise: Pixels,
    pub emoji: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub x: Range<Pixels>,
    pub y: Pixels,
}

/// The rows of one block and what each paints. Held in an `Rc` so a frame
/// can keep painting it after the cache moves on, and so an unchanged block
/// is never shaped again.
pub struct BlockLayout {
    rows: Vec<Row>,
    ink: Vec<RowInk>,
    muted: bool,
    pub style: BlockStyle,
}

impl BlockLayout {
    /// A layout from rows alone, which paints nothing. Motion and surface
    /// tests build these without a window.
    #[cfg(test)]
    pub fn from_rows(rows: Vec<Row>, style: BlockStyle) -> BlockLayout {
        BlockLayout {
            ink: vec![RowInk::default(); rows.len()],
            rows,
            muted: false,
            style,
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn ink(&self, row: usize) -> &RowInk {
        &self.ink[row]
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn line_height(&self) -> Pixels {
        self.style.line_height
    }

    /// The row a caret at `offset` is drawn on.
    pub fn row_of(&self, offset: u32, affinity: Affinity) -> usize {
        let last = self.rows.len() - 1;
        let ix = self
            .rows
            .iter()
            .position(|row| offset < row.bytes.end)
            .unwrap_or(last);
        let ix = if offset < self.rows[ix].bytes.start {
            ix.saturating_sub(1)
        } else {
            ix
        };
        if affinity == Affinity::Upstream
            && ix > 0
            && offset == self.rows[ix].bytes.start
            && self.rows[ix - 1].line == self.rows[ix].line
        {
            return ix - 1;
        }
        ix
    }

    /// The x of `offset` on `row`, from the text's left edge.
    pub fn x_for(&self, row: usize, offset: u32) -> Pixels {
        let stops = &self.rows[row].stops;
        stops
            .iter()
            .find(|(byte, _)| *byte >= offset)
            .or(stops.last())
            .map_or(px(0.), |(_, x)| *x)
    }

    /// The caret offset nearest `x` on `row`, with the affinity that keeps
    /// the caret on that row.
    pub fn offset_at(&self, row: usize, x: Pixels) -> (u32, Affinity) {
        let stops = &self.rows[row].stops;
        let (offset, _) = stops
            .iter()
            .min_by(|(_, a), (_, b)| {
                f32::from((*a - x).abs()).total_cmp(&f32::from((*b - x).abs()))
            })
            .copied()
            .unwrap_or((self.rows[row].bytes.start, px(0.)));
        let wraps = self
            .rows
            .get(row + 1)
            .is_some_and(|next| next.line == self.rows[row].line);
        let affinity = if wraps && offset == self.rows[row].bytes.end {
            Affinity::Upstream
        } else {
            Affinity::Downstream
        };
        (offset, affinity)
    }
}

/// Shapes a block's text at `width`. A shaping error leaves one empty row,
/// so the block still takes a line and accepts the caret.
pub fn shape(block: &Block, width: Pixels, window: &Window) -> BlockLayout {
    let style = BlockStyle::of(block.kind());
    let text = SharedString::from(block.text().to_owned());
    let runs = text_runs(block, &style);
    let wrap = wrap_width(&style, width);
    let muted = matches!(block.kind(), BlockKind::Check { done: true });
    let code = code_spans(block);
    let text_system = window.text_system();
    let glyph_width = |font| text_system.bounding_box(font, style.font_size).size.width;
    let mut rows = vec![];
    let mut ink = vec![];
    match text_system.shape_text(text, style.font_size, &runs, Some(wrap), None) {
        Ok(lines) => {
            let mut start = 0u32;
            for (line_ix, line) in lines.iter().enumerate() {
                let layout = &line.unwrapped_layout;
                let wraps = line.wrap_boundaries();
                rows.extend(line_rows(layout, wraps, line_ix, start));
                ink.extend(line_ink(
                    layout,
                    wraps,
                    start,
                    style.line_height,
                    &code,
                    muted,
                    &glyph_width,
                ));
                start += layout.len as u32 + 1;
            }
        }
        Err(error) => log_shape_error_once(&format!("{error:#}")),
    }
    if rows.is_empty() {
        rows.push(Row {
            line: 0,
            bytes: 0..0,
            stops: vec![(0, px(0.))],
        });
        ink.push(RowInk::default());
    }
    BlockLayout {
        rows,
        ink,
        muted,
        style,
    }
}

fn log_shape_error_once(error: &dyn std::fmt::Display) {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| eprintln!("focus: shaping a block failed: {error:#}"));
}

/// The visual rows of one `'\n'`-separated line that starts at block byte
/// `start`, cut at its wrap boundaries.
fn line_rows(layout: &LineLayout, wraps: &[WrapBoundary], line: usize, start: u32) -> Vec<Row> {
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

/// What each visual row of one line paints. This follows GPUI's
/// `paint_line` and `paint_line_background` (`text_system/line.rs`) step for
/// step, so a row paints the glyphs, backgrounds, and strike GPUI would.
/// `glyph_width` is a font's bounding-box width at the block's size, which
/// GPUI uses to widen a decoration that would otherwise be empty.
fn line_ink(
    layout: &LineLayout,
    wraps: &[WrapBoundary],
    start: u32,
    line_height: Pixels,
    code: &[Range<u32>],
    strike: bool,
    glyph_width: &dyn Fn(FontId) -> Pixels,
) -> Vec<RowInk> {
    let padding_top = (line_height - layout.ascent - layout.descent) / 2.;
    let baseline = padding_top + layout.ascent;
    let blank = RowInk {
        baseline,
        underline_y: underline_y_offset(line_height, layout.ascent, layout.descent),
        ..RowInk::default()
    };
    let strike_y = (layout.ascent * 0.5 + baseline) * 0.5;
    let styles = decoration_runs(layout.len, start, code);
    let mut styles = styles.iter();
    let mut boundaries = wraps.iter().peekable();
    let mut rows = vec![];
    let mut row = blank.clone();
    let (mut x, mut prev, mut first_x, mut half) = (px(0.), px(0.), px(0.), px(0.));
    let mut run_end = 0;
    let mut background: Option<Pixels> = None;
    let mut struck: Option<Pixels> = None;
    for (run_ix, run) in layout.runs.iter().enumerate() {
        half = glyph_width(run.font_id) / 2.;
        for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
            let mut advance = glyph.position.x - prev;
            x += advance;
            if run_ix == 0 && glyph_ix == 0 {
                first_x = x;
            }
            if boundaries.peek() == Some(&&WrapBoundary { run_ix, glyph_ix }) {
                boundaries.next();
                if let Some(from) = background {
                    let from = if from == x { from - half } else { from };
                    row.backgrounds.push(from..x);
                    background = (glyph.index < run_end).then_some(px(0.));
                }
                if let Some(from) = struck {
                    let from = if from == x { from - half } else { from };
                    row.strike = Some(Stroke {
                        x: from..x,
                        y: strike_y,
                    });
                    struck = (glyph.index < run_end).then_some(px(0.));
                }
                row.width = x;
                rows.push(std::mem::replace(&mut row, blank.clone()));
                x = px(0.);
                advance = px(0.);
            }
            prev = glyph.position.x;

            let mut finished_background = None;
            let mut finished_strike = None;
            if glyph.index >= run_end {
                let mut style = styles.next();
                while let Some(&(len, _)) = style {
                    if glyph.index < run_end + len {
                        break;
                    }
                    run_end += len;
                    style = styles.next();
                }
                match style {
                    Some(&(len, is_code)) => {
                        if background.is_some() && !is_code {
                            finished_background = background.take();
                        }
                        if is_code {
                            background.get_or_insert(x);
                        }
                        if strike {
                            struck.get_or_insert(x);
                        }
                        run_end += len;
                    }
                    None => {
                        run_end = layout.len;
                        finished_background = background.take();
                        finished_strike = struck.take();
                    }
                }
            }
            if let Some(from) = finished_background
                && from != x
            {
                row.backgrounds.push(from..x);
            }
            if let Some(from) = finished_strike {
                let from = if from == x { from - half } else { from };
                row.strike = Some(Stroke {
                    x: from..x,
                    y: strike_y,
                });
            }
            row.glyphs.push(GlyphInk {
                font: run.font_id,
                id: glyph.id,
                advance,
                rise: glyph.position.y,
                emoji: glyph.is_emoji,
            });
        }
    }
    let last_wrap = wraps.last().map_or(px(0.), |boundary| {
        layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
            .position
            .x
    });
    let end = layout.width - last_wrap;
    if let Some(from) = background {
        let from = if from == end { from - half } else { from };
        row.backgrounds.push(from..end);
    }
    let strike_end = first_x + layout.width - last_wrap;
    if let Some(from) = struck {
        let from = if from == strike_end {
            from - half
        } else {
            from
        };
        row.strike = Some(Stroke {
            x: from..strike_end,
            y: strike_y,
        });
    }
    row.width = end;
    rows.push(row);
    rows
}

/// A one-line label, such as a list number, compiled like a row so it
/// paints through the same painter.
pub fn label_ink(line: &LineLayout, line_height: Pixels) -> RowInk {
    line_ink(line, &[], 0, line_height, &[], false, &|_| px(0.)).remove(0)
}

/// The line's decoration runs as GPUI merges them: lengths that tile the
/// line, each inside or outside inline code.
fn decoration_runs(len: usize, start: u32, code: &[Range<u32>]) -> Vec<(usize, bool)> {
    let mut runs = vec![];
    let mut at = 0;
    for span in code {
        let lo = (span.start.saturating_sub(start) as usize).clamp(at, len);
        let hi = (span.end.saturating_sub(start) as usize).clamp(lo, len);
        if lo > at {
            runs.push((lo - at, false));
        }
        if hi > lo {
            runs.push((hi - lo, true));
        }
        at = hi;
    }
    if at < len {
        runs.push((len - at, false));
    }
    runs
}

/// The block's inline-code byte ranges, with touching ranges joined.
fn code_spans(block: &Block) -> Vec<Range<u32>> {
    let mut spans: Vec<Range<u32>> = vec![];
    for (range, set) in block.marks().runs() {
        if !set.contains(Mark::Code) {
            continue;
        }
        match spans.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => spans.push(range),
        }
    }
    spans
}

/// One run per mark run, carrying only the font. Colours and decorations
/// are painted from `RowInk`, so they never reach the shaping.
fn text_runs(block: &Block, style: &BlockStyle) -> Vec<TextRun> {
    let base = TextRun {
        len: 0,
        font: font(if style.mono { MONO_FONT } else { UI_FONT }),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    block
        .marks()
        .runs()
        .map(|(range, set)| {
            let mut run = base.clone();
            run.len = (range.end - range.start) as usize;
            run.font.weight = if set.contains(Mark::Bold) {
                FontWeight::BOLD
            } else {
                style.weight
            };
            if set.contains(Mark::Italic) {
                run.font.style = FontStyle::Italic;
            }
            if set.contains(Mark::Code) {
                run.font.family = MONO_FONT.into();
            }
            run
        })
        .collect()
}

/// Shaped layouts by block, each at the width it was shaped for. An entry
/// is valid while its block's `Rev` and its width are unchanged, so a
/// keystroke reshapes the one block it changed, a box's new width reshapes
/// that box's blocks, and the theme and the IME composition reshape
/// nothing.
#[derive(Default)]
pub struct Cache {
    map: HashMap<BlockId, Shaped>,
    /// Blocks shaped since the cache was made, for `--report-pages`.
    shapes: u64,
}

struct Shaped {
    rev: Rev,
    width: Pixels,
    layout: Rc<BlockLayout>,
}

impl Cache {
    pub fn fresh(&self, id: BlockId, rev: Rev, width: Pixels) -> Option<Rc<BlockLayout>> {
        self.map
            .get(&id)
            .filter(|shaped| shaped.rev == rev && shaped.width == width)
            .map(|shaped| shaped.layout.clone())
    }

    /// The row count of an outdated layout, the best guess for a block
    /// whose text or width changed since.
    pub fn stale_rows(&self, id: BlockId) -> Option<NonZeroUsize> {
        self.map
            .get(&id)
            .and_then(|shaped| NonZeroUsize::new(shaped.layout.rows.len()))
    }

    pub fn shape(
        &mut self,
        block: &Block,
        rev: Rev,
        width: Pixels,
        window: &Window,
    ) -> Rc<BlockLayout> {
        let layout = Rc::new(shape(block, width, window));
        let shaped = Shaped {
            rev,
            width,
            layout: layout.clone(),
        };
        self.map.insert(block.id(), shaped);
        self.shapes += 1;
        layout
    }

    pub fn shapes(&self) -> u64 {
        self.shapes
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Drops the layouts of blocks that are gone.
    pub fn retain(&mut self, keep: impl Fn(BlockId) -> bool) {
        self.map.retain(|id, _| keep(*id));
    }
}

/// A guess at a block's rows before it is shaped: an average glyph of half
/// the font size, wrapped at `width`.
pub fn estimate(block: &Block, width: Pixels) -> NonZeroUsize {
    let style = BlockStyle::of(block.kind());
    let per_row =
        (f32::from(wrap_width(&style, width)) / (f32::from(style.font_size) * 0.5)).max(1.);
    let rows: f32 = block
        .text()
        .split('\n')
        .map(|line| (line.chars().count() as f32 / per_row).ceil().max(1.))
        .sum();
    NonZeroUsize::new(rows as usize).unwrap_or(NonZeroUsize::MIN)
}

fn wrap_width(style: &BlockStyle, width: Pixels) -> Pixels {
    let right = if style.mono { style.inset } else { px(0.) };
    (width - style.inset - right).max(px(40.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use focus_model::{Marks, OrderKey, SpaceId};

    #[test]
    fn estimates_wrap_at_half_the_font_size_per_glyph() {
        let block = |kind, text: &str| {
            Block::from_stored(
                BlockId::from_bytes(&[1; 16]).unwrap(),
                SpaceId::from_bytes(&[2; 16]).unwrap(),
                None,
                OrderKey::from_bytes(vec![0x80]).unwrap(),
                kind,
                text.into(),
                Marks::from_spans(text, &[]).unwrap(),
            )
            .unwrap()
        };
        assert_eq!(
            estimate(&block(BlockKind::Paragraph, &"a".repeat(81)), px(320.)).get(),
            3,
            "40 glyphs of 8 px per 320 px row, so 81 take 3 rows"
        );
        assert_eq!(
            estimate(&block(BlockKind::Paragraph, ""), px(320.)).get(),
            1,
            "an empty block is one row"
        );
        assert_eq!(
            estimate(&block(BlockKind::Code, "a\n\nb"), px(320.)).get(),
            3,
            "each code line is a row"
        );
    }

    fn row(line: usize, stops: &[(u32, f32)]) -> Row {
        Row {
            line,
            bytes: stops[0].0..stops[stops.len() - 1].0,
            stops: stops.iter().map(|(b, x)| (*b, px(*x))).collect(),
        }
    }

    /// "ab cd" wrapped after "ab ", then a second line "x" as in code.
    fn layout() -> BlockLayout {
        BlockLayout::from_rows(
            vec![
                row(0, &[(0, 0.), (1, 10.), (2, 20.), (3, 30.)]),
                row(0, &[(3, 0.), (4, 10.), (5, 20.)]),
                row(1, &[(6, 0.), (7, 10.)]),
            ],
            BlockStyle::of(BlockKind::Code),
        )
    }

    #[test]
    fn a_wrap_offset_belongs_to_the_later_row_unless_upstream() {
        let layout = layout();
        assert_eq!(layout.row_of(3, Affinity::Downstream), 1, "start of row 1");
        assert_eq!(layout.row_of(3, Affinity::Upstream), 0, "end of row 0");
        assert_eq!(
            layout.row_of(6, Affinity::Upstream),
            2,
            "a hard line break has no upstream side"
        );
        assert_eq!(layout.row_of(5, Affinity::Downstream), 1, "end of line 0");
        assert_eq!(layout.row_of(7, Affinity::Downstream), 2, "end of block");
    }

    #[test]
    fn x_and_offset_map_through_the_row_stops() {
        let layout = layout();
        assert_eq!(layout.x_for(1, 4), px(10.), "inside a row");
        assert_eq!(layout.x_for(0, 3), px(30.), "row end");
        assert_eq!(
            layout.offset_at(0, px(14.)),
            (1, Affinity::Downstream),
            "nearest stop"
        );
        assert_eq!(
            layout.offset_at(0, px(90.)),
            (3, Affinity::Upstream),
            "past a wrapped row's end stays on it"
        );
        assert_eq!(
            layout.offset_at(1, px(90.)),
            (5, Affinity::Downstream),
            "past the line's end"
        );
    }

    /// "abcdef" shaped as two runs, "ab" in font 1 and "cdef" in font 2,
    /// ten pixels a glyph, wrapped before "d". Ascent 12 and descent 4 in a
    /// 26 px line put the baseline 17 px down.
    fn line() -> (LineLayout, Vec<WrapBoundary>) {
        let glyph = |index: usize| gpui::ShapedGlyph {
            id: GlyphId(index as u32 + 100),
            position: gpui::point(px(10. * index as f32), px(0.)),
            index,
            is_emoji: index == 5,
        };
        let layout = LineLayout {
            font_size: px(16.),
            width: px(60.),
            ascent: px(12.),
            descent: px(4.),
            runs: vec![
                gpui::ShapedRun {
                    font_id: FontId(1),
                    glyphs: (0..2).map(glyph).collect(),
                },
                gpui::ShapedRun {
                    font_id: FontId(2),
                    glyphs: (2..6).map(glyph).collect(),
                },
            ],
            len: 6,
        };
        (
            layout,
            vec![WrapBoundary {
                run_ix: 1,
                glyph_ix: 1,
            }],
        )
    }

    fn ink(code: &[Range<u32>], strike: bool) -> Vec<RowInk> {
        let (layout, wraps) = line();
        line_ink(&layout, &wraps, 0, px(26.), code, strike, &|_| px(8.))
    }

    #[test]
    fn each_glyph_paints_on_the_row_it_wraps_into() {
        let rows = ink(&[], false);
        let glyphs: Vec<Vec<(usize, u32, f32, bool)>> = rows
            .iter()
            .map(|row| {
                row.glyphs
                    .iter()
                    .map(|g| (g.font.0, g.id.0, f32::from(g.advance), g.emoji))
                    .collect()
            })
            .collect();
        assert_eq!(
            glyphs,
            vec![
                vec![
                    (1, 100, 0., false),
                    (1, 101, 10., false),
                    (2, 102, 10., false)
                ],
                vec![
                    (2, 103, 0., false),
                    (2, 104, 10., false),
                    (2, 105, 10., true)
                ],
            ],
            "advances run across fonts and restart at the wrap"
        );
        let edges: Vec<(f32, f32)> = rows
            .iter()
            .map(|row| (row.width.into(), row.baseline.into()))
            .collect();
        assert_eq!(edges, vec![(30., 17.), (30., 17.)]);
        let (layout, wraps) = line();
        let stops: Vec<Range<u32>> = line_rows(&layout, &wraps, 0, 7)
            .iter()
            .map(|row| row.bytes.clone())
            .collect();
        assert_eq!(stops, vec![7..10, 10..13], "rows from a line at byte 7");
    }

    #[test]
    fn code_backgrounds_end_at_a_wrap_and_at_the_mark_end() {
        let code: Vec<Vec<(f32, f32)>> = ink(&[Range { start: 1, end: 5 }], false)
            .iter()
            .map(|row| {
                row.backgrounds
                    .iter()
                    .map(|x| (x.start.into(), x.end.into()))
                    .collect()
            })
            .collect();
        assert_eq!(code, vec![vec![(10., 30.)], vec![(0., 20.)]]);
    }

    #[test]
    fn an_empty_code_background_at_a_wrap_grows_left_by_half_a_glyph() {
        let (mut layout, wraps) = line();
        layout.runs[1].glyphs[1].position.x = px(20.);
        let rows = line_ink(
            &layout,
            &wraps,
            0,
            px(26.),
            &[Range { start: 2, end: 3 }],
            false,
            &|_| px(8.),
        );
        let code: Vec<(f32, f32)> = rows[0]
            .backgrounds
            .iter()
            .map(|x| (x.start.into(), x.end.into()))
            .collect();
        assert_eq!(
            code,
            vec![(16., 20.)],
            "\"c\" has no width before the wrap, as GPUI paints it"
        );
    }

    #[test]
    fn a_done_item_strikes_each_row_to_its_end() {
        let strikes: Vec<Option<(f32, f32, f32)>> = ink(&[], true)
            .iter()
            .map(|row| {
                row.strike
                    .as_ref()
                    .map(|s| (s.x.start.into(), s.x.end.into(), s.y.into()))
            })
            .collect();
        assert_eq!(
            strikes,
            vec![Some((0., 30., 11.5)), Some((0., 30., 11.5))],
            "halfway between the baseline and half the ascent above it"
        );
        assert_eq!(ink(&[], false)[0].strike, None);
    }
}
