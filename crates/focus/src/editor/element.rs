//! The one element that shows a document. It fills the editor's viewport,
//! so it paints every frame and always registers the input handler, even
//! with the caret scrolled away. The sheets or the canvas take all of it
//! but a status strip along the bottom, which shows the page number, or a
//! canvas's zoom.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, BorderStyle, Bounds, ContentMask, DispatchPhase, ElementId, ElementInputHandler, Entity,
    GlobalElementId, Hitbox, HitboxBehavior, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PinchEvent, Pixels, ScrollEvent, Style, TextAlign, TextRun, Window, fill, font,
    point, prelude::*, px, quad, relative, size, transparent_black,
};

use super::painter;
use super::surface::{Frame, Overlay, PageRect, PlacedInk, ViewMap};
use super::{DocumentEditor, PrepareMode, Replay, Wheeled};
use crate::platform::UI_FONT;
use crate::report::Report;
use crate::theme::Theme;

const STRIP_HEIGHT: Pixels = px(28.);
const STRIP_FONT: Pixels = px(12.);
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
        let sheets = sheets(bounds);
        let hitbox = window.insert_hitbox(sheets, HitboxBehavior::Normal);
        self.editor.update(cx, |editor, cx| {
            let focused = editor.focus.is_focused(window);
            // Only a focused editor sees `Space` go up, so focus that moved
            // away or was dropped ends a pan that `Space` held.
            if !focused {
                editor.end_space_pan(cx);
            }
            let frame = editor.prepare(sheets, PrepareMode::Paint, window, cx);
            let prepared = started.elapsed();
            editor.follow_composition(window);
            editor.time_drawn_inputs(window, cx);
            let wheeled = editor.time_frame(started, cx);
            let theme = *cx.global::<Theme>();
            let (ink, selection) = editor.placed_ink(&frame, &theme, window, cx);
            Prepaint {
                prepared,
                overlay: editor.overlay(&frame, focused, cx),
                ink,
                selection,
                wheeled,
                view: editor.view,
                hitbox,
                frame,
                prepaint_took: started.elapsed(),
            }
        })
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
        let Prepaint {
            frame,
            view,
            hitbox,
            overlay,
            ink,
            selection,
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
        if let Some(rect) = selection {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: sheets(bounds),
                }),
                |window| paint_selection(view.to_screen(*rect), &theme, window),
            );
        }
        let label = match frame.page_number(view) {
            Some(page) => page.to_string(),
            None => format!("{:.0}%", view.zoom() * 100.),
        };
        paint_strip(bounds, label, &theme, window, cx);
        let editor = self.editor.read(cx);
        if let Some(cursor) = editor
            .draw_cursor(frame, view, selection.or(overlay.marks.group), window)
            .or_else(|| editor.canvas_cursor())
        {
            window.set_cursor_style(cursor, hitbox);
        }
        if let Some(radius) = editor.eraser_ring() {
            paint_ring(window.mouse_position(), radius, view, &theme, window);
        }
        let took = *prepaint_took + started.elapsed();
        Report::record(cx, |report| {
            report.frames.push(took);
            report.prepares.push(*prepared);
            report.inks.push(*prepaint_took - *prepared);
            report.paints.push(painted);
            let (ink, text) = ink_painted.unwrap_or_default();
            report.ink_paints.push(ink);
            report.text_paints.push(text);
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
        // A replay is the only pointer while it runs. Windows still sends
        // the real mouse's moves to the window under it, active or not,
        // and on a shared PC those would end a replayed press or drag.
        if cx.has_global::<Replay>() {
            return;
        }
        let editor = self.editor.clone();
        let down = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && down.is_hovered(window)
            {
                editor.update(cx, |editor, cx| editor.mouse_down(event, window, cx));
            }
        });
        let editor = self.editor.clone();
        let middle = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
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
            if phase == DispatchPhase::Bubble && wheel.should_handle_scroll(window) {
                editor.update(cx, |editor, cx| editor.scroll_wheel(event, cx));
            }
        });
        // A pinch starts over the canvas, and its moves, end, or cancel
        // reach it wherever the pointer has gone since.
        let editor = self.editor.clone();
        let pinch = hitbox.clone();
        window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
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
            if phase == DispatchPhase::Bubble {
                editor.update(cx, |editor, cx| editor.mouse_move(event, window, cx));
            }
        });
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            match event.button {
                MouseButton::Left => editor.update(cx, |editor, cx| editor.mouse_up(window, cx)),
                MouseButton::Middle => editor.update(cx, |editor, cx| editor.canvas_middle_up(cx)),
                _ => {}
            }
        });
    }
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

fn sheets(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let height = (bounds.size.height - STRIP_HEIGHT).max(px(0.));
    Bounds::new(bounds.origin, size(bounds.size.width, height))
}

/// The strip under the sheets, on the desk, with the page number at its
/// right end in screen-size text. It never uses the accent colour, which
/// `check-pages.ps1` looks for to find a done checkbox.
fn paint_strip(
    bounds: Bounds<Pixels>,
    label: String,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let top = sheets(bounds).bottom();
    let strip = Bounds::new(
        point(bounds.left(), top),
        size(bounds.size.width, bounds.bottom() - top),
    );
    window.paint_quad(fill(strip, theme.desk));
    let run = TextRun {
        len: label.len(),
        font: font(UI_FONT),
        color: theme.muted,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(label.into(), STRIP_FONT, &[run], None);
    let origin = point(strip.right() - STRIP_PADDING - line.width, strip.top());
    let _ = line.paint(origin, strip.size.height, TextAlign::Left, None, window, cx);
}
