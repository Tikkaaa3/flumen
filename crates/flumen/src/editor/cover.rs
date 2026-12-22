//! A note page's cover: an image edge to edge above its title, which
//! scrolls with the page. It starts at the page's top, under the page's
//! bar, which lies on it with no ground of its own while the page is at its
//! top; a soft shade at its top keeps the bar's controls legible, and it
//! fades into the sheet at its foot, just above the title. **Add cover** shows in the page's bar while the
//! pointer is over it, and in the note's `...` menu; over the cover,
//! **Change**, **Reposition**, and **Remove**. Reposition drags the image
//! up and down under the banner until **Save** keeps where it sits; `Up`
//! and `Down` move it too, `Enter` saves and `Esc` cancels.
//! The buttons that show only under the pointer are no tab stops, so Tab
//! never lands on one unseen; the note menu's cover items are their keys.

use crate::i18n::tr;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use flumen_model::Cover;
use gpui::{
    AnyElement, App, Asset, Bounds, Context, Corners, CursorStyle, Hitbox, HitboxBehavior,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderImage, Role, Window,
    canvas, div, fill, point, prelude::*, px, size,
};

use super::DocumentEditor;
use super::connect::text_button;
use super::image::{ImageFiles, decode};
use crate::replay::probe;
use crate::theme::Theme;

/// The banner's height in page units, from the page's top, under the bar,
/// so it grows with the page's zoom.
pub const COVER_HEIGHT: f32 = 200.;
/// From the banner's foot to the title row.
pub const COVER_GAP: f32 = 12.;
/// How far up from its foot the banner fades into the sheet, in page units.
pub const COVER_FADE: f32 = 72.;
/// At a small zoom, the least strip of picture between the bar and the
/// fade, in page units.
pub const COVER_CLEAR: f32 = 24.;
/// Behind a dark part of the bar, how far past the bar's foot the shade
/// fades out, in screen pixels; behind a light part, how far down from the
/// cover's top the light scrim reaches.
const SHADE_TAIL: f32 = 34.;
const SCRIM_REACH: f32 = 64.;
/// Where the bar's two ends differ, how wide the band between their shades
/// is, and in how many steps it goes from one to the other.
const SHADE_BAND: f32 = 128.;
const SHADE_STEPS: usize = 32;
/// A part of the picture this light or lighter, in mean relative luminance,
/// takes the bar's dark ink, so long as no control-wide cell of it is
/// darker than `LIGHT_LEAST`, where dark ink would not read.
const LIGHT_PICTURE: f32 = 0.55;
const LIGHT_LEAST: f32 = 0.4;
/// How wide each cell of a part is, about one control.
const TONE_CELL: f32 = 24.;
/// A cover decodes to at most this many pixels along its longest side.
const COVER_EDGE: u32 = 2560;
/// How far one press of `Up` or `Down` moves the image in Reposition, of
/// all the way it can go.
const COVER_STEP: f32 = 0.05;

/// How tall the band over a page's title is with the Ribbon, which shows
/// **Add cover** under the pointer.
const RIBBON_COVER_BAND: f32 = 26.;

/// A button that shows only under the pointer: no tab stop, and a press
/// leaves the keys where they are. `hover` is its ground under the
/// pointer; a caller with its own ground passes it here, since an element
/// takes one hover style.
fn pointer_button(
    probe_name: &'static str,
    text: &'static str,
    theme: &Theme,
    hover: gpui::Hsla,
) -> gpui::Stateful<gpui::Div> {
    crate::keys::keep_keys_on_click(div().id(probe_name))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(26.))
        .px(px(6.))
        .rounded(px(crate::ui::R2))
        .text_size(px(crate::ui::TEXT))
        .text_color(theme.ink_3)
        .hover(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(text)
        .child(probe(probe_name, 0))
}

/// How light the picture is behind the page's bar: behind its left end,
/// undo and redo, and behind its right end, the zoom and the note's own
/// corner. A light part takes dark controls, a dark or mid one white.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoverTone {
    pub left: bool,
    pub right: bool,
}

