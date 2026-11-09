//! `--replay <file>`: timed steps fed to the window once it has drawn its
//! first frame. Nothing goes through Windows, so a replay moves no real
//! cursor and needs no foreground. The real mouse reaches no handler while
//! a replay runs.
//!
//! The file is a JSON list. `at` is milliseconds after the replay starts:
//!
//! ```json
//! [
//!   {"at": 0, "wait": "tasks-add"},
//!   {"at": 10, "click": "task-check", "nth": 0},
//!   {"at": 20, "click": "task-title", "nth": 1, "clicks": 2},
//!   {"at": 30, "hover": "task-row", "nth": 2},
//!   {"at": 35, "scroll": "linked-task", "nth": 0, "notches": 4},
//!   {"at": 40, "key": "ctrl-d"},
//!   {"at": 200, "text": "Hello"},
//!   {"at": 250, "action": "editor::SelectEraser"},
//!   {"at": 350, "hold": "space"},
//!   {"at": 370, "release": "space"},
//!   {"at": 380, "blur": true},
//!   {"at": 390, "advance": "25m"},
//!   {"at": 395, "stray": "exit"},
//!   {"at": 400, "quit": true}
//! ]
//! ```
//!
//! Pointer, wheel, pinch, and IME steps go to the editor that is open when
//! they run (see `editor/replay.rs`), and fail the replay when none is.
//! When the window opens on a Space, the replay starts once that editor's
//! first measuring pass settles, as replays always have.
//!
//! A probe is an element that registers where it painted under a name and
//! an index, such as `task-check` 0 (see `probe`). `click` sends a mouse
//! move, then a press and a release at the probe's centre, through the
//! window's own dispatch, so GPUI's hit test picks the handler; `clicks`
//! sends that many presses and releases, counting up, as a double-click
//! does. `hover` sends only the move. `scroll` sends the move, then a
//! wheel turn of `notches` notches of three lines there, down when
//! positive, to whatever scrolls under it. `wait` waits until the probe has
//! painted, up to 2 seconds. `nth` defaults to 0. A step naming a probe
//! that hasn't painted fails the replay. So does a `click` or `hover` on a
//! probe that something blocking the mouse, such as a popup, covers at its
//! centre, and a `click` whose press the probe's own listener didn't hear,
//! because a handler in front of it stopped the press.
//!
//! Keys go through GPUI's keystroke dispatch, so bindings fire, and text
//! goes through the input handler one character at a time, like typing.
//! `hold` presses a key without releasing it, and `release` lets it go. An
//! action is dispatched by its name to the focused element, as a toolbar
//! button does. `blur` takes focus from whatever has it. `advance` moves
//! the app's clock on by a length such as `25m`, `90s`, or `1500ms`, or
//! back by one such as `-5m`.
//! `stray` sends a mouse event as the real pointer would, a `move` to the
//! window's top-left corner or an `exit`, which the replay must ignore:
//! the real pointer reaches no handler, and GPUI's pointer goes back to
//! where the replay left it before the next frame paints hover from it.
//! `{"stray": "bounds"}` tells the window its bounds changed, as a move,
//! a resize, or a change of activation does, which reads the real
//! pointer's position from Windows. GPUI's pointer goes back then too.
//!
//! Each step prints a line with the wall clock once it has run, so a script
//! can time a kill. A step that fails prints `replay step=<n> <kind>
//! failed: <reason>` to stderr, and the app quits with exit code 3.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, AsyncWindowContext, Bounds, Context, DispatchPhase, Entity, Global, Hitbox,
    HitboxBehavior, IntoElement, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, OperatingSystem, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, Styled, WeakEntity, Window, canvas, point, px,
};
use serde_json::Value;

use crate::clock::{self, Clock};
use crate::editor::{self, DocumentEditor, EditorReplay, EditorStep};
use crate::report::unix_ms;
use crate::shell::Shell;

/// The steps waiting for the window's first frame. Only `--replay` sets
/// it.
pub struct Replay(Option<Vec<Step>>);

impl Global for Replay {}

