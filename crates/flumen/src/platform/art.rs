//! The app tile drawn in code, for the tray icon, the pictures in
//! notifications, and the `.ico` files in `assets`: the logo's f, one
//! curved stem and a wave crossbar, inside a thick frame in the accent at
//! the tile's edge, the same shapes as the title bar's mark. Paper on light,
//! slate on dark; the frame red or blue.
use std::path::{Path, PathBuf};

type Rgb = [f32; 3];

/// The tile's colours in one palette.
struct Palette {
    tile_top: Rgb,
    tile_bot: Rgb,
    frame: Rgb,
    f: Rgb,
}

fn palette(dark: bool, blue: bool) -> Palette {
    if dark {
        Palette {
            tile_top: [34., 39., 45.],
            tile_bot: [19., 22., 24.],
            frame: if blue {
                [63., 143., 224.]
            } else {
                [196., 65., 47.]
            },
            f: [255., 255., 255.],
        }
    } else {
        Palette {
            tile_top: [255., 255., 255.],
            tile_bot: [236., 239., 241.],
            frame: if blue {
                [29., 99., 196.]
            } else {
                [184., 55., 42.]
            },
            f: [22., 25., 29.],
        }
    }
}

/// A stroked line as its points, in the tile's 64-unit box.
pub struct Line(Vec<(f32, f32)>);

impl Line {
    /// Distance from `(px, py)` to the line.
    fn distance(&self, px: f32, py: f32) -> f32 {
        self.0
            .windows(2)
            .map(|pair| segment(px, py, pair[0], pair[1]))
            .fold(f32::INFINITY, f32::min)
    }

    /// The line's points, in 64 units.
    pub fn points(&self) -> &[(f32, f32)] {
        &self.0
    }
}