/// The tone the cover's paint last measured, with what it was measured
/// for (the picture, where it sat and the bar's ends), so a frame that
/// changes none of them measures nothing.
pub type ToneCache = Rc<Cell<Option<(u64, CoverTone)>>>;

/// The tone in `cache`, dark at both ends until a picture is measured.
pub fn tone_of(cache: &ToneCache) -> CoverTone {
    cache.get().map_or(CoverTone::default(), |(_, tone)| tone)
}

/// Reposition, while it runs: where the image's focal point is now, and
/// while the pointer holds it, where the press was and the point then.
#[derive(Clone, Copy, Debug)]
pub struct CoverEdit {
    focus: f32,
    grab: Option<(Pixels, f32)>,
}

/// Reads and decodes a cover's file off the main thread, once for each
/// file, upright and no larger than `COVER_EDGE`.
pub struct CoverLoader;

impl Asset for CoverLoader {
    type Source = PathBuf;
    type Output = Option<Arc<RenderImage>>;

    // An `async fn` would hold `App` borrowed, and the loader's future
    // must outlive it.
    #[allow(clippy::manual_async_fn)]
    fn load(path: PathBuf, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            let bytes = std::fs::read(&path).ok()?;
            let pixels = decode(&bytes, COVER_EDGE).ok()?;
            Some(Arc::new(RenderImage::new(vec![::image::Frame::new(
                pixels,
            )])))
        }
    }
}

impl DocumentEditor {
    /// The cover this note page shows: none on a note space, a PDF, or an
    /// earlier version.
    pub(super) fn cover_now(&self, cx: &App) -> Option<Cover> {
        if self.canvas.is_some() || self.pdf || self.in_history {
            return None;
        }
        self.library.read(cx).space(self.space)?.cover()
    }

    pub fn set_cover(&mut self, cover: Option<Cover>, cx: &mut Context<Self>) {
        let space = self.space;
        self.cover_edit = None;
        self.library.update(cx, |library, cx| {
            if library.set_cover(space, cover).is_ok() {
                cx.notify();
            }
        });
        cx.notify();
    }

