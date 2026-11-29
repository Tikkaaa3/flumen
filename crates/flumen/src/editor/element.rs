//! The one element that shows a document. It fills the editor's viewport,
//! so it paints every frame and always registers the input handler, even
//! with the caret scrolled away. The sheets or the canvas take all of it,
//! with the page number, or a canvas's zoom, small in the bottom-right
//! corner.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, BorderStyle, Bounds, ContentMask, CursorStyle, DispatchPhase, ElementId,
    ElementInputHandler, Entity, GlobalElementId, Hitbox, HitboxBehavior, LayoutId, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, ScrollEvent,
    Style, TextAlign, TextRun, Window, fill, font, point, prelude::*, px, quad, relative, size,
    transparent_black,
};

use super::code::label_line;
use super::line_control::{Control, LineControl, LineControls};
use super::painter;
use super::picks::PickFrame;
use super::surface::{Frame, Overlay, PagePoint, PageRect, PlacedInk, ViewMap};
use super::table_grips::{TableHandles, paint_table_handles};
use super::{DocumentEditor, PrepareMode, Wheeled};
use crate::platform::{CAPTION_FONT, GLYPH_LINE, GLYPH_MORE, UI_FONT};
use crate::replay::{self, Replay};
use crate::report::Report;
use crate::theme::Theme;

/// How far above a pick its turn handle sits, on screen.
const TURN_GAP: Pixels = px(22.);
/// The row along the bottom that the corner's label and the capture
/// status line sit in, over the document.
pub(super) const STRIP_HEIGHT: Pixels = px(28.);
const STRIP_FONT: Pixels = px(11.5);
const STRIP_PADDING: Pixels = px(16.);

pub struct DocumentElement {
    pub editor: Entity<DocumentEditor>,
}

