//! The Calendars section of Settings: each `.ics` link with its state, a
//! field to subscribe to another, and Google Calendar's sign-in with the
//! calendars it shows.

use focus_model::CalendarId;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Role, Stateful, Subscription, Toggled, Window,
    div, prelude::*, px,
};

use super::Calendars;
use crate::keys;
use crate::platform::{self, CAPTION_FONT, GLYPH_ADD, GLYPH_DELETE};
use crate::replay::probe;
use crate::report::{CalendarSnapshot, FocusReport};
use crate::shell::AppLibrary;
use crate::text_field::{Submitted, TextField};
use crate::theme::Theme;

const GLYPH_REFRESH: &str = "\u{E72C}";

pub struct CalendarSettings {
    calendars: Entity<Calendars>,
    library: Entity<AppLibrary>,
    field: Entity<TextField>,
    refused: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl CalendarSettings {
    pub fn new(
        calendars: Entity<Calendars>,
        library: Entity<AppLibrary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new("Paste an .ics link", cx).compact());
        let subscriptions = vec![
            cx.observe(&calendars, |_, _, cx| cx.notify()),
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.subscribe_in(&field, window, |this, _, _: &Submitted, _, cx| {
                this.subscribe(cx)
            }),
        ];
        CalendarSettings {
            calendars,
            library,
            field,
            refused: None,
            _subscriptions: subscriptions,
        }
    }

    /// Whether the keys are in the link field, where `Escape` belongs to
    /// the field and must not close the page over a half-typed link.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    fn subscribe(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().to_owned();
        if text.trim().is_empty() {
            return;
        }
        let result = self.calendars.update(cx, |c, cx| c.subscribe(&text, cx));
        self.refused = result.err();
        if self.refused.is_none() {
            self.field.update(cx, |field, cx| field.set_text("", cx));
        }
        cx.notify();
    }
}

fn icon(
    id: (&'static str, usize),
    glyph: &'static str,
    name: String,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Button, name, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(4.))
        .font_family(CAPTION_FONT)
        .text_size(px(12.))
        .hover(move |s| s.bg(hover))
        .child(probe(id.0, id.1))
        .child(glyph)
}

fn button(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .justify_center()
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(12.))
        .hover(move |s| s.bg(hover))
        .child(probe(id, 0))
        .child(label)
}

fn note(text: String, problem: Option<&'static str>, theme: &Theme) -> AnyElement {
    div()
        .relative()
        .mx(px(8.))
        .mb(px(2.))
        .text_size(px(11.))
        .map(|line| match problem {
            Some(name) => line
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(theme.warning)
                .text_color(theme.warning_text)
                .child(probe(name, 0)),
            None => line.text_color(theme.muted),
        })
        .child(text)
        .into_any_element()
}

fn clock(at: focus_model::Timestamp) -> String {
    let time = platform::local_time(at);
    format!("{:02}:{:02}", time.hour, time.minute)
}

