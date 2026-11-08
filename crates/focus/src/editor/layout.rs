//! Text layout for one block, independent of where a surface places it.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use focus_model::{Block, BlockId, BlockKind, HeadingLevel, Mark, MarkSet, Rev};
use gpui::{
    App, Bounds, ContentMask, FontStyle, FontWeight, Pixels, Point, SharedString,
    StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, WrappedLine, font, point, px,
};

use crate::platform::{MONO_FONT, UI_FONT};
use crate::theme::Theme;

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

/// The shaped lines of one block and the rows they wrap into. Held in an
/// `Rc` so a frame can keep painting it after the cache moves on, and so an
/// unchanged block is never shaped again.
pub struct BlockLayout {
    lines: Vec<WrappedLine>,
    rows: Vec<Row>,
    pub style: BlockStyle,
}

impl BlockLayout {
    /// A layout from rows alone, which paints nothing. Motion and surface
    /// tests build these without a window.
    #[cfg(test)]
    pub fn from_rows(rows: Vec<Row>, style: BlockStyle) -> BlockLayout {
        BlockLayout {
            lines: vec![],
            rows,
            style,
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn line_height(&self) -> Pixels {
        self.style.line_height
    }

    pub fn text_height(&self) -> Pixels {
        self.style.line_height * self.rows.len() as f32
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

    /// Paints `rows` with the top-left of the first one at `origin`, clipped
    /// to those rows, so a surface can cut a block between any two rows.
    pub fn paint_rows(
        &self,
        rows: Range<usize>,
        origin: Point<Pixels>,
        width: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        if rows.is_empty() {
            return;
        }
        let height = self.style.line_height;
        let mask = ContentMask {
            bounds: Bounds::new(origin, gpui::size(width, height * rows.len() as f32)),
        };
        window.with_content_mask(Some(mask), |window| {
            for (line_ix, line) in self.lines.iter().enumerate() {
                let Some(first) = self.rows.iter().position(|row| row.line == line_ix) else {
                    continue;
                };
                let count = self.rows[first..]
                    .iter()
                    .take_while(|row| row.line == line_ix)
                    .count();
                if first + count <= rows.start || first >= rows.end {
                    continue;
                }
                let y = origin.y + height * (first as f32 - rows.start as f32);
                let at = point(origin.x, y);
                let _ = line.paint_background(at, height, TextAlign::Left, None, window, cx);
                let _ = line.paint(at, height, TextAlign::Left, None, window, cx);
            }
        });
    }
}

/// Shapes a block's text at `width`. A shaping error leaves one empty row,
/// so the block still takes a line and accepts the caret.
pub fn shape(
    block: &Block,
    marked: Option<Range<u32>>,
    width: Pixels,
    theme: &Theme,
    window: &Window,
) -> BlockLayout {
    let style = BlockStyle::of(block.kind());
    let text = SharedString::from(block.text().to_owned());
    let runs = text_runs(block, marked, &style, theme);
    let wrap = wrap_width(&style, width);
    let lines: Vec<WrappedLine> =
        match window
            .text_system()
            .shape_text(text, style.font_size, &runs, Some(wrap), None)
        {
            Ok(lines) => lines.into_iter().collect(),
            Err(error) => {
                log_shape_error_once(&format!("{error:#}"));
                vec![]
            }
        };
    let rows = if lines.is_empty() {
        vec![Row {
            line: 0,
            bytes: 0..0,
            stops: vec![(0, px(0.))],
        }]
    } else {
        rows_of(&lines)
    };
    BlockLayout { lines, rows, style }
}

fn log_shape_error_once(error: &dyn std::fmt::Display) {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| eprintln!("focus: shaping a block failed: {error:#}"));
}

fn rows_of(lines: &[WrappedLine]) -> Vec<Row> {
    let mut rows = vec![];
    let mut line_start = 0u32;
    for (line_ix, line) in lines.iter().enumerate() {
        let layout = &line.unwrapped_layout;
        let glyphs: Vec<(u32, Pixels)> = layout
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter())
            .map(|glyph| (glyph.index as u32, glyph.position.x))
            .collect();
        let breaks: Vec<(u32, Pixels)> = line
            .wrap_boundaries()
            .iter()
            .map(|boundary| {
                let glyph = &layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
                (glyph.index as u32, glyph.position.x)
            })
            .collect();
        let mut starts = vec![(0u32, px(0.))];
        starts.extend(breaks.iter().copied());
        for (ix, &(start, start_x)) in starts.iter().enumerate() {
            let (end, end_x) = starts
                .get(ix + 1)
                .copied()
                .unwrap_or((layout.len as u32, layout.width));
            let mut stops: Vec<(u32, Pixels)> = vec![];
            for &(byte, x) in &glyphs {
                if byte >= start && byte < end && stops.last().is_none_or(|(last, _)| *last < byte)
                {
                    stops.push((line_start + byte, x - start_x));
                }
            }
            if stops
                .first()
                .is_none_or(|(first, _)| *first > line_start + start)
            {
                stops.insert(0, (line_start + start, px(0.)));
            }
            stops.push((line_start + end, end_x - start_x));
            rows.push(Row {
                line: line_ix,
                bytes: line_start + start..line_start + end,
                stops,
            });
        }
        line_start += layout.len as u32 + 1;
    }
    rows
}

fn text_runs(
    block: &Block,
    marked: Option<Range<u32>>,
    style: &BlockStyle,
    theme: &Theme,
) -> Vec<TextRun> {
    let done = matches!(block.kind(), BlockKind::Check { done: true });
    let color = if done { theme.muted } else { theme.text };
    let base = TextRun {
        len: 0,
        font: font(if style.mono { MONO_FONT } else { UI_FONT }),
        color,
        background_color: None,
        underline: None,
        strikethrough: done.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(theme.muted),
        }),
    };
    let mut cuts: Vec<u32> = block.marks().runs().map(|(range, _)| range.start).collect();
    cuts.push(block.text().len() as u32);
    if let Some(marked) = &marked {
        cuts.extend([marked.start, marked.end]);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let runs: Vec<(Range<u32>, MarkSet)> = block.marks().runs().collect();
    cuts.windows(2)
        .map(|pair| {
            let range = pair[0]..pair[1];
            let set = runs
                .iter()
                .find(|(run, _)| run.contains(&range.start))
                .map_or(MarkSet::EMPTY, |(_, set)| *set);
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
                run.background_color = Some(theme.selected);
            }
            if marked
                .as_ref()
                .is_some_and(|marked| marked.start <= range.start && range.end <= marked.end)
            {
                run.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                });
            }
            run
        })
        .collect()
}

