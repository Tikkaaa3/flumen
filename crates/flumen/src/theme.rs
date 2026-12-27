use crate::i18n::tr;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use flumen_model::{InkColor, TagColor, Tint};
use gpui::{App, BoxShadow, Global, Hsla, WindowAppearance, point, px, rgb, rgba};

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
            Appearance::System => tr("System"),
            Appearance::Light => tr("Light"),
            Appearance::Dark => tr("Dark"),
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
/// buttons that start things, links and the focus ring. Indigo is the
/// default. The logo keeps its own colours.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Accent {
    #[default]
    Indigo,
    Violet,
    Rose,
    Amber,
    Teal,
}

/// The Accent setting, as `Accent::ALL`'s index.
static ACCENT: AtomicU8 = AtomicU8::new(0);

/// Each accent's colours in the light and the dark palette, as the design
/// gives them: the solid fill, the text and icons on that fill, and the
/// accent as ink (links, a selected row's icon) on the surfaces.
pub struct AccentColors {
    pub solid: u32,
    pub on_solid: u32,
    pub ink: u32,
}

impl Accent {
    pub const ALL: [Accent; 5] = [
        Accent::Indigo,
        Accent::Violet,
        Accent::Rose,
        Accent::Amber,
        Accent::Teal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Accent::Indigo => tr("Indigo"),
            Accent::Violet => tr("Violet"),
            Accent::Rose => tr("Rose"),
            Accent::Amber => tr("Amber"),
            Accent::Teal => tr("Teal"),
        }
    }

    /// The name saved in `appearance.json`.
    fn key(self) -> &'static str {
        match self {
            Accent::Indigo => "indigo",
            Accent::Violet => "violet",
            Accent::Rose => "rose",
            Accent::Amber => "amber",
            Accent::Teal => "teal",
        }
    }

    /// A saved name, the two earlier accents included: `red` reads as
    /// Rose and `blue` as Indigo.
    fn from_key(key: &str) -> Option<Accent> {
        match key {
            "red" => Some(Accent::Rose),
            "blue" => Some(Accent::Indigo),
            key => Accent::ALL.into_iter().find(|each| each.key() == key),
        }
    }

    /// The setting `appearance.json`'s text holds, Indigo when it holds none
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

    /// This accent's colours in the light (`dark` false) or dark palette.
    pub const fn colors(self, dark: bool) -> AccentColors {
        let (solid, on_solid, ink) = match (self, dark) {
            (Accent::Indigo, false) => (0x4057d8, 0xffffff, 0x3549c2),
            (Accent::Indigo, true) => (0x93a6ff, 0x0f1220, 0xa9b8ff),
            (Accent::Violet, false) => (0x7a4bd8, 0xffffff, 0x6a3cc6),
            (Accent::Violet, true) => (0xb79cff, 0x140f24, 0xc4adff),
            (Accent::Rose, false) => (0xc9375b, 0xffffff, 0xb82d50),
            (Accent::Rose, true) => (0xff8fa8, 0x240d14, 0xffa3b7),
            (Accent::Amber, false) => (0xa45f00, 0xffffff, 0x8f5200),
            (Accent::Amber, true) => (0xf3b350, 0x211503, 0xf6c170),
            (Accent::Teal, false) => (0x0b7c70, 0xffffff, 0x0a6d63),
            (Accent::Teal, true) => (0x4ed3c2, 0x04201c, 0x6adccd),
        };
        AccentColors {
            solid,
            on_solid,
            ink,
        }
    }

    /// Whether the app's icon, the tray's and the notifications' pictures
    /// take their warm set, as the earlier red accent's did: Rose and Amber.
    pub fn warm(self) -> bool {
        matches!(self, Accent::Rose | Accent::Amber)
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
/// saved, as `language` does the Language setting.
pub fn load_appearance(
    path: PathBuf,
    toolbar: Option<ToolbarStyle>,
    language: Option<crate::i18n::Choice>,
) {
    let text = std::fs::read(&path).ok();
    crate::i18n::load(text.as_deref(), language);
    crate::voice::load(text.as_deref());
    let choice = Appearance::read(text.as_deref());
    CHOSEN.store(choice as u8, Ordering::Relaxed);
    ACCENT.store(Accent::read(text.as_deref()) as u8, Ordering::Relaxed);
    let style = toolbar.unwrap_or_else(|| ToolbarStyle::read(text.as_deref()));
    TOOLBAR.store(style as u8, Ordering::Relaxed);
    SYSTEM_CURSORS.store(reads_system_cursors(text.as_deref()), Ordering::Relaxed);
    crate::looks::load(text.as_deref());
    let _ = SAVED_AT.set(path);
}

/// Saves the Appearance setting and redraws every window in it.
pub fn set_appearance(choice: Appearance, cx: &mut App) {
    if choice == appearance() {
        return;
    }
    CHOSEN.store(choice as u8, Ordering::Relaxed);
    save("appearance", choice.key());
    // First, so what the system says below is its own look again when the
    // choice goes back to System.
    tell_system(cx);
    cx.set_global(Theme::for_appearance(cx.window_appearance()));
    cx.refresh_windows();
}

/// Has a Mac draw its own parts in Flumen's look: the title bar that slides in
/// over a full screen, and the dialogs. Windows ignores it.
fn tell_system(cx: &App) {
    cx.set_window_appearance(match (FORCED.get().copied(), appearance()) {
        (None, Appearance::System) => None,
        (forced, chosen) => Some(chosen.resolve(forced, WindowAppearance::Light)),
    });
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
            ToolbarStyle::Dock => tr("Dock"),
            ToolbarStyle::Ribbon => tr("Ribbon"),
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

/// The Cursors setting: the system's instead of Flumen's own.
static SYSTEM_CURSORS: AtomicBool = AtomicBool::new(false);

/// Whether the system's cursors show over Flumen's windows.
pub fn system_cursors() -> bool {
    SYSTEM_CURSORS.load(Ordering::Relaxed)
}

/// Saves the Cursors setting. The next move of the pointer shows it.
pub fn set_system_cursors(on: bool, cx: &mut App) {
    if on == system_cursors() {
        return;
    }
    SYSTEM_CURSORS.store(on, Ordering::Relaxed);
    save("cursors", if on { "system" } else { "flumen" });
    crate::platform::cursors_changed();
    cx.refresh_windows();
}

/// The setting `appearance.json`'s text holds, Flumen's when it holds none
/// or the file is unreadable.
fn reads_system_cursors(text: Option<&[u8]>) -> bool {
    text.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
        .is_some_and(|value| value.get("cursors").and_then(|v| v.as_str()) == Some("system"))
}

/// Writes one setting into `appearance.json`, keeping every other key the
/// file holds, so the appearance and the toolbar never undo each other.
/// The Language and Voice settings and the Focus page's look are saved here
/// too, from `i18n`, `voice` and `looks`.
pub fn save_setting(key: &str, value: &str) {
    save(key, value);
}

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
///
/// The design's tokens, by what they are for:
///
/// - Surfaces: `chrome` (the rail, the notes bar, the tab strip), `sheet`
///   (the note or view, the open tab), `raised` (menus, the Dock, cards,
///   dialogs), `well` and `well_2` (tracks, insets, a lane).
/// - Lines: `line` (hairlines, a sheet's edge), `line_2` (a field's frame,
///   a separator that must show).
/// - Ink: `ink`, `ink_2`, `ink_3` for text and icons, strongest first;
///   `ink_4` is decoration only, never text.
/// - States: `hover` and `press` fills over any surface; `accent_soft`
///   (the accent at 13%) for what is selected, `accent_soft_2` (20%) for a
///   stronger one, `ring` (55%) for the focus ring.
/// - `shadow(1..=3)`, `scrim` behind a dialog, `tip_bg` and `tip_ink` for
///   tooltips and toasts.
///
/// The names from before the redesign stay where their meaning holds:
/// `background` is the sheet, `text` is `ink`, `muted` and `faint` are
/// `ink_3`, `border` and `edge` are `line`, `surface` is `raised`,
/// `selected` is `press`, `link` is `accent_ink`.
#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    /// The sheet a note or view sits on.
    pub background: Hsla,
    /// Under the sheets of a Pages Space, darker than the sheet.
    pub desk: Hsla,
    /// The rail, the notes bar and the tab strip.
    pub chrome: Hsla,
    /// What lifts off the sheet: dialogs, buttons, a card. As `raised`.
    pub surface: Hsla,
    pub hover: Hsla,
    /// A pressed control, or one whose menu is open: as `press`.
    pub selected: Hsla,
    /// Hairlines: as `line`.
    pub border: Hsla,
    /// A flashcard's fill, a shade off `surface` and fainter than a code
    /// block's.
    pub card: Hsla,
    /// A code block's fill, a shade off the sheet so it never reads as a
    /// hole in the page, and the language chip on it.
    pub code: Hsla,
    /// The hairline around a code block.
    pub code_border: Hsla,
    /// A board column: a shade off `background` so it reads as a lane.
    pub lane: Hsla,
    /// A card on a board column.
    pub lane_card: Hsla,
    /// Body text and strong icons: as `ink`.
    pub text: Hsla,
    /// Quiet text and idle icons: as `ink_3`.
    pub muted: Hsla,
    pub accent: Hsla,
    /// Text and glyphs on an `accent` fill.
    pub on_accent: Hsla,
    /// The accent at 13% over whatever is under it: what is selected.
    pub accent_soft: Hsla,
    /// Links: as `accent_ink`.
    pub link: Hsla,
    /// What floats over a note: menus, the Dock, cards and dialogs.
    pub raised: Hsla,
    /// The frame around a note page's sheet: as `line`.
    pub sheet_border: Hsla,
    /// The hairline between two idle tabs: as `line_2`.
    pub tab_stroke: Hsla,
    /// Quieter text, still readable: as `ink_3`.
    pub faint: Hsla,
    /// The hairline where the sheet meets the chrome: as `line`.
    pub edge: Hsla,
    /// Selected text: the accent at 20%.
    pub selection: Hsla,
    pub warning: Hsla,
    pub warning_text: Hsla,
    /// Ink colours besides `InkColor::Ink`, which is `text`.
    pub ink_red: Hsla,
    pub ink_blue: Hsla,
    pub ink_green: Hsla,
    /// Code tokens on a code block's `code`, each at least 4.5:1 against
    /// it. Calm: low saturation, close to the text's weight.
    pub syntax: Syntax,
    /// Whether this is the dark palette, which the tag colours follow.
    pub dark: bool,
    /// The Accent setting this palette was made with, which the app's
    /// icons follow.
    pub hue: Accent,

    // ---- The redesign's tokens -------------------------------------------
    /// The note or view's own surface, and the open tab.
    pub sheet: Hsla,
    /// A track or an inset: a segmented control's track, a progress bar.
    pub well: Hsla,
    /// A fainter inset: a key cap, a board lane, a table's head.
    pub well_2: Hsla,
    /// A segmented control's picked option: the raised surface in the light
    /// palette, a lighter step than the well in the dark one.
    pub segment: Hsla,
    pub line: Hsla,
    pub line_2: Hsla,
    pub ink: Hsla,
    pub ink_2: Hsla,
    pub ink_3: Hsla,
    /// Decoration only, never text: a disabled glyph's ghost, a guide line.
    pub ink_4: Hsla,
    pub press: Hsla,
    /// The accent as text and icons on the surfaces.
    pub accent_ink: Hsla,
    /// The accent at 20%: a stronger selection.
    pub accent_soft_2: Hsla,
    /// The focus ring: the accent at 55%.
    pub ring: Hsla,
    /// Behind a dialog or the finder.
    pub scrim: Hsla,
    /// A highlight mark behind text.
    pub mark: Hsla,
    pub danger: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    /// A tooltip's and a toast's fill and text: dark in the light palette,
    /// light in the dark one.
    pub tip_bg: Hsla,
    pub tip_ink: Hsla,
    /// A button over a picture, as a cover's: dark glass with white text,
    /// the same in both palettes.
    pub glass: Hsla,
    pub on_glass: Hsla,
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

/// The design's bright swatches for the named colours, as its colour card
/// lists them after the ink: red, orange, yellow, green, teal, blue,
/// violet, and pink. Text, boxes, borders, connections, and pens share
/// them, in both palettes.
pub fn swatch(color: TagColor) -> u32 {
    match color {
        TagColor::Red => 0xe05255,
        TagColor::Orange => 0xf38834,
        TagColor::Yellow => 0xe6b222,
        TagColor::Green => 0x49ac66,
        TagColor::Teal => 0x19a6a0,
        TagColor::Blue => 0x416ee0,
        TagColor::Purple => 0x9663df,
        TagColor::Pink => 0xdb5e9f,
    }
}

/// The Windows close button's red under the pointer, the same in both
/// palettes, with white on it.
const CLOSE_HOVER: u32 = 0xd1343b;

/// The knob of a switch, white on its track in both palettes while off.
const KNOB: u32 = 0xffffff;

impl Theme {
    /// The Flumen light palette: paper sheets on a cool grey chrome, as the
    /// redesign gives it, with the Indigo accent.
    pub fn light() -> Theme {
        let (ink, ink_3) = (rgb(0x181b26).into(), rgb(0x596174).into());
        let (line, line_2) = (rgb(0xe3e6ee).into(), rgb(0xcdd2de).into());
        let (sheet, raised) = (rgb(0xffffff).into(), rgb(0xffffff).into());
        let press = rgba(0x1820421c).into();
        Theme {
            background: sheet,
            desk: rgb(0xf2f3f7).into(),
            chrome: rgb(0xf2f3f7).into(),
            surface: raised,
            hover: rgba(0x1820420f).into(),
            selected: press,
            border: line,
            card: rgb(0xf6f7fa).into(),
            code: rgb(0xf4f5f9).into(),
            code_border: line,
            lane: rgb(0xf6f7fa).into(),
            lane_card: raised,
            text: ink,
            muted: ink_3,
            accent: rgb(0x4057d8).into(),
            on_accent: rgb(0xffffff).into(),
            accent_soft: rgba(0x4057d821).into(),
            link: rgb(0x3549c2).into(),
            raised,
            sheet_border: line,
            tab_stroke: line_2,
            faint: ink_3,
            edge: line,
            selection: rgba(0x4057d833).into(),
            warning: rgb(0xfdf0d5).into(),
            warning_text: rgb(0x6b3d0a).into(),
            ink_red: rgb(0xc4302b).into(),
            ink_blue: rgb(0x1f4fbf).into(),
            ink_green: rgb(0x2f7d32).into(),
            syntax: Syntax {
                keyword: rgb(0x8a3a9e).into(),
                string: rgb(0x2e6b3a).into(),
                comment: rgb(0x6c655f).into(),
                number: rgb(0x9c4c16).into(),
                type_: rgb(0x1d6b78).into(),
                function: rgb(0x2b5aa8).into(),
                constant: rgb(0xa8402e).into(),
                operator: rgb(0x9a3f66).into(),
                punctuation: rgb(0x58626c).into(),
            },
            dark: false,
            hue: Accent::Indigo,
            sheet,
            well: rgb(0xeceef4).into(),
            well_2: rgb(0xf6f7fa).into(),
            segment: raised,
            line,
            line_2,
            ink,
            ink_2: rgb(0x474e62).into(),
            ink_3,
            ink_4: rgb(0xa0a7b8).into(),
            press,
            accent_ink: rgb(0x3549c2).into(),
            accent_soft_2: rgba(0x4057d833).into(),
            ring: rgba(0x4057d8e6).into(),
            scrim: rgba(0x14182829).into(),
            mark: rgb(0xffe9a8).into(),
            danger: rgb(0xc23535).into(),
            ok: rgb(0x0f7a5c).into(),
            warn: rgb(0x9a5b00).into(),
            tip_bg: rgb(0x1d2130).into(),
            tip_ink: rgb(0xf2f4fa).into(),
            glass: rgba(0x1014289c).into(),
            on_glass: rgb(0xffffff).into(),
        }
        .with_accent(Accent::Indigo)
    }

    /// The Flumen dark palette: three real steps, the chrome darkest, the
    /// sheet a step up and what is raised a step above that, with the
    /// Indigo accent.
    pub fn dark() -> Theme {
        let (ink, ink_3) = (rgb(0xeceef5).into(), rgb(0xa2aabd).into());
        let (line, line_2) = (rgb(0x2a2d39).into(), rgb(0x3c4152).into());
        let (sheet, raised) = (rgb(0x1a1c24).into(), rgb(0x232631).into());
        let press = rgba(0xd2dcff21).into();
        Theme {
            background: sheet,
            desk: rgb(0x121419).into(),
            chrome: rgb(0x121419).into(),
            surface: raised,
            hover: rgba(0xd2dcff12).into(),
            selected: press,
            border: line,
            card: rgb(0x1f222b).into(),
            code: rgb(0x20232d).into(),
            code_border: line,
            lane: rgb(0x1f222b).into(),
            lane_card: raised,
            text: ink,
            muted: ink_3,
            accent: rgb(0x93a6ff).into(),
            on_accent: rgb(0x0f1220).into(),
            accent_soft: rgba(0x93a6ff21).into(),
            link: rgb(0xa9b8ff).into(),
            raised,
            sheet_border: line,
            tab_stroke: line_2,
            faint: ink_3,
            edge: line,
            selection: rgba(0x93a6ff33).into(),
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
                punctuation: rgb(0x949daa).into(),
            },
            dark: true,
            hue: Accent::Indigo,
            sheet,
            well: rgb(0x262a36).into(),
            well_2: rgb(0x1f222b).into(),
            segment: rgb(0x343949).into(),
            line,
            line_2,
            ink,
            ink_2: rgb(0xb9bfce).into(),
            ink_3,
            ink_4: rgb(0x5f6679).into(),
            press,
            accent_ink: rgb(0xa9b8ff).into(),
            accent_soft_2: rgba(0x93a6ff33).into(),
            ring: rgba(0x93a6ffe6).into(),
            scrim: rgba(0x0000006b).into(),
            mark: rgba(0xf5b7554d).into(),
            danger: rgb(0xff938b).into(),
            ok: rgb(0x58d6ae).into(),
            warn: rgb(0xf5b755).into(),
            tip_bg: rgb(0xeceef5).into(),
            tip_ink: rgb(0x14161d).into(),
            glass: rgba(0x1014289c).into(),
            on_glass: rgb(0xffffff).into(),
        }
        .with_accent(Accent::Indigo)
    }

    /// This palette with `accent`'s colours. The greys stay the same; only
    /// the accent, what sits on it, its fills, the ring, the selection and
    /// links change.
    pub fn with_accent(self, accent: Accent) -> Theme {
        let colors = accent.colors(self.dark);
        let solid: Hsla = rgb(colors.solid).into();
        let ink: Hsla = rgb(colors.ink).into();
        Theme {
            accent: solid,
            on_accent: rgb(colors.on_solid).into(),
            accent_soft: solid.opacity(0.13),
            accent_soft_2: solid.opacity(0.20),
            ring: solid.opacity(0.9),
            selection: solid.opacity(0.20),
            link: ink,
            accent_ink: ink,
            hue: accent,
            ..self
        }
    }

    /// The design's three shadows: `1` a resting card or button (a hairline
    /// and a soft drop), `2` the Dock, a hover card, a popover, `3` a menu,
    /// a dialog, the finder.
    pub fn shadow(&self, level: u8) -> Vec<BoxShadow> {
        let drop = |y: f32, blur: f32, spread: f32, color: u32| BoxShadow {
            color: rgba(color).into(),
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        };
        let ring = |color: u32| drop(0., 0., 1., color);
        match (self.dark, level) {
            (false, 0 | 1) => vec![drop(1., 2., 0., 0x141a3212), ring(0x141a3212)],
            (false, 2) => vec![drop(8., 22., -6., 0x141a322e), ring(0x141a3214)],
            (false, _) => vec![drop(22., 56., -12., 0x141a324d), ring(0x141a3214)],
            (true, 0 | 1) => vec![ring(0xffffff12)],
            (true, 2) => vec![drop(10., 26., -6., 0x0000008c), ring(0xffffff17)],
            (true, _) => vec![drop(24., 60., -12., 0x000000b3), ring(0xffffff1a)],
        }
    }

    /// A primary button's lift: a soft drop under it and a light edge on
    /// its top, over the accent fill.
    pub fn primary_lift(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: rgba(0x141a322e).into(),
                offset: point(px(0.), px(1.)),
                blur_radius: px(2.),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: rgba(0xffffff29).into(),
                offset: point(px(0.), px(1.)),
                blur_radius: px(0.),
                spread_radius: px(0.),
                inset: true,
            },
        ]
    }

    /// The focus ring, drawn inside a control's edge so it moves nothing
    /// and never paints under a control with no fill of its own. On a
    /// control filled with the accent the ring is the fill's own colour, so
    /// a line in `on_accent` runs inside it.
    pub fn focus_ring(&self) -> Vec<BoxShadow> {
        let line = |color, width| BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(width),
            inset: true,
        };
        vec![line(self.on_accent, 3.), line(self.ring, 2.)]
    }

    /// `color` mixed into `base` by `amount` (0 is `base`), as the design's
    /// `color-mix` hover fills: a button's surface toward the ink.
    pub fn mix(base: Hsla, color: Hsla, amount: f32) -> Hsla {
        let (a, b) = (base.to_rgb(), color.to_rgb());
        let t = amount.clamp(0., 1.);
        gpui::Rgba {
            r: a.r + (b.r - a.r) * t,
            g: a.g + (b.g - a.g) * t,
            b: a.b + (b.b - a.b) * t,
            a: a.a + (b.a - a.a) * t,
        }
        .into()
    }

    /// This palette for controls drawn straight on a picture, as a page's
    /// bar over its cover. On a dark picture (`light` false): words and
    /// icons in `on_glass`, the hover and pressed fills as `glass`. On a
    /// light one: the light palette's dark inks in either palette, since
    /// the picture decides, with a light hover fill. The sheet's own
    /// colours stay.
    pub fn over_picture(&self, light: bool) -> Theme {
        let (ink, ink_2, fill) = match light {
            true => {
                let paper = Theme::light();
                (paper.ink, paper.ink_2, rgba(0xffffff8c).into())
            }
            false => (self.on_glass, self.on_glass, self.glass),
        };
        Theme {
            text: ink,
            muted: ink,
            faint: ink_2,
            ink,
            ink_2,
            // Idle icons in full ink: their thin strokes and the `...`'s
            // dots draw lighter than their colour.
            ink_3: ink,
            ink_4: ink_2.opacity(0.5),
            link: ink,
            accent_ink: ink,
            hover: fill,
            press: fill,
            selected: fill,
            border: ink.opacity(0.3),
            edge: ink.opacity(0.3),
            line: ink.opacity(0.3),
            line_2: ink.opacity(0.2),
            ..*self
        }
    }

    /// The shade at the top of a cover where the picture behind the page's
    /// bar is dark or mid: black at 45%, so the bar's white controls read.
    pub fn cover_shade(&self) -> Hsla {
        rgba(0x00000073).into()
    }

    /// The scrim at the top of a cover where the picture behind the bar is
    /// light: white at 30%, under the bar's dark controls.
    pub fn cover_scrim(&self) -> Hsla {
        rgba(0xffffff4d).into()
    }

    /// The logo's spectrum at `u`, from 0 at its left end to 1 at its
    /// right: the deeper set on the light palette, the brighter on the
    /// dark. Only the Focus progress line and the companion's ring use it.
    pub fn spectrum(&self, u: f32) -> Hsla {
        let [r, g, b] = crate::platform::spectrum(u, !self.dark);
        gpui::Rgba {
            r: r / 255.,
            g: g / 255.,
            b: b / 255.,
            a: 1.,
        }
        .into()
    }

    /// The Windows close button's fill under the pointer.
    pub fn close_hover(&self) -> Hsla {
        rgb(CLOSE_HOVER).into()
    }

    /// A switch's knob: white, or the text on the accent while on.
    pub fn knob(&self, on: bool) -> Hsla {
        match on {
            true => self.on_accent,
            false => rgb(KNOB).into(),
        }
    }

    /// The shadow under a switch's knob.
    pub fn knob_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: rgba(0x00000040).into(),
            offset: point(px(0.), px(1.)),
            blur_radius: px(2.),
            spread_radius: px(0.),
            inset: false,
        }]
    }

    /// Which of the four app icons suits this palette: `0` light warm, `1`
    /// dark warm, `2` light cool, `3` dark cool, in the order build.rs
    /// embeds them (resource IDs `1` to `4`). Rose and Amber take the warm
    /// set the red accent had; the others take the cool one.
    pub fn icon_index(&self) -> u8 {
        u8::from(self.dark) + if self.hue.warm() { 0 } else { 2 }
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

    /// A tag chip's vivid accent dot/border colour, matching Flumen's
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

    /// A text colour's, a box's, a border's, a connection's, or a pen's
    /// colour: the text's, or one of the design's bright swatches, the same
    /// in both palettes, or an exact colour as it is.
    pub fn tint(&self, tint: Tint) -> Hsla {
        match tint {
            Tint::Text => self.text,
            Tint::Tag(color) => rgb(swatch(color)).into(),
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
        crate::ui::init_faces(cx);
        tell_system(cx);
        cx.set_global(Theme::for_appearance(cx.window_appearance()));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// WCAG's contrast of two opaque colours.
    pub(crate) fn contrast(a: Hsla, b: Hsla) -> f32 {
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
    fn the_cursors_are_flumens_until_the_setting_says_otherwise() {
        assert!(!reads_system_cursors(None));
        let file = merged(None, "appearance", "dark");
        assert!(!reads_system_cursors(Some(file.as_bytes())));
        let file = merged(Some(file.as_bytes()), "cursors", "system");
        assert!(reads_system_cursors(Some(file.as_bytes())));
        assert_eq!(Appearance::read(Some(file.as_bytes())), Appearance::Dark);
        let file = merged(Some(file.as_bytes()), "cursors", "flumen");
        assert!(!reads_system_cursors(Some(file.as_bytes())));
    }

    #[test]
    fn the_saved_accent_reads_back_keeps_the_others_and_defaults_to_indigo() {
        let file = merged(None, "appearance", "dark");
        let file = merged(Some(file.as_bytes()), "accent", "teal");
        assert_eq!(Accent::read(Some(file.as_bytes())), Accent::Teal);
        assert_eq!(Appearance::read(Some(file.as_bytes())), Appearance::Dark);
        for each in Accent::ALL {
            let file = merged(None, "accent", each.key());
            assert_eq!(Accent::read(Some(file.as_bytes())), each);
        }
        for text in [None, Some(&b"not json"[..]), Some(br#"{"accent":"green"}"#)] {
            assert_eq!(Accent::read(text), Accent::Indigo);
        }
    }

    #[test]
    fn the_two_earlier_accents_read_as_rose_and_indigo() {
        assert_eq!(Accent::read(Some(br#"{"accent":"red"}"#)), Accent::Rose);
        assert_eq!(Accent::read(Some(br#"{"accent":"blue"}"#)), Accent::Indigo);
    }

    #[test]
    fn each_accent_sits_at_its_own_index() {
        for (ix, each) in Accent::ALL.into_iter().enumerate() {
            assert_eq!(each as usize, ix);
        }
    }

    #[test]
    fn an_accent_changes_only_its_colours_and_picks_its_icon() {
        for base in [Theme::light(), Theme::dark()] {
            assert!(base.with_accent(Accent::Indigo) == base);
            let rose = base.with_accent(Accent::Rose);
            assert_ne!(rose.accent, base.accent);
            assert_eq!(rose.background, base.background);
            assert_eq!(rose.text, base.text);
            assert_eq!(rose.border, base.border);
            assert_eq!(rose.warning, base.warning);
            assert_eq!(rose.icon_index() + 2, base.icon_index());
        }
        assert_eq!(Theme::light().icon_index(), 2);
        assert_eq!(Theme::dark().icon_index(), 3);
    }

    #[test]
    fn every_accent_reads_on_its_own_fill_and_as_ink_on_the_sheet() {
        for base in [Theme::light(), Theme::dark()] {
            for each in Accent::ALL {
                let theme = base.with_accent(each);
                assert!(contrast(theme.on_accent, theme.accent) >= 4.5, "{each:?}");
                assert!(contrast(theme.accent_ink, theme.sheet) >= 4.5, "{each:?}");
            }
        }
    }

    #[test]
    fn the_ink_levels_read_on_every_surface() {
        for theme in [Theme::light(), Theme::dark()] {
            for ground in [theme.chrome, theme.sheet, theme.raised] {
                assert!(contrast(theme.ink, ground) >= 7.);
                assert!(contrast(theme.ink_2, ground) >= 4.5);
                assert!(contrast(theme.ink_3, ground) >= 4.5);
            }
        }
    }

    /// `top`, which may be see-through, painted over the opaque `ground`.
    fn over(top: Hsla, ground: Hsla) -> Hsla {
        Theme::mix(ground, top.opacity(1. / top.a), top.a).opacity(1.)
    }

    /// Every palette a person can choose, with its name.
    fn palettes() -> Vec<(String, Theme)> {
        [Theme::light(), Theme::dark()]
            .into_iter()
            .flat_map(|base| {
                Accent::ALL.map(|accent| {
                    let shade = if base.dark { "dark" } else { "light" };
                    (format!("{accent:?} {shade}"), base.with_accent(accent))
                })
            })
            .collect()
    }

    #[test]
    fn muted_text_reads_on_a_field_and_on_a_hovered_or_selected_row() {
        for (name, theme) in palettes() {
            for (at, ground) in [
                ("chrome", theme.chrome),
                ("sheet", theme.sheet),
                ("raised", theme.raised),
            ] {
                for (row, fill) in [
                    ("hovered", theme.hover),
                    ("selected", theme.selected),
                    ("accent", theme.accent_soft),
                ] {
                    let ratio = contrast(theme.ink_3, over(fill, ground));
                    assert!(ratio >= 4.5, "{name}, {row} on {at}: {ratio:.2}");
                }
            }
            let ratio = contrast(theme.ink_3, theme.well);
            assert!(ratio >= 4.5, "{name}, a field: {ratio:.2}");
        }
    }

    #[test]
    fn the_focus_ring_shows_on_every_surface_and_on_an_accent_button() {
        for (name, theme) in palettes() {
            for (at, ground) in [
                ("chrome", theme.chrome),
                ("sheet", theme.sheet),
                ("raised", theme.raised),
                ("well", theme.well),
                ("a selected row", over(theme.selected, theme.chrome)),
            ] {
                let ratio = contrast(over(theme.ring, ground), ground);
                assert!(ratio >= 3., "{name}, on {at}: {ratio:.2}");
            }
            // The widest line paints first, so its last pixel stays in view.
            let ring = theme.focus_ring();
            assert!(
                ring.windows(2)
                    .all(|w| w[0].spread_radius > w[1].spread_radius)
            );
            let seen = ring
                .iter()
                .map(|line| contrast(over(line.color, theme.accent), theme.accent))
                .fold(0., f32::max);
            assert!(seen >= 3., "{name}, on an accent button: {seen:.2}");
        }
    }

    #[test]
    fn a_covers_buttons_read_over_a_white_and_a_black_picture() {
        for theme in [Theme::light(), Theme::dark()] {
            for picture in [gpui::white(), gpui::black()] {
                assert!(contrast(theme.on_glass, over(theme.glass, picture)) >= 4.5);
            }
        }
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
