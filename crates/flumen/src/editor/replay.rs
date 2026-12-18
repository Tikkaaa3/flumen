//! The replay steps the open editor runs (see `crate::replay` for the
//! file and the steps the window runs). Each goes to the editor's own
//! handlers, through the editor that is open when the step runs:
//!
//! ```json
//! [
//!   {"at": 50, "down": {"page": 1, "x": 120, "y": 300}},
//!   {"at": 60, "move": {"block": 3, "offset": 10, "dx": -4, "dy": 30}},
//!   {"at": 70, "up": {"block": 3, "offset": 10, "dx": -4, "dy": 30}},
//!   {"at": 90, "down": {"page": 1, "x": 120, "y": 300}, "clicks": 2},
//!   {"at": 300, "wheel": 3},
//!   {"at": 310, "wheel": -1, "ctrl": true, "over": {"x": 200, "y": 150}},
//!   {"at": 320, "touchpad": {"dx": -40, "dy": 12.5}},
//!   {"at": 330, "pinch": 0.1, "over": {"x": 200, "y": 150}},
//!   {"at": 340, "pinch": "end", "over": {"x": 200, "y": 150}},
//!   {"at": 360, "down": {"x": 400, "y": 300}, "button": "middle"},
//!   {"at": 385, "compose": "かな", "range": [0, 3], "selected": [2, 2]},
//!   {"at": 390, "commit": "仮名"},
//!   {"at": 400, "paste": {"image": "C:\\shots\\a.png"}},
//!   {"at": 410, "paste": {"bitmap": "C:\\shots\\s.bmp"}},
//!   {"at": 420, "paste": {"files": ["C:\\shots\\b.jpg", "C:\\notes.txt"]}},
//!   {"at": 430, "drop": ["C:\\shots\\c.gif"], "over": {"page": 1, "x": 100, "y": 300}},
//!   {"at": 440, "pick": ["C:\\shots\\a.png", "C:\\shots\\b.jpg"]},
//!   {"at": 450, "pick": ["C:\\shots\\c.jpg"], "with": "cover-add"}
//! ]
//! ```
//!
//! A page point is in page units from that sheet's top-left corner, sheets
//! counted from 1. A character point is `dx`, `dy` from the caret of byte
//! `offset` of block `block`, resolved through the frame of that moment.
//! Either way the view scrolls to show the point first, and on a canvas it
//! pans to show a character point. A view point is in
//! window pixels from the editor view's top-left corner, wherever the view
//! is, and with the Ribbon from where its top is under the Ribbon's first
//! line alone. An `up` moves the pointer there before it releases. A `button` is
//! `left`, the default, or `middle`, and `"ctrl": true` on a `down` holds
//! `Ctrl` for the press, as `Ctrl+click` on a link does. `compose` and `commit` call the
//! text input handler as an IME does: `compose` marks text, replacing
//! `range` if given, else the composition or the selection, and selects
//! `selected` within it; `commit` replaces the same way and ends the
//! composition. Ranges are UTF-16 offsets in the string the IME sees.
//!
//! A wheel step turns the wheel that many notches of three lines, down when
//! positive, with `shift` and `ctrl` held when they are true. `shift` turns
//! it sideways, as the Windows backend reports it. A touchpad step pans by
//! exact pixels. A pinch step scales by 1 plus its number around `over`,
//! starting a pinch if none is running, and `"pinch": "end"` ends it.
//! `over` is a view point and defaults to the view's centre.
//!
//! The image steps go in through the editor's one intake path, never
//! through the real clipboard or a real dialog. File paths are used as
//! given, so a relative one is read from the app's working directory.
//! `paste` puts one thing on the clipboard a paste reads and pastes it:
//! `image`, an encoded PNG, JPEG, GIF, or WebP file, as an image of its
//! format; `bitmap`, a BMP file, as GPUI hands over a CF_DIB; or `files`,
//! a list of paths, as files copied in Explorer. `drop` drops a list of
//! files from Explorer at `over`, a page, character, or view point as for
//! `down`, which it needs. `pick` presses the toolbar's `bar-image` with
//! the picker answered by its list of files, so the press must reach the
//! button. Each image step finishes once the add it started has stored
//! its files and landed, or skipped them all, and fails the replay when
//! that hasn't happened within 2 seconds or the model refused the add.
//! Each add prints `image-intake added=<n> landed=<bool> hashes=<hex,...>
//! skipped=<n> strip="<what the foot says>"`.

