//! `--replay <file>`: timed steps fed to the app's windows once the main
//! window has drawn its first frame. No input goes through Windows, so a
//! replay moves no real cursor and needs no foreground. The real mouse
//! reaches no handler, in any window that draws `frame_start`, while a
//! replay runs.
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
//!   {"at": 38, "drag": "tab", "nth": 1, "to": "drop-beside", "to_nth": 0},
//!   {"at": 40, "key": "ctrl-d"},
//!   {"at": 200, "text": "Hello"},
//!   {"at": 250, "action": "editor::SelectEraser"},
//!   {"at": 350, "hold": "space"},
//!   {"at": 360, "repeat": "space"},
//!   {"at": 370, "release": "space"},
//!   {"at": 380, "blur": true},
//!   {"at": 390, "advance": "25m"},
//!   {"at": 395, "stray": "exit"},
//!   {"at": 400, "backup": "C:\\Flumen backup 2026-11-14.zip"},
//!   {"at": 410, "restore": "C:\\Flumen backup 2026-11-14.zip"},
//!   {"at": 415, "dropped": "C:\\Notes\\Vault"},
//!   {"at": 420, "quit": true}
//! ]
//! ```
//!
//! Pointer, wheel, pinch, IME, and image steps go to the editor that is
//! open when they run (see `editor/replay.rs`), and fail the replay when
//! none is. An image step runs until the images it adds have landed.
//! When the window opens on a Space, the replay starts once that editor's
//! first measuring pass settles, as replays always have.
//!
//! A probe is an element that registers where it painted under a name and
//! an index, such as `task-check` 0 (see `probe`). `click` sends a mouse
//! move, then a press and a release at the probe's centre, through the
//! window's own dispatch, so GPUI's hit test picks the handler; `clicks`
//! sends that many presses and releases, counting up, as a double-click
//! does, of the left button or of the one `button` names, `left`,
//! `right`, or `middle`. With `"mods": "ctrl" | "shift" | "ctrl-shift"` a
//! click holds those keys through one left click. `hover` sends only the
//! move, `by` logical pixels `[dx, dy]` from the probe's centre if given.
//! `scroll` sends the move, then a
//! wheel turn of `notches` notches of three lines there, down when
//! positive, to whatever scrolls under it, or with `"shift": true`
//! sideways, right when positive, as Windows reports `Shift`+wheel. `drag`
//! presses at a probe, moves
//! past the drag threshold, waits for probe `to` (number `to_nth`) to paint,
//! moves there `dx` pixels right of its centre, and lets go a frame later.
//! `press` presses the left button, or the `middle` one `button` names,
//! at a probe's centre, holds it `ms` ms (default 0), moves
//! the pointer `by` logical pixels `[dx, dy]` in eight steps a frame apart,
//! holds it there `after` ms (default 0), and lets go; the pointer stays where it is on the screen, so a window
//! that moves or grows under the press sees it where a real one would be.
//! `"mods"` holds keys through it, as a click's does: a press with a small
//! `by` and a hold is a hand's click, frames apart from down to up.
//! With `"away": true` the companion's bar also hears it lost the
//! foreground right after the press, as Windows may tell it when the disc
//! is clicked, before the release.
//! `wait` waits until the probe has
//! painted, up to 2 seconds. `nth` defaults to 0. A step naming a probe
//! that hasn't painted fails the replay. So does a `click` or `hover` on a
//! probe that something blocking the mouse, such as a popup, covers at its
//! centre, and a `click` whose press the probe's own listener didn't hear,
//! because a handler in front of it stopped the press.
//!
//! Keys go through GPUI's keystroke dispatch, so bindings fire, and text
//! goes through the input handler one character at a time, like typing.
//! `hold` presses a key without releasing it, and `release` lets it go.
//! `repeat` sends the key down again as Windows does while a key is held,
//! with GPUI's `is_held` set. An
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
//! Three windows take steps: `main`, the floating `icon`, and the `popup`.
//! `click`, `hover`, `scroll`, `wait`, `key`, `hold`, `repeat`, `release`, `text`,
//! `action`, and `blur` take `"window": "main" | "icon" | "popup"`, and go
//! to the main window without it. A step that carries a key its kind does
//! not read, such as a misspelt `"windw"`, is refused when the file is
//! read, so it can never run somewhere the file did not mean. A window is found by the name the code
//! that opened it registered (see `register`). A step whose window is not
//! open fails, and so does one whose window is open but hidden, because
//! GPUI would dispatch to a hidden window and a check could pass by typing
//! into a window nobody sees. `wait` waits, within its 2 seconds, for the
//! window to open and show as well as for the probe. Probes and the
//! replay's pointer belong to the window that painted them. Pointer,
//! editor, and `stray` steps go to the main window.
//!
//! `{"fail_saves": 3}` makes the next three saves fail, as a failing drive
//! would, after which saves work again; a large number keeps them failing
//! for the run. `{"slow_saves": 3000}` makes each save take that many
//! milliseconds longer, as a slow drive would, so a save the app waits for
//! doesn't finish in time; 0 ends it.
//!
//! `{"session_end": "main"}` asks the main window what Windows asks at a
//! shutdown, restart or sign-out, and prints `session-end allowed=..`; it
//! never ends the session.
//!
//! `{"active": true}` tells the main window it came to the front, and
//! `false` that it went behind another window, as switching windows does.
//! Only the window's own state changes: it never takes the foreground.
//! With `"by": "<probe>"` a click on that probe is what brings it there,
//! and lands before the window draws again.
//!
//! `{"close": "main"}` posts `WM_CLOSE` to the main window, as its Close
//! button does, so the window's own close handler decides what happens.
//! `{"gone": "main" | "icon" | "popup"}` waits up to 2 seconds until that
//! window is destroyed or hidden. It fails for a window that was never open
//! in this run, which would otherwise pass without anything having gone. When the main window is destroyed, the
//! replay ends with it at once and the app quits: a `gone main` among the
//! steps left passes, and any other step left fails, so a replay that
//! closes the app ends `close`, then `gone main`.
//!
//! `{"clipboard": <text>}` puts the text on the replay's own clipboard, which
//! a paste then reads, so a check never touches the real one.
//!
//! `{"answer": <path>}` answers the next backup, restore, export, or image picker
//! with that path, or with `{"fails": "<error>"}`, and presses nothing, so a
//! key step can press the button.
//!
//! `backup` opens Settings on Backup and presses **Back up now…** with the
//! save picker answered by its path, then waits for the backup to finish and
//! fails the replay if it failed. With `"nowait": true` it returns once the
//! press lands, so later steps run while the backup does. `restore` does the
//! same with **Restore from backup…**, and ends once the confirm dialog shows
//! or the backup is refused; the steps after it click
//! `settings-restore-confirm`'s buttons. Neither opens a real picker. The
//! launch that completes a restore does not run the replay again. In place
//! of its path, `backup`, `restore`, or `export` takes `{"fails": "<error>"}`
//! for a dialog that failed to open, and a backup or restore then ends once
//! Settings says so.
//!
//! An `os` step stands for an event that comes from Windows: `{"os":
//! "hotkey"}`, `"tray-click"`, `{"os": "tray-menu", "item": "toggle" |
//! "capture" | "open" | "quit"}`, `"click-away"`, `{"os": "drag-icon",
//! "by": [dx, dy]}` in physical pixels, and `"displays-changed"`. The
//! handler the app installed (see `on_os_step`) takes it. The step fails
//! when the app ignored it, or, with `"expect": "ignored"`, when the app
//! handled it. `tray-menu` with `quit`, like `quit`, must be the last step.
//!
//! Each step prints a line with the wall clock once it has run, so a script
//! can time a kill. When the app quits it prints `probes-painted names=`,
//! every probe that painted in the run, comma-separated, which
//! `scripts/check-keyboard.ps1` compares with its inventory. A step that fails prints `replay step=<n> <kind>
//! failed: <reason>` to stderr, and the app quits with exit code 3.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Context, DispatchPhase, Entity, Global,
    Hitbox, HitboxBehavior, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, OperatingSystem,
    Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Styled, WeakEntity, Window, WindowId,
    canvas, point, px,
};
use serde_json::Value;

use crate::clock::{self, Clock};
use crate::editor::{self, CanvasBackground, DocumentEditor, EditorReplay, EditorStep};
use crate::platform::{self, PathAnswer};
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
    /// Where a window step runs. Other steps keep `Main`.
    window: Target,
    event: Event,
}

/// A window a replay step can go to, by the name a replay file gives it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Target {
    Main,
    Icon,
    Popup,
}

impl Target {
    fn parse(name: &Value, field: &str) -> Result<Target, String> {
        match name.as_str() {
            Some("main") => Ok(Target::Main),
            Some("icon") => Ok(Target::Icon),
            Some("popup") => Ok(Target::Popup),
            _ => Err(format!("{field} must be main, icon, or popup")),
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Target::Main => "main",
            Target::Icon => "icon",
            Target::Popup => "popup",
        })
    }
}

/// An event that comes from Windows, which an `os` step stands for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OsEvent {
    /// The global hotkey was pressed.
    Hotkey,
    /// The tray icon was clicked.
    TrayClick,
    /// An item of the tray icon's menu was chosen.
    TrayMenu(platform::TrayItem),
    /// A click landed outside the popup.
    ClickAway,
    /// The icon was dragged by this many physical pixels, right and down.
    DragIcon { dx: i32, dy: i32 },
    /// A display was plugged, unplugged, or rearranged, or its scale changed.
    DisplaysChanged,
}

