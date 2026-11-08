use gpui::{App, Global, Hsla, WindowAppearance, rgb, rgba};

/// The palette for the current Windows light or dark setting.
#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub background: Hsla,
    pub chrome: Hsla,
    pub surface: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub selection: Hsla,
    pub warning: Hsla,
    pub warning_text: Hsla,
}

impl Global for Theme {}

impl Theme {
    pub fn for_appearance(appearance: WindowAppearance) -> Theme {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme {
                background: rgb(0xfafaf9).into(),
                chrome: rgb(0xf2f1ef).into(),
                surface: rgb(0xffffff).into(),
                hover: rgba(0x1c19170d).into(),
                selected: rgba(0x1c191714).into(),
                border: rgb(0xe4e2df).into(),
                text: rgb(0x292524).into(),
                muted: rgb(0x78716c).into(),
                accent: rgb(0x3563c9).into(),
                selection: rgba(0x3563c933).into(),
                warning: rgb(0xfdf0d5).into(),
                warning_text: rgb(0x6b3d0a).into(),
            },
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme {
                background: rgb(0x1c1b1a).into(),
                chrome: rgb(0x242321).into(),
                surface: rgb(0x2b2a28).into(),
                hover: rgba(0xffffff0f).into(),
                selected: rgba(0xffffff1a).into(),
                border: rgb(0x3a3836).into(),
                text: rgb(0xe7e5e4).into(),
                muted: rgb(0xa8a29e).into(),
                accent: rgb(0x8aa9f0).into(),
                selection: rgba(0x8aa9f044).into(),
                warning: rgb(0x3d2a0c).into(),
                warning_text: rgb(0xf6dca0).into(),
            },
        }
    }

    /// Sets the palette before the first window opens, so the first frame
    /// already has the right colors.
    pub fn init(cx: &mut App) {
        cx.set_global(Theme::for_appearance(cx.window_appearance()));
    }
}
