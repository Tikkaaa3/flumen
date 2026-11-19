use std::io::Cursor;

use ::image::ImageFormat as FileFormat;
use focus_model::{BlockId, BlockKind, Edit, Image, ImageWidth};
use gpui::{
    App, ClipboardItem, Context, CursorStyle, ImageFormat, MouseButton, MouseMoveEvent, Pixels,
    Window, px,
};

use super::DocumentEditor;
use super::image::upright;
use super::surface::{Frame, PagePoint, Spot, ViewMap};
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

impl DocumentEditor {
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
                let blocks = doc
                    .box_blocks(*id)
                    .filter(|_| picked.strokes().is_empty())?;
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
    pub(super) fn resize_by(&mut self, by: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.draw.is_some() && self.resize_drawn(by, window, cx) {
            return;
        }
        if self.canvas.is_some() {
            self.resize_pick(by, window, cx);
            return;
        }
        let frame = self.fresh_frame(window, cx);
        let Some(shown) = self
            .picked_spot(&frame)
            .and_then(|at| Some((frame.id(at.block), frame.picked_image(at)?.width())))
        else {
            return;
        };
        let (block, start) = shown;
        self.resizing = Some(ImageResize {
            block,
            from: 0.,
            start,
            width: self.image_width(block, start + px(by), cx),
        });
        self.release_image_handle(window, cx);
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
        (self.resizing.is_some() || (self.draw.is_none() && over().is_some()))
            .then_some(CursorStyle::ResizeUpLeftDownRight)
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
    /// puts that on the clipboard. GPUI's Windows clipboard writes any other
    /// format as PNG too, decoding and encoding it on the main thread, so
    /// it gets PNG only. A replay leaves the clipboard alone, since it may
    /// run while someone uses the PC, and only reports the copy.
    pub(super) fn copy_image(&self, image: Image, cx: &mut Context<Self>) {
        let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            return;
        };
        let write = !replay::probing(cx);
        let reading = cx
            .background_executor()
            .spawn(async move { as_png(std::fs::read(store.path(image.hash)).ok()?) });
        cx.spawn(async move |_, cx| {
            let Some(png) = reading.await else {
                return;
            };
            cx.update(|cx| {
                PageReport::copied_image(
                    cx,
                    ImageCopiedLine {
                        hash: image.hash.to_hex()[..8].to_owned(),
                        format: ImageFormat::Png.extension(),
                        bytes: png.len(),
                    },
                );
                if write {
                    let file = gpui::Image::from_bytes(ImageFormat::Png, png);
                    cx.write_to_clipboard(ClipboardItem::new_image(&file));
                }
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