pub struct Prepaint {
    frame: Rc<Frame>,
    view: ViewMap,
    hitbox: Hitbox,
    overlay: Overlay,
    ink: Vec<PlacedInk>,
    selection: Option<PageRect>,
    lines: LineControls,
    /// Each control's hitbox, in the order of `lines.controls`, and each
    /// line's while a replay runs, with its probe and block.
    line_hitboxes: Vec<Hitbox>,
    band_hitboxes: Vec<(&'static str, usize, Hitbox)>,
    /// The tables' handles, each one's hitbox in their order, and while a
    /// replay runs each table's outline with its block.
    tables: TableHandles,
    table_hitboxes: Vec<Hitbox>,
    table_bands: Vec<(usize, Hitbox)>,
    wheeled: Option<Wheeled>,
    prepared: Duration,
    prepaint_took: Duration,
}

impl IntoElement for DocumentElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for DocumentElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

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
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        let layout = window.request_layout(style, [], cx);
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let started = Instant::now();
        let pdf = self.editor.read(cx).is_pdf();
        let sheets = sheets_of(bounds, pdf);
        let hitbox = window.insert_hitbox(sheets, HitboxBehavior::Normal);
        let mut prepaint = self.editor.update(cx, |editor, cx| {
            let focused = editor.focus.is_focused(window);
            // Only a focused editor sees `Space` go up, so focus that moved
            // away or was dropped ends a pan that `Space` held.
            if !focused {
                editor.end_space_pan(cx);
            }
            let frame = editor.prepare(sheets, PrepareMode::Paint, window, cx);
            let page = frame.page_number(&editor.view);
            editor.note_page(page, cx);
            editor.report_head(cx);
            let prepared = started.elapsed();
            editor.follow_composition(window, cx);
            editor.time_drawn_inputs(window, cx);
            let wheeled = editor.time_frame(started, cx);
            let theme = *cx.global::<Theme>();
            let (ink, selection) = editor.placed_ink(&frame, &theme, window, cx);
            let mut lines = editor.line_controls(&frame, focused, cx);
            lines
                .controls
                .extend(editor.code_labels(&frame, window, cx));
            lines
                .controls
                .extend(editor.card_cloze(&frame, focused, window, cx));
            lines.controls.extend(editor.look_controls(&frame, cx));
            lines.controls.extend(editor.fold_controls(&frame, cx));
            lines.bands.extend(editor.face_bands(&frame));
            let tables = editor.table_handles(&frame, focused, cx);
            let grips = editor.note_grip_nodes(&tables);
            if editor.note_line_nodes(&lines) | grips {
                let entity = cx.entity();
                window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
            }
            editor.pin_capture_menu(&lines, bounds.origin, window, cx);
            editor.pin_lang_picker(&lines, bounds.origin, window, cx);
            editor.observe_lines(&frame, &lines, cx);
            editor.observe_captures(&lines, cx);
            Prepaint {
                prepared,
                overlay: {
                    let (lines, preview) = editor.line_paints(&frame, &theme, cx);
                    let (images, face_images) = editor.show_images(&frame, window, cx);
                    let cards = editor.card_paints(&frame, window, cx);
                    let frames = match editor.canvas.is_some() {
                        true => editor.frames_now(&frame, &theme, cx),
                        false => vec![],
                    };
                    Overlay {
                        code: editor.color_code(&frame, window, cx),
                        images,
                        face_images,
                        lines,
                        frames,
                        preview,
                        cards,
                        ..editor.overlay(&frame, focused, cx)
                    }
                },
                ink,
                selection,
                lines,
                line_hitboxes: vec![],
                band_hitboxes: vec![],
                tables,
                table_hitboxes: vec![],
                table_bands: vec![],
                wheeled,
                view: editor.view,
                hitbox,
                frame,
                prepaint_took: started.elapsed(),
            }
        });
        let drawing = self.editor.read(cx).draw.is_some();
        let probing = replay::probing(cx);
        window.with_content_mask(Some(ContentMask { bounds: sheets }), |window| {
            if probing {
                prepaint.band_hitboxes = prepaint
                    .lines
                    .bands
                    .iter()
                    .map(|band| {
                        let hitbox = window.insert_hitbox(band.bounds, HitboxBehavior::Normal);
                        (band.probe, band.block, hitbox)
                    })
                    .collect();
            }
            // In draw mode a mark only shows, so the pen draws over it.
            if !drawing {
                prepaint.line_hitboxes = prepaint
                    .lines
                    .controls
                    .iter()
                    .map(|control| window.insert_hitbox(control.bounds, HitboxBehavior::Normal))
                    .collect();
            }
            if probing {
                prepaint.table_bands = prepaint
                    .tables
                    .bands
                    .iter()
                    .map(|(block, outline)| {
                        (
                            *block,
                            window.insert_hitbox(*outline, HitboxBehavior::Normal),
                        )
                    })
                    .collect();
            }
            prepaint.table_hitboxes = prepaint
                .tables
                .handles
                .iter()
                .map(|handle| window.insert_hitbox(handle.hit, HitboxBehavior::Normal))
                .collect();
        });
        prepaint.prepaint_took = started.elapsed();
        prepaint
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let started = Instant::now();
        let theme = *cx.global::<Theme>();
        let pdf = self.editor.read(cx).is_pdf();
        let Prepaint {
            frame,
            view,
            hitbox,
            overlay,
            ink,
            selection,
            lines,
            line_hitboxes,
            band_hitboxes,
            tables,
            table_hitboxes,
            table_bands,
            wheeled,
            prepared,
            prepaint_took,
        } = prepaint;
        painter::begin_frame(painter::RASTER_BUDGET);
        let ink_painted = frame.paint(view, overlay, ink, &theme, window);
        let text_waits = painter::end_frame();
        if text_waits {
            let editor = self.editor.clone();
            window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
        }
        let painted = started.elapsed();
        if let Some(line) = self.editor.read(cx).image_drop_line() {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: sheets_of(bounds, pdf),
                }),
                |window| {
                    let line = view.to_screen(line);
                    window.paint_quad(fill(line, theme.accent).corner_radii(line.size.height / 2.));
                },
            );
        }
        let pick_frame = self.editor.read(cx).pick_frame(frame, cx);
        if let Some(rect) = selection.filter(|_| pick_frame.is_none()) {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: sheets_of(bounds, pdf),
                }),
                |window| paint_selection(view.to_screen(rect), &theme, window),
            );
        }
        if let Some(shown) = &pick_frame {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: sheets_of(bounds, pdf),
                }),
                |window| paint_pick_frame(shown, view, &theme, window),
            );
        }
        let guides = self.editor.read(cx).guides().to_vec();
        if !guides.is_empty() {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: sheets_of(bounds, pdf),
                }),
                |window| paint_guides(&guides, view, &theme, window),
            );
        }
        // The Dock's corner shows the page and the zoom. With the Ribbon,
        // and in History, the page stays painted here with the pane's icon,
        // and the zoom is on the Ribbon's first line.
        let label = match frame.page_number(view) {
            Some(_) => self.editor.read(cx).page_label().unwrap_or_default(),
            None => String::new(),
        };
        let docked = !crate::theme::ribbon() && !self.editor.read(cx).in_history;
        window.with_content_mask(
            Some(ContentMask {
                bounds: sheets_of(bounds, pdf),
            }),
            |window| {
                for control in &lines.controls {
                    paint_control(control, &theme, window, cx);
                }
                paint_table_handles(tables, &theme, window);
            },
        );
        if !pdf && !docked {
            let mark = self.editor.read(cx).pane_mark;
            paint_strip(bounds, label, mark, &theme, window, cx);
        }
        let editor = self.editor.read(cx);
        let shown = editor
            .grip_cursor(frame, view.to_page(window.mouse_position()), cx)
            .or_else(|| editor.draw_cursor(frame, view, selection.or(overlay.marks.group), window))
            .or_else(|| editor.link_cursor(window))
            .or_else(|| editor.card_cursor(frame, view, window))
            .or_else(|| editor.canvas_cursor())
            .or_else(|| editor.image_cursor(frame, view, window));
        if let Some(cursor) = shown {
            window.set_cursor_style(cursor, hitbox);
        }
        // The cursors GPUI can't name on Windows: the hands, move, and the
        // pens. One for a drag under way holds while the pointer leaves the
        // note, as the window holds the mouse; the others only over it.
        let own = editor
            .own_cursor(shown)
            .filter(|&(_, dragging)| dragging || hitbox.is_hovered(window))
            .map(|(cursor, _)| cursor);
        crate::platform::want_cursor(self.editor.entity_id().as_u64(), own, window.scale_factor());
        if let Some(radius) = editor.eraser_ring() {
            paint_ring(window.mouse_position(), radius, view, &theme, window);
        }
        let took = *prepaint_took + started.elapsed();
        Report::record(cx, |report| {
            if let Some((at, render)) = report.switch_pending.take() {
                report.tab_switch_draws.push((render - at, at.elapsed()));
            }
            report.frames.push(took);
            report.prepares.push(*prepared);
            report.inks.push(*prepaint_took - *prepared);
            report.paints.push(painted);
            let (ink, text, images) = ink_painted.unwrap_or_default();
            report.ink_paints.push(ink);
            report.text_paints.push(text);
            report.image_paints.extend(images);
            if text_waits {
                report.text_deferred += 1;
                if let Some((_, filled)) = report.canvas_frames.last_mut() {
                    *filled = false;
                }
            }
            let kind = match wheeled {
                Some(Wheeled::Scroll) => "pan",
                Some(Wheeled::Zoom) => "zoom",
                None => "other",
            };
            report.frame_kinds.push((view.zoom(), kind));
            match wheeled {
                Some(Wheeled::Scroll) => report.scroll_frames.push(took),
                Some(Wheeled::Zoom) => report.zoom_frames.push(took),
                None => {}
            }
        });

        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        for line_hitbox in line_hitboxes.iter() {
            window.set_cursor_style(CursorStyle::PointingHand, line_hitbox);
        }
        for (probe, block, band) in band_hitboxes.drain(..) {
            replay::register_probe(probe, block, band, window, cx);
        }
        // The editor reads the window's pointer, so a replay's moves show
        // a line's button as the real pointer's do.
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble {
                editor.update(cx, |editor, cx| {
                    editor.track_pointer(Some(event.position), cx)
                });
            }
        });
        let editor = self.editor.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble {
                editor.update(cx, |editor, cx| editor.track_pointer(None, cx));
            }
        });
        // A replay is the only pointer while it runs. Windows still sends
        // the real mouse's moves to the window under it, active or not,
        // and on a shared PC those would end a replayed press or drag.
        // On a PDF page the PDF pane hands the pointer on.
        if !cx.has_global::<Replay>() && !pdf {
            self.editor_mouse(hitbox, window);
        } else if !pdf {
            // A replayed press that the editor's own press handler would
            // take, by the same test, is reported, so a check can tell a
            // press on something over the page from one that reaches it.
            let down = hitbox.clone();
            let canvas = self.editor.read(cx).canvas.is_some();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && down.is_hovered(window)
                {
                    let surface = if canvas { "canvas" } else { "pages" };
                    crate::report::ToolbarReport::pressed(cx, surface);
                }
            });
        }
        // After the editor's own, so these hear a press first and keep it
        // from placing the caret.
        for (control, line_hitbox) in lines.controls.iter().zip(line_hitboxes.iter()) {
            let (editor, pressed) = (self.editor.clone(), line_hitbox.clone());
            let (kind, pressing) = (control.kind, control.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                // The frame on screen outlives a closed note's document.
                if !editor.read(cx).loaded(cx) {
                    return;
                }
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && pressed.is_hovered(window)
                {
                    cx.stop_propagation();
                    editor.update(cx, |editor, cx| editor.press_control(&pressing, window, cx));
                }
            });
            // After the press's handler, so the probe hears the press first.
            replay::register_probe(kind.probe(), control.block, line_hitbox.clone(), window, cx);
        }
        // A table's handles hear a press before the editor, as the line
        // controls do, and a drag from a grip goes on through the
        // editor's own move and release.
        for (handle, hitbox) in tables.handles.iter().zip(table_hitboxes.iter()) {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
            let (editor, pressed) = (self.editor.clone(), hitbox.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                // The frame on screen outlives a closed note's document.
                if !editor.read(cx).loaded(cx) {
                    return;
                }
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && pressed.is_hovered(window)
                    && editor.update(cx, |editor, cx| {
                        editor.press_table_grip(event.position, window, cx)
                    })
                {
                    cx.stop_propagation();
                }
            });
            let (probe, nth) = handle.grip.probe();
            replay::register_probe(probe, nth, hitbox.clone(), window, cx);
        }
        for (block, band) in table_bands.drain(..) {
            replay::register_probe("table-band", block, band, window, cx);
        }
    }
}