/// A cubic Bézier from `a` through controls `b` and `c` to `d`, as `steps`
/// points after `a`.
fn cubic(
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    d: (f32, f32),
    steps: usize,
) -> Vec<(f32, f32)> {
    (1..=steps)
        .map(|k| {
            let t = k as f32 / steps as f32;
            let u = 1. - t;
            let (w0, w1, w2, w3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
            (
                w0 * a.0 + w1 * b.0 + w2 * c.0 + w3 * d.0,
                w0 * a.1 + w1 * b.1 + w2 * c.1 + w3 * d.1,
            )
        })
        .collect()
}

/// The f's stem: one curved stroke.
pub fn stem_line() -> Line {
    let mut points = vec![(45., 13.)];
    points.extend(cubic((45., 13.), (39.5, 10.), (37., 15.5), (35.4, 22.), 14));
    points.push((30., 44.));
    points.extend(cubic((30., 44.), (28., 52.), (24.5, 55.), (19., 51.5), 14));
    Line(points)
}

/// The f's crossbar: a wave inside the frame.
pub fn short_wave_line() -> Line {
    let mut points = vec![(11.5, 37.)];
    points.extend(cubic((11.5, 37.), (26., 37.), (36., 28.), (52.5, 27.5), 20));
    Line(points)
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

/// Signed distance to a rounded box centred on the tile, `half` from its
/// middle to an edge, with corners of radius `r`.
fn round_box(px: f32, py: f32, half: f32, r: f32) -> f32 {
    let qx = (px - 32.).abs() - half + r;
    let qy = (py - 32.).abs() - half + r;
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - r
}

/// The tile at one size. The strokes thicken a little under 20 px so the f
/// still reads.
struct Tile {
    p: Palette,
    stroke: f32,
    lines: [Line; 2],
}

impl Tile {
    fn new(dark: bool, blue: bool, pixels: f32) -> Tile {
        Tile {
            p: palette(dark, blue),
            stroke: if pixels < 20. { 6. } else { 5.2 },
            lines: [stem_line(), short_wave_line()],
        }
    }

    /// The tile at a point of its 64-unit box: colour and coverage.
    fn at(&self, px: f32, py: f32, aa: f32) -> (Rgb, f32) {
        let p = &self.p;
        let tile_a = cover(round_box(px, py, 30., 14.), aa);
        if tile_a <= 0. {
            return ([0.; 3], 0.);
        }
        let (mut rgb, mut a) = (
            lerp3(p.tile_top, p.tile_bot, ((py - 2.) / 60.).clamp(0., 1.)),
            tile_a,
        );
        let frame = cover(round_box(px, py, 27.5, 11.5).abs() - 2.5, aa) * tile_a;
        if frame > 0. {
            (rgb, a) = over(rgb, a, p.frame, frame);
        }
        let f = self.lines[0]
            .distance(px, py)
            .min(self.lines[1].distance(px, py));
        let ink = cover(f - self.stroke / 2., aa);
        if ink > 0. {
            (rgb, a) = over(rgb, a, p.f, ink);
        }
        (rgb, a)
    }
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

/// The app tile, `n`×`n` RGBA, with the blue frame or the red one.
pub fn tile_rgba(dark: bool, blue: bool, n: u32) -> Vec<u8> {
    let tile = Tile::new(dark, blue, n as f32);
    paint(n, 64., |x, y, aa| tile.at(x, y, aa))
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
pub fn logo_rgba(dark: bool, blue: bool, badge: Badge, n: u32) -> Vec<u8> {
    let tile = Tile::new(dark, blue, n as f32 * 64. / 76.);
    // Windows' toast fill and text, light and dark.
    let (fill, ink, edge): (Rgb, Rgb, Rgb) = if dark {
        ([44., 44., 44.], [242., 242., 242.], [80., 80., 84.])
    } else {
        ([249., 249., 249.], [26., 26., 26.], [214., 214., 218.])
    };
    let (cx, cy, r) = (62., 62., 13.5);
    paint(n, 76., |x, y, aa| {
        let (mut rgb, mut a) = tile.at(x, y, aa);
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
/// since Windows reads them by path, also after Flumen has quit for a
/// scheduled reminder.
fn folder() -> Option<PathBuf> {
    Some(super::default_data_dir()?.join("toast-art"))
}

/// The bump that renames every file, so Windows' image cache never shows a
/// picture from an older build.
const VERSION: u32 = 3;

fn file(dir: &Path, name: &str, dark: bool, blue: bool) -> PathBuf {
    let theme = if dark { "dark" } else { "light" };
    let accent = if blue { "blue" } else { "red" };
    dir.join(format!("{name}-{theme}-{accent}-v{VERSION}.png"))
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
pub fn header_icon(dark: bool, blue: bool) -> Option<PathBuf> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = file(&dir, "icon", dark, blue);
    save(&path, 96, tile_rgba(dark, blue, 96))?;
    Some(path)
}

/// A notification's picture, written once: 96 px, shown at 48. `None` when
/// it could not be written, and the toast goes without.
pub fn logo(dark: bool, blue: bool, badge: Badge) -> Option<PathBuf> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = file(&dir, badge.key(), dark, blue);
    save(&path, 96, logo_rgba(dark, blue, badge, 96))?;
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
        for (dark, blue) in [(false, false), (true, false), (false, true), (true, true)] {
            let rgba = tile_rgba(dark, blue, 64);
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
            let plain = logo_rgba(dark, false, Badge::None, 96);
            assert_eq!(alpha_at(&plain, 96, at, at), 0);
            for badge in [Badge::Done, Badge::Bell] {
                let rgba = logo_rgba(dark, false, badge, 96);
                assert_eq!(alpha_at(&rgba, 96, at + 12, at), 255, "{badge:?}");
                assert_ne!(rgba, plain);
            }
        }
    }

    /// Writes the four app icons in `assets` from the tile, each with every
    /// size Windows asks for, as PNG frames. Run it after changing the tile:
    /// `cargo test -p flumen write_app_icons -- --ignored`.
    #[test]
    #[ignore]
    fn write_app_icons() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let icons = [
            ("flumen.ico", false, false),
            ("flumen-dark.ico", true, false),
            ("flumen-blue.ico", false, true),
            ("flumen-blue-dark.ico", true, true),
        ];
        for (name, dark, blue) in icons {
            let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
            let frames: Vec<Vec<u8>> = sizes
                .iter()
                .map(|&n| {
                    let mut png = Vec::new();
                    image::RgbaImage::from_raw(n, n, tile_rgba(dark, blue, n))
                        .unwrap()
                        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                        .unwrap();
                    png
                })
                .collect();
            // ICONDIR, then one ICONDIRENTRY per frame, then the PNGs.
            let mut ico = vec![0, 0, 1, 0];
            ico.extend((sizes.len() as u16).to_le_bytes());
            let mut offset = 6 + 16 * sizes.len() as u32;
            for (&n, png) in sizes.iter().zip(&frames) {
                let side = if n >= 256 { 0 } else { n as u8 };
                ico.extend([side, side, 0, 0]);
                ico.extend(1u16.to_le_bytes());
                ico.extend(32u16.to_le_bytes());
                ico.extend((png.len() as u32).to_le_bytes());
                ico.extend(offset.to_le_bytes());
                offset += png.len() as u32;
            }
            for png in &frames {
                ico.extend(png);
            }
            std::fs::write(assets.join(name), ico).unwrap();
            // A preview beside the target folder, to look at the tile.
            let preview = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("target")
                .join(format!("{name}.png"));
            let _ = std::fs::write(preview, frames.last().unwrap());
        }
    }
}
