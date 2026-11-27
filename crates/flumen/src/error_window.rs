use std::path::Path;

use flumen_store::OpenError;
use gpui::{
    App, Bounds, Context, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};

use crate::platform::UI_FONT;
use crate::theme::Theme;
use crate::titlebar::title_bar;

/// A small window that says why the data couldn't be opened and where it
/// lives. It writes nothing.
pub fn open(error: OpenError, data_dir: &Path, cx: &mut App) {
    let (heading, detail) = describe(&error);
    let view = ErrorView {
        heading: heading.into(),
        detail: detail.into(),
        folder: format!("Data folder: {}", data_dir.display()).into(),
    };
    let bounds = Bounds::centered(None, size(px(520.), px(240.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Flumen".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        |_, cx| cx.new(|_| view),
    )
    .expect("open the error window");
    cx.activate(true);
}

fn describe(error: &OpenError) -> (&'static str, String) {
    match error {
        OpenError::InUse => (
            "Flumen is already open",
            "Another Flumen window is using your data. Switch to it, or close it and open Flumen again.".into(),
        ),
        OpenError::TooNew { found, supported } => (
            "This data is from a newer Flumen",
            format!(
                "It uses data version {found}, and this Flumen reads up to version {supported}. Install the newer Flumen to open it. Nothing was changed."
            ),
        ),
        OpenError::Corrupt { reason } => (
            "Flumen can't read its data",
            format!("The data file looks damaged ({reason}). Flumen didn't change it."),
        ),
        OpenError::Io { reason } => (
            "Flumen can't open its data folder",
            format!("{reason}."),
        ),
    }
}

struct ErrorView {
    heading: SharedString,
    detail: SharedString,
    folder: SharedString,
}

impl Render for ErrorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(UI_FONT)
            .child(title_bar("Flumen", false, window, cx, &theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(24.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.heading.clone()),
                    )
                    .child(div().text_size(px(14.)).child(self.detail.clone()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child(self.folder.clone()),
                    ),
            )
    }
}
