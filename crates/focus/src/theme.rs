use std::sync::OnceLock;

use focus_model::{InkColor, TagColor, Tint};
use gpui::{App, Global, Hsla, WindowAppearance, rgb, rgba};

use crate::highlight::Token;

/// Set by `--theme`. It wins over the Windows setting for the app's life.
static FORCED: OnceLock<WindowAppearance> = OnceLock::new();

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
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    /// Text and glyphs on an `accent` fill.
    pub on_accent: Hsla,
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
}

impl Global for Theme {}

impl Theme {
    pub fn for_appearance(appearance: WindowAppearance) -> Theme {
        match FORCED.get().copied().unwrap_or(appearance) {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme {
                background: rgb(0xfafaf9).into(),
                desk: rgb(0xe7e5e2).into(),
                chrome: rgb(0xf2f1ef).into(),
                surface: rgb(0xffffff).into(),
                hover: rgba(0x1c19170d).into(),
                selected: rgba(0x1c191714).into(),
                border: rgb(0xe4e2df).into(),
                card: rgb(0xfaf9f7).into(),
                text: rgb(0x292524).into(),
                muted: rgb(0x78716c).into(),
                accent: rgb(0x3563c9).into(),
                on_accent: rgb(0xffffff).into(),
                selection: rgba(0x3563c933).into(),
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
                },
                dark: false,
            },
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme {
                background: rgb(0x1c1b1a).into(),
                desk: rgb(0x161514).into(),
                chrome: rgb(0x242321).into(),
                surface: rgb(0x2b2a28).into(),
                hover: rgba(0xffffff0f).into(),
                selected: rgba(0xffffff1a).into(),
                border: rgb(0x3a3836).into(),
                card: rgb(0x302f2d).into(),
                text: rgb(0xe7e5e4).into(),
                muted: rgb(0xa8a29e).into(),
                accent: rgb(0x8aa9f0).into(),
                on_accent: rgb(0x1c1b1a).into(),
                selection: rgba(0x8aa9f044).into(),
                warning: rgb(0x3d2a0c).into(),
                warning_text: rgb(0xf6dca0).into(),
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
                },
                dark: true,
            },
        }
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

    /// A connection's or a border's colour: the text's, or a tag chip's text
    /// colour, which reads on the canvas in both palettes.
    pub fn tint(&self, tint: Tint) -> Hsla {
        match tint {
            Tint::Text => self.text,
            Tint::Tag(color) => self.tag(color).1,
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
