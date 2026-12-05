use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use flumen_model::{InkColor, TagColor, Tint};
use gpui::{App, Global, Hsla, WindowAppearance, rgb, rgba};

use crate::highlight::Token;

/// Set by `--theme`. It wins over the Windows setting for the app's life.
static FORCED: OnceLock<WindowAppearance> = OnceLock::new();
/// The Appearance setting, as `Appearance::key`'s index. It wins over the
/// Windows setting, and `--theme` wins over it.
static CHOSEN: AtomicU8 = AtomicU8::new(0);
/// Where the Appearance setting is saved, `appearance.json` beside the
/// database.
static SAVED_AT: OnceLock<PathBuf> = OnceLock::new();

/// Settings' Appearance: follow Windows, or always light or dark.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    /// The name saved in `appearance.json`.
    fn key(self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }

    fn from_key(key: &str) -> Option<Appearance> {
        Appearance::ALL.into_iter().find(|each| each.key() == key)
    }

    /// The palette to draw with when Windows says `system`, and `--theme`
    /// said `forced`.
    fn resolve(
        self,
        forced: Option<WindowAppearance>,
        system: WindowAppearance,
    ) -> WindowAppearance {
        match (forced, self) {
            (Some(forced), _) => forced,
            (None, Appearance::System) => system,
            (None, Appearance::Light) => WindowAppearance::Light,
            (None, Appearance::Dark) => WindowAppearance::Dark,
        }
    }

    /// The setting `appearance.json`'s text holds, System when it holds
    /// none or the file is unreadable: a lost file costs only the setting.
    fn read(text: Option<&[u8]>) -> Appearance {
        text.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .and_then(|value| {
                value
                    .get("appearance")
                    .and_then(|v| v.as_str())
                    .and_then(Appearance::from_key)
            })
            .unwrap_or_default()
    }
}

/// The Appearance setting now.
pub fn appearance() -> Appearance {
    Appearance::ALL
        .get(usize::from(CHOSEN.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or_default()
}

/// Settings' Accent: the colour of what is marked as where you are, the
/// buttons that start things, and the app's icon. Red is the default.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Accent {
    #[default]
    Red,
    Blue,
}

/// The Accent setting, as `Accent::ALL`'s index.
static ACCENT: AtomicU8 = AtomicU8::new(0);

impl Accent {
    pub const ALL: [Accent; 2] = [Accent::Red, Accent::Blue];

    pub fn label(self) -> &'static str {
        match self {
            Accent::Red => "Red",
            Accent::Blue => "Blue",
        }
    }

    /// The name saved in `appearance.json`.
    fn key(self) -> &'static str {
        match self {
            Accent::Red => "red",
            Accent::Blue => "blue",
        }
    }

    fn from_key(key: &str) -> Option<Accent> {
        Accent::ALL.into_iter().find(|each| each.key() == key)
    }

    /// The setting `appearance.json`'s text holds, Red when it holds none
    /// or the file is unreadable.
    fn read(text: Option<&[u8]>) -> Accent {
        text.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .and_then(|value| {
                value
                    .get("accent")
                    .and_then(|v| v.as_str())
                    .and_then(Accent::from_key)
            })
            .unwrap_or_default()
    }
}

