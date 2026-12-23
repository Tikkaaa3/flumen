//! Find in a note. `Ctrl+F` on a note page or a note space opens a bar
//! like the PDF's find bar. Typing finds every match, ignoring case, in
//! reading order: a page's blocks in turn, and a note space's boxes from
//! top to bottom, then left to right, each box's blocks in turn. `Enter`
//! and `F3` go to the next match, and `Shift+Enter` and `Shift+F3` to the
//! one before, wrapping at the ends. The current match is selected in the
//! note, so `Esc` leaves it selected as the keys go back to the editor.
//!
//! An image's alt text is searched too, and on a note space a frame's
//! title and a connection's label: a match there picks the image, the
//! frame, or the connection. A cloze card is searched as it reads once
//! revealed, without its `{{c1::` and `}}`. Handwriting isn't searched:
//! the app keeps strokes, not the words they make.

use crate::i18n::{tr, tx};
use std::collections::HashMap;
use std::ops::Range;

use flumen_model::{BlockId, BoxId, ConnectionId, Document, Point as Caret, Rev, ShapeId};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Focusable, MouseButton, Pixels, Role, Subscription,
    Window, actions, div, prelude::*, px,
};

use super::DocumentEditor;
use super::layout::Affinity;
use super::surface::{Frame, Spot};
use crate::keys;
use crate::platform::KeyBinding;
use crate::replay::probe;
use crate::text_field::{Cancelled, Edited, Submitted, TextField};
use crate::theme::Theme;

actions!(editor, [FindInNote, FindNext, FindPrev]);

/// The bar's context, which holds its field.
const CONTEXT: &str = "NoteFind";
/// How tall the find bar is.
const FIND_BAR_HEIGHT: f32 = 36.;

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    // A PDF note's marks are an editor in the PDF's pane, which hands these
    // keys on to the PDF's own find.
    cx.bind_keys([
        KeyBinding::new("ctrl-f", FindInNote, Some("Editor")),
        KeyBinding::new("ctrl-f", FindInNote, Some(CONTEXT)),
        KeyBinding::new("f3", FindNext, Some("Editor || NoteFind")),
        KeyBinding::new("shift-f3", FindPrev, Some("Editor || NoteFind")),
        KeyBinding::new("shift-enter", FindPrev, Some(CONTEXT)),
    ]);
}

/// What a match is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum On {
    /// A block's text.
    Text(BlockId),
    /// An image's alt text.
    Alt(BlockId),
    /// A connection's label, on a note space.
    Label(ConnectionId),
    /// A frame's title, on a note space.
    Title(ShapeId),
}

/// One match: a byte range of what it is in, and its place in reading
/// order. Frames' titles and then connections' labels read after every
/// block.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hit {
    pub on: On,
    pub rank: usize,
    pub range: Range<u32>,
}

impl Hit {
    /// The block whose text holds the match.
    fn text_block(&self) -> Option<BlockId> {
        match self.on {
            On::Text(block) => Some(block),
            _ => None,
        }
    }
}