impl Render for CalendarSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let calendars = self.calendars.read(cx);
        let library = self.library.read(cx);
        let mut report = vec![];
        let mut links: Vec<AnyElement> = vec![];
        let subscribed: Vec<_> = library
            .calendars()
            .into_iter()
            .filter(|c| c.url().is_some())
            .cloned()
            .collect();
        for (ix, calendar) in subscribed.iter().enumerate() {
            let id: CalendarId = calendar.id;
            let status = if calendars.reading(id) {
                "Reading\u{2026}".to_owned()
            } else if let Some(problem) = calendars.problem(id) {
                problem.to_owned()
            } else if let Some(at) = calendar.read_at {
                format!("Read at {}", clock(at))
            } else {
                String::new()
            };
            let problem = calendars.problem(id).is_some() && !calendars.reading(id);
            report.push(format!(
                "ics ix={ix} name={:?} events={} status={:?}",
                calendar.name,
                library.calendar_entries(id).count(),
                status
            ));
            links.push(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .min_h(px(30.))
                    .child(probe("calendar-row", ix))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .truncate()
                                    .child(calendar.name.clone()),
                            )
                            .children((!status.is_empty()).then(|| {
                                div()
                                    .relative()
                                    .text_size(px(11.))
                                    .truncate()
                                    .text_color(if problem {
                                        theme.warning_text
                                    } else {
                                        theme.muted
                                    })
                                    .when(problem, |line| {
                                        line.bg(theme.warning).px(px(4.)).rounded(px(3.))
                                    })
                                    .when(problem, |line| line.child(probe("calendar-problem", ix)))
                                    .child(status.clone())
                            })),
                    )
                    .child(
                        icon(
                            ("calendar-refresh", ix),
                            GLYPH_REFRESH,
                            format!("Read {} now", calendar.name),
                            &theme,
                        )
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.refresh(id, cx));
                        })),
                    )
                    .child(
                        icon(
                            ("calendar-remove", ix),
                            GLYPH_DELETE,
                            format!("Remove {}", calendar.name),
                            &theme,
                        )
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.remove(id, cx));
                        })),
                    )
                    .into_any_element(),
            );
        }
        let add = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(self.field.clone())
                    .child(probe("calendar-link", 0)),
            )
            .child(
                icon(
                    ("calendar-add", 0),
                    GLYPH_ADD,
                    "Subscribe to the link".into(),
                    &theme,
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.subscribe(cx))),
            );

        let google = &calendars.google;
        let mut rows: Vec<AnyElement> = vec![];
        let can = calendars.can_sign_in();
        if !can {
            rows.push(note(
                "Google sign-in isn\u{2019}t part of this build.".into(),
                None,
                &theme,
            ));
        } else if google.signing_in {
            rows.push(note(
                "Finish signing in in your browser.".into(),
                None,
                &theme,
            ));
            rows.push(
                div()
                    .px(px(8.))
                    .child(
                        button("google-cancel", "Cancel", &theme).cursor_pointer().on_click(cx.listener(
                            |this, _, _, cx| {
                                this.calendars.update(cx, |c, cx| c.cancel_sign_in(cx))
                            },
                        )),
                    )
                    .into_any_element(),
            );
        } else if !google.signed_in {
            rows.push(
                div()
                    .px(px(8.))
                    .child(
                        button("google-sign-in", "Sign in to Google Calendar", &theme).cursor_pointer().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.calendars.update(cx, |c, cx| c.sign_in(cx))
                            }),
                        ),
                    )
                    .into_any_element(),
            );
            if let Some(problem) = &google.sign_in_problem {
                rows.push(note(problem.clone(), Some("google-problem"), &theme));
            }
        } else {
            let email = library
                .google_account()
                .map(|a| a.email.clone())
                .unwrap_or_default();
            rows.push(note(
                if email.is_empty() {
                    "Signed in.".into()
                } else {
                    format!("Signed in as {email}.")
                },
                None,
                &theme,
            ));
            let task_name = library.task_calendar().map(|c| c.name.clone());
            let shown: Vec<_> = library
                .calendars()
                .into_iter()
                .filter(|c| c.is_google() && !c.tasks)
                .cloned()
                .collect();
            for (ix, calendar) in shown.iter().enumerate() {
                let (id, on) = (calendar.id, calendar.shown);
                report.push(format!(
                    "google-calendar ix={ix} name={:?} shown={on}",
                    calendar.name
                ));
                rows.push(
                    switch(("google-calendar", ix), calendar.name.clone(), on, &theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.set_shown(id, !on, cx));
                        }))
                        .into_any_element(),
                );
            }
            if let Some(name) = task_name {
                rows.push(note(
                    format!("Tasks with a date go to the calendar \u{201c}{name}\u{201d}."),
                    None,
                    &theme,
                ));
            }
            let status = if google.syncing {
                Some(("Syncing\u{2026}".to_owned(), None))
            } else if let Some(problem) = &google.problem {
                Some((problem.clone(), Some("google-problem")))
            } else {
                google
                    .synced_at
                    .map(|at| (format!("Synced at {}", clock(at)), None))
            };
            if let Some((text, problem)) = status {
                rows.push(note(text, problem, &theme));
            }
            let needs = google.needs_sign_in;
            rows.push(
                div()
                    .flex()
                    .gap(px(6.))
                    .px(px(8.))
                    .child(if needs {
                        button("google-sign-in", "Sign in again", &theme).cursor_pointer().on_click(cx.listener(
                            |this, _, _, cx| this.calendars.update(cx, |c, cx| c.sign_in(cx)),
                        ))
                    } else {
                        button("google-sync", "Sync now", &theme).cursor_pointer().on_click(cx.listener(
                            |this, _, _, cx| this.calendars.update(cx, |c, cx| c.sync_now(cx)),
                        ))
                    })
                    .child(
                        button("google-sign-out", "Sign out", &theme).on_click(cx.listener(
                            |this, _, _, cx| this.calendars.update(cx, |c, cx| c.sign_out(cx)),
                        )),
                    )
                    .into_any_element(),
            );
        }
        report.push(format!(
            "google signed-in={} signing-in={} syncing={} problem={:?}",
            google.signed_in, google.signing_in, google.syncing, google.problem
        ));
        let refused = self
            .refused
            .map(|why| note(why.into(), Some("calendar-refused"), &theme));
        FocusReport::observe_calendars(
            cx,
            CalendarSnapshot {
                place: "settings",
                lines: report,
            },
        );

        div()
            .id("settings-calendars")
            .flex()
            .flex_col()
            .gap(px(2.))
            // Settings' Calendars section, whose page scrolls, so the
            // block takes the room it needs.
            .text_size(px(14.))
            .children(links)
            .child(add)
            .children(refused)
            .child(
                div()
                    .px(px(8.))
                    .pt(px(18.))
                    .pb(px(4.))
                    .text_size(px(14.))
                    .child("Google Calendar"),
            )
            .children(rows)
    }
}

/// A row with a switch, for a Google calendar that shows or not.
fn switch(
    id: (&'static str, usize),
    label: String,
    on: bool,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Switch, label.clone(), theme)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(6.))
        .text_size(px(13.))
        .hover(move |s| s.bg(hover))
        .child(probe(id.0, id.1))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .w(px(30.))
                .h(px(16.))
                .p(px(2.))
                .rounded(px(8.))
                .bg(if on { theme.accent } else { theme.muted })
                .when(on, |track| track.justify_end())
                .child(div().size(px(12.)).rounded(px(6.)).bg(theme.surface)),
        )
}
