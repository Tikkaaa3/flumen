//! Annotating a PDF note's pages: the editor of its drawn marks over the
//! pages, highlights, underlines, and strike-outs on its own text, the
//! other apps' annotations, which can be deleted, and **Save**, which
//! writes every mark into the file, and **Save a copy…**.

use crate::i18n::{tr, tx};
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flumen_model::{ImageHash, Markup, MarkupId, MarkupKind, PdfSeen};
use flumen_store::hash_bytes;
use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Element, ElementId, Entity, Focusable, GlobalElementId,
    Hsla, InteractiveElement, IntoElement, LayoutId, MouseMoveEvent, MouseUpEvent, ParentElement,
    Role, StatefulInteractiveElement, Styled, Window, WindowAppearance, canvas, div, point, px,
    rgb, size,
};

use super::{PdfView, Run, State};
use crate::editor::DocumentEditor;
use crate::keys;
use crate::pdf::annots::Annot;
use crate::pdf::engine::{Engine, SKIPPED};
use crate::pdf::{PdfAnswer, PdfFiles, PdfReport, read_file};
use crate::replay::{probe, probing};
use crate::theme::Theme;

/// What a click on the pages picked, besides what is drawn.
#[derive(Clone, PartialEq, Debug)]
pub enum Picked {
    Markup(MarkupId),
    /// Another app's annotation: its page, its key, and its box on the page.
    Foreign {
        page: u32,
        key: String,
        rect: [f32; 4],
    },
}

/// Where a save is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Saving {
    Idle,
    Busy,
    /// The linked file changed on disk since Flumen last saved or read it,
    /// and Save asks before writing into it.
    Changed,
}

/// The colours a picked markup can take.
const MARKUP_COLORS: [(&str, [u8; 3]); 4] = [
    (tx("Yellow"), [0xff, 0xd4, 0x00]),
    (tx("Green"), [0x3c, 0xc8, 0x5a]),
    (tx("Blue"), [0x1e, 0x6f, 0xd9]),
    (tx("Red"), [0xd9, 0x30, 0x25]),
];