/// What the app did with an `OsEvent`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum OsOutcome {
    Handled,
    /// Nothing happened, and why.
    Ignored(String),
}

#[derive(Clone, PartialEq, Debug)]
enum Event {
    Editor(EditorStep),
    Key(Keystroke),
    Hold(Keystroke),
    Repeat(Keystroke),
    Release(Keystroke),
    Text(String),
    Action(String),
    /// Back up to this path, with the save picker answered, waiting for the
    /// backup to finish unless the bool is false.
    Backup(PathAnswer, bool),
    /// Read this backup and show its confirm dialog, with the open picker
    /// answered.
    Restore(PathAnswer),
    /// Opens this file or folder as a drop on the window does.
    Drop(PathBuf),
    /// Answers the export dialog, its path's extension picking the format
    /// and an optional `background` the picture's background, then clicks
    /// the open row menu's Export item.
    Export(PathAnswer, Option<CanvasBackground>),
    /// Answers the next backup, restore, or export picker and presses
    /// nothing, so a key or a click can press the button; an export's
    /// background as `Export` takes it.
    Answer(PathAnswer, Option<CanvasBackground>),
    /// Puts the text on the replay's own clipboard.
    Clipboard(String),
    Blur,
    /// The probe, how many presses, and the button.
    Click(ProbeAt, usize, MouseButton),
    /// A click with keys held, from a click step's `"mods"`: `ctrl`,
    /// `shift`, or `ctrl-shift`.
    ModClick(ProbeAt, Modifiers),
    /// The probe, and how far from its centre in logical pixels.
    Hover(ProbeAt, [f32; 2]),
    /// Presses at the probe, holds for the ms, moves by the logical pixels,
    /// and lets go.
    Press(ProbeAt, [f32; 2], [u64; 2], bool, MouseButton, Modifiers),
    /// A probe, the notches, and whether `Shift` is held.
    Scroll(ProbeAt, f32, bool),
    /// Drags from one probe to another, `dx` pixels right of its centre.
    Drag(ProbeAt, ProbeAt, f32),
    Wait(ProbeAt),
    Advance(i64),
    Stray(Stray),
    /// The main window comes to the front, or goes behind another one.
    Active(bool, Option<ProbeAt>),
    Close,
    Gone(Target),
    /// The event, and whether the step expects the app to ignore it.
    Os(OsEvent, bool),
    /// A PDF step (see `pdf/replay.rs`).
    Pdf(crate::pdf::replay::PdfStep),
    /// Fails the next this many saves.
    FailSaves(u32),
    /// Makes each save take this many milliseconds longer.
    SlowSaves(u32),
    /// Asks the main window whether the Windows session may end.
    SessionEnd,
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
            Event::Repeat(_) => "repeat",
            Event::Release(_) => "release",
            Event::Text(_) => "text",
            Event::Action(_) => "action",
            Event::Backup(..) => "backup",
            Event::Restore(_) => "restore",
            Event::Drop(_) => "dropped",
            Event::Export(..) => "export",
            Event::Answer(..) => "answer",
            Event::Clipboard(_) => "clipboard",
            Event::Blur => "blur",
            Event::Click(..) | Event::ModClick(..) => "click",
            Event::Hover(..) => "hover",
            Event::Press(..) => "press",
            Event::Scroll(..) => "scroll",
            Event::Drag(..) => "drag",
            Event::Wait(_) => "wait",
            Event::Advance(_) => "advance",
            Event::Stray(_) => "stray",
            Event::Active(..) => "active",
            Event::Close => "close",
            Event::Gone(_) => "gone",
            Event::Os(..) => "os",
            Event::Pdf(_) => "pdf",
            Event::FailSaves(_) => "fail_saves",
            Event::SlowSaves(_) => "slow_saves",
            Event::SessionEnd => "session_end",
            Event::Quit => "quit",
        }
    }

    /// The key that names this kind of step in a replay file, and the keys
    /// it reads besides that one and `at`.
    fn keys(&self, step: &Value) -> (&'static str, Vec<&'static str>) {
        let fields: &[&str] = match self {
            Event::Editor(_) => {
                let (kind, fields) =
                    editor::replay_step_kind(step).expect("an editor step names its kind");
                return (kind, fields.to_vec());
            }
            Event::Key(_)
            | Event::Hold(_)
            | Event::Repeat(_)
            | Event::Release(_)
            | Event::Text(_)
            | Event::Action(_)
            | Event::Restore(_)
            | Event::Blur => &["window"],
            Event::Drop(_) | Event::Clipboard(_) => &[],
            Event::Backup(..) => &["window", "nowait"],
            Event::Export(..) | Event::Answer(..) => &["background"],
            Event::Click(..) => &["nth", "clicks", "button", "window"],
            Event::ModClick(..) => &["nth", "mods", "window"],
            Event::Hover(..) => &["nth", "by", "window"],
            Event::Wait(_) => &["nth", "window"],
            Event::Press(..) => &[
                "nth", "by", "ms", "after", "away", "button", "mods", "window",
            ],
            Event::Scroll(..) => &["nth", "notches", "shift", "window"],
            Event::Drag(..) => &["nth", "to", "to_nth", "dx"],
            Event::Active(..) => &["by"],
            Event::Os(OsEvent::TrayMenu(_), _) => &["expect", "item"],
            Event::Os(OsEvent::DragIcon { .. }, _) => &["expect", "by"],
            Event::Os(..) => &["expect"],
            Event::Pdf(_) => crate::pdf::replay::FIELDS,
            Event::Advance(_)
            | Event::Stray(_)
            | Event::Close
            | Event::Gone(_)
            | Event::FailSaves(_)
            | Event::SlowSaves(_)
            | Event::SessionEnd
            | Event::Quit => &[],
        };
        (self.name(), fields.to_vec())
    }

    /// Whether the app quits once this step has run.
    fn ends_app(&self) -> bool {
        matches!(
            self,
            Event::Quit | Event::Os(OsEvent::TrayMenu(platform::TrayItem::Quit), _)
        )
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
    if let Some(ix) = parsed.iter().position(|step| step.event.ends_app())
        && ix + 1 != parsed.len()
    {
        let kind = match parsed[ix].event {
            Event::Quit => "quit",
            _ => "tray-menu quit",
        };
        return Err(format!("step {ix}: {kind} must be the last step"));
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
    } else if let Some(pdf) = crate::pdf::replay::parse(step) {
        Event::Pdf(pdf?)
    } else if let Some(key) = step.get("key") {
        Event::Key(keystroke(key)?)
    } else if let Some(key) = step.get("hold") {
        Event::Hold(keystroke(key)?)
    } else if let Some(key) = step.get("repeat") {
        Event::Repeat(keystroke(key)?)
    } else if let Some(key) = step.get("release") {
        Event::Release(keystroke(key)?)
    } else if let Some(text) = step.get("text") {
        Event::Text(text.as_str().ok_or("text must be a string")?.to_owned())
    } else if let Some(action) = step.get("action") {
        Event::Action(action.as_str().ok_or("action must be a name")?.to_owned())
    } else if let Some(path) = step.get("backup") {
        let wait = match step.get("nowait") {
            None => true,
            Some(nowait) => !nowait.as_bool().ok_or("nowait must be true or false")?,
        };
        Event::Backup(parse_answer(path, "backup")?, wait)
    } else if let Some(path) = step.get("restore") {
        Event::Restore(parse_answer(path, "restore")?)
    } else if let Some(path) = step.get("dropped") {
        Event::Drop(
            path.as_str()
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .ok_or("dropped must be a path")?,
        )
    } else if let Some(path) = step.get("export") {
        Event::Export(parse_answer(path, "export")?, parse_backdrop(step)?)
    } else if let Some(path) = step.get("answer") {
        Event::Answer(parse_answer(path, "answer")?, parse_backdrop(step)?)
    } else if let Some(text) = step.get("clipboard") {
        Event::Clipboard(text.as_str().ok_or("clipboard must be text")?.to_owned())
    } else if step.get("blur").is_some() {
        Event::Blur
    } else if step.get("click").is_some() && step.get("mods").is_some() {
        Event::ModClick(probe("click")?, parse_mods(step)?)
    } else if step.get("click").is_some() {
        let clicks = step.get("clicks").map_or(Some(1), Value::as_u64);
        let clicks = clicks
            .filter(|n| *n >= 1)
            .ok_or("clicks must be 1 or more")?;
        let button = match step.get("button").map(Value::as_str) {
            None | Some(Some("left")) => MouseButton::Left,
            Some(Some("right")) => MouseButton::Right,
            Some(Some("middle")) => MouseButton::Middle,
            _ => return Err("button must be left, right, or middle".into()),
        };
        Event::Click(probe("click")?, clicks as usize, button)
    } else if step.get("hover").is_some() {
        let by = match step.get("by").map(|by| {
            by.as_array()
                .map(|v| v.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
        }) {
            None => vec![0., 0.],
            Some(Some(Some(by))) if by.len() == 2 => by,
            _ => return Err("by must be [dx, dy]".into()),
        };
        Event::Hover(probe("hover")?, [by[0] as f32, by[1] as f32])
    } else if step.get("press").is_some() {
        let by = match step.get("by").map(|by| {
            by.as_array()
                .map(|v| v.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
        }) {
            None => vec![0., 0.],
            Some(Some(Some(by))) if by.len() == 2 => by,
            _ => return Err("by must be [dx, dy]".into()),
        };
        let hold = step
            .get("ms")
            .map_or(Some(0), Value::as_u64)
            .ok_or("ms must be a whole number")?;
        let after = step
            .get("after")
            .map_or(Some(0), Value::as_u64)
            .ok_or("after must be a whole number")?;
        let away = step
            .get("away")
            .map_or(Some(false), Value::as_bool)
            .ok_or("away must be true or false")?;
        let button = match step.get("button").map(Value::as_str) {
            None | Some(Some("left")) => MouseButton::Left,
            Some(Some("middle")) => MouseButton::Middle,
            _ => return Err("button must be left or middle".into()),
        };
        Event::Press(
            probe("press")?,
            [by[0] as f32, by[1] as f32],
            [hold, after],
            away,
            button,
            parse_mods(step)?,
        )
    } else if step.get("scroll").is_some() {
        let notches = step["notches"].as_f64().ok_or("notches must be a number")?;
        let shift = match step.get("shift") {
            None => false,
            Some(shift) => shift.as_bool().ok_or("shift must be true or false")?,
        };
        Event::Scroll(probe("scroll")?, notches as f32, shift)
    } else if step.get("drag").is_some() {
        let to = ProbeAt {
            name: step["to"]
                .as_str()
                .ok_or("to must name a probe")?
                .to_owned(),
            nth: step
                .get("to_nth")
                .map_or(Some(0), Value::as_u64)
                .ok_or("to_nth must be a whole number")? as usize,
        };
        let dx = step
            .get("dx")
            .map_or(Some(0.), Value::as_f64)
            .ok_or("dx must be a number")?;
        Event::Drag(probe("drag")?, to, dx as f32)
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
    } else if let Some(active) = step.get("active") {
        let by = match step.get("by") {
            None => None,
            Some(probe) => Some(ProbeAt {
                name: probe.as_str().ok_or("by must name a probe")?.to_owned(),
                nth: 0,
            }),
        };
        Event::Active(active.as_bool().ok_or("active must be true or false")?, by)
    } else if let Some(window) = step.get("close") {
        if window.as_str() != Some("main") {
            return Err("close must be main".into());
        }
        Event::Close
    } else if let Some(window) = step.get("gone") {
        Event::Gone(Target::parse(window, "gone")?)
    } else if let Some(os) = step.get("os") {
        let expect_ignored = match step.get("expect") {
            None => false,
            Some(expect) if expect.as_str() == Some("ignored") => true,
            Some(_) => return Err("expect must be ignored".into()),
        };
        Event::Os(parse_os(os, step)?, expect_ignored)
    } else if let Some(count) = step.get("fail_saves") {
        Event::FailSaves(
            count
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("fail_saves must be a count")?,
        )
    } else if let Some(ms) = step.get("slow_saves") {
        Event::SlowSaves(
            ms.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("slow_saves must be a count of milliseconds")?,
        )
    } else if let Some(window) = step.get("session_end") {
        if window.as_str() != Some("main") {
            return Err("session_end must be main".into());
        }
        Event::SessionEnd
    } else if step.get("quit").is_some() {
        Event::Quit
    } else {
        return Err(
            "no down, move, up, key, hold, repeat, release, text, action, backup, \
             restore, export, answer, wheel, touchpad, pinch, blur, compose, commit, click, hover, scroll, \
             wait, advance, stray, close, gone, os, fail_saves, slow_saves, session_end, or quit"
                .into(),
        );
    };
    // A key the step's kind does not read would be ignored, and the step
    // would run as if it were not there.
    let (kind, fields) = event.keys(step);
    let unread = step.as_object().and_then(|keys| {
        keys.keys()
            .find(|key| *key != "at" && *key != kind && !fields.contains(&key.as_str()))
    });
    if let Some(key) = unread {
        return Err(format!("{kind} takes no {key}"));
    }
    let window = match step.get("window") {
        None => Target::Main,
        Some(window) => Target::parse(window, "window")?,
    };
    Ok(Step {
        at: Duration::from_millis(at),
        window,
        event,
    })
}

/// An export step's `background`: light, dark, or transparent.
fn parse_backdrop(step: &Value) -> Result<Option<CanvasBackground>, String> {
    match step.get("background").map(Value::as_str) {
        None => Ok(None),
        Some(Some(key)) => CanvasBackground::ALL
            .into_iter()
            .find(|bg| bg.key() == key)
            .map(Some)
            .ok_or_else(|| "background must be light, dark, or transparent".into()),
        Some(None) => Err("background must be a name".into()),
    }
}

/// A step's `"mods"`, the keys a click or a press holds: `ctrl`, `shift`,
/// or `ctrl-shift`, or none.
fn parse_mods(step: &Value) -> Result<Modifiers, String> {
    let (control, shift) = match step.get("mods").map(Value::as_str) {
        None => (false, false),
        Some(Some("ctrl")) => (true, false),
        Some(Some("shift")) => (false, true),
        Some(Some("ctrl-shift")) => (true, true),
        _ => return Err("mods must be ctrl, shift, or ctrl-shift".into()),
    };
    Ok(Modifiers {
        control,
        shift,
        ..Modifiers::default()
    })
}

fn parse_answer(picked: &Value, kind: &str) -> Result<PathAnswer, String> {
    if let Some(error) = picked.get("fails") {
        let error = error
            .as_str()
            .ok_or_else(|| format!("{kind}'s fails must be the error text"))?;
        return Ok(Err(error.to_owned()));
    }
    match picked.as_str() {
        Some(path) if !path.is_empty() => Ok(Ok(PathBuf::from(path))),
        _ => Err(format!("{kind} must name a file path")),
    }
}

fn parse_os(os: &Value, step: &Value) -> Result<OsEvent, String> {
    Ok(match os.as_str() {
        Some("hotkey") => OsEvent::Hotkey,
        Some("tray-click") => OsEvent::TrayClick,
        Some("tray-menu") => OsEvent::TrayMenu(
            step.get("item")
                .and_then(Value::as_str)
                .and_then(platform::TrayItem::named)
                .ok_or("tray-menu needs an item: toggle, capture, open, or quit")?,
        ),
        Some("click-away") => OsEvent::ClickAway,
        Some("drag-icon") => {
            let by = step.get("by").and_then(Value::as_array);
            let pixels = |ix: usize| {
                by.and_then(|by| by.get(ix))
                    .and_then(Value::as_i64)
                    .and_then(|n| i32::try_from(n).ok())
            };
            match (by.map(Vec::len), pixels(0), pixels(1)) {
                (Some(2), Some(dx), Some(dy)) => OsEvent::DragIcon { dx, dy },
                _ => return Err("drag-icon needs by: [dx, dy] in whole pixels".into()),
            }
        }
        Some("displays-changed") => OsEvent::DisplaysChanged,
        _ => {
            return Err(
                "os must be hotkey, tray-click, tray-menu, click-away, drag-icon, \
                        or displays-changed"
                    .into(),
            );
        }
    })
}

/// Where each probe painted in each window's last frame, and the windows a
/// step can go to. Present only under `--replay`.
#[derive(Default)]
pub struct Probes {
    painted: Vec<Painted>,
    /// The probes a replayed press reached, in the order their listeners
    /// heard it.
    pressed: Vec<(&'static str, usize)>,
    /// Where the replay last put each window's pointer. A window it never
    /// pointed into has it outside, so wherever the real pointer was hovers
    /// nothing.
    pointers: HashMap<WindowId, Point<Pixels>>,
    /// The window the replay last moved the pointer in, which the pointer
    /// is over until a step moves it in another.
    last_pointer: Option<WindowId>,
    windows: HashMap<Target, AnyWindowHandle>,
    /// Every target a window registered as in this run, open or not.
    opened: HashSet<Target>,
    /// Every probe name that painted in this run, which a check compares
    /// with the controls it knows.
    seen: BTreeSet<&'static str>,
    /// How many frames each window has begun, so a wait can tell a frame
    /// drawn after it began from the one before.
    frames: HashMap<WindowId, u64>,
    /// The replay's own clipboard: what its last copy put there.
    clipboard: Option<gpui::ClipboardItem>,
    /// Whether it holds the picture of a canvas box copied whole.
    box_picture: bool,
}

struct Painted {
    window: WindowId,
    name: &'static str,
    nth: usize,
    /// The part inside the content mask.
    visible: Bounds<Pixels>,
    hitbox: Hitbox,
}

impl Global for Probes {}

impl Probes {
    fn find(&self, window: WindowId, probe: &ProbeAt) -> Option<&Painted> {
        self.painted.iter().find(|painted| {
            painted.window == window && painted.name == probe.name && painted.nth == probe.nth
        })
    }

    fn count(&self, window: WindowId, name: &str) -> usize {
        self.painted
            .iter()
            .filter(|p| p.window == window && p.name == name)
            .count()
    }

    /// Puts `window`'s pointer at `at`, which takes it off every other
    /// window.
    fn point(&mut self, window: WindowId, at: Point<Pixels>) {
        self.pointers.insert(window, at);
        self.last_pointer = Some(window);
    }

    fn pointer(&self, window: WindowId) -> Point<Pixels> {
        self.pointers
            .get(&window)
            .copied()
            .unwrap_or(point(px(-1.), px(-1.)))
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

/// The line naming every probe that painted in this run, for the report
/// printed at quit.
pub fn painted_line(cx: &App) -> Option<String> {
    let probes = cx.try_global::<Probes>()?;
    let names: Vec<&str> = probes.seen.iter().copied().collect();
    Some(format!("probes-painted names={}", names.join(",")))
}

/// Whether probe `name` has painted in view so far in the frame `window` is
/// painting, for a report of what shows at the same time.
pub fn painted_now(name: &str, window: &Window, cx: &App) -> bool {
    cx.try_global::<Probes>()
        .is_some_and(|probes| probes.count(window.window_handle().window_id(), name) > 0)
}

/// While a replay runs, whether its pointer is over `window`: the last
/// pointer step went to that window. `None` when no replay runs, and the
/// real pointer says.
pub fn pointer_over(window: WindowId, cx: &App) -> Option<bool> {
    cx.try_global::<Probes>()
        .map(|probes| probes.last_pointer == Some(window))
}

/// Whether probes register, which is only while a replay runs.
pub fn probing(cx: &App) -> bool {
    cx.has_global::<Probes>()
}

/// Puts `text` on the clipboard. A replay has a clipboard of its own, as
/// its paste step has, since it may run while someone uses the PC: the
/// text is printed as `clipboard-copy chars=<n> text="..."` and the real
/// clipboard is left alone.
pub fn copy_text(text: String, cx: &mut App) {
    if probing(cx) {
        println!(
            "clipboard-copy chars={} text={text:?}",
            text.chars().count()
        );
    }
    write_clipboard(gpui::ClipboardItem::new_string(text), cx);
}

/// Puts `item` on the clipboard: every copy in the app goes through here.
/// While a replay runs it goes on the replay's own clipboard, which
/// `read_clipboard` reads back, so a check run while someone uses the PC
/// never takes or leaves what they copied.
pub fn write_clipboard(item: gpui::ClipboardItem, cx: &mut App) {
    if probing(cx) {
        let probes = cx.global_mut::<Probes>();
        probes.clipboard = Some(item);
        probes.box_picture = false;
        return;
    }
    cx.write_to_clipboard(item);
}

/// Puts a copied picture on the replay's own clipboard while one runs, as
/// `platform::copy_png` does on the real one.
pub fn hold_picture(png: &[u8], boxed: bool, cx: &mut App) {
    if !probing(cx) {
        return;
    }
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.to_vec());
    write_clipboard(gpui::ClipboardItem::new_image(&image), cx);
    cx.global_mut::<Probes>().box_picture = boxed;
}

/// Whether the clipboard, the replay's own while one runs, holds the picture
/// of a canvas box copied whole.
pub fn holds_box_picture(cx: &App) -> bool {
    match cx.try_global::<Probes>() {
        Some(probes) => probes.box_picture,
        None => crate::platform::holds_box_picture(),
    }
}

/// What a paste reads: the replay's own clipboard while one runs, else the
/// real one.
pub fn read_clipboard(cx: &App) -> Option<gpui::ClipboardItem> {
    match cx.try_global::<Probes>() {
        Some(probes) => probes.clipboard.clone(),
        None => cx.read_from_clipboard(),
    }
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
    cx.global_mut::<Probes>().seen.insert(name);
    cx.global_mut::<Probes>().painted.push(Painted {
        window: window.window_handle().window_id(),
        name,
        nth,
        visible,
        hitbox,
    });
}

thread_local! {
    /// Set while the replay dispatches its own mouse events.
    static INJECTING: Cell<bool> = const { Cell::new(false) };
    /// The keys a `"mods"` click holds while it runs.
    static HELD: Cell<Modifiers> = Cell::new(Modifiers::default());
}

/// The first child of a window's root. It forgets the window's last frame
/// of probes before any element registers again, and while a replay runs
/// it stops the real mouse in the capture phase, before any handler sees
/// it.
pub fn frame_start() -> impl IntoElement {
    fn real_mouse<E>(_: &E, phase: DispatchPhase, window: &mut Window, cx: &mut App) {
        if phase == DispatchPhase::Capture && !INJECTING.with(Cell::get) {
            cx.stop_propagation();
            // GPUI moved its pointer to the real one before any handler ran,
            // and the next frame's hover would follow it there.
            window.defer(cx, put_pointer_back);
        }
    }
    canvas(
        |_, window, cx| {
            if cx.has_global::<Probes>() {
                let this = window.window_handle().window_id();
                let probes = cx.global_mut::<Probes>();
                probes.painted.retain(|painted| painted.window != this);
                *probes.frames.entry(this).or_default() += 1;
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

fn put_pointer_back(window: &mut Window, cx: &mut App) {
    let at = cx
        .global::<Probes>()
        .pointer(window.window_handle().window_id());
    // The real pointer passing over a window doesn't take the replay's
    // pointer there.
    let last = cx.global::<Probes>().last_pointer;
    pointer(at, 0, MouseButton::Left, window, cx);
    cx.global_mut::<Probes>().last_pointer = last;
}

/// Makes `window` the one replay steps naming `target` go to, while a
/// replay runs. Call it as the window opens, from its root view, and call
/// `forget` as it closes. Opening another window under the same name
/// replaces it.
pub fn register<V: 'static>(target: Target, window: &mut Window, cx: &mut Context<V>) {
    if !cx.has_global::<Probes>() {
        return;
    }
    let handle = window.window_handle();
    cx.global_mut::<Probes>().opened.insert(target);
    let replaced = cx.global_mut::<Probes>().windows.insert(target, handle);
    if let Some(old) = replaced.filter(|old| *old != handle) {
        forget_window(old.window_id(), cx);
    }
    // A move, a resize, or a change of activation sets GPUI's pointer to the
    // real one before the observers run, and the next frame's hover would
    // follow it there.
    cx.observe_window_bounds(window, |_, window, cx| {
        window.defer(cx, put_pointer_back);
    })
    .detach();
}

/// Stops replay steps naming `target` from finding a window, and drops
/// what the window painted.
pub fn forget(target: Target, cx: &mut App) {
    if !cx.has_global::<Probes>() {
        return;
    }
    if let Some(handle) = cx.global_mut::<Probes>().windows.remove(&target) {
        forget_window(handle.window_id(), cx);
    }
}

fn forget_window(window: WindowId, cx: &mut App) {
    let probes = cx.global_mut::<Probes>();
    probes.painted.retain(|painted| painted.window != window);
    probes.pointers.remove(&window);
}

/// What takes `os` steps: the app's own path for each event Windows would
/// send.
#[derive(Clone)]
struct OsSteps(Rc<OsHandler>);

type OsHandler = dyn Fn(OsEvent, &mut App) -> OsOutcome;

impl Global for OsSteps {}

/// Installs what takes `os` steps, while a replay runs. It runs with the
/// app borrowed, inside the replay's turn, so it must hand the event to the
/// app as the real source does and return, not call into Windows. Without
/// it every `os` step fails.
pub fn on_os_step(handler: impl Fn(OsEvent, &mut App) -> OsOutcome + 'static, cx: &mut App) {
    if cx.has_global::<Probes>() {
        cx.set_global(OsSteps(Rc::new(handler)));
    }
}

static FAILED: AtomicBool = AtomicBool::new(false);

/// True after a step failed, for the exit code.
pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

/// The steps and how far the replay has got, shared by the task that runs
/// them and the handler that ends them when the main window is destroyed.
struct Run {
    steps: Vec<Step>,
    /// The first step that has not printed its line.
    next: usize,
    ended: bool,
}

impl Run {
    /// Prints the step's line, and on a failure ends the replay and quits.
    /// False once the replay has ended.
    fn report(&mut self, ix: usize, ran: Result<(), String>, cx: &mut App) -> bool {
        let name = self.steps[ix].event.name();
        self.next = ix + 1;
        match ran {
            Ok(()) => {
                println!("replay step={ix} {name} unix-ms={}", unix_ms());
                if self.next == self.steps.len() {
                    self.ended = true;
                }
            }
            Err(reason) => {
                eprintln!("replay step={ix} {name} failed: {reason}");
                FAILED.store(true, Ordering::Relaxed);
                self.ended = true;
                cx.quit();
            }
        }
        !self.ended
    }

    /// The main window was destroyed, so no step can run in it again. A
    /// `gone main` left passes, and the first other step left fails.
    fn main_destroyed(&mut self, cx: &mut App) {
        while !self.ended {
            let ran = match self.steps[self.next].event {
                Event::Gone(Target::Main) => Ok(()),
                _ => Err("the main window was destroyed".into()),
            };
            self.report(self.next, ran, cx);
        }
        cx.quit();
    }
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
    register(Target::Main, window, cx);
    let run = Rc::new(RefCell::new(Run {
        ended: steps.is_empty(),
        steps,
        next: 0,
    }));
    let main = window.window_handle().window_id();
    let ending = run.clone();
    cx.on_window_closed(move |cx, closed| {
        let mut run = ending.borrow_mut();
        if closed == main && !run.ended {
            run.main_destroyed(cx);
        }
    })
    .detach();
    // The first callback runs as the first frame starts, the second once
    // it has been drawn.
    let shell = cx.weak_entity();
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |_, cx| {
            cx.spawn(async move |cx| steps_of(run, shell, cx).await)
                .detach();
        });
    });
}

async fn steps_of(run: Rc<RefCell<Run>>, shell: WeakEntity<Shell>, cx: &mut AsyncApp) {
    let opened_on_editor = shell
        .read_with(cx, |shell, cx| shell.open_editor(cx).is_some())
        .unwrap_or(false);
    if opened_on_editor && let Err(reason) = open_editor(&shell, cx).await {
        // The run fails as a step does, so the exit code says so.
        let next = run.borrow().next;
        if !run.borrow().ended {
            cx.update(|cx| {
                run.borrow_mut()
                    .report(next, Err(format!("before it: {reason}")), cx)
            });
        }
        return;
    }
    let mut last = Duration::ZERO;
    let mut editor_state = EditorReplay::default();
    loop {
        let (ix, step) = {
            let run = run.borrow();
            if run.ended {
                return;
            }
            (run.next, run.steps[run.next].clone())
        };
        // Each step waits its gap after the previous one ran, so a stall
        // never bunches later steps together.
        cx.background_executor()
            .timer(step.at.saturating_sub(last))
            .await;
        last = step.at;
        if run.borrow().ended {
            return;
        }
        let ran = one_step(step, &shell, &mut editor_state, cx).await;
        let going = cx.update(|cx| {
            let mut run = run.borrow_mut();
            !run.ended && run.report(ix, ran, cx)
        });
        if !going {
            return;
        }
    }
}

async fn one_step(
    step: Step,
    shell: &WeakEntity<Shell>,
    editor_state: &mut EditorReplay,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let target = step.window;
    match step.event {
        Event::Editor(step) => {
            let editor = open_editor(shell, cx).await?;
            let adds = step.adds_images();
            let before = cx.update(|cx| editor.read(cx).intakes().finished);
            if let EditorStep::Pick(paths, with) = step {
                editor.update(cx, |editor, _| editor.answer_pick(paths));
                let button = ProbeAt {
                    name: with.unwrap_or_else(|| "bar-image".into()),
                    nth: 0,
                };
                on(Target::Main, cx, |window, cx| {
                    click(&button, 1, MouseButton::Left, window, cx)
                })?;
            } else {
                on(Target::Main, cx, |window, cx| {
                    editor.update(cx, |editor, cx| {
                        editor.replay(step, editor_state, window, cx)
                    })
                })?;
            }
            match adds {
                true => images_added(&editor, before, cx).await,
                false => Ok(()),
            }
        }
        Event::Key(keystroke) | Event::Hold(keystroke) => on(target, cx, |window, cx| {
            window.dispatch_keystroke(keystroke, cx);
            Ok(())
        }),
        Event::Repeat(keystroke) => on(target, cx, |window, cx| {
            let held = KeyDownEvent {
                keystroke,
                is_held: true,
                prefer_character_input: false,
            };
            window.dispatch_event(PlatformInput::KeyDown(held), cx);
            Ok(())
        }),
        Event::Release(keystroke) => on(target, cx, |window, cx| {
            window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
            Ok(())
        }),
        Event::Text(text) => on(target, cx, |window, cx| {
            type_text(&text, window, cx);
            Ok(())
        }),
        Event::Action(name) => on(target, cx, |window, cx| {
            match cx.build_action(&name, None) {
                Ok(action) => {
                    window.dispatch_action(action, cx);
                    Ok(())
                }
                Err(_) => Err(format!("no action named {name}")),
            }
        }),
        Event::Backup(path, wait) => backup_step(path, wait, shell, cx).await,
        Event::Restore(path) => restore_step(path, shell, cx).await,
        Event::Drop(path) => {
            let library = shell
                .read_with(cx, |shell, _| shell.library())
                .map_err(|_| "the main window is not open".to_owned())?;
            cx.update(|cx| crate::open_file::open_paths(vec![path], library, cx));
            Ok(())
        }
        Event::Clipboard(text) => {
            cx.update(|cx| write_clipboard(gpui::ClipboardItem::new_string(text), cx));
            Ok(())
        }
        Event::Answer(path, backdrop) => shell
            .update(cx, |shell, cx| {
                // A picker of images, such as a cover's, takes it too.
                if let (Ok(path), Some(editor)) = (&path, shell.open_editor(cx)) {
                    editor.update(cx, |editor, _| editor.answer_pick(vec![path.clone()]));
                }
                shell.answer_picker(path.clone(), cx);
                shell.answer_export(path, backdrop, cx);
            })
            .map_err(|_| "the main window is not open".to_owned()),
        Event::Export(path, backdrop) => {
            shell
                .update(cx, |shell, cx| shell.answer_export(path, backdrop, cx))
                .map_err(|_| "the main window is not open".to_owned())?;
            on(Target::Main, cx, |window, cx| {
                click(
                    &ProbeAt {
                        name: "row-menu-export".into(),
                        nth: 0,
                    },
                    1,
                    MouseButton::Left,
                    window,
                    cx,
                )
            })
        }
        Event::Blur => on(target, cx, |window, cx| {
            window.blur(cx);
            Ok(())
        }),
        Event::ModClick(probe, mods) => on(target, cx, |window, cx| {
            HELD.with(|held| held.set(mods));
            let clicked = click(&probe, 1, MouseButton::Left, window, cx);
            HELD.with(|held| held.set(Modifiers::default()));
            clicked
        }),
        Event::Click(probe, clicks, button) => on(target, cx, |window, cx| {
            click(&probe, clicks, button, window, cx)
        }),
        Event::Hover(probe, [dx, dy]) => on(target, cx, |window, cx| {
            let at = probe_centre(&probe, window, cx)? + point(px(dx), px(dy));
            pointer(at, 0, MouseButton::Left, window, cx);
            Ok(())
        }),
        Event::Scroll(probe, notches, shift) => on(target, cx, |window, cx| {
            let at = probe_centre(&probe, window, cx)?;
            pointer(at, 0, MouseButton::Left, window, cx);
            INJECTING.with(|injecting| injecting.set(true));
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: at,
                    // `Shift` turns the wheel sideways, as the Windows
                    // backend reports it.
                    delta: ScrollDelta::Lines(match shift {
                        true => point(-notches * editor::LINES_PER_NOTCH, 0.),
                        false => point(0., -notches * editor::LINES_PER_NOTCH),
                    }),
                    modifiers: Modifiers {
                        shift,
                        ..Modifiers::default()
                    },
                    ..ScrollEvent::default()
                }),
                cx,
            );
            INJECTING.with(|injecting| injecting.set(false));
            Ok(())
        }),
        Event::Press(probe, by, hold, away, button, mods) => {
            press_step(target, &probe, by, hold, away, button, mods, cx).await
        }
        Event::Wait(probe) => wait_for(target, &probe, cx).await,
        Event::Drag(from, to, dx) => drag_step(&from, &to, dx, cx).await,
        Event::Advance(by) => {
            cx.update(|cx| {
                Clock::advance(by, cx);
                cx.refresh_windows();
            });
            Ok(())
        }
        Event::Stray(stray) => on(Target::Main, cx, |window, cx| {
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
        Event::Active(active, by) => tell_active(active, by, cx).await,
        Event::Close => on(Target::Main, cx, |window, _| {
            if !platform::request_close(platform::Hwnd::of(window)) {
                return Err("Windows refused WM_CLOSE".into());
            }
            Ok(())
        }),
        Event::Gone(target) => gone(target, cx).await,
        Event::Pdf(step) => pdf_step(step, shell, cx).await,
        Event::Os(event, expect_ignored) => cx.update(|cx| {
            let handler = cx.try_global::<OsSteps>().cloned();
            let Some(OsSteps(handler)) = handler else {
                return Err("nothing takes os steps in this build".into());
            };
            match (handler(event, cx), expect_ignored) {
                (OsOutcome::Handled, false) | (OsOutcome::Ignored(_), true) => Ok(()),
                (OsOutcome::Ignored(why), false) => Err(format!("the app ignored it: {why}")),
                (OsOutcome::Handled, true) => {
                    Err("the app handled it, and the step expected it ignored".into())
                }
            }
        }),
        Event::FailSaves(count) => shell
            .update(cx, |shell, _| shell.fail_saves_for_replay(count))
            .map_err(|_| "the main window is gone".to_string()),
        Event::SlowSaves(ms) => shell
            .update(cx, |shell, _| shell.slow_saves_for_replay(ms))
            .map_err(|_| "the main window is gone".to_string()),
        Event::SessionEnd => {
            // The window answers at once, so it is asked outside its update.
            let hwnd = on(Target::Main, cx, |window, _| Ok(platform::Hwnd::of(window)))?;
            println!("session-end allowed={}", platform::ask_session_end(hwnd));
            Ok(())
        }
        Event::Quit => {
            cx.update(|cx| cx.quit());
            Ok(())
        }
    }
}

/// Opens Settings on its Backup section, answers the picker it is about to
/// show, and presses `button`, which a replay never opens a real dialog for.
async fn settings_answer(
    shell: &WeakEntity<Shell>,
    path: PathAnswer,
    button: &'static str,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    on(Target::Main, cx, |window, cx| {
        shell
            .update(cx, |shell, cx| {
                shell.open_settings(crate::settings::Section::Backup, window, cx);
                shell.answer_picker(path, cx);
            })
            .map_err(|_| "the main window is not open".to_owned())
    })?;
    let probe = ProbeAt {
        name: button.to_owned(),
        nth: 0,
    };
    wait_for(Target::Main, &probe, cx).await?;
    on(Target::Main, cx, |window, cx| {
        click(&probe, 1, MouseButton::Left, window, cx)
    })
}

async fn backup_step(
    path: PathAnswer,
    wait: bool,
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    settings_answer(shell, path, "settings-backup", cx).await?;
    if !wait {
        return Ok(());
    }
    match wait_for_any(
        Target::Main,
        &[
            "settings-backup-done",
            "settings-backup-error",
            "settings-dialog-error",
        ],
        Duration::from_secs(30),
        cx,
    )
    .await?
    {
        "settings-backup-error" => Err("the backup failed; Settings says why".into()),
        _ => Ok(()),
    }
}

async fn restore_step(
    path: PathAnswer,
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    settings_answer(shell, path, "settings-restore", cx).await?;
    wait_for_any(
        Target::Main,
        &[
            "settings-restore-confirm",
            "settings-restore-error",
            "settings-dialog-error",
        ],
        Duration::from_secs(2),
        cx,
    )
    .await
    .map(|_| ())
}

/// The first of `names` to paint in `target`, within `timeout`.
async fn wait_for_any(
    target: Target,
    names: &[&'static str],
    timeout: Duration,
    cx: &mut AsyncApp,
) -> Result<&'static str, String> {
    let started = Instant::now();
    loop {
        let found = match shown(target, cx) {
            Shown::NotOpen => return Err(format!("the {target} window is not open")),
            Shown::Hidden => return Err(format!("the {target} window is hidden")),
            Shown::Shows => on(target, cx, |window, cx| {
                let this = window.window_handle().window_id();
                Ok(names.iter().copied().find(|name| {
                    cx.global::<Probes>()
                        .find(
                            this,
                            &ProbeAt {
                                name: (*name).to_owned(),
                                nth: 0,
                            },
                        )
                        .is_some()
                }))
            })
            .unwrap_or(None),
        };
        if let Some(name) = found {
            return Ok(name);
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "{} did not paint within {} seconds",
                names.join(" or "),
                timeout.as_secs()
            ));
        }
        cx.background_executor()
            .timer(Duration::from_millis(8))
            .await;
    }
}