impl Replay {
    pub fn new(steps: Vec<Step>) -> Replay {
        Replay(Some(steps))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Step {
    at: Duration,
    event: Event,
}

#[derive(Clone, PartialEq, Debug)]
enum Event {
    Editor(EditorStep),
    Key(Keystroke),
    Hold(Keystroke),
    Release(Keystroke),
    Text(String),
    Action(String),
    Blur,
    Click(ProbeAt, usize),
    Hover(ProbeAt),
    Scroll(ProbeAt, f32),
    Wait(ProbeAt),
    Advance(i64),
    Stray(Stray),
    Quit,
}

/// A mouse event sent as the real pointer would send it, which the replay
/// must ignore.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stray {
    /// A move to the window's top-left corner.
    Move,
    /// The pointer leaving the window.
    Exit,
    /// The window's bounds changing, which reads the real pointer.
    Bounds,
}

/// A probe by its name and index.
#[derive(Clone, PartialEq, Debug)]
struct ProbeAt {
    name: String,
    nth: usize,
}

impl std::fmt::Display for ProbeAt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.name, self.nth)
    }
}

impl Event {
    fn name(&self) -> &'static str {
        match self {
            Event::Editor(step) => step.name(),
            Event::Key(_) => "key",
            Event::Hold(_) => "hold",
            Event::Release(_) => "release",
            Event::Text(_) => "text",
            Event::Action(_) => "action",
            Event::Blur => "blur",
            Event::Click(..) => "click",
            Event::Hover(_) => "hover",
            Event::Scroll(..) => "scroll",
            Event::Wait(_) => "wait",
            Event::Advance(_) => "advance",
            Event::Stray(_) => "stray",
            Event::Quit => "quit",
        }
    }
}

/// Reads a replay file, or says which step is wrong and why.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let steps: Vec<Value> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut parsed = Vec::with_capacity(steps.len());
    for (ix, step) in steps.iter().enumerate() {
        let step = parse_step(step).map_err(|why| format!("step {ix}: {why}"))?;
        if parsed.last().is_some_and(|last: &Step| step.at < last.at) {
            return Err(format!("step {ix}: at goes back in time"));
        }
        parsed.push(step);
    }
    if let Some(ix) = parsed.iter().position(|step| step.event == Event::Quit)
        && ix + 1 != parsed.len()
    {
        return Err(format!("step {ix}: quit must be the last step"));
    }
    Ok(parsed)
}

fn parse_step(step: &Value) -> Result<Step, String> {
    let at = step["at"].as_u64().ok_or("at must be milliseconds")?;
    let keystroke = |key: &Value| {
        let key = key.as_str().ok_or("a key must be a string")?;
        Keystroke::parse_with_os(key, OperatingSystem::Windows)
            .map_err(|_| format!("{key:?} is not a keystroke"))
    };
    let probe = |kind: &str| -> Result<ProbeAt, String> {
        let name = step[kind]
            .as_str()
            .ok_or_else(|| format!("{kind} must name a probe"))?;
        let nth = step.get("nth").map_or(Some(0), Value::as_u64);
        Ok(ProbeAt {
            name: name.to_owned(),
            nth: nth.ok_or("nth must be a whole number")? as usize,
        })
    };
    let event = if let Some(editor) = editor::parse_replay_step(step) {
        Event::Editor(editor?)
    } else if let Some(key) = step.get("key") {
        Event::Key(keystroke(key)?)
    } else if let Some(key) = step.get("hold") {
        Event::Hold(keystroke(key)?)
    } else if let Some(key) = step.get("release") {
        Event::Release(keystroke(key)?)
    } else if let Some(text) = step.get("text") {
        Event::Text(text.as_str().ok_or("text must be a string")?.to_owned())
    } else if let Some(action) = step.get("action") {
        Event::Action(action.as_str().ok_or("action must be a name")?.to_owned())
    } else if step.get("blur").is_some() {
        Event::Blur
    } else if step.get("click").is_some() {
        let clicks = step.get("clicks").map_or(Some(1), Value::as_u64);
        let clicks = clicks
            .filter(|n| *n >= 1)
            .ok_or("clicks must be 1 or more")?;
        Event::Click(probe("click")?, clicks as usize)
    } else if step.get("hover").is_some() {
        Event::Hover(probe("hover")?)
    } else if step.get("scroll").is_some() {
        let notches = step["notches"].as_f64().ok_or("notches must be a number")?;
        Event::Scroll(probe("scroll")?, notches as f32)
    } else if step.get("wait").is_some() {
        Event::Wait(probe("wait")?)
    } else if let Some(by) = step.get("advance") {
        let by = by.as_str().ok_or("advance must be a length such as 25m")?;
        Event::Advance(match by.strip_prefix('-') {
            Some(back) => -clock::parse_duration(back)?,
            None => clock::parse_duration(by)?,
        })
    } else if let Some(stray) = step.get("stray") {
        Event::Stray(match stray.as_str() {
            Some("move") => Stray::Move,
            Some("exit") => Stray::Exit,
            Some("bounds") => Stray::Bounds,
            _ => return Err("stray must be move, exit, or bounds".into()),
        })
    } else if step.get("quit").is_some() {
        Event::Quit
    } else {
        return Err(
            "no down, move, up, key, hold, release, text, action, wheel, touchpad, pinch, \
             blur, compose, commit, click, hover, scroll, wait, advance, stray, or quit"
                .into(),
        );
    };
    Ok(Step {
        at: Duration::from_millis(at),
        event,
    })
}

