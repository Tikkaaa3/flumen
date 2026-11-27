//! What a focus session shows over the content: the small timer at the top
//! right, and the message that says why another note didn't open.

use flumen_model::Page;
use gpui::{Action, Context, Entity, Role, Window, div, prelude::*, px};

use crate::clock::Clock;
use crate::focus_page::secondary;
use crate::keys;
use crate::platform::{CAPTION_FONT, GLYPH_CLOSE};
use crate::replay::probe;
use crate::shell::{AppLibrary, Navigate};
use crate::spaces::display_title;
use crate::theme::Theme;
use crate::ticker::{Face, Ticker, timer_verb};

/// The timer chip's width, which the note's own chips leave room for to
/// its left of the `...`.
pub const TIMER_WIDTH: f32 = 84.;

/// The message of a session that refused to open a note.
pub fn blocked_message(library: &AppLibrary) -> Option<String> {
    library.blocked()?;
    let names: Vec<String> = library
        .timer()
        .picks()
        .spaces()
        .iter()
        .filter_map(|id| library.space(*id))
        .map(|space| display_title(space).to_string())
        .collect();
    Some(format!(
        "Focus: {}. End the session to open other notes.",
        names.join(", ")
    ))
}

pub struct SessionOverlay {
    library: Entity<AppLibrary>,
}

impl SessionOverlay {
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: &Entity<Ticker>,
        cx: &mut Context<Self>,
    ) -> SessionOverlay {
        cx.observe(ticker, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        SessionOverlay { library }
    }

    fn message(&self, text: String, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = theme.hover;
        // Under the floating toolbar and the corner's chips, so neither the
        // timer chip nor the `...` covers its Dismiss.
        div()
            .absolute()
            .top(px(56.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .px(px(96.))
            .child(
                div()
                    .id("session-blocked")
                    .role(Role::Alert)
                    .aria_label(text.clone())
                    .occlude()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .px(px(14.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.accent)
                    .bg(theme.surface)
                    .shadow_md()
                    .text_size(px(13.))
                    .child(probe("session-blocked", 0))
                    .child(div().flex_1().min_w_0().child(text))
                    .child(
                        keys::keep_keys_on_click(secondary(
                            "session-add",
                            "Add to this session",
                            theme,
                        ))
                        .flex_none()
                        .cursor_pointer()
                        .on_click(cx.listener(|overlay, _, _, cx| {
                            timer_verb(&overlay.library, "add", cx, |library, now| {
                                library.add_blocked_to_session(now)
                            });
                        })),
                    )
                    .child(
                        keys::keep_keys_on_click(keys::tab_stop(
                            div().id("session-dismiss"),
                            Role::Button,
                            "Dismiss",
                            theme,
                        ))
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(24.))
                        .rounded(px(6.))
                        .font_family(CAPTION_FONT)
                        .text_size(px(9.))
                        .text_color(theme.muted)
                        .hover(move |s| s.bg(hover))
                        .child(GLYPH_CLOSE)
                        .child(probe("session-dismiss", 0))
                        .cursor_pointer()
                        .on_click(cx.listener(|overlay, _, _, cx| {
                            overlay.library.update(cx, |library, cx| {
                                library.dismiss_blocked();
                                cx.notify();
                            });
                        })),
                    ),
            )
    }
}

impl Render for SessionOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let library = self.library.read(cx);
        let in_session = library.timer().run().is_some();
        // The Tasks page keeps its view switch at the top right, where the
        // timer would sit over it. The rail's Focus icon still shows the
        // session there.
        let on_page = matches!(library.ui().page(), Page::Focus | Page::Tasks);
        let time = Face::of_library(library, Clock::now(cx)).time();
        let text = blocked_message(library);
        let hover = theme.hover;
        let timer = (in_session && !on_page).then(|| {
            keys::tab_stop(
                div().id("session-timer"),
                Role::Button,
                format!("Session timer, {time}. Open the Focus page"),
                &theme,
            )
            .occlude()
            .absolute()
            .top(px(12.))
            .right(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .min_w(px(TIMER_WIDTH))
            .h(px(28.))
            .px(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .text_color(theme.link)
            .text_size(px(12.5))
            .hover(move |s| s.bg(hover))
            .child(probe("session-timer", 0))
            .child(
                div()
                    .font_family(crate::platform::CAPTION_FONT)
                    .text_size(px(12.))
                    .child("\u{E916}"),
            )
            .child(time)
            .cursor_pointer()
            .on_click(|_, window, cx| {
                window.dispatch_action(Navigate(Page::Focus).boxed_clone(), cx)
            })
        });
        let message = text.map(|text| self.message(text, &theme, cx));
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .children(message)
            .children(timer)
    }
}