/// Whether the window a step names is open, and shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Shown {
    NotOpen,
    Hidden,
    Shows,
}

fn shown(target: Target, cx: &mut AsyncApp) -> Shown {
    let Some(handle) = cx.update(|cx| cx.global::<Probes>().windows.get(&target).copied()) else {
        return Shown::NotOpen;
    };
    cx.update_window(handle, |_, window, _| {
        if !platform::is_hidden(platform::Hwnd::of(window)) {
            Shown::Shows
        } else {
            Shown::Hidden
        }
    })
    .unwrap_or(Shown::NotOpen)
}

/// Runs `step` in the target window, or fails when it is not open or is
/// hidden.
fn on<R>(
    target: Target,
    cx: &mut AsyncApp,
    step: impl FnOnce(&mut Window, &mut App) -> Result<R, String>,
) -> Result<R, String> {
    let not_open = || format!("the {target} window is not open");
    let handle = cx
        .update(|cx| cx.global::<Probes>().windows.get(&target).copied())
        .ok_or_else(not_open)?;
    cx.update_window(handle, |_, window, cx| {
        if platform::is_hidden(platform::Hwnd::of(window)) {
            return Err(format!("the {target} window is hidden"));
        }
        step(window, cx)
    })
    .unwrap_or_else(|_| Err(not_open()))
}

