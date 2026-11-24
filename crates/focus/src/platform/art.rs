//! Focus's app tile drawn in code, for the tray icon and the pictures in
//! notifications: the Editorial Slash and its ink dot on a rounded tile, in
//! a light or a dark palette, the same shapes as `assets/focus.ico`.

use std::path::{Path, PathBuf};

type Rgb = [f32; 3];

/// The tile's colours in one palette.
struct Palette {
    bg_top: Rgb,
    bg_bot: Rgb,
    border: Rgb,
    slash_top: Rgb,
    slash_bot: Rgb,
    dot: Rgb,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg_top: [40., 40., 48.],
            bg_bot: [22., 22., 27.],
            border: [86., 86., 102.],
            slash_top: [255., 107., 107.],
            slash_bot: [223., 61., 61.],
            dot: [236., 236., 240.],
        }
    } else {
        Palette {
            bg_top: [255., 255., 255.],
            bg_bot: [235., 235., 240.],
            border: [196., 196., 208.],
            slash_top: [227., 59., 59.],
            slash_bot: [192., 34., 34.],
            dot: [28., 28., 34.],
        }
    }
}

fn lerp3(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// `src` at coverage `src_a` over `dst` at `dst_a`, unpremultiplied.
fn over(dst: Rgb, dst_a: f32, src: Rgb, src_a: f32) -> (Rgb, f32) {
    let out_a = src_a + dst_a * (1. - src_a);
    if out_a <= 1e-6 {
        return ([0.; 3], 0.);
    }
    let mix = |d: f32, s: f32| (s * src_a + d * dst_a * (1. - src_a)) / out_a;
    (
        [
            mix(dst[0], src[0]),
            mix(dst[1], src[1]),
            mix(dst[2], src[2]),
        ],
        out_a,
    )
}

/// Coverage of a shape whose signed distance is `d`, softened over `aa`.
fn cover(d: f32, aa: f32) -> f32 {
    (0.5 - d / aa).clamp(0., 1.)
}

/// Distance from `(px, py)` to the segment `a`–`b`.
fn segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (bax, bay) = (b.0 - a.0, b.1 - a.1);
    let h = (((px - a.0) * bax + (py - a.1) * bay) / (bax * bax + bay * bay)).clamp(0., 1.);
    (px - a.0 - bax * h).hypot(py - a.1 - bay * h)
}

/// The tile at a point of its 64-unit box: colour and coverage.
fn tile_at(p: &Palette, px: f32, py: f32, aa: f32) -> (Rgb, f32) {
    let qx = (px - 32.).abs() - 30. + 15.;
    let qy = (py - 32.).abs() - 30. + 15.;
    let d_box = qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - 15.;
    let tile_a = cover(d_box, aa);
    if tile_a <= 0. {
        return ([0.; 3], 0.);
    }
    let (mut rgb, mut a) = (
        lerp3(p.bg_top, p.bg_bot, ((py - 2.) / 60.).clamp(0., 1.)),
        tile_a,
    );
    let border_w = 2.4;
    let d_border = (d_box + border_w * 0.5).abs() - border_w * 0.5;
    let border_a = cover(d_border, aa) * tile_a;
    if border_a > 0. {
        (rgb, a) = over(rgb, a, p.border, border_a);
    }
    let (sa, sb) = ((39.5, 14.0), (22.5, 50.0));
    let slash_a = cover(segment(px, py, sa, sb) - 4.25, aa);
    if slash_a > 0. {
        let h = ((py - sa.1) / (sb.1 - sa.1)).clamp(0., 1.);
        (rgb, a) = over(rgb, a, lerp3(p.slash_top, p.slash_bot, h), slash_a);
    }
    let dot_a = cover((px - 43.5).hypot(py - 45.5) - 6., aa);
    if dot_a > 0. {
        (rgb, a) = over(rgb, a, p.dot, dot_a);
    }
    (rgb, a)
}

/// Fills an `n`×`n` RGBA buffer, sampling `at` at each pixel's centre in a
/// `units`-wide box; `at` gets the point and the softening width.
fn paint(n: u32, units: f32, at: impl Fn(f32, f32, f32) -> (Rgb, f32)) -> Vec<u8> {
    let scale = units / n as f32;
    let aa = scale * 0.7;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (rgb, a) = at((x as f32 + 0.5) * scale, (y as f32 + 0.5) * scale, aa);
            if a <= 0. {
                continue;
            }
            let i = ((y * n + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[
                rgb[0].round().clamp(0., 255.) as u8,
                rgb[1].round().clamp(0., 255.) as u8,
                rgb[2].round().clamp(0., 255.) as u8,
                (a * 255.).round().clamp(0., 255.) as u8,
            ]);
        }
    }
    rgba
}

/// The app tile, `n`×`n` RGBA.
pub fn tile_rgba(dark: bool, n: u32) -> Vec<u8> {
    let p = palette(dark);
    paint(n, 64., |x, y, aa| tile_at(&p, x, y, aa))
}

/// What a notification's picture says happened, as a badge on the tile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Badge {
    /// No badge: the tile alone.
    None,
    /// A check: a timer interval ended.
    Done,
    /// A bell: a reminder.
    Bell,
}

impl Badge {
    fn key(self) -> &'static str {
        match self {
            Badge::None => "plain",
            Badge::Done => "done",
            Badge::Bell => "bell",
        }
    }
}

