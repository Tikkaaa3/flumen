use std::ops::Range;
use std::time::Instant;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    FocusHandle, Focusable, FontStyle, FontWeight, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollHandle, StyledText, TextLayout, TextRun, UTF16Selection,
    UnderlineStyle, Window, WindowBounds, WindowOptions, actions, canvas, div, fill, point,
    prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    editor,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        Home,
        End,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Enter,
        ToggleBold,
        ToggleItalic,
        ToggleCode,
        PrintStats
    ]
);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mark {
    Bold,
    Italic,
    Code,
}

#[derive(Clone, Debug)]
struct Span {
    range: Range<usize>,
    mark: Mark,
}

struct Block {
    text: String,
    spans: Vec<Span>,
    layout: Option<TextLayout>,
}

impl Block {
    fn new(text: &str) -> Self {
        Block {
            text: text.into(),
            spans: vec![],
            layout: None,
        }
    }

    fn insert(&mut self, at: usize, s: &str) {
        self.text.insert_str(at, s);
        let n = s.len();
        for span in &mut self.spans {
            if span.range.start >= at && span.range.start != 0 {
                span.range.start += n;
            }
            if span.range.end >= at {
                span.range.end += n;
            }
        }
    }

    fn remove(&mut self, r: Range<usize>) {
        self.text.replace_range(r.clone(), "");
        let map = |x: usize| {
            if x <= r.start {
                x
            } else if x >= r.end {
                x - r.len()
            } else {
                r.start
            }
        };
        for span in &mut self.spans {
            span.range = map(span.range.start)..map(span.range.end);
        }
        self.spans.retain(|s| !s.range.is_empty());
    }

    fn toggle(&mut self, r: Range<usize>, mark: Mark) {
        if r.is_empty() {
            return;
        }
        let covered = (r.start..r.end).all(|i| {
            self.spans
                .iter()
                .any(|s| s.mark == mark && s.range.contains(&i))
        });
        if covered {
            let mut out = vec![];
            for s in self.spans.drain(..) {
                if s.mark != mark || s.range.end <= r.start || s.range.start >= r.end {
                    out.push(s);
                    continue;
                }
                if s.range.start < r.start {
                    out.push(Span {
                        range: s.range.start..r.start,
                        mark,
                    });
                }
                if s.range.end > r.end {
                    out.push(Span {
                        range: r.end..s.range.end,
                        mark,
                    });
                }
            }
            self.spans = out;
        } else {
            self.spans.push(Span { range: r, mark });
            self.spans.sort_by_key(|s| s.range.start);
            let mut merged: Vec<Span> = vec![];
            for s in self.spans.drain(..) {
                if let Some(m) = merged
                    .iter_mut()
                    .rev()
                    .find(|m| m.mark == s.mark && m.range.end >= s.range.start)
                {
                    m.range.end = m.range.end.max(s.range.end);
                } else {
                    merged.push(s);
                }
            }
            self.spans = merged;
        }
    }

