//! What someone listens to while they focus: a playlist's link, kept in the
//! focus timer's settings, that a button on the Focus page opens in the
//! browser, and a session too as it starts, when that is on. There is no
//! player here and no sign-in: a music service's own page or app plays it.

use flumen_model::Playlist;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    Role, Styled, Subscription, Toggled, Window, div, prelude::*, px,
};

use crate::i18n::{tr, tx};
use crate::keys;
use crate::replay::probe;
use crate::settings::{detail_text, group, setting_row};
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Edited, Submitted, TextField, on_left};
use crate::theme::Theme;

/// How wide the link's field is.
const FIELD_W: f32 = 260.;

/// Opens the playlist, if there is one, in the browser or in the app the
/// system gives such links to.
pub fn open(library: &Entity<AppLibrary>, cx: &App) {
    if let Some(link) = library.read(cx).playlist().link() {
        crate::editor::open_web(link, cx);
    }
}

/// Opens the playlist as a session starts, when that is on.
pub fn session_started(library: &Entity<AppLibrary>, cx: &App) {
    if library.read(cx).playlist().with_sessions() {
        open(library, cx);
    }
}

/// The playlist's group in the focus timer's settings.
pub struct PlaylistSettings {
    library: Entity<AppLibrary>,
    field: Entity<TextField>,
    /// Whether what was typed isn't a web address, which the row says until
    /// it is changed.
    refused: bool,
    _subscriptions: Vec<Subscription>,
}

impl PlaylistSettings {
    /// `page` takes the keys back when Escape leaves the field.
    pub fn new(
        library: Entity<AppLibrary>,
        page: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            TextField::new(tx("Paste a link"), cx)
                .named(tx("Playlist link"))
                .in_bar(14., 20.)
        });
        let subscriptions = vec![
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.subscribe(&field, |page, _, _: &Edited, cx| {
                page.refused = false;
                cx.notify();
            }),
            // Enter leaves the keys in the field: a refused link is typed
            // over, and Tab goes on to the switch.
            cx.subscribe_in(&field, window, |page, field, _: &Submitted, window, cx| {
                page.save(cx);
                window.focus(&field.focus_handle(cx), cx);
            }),
            cx.subscribe_in(&field, window, move |this, _, _: &Cancelled, window, cx| {
                this.show_kept(cx);
                window.focus(&page, cx);
            }),
            // Leaving the field keeps what was pasted, as Enter does.
            on_left(&field, window, cx, |page, _, cx| page.save(cx)),
        ];
        let mut page = PlaylistSettings {
            library,
            field,
            refused: false,
            _subscriptions: subscriptions,
        };
        page.show_kept(cx);
        page
    }

    /// Whether the keys are in the field, where `Escape` belongs to it.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    /// Puts the kept link back in the field.
    fn show_kept(&mut self, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let kept = library.playlist().link().map(|url| url.as_str().to_owned());
        self.field.update(cx, |field, cx| {
            field.set_text(kept.as_deref().unwrap_or_default(), cx)
        });
        self.refused = false;
        cx.notify();
    }

    /// Keeps the typed link, or none when the field is empty. Anything else
    /// stays in the field, and the row says what it takes.
    fn save(&mut self, cx: &mut Context<Self>) {
        let typed = self.field.read(cx).text().trim().to_owned();
        let link = Playlist::address(&typed);
        if link.is_none() && !typed.is_empty() {
            self.refused = true;
            cx.notify();
            return;
        }
        self.library.update(cx, |library, cx| {
            let with_sessions = library.playlist().with_sessions();
            library.set_playlist(Playlist::new(link, with_sessions));
            cx.notify();
        });
        self.show_kept(cx);
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.library.update(cx, |library, cx| {
            let playlist = library.playlist();
            let next = Playlist::new(playlist.link().cloned(), !playlist.with_sessions());
            library.set_playlist(next);
            cx.notify();
        });
    }
}

impl Render for PlaylistSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let playlist = self.library.read(cx).playlist().clone();
        let detail = match self.refused {
            true => detail_text(
                tr("That isn\u{2019}t a web address. Copy the playlist\u{2019}s link and paste it here."),
                &theme,
            )
            .relative()
            .text_color(theme.danger)
            .child(probe("playlist-refused", 0)),
            false => detail_text(
                tr("From Spotify, YouTube or any other site. It opens in your browser, or in the site\u{2019}s own app."),
                &theme,
            ),
        };
        // The box of the lengths above it.
        let keys = self.field.focus_handle(cx);
        let field = div()
            .id("playlist-link")
            .relative()
            .flex()
            .items_center()
            .w(px(FIELD_W))
            .h(px(crate::ui::H_LG))
            .px(px(10.))
            .rounded(px(crate::ui::R2))
            .border_1()
            .border_color(match keys.is_focused(window) {
                true => theme.accent,
                false => theme.line_2,
            })
            .bg(theme.sheet)
            .cursor_text()
            .on_click(move |_, window, cx| window.focus(&keys, cx))
            .child(self.field.clone())
            .child(probe("playlist-link", 0));
        let mut rows: Vec<AnyElement> = vec![
            setting_row(tr("Playlist link"), Some(detail.into_any_element()), field)
                .into_any_element(),
        ];
        if playlist.link().is_some() {
            let on = playlist.with_sessions();
            let name = tr("Open the playlist when a session starts");
            let switch = keys::tab_stop(
                div().id("playlist-with-sessions"),
                Role::Switch,
                name,
                &theme,
            )
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex_none()
            .child(probe("playlist-with-sessions", 0))
            .child(crate::focus_page::switch(on, &theme))
            .cursor_pointer()
            .on_click(cx.listener(|page, _, _, cx| page.toggle(cx)));
            rows.push(setting_row(name, None, switch).into_any_element());
        }
        div().children(group(tr("Playlist"), rows, true, &theme))
    }
}
