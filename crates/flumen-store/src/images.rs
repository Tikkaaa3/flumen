//! Image files in the data folder, each stored once under the SHA-256 of its
//! bytes, with the bytes unchanged.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use flumen_model::{Image, ImageHash, PixelSize};
use image::metadata::Orientation;
use image::{ImageDecoder, ImageFormat, ImageReader};
use sha2::{Digest, Sha256};

/// GPUI's atlas refuses a texture side over this.
pub const MAX_SIDE: u32 = 16384;
pub const MAX_PIXELS: u64 = 100_000_000;
/// `MAX_PIXELS` at 8-bit RGBA.
pub const MAX_DECODED_BYTES: u64 = MAX_PIXELS * 4;

const FORMATS: [ImageFormat; 5] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
    ImageFormat::Bmp,
];

#[derive(Debug)]
pub enum PutError {
    /// Not PNG, JPEG, GIF, WebP, or BMP, or its header holds no size.
    NotAnImage,
    /// A side over `MAX_SIDE` or more than `MAX_PIXELS` pixels.
    TooLarge,
    Io(io::Error),
}

/// `<dir>/<64 hex>`, no extension, so a path is a pure function of the hash.
pub struct ImageStore {
    dir: PathBuf,
    prepared: Mutex<bool>,
}

impl ImageStore {
    /// Touches no file. The first `put` creates `dir`.
    pub fn new(dir: PathBuf) -> ImageStore {
        ImageStore {
            dir,
            prepared: Mutex::new(false),
        }
    }