/// Where each probe painted in the last frame. Present only under
/// `--replay`.
#[derive(Default)]
pub struct Probes {
    painted: Vec<Painted>,
    /// The probes a replayed press reached, in the order their listeners
    /// heard it.
    pressed: Vec<(&'static str, usize)>,
}

struct Painted {
    name: &'static str,
    nth: usize,
    /// The part inside the content mask.
    visible: Bounds<Pixels>,
    hitbox: Hitbox,
}

impl Global for Probes {}

impl Probes {
    fn find(&self, probe: &ProbeAt) -> Option<&Painted> {
        self.painted
            .iter()
            .find(|painted| painted.name == probe.name && painted.nth == probe.nth)
    }

    fn count(&self, name: &str) -> usize {
        self.painted.iter().filter(|p| p.name == name).count()
    }
}

/// A child that registers its parent's visible bounds as probe `name`
/// number `nth` each frame a replay runs. The parent must be `relative`.
pub fn probe(name: &'static str, nth: usize) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            cx.has_global::<Probes>()
                .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal))
        },
        move |_, hitbox, window, cx| {
            if let Some(hitbox) = hitbox {
                register_probe(name, nth, hitbox, window, cx);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Whether probes register, which is only while a replay runs.
pub fn probing(cx: &App) -> bool {
    cx.has_global::<Probes>()
}

/// Registers `hitbox` as probe `name` number `nth` for this frame, for an
/// element that paints itself, such as the editor's line buttons. Call it
/// while painting, with a hitbox inserted in front of whatever the probe
/// stands for. A probe clipped out of view doesn't register.
pub fn register_probe(
    name: &'static str,
    nth: usize,
    hitbox: Hitbox,
    window: &mut Window,
    cx: &mut App,
) {
    if !cx.has_global::<Probes>() {
        return;
    }
    let visible = hitbox.bounds.intersect(&hitbox.content_mask.bounds);
    if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
        return;
    }
    let heard = hitbox.clone();
    window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && INJECTING.with(Cell::get) && heard.is_hovered(window) {
            cx.global_mut::<Probes>().pressed.push((name, nth));
        }
    });
    cx.global_mut::<Probes>().painted.push(Painted {
        name,
        nth,
        visible,
        hitbox,
    });
}

thread_local! {
    /// Set while the replay dispatches its own mouse events.
    static INJECTING: Cell<bool> = const { Cell::new(false) };
    /// Where the replay last put the pointer. It starts outside the window,
    /// so wherever the real pointer was at launch hovers nothing.
    static REPLAY_AT: Cell<Point<Pixels>> = const {
        Cell::new(Point {
            x: px(-1.),
            y: px(-1.),
        })
    };
}

/// The window's first child. It forgets the last frame's probes before
/// any element registers again, and while a replay runs it stops the real
/// mouse in the capture phase, before any handler sees it.
pub fn frame_start() -> impl IntoElement {
    fn real_mouse<E>(_: &E, phase: DispatchPhase, window: &mut Window, cx: &mut App) {
        if phase == DispatchPhase::Capture && !INJECTING.with(Cell::get) {
            cx.stop_propagation();
            // GPUI moved its pointer to the real one before any handler ran,
            // and the next frame's hover would follow it there.
            window.defer(cx, |window, cx| {
                pointer(REPLAY_AT.with(Cell::get), 0, window, cx)
            });
        }
    }
    canvas(
        |_, _, cx| {
            if cx.has_global::<Probes>() {
                cx.global_mut::<Probes>().painted.clear();
            }
        },
        |_, _, window, cx| {
            if cx.has_global::<Probes>() {
                window.on_mouse_event(real_mouse::<MouseMoveEvent>);
                window.on_mouse_event(real_mouse::<MouseDownEvent>);
                window.on_mouse_event(real_mouse::<MouseUpEvent>);
                window.on_mouse_event(real_mouse::<ScrollEvent>);
                window.on_mouse_event(real_mouse::<MouseExitEvent>);
            }
        },
    )
    .absolute()
    .size_0()
}