    /// Reposition: the image follows a drag, `Up` and `Down` until Save or
    /// Cancel. The page goes to its top, where the cover is.
    pub fn reposition_cover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cover) = self.cover_now(cx) {
            self.cover_edit = Some(CoverEdit {
                focus: cover.focus(),
                grab: None,
            });
            self.scroll = super::ScrollAnchor::Start;
            window.focus(&self.cover_keys, cx);
            cx.notify();
        }
    }

    fn save_cover_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(edit), Some(cover)) = (self.cover_edit, self.cover_now(cx)) else {
            return;
        };
        self.set_cover(Some(Cover::new(cover.image, edit.focus)), cx);
        window.focus(&self.focus, cx);
    }

    fn cancel_cover_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cover_edit = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Moves the image a step under the banner: down shows more of its top,
    /// as a drag down does.
    fn nudge_cover(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(edit) = self.cover_edit.as_mut() {
            let by = if down { -COVER_STEP } else { COVER_STEP };
            edit.focus = (edit.focus + by).clamp(0., 1.);
            cx.notify();
        }
    }

    /// Where the page's top is this frame, down from the editor's view,
    /// and the zoom: the cover's banner starts there, under the page's bar,
    /// or under the Ribbon, which keeps the page's top for itself.
    fn page_top(&self) -> Option<(Pixels, f32)> {
        let frame = self.frame.as_ref()?;
        let (at, _) = frame.head()?;
        let view = self.view.at(frame.resolve(self.scroll)?);
        let zoom = view.zoom();
        let y = view.to_window(at).y - view.viewport().origin.y;
        Some((y - px(at.coords()[1]) * zoom, zoom))
    }

    /// The **Add cover** button in the page's bar, over the title's left
    /// edge, or right of undo and redo where they reach past it; it shows
    /// while the pointer is over the bar.
    pub(super) fn add_cover_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.add_cover_at(
            super::PAGE_BAR_ROW_TOP,
            super::toolbar::CLUSTER_ROW,
            theme,
            cx,
        )
    }

    /// With the Ribbon the page keeps no bar: a band with no ground over
    /// the room above the title shows **Add cover** while the pointer is in
    /// it, as the bar does in the Dock style, while the page is at its top.
    pub(super) fn ribbon_cover_band(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !crate::theme::ribbon() {
            return None;
        }
        let scrolled = self
            .frame
            .as_ref()
            .and_then(|frame| frame.resolve(self.scroll))
            .is_some_and(|top| top > px(0.5));
        if scrolled {
            return None;
        }
        let button = self.add_cover_at(0., RIBBON_COVER_BAND, theme, cx)?;
        Some(
            div()
                .id("page-top-band")
                .group("page-bar")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(RIBBON_COVER_BAND))
                .child(button)
                .into_any_element(),
        )
    }

    /// The **Add cover** button, `top` down the pane in a row `high` tall.
    fn add_cover_at(
        &self,
        top: f32,
        high: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.canvas.is_some() || self.pdf || self.in_history || self.cover_now(cx).is_some() {
            return None;
        }
        let (at, _, _) = self.sheet_head()?;
        Some(
            div()
                .absolute()
                .left((at.x - px(5.)).max(px(self.history_room())))
                .top(px(top))
                .h(px(high))
                .flex()
                .items_center()
                .opacity(0.)
                .group_hover("page-bar", |style| style.opacity(1.))
                .child(
                    pointer_button("cover-add", tr("Add cover"), theme, theme.hover).on_click(
                        cx.listener(|editor, _, window, cx| editor.pick_cover(window, cx)),
                    ),
                )
                .into_any_element(),
        )
    }

    /// The cover's banner across the page's width, where the page's top is
    /// this frame; `None` without a cover.
    pub(super) fn cover_banner(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cover = self.cover_now(cx)?;
        let (top, zoom) = self.page_top()?;
        let path = (cx.try_global::<ImageFiles>()?.0)(cover.image);
        let editing = self.cover_edit;
        let focus = editing.map_or(cover.focus(), |edit| edit.focus);
        let start = self.cover_start() * zoom;
        let height = (self.cover_foot() - self.cover_start()) * zoom;
        // The bar that lies on the cover, and how far its controls reach
        // in from the cover's left and right edges: the cover is measured
        // behind each end and shaded for it. With the Ribbon the bar keeps
        // its ground and nothing lies on the cover.
        let bar = (!crate::theme::ribbon())
            .then(|| self.page_bar_height())
            .flatten()
            .map(|height| {
                let corner = self.corner();
                let zoom_width = super::toolbar::zoom_width(&corner, false);
                let right = super::CORNER_RIGHT
                    + 8.
                    + match self.cluster_stacked() {
                        true => self.corner_width.max(zoom_width),
                        false => self.corner_width + 4. + zoom_width,
                    };
                BarOver {
                    height,
                    left: self.history_room() + 8.,
                    right,
                }
            });
        // The shade under the bar, and the fade into the sheet at the
        // foot; while Reposition runs the picture shows plainly to its
        // foot, the shade staying for the bar.
        let paint = CoverPaint {
            ground: theme.chrome,
            bare: CoverTone {
                left: !theme.dark,
                right: !theme.dark,
            },
            bar,
            shade: theme.cover_shade(),
            scrim: theme.cover_scrim(),
            fade: editing
                .is_none()
                .then_some((theme.sheet, COVER_FADE * zoom)),
        };
        let tones = self.cover_tone.clone();
        let editor = cx.entity().downgrade();
        let button = |probe: &'static str, text: &'static str| {
            text_button(probe, 0, text, text, false, theme)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        // The design's cover actions: dark glass buttons at the banner's
        // bottom right, shown while the pointer is on it.
        let glass = |probe: &'static str, text: &'static str| {
            let (fill, ink) = (theme.glass, theme.on_glass);
            pointer_button(probe, text, theme, fill.opacity(0.85))
                .h(px(crate::ui::H))
                .px(px(10.))
                .rounded(px(crate::ui::R3))
                .bg(fill)
                .text_color(ink)
                .font_weight(crate::ui::MEDIUM)
        };
        let tray = div()
            .id("cover-tray")
            .absolute()
            .right(px(12.))
            .bottom(px(10.))
            .flex()
            .items_center()
            .gap(px(6.));
        let tray = match editing {
            None => {
                tray.opacity(0.)
                    .group_hover("note-cover", |style| style.opacity(1.))
                    .child(glass("cover-change", tr("Change")).on_click(
                        cx.listener(|editor, _, window, cx| editor.pick_cover(window, cx)),
                    ))
                    .child(glass("cover-reposition", tr("Reposition")).on_click(
                        cx.listener(|editor, _, window, cx| editor.reposition_cover(window, cx)),
                    ))
                    .child(
                        glass("cover-remove", tr("Remove"))
                            .on_click(cx.listener(|editor, _, _, cx| editor.set_cover(None, cx))),
                    )
            }
            Some(edit) => crate::keys::tab_stop(
                tray.track_focus(&self.cover_keys),
                Role::Slider,
                tr("Reposition"),
                theme,
            )
            .aria_orientation(gpui::accesskit::Orientation::Vertical)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
            .aria_numeric_value(f64::from((edit.focus * 100.).round()))
            // Not on its Cancel or Save, which take their own `Enter`.
            .on_key_down(cx.listener(|e, event: &gpui::KeyDownEvent, w, cx| {
                if !e.cover_keys.is_focused(w) || event.keystroke.modifiers.modified() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => e.nudge_cover(false, cx),
                    "down" => e.nudge_cover(true, cx),
                    "enter" => e.save_cover_focus(w, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|e, _: &super::LeaveDraw, w, cx| e.cancel_cover_focus(w, cx)))
            .p(px(2.))
            .rounded(px(crate::ui::R3))
            .bg(theme.raised)
            .shadow(theme.shadow(2))
            .child(
                div()
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(tr("Drag the image up or down")),
            )
            .child(button("cover-cancel", tr("Cancel")).on_click(
                cx.listener(|editor, _, window, cx| editor.cancel_cover_focus(window, cx)),
            ))
            .child(
                button("cover-save", tr("Save")).on_click(
                    cx.listener(|editor, _, window, cx| editor.save_cover_focus(window, cx)),
                ),
            ),
        };
        Some(
            div()
                .id("note-cover")
                .group("note-cover")
                .absolute()
                .left_0()
                .right_0()
                .top(top + start)
                .h(height)
                .block_mouse_except_scroll()
                .cursor(match editing {
                    Some(_) => CursorStyle::ResizeUpDown,
                    None => CursorStyle::Arrow,
                })
                .child(
                    canvas(
                        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                        move |bounds, hitbox: Hitbox, window, cx| {
                            let image = window.use_asset::<CoverLoader>(&path, cx).flatten();
                            let play = paint_cover(bounds, image, focus, paint, &tones, window);
                            if editing.is_some() {
                                drag_handlers(editor.clone(), hitbox, play, window);
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .child(probe("note-cover", 0))
                .child(tray)
                .into_any_element(),
        )
    }
}

/// The page's bar where it lies on a cover: its height and how far its
/// controls reach in from the cover's left and right edges, in screen
/// pixels.
#[derive(Clone, Copy)]
struct BarOver {
    height: f32,
    left: f32,
    right: f32,
}

/// What a cover paints besides its picture: the ground while the picture
/// loads, the tone to take with no picture, the shade or scrim under the
/// bar that lies on it, and the fade into the sheet at its foot, a colour
/// and how far up it reaches in screen pixels.
#[derive(Clone, Copy)]
struct CoverPaint {
    ground: gpui::Hsla,
    bare: CoverTone,
    bar: Option<BarOver>,
    shade: gpui::Hsla,
    scrim: gpui::Hsla,
    fade: Option<(gpui::Hsla, f32)>,
}

/// Paints the image to cover `bounds`, cropped at the sides when wider and
/// with `focus` of the way down its height in view when taller, then under
/// the bar a shade or scrim for each of its ends, as light or dark as the
/// picture behind it, and the fade into the sheet at the foot. The banner's
/// ground shows while it loads or when its file is gone. The tone measured
/// goes in `tones`, and the window draws again when it changed, so the
/// bar's controls follow it. Returns how far the image can move up and down
/// under the banner.
fn paint_cover(
    bounds: Bounds<Pixels>,
    image: Option<Arc<RenderImage>>,
    focus: f32,
    paint: CoverPaint,
    tones: &ToneCache,
    window: &mut Window,
) -> Pixels {
    window.paint_quad(fill(bounds, paint.ground));
    let (play, shown) = match &image {
        Some(image) => paint_picture(bounds, image.clone(), focus, window),
        None => (px(0.), None),
    };
    if let Some(bar) = paint.bar {
        let tone = match (&image, shown) {
            (Some(image), Some(shown)) => {
                let key = tone_key(image, shown, bounds, bar);
                match tones.get() {
                    Some((was, tone)) if was == key => tone,
                    _ => {
                        let tone = measure_tone(image, shown, bounds, bar);
                        remember_tone(tones, key, tone, window);
                        tone
                    }
                }
            }
            _ => {
                remember_tone(tones, 0, paint.bare, window);
                paint.bare
            }
        };
        paint_shades(bounds, bar, tone, paint, window);
    }
    if let Some((sheet, reach)) = paint.fade {
        let reach = px(reach).min(bounds.size.height);
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left(), bounds.bottom() - reach),
                size(bounds.size.width, reach),
            ),
            gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(sheet.opacity(0.), 0.),
                gpui::linear_color_stop(sheet, 1.),
            ),
        ));
    }
    play
}

/// Keeps `tone` for `key`, drawing the window again when the bar's
/// controls should change with it.
fn remember_tone(tones: &ToneCache, key: u64, tone: CoverTone, window: &mut Window) {
    let was = tones.replace(Some((key, tone)));
    if was.is_none_or(|(_, was)| was != tone) {
        // A refresh asked for while the window paints is dropped, so the
        // next frame asks.
        window.on_next_frame(|window, _| window.refresh());
    }
}

/// What a measured tone depends on: the picture, where it is painted, and
/// the bar's ends.
fn tone_key(
    image: &Arc<RenderImage>,
    shown: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    bar: BarOver,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (Arc::as_ptr(image) as usize).hash(&mut hash);
    for value in [
        f32::from(shown.origin.x - bounds.origin.x),
        f32::from(shown.origin.y - bounds.origin.y),
        f32::from(shown.size.width),
        f32::from(shown.size.height),
        f32::from(bounds.size.width),
        bar.height,
        bar.left,
        bar.right,
    ] {
        (value.round() as i32).hash(&mut hash);
    }
    hash.finish().max(1)
}

/// How light the picture is behind each end of the bar: the bar's height
/// down from the cover's top, out to how far its controls reach.
fn measure_tone(
    image: &RenderImage,
    shown: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    bar: BarOver,
) -> CoverTone {
    let height = px(bar.height).min(bounds.size.height);
    let part = |left: Pixels, width: Pixels| {
        let count = (f32::from(width) / TONE_CELL).ceil().max(1.) as usize;
        let cell = width.max(px(1.)) / count as f32;
        let cells: Vec<f32> = (0..count)
            .filter_map(|ix| {
                let at = point(left + cell * ix as f32, bounds.top());
                mean_luminance(image, shown, Bounds::new(at, size(cell, height)))
            })
            .collect();
        light_part(&cells)
    };
    let left = px(bar.left).min(bounds.size.width);
    let right = px(bar.right).min(bounds.size.width);
    CoverTone {
        left: part(bounds.left(), left),
        right: part(bounds.right() - right, right),
    }
}

/// Whether a part of the picture whose cells have these mean luminances
/// is light enough for dark controls: light on the whole, and nowhere dark.
fn light_part(cells: &[f32]) -> bool {
    if cells.is_empty() {
        return false;
    }
    let mean = cells.iter().sum::<f32>() / cells.len() as f32;
    let least = cells.iter().copied().fold(f32::INFINITY, f32::min);
    mean >= LIGHT_PICTURE && least >= LIGHT_LEAST
}

/// The mean relative luminance of the picture painted at `shown` over
/// `area`, from a grid of samples across it. `None` where `area` misses it.
fn mean_luminance(image: &RenderImage, shown: Bounds<Pixels>, area: Bounds<Pixels>) -> Option<f32> {
    const ACROSS: usize = 6;
    const DOWN: usize = 8;
    let bytes = image.as_bytes(0)?;
    let own = image.size(0);
    let (width, height) = (own.width.0.max(0) as usize, own.height.0.max(0) as usize);
    if width == 0
        || height == 0
        || bytes.len() < width * height * 4
        || shown.size.width <= px(0.)
        || shown.size.height <= px(0.)
    {
        return None;
    }
    let mut sum = 0.;
    let mut count = 0usize;
    for row in 0..DOWN {
        let y = area.top() + area.size.height * ((row as f32 + 0.5) / DOWN as f32);
        let v = (y - shown.top()) / shown.size.height;
        if !(0. ..1.).contains(&v) {
            continue;
        }
        let iy = ((v * height as f32) as usize).min(height - 1);
        for column in 0..ACROSS {
            let x = area.left() + area.size.width * ((column as f32 + 0.5) / ACROSS as f32);
            let u = (x - shown.left()) / shown.size.width;
            if !(0. ..1.).contains(&u) {
                continue;
            }
            let ix = ((u * width as f32) as usize).min(width - 1);
            let at = (iy * width + ix) * 4;
            // Frames hold their pixels blue first.
            let [b, g, r] = [bytes[at], bytes[at + 1], bytes[at + 2]].map(linear);
            sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
            count += 1;
        }
    }
    (count > 0).then(|| sum / count as f32)
}

/// An sRGB channel as linear light, 0 to 1.
fn linear(channel: u8) -> f32 {
    let c = f32::from(channel) / 255.;
    match c <= 0.04045 {
        true => c / 12.92,
        false => ((c + 0.055) / 1.055).powf(2.4),
    }
}

/// Under the bar, each end's shade or scrim across its half of the cover;
/// where the ends differ, the one gives way to the other in steps across a
/// band in the middle.
fn paint_shades(
    bounds: Bounds<Pixels>,
    bar: BarOver,
    tone: CoverTone,
    paint: CoverPaint,
    window: &mut Window,
) {
    let (left, right) = (f32::from(bounds.left()), f32::from(bounds.right()));
    if tone.left == tone.right {
        paint_shade(bounds, left, right, bar, tone.left, 1., paint, window);
        return;
    }
    let middle = (left + right) / 2.;
    let band = SHADE_BAND.min((right - left) / 2.);
    let (from, to) = ((middle - band / 2.).round(), (middle + band / 2.).round());
    paint_shade(bounds, left, from, bar, tone.left, 1., paint, window);
    paint_shade(bounds, to, right, bar, tone.right, 1., paint, window);
    let step = (to - from) / SHADE_STEPS as f32;
    for ix in 0..SHADE_STEPS {
        let (x0, x1) = (
            (from + step * ix as f32).round(),
            (from + step * (ix + 1) as f32).round(),
        );
        let t = (ix as f32 + 0.5) / SHADE_STEPS as f32;
        paint_shade(bounds, x0, x1, bar, tone.left, 1. - t, paint, window);
        paint_shade(bounds, x0, x1, bar, tone.right, t, paint, window);
    }
}

/// One end's shade between `x0` and `x1` at `strength`: behind a dark
/// picture, black held through the bar and fading out under it; behind a
/// light one, a light scrim fading out from the cover's top.
#[allow(clippy::too_many_arguments)]
fn paint_shade(
    bounds: Bounds<Pixels>,
    x0: f32,
    x1: f32,
    bar: BarOver,
    light: bool,
    strength: f32,
    paint: CoverPaint,
    window: &mut Window,
) {
    if x1 <= x0 || strength <= 0. {
        return;
    }
    let tall = f32::from(bounds.size.height);
    let strip = |from: f32, to: f32| {
        let (from, to) = (from.min(tall), to.min(tall));
        Bounds::new(
            point(px(x0), bounds.top() + px(from)),
            size(px(x1 - x0), px((to - from).max(0.))),
        )
    };
    let fading = |color: gpui::Hsla| {
        gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(color, 0.),
            gpui::linear_color_stop(color.opacity(0.), 1.),
        )
    };
    match light {
        true => {
            let color = paint.scrim.opacity(strength);
            window.paint_quad(fill(strip(0., SCRIM_REACH), fading(color)));
        }
        false => {
            let color = paint.shade.opacity(strength);
            window.paint_quad(fill(strip(0., bar.height), color));
            window.paint_quad(fill(
                strip(bar.height, bar.height + SHADE_TAIL),
                fading(color),
            ));
        }
    }
}