/// The open Space's editor once its first measuring pass has settled. A
/// Space just opened may still be loading its document, so this waits up
/// to 2 seconds for an editor to appear, and as long as 10 for the pass.
async fn open_editor(
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncApp,
) -> Result<Entity<DocumentEditor>, String> {
    let started = Instant::now();
    loop {
        let editor = shell
            .read_with(cx, |shell, cx| {
                shell
                    .open_editor(cx)
                    .map(|editor| (editor.read(cx).measured(), editor))
            })
            .map_err(|_| "the main window is not open".to_owned())?;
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

/// The centre of a probe's visible part in `window`, when nothing that
/// blocks the mouse, such as a popup, covers it there.
fn probe_centre(probe: &ProbeAt, window: &Window, cx: &App) -> Result<Point<Pixels>, String> {
    let probes = cx.global::<Probes>();
    let this = window.window_handle().window_id();
    let painted = probes.find(this, probe).ok_or_else(|| {
        format!(
            "{probe} has not painted ({} {} probes painted)",
            probes.count(this, &probe.name),
            probe.name
        )
    })?;
    let at = painted.visible.center();
    if !painted.hitbox.is_hovered_at(at, window) {
        return Err(format!("{probe} is covered at its centre"));
    }
    Ok(at)
}

/// Clicks a probe at its centre, and fails unless its own listener heard
/// the press.
fn click(
    probe: &ProbeAt,
    clicks: usize,
    button: MouseButton,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    let at = probe_centre(probe, window, cx)?;
    cx.global_mut::<Probes>().pressed.clear();
    pointer(at, clicks, button, window, cx);
    let pressed = &cx.global::<Probes>().pressed;
    if !pressed.contains(&(probe.name.as_str(), probe.nth)) {
        return Err(format!("{probe} did not hear the press"));
    }
    Ok(())
}

/// Waits up to 2 seconds for an add of images started after the editor
/// had finished `before` adds to finish, and fails when it stored images
/// the model refused.
async fn images_added(
    editor: &Entity<DocumentEditor>,
    before: u64,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        let (finished, refused) = cx.update(|cx| {
            let intakes = editor.read(cx).intakes();
            (intakes.finished, intakes.refused.clone())
        });
        if finished > before {
            return refused.map_or(Ok(()), Err);
        }
        if started.elapsed() >= Duration::from_secs(2) {
            return Err("no add of images finished within 2 seconds".into());
        }
        cx.background_executor()
            .timer(Duration::from_millis(8))
            .await;
    }
}

async fn wait_for(target: Target, probe: &ProbeAt, cx: &mut AsyncApp) -> Result<(), String> {
    let started = Instant::now();
    // Only a frame begun after the wait began counts: the last one may
    // predate what the step before changed. The window is asked to draw
    // one, since a window with nothing new to show draws none.
    let since = on(target, cx, |window, cx| {
        window.refresh();
        let this = window.window_handle().window_id();
        Ok(cx
            .global::<Probes>()
            .frames
            .get(&this)
            .copied()
            .unwrap_or(0))
    })
    .unwrap_or(0);
    loop {
        let missing = match shown(target, cx) {
            Shown::NotOpen => format!("the {target} window is not open after 2 seconds"),
            Shown::Hidden => format!("the {target} window is hidden after 2 seconds"),
            Shown::Shows => {
                let painted = on(target, cx, |window, cx| {
                    let this = window.window_handle().window_id();
                    let probes = cx.global::<Probes>();
                    let fresh = probes.frames.get(&this).is_some_and(|&n| n > since);
                    Ok(fresh && probes.find(this, probe).is_some())
                });
                if painted == Ok(true) {
                    return Ok(());
                }
                format!("{probe} did not paint within 2 seconds")
            }
        };
        if started.elapsed() >= Duration::from_secs(2) {
            return Err(missing);
        }
        cx.background_executor()
            .timer(Duration::from_millis(8))
            .await;
    }
}

async fn tell_active(active: bool, by: Option<ProbeAt>, cx: &mut AsyncApp) -> Result<(), String> {
    on(Target::Main, cx, |window, cx| {
        if !platform::tell_active(platform::Hwnd::of(window), active) {
            return Err("Windows refused WM_ACTIVATE".into());
        }
        match by {
            Some(probe) => click(&probe, 1, MouseButton::Left, window, cx),
            None => Ok(()),
        }
    })?;
    let started = Instant::now();
    while on(Target::Main, cx, |window, _| Ok(window.is_window_active()))? != active {
        if started.elapsed() >= Duration::from_secs(2) {
            return Err("the main window did not hear it within 2 seconds".into());
        }
        cx.background_executor()
            .timer(Duration::from_millis(8))
            .await;
    }
    Ok(())
}

async fn gone(target: Target, cx: &mut AsyncApp) -> Result<(), String> {
    let opened = cx.update(|cx| cx.global::<Probes>().opened.contains(&target));
    let started = Instant::now();
    loop {
        if let Some(result) = gone_yet(opened, shown(target, cx), started.elapsed()) {
            return result.map_err(|why| format!("the {target} window {why}"));
        }
        cx.background_executor()
            .timer(Duration::from_millis(8))
            .await;
    }
}

/// Whether a `gone` step has its answer, `waited` after it began: `None`
/// while the window still shows and there is time left. `opened` is whether
/// the window was ever open in this run.
fn gone_yet(opened: bool, shown: Shown, waited: Duration) -> Option<Result<(), &'static str>> {
    match shown {
        _ if !opened => Some(Err("was never open in this run")),
        Shown::NotOpen | Shown::Hidden => Some(Ok(())),
        Shown::Shows if waited >= Duration::from_secs(2) => {
            Some(Err("still shows after 2 seconds"))
        }
        Shown::Shows => None,
    }
}