    /// Reads the size from the header, hashes the bytes, and unless the file
    /// is there writes `<hex>.<unique>.part`, syncs it, and renames it into
    /// place. Run twice it writes nothing the second time. Hashing and the
    /// write take tens of milliseconds for a photo, so never call it on the
    /// main thread.
    pub fn put(&self, bytes: &[u8]) -> Result<Image, PutError> {
        let size = read_size(Cursor::new(bytes))?;
        let hash = ImageHash::from_bytes(Sha256::digest(bytes).into());
        let image = Image { hash, size };
        self.prepare().map_err(PutError::Io)?;
        let path = self.path(hash);
        if path.exists() {
            return Ok(image);
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let part = self.dir.join(format!(
            "{}.{}-{}.part",
            hash.to_hex(),
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let written = write_synced(&part, bytes).and_then(|()| fs::rename(&part, &path));
        match written {
            Ok(()) => Ok(image),
            Err(error) => {
                let _ = fs::remove_file(&part);
                // Another put of the same bytes renamed first.
                if path.exists() {
                    Ok(image)
                } else {
                    Err(PutError::Io(error))
                }
            }
        }
    }

    pub fn path(&self, hash: ImageHash) -> PathBuf {
        self.dir.join(hash.to_hex())
    }

    pub fn read(&self, hash: ImageHash) -> io::Result<Vec<u8>> {
        fs::read(self.path(hash))
    }

    /// Sniffs the extension (`"png"`, `"jpg"`, `"gif"`, `"webp"`, or `"bmp"`)
    /// from the stored image file's first 12 bytes.
    pub fn sniff_ext(&self, hash: ImageHash) -> Option<&'static str> {
        let file = File::open(self.path(hash)).ok()?;
        let mut header = Vec::with_capacity(12);
        file.take(12).read_to_end(&mut header).ok()?;
        flumen_model::export::sniff_ext(&header)
    }

    /// Once per run, before this run writes any `.part`, so every `.part`
    /// found is a killed put's and was never referenced. One that can't be
    /// removed only takes space, so it never stops a put.
    fn prepare(&self) -> io::Result<()> {
        let mut prepared = self.prepared.lock().unwrap_or_else(|e| e.into_inner());
        if *prepared {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().ends_with(".part") {
                let _ = fs::remove_file(entry.path());
            }
        }
        *prepared = true;
        Ok(())
    }
}

fn write_synced(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Removes `<64 lowercase hex>` files in `dir` that are not in `used`.
/// Non-hash files (such as `.part`) and directories are left untouched.
pub(crate) fn clean_unused_images(dir: &Path, used: &BTreeSet<String>) -> (usize, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if ImageHash::parse(name).is_none() || used.contains(name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        if fs::remove_file(&path).is_ok() {
            count += 1;
            bytes += len;
        }
    }
    (count, bytes)
}

/// The one size rule, for `put` and for the editor's decode alike, so a
/// stored image always decodes: a side over `MAX_SIDE`, more than
/// `MAX_PIXELS` pixels, or more than `MAX_DECODED_BYTES` decoded, as a
/// 16-bit image near the pixel limit would be.
pub fn too_large<D: ImageDecoder + ?Sized>(decoder: &D) -> bool {
    let (width, height) = decoder.dimensions();
    width.max(height) > MAX_SIDE
        || u64::from(width) * u64::from(height) > MAX_PIXELS
        || decoder.total_bytes() > MAX_DECODED_BYTES
}

/// Reads a file whole only once its header shows an image `put` keeps, so
/// a dropped video or archive is refused after a few bytes.
pub fn read_image_file(path: &Path) -> Result<Vec<u8>, PutError> {
    let mut file = BufReader::new(File::open(path).map_err(PutError::Io)?);
    read_size(&mut file)?;
    let mut file = file.into_inner();
    file.seek(SeekFrom::Start(0)).map_err(PutError::Io)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(PutError::Io)?;
    Ok(bytes)
}

/// The size after the file's orientation is applied, read from the header
/// without decoding the pixels.
fn read_size<R: BufRead + Seek>(source: R) -> Result<PixelSize, PutError> {
    let mut reader = ImageReader::new(source)
        .with_guessed_format()
        .map_err(PutError::Io)?;
    if !reader
        .format()
        .is_some_and(|format| FORMATS.contains(&format))
    {
        return Err(PutError::NotAnImage);
    }
    // The default allocation limit would refuse a large header as an error
    // indistinguishable from a broken file.
    reader.no_limits();
    let mut decoder = reader.into_decoder().map_err(|_| PutError::NotAnImage)?;
    if too_large(&decoder) {
        return Err(PutError::TooLarge);
    }
    let (width, height) = decoder.dimensions();
    let (width, height) = match decoder.orientation() {
        Ok(
            Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH,
        ) => (height, width),
        _ => (width, height),
    };
    Ok(PixelSize {
        width: NonZeroU32::new(width).ok_or(PutError::NotAnImage)?,
        height: NonZeroU32::new(height).ok_or(PutError::NotAnImage)?,
    })
}

/// Re-encodes a BMP, as GPUI hands over a clipboard CF_DIB, as PNG, so the
/// store keeps a format every viewer opens.
pub fn png_from_bmp(bytes: &[u8]) -> Result<Vec<u8>, PutError> {
    if image::guess_format(bytes).ok() != Some(ImageFormat::Bmp) {
        return Err(PutError::NotAnImage);
    }
    read_size(Cursor::new(bytes))?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Bmp);
    reader.no_limits();
    let bitmap = reader.decode().map_err(|_| PutError::NotAnImage)?;
    let mut png = Cursor::new(Vec::new());
    bitmap
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|error| PutError::Io(io::Error::other(error)))?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::{DynamicImage, ExtendedColorType, ImageEncoder, RgbImage};
    use std::time::Instant;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let pixels = RgbImage::from_fn(width, height, |x, y| image::Rgb([x as u8, y as u8, 90]));
        let mut out = Cursor::new(Vec::new());
        let image = DynamicImage::ImageRgb8(pixels);
        let image = match format {
            ImageFormat::Gif | ImageFormat::WebP => DynamicImage::ImageRgba8(image.to_rgba8()),
            _ => image,
        };
        image.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn size(width: u32, height: u32) -> PixelSize {
        PixelSize {
            width: NonZeroU32::new(width).unwrap(),
            height: NonZeroU32::new(height).unwrap(),
        }
    }

    fn exif_orientation(value: u16) -> Vec<u8> {
        let mut exif = b"II*\0".to_vec();
        exif.extend(8u32.to_le_bytes());
        exif.extend(1u16.to_le_bytes());
        exif.extend(0x0112u16.to_le_bytes());
        exif.extend(3u16.to_le_bytes());
        exif.extend(1u32.to_le_bytes());
        exif.extend(u32::from(value).to_le_bytes());
        exif.extend(0u32.to_le_bytes());
        exif
    }

    fn jpeg_with_orientation(width: u32, height: u32, orientation: u16) -> Vec<u8> {
        let pixels = RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]));
        let mut out = Vec::new();
        let mut encoder = JpegEncoder::new(&mut out);
        encoder
            .set_exif_metadata(exif_orientation(orientation))
            .unwrap();
        encoder
            .write_image(pixels.as_raw(), width, height, ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    fn bmp_header(width: i32, height: i32) -> Vec<u8> {
        let mut bmp = b"BM".to_vec();
        bmp.extend(54u32.to_le_bytes());
        bmp.extend(0u32.to_le_bytes());
        bmp.extend(54u32.to_le_bytes());
        bmp.extend(40u32.to_le_bytes());
        bmp.extend(width.to_le_bytes());
        bmp.extend(height.to_le_bytes());
        bmp.extend(1u16.to_le_bytes());
        bmp.extend(24u16.to_le_bytes());
        bmp.extend([0; 24]);
        bmp
    }

    /// A PNG of only its header chunks, which is all `put` reads.
    fn png_header(width: u32, height: u32, bit_depth: u8, color_type: u8) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &byte in bytes {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            png.extend((data.len() as u32).to_be_bytes());
            let body = [&kind[..], data].concat();
            png.extend(&body);
            png.extend(crc(&body).to_be_bytes());
        }
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = [width.to_be_bytes(), height.to_be_bytes()].concat();
        ihdr.extend([bit_depth, color_type, 0, 0, 0]);
        chunk(&mut png, b"IHDR", &ihdr);
        chunk(&mut png, b"IDAT", &[]);
        chunk(&mut png, b"IEND", &[]);
        png
    }

    fn files(store_dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(store_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn images_size_is_read_from_each_format() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImageStore::new(dir.path().join("images"));
        for format in FORMATS {
            let image = store.put(&encoded(37, 21, format)).unwrap();
            assert_eq!(image.size, size(37, 21), "{format:?}");
        }
    }

    #[test]
    fn images_orientation_of_90_or_270_degrees_swaps_the_size() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImageStore::new(dir.path().to_path_buf());
        for (orientation, expected) in [
            (1, size(40, 16)),
            (3, size(40, 16)),
            (5, size(16, 40)),
            (6, size(16, 40)),
            (7, size(16, 40)),
            (8, size(16, 40)),
        ] {
            let image = store
                .put(&jpeg_with_orientation(40, 16, orientation))
                .unwrap();
            assert_eq!(image.size, expected, "orientation {orientation}");
        }
    }

    #[test]
    fn images_same_bytes_twice_store_one_file_with_the_bytes_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImageStore::new(dir.path().join("images"));
        assert!(!dir.path().join("images").exists(), "new touches no file");
        let bytes = encoded(12, 8, ImageFormat::Png);
        let first = store.put(&bytes).unwrap();
        let path = store.path(first.hash);
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        let second = store.put(&bytes).unwrap();
        assert_eq!(first, second);
        assert_eq!(files(&dir.path().join("images")), [first.hash.to_hex()]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        assert_eq!(
            first.hash.to_hex(),
            format!("{:x}", Sha256::digest(&bytes)),
            "named by the SHA-256 of the bytes"
        );
    }

    #[test]
    fn images_first_put_removes_a_killed_puts_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let left = dir.path().join(format!("{}.1-0.part", "ab".repeat(32)));
        fs::write(&left, b"half").unwrap();
        let store = ImageStore::new(dir.path().to_path_buf());
        assert!(left.exists(), "new touches no file");
        let image = store.put(&encoded(5, 5, ImageFormat::Png)).unwrap();
        assert_eq!(files(dir.path()), [image.hash.to_hex()]);
    }

    #[test]
    fn images_put_past_a_part_file_that_cannot_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("stuck.part")).unwrap();
        let store = ImageStore::new(dir.path().to_path_buf());
        for side in [5, 6] {
            let put = store.put(&encoded(side, side, ImageFormat::Png));
            assert!(put.is_ok(), "put {side}: {put:?}");
        }
    }

    #[test]
    fn images_refuse_what_is_not_an_image() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImageStore::new(dir.path().join("images"));
        for bytes in [
            &b""[..],
            b"hello, not an image",
            b"\x89PNG\r\n\x1a\n truncated",
        ] {
            assert!(matches!(store.put(bytes), Err(PutError::NotAnImage)));
        }
        let tiff = b"II*    ";
        assert!(matches!(store.put(tiff), Err(PutError::NotAnImage)));
        assert!(!dir.path().join("images").exists(), "nothing written");
    }

    #[test]
    fn images_refuse_a_side_over_16384_or_over_100_megapixels() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImageStore::new(dir.path().to_path_buf());
        let too_wide = encoded(MAX_SIDE + 1, 1, ImageFormat::Png);
        assert!(matches!(store.put(&too_wide), Err(PutError::TooLarge)));
        assert!(matches!(
            store.put(&bmp_header(10_001, 10_000)),
            Err(PutError::TooLarge)
        ));
        assert!(matches!(
            store.put(&bmp_header(10, -(MAX_SIDE as i32 + 1))),
            Err(PutError::TooLarge)
        ));
        let widest = store.put(&encoded(MAX_SIDE, 1, ImageFormat::Png)).unwrap();
        assert_eq!(widest.size, size(MAX_SIDE, 1));
    }

    #[test]
    fn images_refuse_what_would_decode_past_400_mb() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImageStore::new(dir.path().to_path_buf());
        // 100 megapixels at 16-bit RGBA is 800 MB decoded, which the
        // editor's decode would refuse.
        assert!(matches!(
            store.put(&png_header(10_000, 10_000, 16, 6)),
            Err(PutError::TooLarge)
        ));
        let rgba8 = store.put(&png_header(10_000, 10_000, 8, 6)).unwrap();
        assert_eq!(rgba8.size, size(10_000, 10_000));
    }

    #[test]
    fn images_read_image_file_refuses_before_reading_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let png = encoded(7, 4, ImageFormat::Png);
        assert_eq!(read_image_file(&write("a.png", &png)).unwrap(), png);
        let text = write("notes.txt", &b"plain text ".repeat(1000));
        assert!(matches!(read_image_file(&text), Err(PutError::NotAnImage)));
        let huge = write("huge.bmp", &bmp_header(20_000, 10));
        assert!(matches!(read_image_file(&huge), Err(PutError::TooLarge)));
        let gone = dir.path().join("gone.png");
        assert!(matches!(read_image_file(&gone), Err(PutError::Io(_))));
    }

    #[test]
    fn images_png_from_bmp_keeps_the_pixels() {
        let bmp = encoded(9, 6, ImageFormat::Bmp);
        let png = png_from_bmp(&bmp).unwrap();
        assert_eq!(image::guess_format(&png).unwrap(), ImageFormat::Png);
        assert_eq!(
            image::load_from_memory(&png).unwrap().to_rgb8(),
            image::load_from_memory(&bmp).unwrap().to_rgb8()
        );
        let png_in = encoded(3, 3, ImageFormat::Png);
        assert!(matches!(png_from_bmp(&png_in), Err(PutError::NotAnImage)));
        assert!(matches!(
            png_from_bmp(&bmp_header(20_000, 10)),
            Err(PutError::TooLarge)
        ));
    }

    #[test]
    fn images_path_is_the_hash_in_the_folder() {
        let hash = ImageHash::from_bytes([7; 32]);
        let one = ImageStore::new(PathBuf::from("data/images"));
        let two = ImageStore::new(PathBuf::from("data/images"));
        let expected = PathBuf::from("data/images").join("07".repeat(32));
        assert_eq!(one.path(hash), expected);
        assert_eq!(two.path(hash), expected);
    }

    #[test]
    #[ignore = "measures put; run with --ignored --nocapture"]
    fn images_put_time_for_a_4000_by_3000_jpeg() {
        let pixels = RgbImage::from_fn(4000, 3000, |x, y| {
            image::Rgb([(x * 7 + y) as u8, (x ^ y) as u8, (y * 3) as u8])
        });
        let mut runs = Vec::new();
        let mut bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut bytes, 90)
            .write_image(pixels.as_raw(), 4000, 3000, ExtendedColorType::Rgb8)
            .unwrap();
        for _ in 0..5 {
            let dir = tempfile::tempdir().unwrap();
            let store = ImageStore::new(dir.path().join("images"));
            let start = Instant::now();
            store.put(&bytes).unwrap();
            let put = start.elapsed();
            let start = Instant::now();
            read_size(Cursor::new(&bytes)).unwrap();
            let header = start.elapsed();
            let start = Instant::now();
            Sha256::digest(&bytes);
            runs.push((put, header, start.elapsed()));
        }
        runs.sort();
        eprintln!(
            "put 4000x3000 jpeg of {} bytes, (put, header, hash) median={:?} runs={runs:?}",
            bytes.len(),
            runs[2]
        );
    }
}