use std::ops::Range;
use std::path::PathBuf;

use gpui::{
    ClipboardEntry, ClipboardItem, Context, EntityInputHandler, ExternalPaths, Image, ImageFormat,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, PinchEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, TouchPhase, Window, point, px,
};
use serde_json::Value;

use super::layout::Affinity;
use super::surface::{PagePoint, PageRect, Spot};
use super::{DocumentEditor, LINES_PER_NOTCH};

#[derive(Clone, PartialEq, Debug)]
pub enum EditorStep {
    /// A press, with its click count, its button, and whether `Ctrl` is
    /// held.
    Down(Target, usize, MouseButton, bool),
    Move(Target),
    Up(Target, MouseButton),
    Wheel(Wheel),
    Pinch(Option<f32>, Option<[f32; 2]>),
    Compose {
        text: String,
        range: Option<Range<usize>>,
        selected: Option<Range<usize>>,
    },
    Commit {
        text: String,
        range: Option<Range<usize>>,
    },
    Paste(Pasted),
    Drop(Vec<PathBuf>, Target),
    /// The files a picker answers with, and the probe of the button that
    /// opens it: the bar's image button unless `with` names another, such
    /// as `cover-add`.
    Pick(Vec<PathBuf>, Option<String>),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Pasted {
    Image(PathBuf),
    Bitmap(PathBuf),
    Files(Vec<PathBuf>),
}

/// A wheel turn or a touchpad pan, and where the pointer is.
#[derive(Clone, PartialEq, Debug)]
pub struct Wheel {
    turn: Turn,
    shift: bool,
    ctrl: bool,
    over: Option<[f32; 2]>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Turn {
    Notches(f32),
    Exact([f32; 2]),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    /// From the top-left corner of a sheet, counted from 0.
    Page {
        page: usize,
        x: f32,
        y: f32,
    },
    Char {
        at: Spot,
        dx: f32,
        dy: f32,
    },
    /// Window pixels from the view's top-left corner.
    View {
        x: f32,
        y: f32,
    },
}

/// What one replay's editor steps carry from one to the next.
#[derive(Default)]
pub struct EditorReplay {
    /// The button a `down` pressed and no `up` has released yet.
    pressed: Option<MouseButton>,
    pinching: bool,
}

impl EditorStep {
    pub fn name(&self) -> &'static str {
        match self {
            EditorStep::Down(..) => "down",
            EditorStep::Move(_) => "move",
            EditorStep::Up(..) => "up",
            EditorStep::Wheel(wheel) => match wheel.turn {
                Turn::Notches(_) => "wheel",
                Turn::Exact(_) => "touchpad",
            },
            EditorStep::Pinch(..) => "pinch",
            EditorStep::Compose { .. } => "compose",
            EditorStep::Commit { .. } => "commit",
            EditorStep::Paste(_) => "paste",
            EditorStep::Drop(..) => "drop",
            EditorStep::Pick(..) => "pick",
        }
    }