    fn runs(&self, base: &gpui::TextStyle, marked: Option<&Range<usize>>) -> Vec<TextRun> {
        let mut cuts = vec![0, self.text.len()];
        for s in &self.spans {
            cuts.extend([s.range.start, s.range.end]);
        }
        if let Some(m) = marked {
            cuts.extend([m.start, m.end]);
        }
        cuts.sort();
        cuts.dedup();
        cuts.windows(2)
            .filter(|w| w[1] > w[0])
            .map(|w| {
                let has = |m: Mark| {
                    self.spans
                        .iter()
                        .any(|s| s.mark == m && s.range.start <= w[0] && w[1] <= s.range.end)
                };
                let mut font = base.font();
                if has(Mark::Bold) {
                    font.weight = FontWeight::BOLD;
                }
                if has(Mark::Italic) {
                    font.style = FontStyle::Italic;
                }
                if has(Mark::Code) {
                    font.family = "Consolas".into();
                }
                let in_marked = marked.is_some_and(|m| m.start <= w[0] && w[1] <= m.end);
                TextRun {
                    len: w[1] - w[0],
                    font,
                    color: base.color,
                    background_color: has(Mark::Code).then(|| rgba(0x0000000f).into()),
                    underline: in_marked.then(|| UnderlineStyle {
                        color: Some(base.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    strikethrough: None,
                }
            })
            .collect()
    }
}

struct Editor {
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    blocks: Vec<Block>,
    current: usize,
    sel: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    selecting: bool,
    edit_at: Option<Instant>,
    latencies: Vec<f64>,
    render_ms: Vec<f64>,
}

impl Editor {
    fn block(&self) -> &Block {
        &self.blocks[self.current]
    }

    fn cursor(&self) -> usize {
        if self.reversed {
            self.sel.start
        } else {
            self.sel.end
        }
    }

    fn prev_boundary(&self, at: usize) -> usize {
        self.block()
            .text
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < at).then_some(i))
            .unwrap_or(0)
    }

    fn next_boundary(&self, at: usize) -> usize {
        let t = &self.block().text;
        t.grapheme_indices(true)
            .find_map(|(i, _)| (i > at).then_some(i))
            .unwrap_or(t.len())
    }

    fn move_to(&mut self, block: usize, at: usize, cx: &mut Context<Self>) {
        self.current = block;
        self.sel = at..at;
        self.reversed = false;
        self.marked = None;
        cx.notify();
    }

    fn select_to(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.sel.start = at
        } else {
            self.sel.end = at
        }
        if self.sel.end < self.sel.start {
            self.reversed = !self.reversed;
            self.sel = self.sel.end..self.sel.start;
        }
        cx.notify();
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        self.edit_at = Some(Instant::now());
        cx.notify();
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if !self.sel.is_empty() {
            return self.move_to(self.current, self.sel.start, cx);
        }
        let c = self.cursor();
        if c == 0 && self.current > 0 {
            let b = self.current - 1;
            self.move_to(b, self.blocks[b].text.len(), cx)
        } else {
            self.move_to(self.current, self.prev_boundary(c), cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if !self.sel.is_empty() {
            return self.move_to(self.current, self.sel.end, cx);
        }
        let c = self.cursor();
        if c == self.block().text.len() && self.current + 1 < self.blocks.len() {
            self.move_to(self.current + 1, 0, cx)
        } else {
            self.move_to(self.current, self.next_boundary(c), cx)
        }
    }

    fn vertical(&mut self, dir: f32, cx: &mut Context<Self>) {
        let Some(layout) = self.block().layout.clone() else {
            return;
        };
        let Some(pos) = layout.position_for_index(self.cursor()) else {
            return;
        };
        let lh = layout.line_height();
        let target = point(pos.x, pos.y + lh * dir + lh / 2.);
        let bounds = layout.bounds();
        if target.y >= bounds.top() && target.y <= bounds.bottom() {
            let ix = layout.index_for_position(target).unwrap_or_else(|i| i);
            return self.move_to(self.current, ix, cx);
        }
        let next = if dir < 0. {
            self.current.checked_sub(1)
        } else {
            Some(self.current + 1)
        };
        if let Some(b) = next.filter(|b| *b < self.blocks.len())
            && let Some(l) = self.blocks[b].layout.clone()
        {
            let lb = l.bounds();
            let y = if dir < 0. {
                lb.bottom() - lh / 2.
            } else {
                lb.top() + lh / 2.
            };
            let ix = l.index_for_position(point(pos.x, y)).unwrap_or_else(|i| i);
            self.move_to(b, ix, cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1., cx)
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1., cx)
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.prev_boundary(self.cursor());
        self.select_to(at, cx)
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.next_boundary(self.cursor());
        self.select_to(at, cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.current, 0, cx)
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.current, self.block().text.len(), cx)
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.sel = 0..self.block().text.len();
        self.reversed = false;
        cx.notify()
    }

    fn backspace(&mut self, _: &Backspace, w: &mut Window, cx: &mut Context<Self>) {
        if self.sel.is_empty() && self.sel.start == 0 && self.current > 0 {
            let b = self.blocks.remove(self.current);
            let prev = self.current - 1;
            let at = self.blocks[prev].text.len();
            self.blocks[prev].insert(at, &b.text);
            for s in b.spans {
                self.blocks[prev].spans.push(Span {
                    range: s.range.start + at..s.range.end + at,
                    mark: s.mark,
                });
            }
            self.move_to(prev, at, cx);
            return self.edited(cx);
        }
        if self.sel.is_empty() {
            let at = self.prev_boundary(self.cursor());
            self.select_to(at, cx)
        }
        self.replace_text_in_range(None, "", w, cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.sel.is_empty() {
            let at = self.next_boundary(self.cursor());
            self.select_to(at, cx)
        }
        let r = self.sel.clone();
        self.blocks[self.current].remove(r.clone());
        self.move_to(self.current, r.start, cx);
        self.edited(cx);
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        let r = self.sel.clone();
        self.blocks[self.current].remove(r.clone());
        let block = &mut self.blocks[self.current];
        let tail = block.text.split_off(r.start);
        let mut next = Block::new(&tail);
        for s in &block.spans {
            if s.range.end > r.start {
                next.spans.push(Span {
                    range: s.range.start.saturating_sub(r.start)..s.range.end - r.start,
                    mark: s.mark,
                });
            }
        }
        block.spans.retain_mut(|s| {
            s.range.end = s.range.end.min(r.start);
            s.range.start < s.range.end
        });
        self.blocks.insert(self.current + 1, next);
        self.move_to(self.current + 1, 0, cx);
        self.edited(cx);
    }

    fn toggle(&mut self, mark: Mark, cx: &mut Context<Self>) {
        let r = self.sel.clone();
        self.blocks[self.current].toggle(r, mark);
        self.edited(cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.sel.is_empty() {
            let s = self.block().text[self.sel.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(s));
        }
    }

    fn cut(&mut self, a: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        self.copy(&Copy, w, cx);
        let _ = a;
        let r = self.sel.clone();
        self.blocks[self.current].remove(r.clone());
        self.move_to(self.current, r.start, cx);
        self.edited(cx);
    }

    fn paste(&mut self, _: &Paste, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.replace_text_in_range(None, &text.replace(['\r', '\n'], " "), w, cx);
        }
    }

    fn print_stats(&mut self, _: &PrintStats, _: &mut Window, _: &mut Context<Self>) {
        let mut l = self.latencies.clone();
        let mut r = self.render_ms.clone();
        if l.is_empty() {
            return println!("no edits measured");
        }
        l.sort_by(f64::total_cmp);
        r.sort_by(f64::total_cmp);
        let p = |xs: &[f64], q: f64| xs[((xs.len() - 1) as f64 * q).round() as usize];
        let chars: usize = self.blocks.iter().map(|b| b.text.len()).sum();
        println!(
            "blocks={} chars={} edits={} edit-to-next-frame-ms p50={:.2} p95={:.2} max={:.2} | render-ms p50={:.2} p95={:.2}",
            self.blocks.len(),
            chars,
            l.len(),
            p(&l, 0.5),
            p(&l, 0.95),
            p(&l, 1.0),
            p(&r, 0.5),
            p(&r, 0.95)
        );
    }

    fn block_at(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        self.blocks.iter().enumerate().find_map(|(i, b)| {
            let l = b.layout.as_ref()?;
            let bounds = l.bounds();
            (pos.y >= bounds.top() && pos.y <= bounds.bottom())
                .then(|| (i, l.index_for_position(pos).unwrap_or_else(|i| i)))
        })
    }

    fn on_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus_handle, cx);
        if let Some((b, ix)) = self.block_at(e.position) {
            self.selecting = true;
            if e.modifiers.shift && b == self.current {
                self.select_to(ix, cx)
            } else {
                self.move_to(b, ix, cx)
            }
        }
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting
            && let Some(l) = self.block().layout.clone()
        {
            let ix = l.index_for_position(e.position).unwrap_or_else(|i| i);
            self.select_to(ix, cx);
        }
    }

