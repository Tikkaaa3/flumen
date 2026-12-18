//! Code blocks in the editor: the colours of their text, and the label at
//! a block's top right that names its language and opens a picker of the
//! others. Colours are applied at paint time, so a block never reshapes
//! for them.

use crate::i18n::{tr, trc};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{
    Block, BlockId, BlockKind, CodeLang, Edit, Point as Caret, Rev, Selected, Selection,
};
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Entity, Hsla, Pixels, Point, ShapedLine, TextRun,
    Window, black, div, font, point, prelude::*, px, size,
};

use super::DocumentEditor;
use super::line_control::{Control, LineControl, LineControls};
use super::surface::{Frame, Text};
use crate::highlight::{self, Grammar, Span};
use crate::picker::{Dismissed, Listed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::UI_FONT;
use crate::report::{CodeLine, CodeReport, CodeSnapshot, Report};
use crate::theme::Theme;

/// How long one frame may spend highlighting code blocks whose text or
/// language changed. A warm 200-line block takes about 0.9 ms. The budget
/// is checked between blocks, so one block can overshoot it.
pub const HIGHLIGHT_BUDGET: Duration = Duration::from_millis(2);

/// The label, in screen pixels, so it reads the same at every zoom.
const LABEL_FONT: Pixels = px(11.);
const LABEL_HEIGHT: Pixels = px(18.);
const LABEL_PAD: Pixels = px(6.);
/// From the label to its panel's top and right edges.
const LABEL_INSET: Pixels = px(4.);
/// Between the Copy button and the language label.
const LABEL_GAP: Pixels = px(4.);
/// How long the Copy button says Copied after a press.
const COPIED_FOR: Duration = Duration::from_millis(1500);
/// The most room the picker takes under its label, with its frame.
const PICKER_HEIGHT: f32 = 320.;
const PICKER_GAP: f32 = 4.;

/// What the editor holds for its code blocks.
#[derive(Default)]
pub(super) struct Code {
    /// Each code block's spans as last highlighted, by block.
    colored: HashMap<BlockId, Colored>,
    picker: Option<LangPicker>,
    /// Each label's block and bounds in the last frame, which the pointer
    /// is tested against.
    labels: Vec<(usize, Bounds<Pixels>)>,
    /// Each code panel's block and bounds in the last frame, in window
    /// pixels, so moving onto or off a block shows or hides its Copy.
    panels: Vec<(usize, Bounds<Pixels>)>,
    /// The block whose Copy was last pressed, and when.
    copied: Option<(BlockId, Instant)>,
    /// The editor's top left in the last frame, which the picker is placed
    /// from.
    origin: Point<Pixels>,
    /// Frames painted, and whether one has painted every code block in
    /// view with current colours, for `--report-code`.
    frames: u32,
    colored_once: bool,
}

/// The spans of one block's text at `rev`, in `lang`.
struct Colored {
    rev: Rev,
    lang: CodeLang,
    spans: Rc<[Span]>,
}

/// The open language picker, pinned to the block whose label opened it.
struct LangPicker {
    block: BlockId,
    /// The pinned label, from the editor's top left.
    anchor: Bounds<Pixels>,
    picker: Entity<Picker>,
}

impl DocumentEditor {
    /// The spans each code block in view paints with, by block index. A
    /// block whose text or language changed since it was highlighted is
    /// highlighted again while `HIGHLIGHT_BUDGET` lasts, and paints its
    /// old spans until then, so typing never flashes it plain. A block
    /// whose grammar is still being built paints plain. A canvas too far
    /// out to read its text highlights nothing.
    pub(super) fn color_code(
        &mut self,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> HashMap<usize, Rc<[Span]>> {
        if self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars {
            return HashMap::new();
        }
        let doc = self.document(cx);
        let blocks: Vec<(&Block, Rev)> = doc.iter().collect();
        let mut shown: Vec<usize> = frame
            .code_panels(&self.view)
            .iter()
            .map(|panel| panel.block)
            .collect();
        shown.dedup();
        let reporting = cx.has_global::<CodeReport>();
        let mut painted = HashMap::new();
        let mut lines = vec![];
        let mut took = vec![];
        let mut until: Option<Instant> = None;
        let (mut deferred, mut current) = (false, true);
        for ix in shown {
            let Some(&(block, rev)) = blocks.get(ix) else {
                continue;
            };
            let BlockKind::Code(lang) = block.kind() else {
                continue;
            };
            let known = self
                .code
                .colored
                .get(&block.id())
                .filter(|colored| colored.lang == lang);
            let spans = match (known, highlight::grammar(lang, cx)) {
                (_, Grammar::None) => None,
                (Some(colored), _) if colored.rev == rev => Some(colored.spans.clone()),
                (_, Grammar::Ready(grammar)) if until.is_none_or(|t| Instant::now() < t) => {
                    let started = Instant::now();
                    until.get_or_insert(started + HIGHLIGHT_BUDGET);
                    let spans: Rc<[Span]> = highlight::spans(grammar, block.text()).into();
                    took.push(started.elapsed());
                    self.code.colored.insert(
                        block.id(),
                        Colored {
                            rev,
                            lang,
                            spans: spans.clone(),
                        },
                    );
                    Some(spans)
                }
                (known, grammar) => {
                    deferred |= matches!(grammar, Grammar::Ready(_));
                    current = false;
                    known.map(|colored| colored.spans.clone())
                }
            };
            if reporting {
                lines.push(CodeLine {
                    block: ix,
                    lang,
                    classes: spans.as_deref().map_or(vec![], highlight::coverage),
                });
            }
            if let Some(spans) = spans {
                painted.insert(ix, spans);
            }
        }
        if self.code.colored.len() > blocks.len() {
            let live: std::collections::HashSet<BlockId> =
                blocks.iter().map(|(block, _)| block.id()).collect();
            self.code.colored.retain(|id, _| live.contains(id));
        }
        if deferred {
            let editor = cx.entity();
            window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
        }
        self.code.frames += 1;
        let colored_at = (current && !self.code.colored_once).then_some(self.code.frames);
        self.code.colored_once |= current;
        if reporting {
            let picker = self.code.picker.as_ref().and_then(|open| {
                let picker = open.picker.read(cx);
                let rows = picker.listed(cx).rows;
                Some((
                    self.document(cx).index_of(open.block)?,
                    picker.query(cx).to_owned(),
                    rows.into_iter().map(|row| row.title.to_string()).collect(),
                ))
            });
            let snapshot = CodeSnapshot {
                blocks: lines,
                picker,
            };
            CodeReport::observe(cx, snapshot, colored_at);
        }
        Report::record(cx, |report| report.highlights.extend(took));
        painted
    }

    /// The label at the top right of each code block in view, outside
    /// draw mode and while the canvas is near enough to read its text, and
    /// beside it the Copy button of a block under the pointer or holding
    /// the caret.
    pub(super) fn code_labels(
        &mut self,
        frame: &Frame,
        window: &Window,
        cx: &App,
    ) -> Vec<LineControl> {
        self.code.labels.clear();
        self.code.panels.clear();
        if self.draw.is_some()
            || (self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars)
        {
            return vec![];
        }
        let doc = self.document(cx);
        let pinned = self.code.picker.as_ref().map(|open| open.block);
        let panels = frame.code_panels(&self.view);
        self.code.panels = panels
            .iter()
            .map(|panel| (panel.block, self.view.to_screen(panel.bounds)))
            .collect();
        let pointed = self.code_at_pointer();
        let caret = self.selection.map(|selection| selection.head.block);
        let copied = self
            .code
            .copied
            .filter(|(_, at)| at.elapsed() < COPIED_FOR)
            .map(|(id, _)| id);
        let mut labels = vec![];
        for panel in panels {
            let Some(BlockKind::Code(lang)) = doc.get(panel.block).map(Block::kind) else {
                continue;
            };
            if !panel.first {
                continue;
            }
            let (block, id) = (panel.block, frame.id(panel.block));
            let width = label_line(lang, black(), window).width + LABEL_PAD * 2.;
            let panel = self.view.to_screen(panel.bounds);
            let bounds = Bounds::new(
                point(
                    panel.right() - LABEL_INSET - width,
                    panel.top() + LABEL_INSET,
                ),
                size(width, LABEL_HEIGHT),
            );
            self.code.labels.push((block, bounds));
            labels.push(LineControl {
                block,
                id,
                kind: Control::Lang(lang),
                bounds,
                hovered: self.pointer.is_some_and(|at| bounds.contains(&at)),
                pinned: pinned == Some(id),
            });
            let done = copied == Some(id);
            if !(done || pointed == Some(block) || caret == Some(id)) {
                continue;
            }
            let width = copy_line(done, black(), window).width + LABEL_PAD * 2.;
            let copy = Bounds::new(
                point(bounds.left() - LABEL_GAP - width, bounds.top()),
                size(width, LABEL_HEIGHT),
            );
            labels.push(LineControl {
                block,
                id,
                kind: Control::CopyCode { copied: done },
                bounds: copy,
                hovered: self.pointer.is_some_and(|at| copy.contains(&at)),
                pinned: false,
            });
        }
        labels
    }

    /// The code block under the pointer in the last frame.
    pub(super) fn code_at_pointer(&self) -> Option<usize> {
        let at = self.pointer?;
        self.code
            .panels
            .iter()
            .find(|(_, bounds)| bounds.contains(&at))
            .map(|(block, _)| *block)
    }

    /// The code block the caret is in, for the palette's Copy code block.
    pub(super) fn caret_code_block(&self, cx: &App) -> Option<BlockId> {
        let head = self.selection?.head.block;
        self.document(cx)
            .block(head)
            .is_some_and(|block| block.kind().is_code())
            .then_some(head)
    }

    /// Copies a code block's text, as its Copy button or the palette's
    /// Copy code block does. A replay copies to a clipboard of its own.
    /// The button says Copied for a moment.
    pub(super) fn copy_code_block(&mut self, block: BlockId, cx: &mut Context<Self>) {
        let Some(text) = self
            .document(cx)
            .block(block)
            .filter(|block| block.kind().is_code())
            .map(|block| block.text().to_owned())
        else {
            return;
        };
        crate::replay::copy_text(text, cx);
        self.code.copied = Some((block, Instant::now()));
        cx.notify();
        cx.spawn(async move |editor, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = editor.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// The Cloze button at the top right of the flashcard the caret is in,
    /// while the editor has the keys, outside draw mode, and near enough to
    /// read the card.
    pub(super) fn card_cloze(
        &self,
        frame: &Frame,
        focused: bool,
        window: &Window,
        cx: &App,
    ) -> Option<LineControl> {
        if !focused
            || self.draw.is_some()
            || (self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars)
        {
            return None;
        }
        let selection = self.selection?;
        let id = selection.head.block;
        if self.document(cx).block(id).map(Block::kind) != Some(BlockKind::Card) {
            return None;
        }
        let block = frame.index_of(id)?;
        let ready = !selection.is_caret() && selection.anchor.block == id;
        let width = cloze_line(ready, black(), window).width + LABEL_PAD * 2.;
        let panel = self.view.to_screen(frame.card_panel(block)?);
        // On a page it sits on the Done button's row, at the fields' right
        // edge, since the strip holds the card's top.
        let (inset, top) = match frame.card_done(block) {
            Some(done) => {
                let done = self.view.to_screen(done);
                (
                    px(16.) * self.view.zoom(),
                    done.center().y - LABEL_HEIGHT / 2.,
                )
            }
            None => (LABEL_INSET, panel.top() + LABEL_INSET),
        };
        let bounds = Bounds::new(
            point(panel.right() - inset - width, top),
            size(width, LABEL_HEIGHT),
        );
        Some(LineControl {
            block,
            id,
            kind: Control::Cloze { ready },
            bounds,
            hovered: self.pointer.is_some_and(|at| bounds.contains(&at)),
            pinned: false,
        })
    }

    /// The block whose label is under the pointer in the last frame, so
    /// moving onto or off one draws again.
    pub(super) fn label_at_pointer(&self) -> Option<usize> {
        let at = self.pointer?;
        self.code
            .labels
            .iter()
            .find(|(_, bounds)| bounds.contains(&at))
            .map(|(block, _)| *block)
    }

    /// A press on a label opens the picker of languages, or closes it when
    /// it was open from that label.
    pub(super) fn press_code_label(
        &mut self,
        control: &LineControl,
        lang: CodeLang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if control.pinned {
            self.close_lang_picker(window, cx);
            return;
        }
        let picker = cx.new(|cx| {
            Picker::new(
                trc("programming language", "Language"),
                tr("No language matches."),
                ("code-picker-field", "code-picker-item"),
                move |query, _| lang_rows(query, lang),
                window,
                cx,
            )
        });
        cx.subscribe_in(&picker, window, |editor, _, picked: &Picked, window, cx| {
            if let PickKey::Lang(lang) = picked.key {
                editor.pick_lang(lang, window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&picker, window, |editor, _, _: &Dismissed, window, cx| {
            editor.close_lang_picker(window, cx);
        })
        .detach();
        self.code.picker = Some(LangPicker {
            block: control.id,
            anchor: Bounds::new(
                control.bounds.origin - self.code.origin,
                control.bounds.size,
            ),
            picker,
        });
        cx.notify();
    }

    /// Closes the language picker, and gives the keys back to the editor
    /// when the picker had them or nothing has since its field gave them
    /// up. Says whether it was open.
    pub(super) fn close_lang_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = self.code.picker.take() else {
            return false;
        };
        if open.picker.read(cx).is_focused(window, cx) || window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        cx.notify();
        true
    }

    /// Called while a frame is drawn: keeps the picker under its label as
    /// the view moves, and closes it once the label is no longer shown,
    /// because its block left the view, stopped being code, or draw mode
    /// hid it.
    pub(super) fn pin_lang_picker(
        &mut self,
        shown: &LineControls,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code.origin = origin;
        let Some(open) = &mut self.code.picker else {
            return;
        };
        let anchor = shown
            .controls
            .iter()
            .find(|control| control.pinned && matches!(control.kind, Control::Lang(_)))
            .map(|control| Bounds::new(control.bounds.origin - origin, control.bounds.size));
        if anchor == Some(open.anchor) {
            return;
        }
        if let Some(anchor) = anchor {
            open.anchor = anchor;
        }
        // A notify during a frame is dropped, so the picker follows or
        // closes in the next one.
        let editor = cx.entity();
        window.on_next_frame(move |window, cx| {
            editor.update(cx, |editor, cx| match anchor {
                Some(_) => cx.notify(),
                None => {
                    editor.close_lang_picker(window, cx);
                }
            });
        });
    }

    /// Gives the picker's block `lang` through the editor's one edit path,
    /// as one undo step. The caret stays where it is, so undo brings it
    /// back there too; with no caret, as on a canvas with a box picked, it
    /// lands at the block's start.
    fn pick_lang(&mut self, lang: CodeLang, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(open) = self.code.picker.take() else {
            return;
        };
        cx.notify();
        let start = Caret {
            block: open.block,
            offset: 0,
        };
        let Some(range) = self.document(cx).range(start, start) else {
            return;
        };
        let at = match self.selection {
            Some(selection) => selection,
            None => {
                self.place_caret(start, window, cx);
                Selection::caret(start)
            }
        };
        let kind = BlockKind::Code(lang);
        self.commit(
            Selected::Text(at),
            Edit::SetKind { range, kind },
            window,
            cx,
        );
    }

    /// The picker under its label, or over it where the window has no room
    /// below. A child of the editor's own element, as the capture menu is.
    pub(super) fn lang_menu(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.code.picker.as_ref()?;
        let below = self.code.origin.y + open.anchor.bottom() + px(PICKER_HEIGHT);
        let (top, corner) = if below <= window.viewport_size().height {
            (open.anchor.bottom(), Anchor::TopRight)
        } else {
            (open.anchor.top() - px(PICKER_GAP * 2.), Anchor::BottomRight)
        };
        Some(
            div()
                .absolute()
                .left(open.anchor.right())
                .top(top)
                .child(popup_frame(
                    open.picker.clone().into_any_element(),
                    corner,
                    theme,
                    cx,
                    |editor, window, cx| {
                        editor.close_lang_picker(window, cx);
                    },
                ))
                .into_any_element(),
        )
    }
}

/// The languages whose name or stored key holds `query`, ignoring case,
/// in `CodeLang::ALL` order, with `current` checked.
fn lang_rows(query: &str, current: CodeLang) -> Listed {
    let query = query.trim().to_lowercase();
    CodeLang::ALL
        .iter()
        .filter(|(_, key, name)| key.contains(&query) || name.to_lowercase().contains(&query))
        .map(|&(lang, _, name)| PickRow {
            key: PickKey::Lang(lang),
            title: name.into(),
            detail: None,
            checked: lang == current,
        })
        .collect::<Vec<_>>()
        .into()
}

/// The Cloze button's words, shaped in `color`: what a press does once
/// words are selected, and what to do before.
pub fn cloze_line(ready: bool, color: Hsla, window: &Window) -> ShapedLine {
    let words = match ready {
        true => tr("Hide as cloze"),
        false => tr("Select words to hide"),
    };
    let run = TextRun {
        len: words.len(),
        font: font(UI_FONT),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(words.into(), LABEL_FONT, &[run], None)
}

/// The Copy button's word, shaped in `color`: Copied for a moment after a
/// press.
pub fn copy_line(copied: bool, color: Hsla, window: &Window) -> ShapedLine {
    let words = match copied {
        true => tr("Copied"),
        false => tr("Copy"),
    };
    let run = TextRun {
        len: words.len(),
        font: font(UI_FONT),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(words.into(), LABEL_FONT, &[run], None)
}

/// A label's name, shaped in `color`.
pub fn label_line(lang: CodeLang, color: Hsla, window: &Window) -> ShapedLine {
    let name = lang.name();
    let run = TextRun {
        len: name.len(),
        font: font(UI_FONT),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(name.into(), LABEL_FONT, &[run], None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(query: &str) -> Vec<String> {
        lang_rows(query, CodeLang::Rust)
            .rows
            .iter()
            .map(|row| row.title.to_string())
            .collect()
    }

    #[test]
    fn typing_narrows_the_languages_by_name_or_key() {
        assert_eq!(
            names("").len(),
            CodeLang::ALL.len(),
            "nothing typed lists all"
        );
        assert_eq!(names("pyth"), ["Python"]);
        assert_eq!(
            names("SCRIPT"),
            ["JavaScript", "TypeScript"],
            "case is ignored"
        );
        assert_eq!(names("ts"), ["TypeScript"], "a stored key matches too");
        assert_eq!(names("c#"), ["C#"]);
        assert!(names("cobol").is_empty());
    }

    #[test]
    fn the_label_row_fits_above_the_first_line() {
        let style = super::super::layout::BlockStyle::of(BlockKind::Code(CodeLang::Rust));
        assert!(
            LABEL_INSET + LABEL_HEIGHT <= style.pad,
            "the label and Copy sit in the pad, not over a long first line"
        );
    }

    #[test]
    fn the_current_language_shows_checked() {
        let checked: Vec<bool> = lang_rows("", CodeLang::Rust)
            .rows
            .iter()
            .map(|row| row.checked)
            .collect();
        assert_eq!(checked.iter().filter(|c| **c).count(), 1);
        assert!(checked[CodeLang::Rust as usize]);
    }
}
