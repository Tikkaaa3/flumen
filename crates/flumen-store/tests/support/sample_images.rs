//! Deterministic sample image files for `seed --images` and
//! `seed --image-files`. The same `(spec, seed)` always gives the same bytes,
//! and a different seed gives different pixels, so every file has a hash of
//! its own.

use std::io::Cursor;

use image::codecs::gif::{GifEncoder, Repeat};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{
    Delay, DynamicImage, ExtendedColorType, Frame, ImageEncoder, ImageFormat, Rgb, RgbImage, Rgba,
    RgbaImage,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Content {
    /// Smooth colour, shapes, and no noise: what a screenshot compresses to.
    Graphic,
    /// Gradients under per-pixel noise, which costs a JPEG decode as a photo
    /// does.
    Photo,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spec {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub content: Content,
}

/// The cycle `seed --images` walks: image `k` takes entry `k % 7`.
pub const CYCLE: [Spec; 7] = [
    Spec::new(ImageFormat::Png, 640, 480, Content::Graphic),
    Spec::new(ImageFormat::Png, 1920, 1080, Content::Graphic),
    Spec::new(ImageFormat::Png, 300, 1200, Content::Graphic),
    Spec::new(ImageFormat::Jpeg, 4000, 3000, Content::Photo),
    Spec::new(ImageFormat::Jpeg, 1280, 720, Content::Photo),
    Spec::new(ImageFormat::Gif, 320, 240, Content::Graphic),
    Spec::new(ImageFormat::WebP, 800, 600, Content::Graphic),
];

impl Spec {
    pub const fn new(format: ImageFormat, width: u32, height: u32, content: Content) -> Spec {
        Spec {
            format,
            width,
            height,
            content,
        }
    }
}

fn mix(a: u32, b: u32, c: u32) -> u32 {
    let mut v =
        a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA6B) ^ c.wrapping_mul(0xC2B2_AE35);
    v ^= v >> 15;
    v = v.wrapping_mul(0x2C1B_3C6D);
    v ^= v >> 12;
    v = v.wrapping_mul(0x297A_2D39);
    v ^ (v >> 15)
}

/// The colour of pixel (`x`, `y`) of an image made from `seed`, `phase`
/// moving a GIF's second frame.
fn pixel(spec: Spec, seed: u32, phase: u32, x: u32, y: u32) -> [u8; 3] {
    let (w, h) = (spec.width, spec.height);
    let tint = [
        mix(seed, 1, 0) as u8,
        mix(seed, 2, 0) as u8,
        mix(seed, 3, 0) as u8,
    ];
    let along = (u64::from(x) * 255 / u64::from(w)) as u32;
    let down = (u64::from(y) * 255 / u64::from(h)) as u32;
    let base = [
        (along + u32::from(tint[0])) as u8,
        (down + u32::from(tint[1])) as u8,
        ((along + down) / 2 + u32::from(tint[2])) as u8,
    ];
    match spec.content {
        Content::Photo => {
            let ring = {
                let (dx, dy) = (x.abs_diff(w / 2), y.abs_diff(h / 2));
                ((dx * dx + dy * dy) >> 16) as u8
            };
            let noise = mix(x, y, seed) & 31;
            base.map(|c| c.wrapping_sub(ring).saturating_add(noise as u8))
        }
        Content::Graphic => {
            let stripe = ((x + y + phase * 24) / 24).is_multiple_of(2);
            let panel = x > w / 4 && x < w * 3 / 4 && y > h / 4 && y < h * 3 / 4;
            let edge =
                panel && (x < w / 4 + 4 || x + 4 > w * 3 / 4 || y < h / 4 + 4 || y + 4 > h * 3 / 4);
            if edge {
                [20, 20, 30]
            } else if panel {
                [tint[2] | 0x40, tint[0] | 0x40, tint[1] | 0x40]
            } else if stripe {
                base
            } else {
                base.map(|c| c / 2 + 64)
            }
        }
    }
}

fn rgb(spec: Spec, seed: u32, phase: u32) -> RgbImage {
    RgbImage::from_fn(spec.width, spec.height, |x, y| {
        Rgb(pixel(spec, seed, phase, x, y))
    })
}

pub fn encode(spec: Spec, seed: u32) -> Vec<u8> {
    let (w, h) = (spec.width, spec.height);
    let mut out = Vec::new();
    match spec.format {
        ImageFormat::Jpeg => {
            let pixels = rgb(spec, seed, 0);
            JpegEncoder::new_with_quality(&mut out, 85)
                .write_image(pixels.as_raw(), w, h, ExtendedColorType::Rgb8)
                .expect("encode a JPEG");
        }
        ImageFormat::Png => {
            let pixels = rgb(spec, seed, 0);
            PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub)
                .write_image(pixels.as_raw(), w, h, ExtendedColorType::Rgb8)
                .expect("encode a PNG");
        }
        ImageFormat::Gif => {
            let frames = (0..2).map(|phase| {
                let pixels = RgbaImage::from_fn(w, h, |x, y| {
                    let [r, g, b] = pixel(spec, seed, phase, x, y);
                    Rgba([r, g, b, 255])
                });
                Frame::from_parts(pixels, 0, 0, Delay::from_numer_denom_ms(300, 1))
            });
            let mut encoder = GifEncoder::new_with_speed(&mut out, 30);
            encoder.set_repeat(Repeat::Infinite).expect("loop the GIF");
            encoder.encode_frames(frames).expect("encode a GIF");
        }
        format => {
            let pixels =
                DynamicImage::ImageRgba8(DynamicImage::ImageRgb8(rgb(spec, seed, 0)).to_rgba8());
            let mut cursor = Cursor::new(Vec::new());
            pixels
                .write_to(&mut cursor, format)
                .expect("encode the image");
            out = cursor.into_inner();
        }
    }
    out
}

/// `count` images of `CYCLE`, encoded on every core and returned in order.
pub fn cycle_files(count: usize) -> Vec<Vec<u8>> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let files: Mutex<Vec<Option<Vec<u8>>>> = Mutex::new(vec![None; count]);
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    if k >= count {
                        break;
                    }
                    let bytes = encode(CYCLE[k % CYCLE.len()], k as u32 + 1);
                    files.lock().unwrap()[k] = Some(bytes);
                }
            });
        }
    });
    files
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|bytes| bytes.expect("every image is encoded"))
        .collect()
}