    fn utf16_to_utf8(&self, u: usize) -> usize {
        let mut n16 = 0;
        for (i, ch) in self.block().text.char_indices() {
            if n16 >= u {
                return i;
            }
            n16 += ch.len_utf16();
        }
        self.block().text.len()
    }

    fn utf8_to_utf16(&self, u: usize) -> usize {
        self.block().text[..u].encode_utf16().count()
    }

    fn range_from16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16_to_utf8(r.start)..self.utf16_to_utf8(r.end)
    }

    fn range_to16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf8_to_utf16(r.start)..self.utf8_to_utf16(r.end)
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        r16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range_from16(&r16);
        actual.replace(self.range_to16(&r));
        Some(self.block().text[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to16(&self.sel),
            reversed: self.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        r16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = r16
            .map(|r| self.range_from16(&r))
            .or(self.marked.clone())
            .unwrap_or(self.sel.clone());
        let block = &mut self.blocks[self.current];
        block.remove(r.clone());
        block.insert(r.start, text);
        let at = r.start + text.len();
        self.move_to(self.current, at, cx);
        self.edited(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        r16: Option<Range<usize>>,
        text: &str,
        new_sel16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = r16
            .map(|r| self.range_from16(&r))
            .or(self.marked.clone())
            .unwrap_or(self.sel.clone());
        let block = &mut self.blocks[self.current];
        block.remove(r.clone());
        block.insert(r.start, text);
        self.marked = (!text.is_empty()).then(|| r.start..r.start + text.len());
        let start16 = self.utf8_to_utf16(r.start);
        self.sel = new_sel16
            .map(|s| self.range_from16(&(start16 + s.start..start16 + s.end)))
            .unwrap_or(r.start + text.len()..r.start + text.len());
        self.reversed = false;
        self.edited(cx);
    }

    fn bounds_for_range(
        &mut self,
        r16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let l = self.block().layout.clone()?;
        let r = self.range_from16(&r16);
        let start = l.position_for_index(r.start)?;
        let end = l.position_for_index(r.end).unwrap_or(start);
        let lh = l.line_height();
        Some(Bounds::from_corners(
            start,
            point(end.x.max(start.x + px(1.)), start.y + lh),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let l = self.block().layout.clone()?;
        let ix = l.index_for_position(p).unwrap_or_else(|i| i);
        Some(self.utf8_to_utf16(ix))
    }
}

fn selection_quads(l: &TextLayout, r: &Range<usize>, color: gpui::Hsla, window: &mut Window) {
    let lh = l.line_height();
    let b = l.bounds();
    let (Some(s), Some(e)) = (l.position_for_index(r.start), l.position_for_index(r.end)) else {
        return;
    };
    if s.y == e.y {
        window.paint_quad(fill(Bounds::from_corners(s, point(e.x, e.y + lh)), color));
        return;
    }
    window.paint_quad(fill(
        Bounds::from_corners(s, point(b.right(), s.y + lh)),
        color,
    ));
    if e.y > s.y + lh {
        window.paint_quad(fill(
            Bounds::from_corners(point(b.left(), s.y + lh), point(b.right(), e.y)),
            color,
        ));
    }
    window.paint_quad(fill(
        Bounds::from_corners(point(b.left(), e.y), point(e.x, e.y + lh)),
        color,
    ));
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Instant::now();
        if let Some(at) = self.edit_at.take() {
            let entity = cx.entity();
            window.on_next_frame(move |_, cx| {
                let ms = at.elapsed().as_secs_f64() * 1000.0;
                entity.update(cx, |e, _| e.latencies.push(ms));
            });
        }
        let base = window.text_style();
        let entity = cx.entity();
        let focused = self.focus_handle.is_focused(window);
        let children: Vec<_> = self
            .blocks
            .iter_mut()
            .enumerate()
            .map(|(i, b)| {
                let is_current = i == self.current;
                let marked = if is_current {
                    self.marked.as_ref()
                } else {
                    None
                };
                let styled = StyledText::new(b.text.clone()).with_runs(b.runs(&base, marked));
                let layout = styled.layout().clone();
                b.layout = Some(layout.clone());
                let sel = self.sel.clone();
                let cursor = if self.reversed { sel.start } else { sel.end };
                let entity = entity.clone();
                let focus = self.focus_handle.clone();
                div()
                    .relative()
                    .min_h(px(24.))
                    .child(styled)
                    .when(is_current, |d| {
                        d.child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, cx| {
                                    window.handle_input(
                                        &focus,
                                        ElementInputHandler::new(bounds, entity.clone()),
                                        cx,
                                    );
                                    if !sel.is_empty() {
                                        selection_quads(
                                            &layout,
                                            &sel,
                                            rgba(0x2563eb40).into(),
                                            window,
                                        );
                                    } else if focused
                                        && let Some(p) = layout.position_for_index(cursor)
                                    {
                                        window.paint_quad(fill(
                                            Bounds::new(p, size(px(1.5), layout.line_height())),
                                            rgb(0x1c1917),
                                        ));
                                    }
                                },
                            )
                            .absolute()
                            .size_full(),
                        )
                    })
            })
            .collect();
        self.render_ms.push(t.elapsed().as_secs_f64() * 1000.0);

        div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .size_full()
            .bg(rgb(0xfafaf9))
            .text_color(rgb(0x292524))
            .font_family("Segoe UI")
            .text_size(px(16.))
            .line_height(px(24.))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(|e, _: &ToggleBold, _, cx| e.toggle(Mark::Bold, cx)))
            .on_action(cx.listener(|e, _: &ToggleItalic, _, cx| e.toggle(Mark::Italic, cx)))
            .on_action(cx.listener(|e, _: &ToggleCode, _, cx| e.toggle(Mark::Code, cx)))
            .on_action(cx.listener(Self::print_stats))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|e, _, _, _| e.selecting = false),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .mx_auto()
                    .w(px(680.))
                    .py(px(48.))
                    .children(children),
            )
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