impl PdfView {
    fn marks<'a>(&self, cx: &'a App) -> Option<&'a flumen_model::PdfMarks> {
        self.library.read(cx).pdf_marks(self.space)
    }

    /// The other apps' annotations deleted in Flumen, which the view leaves
    /// out.
    pub(super) fn dropped(&self, cx: &App) -> BTreeSet<String> {
        self.marks(cx)
            .map(|marks| marks.dropped().clone())
            .unwrap_or_default()
    }

    /// The editor of the note's drawn marks, made once its document is in
    /// memory.
    pub fn attach_editor(&mut self, editor: Entity<DocumentEditor>, cx: &mut gpui::Context<Self>) {
        self.editor = Some(editor);
        self.pushed = None;
        self.take_file_marks(cx);
        cx.notify();
    }

    pub fn editor(&self) -> Option<Entity<DocumentEditor>> {
        self.editor.clone()
    }

    /// `Ctrl+D` on the pages: the marks' editor takes the keys and opens
    /// or closes its draw row, as on a note.
    pub(super) fn toggle_draw(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        self.selection = None;
        self.picked = None;
        window.focus(&editor.focus_handle(cx), cx);
        window.dispatch_action(Box::new(crate::editor::ToggleDraw), cx);
        cx.notify();
    }

    /// Settles what the file holds against what Flumen holds, once both the
    /// file and the note's document are here. A note that holds no marks
    /// takes the ones Flumen wrote into the file, as in a new data folder;
    /// when it can't, they stay in the file as its own, shown and never
    /// taken out. Otherwise Flumen's own are kept, and the file is behind
    /// when it holds another number of them. A file that changed and holds
    /// marks the note doesn't keeps the hash Flumen last saw, so Save asks
    /// before writing over them.
    pub(super) fn take_file_marks(&mut self, cx: &mut gpui::Context<Self>) {
        let space = self.space;
        if self.library.read(cx).document(space).is_none() {
            return;
        }
        let Some(layout) = self.doc().map(|doc| doc.layout.clone()) else {
            return;
        };
        let Some((hash, found)) = self.file_marks.take() else {
            return;
        };
        let untaken = self.library.update(cx, |library, cx| {
            let marks = library.pdf_marks(space);
            let base = marks.and_then(|m| m.base());
            let behind = marks.is_some_and(|m| m.is_behind());
            let markups = marks.map_or(0, |m| m.markups().len());
            let held = library.document(space).map_or(0, |doc| {
                doc.strokes().len()
                    + doc.shapes().len()
                    + doc.connections().len()
                    + doc.boxes().len()
            }) + markups;
            if base == Some(hash) {
                return false;
            }
            if held == 0 && !found.is_empty() {
                let mut decoded = super::super::marks::decode(&found, space, &layout);
                let markups = std::mem::take(&mut decoded.markups);
                // Each annotation becomes one record, or none is taken: one
                // left out would go from the file at the next Save. A copy
                // of one, payload for payload, is one.
                let wanted = found
                    .iter()
                    .map(|(_, p)| p.as_str())
                    .collect::<std::collections::HashSet<_>>()
                    .len();
                let taken = decoded.document(space).is_some_and(|document| {
                    let made = document.strokes().len()
                        + document.shapes().len()
                        + document.connections().len()
                        + document.boxes().len()
                        + markups.len();
                    made == wanted && library.take_file_marks(space, document, markups, hash)
                });
                cx.notify();
                return !taken;
            }
            let lacks = found
                .iter()
                .any(|(_, payload)| !holds(library, space, payload));
            if !behind && !lacks {
                library.pdf_synced(space, hash, held != found.len());
                cx.notify();
            }
            false
        });
        if untaken {
            // The file opens again with them in, as the file's own.
            self.keep_file_marks = true;
            self.notice = Some(
                tr("Flumen couldn’t open this file’s Flumen marks for editing, so they stay in the \
                 file as its own annotations.")
                    .into(),
            );
            PdfReport::with(cx, |r| r.lines.push("pdf-marks-kept".into()));
            let keep = (self.scroll, self.own.unwrap_or(self.zoom), self.fit);
            self.reopen(keep, cx);
        }
    }

    /// Hands the editor the view the pages show, after taking any move the
    /// editor made since the last frame, such as showing its caret.
    pub(super) fn sync_editor(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        if self.doc().is_none() || self.bounds.is_none() {
            return;
        }
        let theirs = editor.read(cx).pdf_view();
        if let (Some((corner, zoom)), Some(pushed)) = (theirs, self.pushed)
            && (corner, zoom) != pushed
        {
            if (zoom - pushed.1).abs() > 1e-4 {
                // A zoom on the marks is a zoom by hand.
                self.zoom = zoom.clamp(super::ZOOM_MIN, super::ZOOM_MAX);
                self.own = Some(self.zoom);
                self.fit = false;
            }
            let (left, top) = self.content_origin();
            self.scroll = point(corner[0] * self.zoom + left, corner[1] * self.zoom + top);
            self.clamp_scroll();
        }
        let (left, top) = self.content_origin();
        let corner = [
            (self.scroll.x - left) / self.zoom,
            (self.scroll.y - top) / self.zoom,
        ];
        let zoom = self.zoom;
        editor.update(cx, |editor, _| editor.set_pdf_view(corner, zoom));
        self.pushed = Some((corner, zoom));
    }

    /// Asks for the other apps' annotations on the pages in view.
    pub(super) fn request_foreign(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(doc) = self.doc() else { return };
        let key = doc.key;
        let (tops, _) = self.tops();
        let engine = cx.global::<Engine>().clone();
        let dropped = self.dropped(cx);
        for ix in self.pages_near(&tops, 0.) {
            let page = ix as u32;
            if !self.foreign_asked.insert(page) {
                continue;
            }
            let answer = engine.foreign(key, page, dropped.clone(), Some(self.in_view.clone()));
            cx.spawn(async move |view, cx| {
                let found = answer.recv().await;
                let _ = view.update(cx, |view, cx| {
                    if view.doc().is_none_or(|doc| doc.key != key) {
                        return;
                    }
                    match found {
                        Ok(Ok((_, found))) => {
                            view.foreign.insert(page, found);
                            cx.notify();
                        }
                        Ok(Err(why)) if why == SKIPPED => {
                            view.foreign_asked.remove(&page);
                            view.ask_again(page, cx);
                        }
                        _ => {}
                    }
                });
            })
            .detach();
        }
    }

    /// A click on a page with nothing selected: picks the markup under it,
    /// or else another app's annotation, or nothing.
    pub(super) fn click(&mut self, page: u32, at: [f32; 2], cx: &mut gpui::Context<Self>) {
        let markup = self.marks(cx).and_then(|marks| {
            marks
                .markups()
                .iter()
                .rev()
                .find(|m| m.contains(page, at))
                .map(Markup::id)
        });
        let inside =
            |r: &[f32; 4]| at[0] >= r[0] && at[0] <= r[2] && at[1] >= r[1] && at[1] <= r[3];
        self.picked = match markup {
            Some(id) => Some(Picked::Markup(id)),
            None => self.foreign.get(&page).and_then(|found| {
                found
                    .iter()
                    .rev()
                    .find(|f| inside(&f.rect))
                    .map(|f| Picked::Foreign {
                        page,
                        key: f.key.clone(),
                        rect: f.rect,
                    })
            }),
        };
        PdfReport::picked(cx, self.picked.as_ref().map(picked_name));
        cx.notify();
    }

    /// Marks the selected text with a highlight, an underline, or a
    /// strike-out, one per page, each line its own box. One undo takes back
    /// all of them.
    pub fn mark_selection(&mut self, kind: MarkupKind, cx: &mut gpui::Context<Self>) {
        let selection = self.selection;
        let done = self.with_selected(cx, move |view, runs, cx| {
            let markups: Vec<Markup> = runs
                .into_iter()
                .filter_map(|Run { page, text, boxes }| {
                    let rects = line_boxes(boxes.into_iter());
                    Markup::new(page, kind, kind.default_color(), rects, text.trim().into())
                })
                .collect();
            let made = markups.len();
            if made > 0 {
                let space = view.space;
                view.library
                    .update(cx, |library, _| library.add_markups(space, markups));
                if view.selection == selection {
                    view.selection = None;
                }
                PdfReport::marked(cx, kind, made);
            }
            cx.notify();
        });
        if !done {
            // Pressed again while the pages are read, it marks nothing.
            self.selection = None;
            cx.notify();
        }
    }

    /// Takes in what an undo or a redo did to the marks, from the pages or
    /// their editor: a markup that is gone is no longer picked, and the file
    /// opens again when another app's annotation came or went, since the
    /// pages are drawn from it.
    pub(super) fn follow_marks(&mut self, cx: &mut gpui::Context<Self>) {
        if self.doc().is_none() {
            return;
        }
        let marks = self.marks(cx);
        let gone = matches!(self.picked, Some(Picked::Markup(id))
            if marks.is_none_or(|marks| marks.markup(id).is_none()));
        let same = match marks {
            Some(marks) => *marks.dropped() == self.left_out,
            None => self.left_out.is_empty(),
        };
        if gone {
            self.picked = None;
        }
        if !same {
            let keep = (self.scroll, self.own.unwrap_or(self.zoom), self.fit);
            self.reopen(keep, cx);
        }
    }

    pub(super) fn recolor_picked(&mut self, color: [u8; 3], cx: &mut gpui::Context<Self>) {
        if let Some(Picked::Markup(id)) = self.picked {
            let space = self.space;
            self.library
                .update(cx, |library, _| library.recolor_markup(space, id, color));
            cx.notify();
        }
    }

    /// Deletes the picked markup, or the other app's picked annotation,
    /// which then leaves the view and goes from the file at the next Save.
    pub(super) fn delete_picked(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        // The button pressed goes with the pick, so the pages keep the keys.
        window.focus(&self.focus, cx);
        let space = self.space;
        match self.picked.take() {
            Some(Picked::Markup(id)) => {
                self.library
                    .update(cx, |library, _| library.remove_markup(space, id));
                PdfReport::with(cx, |r| r.lines.push("pdf-markup-deleted".into()));
            }
            Some(Picked::Foreign { key, .. }) => {
                self.library
                    .update(cx, |library, _| library.drop_foreign(space, key.clone()));
                PdfReport::with(cx, |r| r.lines.push(format!("pdf-foreign-deleted {key:?}")));
                self.follow_marks(cx);
            }
            None => {}
        }
        cx.notify();
    }

    /// Opens the file again where the view is, as deleting another app's
    /// annotation or bringing it back needs.
    fn reopen(&mut self, keep: (gpui::Point<f32>, f32, bool), cx: &mut gpui::Context<Self>) {
        // What it opens with is this, until the file is read.
        self.left_out = self.dropped(cx);
        let Some(file) = self.file(cx) else { return };
        let path = match file.is_kept() {
            true => cx.global::<PdfFiles>().0.path(file.hash()),
            false => PathBuf::from(file.path()),
        };
        let reading = cx
            .background_executor()
            .spawn(async move { read_file(&path) });
        cx.spawn(async move |view, cx| {
            let Ok((mut seen, bytes)) = reading.await else {
                return;
            };
            let _ = view.update(cx, |view, cx| {
                if file.is_kept() {
                    seen.path = file.path().to_owned();
                }
                view.close_doc(cx);
                view.state = State::Reading;
                view.open_bytes(seen, bytes, false, cx);
                let (scroll, zoom, fit) = keep;
                view.restore = Some((scroll, zoom, fit));
            });
        })
        .detach();
    }

    /// Each markup's paint on the pages in view: a highlight's fill, an
    /// underline's or a strike-out's line.
    pub(super) fn markup_rects(&self, _theme: &Theme, cx: &App) -> Vec<(Bounds<f32>, Hsla)> {
        let Some(marks) = self.marks(cx) else {
            return vec![];
        };
        let (tops, _) = self.tops();
        let shown = self.pages_near(&tops, 0.);
        let scale = self.scale();
        let mut out = vec![];
        for markup in marks.markups() {
            if !shown.contains(&(markup.page() as usize)) {
                continue;
            }
            let Some(page) = self.page_rect(markup.page() as usize, &tops) else {
                continue;
            };
            let [r, g, b] = markup.color();
            let color = rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b));
            for rect in markup.rects() {
                let at =
                    |x: f32, y: f32| point(page.origin.x + x * scale, page.origin.y + y * scale);
                let height = rect[3] - rect[1];
                let thick = (height / 14.).max(0.6) * scale;
                let (origin, extent, color) = match markup.kind() {
                    MarkupKind::Highlight => (
                        at(rect[0], rect[1]),
                        size((rect[2] - rect[0]) * scale, height * scale),
                        Hsla::from(color).opacity(0.4),
                    ),
                    MarkupKind::Underline => (
                        at(rect[0], rect[3]) - point(0., thick),
                        size((rect[2] - rect[0]) * scale, thick),
                        Hsla::from(color),
                    ),
                    MarkupKind::Strike => (
                        at(rect[0], (rect[1] + rect[3]) / 2.) - point(0., thick / 2.),
                        size((rect[2] - rect[0]) * scale, thick),
                        Hsla::from(color),
                    ),
                };
                out.push((
                    Bounds {
                        origin,
                        size: extent,
                    },
                    color,
                ));
            }
        }
        out
    }

    /// The outline of the picked markup or annotation, as four thin bars.
    pub(super) fn picked_rects(&self, theme: &Theme, cx: &App) -> Vec<(Bounds<f32>, Hsla)> {
        let boxes: Vec<(u32, [f32; 4])> = match &self.picked {
            Some(Picked::Markup(id)) => self
                .marks(cx)
                .and_then(|m| m.markup(*id))
                .map(|m| m.rects().iter().map(|r| (m.page(), *r)).collect())
                .unwrap_or_default(),
            Some(Picked::Foreign { page, rect, .. }) => vec![(*page, *rect)],
            None => vec![],
        };
        let (tops, _) = self.tops();
        let scale = self.scale();
        let mut out = vec![];
        for (page, r) in boxes {
            let Some(rect) = self.page_rect(page as usize, &tops) else {
                continue;
            };
            let l = rect.origin.x + r[0] * scale - 2.;
            let t = rect.origin.y + r[1] * scale - 2.;
            let w = (r[2] - r[0]) * scale + 4.;
            let h = (r[3] - r[1]) * scale + 4.;
            let line = theme.accent;
            for (origin, extent) in [
                (point(l, t), size(w, 1.5)),
                (point(l, t + h - 1.5), size(w, 1.5)),
                (point(l, t), size(1.5, h)),
                (point(l + w - 1.5, t), size(1.5, h)),
            ] {
                out.push((
                    Bounds {
                        origin,
                        size: extent,
                    },
                    line,
                ));
            }
        }
        out
    }

    /// Follows the pointer anywhere in the window while the left button is
    /// down, for the marks and a text selection, and with no button down
    /// over the pages, for the marks' cursor.
    pub(super) fn follow_pointer(&self, cx: &mut gpui::Context<Self>) -> AnyElement {
        let view = cx.entity();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let over = bounds.contains(&event.position);
                    moved.update(cx, |view, cx| {
                        if over || view.editor_pressed || view.selecting || view.auto.is_some() {
                            view.mouse_move(event, window, cx);
                        }
                    });
                });
                let up = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        up.update(cx, |view, cx| view.mouse_up(event, window, cx));
                    }
                });
            },
        )
        // Pinned to the pages' corner: placed by the flow, it sat below the
        // pages, so a pointer over them was never over it, and autoscroll
        // never heard where the pointer went.
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

    /// The editor of the drawn marks over the pages, painted as on paper:
    /// in the light palette, whatever the app's theme.
    pub(super) fn marks_layer(&self) -> Option<AnyElement> {
        let editor = self.editor.clone()?;
        self.doc()?;
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(Paper::new(editor.into_any_element()))
                .into_any_element(),
        )
    }

    /// The row in the bar for marking: the selected text's markups, the
    /// picked markup's colours, deleting what is picked, and saving.
    /// The floating bar's buttons for selected text, a picked markup, or a
    /// save that asks first. `None` when none apply.
    pub(super) fn marking_row(
        &self,
        theme: &Theme,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let hover = theme.hover;
        let small = |id: &'static str, label: &'static str| {
            keys::tab_stop(div().id(id), Role::Button, label, theme)
                .relative()
                .flex_none()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_size(px(12.))
                .hover(move |s| s.bg(hover))
                .child(label)
                .child(probe(id, 0))
        };
        let mut row = div().flex().flex_none().items_center().gap(px(6.));
        let mut any = false;
        if self.selection.is_some_and(|(a, b)| a != b) {
            any = true;
            for (id, label, kind) in [
                ("pdf-highlight", tr("Highlight"), MarkupKind::Highlight),
                ("pdf-underline", tr("Underline"), MarkupKind::Underline),
                ("pdf-strike", tr("Strike out"), MarkupKind::Strike),
            ] {
                row = row.child(small(id, label).cursor_pointer().on_click(cx.listener(
                    move |view, _, window, cx| {
                        // The button pressed goes with the selection, so
                        // the pages keep the keys, Ctrl+Z among them.
                        window.focus(&view.focus, cx);
                        view.mark_selection(kind, cx)
                    },
                )));
            }
        }
        any |= self.picked.is_some();
        match &self.picked {
            Some(Picked::Markup(_)) => {
                for (n, (name, color)) in MARKUP_COLORS.into_iter().enumerate() {
                    let [r, g, b] = color;
                    let id: &'static str =
                        ["pdf-color-0", "pdf-color-1", "pdf-color-2", "pdf-color-3"][n];
                    row = row.child(
                        keys::tab_stop(div().id(id), Role::Button, name, theme)
                            .relative()
                            .size(px(18.))
                            .rounded(px(9.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.recolor_picked(color, cx)),
                            )
                            .child(probe(id, 0)),
                    );
                }
                row = row.child(
                    small("pdf-delete-picked", tr("Delete"))
                        .cursor_pointer()
                        .on_click(cx.listener(|view, _, w, cx| view.delete_picked(w, cx))),
                );
            }
            Some(Picked::Foreign { .. }) => {
                row = row
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child(tr("Another app’s annotation")),
                    )
                    .child(
                        small("pdf-delete-picked", tr("Delete"))
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, w, cx| view.delete_picked(w, cx))),
                    );
            }
            None => {}
        }
        if self.saving == Saving::Changed {
            row = row
                .child(
                    div()
                        .relative()
                        .text_size(px(12.))
                        .child(tr("The file changed since Flumen last saved it."))
                        .child(probe("pdf-save-changed", 0)),
                )
                .child(
                    small("pdf-save-anyway", tr("Write into it"))
                        .cursor_pointer()
                        .on_click(cx.listener(|view, _, w, cx| view.save(true, w, cx))),
                )
                .child(
                    small("pdf-save-instead", tr("Save a copy…"))
                        .cursor_pointer()
                        .on_click(cx.listener(|view, _, w, cx| {
                            view.saving = Saving::Idle;
                            view.save_copy(w, cx)
                        })),
                )
                .child(
                    small("pdf-save-cancel", tr("Cancel"))
                        .cursor_pointer()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.saving = Saving::Idle;
                            cx.notify();
                        })),
                );
            return Some(row.into_any_element());
        }
        any.then(|| row.into_any_element())
    }

    /// Every mark as the annotation it becomes in the file.
    fn annots(&self, window: &mut Window, cx: &App) -> Vec<Annot> {
        let Some(layout) = self.doc().map(|doc| doc.layout.clone()) else {
            return vec![];
        };
        let library = self.library.read(cx);
        let markups = library
            .pdf_marks(self.space)
            .map(|m| m.markups().to_vec())
            .unwrap_or_default();
        let Some(document) = library.document(self.space) else {
            return super::super::marks::annots(&[], &empty_doc(self.space), &layout, &markups);
        };
        let art = crate::editor::pdf_art(document, window.text_system());
        super::super::marks::annots(&art, document, &layout, &markups)
    }

    /// **Save**: writes every mark into the file, through a temporary file
    /// swapped in, so a failed save leaves it whole. A linked file another
    /// app changed since asks first, unless `anyway`.
    pub fn save(&mut self, anyway: bool, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.saving == Saving::Busy || self.doc().is_none() {
            return;
        }
        let Some(file) = self.file(cx) else { return };
        let marks = self.marks(cx).cloned();
        let dropped = marks
            .as_ref()
            .map(|m| m.dropped().clone())
            .unwrap_or_default();
        let base = marks.as_ref().and_then(|m| m.base());
        let annots = self.annots(window, cx);
        // What the save writes, to tell after it whether the marks changed
        // while it ran, and the deleted annotations it takes out.
        let wrote = annots.clone();
        let cleared = dropped.clone();
        let keep = self.keep_file_marks;
        let files = cx.global::<PdfFiles>().clone();
        let engine = cx.global::<Engine>().clone();
        let kept = file.is_kept();
        let source = match kept {
            true => files.0.path(file.hash()),
            false => PathBuf::from(file.path()),
        };
        let pages = file.pages();
        let old = file.hash();
        self.saving = Saving::Busy;
        cx.notify();
        let saving = cx.background_executor().spawn(async move {
            let (seen, bytes) =
                read_file(&source).map_err(|e| trf!("it can’t be read: {error}", error = e))?;
            if asks_first(kept, anyway, base, seen.hash) {
                return Ok(Saved::Changed);
            }
            let out = engine
                .write(Arc::new(bytes), annots, dropped, keep)
                .recv_blocking()
                .map_err(|_| "PDFium stopped".to_owned())??;
            if kept {
                let hash = hash_bytes(&out);
                let claim = files.1.claim(hash);
                files
                    .0
                    .put(hash, &out)
                    .map_err(|e| trf!("Flumen couldn’t keep the copy: {error}", error = e))?;
                return Ok(Saved::Kept(
                    PdfSeen {
                        path: String::new(),
                        hash,
                        size: out.len() as u64,
                        modified: None,
                        pages,
                    },
                    claim,
                ));
            }
            write_swapped(&source, &out)
                .map_err(|e| trf!("it can’t be written: {error}", error = e))?;
            let (mut seen, _) = read_file(&source)
                .map_err(|e| trf!("it can’t be read back: {error}", error = e))?;
            seen.pages = pages;
            Ok::<_, String>(Saved::Linked(seen))
        });
        cx.spawn_in(window, async move |view, cx| {
            let saved = saving.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.saving = Saving::Idle;
                let space = view.space;
                // Marks made or deleted while it saved aren't in the file.
                let behind = view.annots(window, cx) != wrote;
                let wrote_file = matches!(saved, Ok(Saved::Linked(_) | Saved::Kept(..)));
                // An annotation an undo brought back while it saved went
                // from the file, so the pages go without it too.
                let dropped = view.dropped(cx);
                let late = wrote_file && cleared.iter().any(|key| !dropped.contains(key));
                if wrote_file {
                    view.left_out.retain(|key| !cleared.contains(key));
                }
                match saved {
                    Ok(Saved::Changed) => {
                        view.saving = Saving::Changed;
                        PdfReport::with(cx, |r| r.lines.push("pdf-save-changed".into()));
                    }
                    Ok(Saved::Linked(seen)) => {
                        let hash = seen.hash;
                        view.library.update(cx, |library, _| {
                            library.pdf_saved_with(space, seen, &cleared, behind)
                        });
                        PdfReport::saved(cx, hash);
                    }
                    Ok(Saved::Kept(seen, claim)) => {
                        let hash = seen.hash;
                        view.library.update(cx, |library, _| {
                            library.pdf_saved_with(space, seen, &cleared, behind)
                        });
                        drop(claim);
                        if hash != old {
                            super::super::remove_copy_file(old, view.library.clone(), cx);
                        }
                        PdfReport::saved(cx, hash);
                    }
                    Err(error) => {
                        view.notice =
                            Some(trf!("The PDF wasn’t saved: {error}", error = error).into());
                        PdfReport::with(cx, |r| r.lines.push(format!("pdf-save-failed {error:?}")));
                    }
                }
                if late {
                    let keep = (view.scroll, view.own.unwrap_or(view.zoom), view.fit);
                    view.reopen(keep, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// **Save a copy…**: an annotated copy elsewhere, for a linked or a
    /// kept PDF alike. The note keeps its file and stays as it was.
    pub fn save_copy(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.doc().is_none() {
            return;
        }
        let Some(file) = self.file(cx) else { return };
        let name = Path::new(file.path())
            .file_stem()
            .map(|s| format!("{} (annotated).pdf", s.to_string_lossy()))
            .unwrap_or_else(|| "annotated.pdf".into());
        let answered = cx.global_mut::<PdfAnswer>().0.take();
        if let Some(answer) = answered {
            if let Ok(path) = answer {
                self.save_copy_at(path, window, cx);
            }
            return;
        }
        if probing(cx) {
            eprintln!("replay: Save a copy opens its picker only after a pdf answer step");
            return;
        }
        let folder = crate::platform::documents_dir();
        let picked = crate::platform::prompt_for_new_path(&folder, &name, window, cx);
        cx.spawn_in(window, async move |view, cx| {
            if let Some(Ok(path)) = crate::platform::dialog_answer(picked.await) {
                let _ = view.update_in(cx, |view, window, cx| view.save_copy_at(path, window, cx));
            }
        })
        .detach();
    }

    fn save_copy_at(&mut self, path: PathBuf, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(file) = self.file(cx) else { return };
        let path = match copy_target(path) {
            Ok(path) => path,
            Err(path) => {
                self.notice = Some(
                    trf!(
                        "{file} already exists, so the copy wasn’t saved. Pick another name.",
                        file = path.display()
                    )
                    .into(),
                );
                PdfReport::with(cx, |r| r.lines.push("pdf-copy-exists".into()));
                cx.notify();
                return;
            }
        };
        let keep = self.keep_file_marks;
        let dropped = self.dropped(cx);
        let annots = self.annots(window, cx);
        let engine = cx.global::<Engine>().clone();
        let source = match file.is_kept() {
            true => cx.global::<PdfFiles>().0.path(file.hash()),
            false => PathBuf::from(file.path()),
        };
        if super::super::same_file(&source, &path) {
            self.notice = Some(tr("A copy can’t go over the file itself. Use Save.").into());
            cx.notify();
            return;
        }
        let target = path.clone();
        let writing = cx.background_executor().spawn(async move {
            let (_, bytes) =
                read_file(&source).map_err(|e| trf!("it can’t be read: {error}", error = e))?;
            let out = engine
                .write(Arc::new(bytes), annots, dropped, keep)
                .recv_blocking()
                .map_err(|_| "PDFium stopped".to_owned())??;
            write_swapped(&target, &out)
                .map_err(|e| trf!("it can’t be written: {error}", error = e))
        });
        cx.spawn(async move |view, cx| {
            let written = writing.await;
            let _ = view.update(cx, |view, cx| {
                match written {
                    Ok(()) => {
                        view.notice = Some(
                            trf!("Saved an annotated copy to {file}.", file = path.display())
                                .into(),
                        );
                        PdfReport::with(cx, |r| {
                            r.lines
                                .push(format!("pdf-copy-saved {:?}", path.display().to_string()))
                        });
                    }
                    Err(error) => {
                        view.notice =
                            Some(trf!("The copy wasn’t saved: {error}", error = error).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What the snapshot adds: markups, the pick, and whether it's behind.
    pub(super) fn marks_snapshot(&self, cx: &App) -> String {
        let library = self.library.read(cx);
        let marks = library.pdf_marks(self.space);
        let drawn = library.document(self.space).map_or(String::new(), |doc| {
            let mut at: Vec<String> = doc
                .shapes()
                .map(|s| {
                    let origin = match s.anchor() {
                        flumen_model::InkAnchor::Canvas { origin } => origin,
                        _ => [0., 0.],
                    };
                    format!("{:.0},{:.0}", origin[0] + s.at()[0], origin[1] + s.at()[1])
                })
                .collect();
            at.sort();
            format!(
                " strokes={} shapes={} lines={} notes={} shapes-at={}",
                doc.strokes().len(),
                doc.shapes().len(),
                doc.connections().len(),
                doc.boxes().len(),
                at.join(";")
            )
        });
        let colors: Vec<String> = marks.map_or(vec![], |m| {
            m.markups()
                .iter()
                .map(|m| format!("{}:{}", m.kind().key(), flumen_model::hex(m.color())))
                .collect()
        });
        format!(
            " behind={} markups={} dropped={} foreign={} picked={}{drawn} markup-colors={}",
            library.pdf_behind(self.space),
            marks.map_or(0, |m| m.markups().len()),
            marks.map_or(0, |m| m.dropped().len()),
            self.foreign.values().map(Vec::len).sum::<usize>(),
            self.picked.as_ref().map_or("-".into(), picked_name),
            colors.join(";"),
        )
    }
}

/// Whether Save asks before writing into the linked file: when its bytes
/// aren't the ones Flumen last wrote or took, `base`, or Flumen never took
/// their hash, so they may hold what a write would take out. Flumen's own
/// copy never changes under it, and `anyway` is the answer to the asking.
fn asks_first(kept: bool, anyway: bool, base: Option<ImageHash>, now: ImageHash) -> bool {
    !kept && !anyway && base != Some(now)
}

/// Where **Save a copy…** writes for the path the picker gave: with `.pdf`
/// added when it has none. The picker asked about overwriting the name as
/// typed, not that one, so a file already there by the new name is
/// `Err`, never written over.
fn copy_target(mut path: PathBuf) -> Result<PathBuf, PathBuf> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    {
        return Ok(path);
    }
    path.as_mut_os_string().push(".pdf");
    match std::fs::symlink_metadata(&path) {
        Ok(_) => Err(path),
        Err(_) => Ok(path),
    }
}

/// Whether the note holds the record a payload in its file names, by id.
/// A payload that doesn't parse names nothing the note could lack.
fn holds<P: flumen_model::Persist>(
    library: &flumen_model::Library<P>,
    space: flumen_model::SpaceId,
    payload: &str,
) -> bool {
    let Some((kind, id)) = super::super::marks::payload_id(payload) else {
        return true;
    };
    let doc = library.document(space);
    match kind {
        "stroke" => flumen_model::StrokeId::from_bytes(&id)
            .is_some_and(|id| doc.is_some_and(|d| d.stroke(id).is_some())),
        "shape" => flumen_model::ShapeId::from_bytes(&id)
            .is_some_and(|id| doc.is_some_and(|d| d.shape(id).is_some())),
        "line" => flumen_model::ConnectionId::from_bytes(&id)
            .is_some_and(|id| doc.is_some_and(|d| d.connection(id).is_some())),
        "note" => flumen_model::BoxId::from_bytes(&id)
            .is_some_and(|id| doc.is_some_and(|d| d.textbox(id).is_some())),
        "markup" => MarkupId::from_bytes(&id).is_some_and(|id| {
            library
                .pdf_marks(space)
                .is_some_and(|m| m.markup(id).is_some())
        }),
        _ => true,
    }
}

fn picked_name(picked: &Picked) -> String {
    match picked {
        Picked::Markup(_) => "markup".into(),
        Picked::Foreign { key, .. } => format!("foreign:{key}"),
    }
}

fn empty_doc(space: flumen_model::SpaceId) -> flumen_model::Document {
    flumen_model::Document::pdf(space, None, vec![], vec![], vec![])
        .expect("an empty document is whole")
}

/// What a save did.
enum Saved {
    Linked(PdfSeen),
    Kept(PdfSeen, crate::pdf::Claim),
    Changed,
}

/// Each line's box, from characters' boxes in reading order: a character
/// whose middle sits within the line's height joins it.
pub fn line_boxes(chars: impl Iterator<Item = [f32; 4]>) -> Vec<[f32; 4]> {
    let mut lines: Vec<[f32; 4]> = vec![];
    for r in chars {
        let middle = (r[1] + r[3]) / 2.;
        match lines.last_mut() {
            Some(line) if middle >= line[1] && middle <= line[3] && r[0] >= line[0] - 2. => {
                line[0] = line[0].min(r[0]);
                line[1] = line[1].min(r[1]);
                line[2] = line[2].max(r[2]);
                line[3] = line[3].max(r[3]);
            }
            _ => lines.push(r),
        }
    }
    lines
}

/// Writes `bytes` to `path` through a temporary file in the same folder,
/// synced, then swapped in, so a write that fails or is killed partway
/// leaves the file there whole and no temporary file behind.
pub fn write_swapped(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_swapped_by(path, bytes, |file, bytes| file.write_all(bytes))
}

fn write_swapped_by(
    path: &Path,
    bytes: &[u8],
    write: impl FnOnce(&mut std::fs::File, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    // A new file under a name no one can guess, never one already there,
    // which may be a link to another file a write would go through.
    let mut tries = 0;
    let (temp, mut file) = loop {
        let temp = dir.join(format!(".{name}.flumen-{:016x}.tmp", random()));
        let mut new = std::fs::OpenOptions::new();
        new.write(true).create_new(true);
        // On a Mac it gets the old one's rights last. Until then it is for
        // its owner alone, as the old one may be.
        #[cfg(target_os = "macos")]
        if path.exists() {
            std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
        }
        match new.open(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 16 => tries += 1,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        write(&mut file, bytes)?;
        crate::platform::take_over_details(path, &temp)?;
        flumen_store::export::sync_file(&file)?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// 64 bits no one outside this process can guess: the standard library's
/// randomly keyed hasher, over the time and a count.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNT.fetch_add(1, Ordering::Relaxed));
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    hasher.finish()
}

/// An element that draws its child with the light theme, as marks on a
/// white page need, then puts the app's theme back.
struct Paper {
    child: AnyElement,
}

impl Paper {
    fn new(child: AnyElement) -> Paper {
        Paper { child }
    }

    fn with<T>(cx: &mut App, f: impl FnOnce(&mut App) -> T) -> T {
        let theme = *cx.global::<Theme>();
        *cx.global_mut::<Theme>() = Theme::for_appearance(WindowAppearance::Light);
        let out = f(cx);
        *cx.global_mut::<Theme>() = theme;
        out
    }
}

impl IntoElement for Paper {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Paper {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = &mut self.child;
        (Paper::with(cx, |cx| child.request_layout(window, cx)), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        Paper::with(cx, |cx| {
            child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        Paper::with(cx, |cx| child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_that_fails_partway_leaves_the_old_file_whole_and_no_temp_file() {
        let dir = tempfile_dir();
        let path = dir.join("paper.pdf");
        std::fs::write(&path, b"%PDF-1.4 the old file").unwrap();
        let failed = write_swapped_by(&path, b"%PDF-1.4 the new, longer file", |file, bytes| {
            file.write_all(&bytes[..10])?;
            Err(io::Error::other("the disk filled up"))
        });
        assert!(failed.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.4 the old file");
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "only the file itself is left: {left:?}");

        write_swapped(&path, b"%PDF-1.4 the new file").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.4 the new file");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_private_pdf_is_private_while_it_is_written_and_a_new_one_is_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("flumen-pdf-rights-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("paper.pdf");
        let rights = |info: std::fs::Metadata| info.permissions().mode() & 0o777;
        let now = || rights(std::fs::metadata(&path).unwrap());
        let plain = dir.join("plain");
        std::fs::write(&plain, b"").unwrap();
        write_swapped(&path, b"new").unwrap();
        assert_eq!(now(), rights(std::fs::metadata(&plain).unwrap()));

        for kept in [0o600, 0o644] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(kept)).unwrap();
            write_swapped_by(&path, b"newer", |file, bytes| {
                assert_eq!(rights(file.metadata()?), 0o600);
                file.write_all(bytes)
            })
            .unwrap();
            assert_eq!(now(), kept);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_asks_before_writing_into_a_file_flumen_has_not_seen() {
        let (a, b) = (
            ImageHash::from_bytes([1; 32]),
            ImageHash::from_bytes([2; 32]),
        );
        assert!(
            !asks_first(false, false, Some(a), a),
            "the bytes Flumen saw"
        );
        assert!(
            asks_first(false, false, Some(a), b),
            "another app changed it"
        );
        assert!(
            asks_first(false, false, None, a),
            "Flumen never took its hash, so it can't know"
        );
        assert!(
            !asks_first(false, true, None, a),
            "unless told to write anyway"
        );
        assert!(
            !asks_first(true, false, None, a),
            "Flumen's own copy never changes"
        );
    }

    #[test]
    fn a_copy_never_goes_over_a_file_by_the_name_with_pdf_added() {
        let dir = tempfile_dir();
        let taken = dir.join("notes.pdf");
        std::fs::write(&taken, b"someone's file").unwrap();
        assert_eq!(copy_target(dir.join("notes")), Err(taken.clone()));
        assert_eq!(std::fs::read(&taken).unwrap(), b"someone's file");
        assert_eq!(
            copy_target(dir.join("other")),
            Ok(dir.join("other.pdf")),
            "a free name takes .pdf"
        );
        assert_eq!(
            copy_target(taken.clone()),
            Ok(taken),
            "a name the picker asked about as it is"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_s_payload_the_note_lacks_is_told_by_its_record_id() {
        use flumen_model::{Library, Snapshot, Timestamp, UiState};
        let mut lib: Library<Vec<Vec<flumen_model::Change>>> = Library::open(
            Snapshot {
                ui: UiState::new(flumen_model::Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            Timestamp::from_millis(0),
        );
        let space = lib
            .add_pdf(
                PdfSeen {
                    path: r"C:\a.pdf".into(),
                    hash: ImageHash::from_bytes([1; 32]),
                    size: 1,
                    modified: None,
                    pages: 1,
                },
                false,
                Timestamp::from_millis(1),
            )
            .id();
        let markup = Markup::new(
            0,
            MarkupKind::Highlight,
            [1, 2, 3],
            vec![[1., 1., 5., 5.]],
            "x".into(),
        )
        .unwrap();
        let mine = markup.id();
        lib.add_markups(space, vec![markup]);
        let hex =
            |id: MarkupId| -> String { id.to_bytes().iter().map(|b| format!("{b:02x}")).collect() };
        let payload = |id: String| format!("focus1\tmarkup\t{id}\thighlight\t#010203\t1,1,5,5\tx");
        assert!(holds(&lib, space, &payload(hex(mine))));
        assert!(
            !holds(&lib, space, &payload("00".repeat(16))),
            "another note's mark"
        );
        assert!(holds(&lib, space, "not a payload"), "names nothing");
    }

    #[test]
    fn selected_characters_make_one_box_a_line() {
        let chars = [
            [10., 10., 15., 22.],
            [15., 10., 20., 22.],
            [20., 11., 26., 21.],
            [10., 30., 15., 42.],
            [15., 30., 30., 42.],
        ];
        assert_eq!(
            line_boxes(chars.into_iter()),
            vec![[10., 10., 26., 22.], [10., 30., 30., 42.]]
        );
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flumen-swap-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