    /// Whether the step runs once an add of images it started has
    /// finished, rather than once it was sent.
    pub fn adds_images(&self) -> bool {
        matches!(
            self,
            EditorStep::Paste(_) | EditorStep::Drop(..) | EditorStep::Pick(..)
        )
    }
}

/// Reads a step the editor runs, or `None` when `step` names none of
/// them.
pub fn parse_step(step: &Value) -> Option<Result<EditorStep, String>> {
    step_kind(step).map(|_| parse_editor(step))
}

/// The key that names each kind of editor step, in the order `parse_editor`
/// looks for them, and the other keys a step of that kind reads.
const KINDS: [(&str, &[&str]); 11] = [
    ("down", &["clicks", "button", "ctrl"]),
    ("move", &[]),
    ("up", &["button"]),
    ("wheel", &["shift", "ctrl", "over"]),
    ("touchpad", &["ctrl", "over"]),
    ("pinch", &["over"]),
    ("compose", &["range", "selected"]),
    ("commit", &["range"]),
    ("paste", &[]),
    ("drop", &["over"]),
    ("pick", &["with"]),
];

/// The kind of editor step `step` is and the other keys that kind reads,
/// or `None` when `step` names none of them.
pub fn step_kind(step: &Value) -> Option<(&'static str, &'static [&'static str])> {
    KINDS.into_iter().find(|(kind, _)| step.get(kind).is_some())
}

fn parse_editor(step: &Value) -> Result<EditorStep, String> {
    let flag = |name: &str| step.get(name).is_some_and(|v| v.as_bool() == Some(true));
    let over = || step.get("over").map(parse_view_point).transpose();
    Ok(if let Some(pasted) = step.get("paste") {
        let path = |name: &str| pasted.get(name).map(|path| parse_path(path, "paste"));
        EditorStep::Paste(match (path("image"), path("bitmap"), pasted.get("files")) {
            (Some(path), None, None) => Pasted::Image(path?),
            (None, Some(path), None) => Pasted::Bitmap(path?),
            (None, None, Some(files)) => Pasted::Files(parse_paths(files, "paste files")?),
            _ => return Err("paste takes one of image, bitmap, or files".into()),
        })
    } else if let Some(files) = step.get("drop") {
        let over = step.get("over").ok_or("drop needs over")?;
        EditorStep::Drop(parse_paths(files, "drop")?, parse_target(over)?)
    } else if let Some(files) = step.get("pick") {
        let with = match step.get("with") {
            None => None,
            Some(with) => Some(with.as_str().ok_or("with names a probe")?.to_owned()),
        };
        EditorStep::Pick(parse_paths(files, "pick")?, with)
    } else if let Some(target) = step.get("down") {
        let clicks = step.get("clicks").map_or(Some(1), Value::as_u64);
        let clicks = clicks
            .filter(|n| *n >= 1)
            .ok_or("clicks must be 1 or more")?;
        EditorStep::Down(
            parse_target(target)?,
            clicks as usize,
            parse_button(step)?,
            flag("ctrl"),
        )
    } else if let Some(target) = step.get("move") {
        EditorStep::Move(parse_target(target)?)
    } else if let Some(target) = step.get("up") {
        EditorStep::Up(parse_target(target)?, parse_button(step)?)
    } else if let Some(notches) = step.get("wheel") {
        EditorStep::Wheel(Wheel {
            turn: Turn::Notches(notches.as_f64().ok_or("wheel must be a number")? as f32),
            shift: flag("shift"),
            ctrl: flag("ctrl"),
            over: over()?,
        })
    } else if let Some(pan) = step.get("touchpad") {
        let number = |name: &str| {
            pan.get(name)
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .ok_or_else(|| format!("touchpad {name} must be a number"))
        };
        EditorStep::Wheel(Wheel {
            turn: Turn::Exact([number("dx")?, number("dy")?]),
            shift: false,
            ctrl: flag("ctrl"),
            over: over()?,
        })
    } else if let Some(pinch) = step.get("pinch") {
        let by = match pinch.as_str() {
            Some("end") => None,
            _ => Some(pinch.as_f64().ok_or("pinch must be a number or \"end\"")? as f32),
        };
        EditorStep::Pinch(by, over()?)
    } else if let Some(text) = step.get("compose") {
        EditorStep::Compose {
            text: text.as_str().ok_or("compose must be a string")?.to_owned(),
            range: parse_range(step, "range")?,
            selected: parse_range(step, "selected")?,
        }
    } else {
        let text = &step["commit"];
        EditorStep::Commit {
            text: text.as_str().ok_or("commit must be a string")?.to_owned(),
            range: parse_range(step, "range")?,
        }
    })
}

/// An optional `[start, end]` of UTF-16 offsets.
fn parse_range(step: &Value, name: &str) -> Result<Option<Range<usize>>, String> {
    let Some(range) = step.get(name) else {
        return Ok(None);
    };
    let bad = || format!("{name} must be [start, end] with start <= end");
    let ends: Vec<usize> = range
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|v| v.as_u64().map(|v| v as usize))
        .collect::<Option<_>>()
        .ok_or_else(bad)?;
    match ends[..] {
        [start, end] if start <= end => Ok(Some(start..end)),
        _ => Err(bad()),
    }
}

fn parse_path(path: &Value, kind: &str) -> Result<PathBuf, String> {
    match path.as_str() {
        Some(path) if !path.is_empty() => Ok(PathBuf::from(path)),
        _ => Err(format!("{kind} names a file by a non-empty string")),
    }
}

fn parse_paths(paths: &Value, kind: &str) -> Result<Vec<PathBuf>, String> {
    let bad = || format!("{kind} must be a list of one or more file paths");
    let paths = paths.as_array().filter(|p| !p.is_empty()).ok_or_else(bad)?;
    paths.iter().map(|path| parse_path(path, kind)).collect()
}

fn parse_button(step: &Value) -> Result<MouseButton, String> {
    match step.get("button").map(|b| b.as_str()) {
        None | Some(Some("left")) => Ok(MouseButton::Left),
        Some(Some("middle")) => Ok(MouseButton::Middle),
        Some(Some("right")) => Ok(MouseButton::Right),
        Some(_) => Err("button must be left, middle, or right".into()),
    }
}

fn parse_view_point(at: &Value) -> Result<[f32; 2], String> {
    let number = |name: &str| {
        at.get(name)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .ok_or_else(|| format!("{name} must be a number"))
    };
    Ok([number("x")?, number("y")?])
}

fn parse_target(target: &Value) -> Result<Target, String> {
    let number = |name: &str| {
        target
            .get(name)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .ok_or_else(|| format!("{name} must be a number"))
    };
    let whole = |name: &str| {
        target
            .get(name)
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("{name} must be a whole number"))
    };
    if target.get("page").is_some() {
        let page = whole("page")?.checked_sub(1).ok_or("sheets count from 1")?;
        return Ok(Target::Page {
            page: page as usize,
            x: number("x")?,
            y: number("y")?,
        });
    }
    if target.get("block").is_none() && target.get("x").is_some() {
        let [x, y] = parse_view_point(target)?;
        return Ok(Target::View { x, y });
    }
    let offset = u32::try_from(whole("offset")?).map_err(|_| "offset is too large")?;
    Ok(Target::Char {
        at: Spot {
            block: whole("block")? as usize,
            offset,
        },
        dx: number("dx")?,
        dy: number("dy")?,
    })
}

