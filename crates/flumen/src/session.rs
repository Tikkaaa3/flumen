//! What a focus session shows over the content: the small timer at the top
//! right, and the message that says why another note didn't open.

use crate::i18n::{tr, trc};
use flumen_model::Page;
use gpui::{Action, App, Context, Entity, FocusHandle, Role, Window, div, prelude::*, px};

use crate::clock::Clock;
use crate::focus_page::secondary;
use crate::keys;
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
    Some(trf!(
        "Focus: {notes}. End the session to open other notes.",
        notes = names.join(trc("list separator", ", "))
    ))
}

pub struct SessionOverlay {
    library: Entity<AppLibrary>,
    /// How far up the page bar the timer floats in has slid this frame.
    bar_shift: f32,
    /// Whether that bar lies on its note's cover, and if so whether the
    /// picture behind the timer is light.
    bar_glass: Option<bool>,
    /// Holds the timer, so a key on it keeps that bar shown.
    keys: FocusHandle,
    /// Whether the Ribbon shows this frame, which then holds the timer
    /// (`RibbonTimer`) in place of this one.
    in_ribbon: bool,
}

impl SessionOverlay {
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: &Entity<Ticker>,
        cx: &mut Context<Self>,
    ) -> SessionOverlay {
        cx.observe(ticker, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        SessionOverlay {
            library,
            bar_shift: 0.,
            bar_glass: None,
            keys: cx.focus_handle(),
            in_ribbon: false,
        }
    }

    /// Whether the Ribbon shows this frame and holds the timer.
    pub fn set_in_ribbon(&mut self, in_ribbon: bool) {
        self.in_ribbon = in_ribbon;
    }

    /// Moves the timer with the page bar it floats in, `shift` up as the
    /// bar slides away.
    pub fn set_bar_shift(&mut self, shift: f32) {
        self.bar_shift = shift;
    }

    /// Draws the timer for the picture behind it while the page bar it
    /// floats in lies on a cover: `Some(light)`.
    pub fn set_bar_glass(&mut self, glass: Option<bool>) {
        self.bar_glass = glass;
    }

    /// Whether a key is on the timer.
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.keys.contains_focused(window, cx)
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
                            tr("Add to this session"),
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
                            tr("Dismiss"),
                            theme,
                        ))
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(crate::ui::H_SM))
                        .rounded(px(crate::ui::R2))
                        .text_color(theme.ink_3)
                        .hover(move |s| s.bg(hover))
                        .child(crate::ui::glyph(
                            crate::editor::icons::menu::CLOSE,
                            crate::ui::ICON_SM,
                        ))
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
        // On a cover the timer has no frame of its own: the bar's words and
        // hover fill for the picture behind it.
        let pane_theme = theme;
        let theme = match self.bar_glass {
            Some(light) => theme.over_picture(light),
            None => theme,
        };
        let on_cover = self.bar_glass.is_some();
        let hover = theme.hover;
        let timer = (in_session && !on_page && !self.in_ribbon).then(|| {
            keys::tab_stop(
                div().id("session-timer"),
                Role::Button,
                trf!("Session timer, {time}. Open the Focus page", time = time),
                &theme,
            )
            .occlude()
            .absolute()
            .top(px(12. - self.bar_shift))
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
            .map(|timer| match on_cover {
                true => timer.border_color(gpui::transparent_black()),
                false => timer.border_color(theme.border).bg(theme.raised),
            })
            .text_color(theme.link)
            .text_size(px(crate::ui::TEXT_SM))
            .hover(move |s| s.bg(hover))
            .child(probe("session-timer", 0))
            .child(crate::ui::glyph(
                crate::editor::icons::menu::TIMER,
                crate::ui::ICON_SM,
            ))
            .child(time)
            .cursor_pointer()
            .on_click(|_, window, cx| {
                window.dispatch_action(Navigate(Page::Focus).boxed_clone(), cx)
            })
        });
        let message = text.map(|text| self.message(text, &pane_theme, cx));
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .children(message)
            .children(timer.map(|timer| {
                div()
                    .track_focus(&self.keys)
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .child(timer)
            }))
    }
}

/// The session's timer as the Ribbon holds it, at its right end after the
/// note's counts: its icon and time in the accent's ink with no frame, as
/// wide as `RIBBON_TIMER` at least so its ticking moves nothing. A press
/// opens the Focus page, as the floating timer's does.
pub struct RibbonTimer {
    library: Entity<AppLibrary>,
}

impl RibbonTimer {
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: &Entity<Ticker>,
        cx: &mut Context<Self>,
    ) -> RibbonTimer {
        cx.observe(ticker, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        RibbonTimer { library }
    }

    /// Whether a session runs, so the Ribbon holds the timer: not on the
    /// Focus and Tasks pages, which the Ribbon never shows over.
    pub fn shows(&self, cx: &App) -> bool {
        let library = self.library.read(cx);
        library.timer().run().is_some() && !matches!(library.ui().page(), Page::Focus | Page::Tasks)
    }
}

impl Render for RibbonTimer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let time = Face::of_library(self.library.read(cx), Clock::now(cx)).time();
        let hover = theme.hover;
        keys::tab_stop(
            div().id("session-timer"),
            Role::Button,
            trf!("Session timer, {time}. Open the Focus page", time = time),
            &theme,
        )
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(crate::editor::RIBBON_COUNT_GAP))
        .min_w(px(crate::editor::RIBBON_TIMER))
        .h(px(crate::editor::RIBBON_BUTTON))
        .px(px(crate::editor::RIBBON_COUNT_PAD))
        .rounded(px(crate::editor::RIBBON_CORNER))
        .text_color(theme.accent_ink)
        .text_size(px(crate::editor::RIBBON_TEXT_SIZE))
        .font_weight(crate::ui::SEMIBOLD)
        .hover(move |s| s.bg(hover))
        .child(probe("session-timer", 0))
        .child(crate::ui::glyph(
            crate::editor::icons::menu::TIMER,
            crate::editor::RIBBON_ICON,
        ))
        .child(time)
        .cursor_pointer()
        .on_click(|_, window, cx| window.dispatch_action(Navigate(Page::Focus).boxed_clone(), cx))
    }
}