impl DocumentElement {
    /// The editor's own mouse handlers, which a replay leaves out.
    fn editor_mouse(&self, hitbox: &Hitbox, window: &mut Window) {
        let editor = self.editor.clone();
        let down = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && down.is_hovered(window)
            {
                editor.update(cx, |editor, cx| editor.mouse_down(event, window, cx));
            }
        });
        let editor = self.editor.clone();
        let right = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Right
                && right.is_hovered(window)
            {
                editor.update(cx, |editor, cx| editor.right_press(event, window, cx));
            }
        });
        // While a note page autoscrolls, any press only stops it.
        let editor = self.editor.clone();
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Capture && editor.read(cx).autoscrolling() {
                cx.stop_propagation();
                editor.update(cx, |editor, cx| editor.stop_autoscroll(cx));
            }
        });
        let editor = self.editor.clone();
        let middle = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Middle
                && middle.is_hovered(window)
            {
                editor.update(cx, |editor, cx| {
                    editor.canvas_middle_down(event.position, cx)
                });
            }
        });
        let editor = self.editor.clone();
        let wheel = hitbox.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble && wheel.should_handle_scroll(window) {
                editor.update(cx, |editor, cx| editor.scroll_wheel(event, cx));
            }
        });
        // A pinch starts over the canvas, and its moves, end, or cancel
        // reach it wherever the pointer has gone since.
        let editor = self.editor.clone();
        let pinch = hitbox.clone();
        window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble
                && (pinch.is_hovered(window) || editor.read(cx).pinching())
            {
                editor.update(cx, |editor, cx| editor.pinch(event, cx));
            }
        });
        // A drag keeps following the mouse outside the viewport, so these
        // two don't check the hitbox.
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase == DispatchPhase::Bubble {
                editor.update(cx, |editor, cx| editor.mouse_move(event, window, cx));
            }
        });
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            // The frame on screen outlives a closed note's document.
            if !editor.read(cx).loaded(cx) {
                return;
            }
            if phase != DispatchPhase::Bubble {
                return;
            }
            match event.button {
                MouseButton::Left => editor.update(cx, |editor, cx| editor.mouse_up(window, cx)),
                MouseButton::Middle => {
                    editor.update(cx, |editor, cx| editor.canvas_middle_up(event.position, cx))
                }
                _ => {}
            }
        });
    }
}