/// The Accent setting now.
pub fn accent() -> Accent {
    Accent::ALL
        .get(usize::from(ACCENT.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or_default()
}

/// Saves the Accent setting and redraws every window in it. The app's
/// icons follow through `Theme`'s `hue`.
pub fn set_accent(choice: Accent, cx: &mut App) {
    if choice == accent() {
        return;
    }
    ACCENT.store(choice as u8, Ordering::Relaxed);
    save("accent", choice.key());
    cx.set_global(Theme::for_appearance(cx.window_appearance()));
    cx.refresh_windows();
}

/// Reads the Appearance setting saved at `path`, before `Theme::init`.
/// The Toolbar and Accent settings are read from the same file, and
/// `toolbar`, from `--toolbar`, replaces it for this launch without being
/// saved.
pub fn load_appearance(path: PathBuf, toolbar: Option<ToolbarStyle>) {
    let text = std::fs::read(&path).ok();
    let choice = Appearance::read(text.as_deref());
    CHOSEN.store(choice as u8, Ordering::Relaxed);
    ACCENT.store(Accent::read(text.as_deref()) as u8, Ordering::Relaxed);
    let style = toolbar.unwrap_or_else(|| ToolbarStyle::read(text.as_deref()));
    TOOLBAR.store(style as u8, Ordering::Relaxed);
    let _ = SAVED_AT.set(path);
}

/// Saves the Appearance setting and redraws every window in it.
pub fn set_appearance(choice: Appearance, cx: &mut App) {
    if choice == appearance() {
        return;
    }
    CHOSEN.store(choice as u8, Ordering::Relaxed);
    save("appearance", choice.key());
    cx.set_global(Theme::for_appearance(cx.window_appearance()));
    cx.refresh_windows();
}

/// Settings' Toolbar: every tool in one dock at the bottom of the note, or
/// in lines under the tabs with nothing over the note.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ToolbarStyle {
    #[default]
    Dock,
    Ribbon,
}

/// The Toolbar setting, as `ToolbarStyle::ALL`'s index. `--toolbar` sets
/// it for one launch without saving it.
static TOOLBAR: AtomicU8 = AtomicU8::new(0);

impl ToolbarStyle {
    pub const ALL: [ToolbarStyle; 2] = [ToolbarStyle::Dock, ToolbarStyle::Ribbon];

    pub fn label(self) -> &'static str {
        match self {
            ToolbarStyle::Dock => "Dock",
            ToolbarStyle::Ribbon => "Ribbon",
        }
    }

    /// The name saved in `appearance.json`, and `--toolbar`'s value.
    pub fn key(self) -> &'static str {
        match self {
            ToolbarStyle::Dock => "dock",
            ToolbarStyle::Ribbon => "ribbon",
        }
    }

    pub fn from_key(key: &str) -> Option<ToolbarStyle> {
        ToolbarStyle::ALL.into_iter().find(|each| each.key() == key)
    }

    /// The other style, which the palette's one entry switches to.
    pub fn other(self) -> ToolbarStyle {
        match self {
            ToolbarStyle::Dock => ToolbarStyle::Ribbon,
            ToolbarStyle::Ribbon => ToolbarStyle::Dock,
        }
    }

    /// The setting `appearance.json`'s text holds, the Dock when it holds
    /// none or the file is unreadable.
    fn read(text: Option<&[u8]>) -> ToolbarStyle {
        text.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .and_then(|value| {
                value
                    .get("toolbar")
                    .and_then(|v| v.as_str())
                    .and_then(ToolbarStyle::from_key)
            })
            .unwrap_or_default()
    }
}