/// Moves the mouse to `at`, then presses and releases `button` `clicks`
/// times there.
fn pointer(
    at: Point<Pixels>,
    clicks: usize,
    button: MouseButton,
    window: &mut Window,
    cx: &mut App,
) {
    INJECTING.with(|injecting| injecting.set(true));
    let this = window.window_handle().window_id();
    cx.global_mut::<Probes>().point(this, at);
    let modifiers = HELD.with(Cell::get);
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
                button,
                position: at,
                modifiers,
                click_count,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: at,
                modifiers,
                click_count,
            }),
            cx,
        );
    }
    INJECTING.with(|injecting| injecting.set(false));
}

/// Runs a PDF step: `open` and `answer` through the app's own ways in, and
/// `drag` as the mouse's press, move, and release over the keyed PDF pane.
async fn pdf_step(
    step: crate::pdf::replay::PdfStep,
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    use crate::pdf::replay::PdfStep;
    match step {
        PdfStep::Open { path, keep } => {
            let library = shell
                .read_with(cx, |shell, _| shell.library())
                .map_err(|_| "the main window is not open".to_owned())?;
            cx.update(|cx| crate::pdf::open_path(path, keep, library, cx));
            Ok(())
        }
        PdfStep::Answer(path) => {
            cx.update(|cx| cx.global_mut::<crate::pdf::PdfAnswer>().0 = Some(path));
            Ok(())
        }
        PdfStep::Drag { page, from, to } => {
            let view = shell
                .read_with(cx, |shell, cx| shell.keyed_pdf(cx))
                .map_err(|_| "the main window is not open".to_owned())?
                .ok_or("no PDF pane is open")?;
            let points = cx.update(|cx| {
                let view = view.read(cx);
                view.window_point(page, from)
                    .zip(view.window_point(page, to))
            });
            let (from, to) = points.ok_or("the PDF pane hasn't painted that page")?;
            on(Target::Main, cx, |window, cx| {
                drag(from, to, window, cx);
                Ok(())
            })
        }
    }
}

