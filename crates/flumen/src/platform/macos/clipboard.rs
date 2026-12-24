//! Pictures on the clipboard, which a Mac calls the pasteboard. PNG is
//! enough there: the system hands it to an app that asks for TIFF as TIFF.
//! It doesn't do the opposite, so a picture that comes only as TIFF, such as
//! one copied in Safari or Preview, is made PNG here.

use block2::RcBlock;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypePNG};
use objc2_foundation::{NSData, NSDictionary, NSOperationQueue, NSString, ns_string};

/// Whether the names of copied files are on the clipboard as text beside the
/// files, as Finder puts them there.
pub const FILES_COME_WITH_NAMES: bool = true;

/// Flumen's own type, beside the picture of a canvas box copied whole.
fn box_picture() -> &'static NSString {
    ns_string!("flumen.box-picture")
}

/// Whether the clipboard holds a picture `copy_png` put there as a box's,
/// with nothing copied since, here or in another app.
pub fn holds_box_picture() -> bool {
    marked(&NSPasteboard::generalPasteboard())
}

/// Puts `png` on the clipboard in place of what was there, marked for
/// `holds_box_picture` when it is a canvas box's. That waits for the main
/// thread, where AppKit reads the clipboard too.
pub fn copy_png(png: &[u8], boxed: bool) -> bool {
    let png = NSData::with_bytes(png);
    let put_later = RcBlock::new(move || {
        put(&NSPasteboard::generalPasteboard(), &png, boxed);
    });
    // SAFETY: the block holds only data nothing changes, so another thread
    // may run it and let it go.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&put_later) };
    true
}

/// The picture in `tiff` as PNG, which the store keeps, or `None` when it
/// isn't one. A TIFF can hold one picture in several sizes, as for screens
/// of different sharpness. The largest is the picture.
pub fn png_from_tiff(tiff: &[u8]) -> Option<Vec<u8>> {
    let pictures = NSBitmapImageRep::imageRepsWithData(&NSData::with_bytes(tiff));
    let largest = pictures
        .iter()
        .filter_map(|picture| picture.downcast::<NSBitmapImageRep>().ok())
        .max_by_key(|picture| picture.pixelsWide() * picture.pixelsHigh())?;
    // SAFETY: with no properties there is none of a wrong type.
    let png = unsafe {
        largest.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    };
    png.map(|png| png.to_vec())
}

fn marked(board: &NSPasteboard) -> bool {
    board
        .types()
        .is_some_and(|types| types.containsObject(box_picture()))
}

fn put(board: &NSPasteboard, png: &NSData, boxed: bool) {
    board.clearContents();
    // SAFETY: a constant of the system.
    let kind = unsafe { NSPasteboardTypePNG };
    board.setData_forType(Some(png), kind);
    if boxed {
        board.setData_forType(Some(&NSData::with_bytes(&[1])), box_picture());
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use ::image::{ImageFormat, Rgba, RgbaImage};
    use objc2::rc::Retained;
    use objc2_app_kit::NSPasteboardTypeTIFF;
    use objc2_foundation::NSArray;

    use super::*;

    fn picture(width: u32, height: u32) -> (RgbaImage, Vec<u8>) {
        let mut image = RgbaImage::from_pixel(width, height, Rgba([200, 30, 30, 255]));
        image.put_pixel(0, 0, Rgba([0, 0, 0, 0]));
        let mut png = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        (image, png)
    }

    /// On a clipboard of the test's own, never the person's.
    #[test]
    fn a_copied_picture_reaches_apps_as_png_and_as_tiff() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        let (image, png) = picture(6, 4);
        put(&board, &NSData::with_bytes(&png), true);
        assert!(marked(&board));
        // SAFETY: constants of the system.
        let (as_png, as_tiff) = unsafe { (NSPasteboardTypePNG, NSPasteboardTypeTIFF) };
        assert_eq!(board.dataForType(as_png).unwrap().to_vec(), png);

        // What an app that knows only TIFF gets comes back as it was, the
        // see-through pixel too.
        let tiff = board.dataForType(as_tiff).unwrap().to_vec();
        let back = ::image::load_from_memory(&png_from_tiff(&tiff).unwrap()).unwrap();
        assert_eq!(back.into_rgba8(), image);

        put(&board, &NSData::with_bytes(&png), false);
        assert!(!marked(&board), "a new copy isn't the box's any more");
        // SAFETY: it takes nothing and gives nothing back. The system keeps a
        // named clipboard until then.
        let _: () = unsafe { objc2::msg_send![&*board, releaseGlobally] };
        assert_eq!(png_from_tiff(b"not a picture"), None);
    }

    #[test]
    fn a_picture_in_two_sizes_comes_as_the_large_one() {
        let of = |size| {
            let data = NSData::with_bytes(&picture(size, size).1);
            NSBitmapImageRep::imageRepWithData(&data).unwrap()
        };
        let both = NSArray::from_retained_slice(&[
            Retained::into_super(of(8)),
            Retained::into_super(of(16)),
        ]);
        let tiff = NSBitmapImageRep::TIFFRepresentationOfImageRepsInArray(&both).unwrap();
        let png = png_from_tiff(&tiff.to_vec()).unwrap();
        assert_eq!(::image::load_from_memory(&png).unwrap().width(), 16);
    }
}
