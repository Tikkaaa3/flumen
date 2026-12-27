//! The Focus page's looks: the picture behind the timer, the colours the
//! timer takes on it, and the choice of one under Focus timer in Settings.
//! A look draws a still picture, so the page paints no more often with one
//! than without. Plain draws nothing and keeps the app's own colours.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{
    AnyElement, App, Bounds, ContentMask, Corners, FillOptions, FillRule, Hsla, Path, PathBuilder,
    PathStyle, Pixels, Role, Toggled, Window, canvas, div, fill, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgb, size,
};

use crate::i18n::{tr, trc, txc};
use crate::keys;
use crate::replay::probe;
use crate::theme::{self, Theme};
use crate::ui;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Look {
    #[default]
    Plain,
    River,
    Hills,
    Forest,
    Sky,
    Notebook,
}

/// The setting, as `Look::ALL`'s index.
static LOOK: AtomicU8 = AtomicU8::new(0);

/// The look in use.
pub fn current() -> Look {
    Look::ALL
        .get(usize::from(LOOK.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or_default()
}

/// Reads the setting from `appearance.json`'s text, Plain when it holds none
/// or the file is unreadable.
pub fn load(text: Option<&[u8]>) {
    LOOK.store(Look::read(text) as u8, Ordering::Relaxed);
}

fn choose(look: Look, cx: &mut App) {
    if look == current() {
        return;
    }
    LOOK.store(look as u8, Ordering::Relaxed);
    theme::save_setting("focus_look", look.key());
    cx.refresh_windows();
}

/// A look's colours in one palette.
struct Colors {
    /// The background from top to bottom, each colour with its place.
    ground: &'static [(f32, u32)],
    ink: u32,
    /// The quieter text.
    sub: u32,
    /// The mode switch's track, and the bar at the page's foot.
    well: u32,
    /// The mode picked, and the buttons that aren't the main one.
    raised: u32,
    /// The empty part of the progress line.
    line: u32,
    accent: u32,
    on_accent: u32,
}

impl Look {
    pub const ALL: [Look; 6] = [
        Look::Plain,
        Look::River,
        Look::Hills,
        Look::Forest,
        Look::Sky,
        Look::Notebook,
    ];

    fn label(self) -> &'static str {
        trc(
            "look of the Focus page",
            match self {
                Look::Plain => txc("look of the Focus page", "Plain"),
                Look::River => txc("look of the Focus page", "River"),
                Look::Hills => txc("look of the Focus page", "Hills"),
                Look::Forest => txc("look of the Focus page", "Forest"),
                Look::Sky => txc("look of the Focus page", "Sky"),
                Look::Notebook => txc("look of the Focus page", "Notebook"),
            },
        )
    }

    /// The name saved in `appearance.json`.
    fn key(self) -> &'static str {
        match self {
            Look::Plain => "plain",
            Look::River => "river",
            Look::Hills => "hills",
            Look::Forest => "forest",
            Look::Sky => "sky",
            Look::Notebook => "notebook",
        }
    }

    fn read(text: Option<&[u8]>) -> Look {
        text.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .and_then(|value| {
                let key = value.get("focus_look")?.as_str()?;
                Look::ALL.into_iter().find(|each| each.key() == key)
            })
            .unwrap_or_default()
    }

    /// None for Plain, which keeps the app's palette.
    fn colors(self, dark: bool) -> Option<Colors> {
        Some(match (self, dark) {
            (Look::Plain, _) => return None,
            (Look::River, false) => Colors {
                ground: &[(0., 0xf9fafd), (1., 0xe9effa)],
                ink: 0x182036,
                sub: 0x4d5872,
                well: 0xe3e9f5,
                raised: 0xffffff,
                line: 0xd5deef,
                accent: 0x3552c4,
                on_accent: 0xffffff,
            },
            (Look::River, true) => Colors {
                ground: &[(0., 0x141825), (1., 0x17223c)],
                ink: 0xedf1fb,
                sub: 0xa5b1cd,
                well: 0x1f2740,
                raised: 0x33406a,
                line: 0x2a3557,
                accent: 0x9db2ff,
                on_accent: 0x0e1430,
            },
            (Look::Hills, false) => Colors {
                ground: &[(0., 0xfdf1e4), (0.55, 0xfbe3d3), (1., 0xf3cfc4)],
                ink: 0x3a2230,
                sub: 0x6c4a56,
                well: 0xf3d9cb,
                raised: 0xfff8f0,
                line: 0xecc9bd,
                accent: 0x8f3f58,
                on_accent: 0xffffff,
            },
            (Look::Hills, true) => Colors {
                ground: &[
                    (0., 0x1b1a33),
                    (0.6, 0x3a2747),
                    (0.85, 0x6b3a50),
                    (1., 0x7a4152),
                ],
                ink: 0xfbeee9,
                sub: 0xe0ccd8,
                well: 0x2c2646,
                raised: 0x4c3a5f,
                line: 0x4c3a5c,
                accent: 0xf5a98f,
                on_accent: 0x2a1420,
            },
            (Look::Forest, false) => Colors {
                ground: &[(0., 0xf3f7f2), (1., 0xd3e2d6)],
                ink: 0x16291f,
                sub: 0x435c4e,
                well: 0xe0eae1,
                raised: 0xffffff,
                line: 0xcbdccf,
                accent: 0x27684c,
                on_accent: 0xffffff,
            },
            (Look::Forest, true) => Colors {
                ground: &[(0., 0x0f1a18), (1., 0x1c332d)],
                ink: 0xe9f3ee,
                sub: 0x9fbab0,
                well: 0x1a2b27,
                raised: 0x2f4a42,
                line: 0x2a453d,
                accent: 0x83d1ac,
                on_accent: 0x0a1f17,
            },
            (Look::Sky, false) => Colors {
                ground: &[(0., 0xcfe3f7), (1., 0xf3f8fd)],
                ink: 0x14283f,
                sub: 0x3f5a76,
                well: 0xbfd7ef,
                raised: 0xffffff,
                line: 0xb9d1e8,
                accent: 0x1f5f9e,
                on_accent: 0xffffff,
            },
            (Look::Sky, true) => Colors {
                ground: &[(0., 0x0b1020), (1., 0x1b2747)],
                ink: 0xeff3fc,
                sub: 0xa9b6d3,
                well: 0x18213c,
                raised: 0x2f3d66,
                line: 0x293658,
                accent: 0xf1d58d,
                on_accent: 0x241c06,
            },
            (Look::Notebook, false) => Colors {
                ground: &[(0., 0xfbf7ec), (1., 0xfbf7ec)],
                ink: 0x22304d,
                sub: 0x56607a,
                well: 0xefe8d6,
                raised: 0xfffdf7,
                line: 0xe0d8c3,
                accent: 0x2d4a8a,
                on_accent: 0xffffff,
            },
            (Look::Notebook, true) => Colors {
                ground: &[(0., 0x1f2b28), (1., 0x1f2b28)],
                ink: 0xf3f1e6,
                sub: 0xb6c4bd,
                well: 0x2a3834,
                raised: 0x42534d,
                line: 0x3a4a45,
                accent: 0xf2d98a,
                on_accent: 0x26200b,
            },
        })
    }

    /// `base` in this look's colours, for what is drawn on its picture.
    pub fn theme(self, base: &Theme) -> Theme {
        let Some(colors) = self.colors(base.dark) else {
            return *base;
        };
        let of = |color: u32| -> Hsla { rgb(color).into() };
        let (ink, sub, accent) = (of(colors.ink), of(colors.sub), of(colors.accent));
        let (well, raised, line) = (of(colors.well), of(colors.raised), of(colors.line));
        let line_2 = Theme::mix(line, ink, 0.12);
        // Under a chip, the ground its accent words read best on.
        let chip = if base.dark { well } else { raised };
        Theme {
            text: ink,
            ink,
            ink_2: Theme::mix(sub, ink, 0.3),
            ink_3: sub,
            ink_4: sub.opacity(0.6),
            muted: sub,
            faint: sub,
            well,
            well_2: well,
            raised,
            surface: raised,
            segment: raised,
            line,
            border: line,
            edge: line,
            line_2,
            hover: ink.opacity(0.07),
            press: ink.opacity(0.13),
            selected: ink.opacity(0.13),
            accent,
            on_accent: of(colors.on_accent),
            accent_ink: accent,
            link: accent,
            // Not see-through, as a chip can lie over any part of the picture.
            accent_soft: Theme::mix(chip, accent, 0.13),
            accent_soft_2: Theme::mix(chip, accent, 0.2),
            ring: accent.opacity(0.9),
            // The dot of a running session.
            ok: accent,
            ..*base
        }
    }

    /// This look's picture, filling the element it is a child of, `corner`
    /// the radius of that element's top-left corner. None for Plain.
    pub fn picture(self, dark: bool, corner: f32) -> Option<AnyElement> {
        self.colors(dark)?;
        Some(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| self.paint(dark, bounds, corner, window),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }

    fn paint(self, dark: bool, bounds: Bounds<Pixels>, corner: f32, window: &mut Window) {
        let Some(colors) = self.colors(dark) else {
            return;
        };
        let scale = window.scale_factor();
        // Whole device pixels, so no seam shows between two gradients.
        let snap = |v: f32| (v * scale).round() / scale;
        let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()));
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        for (k, pair) in colors.ground.windows(2).enumerate() {
            let ((from, a), (to, b)) = (pair[0], pair[1]);
            let (y0, y1) = (snap(top + h * from), snap(top + h * to));
            let band = Bounds::new(
                point(px(left), px(y0)),
                size(bounds.size.width, px(y1 - y0)),
            );
            let shade = linear_gradient(
                180.,
                linear_color_stop(rgb(a), 0.),
                linear_color_stop(rgb(b), 1.),
            );
            let mut quad = fill(band, shade);
            if k == 0 {
                quad = quad.corner_radii(Corners {
                    top_left: px(corner),
                    ..Default::default()
                });
            }
            window.paint_quad(quad);
        }
        let key = SceneKey {
            look: self,
            dark,
            w: w.to_bits(),
            h: h.to_bits(),
        };
        let shapes = SCENES.with(|scenes| {
            let mut scenes = scenes.borrow_mut();
            if let Some((_, shapes)) = scenes.iter().find(|(each, _)| *each == key) {
                return shapes.clone();
            }
            let shapes = self.shapes(dark, w, h);
            // The page's own and one of each in Settings, with room for the
            // sizes a window passes through while it is resized.
            if scenes.len() >= 16 {
                scenes.remove(0);
            }
            scenes.push((key, shapes.clone()));
            shapes
        });
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (mut path, color) in shapes {
                path.bounds.origin += bounds.origin;
                for vertex in &mut path.vertices {
                    vertex.xy_position += bounds.origin;
                }
                window.paint_path(path, color);
            }
        });
    }

    /// What this look draws over its background in a `w` by `h` box, from
    /// the back to the front.
    fn shapes(self, dark: bool, w: f32, h: f32) -> Vec<Shape> {
        if w < 1. || h < 1. {
            return vec![];
        }
        let scene = Scene {
            s: h / TALL,
            wide: w * TALL / h,
            shapes: vec![],
        };
        match self {
            Look::Plain => vec![],
            Look::River => scene.river(dark),
            Look::Hills => scene.hills(dark),
            Look::Forest => scene.forest(dark),
            Look::Sky => scene.sky(dark),
            Look::Notebook => scene.notebook(dark),
        }
    }
}