/// A `drag` step: presses the left button at probe `from`'s centre and
/// moves past GPUI's drag threshold, so a drag starts, then waits for probe
/// `to` to paint, as drop targets do once a drag has started, moves there in
/// steps with the button held, `dx` pixels right of its centre, and lets go
/// a frame later, once the place under the pointer has drawn lit.
async fn drag_step(from: &ProbeAt, to: &ProbeAt, dx: f32, cx: &mut AsyncApp) -> Result<(), String> {
    let modifiers = Modifiers::default();
    let nudge = point(px(8.), px(6.));
    let start = on(Target::Main, cx, |window, cx| {
        let at = probe_centre(from, window, cx)?;
        INJECTING.with(|injecting| injecting.set(true));
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at + nudge,
                pressed_button: Some(MouseButton::Left),
                modifiers,
            }),
            cx,
        );
        INJECTING.with(|injecting| injecting.set(false));
        let this = window.window_handle().window_id();
        cx.global_mut::<Probes>().point(this, at + nudge);
        Ok(at + nudge)
    })?;
    wait_for(Target::Main, to, cx).await?;
    let end = on(Target::Main, cx, |window, cx| {
        let probes = cx.global::<Probes>();
        let this = window.window_handle().window_id();
        let painted = probes
            .find(this, to)
            .ok_or_else(|| format!("{to} has not painted"))?;
        let end = painted.visible.center() + point(px(dx), px(0.));
        INJECTING.with(|injecting| injecting.set(true));
        for k in 1..=8 {
            let t = k as f32 / 8.;
            let at = point(
                start.x + (end.x - start.x) * t,
                start.y + (end.y - start.y) * t,
            );
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at,
                    pressed_button: Some(MouseButton::Left),
                    modifiers,
                }),
                cx,
            );
        }
        INJECTING.with(|injecting| injecting.set(false));
        cx.global_mut::<Probes>().point(this, end);
        Ok(end)
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(60))
        .await;
    on(Target::Main, cx, |window, cx| {
        INJECTING.with(|injecting| injecting.set(true));
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                modifiers,
                click_count: 1,
            }),
            cx,
        );
        INJECTING.with(|injecting| injecting.set(false));
        Ok(())
    })
}