const LOREM: &str = "Writing should feel like paper that formats itself. This paragraph exists so the editor has realistic weight: wrapped lines, mixed punctuation, and enough words that shaping and layout cost something measurable on every frame. Numbers like 3.14 and names like GPUI, Rust, and DirectWrite show up too.";

fn main() {
    let paragraphs: usize = std::env::args()
        .skip_while(|a| a != "--paragraphs")
        .nth(1)
        .map_or(200, |v| v.parse().unwrap());
    application().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("backspace", Backspace, None),
            KeyBinding::new("delete", Delete, None),
            KeyBinding::new("left", Left, None),
            KeyBinding::new("right", Right, None),
            KeyBinding::new("up", Up, None),
            KeyBinding::new("down", Down, None),
            KeyBinding::new("shift-left", SelectLeft, None),
            KeyBinding::new("shift-right", SelectRight, None),
            KeyBinding::new("home", Home, None),
            KeyBinding::new("end", End, None),
            KeyBinding::new("ctrl-a", SelectAll, None),
            KeyBinding::new("ctrl-c", Copy, None),
            KeyBinding::new("ctrl-x", Cut, None),
            KeyBinding::new("ctrl-v", Paste, None),
            KeyBinding::new("enter", Enter, None),
            KeyBinding::new("ctrl-b", ToggleBold, None),
            KeyBinding::new("ctrl-i", ToggleItalic, None),
            KeyBinding::new("ctrl-`", ToggleCode, None),
            KeyBinding::new("ctrl-shift-p", PrintStats, None),
        ]);
        let bounds = Bounds::centered(None, size(px(960.), px(720.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut blocks: Vec<Block> = (0..paragraphs)
                            .map(|i| Block::new(&format!("{i}. {LOREM}")))
                            .collect();
                        blocks[0] =
                            Block::new("Type here. Ctrl+B bold, Ctrl+I italic, Ctrl+` code.");
                        blocks[1].toggle(0..7, Mark::Bold);
                        blocks[1].toggle(12..19, Mark::Italic);
                        blocks[1].toggle(150..154, Mark::Code);
                        Editor {
                            focus_handle: cx.focus_handle(),
                            scroll: ScrollHandle::new(),
                            blocks,
                            current: 0,
                            sel: 0..0,
                            reversed: false,
                            marked: None,
                            selecting: false,
                            edit_at: None,
                            latencies: vec![],
                            render_ms: vec![],
                        }
                    })
                },
            )
            .unwrap();
        window
            .update(cx, |e, w, cx| {
                w.focus(&e.focus_handle, cx);
                cx.activate(true);
            })
            .unwrap();
    });
}