/// The looks as Settings shows them under Focus timer: a small picture of
/// the page in each, with its name under it.
pub fn setting(theme: &Theme) -> AnyElement {
    let now = current();
    let tiles = Look::ALL.into_iter().enumerate().map(|(k, look)| {
        let on = look == now;
        let drawn = look.theme(theme);
        let hover_ring = theme.line_2;
        let small = div()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .w(px(THUMB.0))
            .h(px(THUMB.1))
            .overflow_hidden()
            .bg(theme.sheet)
            .children(look.picture(theme.dark, 0.))
            .child(
                div()
                    .font_family(ui::display_face())
                    .text_size(px(30.))
                    .line_height(px(32.))
                    .font_weight(ui::SEMIBOLD)
                    .text_color(drawn.ink)
                    .child("25:00"),
            )
            .child(div().w(px(34.)).h(px(9.)).rounded(px(3.)).bg(drawn.accent))
            // The row's own colour over the picture's square corners.
            .child(
                div()
                    .absolute()
                    .top(px(-4.))
                    .left(px(-4.))
                    .right(px(-4.))
                    .bottom(px(-4.))
                    .rounded(px(4. + ui::R2))
                    .border_4()
                    .border_color(theme.raised),
            )
            .child(
                div()
                    .absolute()
                    .size_full()
                    .rounded(px(ui::R2))
                    .border_1()
                    .border_color(theme.line),
            );
        keys::tab_stop(
            div().id(("settings-look", k)),
            Role::RadioButton,
            look.label(),
            theme,
        )
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex()
        .flex_none()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .p(px(2.))
                .rounded(px(ui::R2 + 4.))
                .border_2()
                .border_color(if on {
                    theme.accent
                } else {
                    gpui::transparent_black()
                })
                .when(!on, |ring| {
                    ring.group_hover("look", move |s| s.border_color(hover_ring))
                })
                .child(small),
        )
        .group("look")
        .child(
            div()
                .text_size(px(ui::TEXT))
                .text_color(if on { theme.ink } else { theme.ink_2 })
                .font_weight(if on { ui::SEMIBOLD } else { ui::MEDIUM })
                .child(look.label()),
        )
        .child(probe("settings-look", k))
        .cursor_pointer()
        .on_click(move |_, _, cx| choose(look, cx))
    });
    div()
        .id("settings-look")
        .role(Role::RadioGroup)
        .aria_label(tr("Look of the Focus page"))
        .flex()
        .flex_wrap()
        .gap(px(12.))
        .p(px(14.))
        .children(tiles)
        .into_any_element()
}