/// A `press` step: the left button, or the one `button` names, down at the
/// probe's centre with `modifiers` held, held `hold[0]` ms, moved `by` in
/// eight steps, held `hold[1]` ms more, and let go. Each position is the
/// pointer's place on the screen seen from where the window is now.
#[allow(clippy::too_many_arguments)]
async fn press_step(
    target: Target,
    probe: &ProbeAt,
    by: [f32; 2],
    hold: [u64; 2],
    away: bool,
    button: MouseButton,
    modifiers: Modifiers,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let (start, origin) = on(target, cx, |window, cx| {
        let at = probe_centre(probe, window, cx)?;
        INJECTING.with(|injecting| injecting.set(true));
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: at,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        INJECTING.with(|injecting| injecting.set(false));
        let this = window.window_handle().window_id();
        cx.global_mut::<Probes>().point(this, at);
        Ok((at, window.bounds().origin))
    })?;
    if away {
        cx.update(|cx| {
            if let Some(OsSteps(handler)) = cx.try_global::<OsSteps>().cloned() {
                let _ = handler(OsEvent::ClickAway, cx);
            }
        });
    }
    let seen_at = move |t: f32, window: &Window| {
        let now = window.bounds().origin;
        point(
            start.x + px(by[0] * t) + origin.x - now.x,
            start.y + px(by[1] * t) + origin.y - now.y,
        )
    };
    cx.background_executor()
        .timer(Duration::from_millis(hold[0]))
        .await;
    for k in 1..=8 {
        on(target, cx, |window, cx| {
            let at = seen_at(k as f32 / 8., window);
            INJECTING.with(|injecting| injecting.set(true));
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at,
                    pressed_button: Some(button),
                    modifiers,
                }),
                cx,
            );
            INJECTING.with(|injecting| injecting.set(false));
            let this = window.window_handle().window_id();
            cx.global_mut::<Probes>().point(this, at);
            Ok(())
        })?;
        cx.background_executor()
            .timer(Duration::from_millis(16))
            .await;
    }
    cx.background_executor()
        .timer(Duration::from_millis(hold[1]))
        .await;
    on(target, cx, |window, cx| {
        let at = seen_at(1., window);
        INJECTING.with(|injecting| injecting.set(true));
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: at,
                modifiers,
                click_count: 1,
            }),
            cx,
        );
        INJECTING.with(|injecting| injecting.set(false));
        Ok(())
    })
}