static FAILED: AtomicBool = AtomicBool::new(false);

/// True after a step failed, for the exit code.
pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

/// Starts the replay after the shell's first frame, if steps are waiting.
pub fn start(window: &mut Window, cx: &mut Context<Shell>) {
    let Some(steps) = cx
        .try_global::<Replay>()
        .is_some()
        .then(|| cx.global_mut::<Replay>().0.take())
        .flatten()
    else {
        return;
    };
    // A move, a resize, or a change of activation sets GPUI's pointer to the
    // real one before the observers run, and the next frame's hover would
    // follow it there.
    cx.observe_window_bounds(window, |_, window, cx| {
        window.defer(cx, |window, cx| {
            pointer(REPLAY_AT.with(Cell::get), 0, window, cx)
        });
    })
    .detach();
    let shell = cx.weak_entity();
    // The first callback runs as the first frame starts, the second once
    // it has been drawn.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            let Some(entity) = shell.upgrade() else {
                return;
            };
            entity.update(cx, |_, cx| {
                cx.spawn_in(window, async move |shell, cx| run(shell, steps, cx).await)
                    .detach();
            });
        });
    });
}

async fn run(shell: WeakEntity<Shell>, steps: Vec<Step>, cx: &mut AsyncWindowContext) {
    let opened_on_editor = shell
        .read_with(cx, |shell, cx| shell.open_editor(cx).is_some())
        .unwrap_or(false);
    if opened_on_editor && open_editor(&shell, cx).await.is_err() {
        return;
    }
    let mut last = Duration::ZERO;
    let mut editor_state = EditorReplay::default();
    for (ix, step) in steps.into_iter().enumerate() {
        // Each step waits its gap after the previous one ran, so a stall
        // never bunches later steps together.
        cx.background_executor()
            .timer(step.at.saturating_sub(last))
            .await;
        last = step.at;
        let name = step.event.name();
        let ran: Result<(), String> = match step.event {
            Event::Editor(step) => match open_editor(&shell, cx).await {
                Ok(editor) => cx
                    .update(|window, cx| {
                        editor.update(cx, |editor, cx| {
                            editor.replay(step, &mut editor_state, window, cx)
                        })
                    })
                    .map_err(|_| "the window closed".into()),
                Err(reason) => Err(reason),
            },
            Event::Key(keystroke) | Event::Hold(keystroke) => window(cx, |window, cx| {
                window.dispatch_keystroke(keystroke, cx);
                Ok(())
            }),
            Event::Release(keystroke) => window(cx, |window, cx| {
                window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                Ok(())
            }),
            Event::Text(text) => window(cx, |window, cx| {
                type_text(&text, window, cx);
                Ok(())
            }),
            Event::Action(name) => window(cx, |window, cx| match cx.build_action(&name, None) {
                Ok(action) => {
                    window.dispatch_action(action, cx);
                    Ok(())
                }
                Err(_) => Err(format!("no action named {name}")),
            }),
            Event::Blur => window(cx, |window, cx| {
                window.blur(cx);
                Ok(())
            }),
            Event::Click(probe, clicks) => window(cx, |window, cx| {
                let at = probe_centre(&probe, window, cx)?;
                cx.global_mut::<Probes>().pressed.clear();
                pointer(at, clicks, window, cx);
                let pressed = &cx.global::<Probes>().pressed;
                if !pressed.contains(&(probe.name.as_str(), probe.nth)) {
                    return Err(format!("{probe} did not hear the press"));
                }
                Ok(())
            }),
            Event::Hover(probe) => window(cx, |window, cx| {
                let at = probe_centre(&probe, window, cx)?;
                pointer(at, 0, window, cx);
                Ok(())
            }),
            Event::Scroll(probe, notches) => window(cx, |window, cx| {
                let at = probe_centre(&probe, window, cx)?;
                pointer(at, 0, window, cx);
                INJECTING.with(|injecting| injecting.set(true));
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: at,
                        delta: ScrollDelta::Lines(point(0., -notches * editor::LINES_PER_NOTCH)),
                        ..ScrollEvent::default()
                    }),
                    cx,
                );
                INJECTING.with(|injecting| injecting.set(false));
                Ok(())
            }),
            Event::Wait(probe) => wait_for(&probe, cx).await,
            Event::Advance(by) => window(cx, |_, cx| {
                Clock::advance(by, cx);
                cx.refresh_windows();
                Ok(())
            }),
            Event::Stray(stray) => window(cx, |window, cx| {
                let at = point(px(1.), px(1.));
                let modifiers = Modifiers::default();
                let event = match stray {
                    Stray::Move => PlatformInput::MouseMove(MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers,
                    }),
                    Stray::Exit => PlatformInput::MouseExited(MouseExitEvent {
                        position: at,
                        pressed_button: None,
                        modifiers,
                    }),
                    Stray::Bounds => {
                        window.bounds_changed(cx);
                        return Ok(());
                    }
                };
                window.dispatch_event(event, cx);
                Ok(())
            }),
            Event::Quit => {
                println!("replay step={ix} quit unix-ms={}", unix_ms());
                let _ = cx.update(|_, cx| cx.quit());
                return;
            }
        };
        if let Err(reason) = ran {
            eprintln!("replay step={ix} {name} failed: {reason}");
            FAILED.store(true, Ordering::Relaxed);
            let _ = cx.update(|_, cx| cx.quit());
            return;
        }
        println!("replay step={ix} {name} unix-ms={}", unix_ms());
    }
}