/// The size of a look's small picture in Settings, three in a row.
const THUMB: (f32, f32) = (198., 118.);

type Shape = (Path<Pixels>, Hsla);

#[derive(Clone, Copy, PartialEq)]
struct SceneKey {
    look: Look,
    dark: bool,
    w: u32,
    h: u32,
}

thread_local! {
    /// The shapes drawn last, so a second of the timer builds none.
    static SCENES: RefCell<Vec<(SceneKey, Vec<Shape>)>> = const { RefCell::new(vec![]) };
}

/// A scene's height in its own units. Its width follows the box, so hills
/// and trees go on to the sides and nothing is stretched.
const TALL: f32 = 236.;

struct Scene {
    /// Pixels in one of the scene's units.
    s: f32,
    wide: f32,
    shapes: Vec<Shape>,
}

/// A steady stream of numbers from 0 to 1, the same at every launch.
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 = self.0 * 16_807 % 2_147_483_647;
        self.0 as f32 / 2_147_483_647.
    }
}

impl Scene {
    /// The inside of every ring of `rings` as one shape. Rings that overlap
    /// all run the same way round, clockwise as drawn, or they would cut
    /// holes in each other.
    fn fill(&mut self, rings: &[Vec<[f32; 2]>], color: Hsla) {
        let options = FillOptions::default().with_fill_rule(FillRule::NonZero);
        let mut path = PathBuilder::fill().with_style(PathStyle::Fill(options));
        for ring in rings {
            let points: Vec<_> = ring
                .iter()
                .map(|[x, y]| point(px(x * self.s), px(y * self.s)))
                .collect();
            path.add_polygon(&points, true);
        }
        if let Ok(path) = path.build() {
            self.shapes.push((path, color));
        }
    }

