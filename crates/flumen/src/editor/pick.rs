use std::io::Cursor;

use ::image::ImageFormat as FileFormat;
use flumen_model::{BlockId, BlockKind, Edit, Image, ImageWidth, Point as Caret};
use gpui::{
    App, Context, CursorStyle, ImageFormat, MouseButton, MouseMoveEvent, Pixels, Point, Window, px,
};

use super::DocumentEditor;
use super::image::upright;
use super::layout::Affinity;
use super::picks;
use super::surface::{Frame, PagePoint, PageRect, Spot, ViewMap};
use crate::images::Images;
use crate::replay;
use crate::report::{ImageCopiedLine, ImagePickLine, PageReport};

/// A picked Pages image's corner being dragged. `start` is the width it
/// showed when the press at page x `from` took the handle, and `width` the
/// width it shows now, which the release stores.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ImageResize {
    pub block: BlockId,
    from: f32,
    start: Pixels,
    pub width: Pixels,
}

/// How far the pointer goes from a press on a Pages image before the press
/// becomes a move of it, in window pixels.
const IMAGE_MOVE_AFTER: f32 = 4.;

/// A Pages image pressed on, which a drag moves to another place in the
/// flow. `to` is where it lands, by the block it goes before or `None` for
/// the end, with the line that shows it, once the drag has begun.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ImageMove {
    pub block: BlockId,
    from: Point<Pixels>,
    pub to: Option<(Option<BlockId>, PageRect)>,
}