impl DocumentEditor {
    /// True once the first measuring pass has settled, which is when the
    /// view first shows the document as it will stay.
    pub fn measured(&self) -> bool {
        self.measuring.is_none()
    }

    /// A pick step is the caller's to run, since it presses the toolbar's button.
    pub fn replay(
        &mut self,
        step: EditorStep,
        state: &mut EditorReplay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match step {
            EditorStep::Paste(pasted) => return self.replay_paste(pasted, window, cx),
            EditorStep::Drop(paths, target) => {
                let at = self
                    .replay_target(target, window, cx)
                    .ok_or_else(|| format!("nothing at {target:?}"))?;
                self.drop_files(paths, at, window, cx)
            }
            EditorStep::Pick(..) => return Err("the replay presses bar-image for a pick".into()),
            EditorStep::Wheel(wheel) => self.replay_wheel(&wheel, window, cx),
            EditorStep::Compose {
                text,
                range,
                selected,
            } => self.replace_and_mark_text_in_range(range, &text, selected, window, cx),
            EditorStep::Commit { text, range } => {
                self.replace_text_in_range(range, &text, window, cx)
            }
            EditorStep::Pinch(by, over) => {
                let started = state.pinching;
                state.pinching = by.is_some();
                self.replay_pinch(by, over, started, window, cx)
            }
            pointer => {
                let was = state.pressed;
                state.pressed = match pointer {
                    EditorStep::Down(_, _, button, _) => Some(button),
                    EditorStep::Up(..) => None,
                    _ => state.pressed,
                };
                self.replay_pointer(&pointer, was, window, cx)
            }
        }
        Ok(())
    }