    /// Lines `width` px wide.
    fn lines(&mut self, lines: &[Vec<[f32; 2]>], width: f32, color: Hsla) {
        let mut path = PathBuilder::stroke(px(width));
        for line in lines {
            for (k, [x, y]) in line.iter().enumerate() {
                let to = point(px(x * self.s), px(y * self.s));
                match k {
                    0 => path.move_to(to),
                    _ => path.line_to(to),
                }
            }
        }
        if let Ok(path) = path.build() {
            self.shapes.push((path, color));
        }
    }

    /// Thirteen lines of current, the fifth in the logo's red.
    fn river(mut self, dark: bool) -> Vec<Shape> {
        let (blues, warm) = match dark {
            false => ([0xb9c8ee, 0xa5b9ea, 0xc8d4f2], 0xe2685f),
            true => ([0x2f4376, 0x3a5290, 0x28396a], 0xf0837a),
        };
        let width = (1.1 * self.s).clamp(0.5, 1.6);
        for k in 0..13 {
            let nth = k as f32;
            let steps = 72;
            let line = (0..=steps)
                .map(|n| {
                    // A little past both sides, where a line's end would show.
                    let u = -0.01 + 1.02 * n as f32 / steps as f32;
                    let y = 190.
                        + nth * 4.6 * (0.45 + u * 0.95)
                        + (u * 5.2 + nth * 0.13).sin() * 11. * (1. - u * 0.25)
                        - u * 22.;
                    [u * self.wide, y]
                })
                .collect();
            let (color, width) = match k {
                4 => (warm, width * 1.6),
                _ => (blues[k % blues.len()], width),
            };
            self.lines(&[line], width, rgb(color).into());
        }
        self.shapes
    }