/// Presses the left button at `from`, moves to `to` in steps with it held,
/// and lets go there.
fn drag(from: Point<Pixels>, to: Point<Pixels>, window: &mut Window, cx: &mut App) {
    INJECTING.with(|injecting| injecting.set(true));
    let this = window.window_handle().window_id();
    let modifiers = Modifiers::default();
    let send = |event, window: &mut Window, cx: &mut App| window.dispatch_event(event, cx);
    send(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: from,
            pressed_button: None,
            modifiers,
        }),
        window,
        cx,
    );
    send(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        window,
        cx,
    );
    for k in 1..=8 {
        let t = k as f32 / 8.;
        let at = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        send(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: Some(MouseButton::Left),
                modifiers,
            }),
            window,
            cx,
        );
    }
    send(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: to,
            modifiers,
            click_count: 1,
        }),
        window,
        cx,
    );
    cx.global_mut::<Probes>().point(this, to);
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
    use crate::platform::TrayItem;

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
                {"at": 12, "export": "C:\\out\\Space.md"},
                {"at": 18, "hold": "space"},
                {"at": 18, "repeat": "space"},
                {"at": 19, "release": "space"},
                {"at": 19, "blur": true},
                {"at": 20, "wait": "tasks-add"},
                {"at": 21, "click": "task-check", "nth": 3},
                {"at": 22, "click": "task-title", "nth": 1, "clicks": 2, "button": "right"},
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
                (
                    12,
                    Some(Event::Export(Ok(PathBuf::from(r"C:\out\Space.md")), None))
                ),
                (18, Some(Event::Hold(key("space")))),
                (18, Some(Event::Repeat(key("space")))),
                (19, Some(Event::Release(key("space")))),
                (19, Some(Event::Blur)),
                (20, Some(Event::Wait(probe("tasks-add", 0)))),
                (
                    21,
                    Some(Event::Click(probe("task-check", 3), 1, MouseButton::Left))
                ),
                (
                    22,
                    Some(Event::Click(probe("task-title", 1), 2, MouseButton::Right))
                ),
                (23, Some(Event::Hover(probe("task-row", 0), [0., 0.]))),
                (
                    23,
                    Some(Event::Scroll(probe("linked-task", 2), -1.5, false))
                ),
                (24, Some(Event::Advance(1_500_000))),
                (24, Some(Event::Advance(-300_000))),
                (24, Some(Event::Stray(Stray::Exit))),
                (24, Some(Event::Stray(Stray::Bounds))),
                (25, None),
                (30, Some(Event::Quit)),
            ]
        );
        assert!(matches!(read[17].1, Event::Editor(_)));
    }

    #[test]
    fn middle_presses_and_drags_read_their_button_offset_and_holds() {
        let probe = |name: &str| ProbeAt {
            name: name.into(),
            nth: 0,
        };
        let read = events(
            r#"[
                {"at": 0, "click": "pdf-view", "button": "middle"},
                {"at": 1, "hover": "pdf-view", "by": [0, 150]},
                {"at": 2, "press": "pdf-view", "button": "middle", "by": [0, 150], "after": 600},
                {"at": 3, "press": "pdf-view", "ms": 20}
            ]"#,
        );
        let read: Vec<Event> = read.into_iter().map(|(_, event)| event).collect();
        assert_eq!(
            read,
            vec![
                Event::Click(probe("pdf-view"), 1, MouseButton::Middle),
                Event::Hover(probe("pdf-view"), [0., 150.]),
                Event::Press(
                    probe("pdf-view"),
                    [0., 150.],
                    [0, 600],
                    false,
                    MouseButton::Middle,
                    Modifiers::default()
                ),
                Event::Press(
                    probe("pdf-view"),
                    [0., 0.],
                    [20, 0],
                    false,
                    MouseButton::Left,
                    Modifiers::default()
                ),
            ]
        );
    }

    #[test]
    fn backup_and_restore_steps_take_their_paths() {
        let read = events(
            r#"[{"at": 0, "backup": "C:\\backup.zip"}, {"at": 1, "restore": "C:\\backup.zip"}, {"at": 2, "backup": "C:\\other.zip", "nowait": true}, {"at": 3, "restore": {"fails": "no shell"}}, {"at": 4, "export": {"fails": "no shell"}}]"#,
        );
        assert_eq!(
            read[0].1,
            Event::Backup(Ok(PathBuf::from(r"C:\backup.zip")), true)
        );
        assert_eq!(
            read[1].1,
            Event::Restore(Ok(PathBuf::from(r"C:\backup.zip")))
        );
        assert_eq!(
            read[2].1,
            Event::Backup(Ok(PathBuf::from(r"C:\other.zip")), false)
        );
        assert_eq!(read[3].1, Event::Restore(Err("no shell".into())));
        assert_eq!(read[4].1, Event::Export(Err("no shell".into()), None));
        assert_eq!(
            parse(r#"[{"at": 0, "backup": {"fails": 3}}]"#).unwrap_err(),
            "step 0: backup's fails must be the error text"
        );
        assert_eq!(
            parse(r#"[{"at": 0, "restore": ""}]"#).unwrap_err(),
            "step 0: restore must name a file path"
        );
        assert_eq!(
            parse(r#"[{"at": 0, "backup": "C:\\backup.zip", "nowait": "yes"}]"#).unwrap_err(),
            "step 0: nowait must be true or false"
        );
    }

    #[test]
    fn a_bad_replay_file_names_the_step() {
        let bad = |text: &str| parse(text).unwrap_err();
        assert_eq!(
            bad(r#"[{"at": 1}]"#),
            "step 0: no down, move, up, key, hold, repeat, release, text, action, backup, \
             restore, export, answer, wheel, touchpad, pinch, blur, compose, commit, click, hover, scroll, \
             wait, advance, stray, close, gone, os, fail_saves, slow_saves, session_end, or quit"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "scroll": "linked-task"}]"#),
            "step 0: notches must be a number"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "export": 3}]"#),
            "step 0: export must name a file path"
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
            bad(r#"[{"at": 0, "click": "task-row", "button": "back"}]"#),
            "step 0: button must be left, right, or middle"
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

    #[test]
    fn a_replay_file_reads_windows_closes_and_os_steps() {
        let steps = parse(
            r#"[
                {"at": 0, "wait": "popup-field", "window": "popup"},
                {"at": 1, "click": "icon", "window": "icon"},
                {"at": 2, "key": "escape", "window": "main"},
                {"at": 3, "text": "x"},
                {"at": 4, "os": "hotkey"},
                {"at": 5, "os": "tray-click", "expect": "ignored"},
                {"at": 6, "os": "tray-menu", "item": "toggle"},
                {"at": 7, "os": "tray-menu", "item": "capture"},
                {"at": 8, "os": "tray-menu", "item": "open"},
                {"at": 9, "os": "click-away"},
                {"at": 10, "os": "drag-icon", "by": [-40, 120]},
                {"at": 11, "os": "displays-changed"},
                {"at": 12, "active": true, "by": "board"},
                {"at": 12, "active": false},
                {"at": 12, "close": "main"},
                {"at": 13, "gone": "popup"},
                {"at": 14, "gone": "main"},
                {"at": 15, "os": "tray-menu", "item": "quit"}
            ]"#,
        )
        .unwrap();
        let read: Vec<(Target, Event)> = steps.into_iter().map(|s| (s.window, s.event)).collect();
        let os = |event| (Target::Main, Event::Os(event, false));
        assert_eq!(
            read,
            vec![
                (
                    Target::Popup,
                    Event::Wait(ProbeAt {
                        name: "popup-field".into(),
                        nth: 0
                    })
                ),
                (
                    Target::Icon,
                    Event::Click(
                        ProbeAt {
                            name: "icon".into(),
                            nth: 0
                        },
                        1,
                        MouseButton::Left
                    )
                ),
                (
                    Target::Main,
                    Event::Key(Keystroke::parse("escape").unwrap())
                ),
                (Target::Main, Event::Text("x".into())),
                os(OsEvent::Hotkey),
                (Target::Main, Event::Os(OsEvent::TrayClick, true)),
                os(OsEvent::TrayMenu(TrayItem::Toggle)),
                os(OsEvent::TrayMenu(TrayItem::Capture)),
                os(OsEvent::TrayMenu(TrayItem::Open)),
                os(OsEvent::ClickAway),
                os(OsEvent::DragIcon { dx: -40, dy: 120 }),
                os(OsEvent::DisplaysChanged),
                (
                    Target::Main,
                    Event::Active(
                        true,
                        Some(ProbeAt {
                            name: "board".into(),
                            nth: 0
                        })
                    )
                ),
                (Target::Main, Event::Active(false, None)),
                (Target::Main, Event::Close),
                (Target::Main, Event::Gone(Target::Popup)),
                (Target::Main, Event::Gone(Target::Main)),
                os(OsEvent::TrayMenu(TrayItem::Quit)),
            ]
        );
    }

    #[test]
    fn a_bad_window_close_or_os_step_names_the_step() {
        let bad = |text: &str| parse(text).unwrap_err();
        assert_eq!(
            bad(r#"[{"at": 0, "click": "icon", "window": "tray"}]"#),
            "step 0: window must be main, icon, or popup"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "advance": "1s", "window": "popup"}]"#),
            "step 0: advance takes no window"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "wheel": 1, "window": "popup"}]"#),
            "step 0: wheel takes no window"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "tray-menu", "window": "icon", "item": "open"}]"#),
            "step 0: os takes no window"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "shake"}]"#),
            "step 0: os must be hotkey, tray-click, tray-menu, click-away, drag-icon, or \
             displays-changed"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "tray-menu"}]"#),
            "step 0: tray-menu needs an item: toggle, capture, open, or quit"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "tray-menu", "item": "exit"}]"#),
            "step 0: tray-menu needs an item: toggle, capture, open, or quit"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "tray-menu", "item": "quit"}, {"at": 1, "gone": "main"}]"#),
            "step 0: tray-menu quit must be the last step"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "hotkey", "expect": "handled"}]"#),
            "step 0: expect must be ignored"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "key": "a", "expect": "ignored"}]"#),
            "step 0: key takes no expect"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "drag-icon", "by": [3]}]"#),
            "step 0: drag-icon needs by: [dx, dy] in whole pixels"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "drag-icon", "by": [3, 0.5]}]"#),
            "step 0: drag-icon needs by: [dx, dy] in whole pixels"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "active": "main"}]"#),
            "step 0: active must be true or false"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "close": "popup"}]"#),
            "step 0: close must be main"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "gone": "tray"}]"#),
            "step 0: gone must be main, icon, or popup"
        );
    }

    #[test]
    fn a_step_with_a_key_its_kind_does_not_read_is_refused() {
        let bad = |text: &str| parse(text).unwrap_err();
        assert_eq!(
            bad(r#"[{"at": 0, "text": "x", "windw": "popup"}]"#),
            "step 0: text takes no windw"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "wait": "rail"}, {"at": 1, "hover": "rail", "clicks": 2}]"#),
            "step 1: hover takes no clicks"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "key": "a", "text": "b"}]"#),
            "step 0: key takes no text"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "hotkey", "item": "quit"}]"#),
            "step 0: os takes no item"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "os": "tray-menu", "item": "open", "by": [1, 2]}]"#),
            "step 0: os takes no by"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "move": {"page": 1, "x": 1, "y": 1}, "clicks": 2}]"#),
            "step 0: move takes no clicks"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "touchpad": {"dx": 0, "dy": 4}, "shift": true}]"#),
            "step 0: touchpad takes no shift"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "quit": true, "note": "done"}]"#),
            "step 0: quit takes no note"
        );
        let every_key = r#"[
            {"at": 0, "down": {"page": 1, "x": 1, "y": 1}, "clicks": 2, "button": "middle"},
            {"at": 1, "up": {"page": 1, "x": 1, "y": 1}, "button": "middle"},
            {"at": 2, "wheel": 1, "shift": true, "ctrl": true, "over": {"x": 1, "y": 2}},
            {"at": 3, "touchpad": {"dx": 0, "dy": 4}, "ctrl": true, "over": {"x": 1, "y": 2}},
            {"at": 4, "pinch": 1.5, "over": {"x": 1, "y": 2}},
            {"at": 5, "compose": "a", "range": [0, 1], "selected": [0, 1]},
            {"at": 6, "commit": "a", "range": [0, 1]},
            {"at": 7, "click": "rail", "nth": 1, "clicks": 2, "button": "right", "window": "main"},
            {"at": 8, "scroll": "rail", "nth": 1, "notches": 2, "window": "main"},
            {"at": 9, "os": "tray-menu", "item": "open", "expect": "ignored"},
            {"at": 10, "os": "drag-icon", "by": [1, 2], "expect": "ignored"}
        ]"#;
        assert_eq!(parse(every_key).map(|steps| steps.len()), Ok(11));
    }

    #[test]
    fn gone_fails_for_a_window_that_was_never_open() {
        let (soon, late) = (Duration::from_millis(500), Duration::from_secs(2));
        assert_eq!(
            gone_yet(false, Shown::NotOpen, soon),
            Some(Err("was never open in this run"))
        );
        assert_eq!(gone_yet(true, Shown::NotOpen, soon), Some(Ok(())));
        assert_eq!(gone_yet(true, Shown::Hidden, soon), Some(Ok(())));
        assert_eq!(gone_yet(true, Shown::Shows, soon), None);
        assert_eq!(
            gone_yet(true, Shown::Shows, late),
            Some(Err("still shows after 2 seconds"))
        );
    }
}