/// The indexes of `doc`'s blocks in reading order. On a note page that is
/// their own order. On a note space the boxes go from top to bottom, then
/// left to right, by their top-left corners, and each box's blocks go in
/// their order. A block in no box, which a note space shouldn't hold,
/// comes last.
pub fn reading_order(doc: &Document) -> Vec<usize> {
    if !doc.layout().is_free() {
        return (0..doc.iter().len()).collect();
    }
    let mut runs: HashMap<BoxId, Range<usize>> = HashMap::new();
    let mut loose = vec![];
    for (ix, (block, _)) in doc.iter().enumerate() {
        match block.textbox() {
            Some(id) => {
                runs.entry(id)
                    .and_modify(|run| run.end = ix + 1)
                    .or_insert(ix..ix + 1);
            }
            None => loose.push(ix),
        }
    }
    let mut boxes: Vec<([f32; 2], Range<usize>)> = doc
        .boxes()
        .filter_map(|textbox| Some((textbox.origin(), runs.remove(&textbox.id())?)))
        .collect();
    boxes.sort_by(|(a, _), (b, _)| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
    boxes
        .into_iter()
        .flat_map(|(_, run)| run)
        .chain(loose)
        .collect()
}

/// What is looked for: the query without the space around it, in lower
/// case one character at a time, as `matches_in` lowers the text.
pub fn needle(query: &str) -> String {
    query.trim().chars().flat_map(char::to_lowercase).collect()
}

/// The byte ranges of `text` that match `needle`, ignoring case, from left
/// to right and never overlapping. `needle` comes from `needle`.
pub fn matches_in(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return vec![];
    }
    if text.is_ascii() {
        let lower = text.to_ascii_lowercase();
        return lower
            .match_indices(needle)
            .map(|(at, found)| at..at + found.len())
            .collect();
    }
    // Lowering a character can change its length, so each character's
    // place in the lowered text is kept beside its place in `text`, and a
    // match must start and end on a whole character.
    let mut lower = String::with_capacity(text.len());
    let mut places = Vec::with_capacity(text.len() + 1);
    for (at, c) in text.char_indices() {
        places.push((lower.len(), at));
        lower.extend(c.to_lowercase());
    }
    places.push((lower.len(), text.len()));
    let place = |lowered: usize| {
        places
            .binary_search_by_key(&lowered, |&(lowered, _)| lowered)
            .ok()
            .map(|ix| places[ix].1)
    };
    lower
        .match_indices(needle)
        .filter_map(|(at, found)| Some(place(at)?..place(at + found.len())?))
        .collect()
}

/// The matches of `needle` in a block's text as it reads: a cloze card's
/// without its markers and hints, mapped back to the text's own bytes.
fn matches_shown(text: &str, needle: &str) -> Vec<Range<usize>> {
    let spans = flumen_model::parse_clozes(text);
    if spans.is_empty() {
        return matches_in(text, needle);
    }
    // What shows: the text between the clozes, and each cloze's answer.
    let mut shown = String::with_capacity(text.len());
    let mut at = Vec::with_capacity(text.len());
    let mut keep = |range: Range<usize>| {
        shown.push_str(&text[range.clone()]);
        at.extend(range);
    };
    let mut from = 0;
    for span in &spans {
        keep(from..span.full.start.max(from));
        keep(span.content.clone());
        from = span.full.end;
    }
    keep(from..text.len());
    matches_in(&shown, needle)
        .into_iter()
        .filter_map(|found| Some(*at.get(found.start)?..*at.get(found.end - 1)? + 1))
        .collect()
}

/// Every match of `query` in `doc`, in reading order.
pub fn find_all(doc: &Document, query: &str) -> Vec<Hit> {
    let needle = needle(query);
    if needle.is_empty() {
        return vec![];
    }
    let mut hits = vec![];
    let mut push = |on: On, rank: usize, ranges: Vec<Range<usize>>| {
        hits.extend(ranges.into_iter().map(|range| Hit {
            on,
            rank,
            range: range.start as u32..range.end as u32,
        }))
    };
    let order = reading_order(doc);
    let blocks = order.len();
    for (rank, ix) in order.into_iter().enumerate() {
        let Some(block) = doc.get(ix) else {
            continue;
        };
        // Only a card reads its clozes as shown; elsewhere `{{` is text.
        let found = if block.kind() == flumen_model::BlockKind::Card {
            matches_shown(block.text(), &needle)
        } else {
            matches_in(block.text(), &needle)
        };
        push(On::Text(block.id()), rank, found);
        push(On::Alt(block.id()), rank, matches_in(block.alt(), &needle));
    }
    let mut frames: Vec<_> = doc
        .shapes()
        .filter(|shape| shape.kind().is_frame() && !shape.title().is_empty())
        .collect();
    frames.sort_by(|a, b| {
        let (a, b) = (a.at(), b.at());
        a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0]))
    });
    for (n, shape) in frames.into_iter().enumerate() {
        push(
            On::Title(shape.id()),
            blocks + n,
            matches_in(shape.title(), &needle),
        );
    }
    let after = blocks + doc.shapes().len();
    for (n, line) in doc.connections().enumerate() {
        push(
            On::Label(line.id()),
            after + n,
            matches_in(line.label(), &needle),
        );
    }
    hits
}