/// Runs `step` on the window, or fails when the window has closed.
fn window(
    cx: &mut AsyncWindowContext,
    step: impl FnOnce(&mut Window, &mut App) -> Result<(), String>,
) -> Result<(), String> {
    cx.update(step)
        .unwrap_or_else(|_| Err("the window closed".into()))
}

/// The open Space's editor once its first measuring pass has settled. A
/// Space just opened may still be loading its document, so this waits up
/// to 2 seconds for an editor to appear, and as long as 10 for the pass.
async fn open_editor(
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncWindowContext,
) -> Result<Entity<DocumentEditor>, String> {
    let started = Instant::now();
    loop {
        let editor = shell
            .read_with(cx, |shell, cx| {
                shell
                    .open_editor(cx)
                    .map(|editor| (editor.read(cx).measured(), editor))
            })
            .map_err(|_| "the window closed".to_owned())?;
        match editor {
            Some((true, editor)) => return Ok(editor),
            Some((false, _)) if started.elapsed() < Duration::from_secs(10) => {}
            None if started.elapsed() < Duration::from_secs(2) => {}
            Some((false, _)) => return Err("the open editor never finished measuring".into()),
            None => return Err("no editor is open".into()),
        }
        cx.background_executor()
            .timer(Duration::from_millis(8))
            .await;
    }
}

/// The centre of a probe's visible part, when nothing that blocks the
/// mouse, such as a popup, covers it there.
fn probe_centre(probe: &ProbeAt, window: &Window, cx: &App) -> Result<Point<Pixels>, String> {
    let probes = cx.global::<Probes>();
    let painted = probes.find(probe).ok_or_else(|| {
        format!(
            "{probe} has not painted ({} {} probes painted)",
            probes.count(&probe.name),
            probe.name
        )
    })?;
    let at = painted.visible.center();
    if !painted.hitbox.is_hovered_at(at, window) {
        return Err(format!("{probe} is covered at its centre"));
    }
    Ok(at)
}

async fn wait_for(probe: &ProbeAt, cx: &mut AsyncWindowContext) -> Result<(), String> {
    let started = Instant::now();
    loop {
        let painted = cx
            .update(|_, cx| cx.global::<Probes>().find(probe).is_some())
            .map_err(|_| "the window closed".to_owned())?;
        if painted {
            return Ok(());
        }
        if started.elapsed() >= Duration::from_secs(2) {
            return Err(format!("{probe} did not paint within 2 seconds"));
        }
        cx.background_executor()
            .timer(Duration::from_millis(8))
            .await;
    }
}

/// Moves the mouse to `at`, then presses and releases the left button
/// `clicks` times there.
fn pointer(at: Point<Pixels>, clicks: usize, window: &mut Window, cx: &mut App) {
    INJECTING.with(|injecting| injecting.set(true));
    REPLAY_AT.with(|replay_at| replay_at.set(at));
    let modifiers = Modifiers::default();
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: at,
            pressed_button: None,
            modifiers,
        }),
        cx,
    );
    for click_count in 1..=clicks {
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers,
                click_count,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers,
                click_count,
            }),
            cx,
        );
    }
    INJECTING.with(|injecting| injecting.set(false));
}

