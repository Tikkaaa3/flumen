//! The one element that shows a document. It fills the editor's viewport,
//! so it paints every frame and always registers the input handler, even
//! with the caret scrolled away. The sheets take all of it but a status
//! strip along the bottom, which shows the page number.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, DispatchPhase, ElementId, ElementInputHandler, Entity, GlobalElementId, Hitbox,
    HitboxBehavior, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    ScrollEvent, Style, TextAlign, TextRun, Window, fill, font, point, prelude::*, px, relative,
    size,
};

use super::surface::{Frame, Overlay, ViewMap};
use super::{DocumentEditor, PrepareMode};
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
            let frame = editor.prepare(sheets, PrepareMode::Paint, window, cx);
            editor.follow_composition(window);
            editor.time_drawn_inputs(window, cx);
            editor.time_frame(started, cx);
            let focused = editor.focus.is_focused(window);
            Prepaint {
                overlay: editor.overlay(&frame, focused, cx),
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
            prepaint_took,
        } = prepaint;
        frame.paint(view, overlay, &theme, window);
        paint_strip(
            bounds,
            frame.page_number(view).to_string(),
            &theme,
            window,
            cx,
        );
        let took = *prepaint_took + started.elapsed();
        Report::record(cx, |report| report.frames.push(took));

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