/// Every match of `query` in `doc` that shows: none in `hidden`, the
/// heading a note page's head stands for.
fn shown_hits(doc: &Document, query: &str, hidden: Option<flumen_model::BlockId>) -> Vec<Hit> {
    let mut hits = find_all(doc, query);
    hits.retain(|hit| hit.text_block().is_none() || hit.text_block() != hidden);
    hits
}

/// The first match at or after `from`, a block's place in reading order
/// and a byte in it, or the first match when none is after it.
pub fn first_from(hits: &[Hit], from: (usize, u32)) -> Option<usize> {
    if hits.is_empty() {
        return None;
    }
    let after = hits
        .iter()
        .position(|hit| (hit.rank, hit.range.start) >= from);
    Some(after.unwrap_or(0))
}

/// The match after `current`, or before it, of `count`, wrapping at the
/// ends. With none current, the first going forward and the last going
/// back.
pub fn step(current: Option<usize>, count: usize, forward: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => count - 1,
        (Some(at), true) => (at + 1) % count,
        (Some(at), false) => (at + count - 1) % count,
    })
}

/// A match as the frame paints it, from its start to its end.
pub type Found = (Spot, Spot);

/// The open find bar.
pub struct NoteFind {
    field: Entity<TextField>,
    query: String,
    hits: Vec<Hit>,
    current: Option<usize>,
    /// The document's revision the hits were found in.
    rev: Rev,
    /// Where finding starts as the query changes: the selection's start
    /// when the bar opened.
    from: Option<Caret>,
    _events: [Subscription; 3],
}

impl DocumentEditor {
    /// Opens the find bar, or selects its text when it is open. From the
    /// note, a selection on one line fills the field.
    pub(super) fn open_find(
        &mut self,
        from_note: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pdf {
            cx.propagate();
            return;
        }
        self.refresh_find(cx);
        let start = self.selection.and_then(|selection| {
            let range = self.document(cx).range(selection.anchor, selection.head)?;
            Some(range.start())
        });
        let picked = from_note
            .then(|| self.one_line_selection(cx))
            .flatten()
            .filter(|_| !self.selection_is_current(cx));
        let opened = self.find.is_none();
        if opened {
            let field = cx.new(|cx| {
                TextField::new(tx("Find in the note"), cx)
                    .named(tx("Find"))
                    .compact()
            });
            let events = [
                cx.subscribe_in(&field, window, |editor, _, Edited(text), window, cx| {
                    if let Some(find) = &mut editor.find {
                        find.query = text.to_string();
                    }
                    editor.refind(window, cx);
                }),
                cx.subscribe_in(
                    &field,
                    window,
                    |editor, field, _: &Submitted, window, cx| {
                        editor.step_find(true, window, cx);
                        window.focus(&field.focus_handle(cx), cx);
                    },
                ),
                cx.subscribe_in(&field, window, |editor, _, _: &Cancelled, window, cx| {
                    editor.close_find(window, cx);
                }),
            ];
            self.find = Some(NoteFind {
                field,
                query: String::new(),
                hits: vec![],
                current: None,
                rev: self.document(cx).rev(),
                from: start,
                _events: events,
            });
        }
        let Some(find) = &mut self.find else {
            return;
        };
        let field = find.field.clone();
        if let Some(text) = picked {
            field.update(cx, |field, cx| field.set_text(&text, cx));
            find.query = text;
            find.from = start;
            self.refind(window, cx);
        }
        field.update(cx, |field, cx| field.select_whole(cx));
        window.focus(&field.focus_handle(cx), cx);
        cx.notify();
    }