/// What a cached layout was shaped for. Any difference reshapes the block.
#[derive(Clone, PartialEq)]
pub struct Key {
    pub rev: Rev,
    pub width: Pixels,
    pub theme: Theme,
    pub marked: Option<Range<u32>>,
}

/// Shaped layouts by block. A keystroke reshapes the one block it changed.
#[derive(Default)]
pub struct Cache {
    map: HashMap<BlockId, (Key, Rc<BlockLayout>)>,
}

impl Cache {
    /// The cached layout when it was shaped for `key`.
    pub fn fresh(&self, id: BlockId, key: &Key) -> Option<Rc<BlockLayout>> {
        self.map
            .get(&id)
            .filter(|(cached, _)| cached == key)
            .map(|(_, layout)| layout.clone())
    }

    /// The text height of an outdated layout, the best guess for a block
    /// whose text or width changed since.
    pub fn stale_height(&self, id: BlockId) -> Option<Pixels> {
        self.map.get(&id).map(|(_, layout)| layout.text_height())
    }

    pub fn shape(&mut self, block: &Block, key: Key, window: &Window) -> Rc<BlockLayout> {
        let layout = Rc::new(shape(
            block,
            key.marked.clone(),
            key.width,
            &key.theme,
            window,
        ));
        self.map.insert(block.id(), (key, layout.clone()));
        layout
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Drops the layouts of blocks that are gone.
    pub fn retain(&mut self, keep: impl Fn(BlockId) -> bool) {
        self.map.retain(|id, _| keep(*id));
    }
}

/// A guess at a block's text height before it is shaped: an average glyph
/// of half the font size, wrapped at `width`.
pub fn estimate(block: &Block, width: Pixels) -> Pixels {
    let style = BlockStyle::of(block.kind());
    let per_row =
        (f32::from(wrap_width(&style, width)) / (f32::from(style.font_size) * 0.5)).max(1.);
    let rows: f32 = block
        .text()
        .split('\n')
        .map(|line| (line.chars().count() as f32 / per_row).ceil().max(1.))
        .sum();
    style.line_height * rows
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
                OrderKey::from_bytes(vec![0x80]).unwrap(),
                kind,
                text.into(),
                Marks::from_spans(text, &[]).unwrap(),
            )
            .unwrap()
        };
        assert_eq!(
            estimate(&block(BlockKind::Paragraph, &"a".repeat(81)), px(320.)),
            px(78.),
            "40 glyphs of 8 px per 320 px row, so 81 take 3 rows of 26 px"
        );
        assert_eq!(
            estimate(&block(BlockKind::Paragraph, ""), px(320.)),
            px(26.),
            "an empty block is one row"
        );
        assert_eq!(
            estimate(&block(BlockKind::Code, "a\n\nb"), px(320.)),
            px(66.),
            "each code line is a row of 22 px"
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
}