impl DocumentEditor {
    /// A press on a Pages image's picture picks it and may start moving it.
    /// True when it did.
    pub(super) fn press_image(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ix) = frame.image_at(at) else {
            return false;
        };
        let block = frame.id(ix);
        self.move_head(Caret { block, offset: 0 }, false, Affinity::Downstream, cx);
        self.image_move = Some(ImageMove {
            block,
            from: position,
            to: None,
        });
        cx.notify();
        true
    }

    /// While a pressed image is dragged, the drop line follows the pointer
    /// from block gap to block gap.
    pub(super) fn drag_image(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(moving) = self.image_move else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.image_move = None;
            cx.notify();
            return true;
        }
        let gone = event.position - moving.from;
        let far = f32::from(gone.x).hypot(f32::from(gone.y)) > IMAGE_MOVE_AFTER;
        if moving.to.is_none() && !far {
            return true;
        }
        let Some(frame) = self.frame.clone() else {
            return true;
        };
        let at = self.view.to_page(event.position);
        let Some((before, line)) = frame.image_drop(at) else {
            return true;
        };
        let to = Some((before.map(|ix| frame.id(ix)), line));
        if to != moving.to {
            PageReport::image_drop(cx, before.unwrap_or(frame.len()));
        }
        self.image_move = Some(ImageMove { to, ..moving });
        cx.notify();
        true
    }

    /// The release of a moved image puts it where the line was, as one
    /// undo step. A release where it already was changes nothing.
    pub(super) fn release_image(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(moving) = self.image_move.take() else {
            return false;
        };
        cx.notify();
        if let Some((before, _)) = moving.to {
            self.begin_input();
            let edit = Edit::MoveImage {
                block: moving.block,
                before,
            };
            self.apply(|_, _| Some(edit), window, cx);
        }
        true
    }

    /// The line that shows where the image being moved lands.
    pub(super) fn image_drop_line(&self) -> Option<PageRect> {
        self.image_move?.to.map(|(_, line)| line)
    }

    /// `Alt+Up` and `Alt+Down` move a picked Pages image one block up or
    /// down, as a drag of it does. True when an image was picked.
    pub(super) fn move_image_by(
        &mut self,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let frame = self.fresh_frame(window, cx);
        let Some(at) = self.picked_spot(&frame) else {
            return false;
        };
        let ix = at.block;
        let before = match down {
            true if ix + 1 >= frame.len() => return true,
            true => (ix + 2 < frame.len()).then(|| frame.id(ix + 2)),
            false if ix == 0 => return true,
            false => Some(frame.id(ix - 1)),
        };
        self.begin_input();
        let edit = Edit::MoveImage {
            block: frame.id(ix),
            before,
        };
        self.apply(|_, _| Some(edit), window, cx);
        true
    }

    fn picked_spot(&self, frame: &Frame) -> Option<Spot> {
        let selection = self
            .selection
            .filter(|selection| self.canvas.is_none() && selection.is_caret())?;
        let at = Spot {
            block: frame.index_of(selection.head.block)?,
            offset: selection.head.offset,
        };
        frame.picked_image(at).map(|_| at)
    }

    /// The image a Pages pick, or a canvas pick of exactly one image box
    /// and nothing else, holds.
    pub(super) fn picked_image(&self, cx: &App) -> Option<Image> {
        let doc = self.document(cx);
        let block = match &self.canvas {
            Some(canvas) => {
                let picked = canvas.pointer.picked()?;
                let [id] = picked.boxes().iter().collect::<Vec<_>>()[..] else {
                    return None;
                };
                let blocks = doc.box_blocks(*id).filter(|_| picked.only_boxes())?;
                (blocks.len() == 1).then(|| doc.get(blocks.start))??
            }
            None => {
                let selection = self.selection.filter(|selection| selection.is_caret())?;
                doc.block(selection.head.block)?
            }
        };
        match block.kind() {
            BlockKind::Image { image, .. } => Some(image),
            _ => None,
        }
    }

    pub(super) fn press_image_handle(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(picked) = self.picked_spot(frame) else {
            return false;
        };
        let Some(shown) = frame.picked_image(picked) else {
            return false;
        };
        if !frame.image_handle_at(at, picked, &self.view) {
            return false;
        }
        self.resizing = Some(ImageResize {
            block: frame.id(picked.block),
            from: at.coords()[0],
            start: shown.width(),
            width: shown.width(),
        });
        cx.notify();
        true
    }

    /// While a corner is dragged, the width follows the pointer's x and the
    /// height follows the aspect.
    pub(super) fn drag_image_handle(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(resize) = self.resizing else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            cx.notify();
            return true;
        }
        let x = self.view.to_page(event.position).coords()[0];
        let width = self.image_width(resize.block, resize.start + px(x - resize.from), cx);
        self.resizing = Some(ImageResize { width, ..resize });
        cx.notify();
        true
    }

    pub(super) fn release_image_handle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(resize) = self.resizing.take() else {
            return false;
        };
        cx.notify();
        if resize.width != resize.start {
            self.begin_input();
            let edit = Edit::ResizeImage {
                block: resize.block,
                width: f32::from(resize.width),
            };
            self.apply(|_, _| Some(edit), window, cx);
        }
        true
    }

    /// `Alt+Left` and `Alt+Right`: resizes a canvas's lone picked box, or a
    /// picked Pages image, by `by`, committed as a drag of its handle is.
    /// False when neither is picked, so the key goes on.
    pub(super) fn resize_by(
        &mut self,
        by: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.draw.is_some() && self.resize_drawn(by, window, cx) {
            return true;
        }
        if self.canvas.is_some() {
            return self.resize_pick(by, window, cx);
        }
        let frame = self.fresh_frame(window, cx);
        let Some(shown) = self
            .picked_spot(&frame)
            .and_then(|at| Some((frame.id(at.block), frame.picked_image(at)?.width())))
        else {
            return false;
        };
        let (block, start) = shown;
        self.resizing = Some(ImageResize {
            block,
            from: 0.,
            start,
            width: self.image_width(block, start + px(by), cx),
        });
        self.release_image_handle(window, cx)
    }

    /// `width` in whole units, kept within the column and, by the aspect,
    /// within the sheet's text height, so the stored width is the one shown.
    fn image_width(&self, block: BlockId, width: Pixels, cx: &App) -> Pixels {
        let Some(BlockKind::Image { image, .. }) = self.document(cx).block(block).map(|b| b.kind())
        else {
            return width;
        };
        let room = self.surface.room();
        let mut most = f32::from(room.width);
        if let Some(height) = room.height {
            most = most.min(f32::from(height) / image.size.aspect());
        }
        let least = f32::from(ImageWidth::MIN);
        px(f32::from(width)
            .round()
            .clamp(least, most.floor().max(least)))
    }

    pub(super) fn image_cursor(
        &self,
        frame: &Frame,
        view: &ViewMap,
        window: &Window,
    ) -> Option<CursorStyle> {
        let over = || {
            let picked = self.picked_spot(frame)?;
            frame
                .image_handle_at(view.to_page(window.mouse_position()), picked, view)
                .then_some(())
        };
        if self.resizing.is_some() || (self.draw.is_none() && over().is_some()) {
            return Some(CursorStyle::ResizeUpLeftDownRight);
        }
        if self.image_move.is_some_and(|moving| moving.to.is_some()) {
            return Some(CursorStyle::ClosedHand);
        }
        let on_image = self.draw.is_none()
            && self.canvas.is_none()
            && frame
                .image_at(view.to_page(window.mouse_position()))
                .is_some();
        on_image.then_some(CursorStyle::OpenHand)
    }

    pub(super) fn observe_pick(&self, frame: &Frame, cx: &mut Context<Self>) {
        if !cx.has_global::<PageReport>() || frame.page_starts().is_none() {
            return;
        }
        let pick = self.picked_spot(frame).and_then(|at| {
            let rect = frame.picked_image(at)?;
            Some(ImagePickLine {
                block: at.block,
                size: [rect.width(), rect.height()].map(f32::from),
                resizing: self.resizing.is_some(),
            })
        });
        PageReport::observe_pick(cx, pick);
    }

    /// Reads the image's file and makes it PNG off the main thread, then
    /// puts it on the clipboard as PNG and as a bitmap, since GPUI's own
    /// clipboard writes PNG only, which Paint and many apps can't paste.
    /// A replay leaves the clipboard alone, since it may run while someone
    /// uses the PC, and only reports the copy.
    /// `boxed` is the turn `copy_box_picture` took, when the picture is a
    /// canvas box's.
    pub(super) fn copy_image(&self, image: Image, boxed: Option<u64>, cx: &mut Context<Self>) {
        let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            return;
        };
        let write = !replay::probing(cx);
        let reading = cx.background_executor().spawn(async move {
            let png = as_png(std::fs::read(store.path(image.hash)).ok()?)?;
            // Something copied since then keeps the clipboard.
            if write && boxed.is_none_or(picks::still_last) {
                crate::platform::copy_png(&png, boxed.is_some());
            }
            Some(png)
        });
        cx.spawn(async move |_, cx| {
            let Some(png) = reading.await else {
                return;
            };
            cx.update(|cx| {
                replay::hold_picture(&png, boxed.is_some(), cx);
                PageReport::copied_image(
                    cx,
                    ImageCopiedLine {
                        hash: image.hash.to_hex()[..8].to_owned(),
                        format: ImageFormat::Png.extension(),
                        bytes: png.len(),
                    },
                );
            });
        })
        .detach();
    }
}