    /// Three ridges, with a low sun in the light palette.
    fn hills(mut self, dark: bool) -> Vec<Shape> {
        let colors = match dark {
            false => [0xe9bfb8, 0xcf9fa3, 0xa87a8a],
            true => [0x40294a, 0x2a1f3a, 0x191428],
        };
        if !dark {
            self.fill(
                &[circle([self.wide * 0.815, 168.], 15.)],
                rgb(0xfff6e6).into(),
            );
        }
        let ridges = [
            (190., 8., 0.018, 0.6),
            (206., 7., 0.022, 2.4),
            (221., 5., 0.027, 4.4),
        ];
        for ((y, tall, often, from), color) in ridges.into_iter().zip(colors) {
            let mut ring = vec![[0., TALL + 1.]];
            let mut x: f32 = 0.;
            loop {
                let wave = (x * often + from).sin() + (x * often * 2.3 + from * 1.7).sin() * 0.35;
                ring.push([x, y + wave * tall]);
                if x >= self.wide {
                    break;
                }
                x = (x + 3.).min(self.wide);
            }
            ring.push([self.wide, TALL + 1.]);
            self.fill(&[ring], rgb(color).into());
        }
        self.shapes
    }

    /// Three rows of pines, each paler the further it stands.
    fn forest(mut self, dark: bool) -> Vec<Shape> {
        let colors = match dark {
            false => [0xc0d4c5, 0x97b7a2, 0x5d8672],
            true => [0x1f3a33, 0x152a25, 0x0b1815],
        };
        let rows = [
            (206., 30., 11., 11),
            (221., 31., 14., 23),
            (236., 32., 19., 5),
        ];
        for ((y, tall, step, seed), color) in rows.into_iter().zip(colors) {
            let mut dice = Dice(seed);
            // The ground the row stands on, then each tree, down its right
            // side and up its left.
            let (wide, floor) = (self.wide, y - 7.);
            let mut rings = vec![vec![
                [0., floor],
                [wide, floor],
                [wide, TALL + 1.],
                [0., TALL + 1.],
            ]];
            let mut x: f32 = -8.;
            while x < wide + 12. {
                let h = tall * (0.6 + dice.roll() * 0.7);
                let top = y + (x * 0.02 + seed as f32).sin() * 5. - h;
                let mut right = vec![];
                for tier in 1..=5 {
                    let down = tier as f32 / 5.;
                    let out = h * 0.36 * down;
                    right.push([out, top + h * down]);
                    right.push([out * 0.55, top + h * (down - 0.03)]);
                }
                let mut tree = vec![[x, top]];
                tree.extend(right.iter().map(|[out, y]| [x + out, *y]));
                tree.extend(right.iter().rev().map(|[out, y]| [x - out, *y]));
                rings.push(tree);
                x += step * (0.6 + dice.roll() * 0.8);
            }
            self.fill(&rings, rgb(color).into());
        }
        self.shapes
    }