fn type_text(text: &str, window: &mut Window, cx: &mut App) {
    for ch in text.chars() {
        let ch = ch.to_string();
        let keystroke = Keystroke {
            modifiers: Modifiers::default(),
            key: ch.clone(),
            key_char: Some(ch),
        };
        window.dispatch_keystroke(keystroke, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Vec<(u128, Event)> {
        parse(text)
            .unwrap()
            .into_iter()
            .map(|s| (s.at.as_millis(), s.event))
            .collect()
    }

    #[test]
    fn a_replay_file_reads_every_kind_of_window_step() {
        let probe = |name: &str, nth| ProbeAt {
            name: name.into(),
            nth,
        };
        let key = |key| Keystroke::parse(key).unwrap();
        let read = events(
            r#"[
                {"at": 0, "key": "ctrl-d"},
                {"at": 10, "text": "hé"},
                {"at": 11, "action": "editor::SelectLasso"},
                {"at": 18, "hold": "space"},
                {"at": 19, "release": "space"},
                {"at": 19, "blur": true},
                {"at": 20, "wait": "tasks-add"},
                {"at": 21, "click": "task-check", "nth": 3},
                {"at": 22, "click": "task-title", "nth": 1, "clicks": 2},
                {"at": 23, "hover": "task-row"},
                {"at": 23, "scroll": "linked-task", "nth": 2, "notches": -1.5},
                {"at": 24, "advance": "25m"},
                {"at": 24, "advance": "-5m"},
                {"at": 24, "stray": "exit"},
                {"at": 24, "stray": "bounds"},
                {"at": 25, "wheel": 1},
                {"at": 30, "quit": true}
            ]"#,
        );
        let window: Vec<(u128, Option<Event>)> = read
            .iter()
            .map(|(at, event)| (*at, Some(event.clone()).filter(|e| e.name() != "wheel")))
            .collect();
        assert_eq!(
            window,
            vec![
                (0, Some(Event::Key(key("ctrl-d")))),
                (10, Some(Event::Text("hé".into()))),
                (11, Some(Event::Action("editor::SelectLasso".into()))),
                (18, Some(Event::Hold(key("space")))),
                (19, Some(Event::Release(key("space")))),
                (19, Some(Event::Blur)),
                (20, Some(Event::Wait(probe("tasks-add", 0)))),
                (21, Some(Event::Click(probe("task-check", 3), 1))),
                (22, Some(Event::Click(probe("task-title", 1), 2))),
                (23, Some(Event::Hover(probe("task-row", 0)))),
                (23, Some(Event::Scroll(probe("linked-task", 2), -1.5))),
                (24, Some(Event::Advance(1_500_000))),
                (24, Some(Event::Advance(-300_000))),
                (24, Some(Event::Stray(Stray::Exit))),
                (24, Some(Event::Stray(Stray::Bounds))),
                (25, None),
                (30, Some(Event::Quit)),
            ]
        );
        assert!(matches!(read[15].1, Event::Editor(_)));
    }

    #[test]
    fn a_bad_replay_file_names_the_step() {
        let bad = |text: &str| parse(text).unwrap_err();
        assert_eq!(
            bad(r#"[{"at": 1}]"#),
            "step 0: no down, move, up, key, hold, release, text, action, wheel, touchpad, \
             pinch, blur, compose, commit, click, hover, scroll, wait, advance, stray, or quit"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "scroll": "linked-task"}]"#),
            "step 0: notches must be a number"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "action": 3}]"#),
            "step 0: action must be a name"
        );
        assert_eq!(
            bad(r#"[{"at": 5, "key": "a"}, {"at": 4, "key": "b"}]"#),
            "step 1: at goes back in time"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "down": {"page": 0, "x": 1, "y": 1}}]"#),
            "step 0: sheets count from 1"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "quit": true}, {"at": 1, "key": "a"}]"#),
            "step 0: quit must be the last step"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "click": 4}]"#),
            "step 0: click must name a probe"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "hover": "task-row", "nth": -1}]"#),
            "step 0: nth must be a whole number"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "click": "task-row", "clicks": 0}]"#),
            "step 0: clicks must be 1 or more"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "stray": "click"}]"#),
            "step 0: stray must be move, exit, or bounds"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "advance": "--5m"}]"#),
            "step 0: \"-5m\" is not a length such as 25m, 90s, 1500ms, 2h, or 3d"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "advance": "soon"}]"#),
            "step 0: \"soon\" is not a length such as 25m, 90s, 1500ms, 2h, or 3d"
        );
    }
}
