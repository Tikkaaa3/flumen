//! The popover behind the rail's gear: the floating companion's switch and
//! its hotkey. It writes only the `Companion` record, and `Float` makes
//! Windows match it. The shell makes one each time the popover opens.

use focus_model::{Hotkey, HotkeyKey, Mods};
use gpui::{
    AnyWindowHandle, App, Context, Entity, EventEmitter, Keystroke, SharedString, Subscription,
    Window, div, prelude::*, px,
};

use crate::float::{Float, HotkeyStatus};
use crate::focus_page::switch_row;
use crate::picker::Dismissed;
use crate::platform::Refusal;
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::theme::Theme;

/// What a keystroke means to the hotkey recorder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Heard {
    /// A modifier by itself. The recorder waits for the key.
    Modifier,
    Cancel,
    Hotkey(Hotkey),
    /// No Ctrl, Alt, or Win, or a key a hotkey cannot end in.
    Refused,
}

fn hear(keystroke: &Keystroke) -> Heard {
    let held = keystroke.modifiers;
    match keystroke.key.as_str() {
        "escape" => Heard::Cancel,
        "control" | "ctrl" | "alt" | "shift" | "platform" | "win" | "super" | "cmd"
        | "function" | "fn" => Heard::Modifier,
        key => HotkeyKey::named(key)
            .and_then(|key| {
                let mods = Mods {
                    ctrl: held.control,
                    alt: held.alt,
                    shift: held.shift,
                    win: held.platform,
                };
                Hotkey::new(mods, key)
            })
            .map_or(Heard::Refused, Heard::Hotkey),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Recorder {
    Idle,
    Listening,
    /// Still listening, after a combination the model refused.
    Refused,
}

pub struct SettingsPanel {
    library: Entity<AppLibrary>,
    float: Entity<Float>,
    recorder: Recorder,
    _keys: Subscription,
}

impl EventEmitter<Dismissed> for SettingsPanel {}

impl SettingsPanel {
    pub fn new(
        library: Entity<AppLibrary>,
        float: Entity<Float>,
        window: &mut Window,
        cx: &mut Context<SettingsPanel>,
    ) -> SettingsPanel {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        // The hotkey's status changes after the record does, once the
        // controller has tried to register it.
        cx.observe(&float, |_, _, cx| cx.notify()).detach();
        SettingsPanel {
            library,
            float,
            recorder: Recorder::Idle,
            _keys: Self::watch_keys(window.window_handle(), cx),
        }
    }

    /// Ahead of every key binding, so `Ctrl+1` while recording is a
    /// hotkey and not a page change. `Escape` closes the popover when the
    /// recorder is idle.
    fn watch_keys(main: AnyWindowHandle, cx: &mut Context<SettingsPanel>) -> Subscription {
        let panel = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != main {
                return;
            }
            let Some(panel) = panel.upgrade() else {
                return;
            };
            if panel.update(cx, |panel, cx| panel.key(&event.keystroke, cx)) {
                cx.stop_propagation();
            }
        })
    }

    /// Whether the panel took the keystroke.
    fn key(&mut self, keystroke: &Keystroke, cx: &mut Context<SettingsPanel>) -> bool {
        if self.recorder == Recorder::Idle {
            let escape = keystroke.key == "escape" && !keystroke.modifiers.modified();
            if escape {
                cx.emit(Dismissed);
            }
            return escape;
        }
        match hear(keystroke) {
            Heard::Modifier => return true,
            Heard::Cancel => self.recorder = Recorder::Idle,
            Heard::Refused => self.recorder = Recorder::Refused,
            Heard::Hotkey(hotkey) => {
                self.recorder = Recorder::Idle;
                self.library.update(cx, |library, cx| {
                    library.set_companion(library.companion().with_hotkey(hotkey));
                    cx.notify();
                });
            }
        }
        cx.notify();
        true
    }

    fn toggle_companion(&mut self, cx: &mut Context<SettingsPanel>) {
        self.recorder = Recorder::Idle;
        self.library.update(cx, |library, cx| {
            let record = library.companion();
            library.set_companion(record.with_enabled(!record.enabled()));
            cx.notify();
        });
    }

    fn toggle_recording(&mut self, cx: &mut Context<SettingsPanel>) {
        self.recorder = match self.recorder {
            Recorder::Idle => Recorder::Listening,
            Recorder::Listening | Recorder::Refused => Recorder::Idle,
        };
        cx.notify();
    }

    /// The line under the hotkey: what the recorder wants, or how the
    /// hotkey stands with Windows. A problem has its own probe.
    fn status(&self, enabled: bool, cx: &App) -> Option<(&'static str, Option<&'static str>)> {
        match self.recorder {
            Recorder::Listening => return Some(("Press the new shortcut. Esc cancels.", None)),
            Recorder::Refused => {
                return Some((
                    "Use Ctrl, Alt, or Win with a letter, digit, F key, or Space.",
                    Some("settings-hotkey-refused"),
                ));
            }
            Recorder::Idle if !enabled => return None,
            Recorder::Idle => {}
        }
        match self.float.read(cx).hotkey_status() {
            HotkeyStatus::Off => None,
            HotkeyStatus::Active | HotkeyStatus::Pretend => {
                Some(("Opens capture from any app.", None))
            }
            HotkeyStatus::Refused(Refusal::Taken) => {
                Some(("Used by another app", Some("settings-hotkey-problem")))
            }
            HotkeyStatus::Refused(Refusal::Failed(_)) => Some((
                "Windows refused this shortcut",
                Some("settings-hotkey-problem"),
            )),
        }
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let companion = self.library.read(cx).companion();
        let enabled = companion.enabled();
        let listening = self.recorder != Recorder::Idle;
        let hotkey: SharedString = match listening {
            true => "Press keys".into(),
            false => companion.hotkey().to_string().into(),
        };
        let hover = theme.hover;
        let hotkey_row = div()
            .id("settings-hotkey")
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .h(px(32.))
            .px(px(8.))
            .rounded(px(6.))
            .child(probe("settings-hotkey", 0))
            .child("Shortcut")
            .child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if listening {
                        theme.accent
                    } else {
                        theme.border
                    })
                    .text_size(px(12.))
                    .child(hotkey),
            )
            .map(|row| match enabled {
                true => row
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(|panel, _, _, cx| panel.toggle_recording(cx))),
                false => row.text_color(theme.muted),
            });
        let status = self.status(enabled, cx).map(|(text, problem)| {
            div()
                .relative()
                .mx(px(8.))
                .mb(px(4.))
                .text_size(px(12.))
                .map(|line| match problem {
                    Some(name) => line
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .bg(theme.warning)
                        .text_color(theme.warning_text)
                        .child(probe(name, 0)),
                    None => line.text_color(theme.muted),
                })
                .child(text)
        });
        div()
            .w(px(260.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                switch_row("settings-companion", "Floating companion", enabled, &theme)
                    .on_click(cx.listener(|panel, _, _, cx| panel.toggle_companion(cx))),
            )
            .child(hotkey_row)
            .children(status)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Keystroke, Modifiers, OperatingSystem};

    use super::*;

    fn heard(key: &str) -> Heard {
        hear(&Keystroke::parse_with_os(key, OperatingSystem::Windows).unwrap())
    }

    fn hotkey(key: &str) -> String {
        match heard(key) {
            Heard::Hotkey(hotkey) => hotkey.to_string(),
            other => panic!("{key} was heard as {other:?}"),
        }
    }

    #[test]
    fn every_key_a_hotkey_can_end_in_is_recorded_with_ctrl() {
        for key in HotkeyKey::all() {
            let name = key.to_string();
            assert_eq!(
                hotkey(&format!("ctrl-{}", name.to_lowercase())),
                format!("Ctrl+{name}")
            );
        }
        assert_eq!(HotkeyKey::all().count(), 26 + 10 + 24 + 1);
    }

    #[test]
    fn each_modifier_is_recorded_in_canonical_order() {
        assert_eq!(hotkey("ctrl-shift-k"), "Ctrl+Shift+K");
        assert_eq!(hotkey("alt-f9"), "Alt+F9");
        assert_eq!(hotkey("win-space"), "Win+Space");
        assert_eq!(hotkey("shift-win-alt-ctrl-1"), "Ctrl+Alt+Shift+Win+1");
    }

    #[test]
    fn a_key_without_ctrl_alt_or_win_or_outside_the_set_is_refused() {
        for key in [
            "k",
            "shift-k",
            "f5",
            "space",
            "ctrl-enter",
            "ctrl-tab",
            "alt-left",
            "ctrl-backspace",
            "ctrl-,",
        ] {
            assert_eq!(heard(key), Heard::Refused, "{key}");
        }
    }

    #[test]
    fn escape_cancels_with_or_without_modifiers() {
        assert_eq!(heard("escape"), Heard::Cancel);
        assert_eq!(heard("ctrl-escape"), Heard::Cancel);
    }

    #[test]
    fn a_modifier_by_itself_is_not_a_candidate() {
        for (key, modifiers) in [
            ("control", Modifiers::control()),
            ("alt", Modifiers::alt()),
            ("shift", Modifiers::shift()),
            ("platform", Modifiers::command()),
        ] {
            let keystroke = Keystroke {
                modifiers,
                key: key.into(),
                key_char: None,
            };
            assert_eq!(hear(&keystroke), Heard::Modifier, "{key}");
        }
    }
}