/// A notification's picture: the tile in a 76-unit box with room at the
/// lower right for a round badge in the notification's own colours, so it
/// sits on the toast like a sticker. `n`×`n` RGBA.
pub fn logo_rgba(dark: bool, badge: Badge, n: u32) -> Vec<u8> {
    let p = palette(dark);
    // Windows' toast fill and text, light and dark.
    let (fill, ink, edge): (Rgb, Rgb, Rgb) = if dark {
        ([44., 44., 44.], [242., 242., 242.], [80., 80., 84.])
    } else {
        ([249., 249., 249.], [26., 26., 26.], [214., 214., 218.])
    };
    let (cx, cy, r) = (62., 62., 13.5);
    paint(n, 76., |x, y, aa| {
        let (mut rgb, mut a) = tile_at(&p, x, y, aa);
        if badge == Badge::None {
            return (rgb, a);
        }
        let d = (x - cx).hypot(y - cy) - r;
        let ring = cover(d - 1., aa);
        if ring > 0. {
            (rgb, a) = over(rgb, a, edge, ring);
        }
        let disc = cover(d, aa);
        if disc > 0. {
            (rgb, a) = over(rgb, a, fill, disc);
        }
        let mark = match badge {
            Badge::None => 0.,
            Badge::Done => {
                let d = segment(x, y, (56.2, 62.4), (60.2, 66.2)).min(segment(
                    x,
                    y,
                    (60.2, 66.2),
                    (67.6, 57.8),
                ));
                cover(d - 1.35, aa)
            }
            Badge::Bell => {
                let dome = (x - cx).hypot(y - 59.5) - 5.2;
                let qx = (x - cx).abs() - 5.2;
                let qy = (y - 62.8).abs() - 3.3;
                let body = qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.);
                let rx = (x - cx).abs() - 7.2;
                let ry = (y - 65.6).abs() - 0.9;
                let rim = rx.max(0.).hypot(ry.max(0.)) + rx.max(ry).min(0.) - 0.6;
                let knob = (x - cx).hypot(y - 53.6) - 1.3;
                let clapper = (x - cx).hypot(y - 68.6) - 1.8;
                cover(dome.min(body).min(rim).min(knob).min(clapper), aa)
            }
        };
        if mark > 0. {
            (rgb, a) = over(rgb, a, ink, mark);
        }
        (rgb, a)
    })
}

/// Where the notification pictures live: beside the default data folder,
/// since Windows reads them by path, also after Focus has quit for a
/// scheduled reminder.
fn folder() -> Option<PathBuf> {
    Some(super::default_data_dir()?.join("toast-art"))
}

/// The bump that renames every file, so Windows' image cache never shows a
/// picture from an older build.
const VERSION: u32 = 1;

fn file(dir: &Path, name: &str, dark: bool) -> PathBuf {
    let theme = if dark { "dark" } else { "light" };
    dir.join(format!("{name}-{theme}-v{VERSION}.png"))
}

fn save(path: &Path, n: u32, rgba: Vec<u8>) -> Option<()> {
    if path.exists() {
        return Some(());
    }
    let image = image::RgbaImage::from_raw(n, n, rgba)?;
    image.save(path).ok()
}

/// The header icon for Windows' app id entry, written once: the tile at
/// 96 px. `None` when it could not be written.
pub fn header_icon(dark: bool) -> Option<PathBuf> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = file(&dir, "icon", dark);
    save(&path, 96, tile_rgba(dark, 96))?;
    Some(path)
}

/// A notification's picture, written once: 96 px, shown at 48. `None` when
/// it could not be written, and the toast goes without.
pub fn logo(dark: bool, badge: Badge) -> Option<PathBuf> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = file(&dir, badge.key(), dark);
    save(&path, 96, logo_rgba(dark, badge, 96))?;
    Some(path)
}

/// Whether Windows' own surfaces (the taskbar and notifications) are dark,
/// which can differ from the apps' setting. Light when Windows won't say.
pub fn windows_dark() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("SystemUsesLightTheme"))
        .is_ok_and(|light| light == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(rgba: &[u8], n: u32, x: u32, y: u32) -> u8 {
        rgba[((y * n + x) * 4 + 3) as usize]
    }

    #[test]
    fn the_tile_fills_its_middle_and_leaves_its_corners_clear() {
        for dark in [false, true] {
            let rgba = tile_rgba(dark, 64);
            assert_eq!(rgba.len(), 64 * 64 * 4);
            assert_eq!(alpha_at(&rgba, 64, 32, 32), 255);
            assert_eq!(alpha_at(&rgba, 64, 0, 0), 0);
        }
    }

    #[test]
    fn a_badge_covers_the_lower_right_and_a_plain_logo_leaves_it_clear() {
        for dark in [false, true] {
            // The badge's centre, (62, 62) of 76 units, at 96 px.
            let at = (62. * 96. / 76.) as u32;
            let plain = logo_rgba(dark, Badge::None, 96);
            assert_eq!(alpha_at(&plain, 96, at, at), 0);
            for badge in [Badge::Done, Badge::Bell] {
                let rgba = logo_rgba(dark, badge, 96);
                assert_eq!(alpha_at(&rgba, 96, at + 12, at), 255, "{badge:?}");
                assert_ne!(rgba, plain);
            }
        }
    }
}