/// The Toolbar setting now.
pub fn toolbar_style() -> ToolbarStyle {
    ToolbarStyle::ALL
        .get(usize::from(TOOLBAR.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or_default()
}

/// Whether the toolbar is the ribbon under the tabs.
pub fn ribbon() -> bool {
    toolbar_style() == ToolbarStyle::Ribbon
}

/// Saves the Toolbar setting and redraws every window in it, at once.
pub fn set_toolbar_style(choice: ToolbarStyle, cx: &mut App) {
    if choice == toolbar_style() {
        return;
    }
    TOOLBAR.store(choice as u8, Ordering::Relaxed);
    save("toolbar", choice.key());
    cx.refresh_windows();
}

/// Writes one setting into `appearance.json`, keeping every other key the
/// file holds, so the appearance and the toolbar never undo each other.
fn save(key: &str, value: &str) {
    let Some(path) = SAVED_AT.get() else { return };
    let text = merged(std::fs::read(path).ok().as_deref(), key, value);
    // A failed save costs the setting at the next launch and nothing else.
    let _ = std::fs::write(path, text);
}

/// `appearance.json`'s text with `key` set to `value` and every other key
/// kept. A file that isn't a JSON object is dropped, which costs only the
/// settings it held.
fn merged(text: Option<&[u8]>, key: &str, value: &str) -> String {
    let mut object = text
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
        .and_then(|value| match value {
            serde_json::Value::Object(object) => Some(object),
            _ => None,
        })
        .unwrap_or_default();
    object.insert(key.to_owned(), serde_json::Value::from(value));
    serde_json::Value::Object(object).to_string()
}

/// The highlight mark's colour, one amber for both themes: pale under dark
/// text on a light sheet, and warm under light text on a dark one.
pub fn highlight() -> Hsla {
    gpui::hsla(45. / 360., 0.95, 0.55, 0.38)
}

/// The palette for the current Windows light or dark setting.
#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub background: Hsla,
    /// Under the sheets of a Pages Space, darker than the sheet.
    pub desk: Hsla,
    pub chrome: Hsla,
    pub surface: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub border: Hsla,
    /// A flashcard's fill, a shade off `surface` and fainter than a code
    /// block's `chrome`.
    pub card: Hsla,
    /// A code block's fill, a shade off the sheet so it never reads as a
    /// hole in the page, and the language chip on it.
    pub code: Hsla,
    /// The hairline around a code block.
    pub code_border: Hsla,
    /// A board column: a shade off `background`, darker in light and
    /// lighter in dark, so it reads as a lane in both.
    pub lane: Hsla,
    /// A card on a board column, a step above `lane` in both palettes.
    pub lane_card: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    /// Text and glyphs on an `accent` fill.
    pub on_accent: Hsla,
    /// A faint `accent` fill behind what is marked as where you are, such as
    /// the rail's page.
    pub accent_soft: Hsla,
    /// Links, and the link-to-task button. They stay blue beside the red
    /// accent, so a link never reads as a control.
    pub link: Hsla,
    /// What floats over a note: menus, the toolbar, the pill, and chips.
    pub raised: Hsla,
    /// The frame around a note page's sheet, lighter than `border`.
    pub sheet_border: Hsla,
    /// The slanted line between two tabs that aren't filled.
    pub tab_stroke: Hsla,
    /// Quieter than `muted`: the zoom level, a tab's kind icon. Still 4.5:1
    /// against `background`.
    pub faint: Hsla,
    /// The hairline where the content area meets the title bar and rail.
    pub edge: Hsla,
    pub selection: Hsla,
    pub warning: Hsla,
    pub warning_text: Hsla,
    /// Ink colours besides `InkColor::Ink`, which is `text`.
    pub ink_red: Hsla,
    pub ink_blue: Hsla,
    pub ink_green: Hsla,
    /// Code tokens on a code block's `chrome`, each at least 4.5:1 against
    /// it. Calm: low saturation, close to the text's weight.
    pub syntax: Syntax,
    /// Whether this is the dark palette, which the tag colours follow.
    pub dark: bool,
    /// The Accent setting this palette was made with, which the app's
    /// icons follow.
    pub hue: Accent,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub comment: Hsla,
    pub number: Hsla,
    pub type_: Hsla,
    pub function: Hsla,
    pub constant: Hsla,
    pub operator: Hsla,
    pub punctuation: Hsla,
}

impl Global for Theme {}

impl Theme {
    /// The Flumen light palette with the red accent: paper over cool
    /// slate greys, agreed on 2026-11-27.
    pub fn light() -> Theme {
        Theme {
            background: rgb(0xffffff).into(),
            desk: rgb(0xf2f4f5).into(),
            chrome: rgb(0xe4e7ea).into(),
            surface: rgb(0xffffff).into(),
            hover: rgba(0x0f19280b).into(),
            selected: rgba(0x0f192812).into(),
            border: rgb(0xd8dce1).into(),
            card: rgb(0xf9fafb).into(),
            code: rgb(0xf3f5f6).into(),
            code_border: rgb(0xe3e7ea).into(),
            lane: rgb(0xf1f3f5).into(),
            lane_card: rgb(0xffffff).into(),
            text: rgb(0x16191d).into(),
            muted: rgb(0x4f5863).into(),
            // The logo's red, darkened to 6:1 on the sheet.
            accent: rgb(0xb8372a).into(),
            on_accent: rgb(0xffffff).into(),
            accent_soft: rgba(0xb8372a14).into(),
            link: rgb(0x1f5fae).into(),
            raised: rgb(0xffffff).into(),
            sheet_border: rgb(0xe1e5e9).into(),
            tab_stroke: rgb(0xaab1ba).into(),
            faint: rgb(0x616a75).into(),
            edge: rgb(0xdde1e5).into(),
            selection: rgba(0xb8372a29).into(),
            warning: rgb(0xfdf0d5).into(),
            warning_text: rgb(0x6b3d0a).into(),
            ink_red: rgb(0xc4302b).into(),
            ink_blue: rgb(0x1f4fbf).into(),
            ink_green: rgb(0x2f7d32).into(),
            syntax: Syntax {
                keyword: rgb(0x8a3a9e).into(),
                string: rgb(0x2e6b3a).into(),
                comment: rgb(0x716a65).into(),
                number: rgb(0xa1501a).into(),
                type_: rgb(0x1d6b78).into(),
                function: rgb(0x2b5aa8).into(),
                constant: rgb(0xa8402e).into(),
                operator: rgb(0x9a3f66).into(),
                punctuation: rgb(0x5c6670).into(),
            },
            dark: false,
            hue: Accent::Red,
        }
    }

    /// The Flumen dark palette with the red accent: slate, each surface a
    /// step lighter than the frame, agreed on 2026-11-27.
    pub fn dark() -> Theme {
        Theme {
            background: rgb(0x1a1d21).into(),
            desk: rgb(0x141719).into(),
            chrome: rgb(0x0f1113).into(),
            surface: rgb(0x1f2327).into(),
            hover: rgba(0xdce8ff0e).into(),
            selected: rgba(0xdce8ff17).into(),
            border: rgb(0x333941).into(),
            card: rgb(0x22262b).into(),
            code: rgb(0x141719).into(),
            code_border: rgb(0x272c32).into(),
            lane: rgb(0x202428).into(),
            lane_card: rgb(0x2a2f35).into(),
            text: rgb(0xeceef0).into(),
            muted: rgb(0xa1a8b0).into(),
            accent: rgb(0xe8604c).into(),
            on_accent: rgb(0x0f1113).into(),
            accent_soft: rgba(0xe8604c24).into(),
            link: rgb(0x7db3f0).into(),
            raised: rgb(0x272c32).into(),
            sheet_border: rgb(0x272c32).into(),
            tab_stroke: rgb(0x47505a).into(),
            faint: rgb(0x8a929c).into(),
            edge: rgb(0x1f2327).into(),
            selection: rgba(0xe8604c4d).into(),
            warning: rgb(0x3a2c12).into(),
            warning_text: rgb(0xf1d596).into(),
            ink_red: rgb(0xf08080).into(),
            ink_blue: rgb(0x7fb0ff).into(),
            ink_green: rgb(0x7cc47f).into(),
            syntax: Syntax {
                keyword: rgb(0xc9a0dc).into(),
                string: rgb(0x9ccb94).into(),
                comment: rgb(0xa8a29e).into(),
                number: rgb(0xe3b07a).into(),
                type_: rgb(0x7cc3c9).into(),
                function: rgb(0x92b6ec).into(),
                constant: rgb(0xec9a86).into(),
                operator: rgb(0xe48ab4).into(),
                punctuation: rgb(0x8d96a0).into(),
            },
            dark: true,
            hue: Accent::Red,
        }
    }

    /// This palette with `accent`'s colours. The greys stay the same; only
    /// the accent, what sits on it, its faint fill, the selection, and links
    /// change. Blue's links share the accent's family.
    pub fn with_accent(self, accent: Accent) -> Theme {
        let (accent_rgb, on_accent, soft, selection, link) = match (accent, self.dark) {
            (Accent::Red, false) => (0xb8372a, 0xffffff, 0xb8372a14, 0xb8372a29, 0x1f5fae),
            (Accent::Red, true) => (0xe8604c, 0x0f1113, 0xe8604c24, 0xe8604c4d, 0x7db3f0),
            (Accent::Blue, false) => (0x1d63c4, 0xffffff, 0x1d63c414, 0x1d63c429, 0x1d63c4),
            (Accent::Blue, true) => (0x4c9be8, 0x0f1113, 0x4c9be824, 0x4c9be852, 0x8cbcf2),
        };
        Theme {
            accent: rgb(accent_rgb).into(),
            on_accent: rgb(on_accent).into(),
            accent_soft: rgba(soft).into(),
            selection: rgba(selection).into(),
            link: rgb(link).into(),
            hue: accent,
            ..self
        }
    }

    /// Which of the four app icons suits this palette: `0` light red, `1`
    /// dark red, `2` light blue, `3` dark blue, in the order build.rs
    /// embeds them (resource IDs `1` to `4`).
    pub fn icon_index(&self) -> u8 {
        u8::from(self.dark) + if self.hue == Accent::Blue { 2 } else { 0 }
    }

    /// The palette for `appearance`, what Windows says, unless the
    /// Appearance setting or `--theme` says otherwise.
    pub fn for_appearance(appearance: WindowAppearance) -> Theme {
        match self::appearance().resolve(FORCED.get().copied(), appearance) {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme::light(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme::dark(),
        }
        .with_accent(accent())
    }

    pub fn ink(&self, color: InkColor) -> Hsla {
        match color {
            InkColor::Ink => self.text,
            InkColor::Red => self.ink_red,
            InkColor::Blue => self.ink_blue,
            InkColor::Green => self.ink_green,
            InkColor::Tint(tint) => self.tint(tint),
            InkColor::Custom([r, g, b]) => {
                rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)).into()
            }
        }
    }

    /// A tag chip's fill and text: calm tints that keep the text at least
    /// 4.5:1 against the fill in both palettes.
    pub fn tag(&self, color: TagColor) -> (Hsla, Hsla) {
        let (light, dark) = match color {
            TagColor::Red => ((0xfbe4e2, 0x9b2c2c), (0x4a2523, 0xf2b3ad)),
            TagColor::Orange => ((0xfcead8, 0x8a4a16), (0x4a3220, 0xf0c49a)),
            TagColor::Yellow => ((0xf8f0cc, 0x6e540a), (0x463c1c, 0xe8d48f)),
            TagColor::Green => ((0xe1f0dc, 0x2f6b30), (0x263d27, 0xa9d6a3)),
            TagColor::Teal => ((0xdcefee, 0x1f6366), (0x1f3d3e, 0x9fd3d3)),
            TagColor::Blue => ((0xe1e9f8, 0x2b4f9b), (0x25324d, 0xadc4f2)),
            TagColor::Purple => ((0xece3f6, 0x6b3f97), (0x372a4a, 0xcfb4ee)),
            TagColor::Pink => ((0xf8e1ec, 0x963a68), (0x472638, 0xefb2d0)),
        };
        let (fill, text) = if self.dark { dark } else { light };
        (rgb(fill).into(), rgb(text).into())
    }

    /// A tag chip's vivid accent dot/border colour, matching Flumen 2.0's
    /// node map, left spines, and saved-filter dots in both palettes.
    pub fn tag_dot(&self, color: TagColor) -> Hsla {
        let (light, dark) = match color {
            TagColor::Red => (0xd64545, 0xeb6f66),
            TagColor::Orange => (0xd97a2b, 0xe89b5a),
            TagColor::Yellow => (0xc29b1d, 0xdec058),
            TagColor::Green => (0x419643, 0x6ec268),
            TagColor::Teal => (0x2b8f94, 0x58baba),
            TagColor::Blue => (0x3c70d6, 0x6b99ee),
            TagColor::Purple => (0x8652bd, 0xad7fe6),
            TagColor::Pink => (0xc94d8b, 0xe471a8),
        };
        rgb(if self.dark { dark } else { light }).into()
    }

    /// A connection's or a border's colour: the text's, or a tag chip's text
    /// colour, which reads on the canvas in both palettes, or an exact colour
    /// as it is.
    pub fn tint(&self, tint: Tint) -> Hsla {
        match tint {
            Tint::Text => self.text,
            Tint::Tag(color) => self.tag(color).1,
            Tint::Hex([r, g, b]) => rgb(u32::from_be_bytes([0, r, g, b])).into(),
        }
    }

    pub fn token(&self, token: Token) -> Hsla {
        let syntax = &self.syntax;
        match token {
            Token::Keyword => syntax.keyword,
            Token::String => syntax.string,
            Token::Comment => syntax.comment,
            Token::Number => syntax.number,
            Token::Type => syntax.type_,
            Token::Function => syntax.function,
            Token::Constant => syntax.constant,
            Token::Operator => syntax.operator,
            Token::Punctuation => syntax.punctuation,
        }
    }

    /// Sets the palette before the first window opens, so the first frame
    /// already has the right colors.
    pub fn init(forced: Option<WindowAppearance>, cx: &mut App) {
        if let Some(forced) = forced {
            let _ = FORCED.set(forced);
        }
        cx.set_global(Theme::for_appearance(cx.window_appearance()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast of two opaque colours.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let lum = |c: Hsla| {
            let rgb = c.to_rgb();
            let lin = |v: f32| match v <= 0.039_28 {
                true => v / 12.92,
                false => ((v + 0.055) / 1.055).powf(2.4),
            };
            0.2126 * lin(rgb.r) + 0.7152 * lin(rgb.g) + 0.0722 * lin(rgb.b)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn every_code_colour_reads_at_4_5_to_1_on_a_code_block_and_a_card() {
        for theme in [Theme::light(), Theme::dark()] {
            for token in Token::ALL {
                for (ground, name) in [(theme.code, "code"), (theme.card, "card")] {
                    let ratio = contrast(theme.token(token), ground);
                    assert!(
                        ratio >= 4.5,
                        "{} on {name} in {}: {ratio:.2}",
                        token.name(),
                        if theme.dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    #[test]
    fn the_appearance_setting_wins_over_windows_and_the_theme_flag_over_it() {
        let (light, dark) = (WindowAppearance::Light, WindowAppearance::Dark);
        let picked: Vec<_> = Appearance::ALL
            .into_iter()
            .flat_map(|choice| {
                [
                    choice.resolve(None, light),
                    choice.resolve(None, dark),
                    choice.resolve(Some(light), dark),
                ]
            })
            .collect();
        assert_eq!(
            picked,
            vec![light, dark, light, light, light, light, dark, dark, light]
        );
    }

    #[test]
    fn the_saved_appearance_reads_back_and_anything_else_is_system() {
        for choice in Appearance::ALL {
            let text = serde_json::json!({ "appearance": choice.key() }).to_string();
            assert_eq!(Appearance::read(Some(text.as_bytes())), choice);
        }
        for text in [
            None,
            Some(&b"not json"[..]),
            Some(br#"{"appearance":"blue"}"#),
        ] {
            assert_eq!(Appearance::read(text), Appearance::System);
        }
    }

    #[test]
    fn each_writer_of_appearance_json_keeps_the_other_setting() {
        let file = merged(None, "appearance", "dark");
        let file = merged(Some(file.as_bytes()), "toolbar", "ribbon");
        assert_eq!(Appearance::read(Some(file.as_bytes())), Appearance::Dark);
        assert_eq!(
            ToolbarStyle::read(Some(file.as_bytes())),
            ToolbarStyle::Ribbon
        );
        let file = merged(Some(file.as_bytes()), "appearance", "light");
        assert_eq!(Appearance::read(Some(file.as_bytes())), Appearance::Light);
        assert_eq!(
            ToolbarStyle::read(Some(file.as_bytes())),
            ToolbarStyle::Ribbon
        );
        let file = merged(Some(file.as_bytes()), "toolbar", "dock");
        assert_eq!(Appearance::read(Some(file.as_bytes())), Appearance::Light);
        assert_eq!(
            ToolbarStyle::read(Some(file.as_bytes())),
            ToolbarStyle::Dock
        );
        // A key a later build adds survives both writers too.
        let file = merged(Some(br#"{"later":1}"#), "toolbar", "ribbon");
        let file = merged(Some(file.as_bytes()), "appearance", "dark");
        assert!(file.contains(r#""later":1"#));
    }

    #[test]
    fn the_saved_accent_reads_back_keeps_the_others_and_defaults_to_red() {
        let file = merged(None, "appearance", "dark");
        let file = merged(Some(file.as_bytes()), "accent", "blue");
        assert_eq!(Accent::read(Some(file.as_bytes())), Accent::Blue);
        assert_eq!(Appearance::read(Some(file.as_bytes())), Appearance::Dark);
        for text in [None, Some(&b"not json"[..]), Some(br#"{"accent":"green"}"#)] {
            assert_eq!(Accent::read(text), Accent::Red);
        }
    }

    #[test]
    fn an_accent_changes_only_its_colours_and_picks_its_icon() {
        for base in [Theme::light(), Theme::dark()] {
            assert!(base.with_accent(Accent::Red) == base);
            let blue = base.with_accent(Accent::Blue);
            assert_ne!(blue.accent, base.accent);
            assert_eq!(blue.background, base.background);
            assert_eq!(blue.text, base.text);
            assert_eq!(blue.border, base.border);
            assert_eq!(blue.warning, base.warning);
            assert_eq!(blue.icon_index(), base.icon_index() + 2);
        }
        assert_eq!(Theme::light().icon_index(), 0);
        assert_eq!(Theme::dark().icon_index(), 1);
    }

    #[test]
    fn a_lost_appearance_file_costs_only_the_settings() {
        for text in [None, Some(&b"not json"[..]), Some(b"[1,2]")] {
            let file = merged(text, "toolbar", "ribbon");
            assert_eq!(
                ToolbarStyle::read(Some(file.as_bytes())),
                ToolbarStyle::Ribbon
            );
            assert_eq!(Appearance::read(Some(file.as_bytes())), Appearance::System);
            assert_eq!(ToolbarStyle::read(text), ToolbarStyle::Dock);
        }
    }
}