    /// Pastes from a clipboard holding what the step names, through the
    /// same path as `Ctrl+V`, leaving the real clipboard alone.
    fn replay_paste(
        &mut self,
        pasted: Pasted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let read = |path: &PathBuf| {
            std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
        };
        let entry = match pasted {
            Pasted::Image(path) => {
                let bytes = read(&path)?;
                let format = match ::image::guess_format(&bytes) {
                    Ok(::image::ImageFormat::Png) => ImageFormat::Png,
                    Ok(::image::ImageFormat::Jpeg) => ImageFormat::Jpeg,
                    Ok(::image::ImageFormat::Gif) => ImageFormat::Gif,
                    Ok(::image::ImageFormat::WebP) => ImageFormat::Webp,
                    _ => return Err(format!("{} is not PNG, JPEG, GIF, or WebP", path.display())),
                };
                ClipboardEntry::Image(Image::from_bytes(format, bytes))
            }
            Pasted::Bitmap(path) => {
                let bytes = read(&path)?;
                if !bytes.starts_with(b"BM") {
                    return Err(format!("{} is not a BMP", path.display()));
                }
                ClipboardEntry::Image(Image::from_bytes(ImageFormat::Bmp, bytes))
            }
            Pasted::Files(paths) => {
                ClipboardEntry::ExternalPaths(ExternalPaths(paths.into_iter().collect()))
            }
        };
        self.begin_input();
        self.paste_item(
            &ClipboardItem {
                entries: vec![entry],
            },
            window,
            cx,
        );
        Ok(())
    }

    /// The window position of a view point, or the view's centre. With
    /// the Ribbon a view point counts from where the view's top is under
    /// its first line alone, so it names the same spot of the note while
    /// the second and third lines come and go and the note stays still. On
    /// a note page it counts from the foot of the page's bar, which lies
    /// over the view's top, so a point names the same spot of the note
    /// whether the bar shows or not.
    fn replay_over(&self, over: Option<[f32; 2]>) -> Point<Pixels> {
        let viewport = self.view.viewport();
        let bar = px(self.page_bar_height().unwrap_or(0.));
        match over {
            Some([x, y]) => viewport.origin + point(px(x), px(y) + bar - self.shifted),
            None => viewport.center(),
        }
    }

    fn replay_wheel(&mut self, wheel: &Wheel, window: &mut Window, cx: &mut Context<Self>) {
        let delta = match wheel.turn {
            Turn::Notches(notches) if wheel.shift => {
                ScrollDelta::Lines(point(-notches * LINES_PER_NOTCH, 0.))
            }
            Turn::Notches(notches) => ScrollDelta::Lines(point(0., -notches * LINES_PER_NOTCH)),
            Turn::Exact([dx, dy]) => ScrollDelta::Pixels(point(px(dx), px(dy))),
        };
        let event = ScrollEvent {
            position: self.replay_over(wheel.over),
            delta,
            modifiers: Modifiers {
                shift: wheel.shift,
                control: wheel.ctrl,
                ..Modifiers::default()
            },
            ..ScrollEvent::default()
        };
        self.fresh_frame(window, cx);
        self.scroll_wheel(&event, cx);
    }

    /// One pinch event, after a start when none is running.
    fn replay_pinch(
        &mut self,
        by: Option<f32>,
        over: Option<[f32; 2]>,
        running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fresh_frame(window, cx);
        let position = self.replay_over(over);
        let event = |delta, phase| PinchEvent {
            position,
            delta,
            modifiers: Modifiers::default(),
            phase,
        };
        match by {
            Some(delta) => {
                if !running {
                    self.pinch(&event(0., TouchPhase::Started), cx);
                }
                self.pinch(&event(delta, TouchPhase::Moved), cx);
            }
            None => self.pinch(&event(0., TouchPhase::Ended), cx),
        }
    }

