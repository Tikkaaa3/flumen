use std::fmt;
use std::num::{NonZeroU16, NonZeroU32};

/// The SHA-256 of an image file's bytes. Its lowercase hex names the file
/// and is what the store writes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImageHash([u8; 32]);

impl ImageHash {
    pub fn from_bytes(bytes: [u8; 32]) -> ImageHash {
        ImageHash(bytes)
    }

    /// `None` unless exactly 64 lowercase hex digits.
    pub fn parse(hex: &str) -> Option<ImageHash> {
        let hex = hex.as_bytes();
        if hex.len() != 64 {
            return None;
        }
        let mut bytes = [0; 32];
        for (byte, pair) in bytes.iter_mut().zip(hex.chunks_exact(2)) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Some(ImageHash(bytes))
    }

    pub fn to_hex(self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

fn digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

impl fmt::Debug for ImageHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ImageHash({})", self.to_hex())
    }
}

/// An image's size in pixels once the file's orientation is applied, so a
/// photo taken upright is taller than wide.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PixelSize {
    pub width: NonZeroU32,
    pub height: NonZeroU32,
}

impl PixelSize {
    /// Height over width, which every shown size keeps.
    pub fn aspect(self) -> f32 {
        self.height.get() as f32 / self.width.get() as f32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Image {
    pub hash: ImageHash,
    pub size: PixelSize,
}

/// A Pages image's shown width in whole page units within `MIN..=MAX`.
/// Whole units keep `BlockKind` `Eq + Hash`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ImageWidth(NonZeroU16);

impl ImageWidth {
    pub const MIN: u16 = 16;
    pub const MAX: u16 = 1600;

    /// Rounded and clamped into range. `None` when not finite.
    pub fn clamped(width: f32) -> Option<ImageWidth> {
        if !width.is_finite() {
            return None;
        }
        let units = width
            .round()
            .clamp(f32::from(ImageWidth::MIN), f32::from(ImageWidth::MAX));
        NonZeroU16::new(units as u16).map(ImageWidth)
    }

    /// `None` outside `MIN..=MAX`.
    pub fn from_stored(width: u16) -> Option<ImageWidth> {
        NonZeroU16::new(width)
            .filter(|_| (ImageWidth::MIN..=ImageWidth::MAX).contains(&width))
            .map(ImageWidth)
    }

    pub fn get(self) -> f32 {
        f32::from(self.0.get())
    }

    pub fn units(self) -> u16 {
        self.0.get()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ImageFit {
    /// On a canvas: the image fills its box, so the box's width is the
    /// image's.
    Box,
    /// On Pages: its own, kept by the view within the column and the sheet.
    Own(ImageWidth),
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "00ff10a0b1c2d3e4f5061728394a5b6c7d8e9fa0b1c2d3e4f5061728394a5b6c";

    #[test]
    fn a_hash_round_trips_through_its_hex() {
        let hash = ImageHash::parse(HEX).unwrap();
        assert_eq!(hash.to_hex(), HEX);
        let mut bytes = [0; 32];
        bytes[0] = 0x00;
        bytes[1] = 0xff;
        bytes[31] = 0x0a;
        assert_eq!(
            ImageHash::from_bytes(bytes).to_hex(),
            format!("00ff{}0a", "0".repeat(58))
        );
    }

    #[test]
    fn a_hash_parses_only_64_lowercase_hex_digits() {
        assert_eq!(ImageHash::parse(""), None);
        assert_eq!(ImageHash::parse(&HEX[..63]), None, "63 digits");
        assert_eq!(ImageHash::parse(&format!("{HEX}0")), None, "65 digits");
        assert_eq!(ImageHash::parse(&HEX.to_uppercase()), None, "uppercase");
        assert_eq!(ImageHash::parse(&format!("g{}", &HEX[1..])), None);
        assert_eq!(ImageHash::parse(&format!(" {}", &HEX[1..])), None);
        assert_eq!(
            ImageHash::parse(&format!("é{}", &HEX[2..])),
            None,
            "two bytes of UTF-8 in 64 bytes"
        );
    }

    #[test]
    fn a_width_is_rounded_and_kept_in_range() {
        assert_eq!(ImageWidth::clamped(f32::NAN), None);
        assert_eq!(ImageWidth::clamped(f32::INFINITY), None);
        assert_eq!(ImageWidth::clamped(f32::NEG_INFINITY), None);
        assert_eq!(ImageWidth::clamped(0.0).unwrap().get(), 16.0);
        assert_eq!(ImageWidth::clamped(-40.0).unwrap().get(), 16.0);
        assert_eq!(ImageWidth::clamped(15.4).unwrap().get(), 16.0);
        assert_eq!(ImageWidth::clamped(320.6).unwrap().get(), 321.0);
        assert_eq!(ImageWidth::clamped(1600.4).unwrap().get(), 1600.0);
        assert_eq!(ImageWidth::clamped(1e9).unwrap().get(), 1600.0);
    }

    #[test]
    fn a_stored_width_must_be_in_range() {
        assert_eq!(ImageWidth::from_stored(0), None);
        assert_eq!(ImageWidth::from_stored(15), None);
        assert_eq!(ImageWidth::from_stored(16).unwrap().units(), 16);
        assert_eq!(ImageWidth::from_stored(1600).unwrap().units(), 1600);
        assert_eq!(ImageWidth::from_stored(1601), None);
    }

    #[test]
    fn aspect_is_height_over_width() {
        let size = PixelSize {
            width: NonZeroU32::new(1920).unwrap(),
            height: NonZeroU32::new(1080).unwrap(),
        };
        assert_eq!(size.aspect(), 0.5625);
    }
}