/// A line's button, muted on a tint, or its mark, in the accent colour,
/// each darker under the pointer. A capture's button is as dark while its
/// menu is open.
fn paint_control(control: &LineControl, theme: &Theme, window: &mut Window, cx: &mut App) {
    let bounds = control.bounds;
    let pressed = control.hovered || control.pinned;
    let tint = match (control.kind, pressed) {
        (Control::Track | Control::Capture, false) | (Control::Mark(_), true) => Some(theme.hover),
        (Control::Track | Control::Capture, true) => Some(theme.selected),
        (Control::Mark(_), false) => None,
        (Control::Lang(lang), _) => return paint_label(lang, bounds, pressed, theme, window, cx),
        (Control::CopyCode { copied }, _) => {
            let line = super::code::copy_line(copied, theme.muted, window);
            return paint_code_button(line, bounds, pressed, theme, window, cx);
        }
        (Control::Cloze { ready }, _) => {
            return paint_cloze(ready, bounds, pressed, theme, window, cx);
        }
        (Control::Fold { folded }, _) => return paint_fold(folded, bounds, pressed, theme, window),
        (Control::Look(callout), _) => {
            return paint_look(callout, bounds, pressed, theme, window);
        }
    };
    let glyph = match control.kind {
        Control::Track | Control::Mark(_) => GLYPH_LINE,
        Control::Capture => GLYPH_MORE,
        Control::Lang(_)
        | Control::CopyCode { .. }
        | Control::Cloze { .. }
        | Control::Look(_)
        | Control::Fold { .. } => return,
    };
    if let Some(tint) = tint {
        window.paint_quad(fill(bounds, tint).corner_radii(bounds.size.height / 4.));
    }
    let run = TextRun {
        len: glyph.len(),
        font: font(CAPTION_FONT),
        color: match control.kind {
            Control::Mark(_) => theme.accent,
            Control::Track
            | Control::Capture
            | Control::Lang(_)
            | Control::CopyCode { .. }
            | Control::Cloze { .. }
            | Control::Look(_)
            | Control::Fold { .. } => theme.muted,
        },
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let glyph =
        window
            .text_system()
            .shape_line(glyph.into(), bounds.size.height * 0.6, &[run], None);
    let origin = point(
        bounds.left() + (bounds.size.width - glyph.width) / 2.,
        bounds.top(),
    );
    let _ = glyph.paint(
        origin,
        bounds.size.height,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// A callout's chevron: pointing right while it is folded, down while it
/// is open, muted, on a tint under the pointer.
fn paint_fold(
    folded: bool,
    bounds: Bounds<Pixels>,
    pressed: bool,
    theme: &Theme,
    window: &mut Window,
) {
    if pressed {
        window.paint_quad(fill(bounds, theme.hover).corner_radii(bounds.size.height / 4.));
    }
    let glyph = match folded {
        true => super::icons::CHEVRON_RIGHT,
        false => super::icons::CHEVRON_DOWN,
    };
    let pen = super::icons::Pen::sized(f32::from(bounds.size.width));
    super::icons::paint(glyph, pen, theme.muted, bounds, window);
}

/// A callout's icon, which the page paints: under the pointer, or while its
/// menu is open, a tint behind it and the icon again over the tint.
fn paint_look(
    callout: flumen_model::Callout,
    bounds: Bounds<Pixels>,
    pressed: bool,
    theme: &Theme,
    window: &mut Window,
) {
    if !pressed {
        return;
    }
    window.paint_quad(fill(bounds, theme.hover).corner_radii(bounds.size.height / 4.));
    let (_, ink) = super::callout::colors(callout.look, theme);
    let icon = Bounds::new(
        bounds.origin + point(super::callout::ICON_PAD, super::callout::ICON_PAD),
        bounds.size - size(super::callout::ICON_PAD * 2., super::callout::ICON_PAD * 2.),
    );
    let pen = super::icons::Pen::sized(f32::from(icon.size.width));
    super::icons::paint(super::callout::icon(callout), pen, ink, icon, window);
}

/// A card's Cloze button: in the accent colour on its soft tint once words
/// are selected, and muted on the card's own ground until then.
fn paint_cloze(
    ready: bool,
    bounds: Bounds<Pixels>,
    pressed: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let radius = bounds.size.height / 4.;
    let (ground, ink) = match ready {
        true => (theme.accent_soft, theme.accent),
        false => (theme.card, theme.muted),
    };
    window.paint_quad(fill(bounds, ground).corner_radii(radius));
    if pressed {
        window.paint_quad(fill(bounds, theme.hover).corner_radii(radius));
    }
    let line = super::code::cloze_line(ready, ink, window);
    let origin = point(
        bounds.left() + (bounds.size.width - line.width) / 2.,
        bounds.top(),
    );
    let _ = line.paint(
        origin,
        bounds.size.height,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// A code block's language, muted, on the panel's own colour so it reads
/// over a first line long enough to run under it, and on a tint under the
/// pointer or while its picker is open.
fn paint_label(
    lang: flumen_model::CodeLang,
    bounds: Bounds<Pixels>,
    pressed: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let line = label_line(lang, theme.muted, window);
    paint_code_button(line, bounds, pressed, theme, window, cx);
}

/// A control on a code block's panel: its words, muted, on the panel's
/// own colour, and on a tint under the pointer or while its menu is open.
fn paint_code_button(
    line: gpui::ShapedLine,
    bounds: Bounds<Pixels>,
    pressed: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let radius = bounds.size.height / 4.;
    window.paint_quad(fill(bounds, theme.code).corner_radii(radius));
    if pressed {
        window.paint_quad(fill(bounds, theme.selected).corner_radii(radius));
    }
    let origin = point(
        bounds.left() + (bounds.size.width - line.width) / 2.,
        bounds.top(),
    );
    let _ = line.paint(
        origin,
        bounds.size.height,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// The lasso's selection: a light tint under a dashed edge.
fn paint_selection(rect: Bounds<Pixels>, theme: &Theme, window: &mut Window) {
    window.paint_quad(quad(
        rect,
        px(3.),
        theme.selection.opacity(0.6),
        px(1.),
        theme.muted,
        BorderStyle::Dashed,
    ));
}

/// The lines a drag lines things up on, one pixel wide in the accent.
fn paint_guides(guides: &[super::snap::Guide], view: &ViewMap, theme: &Theme, window: &mut Window) {
    for guide in guides {
        let (a, b) = match guide.down {
            true => (
                PagePoint::new(guide.at, guide.from),
                PagePoint::new(guide.at, guide.to),
            ),
            false => (
                PagePoint::new(guide.from, guide.at),
                PagePoint::new(guide.to, guide.at),
            ),
        };
        let (a, b) = (view.to_window(a), view.to_window(b));
        let rect = match guide.down {
            true => Bounds::new(point(a.x - px(0.5), a.y), size(px(1.), b.y - a.y)),
            false => Bounds::new(point(a.x, a.y - px(0.5)), size(b.x - a.x, px(1.))),
        };
        window.paint_quad(fill(rect, theme.accent));
    }
}

/// The frame around a pick: its dashed box, a handle at each corner and side
/// and one above it to turn it, or a lone line's two ends and the round
/// handle at its middle that bends it.
fn paint_pick_frame(shown: &PickFrame, view: &ViewMap, theme: &Theme, window: &mut Window) {
    const HANDLE: Pixels = px(8.);
    let square = |at: gpui::Point<Pixels>, window: &mut Window| {
        let rect = Bounds::new(at - point(HANDLE, HANDLE) / 2., size(HANDLE, HANDLE));
        window.paint_quad(quad(
            rect,
            px(2.),
            theme.surface,
            px(1.5),
            theme.accent,
            BorderStyle::Solid,
        ));
    };
    let dot = |at: gpui::Point<Pixels>, window: &mut Window| {
        let rect = Bounds::new(at - point(HANDLE, HANDLE) / 2., size(HANDLE, HANDLE));
        window.paint_quad(quad(
            rect,
            HANDLE / 2.,
            theme.surface,
            px(1.5),
            theme.accent,
            BorderStyle::Solid,
        ));
    };
    if let Some((_, start, end)) = shown.ends {
        let spot = |[x, y]: [f32; 2]| view.to_window(PagePoint::new(x, y));
        square(spot(start), window);
        square(spot(end), window);
        if let Some(bend) = shown.bend {
            dot(spot(bend.at), window);
        }
        return;
    }
    let rect = view.to_screen(shown.rect);
    window.paint_quad(quad(
        rect,
        px(2.),
        transparent_black(),
        px(1.),
        theme.accent,
        BorderStyle::Dashed,
    ));
    let (l, r) = (rect.left(), rect.right());
    let (t, b) = (rect.top(), rect.bottom());
    let (cx, cy) = (rect.center().x, rect.center().y);
    for at in [
        point(l, t),
        point(r, t),
        point(r, b),
        point(l, b),
        point(cx, t),
        point(r, cy),
        point(cx, b),
        point(l, cy),
    ] {
        square(at, window);
    }
    if shown.turns {
        let at = point(cx, t - TURN_GAP);
        window.paint_quad(fill(
            Bounds::new(point(cx - px(0.5), t - TURN_GAP), size(px(1.), TURN_GAP)),
            theme.accent,
        ));
        dot(at, window);
    }
}

/// The eraser's reach around the pointer, as wide as its radius at this
/// zoom.
fn paint_ring(
    at: gpui::Point<Pixels>,
    radius: f32,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    let r = px(radius * view.zoom());
    let ring = Bounds::new(point(at.x - r, at.y - r), size(r * 2., r * 2.));
    window.paint_quad(quad(
        ring,
        r,
        transparent_black(),
        px(1.),
        theme.muted,
        BorderStyle::Solid,
    ));
}

/// The sheets, or on a PDF page, whose pane has its own strip, the whole.
fn sheets_of(bounds: Bounds<Pixels>, pdf: bool) -> Bounds<Pixels> {
    if pdf { bounds } else { sheets(bounds) }
}

/// The sheets or the canvas take the whole element; nothing is banded off
/// under them any more.
fn sheets(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    bounds
}

/// The page number, or a canvas's zoom, small in the bottom-right corner
/// over the document, in screen-size text. It never uses the accent colour,
/// which `check-pages.ps1` looks for to find a done checkbox.
fn paint_strip(
    bounds: Bounds<Pixels>,
    label: String,
    mark: Option<(crate::tabs::Pane, bool)>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let top = bounds.bottom() - STRIP_HEIGHT;
    let strip = Bounds::new(
        point(bounds.left(), top),
        size(bounds.size.width, bounds.bottom() - top),
    );
    let run = TextRun {
        len: label.len(),
        font: font(UI_FONT),
        color: theme.faint,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(label.into(), STRIP_FONT, &[run], None);
    let origin = point(strip.right() - STRIP_PADDING - line.width, strip.top());
    let _ = line.paint(origin, strip.size.height, TextAlign::Left, None, window, cx);
    // While split, the pane's icon before the zoom, as its tab shows it.
    if let Some((pane, keyed)) = mark {
        let width = crate::tabs::CORNER_ICON;
        let at = Bounds::new(
            point(origin.x - px(6. + width), strip.top()),
            size(px(width), strip.size.height),
        );
        let color = if keyed { theme.accent } else { theme.muted };
        crate::tabs::paint_pane_icon(at, pane, color, width, window);
    }
}