fn as_png(bytes: Vec<u8>) -> Option<Vec<u8>> {
    if ::image::guess_format(&bytes).ok()? == FileFormat::Png {
        return Some(bytes);
    }
    let mut png = Vec::new();
    upright(&bytes)
        .ok()?
        .write_to(&mut Cursor::new(&mut png), FileFormat::Png)
        .ok()?;
    Some(png)
}

#[cfg(test)]
mod tests {
    use ::image::{DynamicImage, RgbImage};

    use super::*;

    fn encoded(format: FileFormat) -> Vec<u8> {
        let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(6, 4, [200, 40, 10].into()));
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }

    #[test]
    fn a_copy_hands_the_clipboard_png_whatever_the_file() {
        let png = encoded(FileFormat::Png);
        assert_eq!(as_png(png.clone()), Some(png), "a PNG goes as it is");
        for format in [FileFormat::Jpeg, FileFormat::Gif, FileFormat::Bmp] {
            let copied = as_png(encoded(format)).expect("it converts");
            assert_eq!(
                ::image::guess_format(&copied).ok(),
                Some(FileFormat::Png),
                "{format:?}"
            );
            let image = ::image::load_from_memory(&copied).unwrap();
            assert_eq!((image.width(), image.height()), (6, 4), "{format:?}");
        }
        assert_eq!(as_png(b"not an image".to_vec()), None);
    }
}