    /// Clouds in the light palette, a moon and stars in the dark one, which
    /// stay out of the middle where the time is.
    fn sky(mut self, dark: bool) -> Vec<Shape> {
        if !dark {
            for (x, y, scale) in [
                (0.056, 70., 0.95),
                (0.82, 48., 0.7),
                (0.775, 172., 1.25),
                (0.124, 196., 0.8),
            ] {
                self.cloud([x * self.wide, y], scale);
            }
            return self.shapes;
        }
        let mut dice = Dice(41);
        // Stars stay small on a large page, which gets more of them.
        let dot = self.s.min(1.5) / self.s;
        let mut stars = [(0.4, vec![]), (0.6, vec![]), (0.85, vec![])];
        for k in 0..(self.wide * 0.42) as usize {
            let (x, y) = (dice.roll() * self.wide, dice.roll() * TALL * 0.93);
            let r = 0.35 + dice.roll() * 0.75;
            let middle = (0.24..0.76).contains(&(x / self.wide)) && (30. ..205.).contains(&y);
            if !middle && x + y > 12. {
                stars[k % 3].1.push(circle([x, y], r * dot));
            }
        }
        for (bright, stars) in stars {
            self.fill(&stars, gpui::white().opacity(bright));
        }
        // The moon: a disc with a smaller one cut from its upper right.
        let (at, r) = ([self.wide * 0.86, 57.], 13.);
        let cut = [at[0] + 6.5, at[1] - 4.5];
        let outer = circle(at, r);
        let inner = circle(cut, 11.);
        let far = |p: &[f32; 2], from: [f32; 2]| (p[0] - from[0]).hypot(p[1] - from[1]);
        let kept = |ring: &[[f32; 2]], keep: &dyn Fn(&[f32; 2]) -> bool| -> Vec<[f32; 2]> {
            // The run of points kept, from where it starts.
            let n = ring.len();
            let start = (0..n)
                .find(|k| keep(&ring[*k]) && !keep(&ring[(k + n - 1) % n]))
                .unwrap_or(0);
            (0..n)
                .map(|k| ring[(start + k) % n])
                .take_while(|p| keep(p))
                .collect()
        };
        let mut ring = kept(&outer, &|p| far(p, cut) >= 11.);
        ring.extend(kept(&inner, &|p| far(p, at) < r).into_iter().rev());
        self.fill(&[ring], rgb(0xf4e7c2).into());
        self.shapes
    }

    fn cloud(&mut self, [x, y]: [f32; 2], scale: f32) {
        let puffs = [
            (4., 9., 11.),
            (18., 2., 17.),
            (42., 5.5, 14.5),
            (54., 10., 10.),
        ];
        let mut rings: Vec<_> = puffs
            .into_iter()
            .map(|(dx, dy, r)| circle([x + dx * scale, y + dy * scale], r * scale))
            .collect();
        let (l, r) = (x + 4. * scale, x + 54. * scale);
        let (t, b) = (y + 4. * scale, y + 20. * scale);
        rings.push(vec![[l, t], [r, t], [r, b], [l, b]]);
        self.fill(&rings, gpui::white());
    }

