use crate::i18n::tr;
use std::path::Path;

use flumen_store::OpenError;
use gpui::{
    App, Bounds, Context, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};

use crate::platform::FirstInstance;
use crate::theme::Theme;
use crate::titlebar::title_bar;

/// A small window that says why the data couldn't be opened and where it
/// lives. It writes nothing.
/// It keeps the folder's single-instance `claim` as long as it shows, so a
/// second launch wakes this one instead of opening the same data and
/// showing the same error in a second window.
pub fn open(error: OpenError, data_dir: &Path, claim: FirstInstance, cx: &mut App) {
    let (heading, detail) = describe(&error);
    // The claim lives on in the thread that hears second launches.
    let wakes = claim.wakes();
    let view = ErrorView {
        heading: heading.into(),
        detail: detail.into(),
        folder: trf!("Data folder: {folder}", folder = data_dir.display()).into(),
    };
    let bounds = Bounds::centered(None, size(px(520.), px(240.)), cx);
    let handle = cx
        .open_window(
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
    // A second launch brings this window to the front.
    cx.spawn(async move |cx| {
        while wakes.recv().await.is_ok() {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

fn describe(error: &OpenError) -> (&'static str, String) {
    match error {
        OpenError::InUse => (
            tr("Flumen is already open"),
            tr("Another Flumen window is using your data. Switch to it, or close it and open Flumen again.").into(),
        ),
        OpenError::TooNew { found, supported } => (
            tr("This data is from a newer Flumen"),
            trf!(
                "It uses data version {found}, and this Flumen reads up to version {supported}. Install the newer Flumen to open it. Nothing was changed.",
                found = found,
                supported = supported
            ),
        ),
        OpenError::Corrupt { reason } => (
            tr("Flumen can’t read its data"),
            trf!(
                "The data file looks damaged ({reason}). Flumen didn’t change it.",
                reason = reason
            ),
        ),
        OpenError::Io { reason } => (
            tr("Flumen can’t open its data folder"),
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
            .bg(theme.sheet)
            .text_color(theme.ink)
            .map(crate::ui::root_font)
            .child(title_bar("Flumen", false, window, cx, &theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(24.))
                    .child(
                        div()
                            .font_family(crate::ui::display_face())
                            .text_size(px(crate::ui::TEXT_TITLE))
                            .font_weight(crate::ui::SEMIBOLD)
                            .child(self.heading.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(crate::ui::TEXT_MD))
                            .line_height(gpui::relative(1.45))
                            .text_color(theme.ink_2)
                            .child(self.detail.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(crate::ui::TEXT_SM))
                            .text_color(theme.ink_3)
                            .child(self.folder.clone()),
                    ),
            )
    }
}