    /// Closes the find bar and gives the keys back to the editor, with the
    /// current match still selected. True when the bar was open.
    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.find.take().is_none() {
            return false;
        }
        window.focus(&self.focus, cx);
        cx.notify();
        true
    }

    /// Goes to the next match, or the one before. With the bar shut, the
    /// keys go on, as to a PDF's own find.
    pub(super) fn step_find(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        let Some(find) = &self.find else {
            cx.propagate();
            return;
        };
        if let Some(ix) = step(find.current, find.hits.len(), forward) {
            self.go_to_hit(ix, window, cx);
        }
        cx.notify();
    }

    /// Finds the query again and goes to the first match from where the
    /// bar opened.
    fn refind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.title_block(cx);
        let doc = self.document(cx);
        let Some(find) = &mut self.find else {
            return;
        };
        let hits = shown_hits(doc, &find.query, hidden);
        let from = find
            .from
            .and_then(|at| {
                let ix = doc.index_of(at.block)?;
                let rank = reading_order(doc).iter().position(|&o| o == ix)?;
                Some((rank, at.offset))
            })
            .unwrap_or((0, 0));
        let first = first_from(&hits, from);
        find.hits = hits;
        find.rev = doc.rev();
        find.current = None;
        if let Some(ix) = first {
            self.go_to_hit(ix, window, cx);
        }
        cx.notify();
    }

    /// Finds the query again after the note changed, keeping the current
    /// match when it is still there, without moving the selection.
    pub(super) fn refresh_find(&mut self, cx: &App) {
        let hidden = self.title_block(cx);
        let doc = self.document(cx);
        let Some(find) = &mut self.find else {
            return;
        };
        if find.rev == doc.rev() {
            return;
        }
        let was = find
            .current
            .and_then(|ix| find.hits.get(ix))
            .map(|hit| (hit.on, hit.range.start));
        find.hits = shown_hits(doc, &find.query, hidden);
        find.rev = doc.rev();
        find.current = was.and_then(|(on, start)| {
            find.hits
                .iter()
                .position(|hit| hit.on == on && hit.range.start == start)
        });
    }

    /// Selects match `ix` and scrolls it into view: on a note page to the
    /// middle, and on a note space with its box centred, unless it shows.
    fn go_to_hit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else {
            return;
        };
        let Some(hit) = find.hits.get(ix).cloned() else {
            return;
        };
        find.current = Some(ix);
        let block = match hit.on {
            On::Text(block) => block,
            On::Alt(block) if self.canvas.is_none() => {
                // A note page's image is picked by a caret on it.
                let at = Caret { block, offset: 0 };
                self.place_caret(at, window, cx);
                self.centre = true;
                self.jump_tween = true;
                cx.notify();
                return;
            }
            On::Alt(_) | On::Label(_) | On::Title(_) => {
                return self.go_to_object(hit.on, window, cx);
            }
        };
        // A hit in a folded body opens it, and the view goes to it.
        let opened = self.open_fold_at(
            Caret {
                block,
                offset: hit.range.start,
            },
            window,
            cx,
        );
        // What the find bar covers doesn't count as showing.
        let viewport = self.view.viewport();
        let covered = self.find_bar_room(cx).min(viewport.size.height);
        let clear = Bounds::new(
            viewport.origin,
            gpui::size(viewport.size.width, viewport.size.height - covered),
        );
        let shows = !opened
            && self.frame.as_ref().is_some_and(|frame| {
                let Some(block) = frame.index_of(block) else {
                    return false;
                };
                let spot = |offset| Spot { block, offset };
                let rects = [
                    frame.caret_rect(spot(hit.range.start), Affinity::Downstream),
                    frame.caret_rect(spot(hit.range.end), Affinity::Upstream),
                ];
                rects
                    .into_iter()
                    .all(|rect| rect.is_some_and(|rect| inside(self.view.to_screen(rect), clear)))
            });
        let start = Caret {
            block,
            offset: hit.range.start,
        };
        let end = Caret {
            block,
            offset: hit.range.end,
        };
        self.place_caret(start, window, cx);
        self.move_head(end, true, Affinity::Upstream, cx);
        if !shows {
            self.centre = true;
            self.jump_tween = true;
        }
        cx.notify();
    }

    /// Picks the image, frame, or connection a match is in on a note
    /// space, and brings it to the middle of the view at its zoom.
    fn go_to_object(&mut self, on: On, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.document(cx);
        let picked = match on {
            On::Alt(block) => doc
                .block(block)
                .and_then(|block| block.textbox())
                .map(|id| self.with_groups(super::pointer::Picked::single(id), cx)),
            On::Label(id) => self.pick_of_hit(super::picks::Hit::Line(id), cx),
            On::Title(id) => self.pick_of_hit(super::picks::Hit::Shape(id), cx),
            On::Text(_) => None,
        };
        let Some(picked) = picked else {
            return;
        };
        self.leave(&picked.selected(), window, cx);
        self.selection = None;
        self.hold_pick(picked.clone(), cx);
        let frame = self.fresh_frame(window, cx);
        if let Some(rect) = self.pick_rect(&frame, &picked, None, cx) {
            let covered = self.find_bar_room(cx);
            self.tween_canvas(cx, |view, viewport| {
                let clear = Bounds::new(
                    viewport.origin,
                    gpui::size(
                        viewport.size.width,
                        (viewport.size.height - covered).max(px(1.)),
                    ),
                );
                view.centre(rect.bounds(), clear);
            });
        }
        cx.notify();
    }

    /// How far up from the pane's foot the find bar reaches: the room
    /// under it, its height, and a gap.
    fn find_bar_room(&self, cx: &App) -> Pixels {
        self.find_bar_bottom(cx) + px(FIND_BAR_HEIGHT + 8.)
    }

    /// Where the find bar sits, up from the pane's foot: just above the
    /// Dock and the pane's corner, which take the foot.
    fn find_bar_bottom(&self, cx: &App) -> Pixels {
        px(40.).max(self.foot_clear(cx))
    }

    /// The selected text when it lies in one block and on one line.
    fn one_line_selection(&self, cx: &App) -> Option<String> {
        let selection = self.selection.filter(|selection| !selection.is_caret())?;
        if selection.anchor.block != selection.head.block {
            return None;
        }
        let doc = self.document(cx);
        let text = doc.text_in(doc.range(selection.anchor, selection.head)?);
        (!text.contains('\n') && !text.trim().is_empty()).then_some(text)
    }

    /// Whether the selection is the current match, as a step left it.
    fn selection_is_current(&self, cx: &App) -> bool {
        let (Some(find), Some(selection)) = (&self.find, self.selection) else {
            return false;
        };
        let Some(hit) = find.current.and_then(|ix| find.hits.get(ix)) else {
            return false;
        };
        let Some(block) = hit.text_block() else {
            return false;
        };
        self.document(cx)
            .range(selection.anchor, selection.head)
            .is_some_and(|range| {
                range.start().block == block
                    && range.start().offset == hit.range.start
                    && range.end().offset == hit.range.end
                    && range.end().block == block
            })
    }

    /// Every match the frame holds as spots, by block index, and the
    /// current one, for painting.
    pub(super) fn found_spots(&self, frame: &Frame) -> (Vec<Found>, Option<Found>) {
        let Some(find) = &self.find else {
            return (vec![], None);
        };
        let spots = |hit: &Hit| {
            let block = frame.index_of(hit.text_block()?)?;
            Some((
                Spot {
                    block,
                    offset: hit.range.start,
                },
                Spot {
                    block,
                    offset: hit.range.end,
                },
            ))
        };
        let mut found: Vec<Found> = find.hits.iter().filter_map(spots).collect();
        found.sort_by_key(|(start, _)| (start.block, start.offset));
        let current = find
            .current
            .and_then(|ix| find.hits.get(ix))
            .and_then(spots);
        (found, current)
    }

    /// The find bar over the note's foot, as the PDF's.
    pub(super) fn find_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let count = match (find.hits.len(), find.current) {
            (0, _) if find.query.trim().is_empty() => String::new(),
            (0, _) => tr("No matches").to_owned(),
            (n, Some(at)) => trf!("{at} of {count}", at = at + 1, count = n),
            (n, None) => trn!("{count} match", "{count} matches", n),
        };
        let hover = theme.hover;
        let row = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .key_context(CONTEXT)
            .on_action(cx.listener(|e, _: &FindInNote, w, cx| e.open_find(false, w, cx)))
            .on_action(cx.listener(|e, _: &FindNext, w, cx| e.step_find(true, w, cx)))
            .on_action(cx.listener(|e, _: &FindPrev, w, cx| e.step_find(false, w, cx)))
            .child(
                div()
                    .relative()
                    .w(px(200.))
                    .child(find.field.clone())
                    .child(probe("note-find-field", 0)),
            )
            .child(
                div()
                    .relative()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(count)
                    .child(probe("note-find-count", 0)),
            )
            .child(
                keys::tab_stop(
                    div().id("note-find-close"),
                    Role::Button,
                    tr("Close find"),
                    theme,
                )
                .relative()
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::ui::R1))
                .text_color(theme.ink_3)
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .on_click(cx.listener(|editor, _, window, cx| {
                    editor.close_find(window, cx);
                }))
                .child(crate::ui::glyph(
                    crate::editor::icons::CLOSE,
                    crate::ui::ICON_SM,
                ))
                .child(probe("note-find-close", 0)),
            );
        let bottom = self.find_bar_bottom(cx);
        Some(
            div()
                .absolute()
                .bottom(bottom)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .px(px(56.))
                .child(
                    div()
                        .occlude()
                        .flex()
                        .flex_shrink(1.)
                        .min_w_0()
                        .min_h(px(FIND_BAR_HEIGHT))
                        .py(px(3.))
                        .px(px(10.))
                        .items_center()
                        .rounded(px(11.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.raised)
                        .shadow_md()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(row),
                )
                .into_any_element(),
        )
    }
}