    /// Ruled paper with its margin in the light palette, squares on a
    /// chalkboard in the dark one.
    fn notebook(mut self, dark: bool) -> Vec<Shape> {
        // As far apart as on paper, whatever the page's size.
        let step = (16. * self.s).clamp(5., 28.) / self.s;
        let width = (0.9 * self.s).clamp(0.5, 1.);
        // On whole pixels and a half, where a 1 px line is sharp.
        let on = |v: f32, s: f32| ((v * s).floor() + 0.5) / s;
        let (s, wide) = (self.s, self.wide);
        let across: Vec<_> = (1..)
            .map(|k| on(k as f32 * step, s))
            .take_while(|y| *y < TALL)
            .map(|y| vec![[0., y], [wide, y]])
            .collect();
        if dark {
            let faint = gpui::white().opacity(0.055);
            let down: Vec<_> = (1..)
                .map(|k| on(k as f32 * step, s))
                .take_while(|x| *x < wide)
                .map(|x| vec![[x, 0.], [x, TALL]])
                .collect();
            self.lines(&across, width, faint);
            self.lines(&down, width, faint);
        } else {
            self.lines(&across, width, rgb(0xd5dfe6).into());
            let x = on(step * 2.4, s);
            self.lines(&[vec![[x, 0.], [x, TALL]]], width, rgb(0xe8a9a2).into());
        }
        self.shapes
    }
}

fn circle([x, y]: [f32; 2], r: f32) -> Vec<[f32; 2]> {
    const SIDES: usize = 40;
    (0..SIDES)
        .map(|k| {
            let turn = std::f32::consts::TAU * k as f32 / SIDES as f32;
            [x + turn.cos() * r, y + turn.sin() * r]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::tests::contrast;

    #[test]
    fn the_words_and_buttons_read_on_every_look() {
        for base in [Theme::light(), Theme::dark()] {
            for look in Look::ALL {
                let theme = look.theme(&base);
                let grounds: Vec<Hsla> = match look.colors(base.dark) {
                    Some(colors) => colors.ground.iter().map(|(_, c)| rgb(*c).into()).collect(),
                    None => vec![base.sheet],
                };
                let mut pairs = vec![
                    ("tabs", theme.ink_2, theme.well),
                    ("the mode picked", theme.ink, theme.segment),
                    ("History", theme.ink_3, theme.well),
                    ("the main button", theme.on_accent, theme.accent),
                    ("a button", theme.ink_2, theme.raised),
                    (
                        "a chip",
                        theme.accent_ink,
                        theme.sheet.blend(theme.accent_soft),
                    ),
                ];
                for ground in grounds {
                    pairs.push(("the clock", theme.ink, ground));
                    pairs.push(("small text", theme.ink_3, ground));
                }
                for (what, ink, under) in pairs {
                    let ratio = contrast(ink, under);
                    assert!(
                        ratio >= 4.5,
                        "{what} on {look:?}, dark {}: {ratio:.2}",
                        base.dark
                    );
                }
            }
        }
    }

    #[test]
    fn the_saved_look_reads_back_and_anything_else_is_plain() {
        for look in Look::ALL {
            let text = serde_json::json!({ "focus_look": look.key() }).to_string();
            assert_eq!(Look::read(Some(text.as_bytes())), look);
        }
        for text in [
            None,
            Some(&b"not json"[..]),
            Some(br#"{"focus_look":"sea"}"#),
        ] {
            assert_eq!(Look::read(text), Look::Plain);
        }
    }

    #[test]
    fn plain_keeps_the_palette_and_draws_nothing() {
        for base in [Theme::light(), Theme::dark()] {
            assert!(Look::Plain.theme(&base) == base);
            assert!(Look::Plain.picture(base.dark, 0.).is_none());
        }
    }

    #[test]
    fn every_picture_can_be_drawn_at_any_size() {
        for look in Look::ALL {
            for dark in [false, true] {
                for (w, h) in [
                    (0., 0.),
                    (150., 92.),
                    (420., 900.),
                    (1100., 700.),
                    (3800., 2000.),
                ] {
                    let shapes = look.shapes(dark, w, h);
                    let some = look != Look::Plain && w > 0.;
                    assert_eq!(!shapes.is_empty(), some, "{look:?} {w}x{h}");
                    assert!(shapes.iter().all(|(path, _)| !path.vertices.is_empty()));
                }
            }
        }
    }
}
