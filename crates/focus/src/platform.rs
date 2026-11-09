//! Every Windows-only detail of the app lives here.

use std::path::PathBuf;

/// `%APPDATA%\Focus`, or `None` when `APPDATA` is not set.
pub fn default_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("Focus"))
}

pub const UI_FONT: &str = "Segoe UI";
pub const MONO_FONT: &str = "Consolas";

/// Windows 11's icon font, the source of the caption button glyphs.
pub const CAPTION_FONT: &str = "Segoe Fluent Icons";
pub const GLYPH_MINIMIZE: &str = "\u{E921}";
pub const GLYPH_MAXIMIZE: &str = "\u{E922}";
pub const GLYPH_RESTORE: &str = "\u{E923}";
pub const GLYPH_CLOSE: &str = "\u{E8BB}";
pub const GLYPH_PEN: &str = "\u{EF16}";
pub const GLYPH_ERASER: &str = "\u{ED61}";
pub const GLYPH_STROKE_ERASER: &str = "\u{ED60}";

/// Windows paints a hovered Close button this red.
pub const CLOSE_HOVER: u32 = 0xc42b1c;
