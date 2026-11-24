//! An image on the Windows clipboard in the two forms apps look for: PNG,
//! which keeps transparency, and a device-independent bitmap (CF_DIB),
//! which Paint, Office and most other apps paste. GPUI's own clipboard
//! writes PNG only, which many apps don't read.

use std::ffi::c_void;
use std::time::Duration;

const CF_DIB: u32 = 8;
const GMEM_MOVEABLE: u32 = 0x0002;
/// Tries to open the clipboard while another app holds it.
const OPEN_TRIES: u32 = 10;

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, data: *mut c_void) -> *mut c_void;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalLock(memory: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(memory: *mut c_void) -> i32;
    fn GlobalFree(memory: *mut c_void) -> *mut c_void;
}

/// Puts `png` on the clipboard as PNG and as a bitmap, in place of what
/// was there. False when it isn't an image or the clipboard stays busy.
pub fn copy_png(png: &[u8]) -> bool {
    let Some(dib) = dib_of(png) else {
        return false;
    };
    let name: Vec<u16> = "PNG\0".encode_utf16().collect();
    // SAFETY: a NUL-ended UTF-16 name.
    let png_format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if !open() {
        return false;
    }
    // SAFETY: the clipboard is open on this thread until CloseClipboard.
    let done = unsafe {
        let emptied = EmptyClipboard() != 0;
        let png_set = png_format != 0 && set(png_format, png);
        let dib_set = set(CF_DIB, &dib);
        emptied && (png_set || dib_set)
    };
    // SAFETY: opened above.
    unsafe { CloseClipboard() };
    done
}

fn open() -> bool {
    for _ in 0..OPEN_TRIES {
        // SAFETY: no owner window; the clipboard is closed again by the caller.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Hands a copy of `bytes` to the clipboard under `format`.
///
/// # Safety
/// The clipboard is open on this thread.
unsafe fn set(format: u32, bytes: &[u8]) -> bool {
    // SAFETY: a moveable block the size of `bytes`, filled while locked;
    // the clipboard owns it once SetClipboardData succeeds, else it is
    // freed here.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if memory.is_null() {
            return false;
        }
        let at = GlobalLock(memory);
        if at.is_null() {
            GlobalFree(memory);
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast::<u8>(), bytes.len());
        GlobalUnlock(memory);
        if SetClipboardData(format, memory).is_null() {
            GlobalFree(memory);
            return false;
        }
        true
    }
}

/// A packed 32-bit bitmap of the image, its rows bottom-up, on white
/// where it is see-through, since apps that read a bitmap mostly ignore
/// its alpha and would show black there.
fn dib_of(png: &[u8]) -> Option<Vec<u8>> {
    let image = ::image::load_from_memory(png).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    let size = (width as usize) * (height as usize) * 4;
    let mut dib = Vec::with_capacity(40 + size);
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&i32::try_from(width).ok()?.to_le_bytes());
    dib.extend_from_slice(&i32::try_from(height).ok()?.to_le_bytes());
    // One plane, 32 bits a pixel, no compression.
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&u32::try_from(size).ok()?.to_le_bytes());
    // Resolution and palette: none.
    dib.extend_from_slice(&[0; 16]);
    for row in image.rows().rev() {
        for pixel in row {
            let [r, g, b, a] = pixel.0;
            let on_white = |c: u8| {
                let (c, a) = (u32::from(c), u32::from(a));
                ((c * a + 255 * (255 - a) + 127) / 255) as u8
            };
            dib.extend_from_slice(&[on_white(b), on_white(g), on_white(r), 255]);
        }
    }
    Some(dib)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use ::image::{ImageFormat, Rgba, RgbaImage};

    use super::*;

    #[test]
    fn the_bitmap_is_bottom_up_bgr_on_white() {
        let mut image = RgbaImage::new(2, 2);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([0, 0, 0, 0]));
        image.put_pixel(0, 1, Rgba([0, 0, 255, 255]));
        image.put_pixel(1, 1, Rgba([0, 255, 0, 255]));
        let mut png = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let dib = dib_of(&png).unwrap();
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(&dib[4..12], &[2, 0, 0, 0, 2, 0, 0, 0]);
        // The bottom row first: blue, then green.
        assert_eq!(&dib[40..48], &[255, 0, 0, 255, 0, 255, 0, 255]);
        // Then the top: red, then see-through as white.
        assert_eq!(&dib[48..56], &[0, 0, 255, 255, 255, 255, 255, 255]);
        assert_eq!(dib_of(b"not an image"), None);
    }
}
