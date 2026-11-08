//! The one element that shows a document. It fills the editor's viewport,
//! so it paints every frame and always registers the input handler, even
//! with the caret scrolled away.

use std::rc::Rc;

use focus_model::Marker;
use gpui::{
    App, Bounds, DispatchPhase, ElementId, ElementInputHandler, Entity, GlobalElementId, Hitbox,
    HitboxBehavior, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollEvent, SharedString, Style, TextRun, Window, fill, font, point, prelude::*, px,
    relative, size,
};

use super::DocumentEditor;
use super::surface::{Frame, Piece};
use crate::platform::UI_FONT;
use crate::theme::Theme;

pub struct DocumentElement {
    pub editor: Entity<DocumentEditor>,
}

pub struct Prepaint {
    frame: Rc<Frame>,
    origin: Point<Pixels>,
    hitbox: Hitbox,
    caret: Option<Bounds<Pixels>>,
    selection: Vec<Bounds<Pixels>>,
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
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.editor.update(cx, |editor, cx| {
            let frame = editor.prepare(bounds, window, cx);
            editor.time_drawn_inputs(window, cx);
            let origin = editor.origin;
            let shift = |rect: Bounds<Pixels>| Bounds::new(origin + rect.origin, rect.size);
            let focused = editor.focus.is_focused(window);
            let (caret, selection) = editor.selection_geometry(&frame, cx);
            Prepaint {
                origin,
                hitbox,
                caret: caret.filter(|_| focused).map(shift),
                selection: selection.into_iter().map(shift).collect(),
                frame,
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
        let theme = *cx.global::<Theme>();
        let Prepaint {
            frame,
            origin,
            hitbox,
            caret,
            selection,
        } = prepaint;
        let origin = *origin;
        let mask = window.content_mask().bounds;
        let top = mask.top() - origin.y;
        let bottom = mask.bottom() - origin.y;
        for piece in frame.visible(top, bottom) {
            paint_box(frame, piece, origin, &theme, window);
        }
        for rect in selection.iter() {
            window.paint_quad(fill(*rect, theme.selection));
        }
        for piece in frame.visible(top, bottom) {
            paint_text(frame, piece, origin, &theme, window, cx);
        }
        if let Some(caret) = caret {
            window.paint_quad(fill(*caret, theme.accent));
        }

        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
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
        let wheel = hitbox.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && wheel.should_handle_scroll(window) {
                editor.update(cx, |editor, cx| editor.scroll_wheel(event, cx));
            }
        });
        // A drag keeps following the mouse outside the viewport, so these
        // two don't check the hitbox.
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                editor.update(cx, |editor, cx| editor.mouse_move(event, cx));
            }
        });
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                editor.update(cx, |editor, cx| editor.mouse_up(cx));
            }
        });
    }
}

/// A code block's background, under the selection.
fn paint_box(
    frame: &Frame,
    piece: &Piece,
    origin: Point<Pixels>,
    theme: &Theme,
    window: &mut Window,
) {
    let pad = frame.blocks[piece.block].style().pad;
    if pad > px(0.) {
        let at = origin + piece.origin;
        let height = piece.height + pad * 2.;
        let bounds = Bounds::new(point(at.x, at.y - pad), size(frame.width, height));
        window.paint_quad(fill(bounds, theme.chrome).corner_radii(px(6.)));
    }
}

fn paint_text(
    frame: &Frame,
    piece: &Piece,
    origin: Point<Pixels>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let placed = &frame.blocks[piece.block];
    let Some(layout) = placed.layout() else {
        return;
    };
    let at = origin + piece.origin;
    if piece.rows.start == 0 {
        paint_marker(
            frame,
            piece.block,
            placed.marker,
            at,
            origin,
            theme,
            window,
            cx,
        );
    }
    layout.paint_rows(
        piece.rows.clone(),
        point(at.x + layout.style.inset, at.y),
        frame.width - layout.style.inset,
        window,
        cx,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_marker(
    frame: &Frame,
    block: usize,
    marker: Marker,
    at: Point<Pixels>,
    origin: Point<Pixels>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let style = frame.blocks[block].style();
    let height = style.line_height;
    match marker {
        Marker::None => {}
        Marker::Bullet => {
            let dot = px(6.);
            let bounds = Bounds::new(
                point(at.x + px(10.), at.y + (height - dot) / 2.),
                size(dot, dot),
            );
            window.paint_quad(fill(bounds, theme.text).corner_radii(dot / 2.));
        }
        Marker::Number(n) => {
            let line = label(format!("{n}.").into(), style.font_size, theme.muted, window);
            let x = at.x + style.inset - px(6.) - line.width;
            let _ = line.paint(
                point(x, at.y),
                height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        Marker::Check { done } => {
            let Some(bounds) = frame.checkbox(block) else {
                return;
            };
            let bounds = Bounds::new(origin + bounds.origin, bounds.size);
            if done {
                window.paint_quad(fill(bounds, theme.accent).corner_radii(px(3.)));
                let tick = label("✓".into(), px(12.), theme.surface, window);
                let x = bounds.left() + (bounds.size.width - tick.width) / 2.;
                let _ = tick.paint(
                    point(x, bounds.top()),
                    bounds.size.height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            } else {
                window.paint_quad(
                    fill(bounds, theme.surface)
                        .corner_radii(px(3.))
                        .border_widths(px(1.5))
                        .border_color(theme.muted),
                );
            }
        }
    }
}

fn label(
    text: SharedString,
    font_size: Pixels,
    color: gpui::Hsla,
    window: &Window,
) -> gpui::ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font(UI_FONT),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, font_size, &[run], None)
}