/// The picture itself, as `paint_cover` places it, and where the whole
/// picture lies, cropped by `bounds`. Returns how far it can move up and
/// down under the banner.
fn paint_picture(
    bounds: Bounds<Pixels>,
    image: Arc<RenderImage>,
    focus: f32,
    window: &mut Window,
) -> (Pixels, Option<Bounds<Pixels>>) {
    let own = image.size(0);
    let (width, height) = (own.width.0 as f32, own.height.0 as f32);
    if width < 1. || height < 1. {
        return (px(0.), None);
    }
    let scale = (f32::from(bounds.size.width) / width).max(f32::from(bounds.size.height) / height);
    let shown = size(px(width * scale), px(height * scale));
    let play = (shown.height - bounds.size.height).max(px(0.));
    let at = point(
        bounds.left() + (bounds.size.width - shown.width) / 2.,
        bounds.top() - play * focus.clamp(0., 1.),
    );
    let _ = window.paint_image(
        bounds,
        Bounds::new(at, shown),
        Corners::default(),
        image,
        0,
        false,
    );
    (play, Some(Bounds::new(at, shown)))
}

/// While Reposition runs, a press on the banner holds the image and a drag
/// moves it, `play` being how far it can go.
fn drag_handlers(
    editor: gpui::WeakEntity<DocumentEditor>,
    hitbox: Hitbox,
    play: Pixels,
    window: &mut Window,
) {
    let held = editor.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if !phase.bubble() || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
            return;
        }
        cx.stop_propagation();
        let y = event.position.y;
        let _ = held.update(cx, |editor, cx| {
            if let Some(edit) = editor.cover_edit.as_mut() {
                edit.grab = Some((y, edit.focus));
                cx.notify();
            }
        });
    });
    let moved = editor.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if !phase.bubble() {
            return;
        }
        let y = event.position.y;
        let _ = moved.update(cx, |editor, cx| {
            let Some(edit) = editor.cover_edit.as_mut() else {
                return;
            };
            let Some((from, was)) = edit.grab else {
                return;
            };
            if play > px(0.5) {
                // Dragging down shows more of the image's top.
                edit.focus = (was - (y - from) / play).clamp(0., 1.);
                cx.notify();
            }
        });
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if !phase.bubble() || event.button != MouseButton::Left {
            return;
        }
        let _ = editor.update(cx, |editor, cx| {
            if let Some(edit) = editor.cover_edit.as_mut()
                && edit.grab.take().is_some()
            {
                cx.notify();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_light_only_when_light_on_the_whole_and_nowhere_dark() {
        assert!(light_part(&[1., 1., 1.]));
        assert!(light_part(&[0.6, 0.7]));
        // Mostly light, but a control sits on a dark patch.
        assert!(!light_part(&[0.9, 0.9, 0.9, 0.1]));
        // Mid grey: white over the shade reads better.
        assert!(!light_part(&[0.45, 0.45]));
        assert!(!light_part(&[0., 0.]));
        assert!(!light_part(&[]));
    }

    #[test]
    fn channels_turn_to_linear_light() {
        assert_eq!(linear(0), 0.);
        assert!((linear(255) - 1.).abs() < 1e-6);
        // sRGB mid grey is about a fifth of white's light.
        assert!((linear(128) - 0.2159).abs() < 1e-3);
    }
}