/// Whether `rect` lies wholly in `viewport`.
fn inside(rect: Bounds<Pixels>, viewport: Bounds<Pixels>) -> bool {
    viewport.left() <= rect.left()
        && rect.right() <= viewport.right()
        && viewport.top() <= rect.top()
        && rect.bottom() <= viewport.bottom()
}

#[cfg(test)]
mod tests {
    use flumen_model::{Block, BlockKind, Marks, OrderKey, SpaceId, TextBox};

    use super::*;

    fn space() -> SpaceId {
        SpaceId::from_bytes(&[1; 16]).unwrap()
    }

    fn block_id(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    fn box_id(n: u8) -> BoxId {
        BoxId::from_bytes(&[n; 16]).unwrap()
    }

    fn block(n: u8, textbox: Option<BoxId>, kind: BlockKind, text: &str) -> Block {
        Block::from_stored(
            block_id(n),
            space(),
            textbox,
            OrderKey::from_bytes(vec![0x80 + n]).unwrap(),
            kind,
            text.into(),
            Marks::from_spans(text, &[]).unwrap(),
            None,
        )
        .unwrap()
    }

    fn page(texts: &[&str]) -> Document {
        let blocks = texts
            .iter()
            .enumerate()
            .map(|(n, text)| block(n as u8 + 1, None, BlockKind::Paragraph, text))
            .collect();
        Document::pages(space(), blocks, vec![]).unwrap()
    }

    fn ranges(hits: &[Hit]) -> Vec<(BlockId, Range<u32>)> {
        hits.iter()
            .filter_map(|hit| Some((hit.text_block()?, hit.range.clone())))
            .collect()
    }

    #[test]
    fn every_match_in_every_block_is_found_in_order() {
        let doc = page(&["one cat, two cats", "no match here", "Cat"]);
        let hits = find_all(&doc, "cat");
        assert_eq!(
            ranges(&hits),
            vec![
                (block_id(1), 4..7),
                (block_id(1), 13..16),
                (block_id(3), 0..3),
            ]
        );
        assert_eq!(
            hits.iter().map(|hit| hit.rank).collect::<Vec<_>>(),
            [0, 0, 2]
        );
    }

    #[test]
    fn case_is_ignored_and_the_query_is_trimmed() {
        let doc = page(&["Hello HELLO hello"]);
        assert_eq!(find_all(&doc, "  hElLo ").len(), 3);
        assert!(
            find_all(&doc, "   ").is_empty(),
            "a blank query finds nothing"
        );
        assert!(find_all(&doc, "bye").is_empty());
    }

    #[test]
    fn braces_outside_a_card_are_text() {
        let doc = page(&["fn f() { format!(\"{{name}}\") }"]);
        assert_eq!(find_all(&doc, "{{").len(), 1);
        assert_eq!(find_all(&doc, "}}").len(), 1);
    }

    #[test]
    fn matches_never_overlap() {
        assert_eq!(matches_in("aaaa", "aa"), vec![0..2, 2..4]);
    }

    #[test]
    fn matches_in_text_beyond_ascii_keep_their_own_bytes() {
        // "İ" lowers to two characters, so the lowered text is longer than
        // the text, and the ranges still name the text's own bytes.
        let text = "İstanbul and ÉCOLE école";
        let found = matches_in(text, &needle("école"));
        assert_eq!(found.len(), 2);
        for range in &found {
            assert_eq!(text[range.clone()].to_lowercase(), "école");
        }
        let found = matches_in(text, &needle("stanbul"));
        assert_eq!(found.len(), 1);
        assert_eq!(&text[found[0].clone()], "stanbul");
    }

    #[test]
    fn a_note_space_reads_its_boxes_top_to_bottom_then_left_to_right() {
        // Box 1 sits low, box 2 at the top right, box 3 at the top left.
        let boxes = vec![
            TextBox::from_stored(box_id(1), space(), [0., 300.], 200., 0).unwrap(),
            TextBox::from_stored(box_id(2), space(), [400., 0.], 200., 1).unwrap(),
            TextBox::from_stored(box_id(3), space(), [0., 0.], 200., 2).unwrap(),
        ];
        let blocks = vec![
            block(1, Some(box_id(1)), BlockKind::Paragraph, "low find"),
            block(2, Some(box_id(1)), BlockKind::Paragraph, "low find again"),
            block(3, Some(box_id(2)), BlockKind::Paragraph, "right find"),
            block(4, Some(box_id(3)), BlockKind::Paragraph, "left find"),
        ];
        let doc = Document::canvas(space(), None, boxes, blocks, vec![]).unwrap();
        assert_eq!(reading_order(&doc), vec![3, 2, 0, 1]);
        let order: Vec<BlockId> = find_all(&doc, "FIND")
            .iter()
            .filter_map(Hit::text_block)
            .collect();
        assert_eq!(
            order,
            vec![block_id(4), block_id(3), block_id(1), block_id(2)]
        );
    }

    #[test]
    fn a_cloze_card_is_found_as_it_reads() {
        let text = "The {{c1::capital::city}} of {{France}}";
        let found = matches_shown(text, &needle("capital of france"));
        assert_eq!(found.len(), 1, "the answers read on into the text between");
        assert_eq!(&text[found[0].clone()], "capital::city}} of {{France");
        assert!(matches_shown(text, "c1").is_empty(), "a marker isn't text");
        assert!(matches_shown(text, "city").is_empty(), "nor is a hint");
        assert_eq!(matches_shown("no clozes", "cloze"), vec![3..8]);
    }

    #[test]
    fn alt_text_is_found_on_its_image() {
        use super::super::layout::tests::{own, picture};
        let image = picture(40, 20, own(40)).with_alt("A red bike");
        let image_id = image.id();
        let doc = Document::pages(image.space(), vec![image], vec![]).unwrap();
        let hits = find_all(&doc, "BIKE");
        let on: Vec<On> = hits.iter().map(|hit| hit.on).collect();
        assert_eq!(on, [On::Alt(image_id)]);
        assert_eq!(hits[0].range, 6..10);
    }

    #[test]
    fn next_and_previous_wrap_at_the_ends() {
        assert_eq!(step(None, 0, true), None);
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(Some(0), 3, true), Some(1));
        assert_eq!(step(Some(2), 3, true), Some(0), "wraps to the first");
        assert_eq!(step(Some(0), 3, false), Some(2), "wraps to the last");
        assert_eq!(step(Some(1), 3, false), Some(0));
    }

    #[test]
    fn finding_starts_from_where_the_bar_opened() {
        let doc = page(&["cat", "dog cat", "cat"]);
        let hits = find_all(&doc, "cat");
        assert_eq!(first_from(&hits, (0, 0)), Some(0));
        assert_eq!(first_from(&hits, (1, 0)), Some(1));
        assert_eq!(first_from(&hits, (1, 5)), Some(2));
        assert_eq!(first_from(&hits, (2, 1)), Some(0), "wraps past the last");
        assert_eq!(first_from(&[], (0, 0)), None);
    }
}