    /// The window position a target names in the current frame, after
    /// scrolling a page or character point into view, or `None` when its
    /// sheet or character isn't there.
    fn replay_target(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Point<Pixels>> {
        let frame = self.fresh_frame(window, cx);
        let at: PagePoint = match target {
            Target::View { x, y } => return Some(self.replay_over(Some([x, y]))),
            Target::Page { page, x, y } => frame.sheet_point(page, x, y)?,
            Target::Char { at, dx, dy } => frame
                .caret_rect(at, Affinity::Downstream)?
                .origin()
                .offset([dx, dy]),
        };
        if self.canvas.is_some() {
            if let Some(rect) = PageRect::around([at]) {
                self.on_canvas(cx, |canvas, viewport| canvas.view.reveal(rect, viewport));
                self.fresh_frame(window, cx);
            }
        } else if !self.view.shows(at) {
            self.scroll = frame.capture(self.view.centred_on(at));
            self.fresh_frame(window, cx);
        }
        Some(self.view.to_window(at))
    }

    /// Sends the pointer event to the handler the mouse would reach.
    /// `pressed` is the button that was down before this event.
    fn replay_pointer(
        &mut self,
        event: &EditorStep,
        pressed: Option<MouseButton>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (EditorStep::Down(target, ..) | EditorStep::Move(target) | EditorStep::Up(target, _)) =
            event
        else {
            return;
        };
        let Some(position) = self.replay_target(*target, window, cx) else {
            eprintln!("replay: nothing at {target:?}");
            return;
        };
        let modifiers = Modifiers {
            control: matches!(event, EditorStep::Down(.., true)),
            ..Modifiers::default()
        };
        match event {
            EditorStep::Down(_, clicks, button, _) => {
                let down = MouseDownEvent {
                    button: *button,
                    position,
                    modifiers,
                    click_count: *clicks,
                    first_mouse: false,
                };
                match button {
                    MouseButton::Left => self.mouse_down(&down, window, cx),
                    MouseButton::Right => self.right_press(&down, window, cx),
                    _ => self.canvas_middle_down(position, cx),
                }
            }
            EditorStep::Move(_) | EditorStep::Up(..) => {
                let moved = MouseMoveEvent {
                    position,
                    pressed_button: pressed,
                    modifiers,
                };
                self.mouse_move(&moved, window, cx);
                match event {
                    EditorStep::Up(_, MouseButton::Left) => self.mouse_up(window, cx),
                    EditorStep::Up(_, MouseButton::Right) => {}
                    EditorStep::Up(..) => self.canvas_middle_up(position, cx),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Vec<Option<Result<EditorStep, String>>> {
        let steps: Vec<Value> = serde_json::from_str(text).unwrap();
        steps.iter().map(parse_step).collect()
    }

    #[test]
    fn every_editor_step_reads_and_other_steps_are_left_alone() {
        let steps = parse(
            r#"[
                {"at": 5, "down": {"page": 2, "x": 10, "y": 20.5}, "clicks": 2},
                {"at": 5, "move": {"block": 3, "offset": 7, "dx": -1, "dy": 4}},
                {"at": 9, "up": {"block": 3, "offset": 7, "dx": -1, "dy": 4}},
                {"at": 12, "wheel": -2.5},
                {"at": 13, "wheel": 1, "shift": true},
                {"at": 14, "wheel": -1, "ctrl": true, "over": {"x": 200, "y": 150.5}},
                {"at": 15, "touchpad": {"dx": -40, "dy": 12.5}},
                {"at": 16, "pinch": 0.1, "over": {"x": 1, "y": 2}},
                {"at": 17, "pinch": "end"},
                {"at": 19, "down": {"x": 400, "y": 300}, "button": "middle"},
                {"at": 19, "up": {"x": 300, "y": 250}, "button": "middle"},
                {"at": 19, "compose": "かな", "range": [0, 3], "selected": [2, 2]},
                {"at": 19, "commit": "仮名"},
                {"at": 20, "key": "ctrl-d"},
                {"at": 20, "click": "task-check"}
            ]"#,
        );
        let char_at = Target::Char {
            at: Spot {
                block: 3,
                offset: 7,
            },
            dx: -1.,
            dy: 4.,
        };
        let wheel = |turn, shift, ctrl, over| {
            Some(Ok(EditorStep::Wheel(Wheel {
                turn,
                shift,
                ctrl,
                over,
            })))
        };
        assert_eq!(
            steps,
            vec![
                Some(Ok(EditorStep::Down(
                    Target::Page {
                        page: 1,
                        x: 10.,
                        y: 20.5
                    },
                    2,
                    MouseButton::Left,
                    false
                ))),
                Some(Ok(EditorStep::Move(char_at))),
                Some(Ok(EditorStep::Up(char_at, MouseButton::Left))),
                wheel(Turn::Notches(-2.5), false, false, None),
                wheel(Turn::Notches(1.), true, false, None),
                wheel(Turn::Notches(-1.), false, true, Some([200., 150.5])),
                wheel(Turn::Exact([-40., 12.5]), false, false, None),
                Some(Ok(EditorStep::Pinch(Some(0.1), Some([1., 2.])))),
                Some(Ok(EditorStep::Pinch(None, None))),
                Some(Ok(EditorStep::Down(
                    Target::View { x: 400., y: 300. },
                    1,
                    MouseButton::Middle,
                    false
                ))),
                Some(Ok(EditorStep::Up(
                    Target::View { x: 300., y: 250. },
                    MouseButton::Middle
                ))),
                Some(Ok(EditorStep::Compose {
                    text: "かな".into(),
                    range: Some(0..3),
                    selected: Some(2..2),
                })),
                Some(Ok(EditorStep::Commit {
                    text: "仮名".into(),
                    range: None
                })),
                None,
                None,
            ]
        );
    }

    #[test]
    fn a_bad_editor_step_says_why() {
        let bad = |text: &str| parse(text).remove(0).unwrap().unwrap_err();
        assert_eq!(
            bad(r#"[{"at": 0, "down": {"page": 0, "x": 1, "y": 1}}]"#),
            "sheets count from 1"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "down": {"x": 1, "y": 1}, "button": "side"}]"#),
            "button must be left, middle, or right"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "pinch": "start"}]"#),
            "pinch must be a number or \"end\""
        );
        assert_eq!(
            bad(r#"[{"at": 0, "compose": "a", "range": [3, 1]}]"#),
            "range must be [start, end] with start <= end"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "paste": {"image": "a.png", "files": ["b.png"]}}]"#),
            "paste takes one of image, bitmap, or files"
        );
        assert_eq!(bad(r#"[{"at": 0, "drop": ["a.png"]}]"#), "drop needs over");
        assert_eq!(
            bad(r#"[{"at": 0, "pick": []}]"#),
            "pick must be a list of one or more file paths"
        );
    }

    #[test]
    fn every_image_step_reads() {
        let steps = parse(
            r#"[
                {"at": 1, "paste": {"image": "a.png"}},
                {"at": 2, "paste": {"bitmap": "s.bmp"}},
                {"at": 3, "paste": {"files": ["b.jpg", "n.txt"]}},
                {"at": 4, "drop": ["c.gif"], "over": {"block": 2, "offset": 0, "dx": 5, "dy": 1}},
                {"at": 5, "drop": ["d.png"], "over": {"x": 300, "y": 200}},
                {"at": 6, "pick": ["a.png", "b.jpg"]}
            ]"#,
        );
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            steps,
            vec![
                Some(Ok(EditorStep::Paste(Pasted::Image("a.png".into())))),
                Some(Ok(EditorStep::Paste(Pasted::Bitmap("s.bmp".into())))),
                Some(Ok(EditorStep::Paste(Pasted::Files(paths(&[
                    "b.jpg", "n.txt"
                ]))))),
                Some(Ok(EditorStep::Drop(
                    paths(&["c.gif"]),
                    Target::Char {
                        at: Spot {
                            block: 2,
                            offset: 0
                        },
                        dx: 5.,
                        dy: 1.
                    }
                ))),
                Some(Ok(EditorStep::Drop(
                    paths(&["d.png"]),
                    Target::View { x: 300., y: 200. }
                ))),
                Some(Ok(EditorStep::Pick(paths(&["a.png", "b.jpg"]), None))),
            ]
        );
        assert!(
            steps
                .iter()
                .flatten()
                .flatten()
                .all(EditorStep::adds_images)
        );
    }
}
