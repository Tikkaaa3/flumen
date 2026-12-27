//! Flumen's own cursors, drawn from Phosphor's icons (MIT licence; the notice
//! ships in `installer/notices/phosphor.txt`), in the pointer's colour:
//! white with a dark edge for Windows' white pointer, dark with a white edge
//! for its black one, each with a soft shadow.
//!
//! GPUI picks one of Windows' standard cursors for whatever is under the
//! pointer, posts it to each window, and sets it on `WM_SETCURSOR`. A
//! subclass on each Flumen window reads the posted cursor and answers
//! `WM_SETCURSOR` itself with ours, so Windows' cursor never shows in
//! between: set on every mouse move, it flashed before ours and made the
//! pointer lag. The cursors
//! GPUI can't name on Windows (the open and closed hands, move, the pen, and
//! the highlighter) are asked for with [`want_cursor`], which also sets one
//! at once while a button is down, when the window holds the mouse and
//! Windows sends no `WM_SETCURSOR`.
//!
//! Each cursor is drawn at the size Windows uses for the pointer, its size
//! setting and the DPI included. With high contrast on, or an inverted or
//! custom pointer colour, or when Settings' Cursors says so, Flumen keeps
//! Windows' own cursors, a cursor theme included.

use std::cell::RefCell;
use std::collections::HashMap;

use resvg::{tiny_skia, usvg};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_BITFIELDS, BITMAPINFO, BITMAPV5HEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetCursor, HCURSOR, HTBORDER, HTLEFT, ICONINFO, IDC_ARROW, IDC_CROSS,
    IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE,
    LoadCursorW, SetCursor, WM_MOUSEMOVE, WM_NCDESTROY, WM_SETCURSOR, WM_SETTINGCHANGE, WM_USER,
};
use windows::core::PCWSTR;

use super::desk::Hwnd;
use super::shared::Cursor;

/// The Phosphor icons, on their 256-unit grid.
const ARROW: &str = "M220.49,207.8,207.8,220.49a12,12,0,0,1-17,0l-56.57-56.57L115,214.08l-.13.33A15.84,15.84,0,0,1,100.26,224l-.78,0a15.82,15.82,0,0,1-14.41-11L32.8,52.92A15.95,15.95,0,0,1,52.92,32.8L213,85.07a16,16,0,0,1,1.41,29.8l-.33.13-50.16,19.27,56.57,56.56A12,12,0,0,1,220.49,207.8Z";
const TEXT: &str = "M188,208a12,12,0,0,1-12,12H160a43.86,43.86,0,0,1-32-13.85A43.86,43.86,0,0,1,96,220H80a12,12,0,0,1,0-24H96a20,20,0,0,0,20-20V140H104a12,12,0,0,1,0-24h12V80A20,20,0,0,0,96,60H80a12,12,0,0,1,0-24H96a43.86,43.86,0,0,1,32,13.85A43.86,43.86,0,0,1,160,36h16a12,12,0,0,1,0,24H160a20,20,0,0,0-20,20v36h12a12,12,0,0,1,0,24H140v36a20,20,0,0,0,20,20h16A12,12,0,0,1,188,208Z";
const LINK: &str = "M224,104v50.93c0,46.2-36.85,84.55-83,85.06A83.71,83.71,0,0,1,80.6,215.4C58.79,192.33,34.15,136,34.15,136a16,16,0,0,1,6.53-22.23c7.66-4,17.1-.84,21.4,6.62l21,36.44a6.09,6.09,0,0,0,6,3.09l.12,0A8.19,8.19,0,0,0,96,151.74V32a16,16,0,0,1,16.77-16c8.61.4,15.23,7.82,15.23,16.43V104a8,8,0,0,0,8.53,8,8.17,8.17,0,0,0,7.47-8.25V88a16,16,0,0,1,16.77-16c8.61.4,15.23,7.82,15.23,16.43V112a8,8,0,0,0,8.53,8,8.17,8.17,0,0,0,7.47-8.25v-7.28c0-8.61,6.62-16,15.23-16.43A16,16,0,0,1,224,104Z";
const OPEN: &str = "M216,64v90.93c0,46.2-36.85,84.55-83,85.06A83.71,83.71,0,0,1,72.6,215.4C50.79,192.33,26.15,136,26.15,136a16,16,0,0,1,6.53-22.23c7.66-4,17.1-.84,21.4,6.62l21,36.44a6.09,6.09,0,0,0,6,3.09l.12,0A8.19,8.19,0,0,0,88,151.74V48a16,16,0,0,1,16.77-16c8.61.4,15.23,7.82,15.23,16.43V112a8,8,0,0,0,8.53,8,8.17,8.17,0,0,0,7.47-8.25V32a16,16,0,0,1,16.77-16c8.61.4,15.23,7.82,15.23,16.43V120a8,8,0,0,0,8.53,8,8.17,8.17,0,0,0,7.47-8.25V64.45c0-8.61,6.62-16,15.23-16.43A16,16,0,0,1,216,64Z";
const GRAB: &str = "M216,104v48a88,88,0,0,1-176,0V136a16,16,0,0,1,32,0v8a8,8,0,0,0,16,0V88a16,16,0,0,1,32,0v16a8,8,0,0,0,16,0V88a16,16,0,0,1,32,0v16a8,8,0,0,0,16,0,16,16,0,0,1,32,0Z";
const CROSS: &str = "M228,128a12,12,0,0,1-12,12H140v76a12,12,0,0,1-24,0V140H40a12,12,0,0,1,0-24h76V40a12,12,0,0,1,24,0v76h76A12,12,0,0,1,228,128Z";
const EW: &str = "M240.49,136.49l-32,32a12,12,0,0,1-17-17L203,140H53l11.52,11.51a12,12,0,0,1-17,17l-32-32a12,12,0,0,1,0-17l32-32a12,12,0,1,1,17,17L53,116H203l-11.52-11.51a12,12,0,0,1,17-17l32,32A12,12,0,0,1,240.49,136.49Z";
const NS: &str = "M168.49,191.51a12,12,0,0,1,0,17l-32,32a12,12,0,0,1-17,0l-32-32a12,12,0,0,1,17-17L116,203V53L104.49,64.49a12,12,0,1,1-17-17l32-32a12,12,0,0,1,17,0l32,32a12,12,0,0,1-17,17L140,53V203l11.51-11.52A12,12,0,0,1,168.49,191.51Z";
const MOVE: &str = "M87.51,64.49a12,12,0,0,1,0-17l32-32a12,12,0,0,1,17,0l32,32a12,12,0,0,1-17,17L140,53V96a12,12,0,0,1-24,0V53L104.49,64.49A12,12,0,0,1,87.51,64.49Zm64,127L140,203V160a12,12,0,0,0-24,0v43l-11.51-11.52a12,12,0,0,0-17,17l32,32a12,12,0,0,0,17,0l32-32a12,12,0,0,0-17-17Zm89-72-32-32a12,12,0,0,0-17,17L203,116H160a12,12,0,0,0,0,24h43l-11.52,11.51a12,12,0,0,0,17,17l32-32A12,12,0,0,0,240.49,119.51ZM53,140H96a12,12,0,0,0,0-24H53l11.52-11.51a12,12,0,1,0-17-17l-32,32a12,12,0,0,0,0,17l32,32a12,12,0,1,0,17-17Z";
const PEN: &str = "M227.31,73.37,182.63,28.68a16,16,0,0,0-22.63,0L36.69,152A15.86,15.86,0,0,0,32,163.31V208a16,16,0,0,0,16,16H92.69A15.86,15.86,0,0,0,104,219.31L227.31,96a16,16,0,0,0,0-22.63ZM192,108.68,147.31,64l24-24L216,84.68Z";
const HIGHLIGHTER: &str = "M253.66,106.34a8,8,0,0,0-11.32,0L192,156.69,107.31,72l50.35-50.34a8,8,0,1,0-11.32-11.32L96,60.69A16,16,0,0,0,93.18,79.5L72,100.69a16,16,0,0,0,0,22.62L76.69,128,18.34,186.34a8,8,0,0,0,3.13,13.25l72,24A7.88,7.88,0,0,0,96,224a8,8,0,0,0,5.66-2.34L136,187.31l4.69,4.69a16,16,0,0,0,22.62,0l21.18-21.18A16,16,0,0,0,203.31,168l50.35-50.34A8,8,0,0,0,253.66,106.34ZM152,180.69,83.31,112,104,91.31,172.69,160Z";

/// How a cursor is drawn: its icon, a turn in degrees, whether it sits at
/// the box's top-left corner (the ones that point with a tip) or in its
/// middle, and where it points, on the icon's grid.
struct Look {
    path: &'static str,
    turn: f32,
    corner: bool,
    hot: (f32, f32),
}

const MIDDLE: (f32, f32) = (128., 128.);

fn look(cursor: Cursor) -> Look {
    let middle = |path| Look {
        path,
        turn: 0.,
        corner: false,
        hot: MIDDLE,
    };
    match cursor {
        Cursor::Arrow => Look {
            path: ARROW,
            turn: 0.,
            corner: true,
            hot: (35., 35.),
        },
        Cursor::Text => middle(TEXT),
        Cursor::Link => Look {
            path: LINK,
            turn: 0.,
            corner: false,
            hot: (112., 22.),
        },
        Cursor::Open => middle(OPEN),
        Cursor::Grab => middle(GRAB),
        Cursor::Cross => middle(CROSS),
        Cursor::ResizeEw => middle(EW),
        Cursor::ResizeNs => middle(NS),
        Cursor::ResizeNwse => Look {
            turn: 45.,
            ..middle(EW)
        },
        Cursor::ResizeNesw => Look {
            turn: -45.,
            ..middle(EW)
        },
        Cursor::Move => middle(MOVE),
        Cursor::Pen => Look {
            path: PEN,
            turn: 0.,
            corner: true,
            hot: (35., 221.),
        },
        Cursor::Highlighter => Look {
            path: HIGHLIGHTER,
            turn: 0.,
            corner: true,
            hot: (22., 192.),
        },
    }
}

/// The icon's grid to the cursor's 32-unit box: the arrow comes out about
/// 13 units tall, smaller than the Windows arrow's 19.
const SCALE: f32 = 0.0672;

/// The edge's whole width, in the box's units: about one pixel outside the
/// icon at 100%, whatever the icon's scale.
const EDGE: f32 = 2.2;

/// How far the icon's grid sits from the box's corner.
fn offset(look: &Look) -> f32 {
    match look.corner {
        // In from the corner, so the edge of the highlighter's chisel
        // isn't cut.
        true => 1.6,
        false => 16. - 128. * SCALE,
    }
}

/// The pointer colour set in Windows, which Flumen's cursors follow.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Ink {
    White,
    Black,
}

/// The cursor as an SVG on a 32-unit box: the icon thick in the edge's
/// colour under a soft shadow, and the body's colour over it.
fn svg(cursor: Cursor, ink: Ink) -> String {
    let look = look(cursor);
    let o = offset(&look);
    let turn = match look.turn {
        0. => String::new(),
        turn => format!(" rotate({turn} 128 128)"),
    };
    let place = format!("translate({o} {o}) scale({SCALE}){turn}");
    let d = look.path;
    let (body, edge) = match ink {
        Ink::White => ("#fff", "#16161a"),
        Ink::Black => ("#16161a", "#fff"),
    };
    let width = EDGE / SCALE;
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><filter id="s" x="-25%" y="-25%" width="150%" height="150%"><feDropShadow dx="0.5" dy="0.8" stdDeviation="0.8" flood-color="#000" flood-opacity="0.38"/></filter></defs><g filter="url(#s)"><path transform="{place}" d="{d}" fill="{edge}" stroke="{edge}" stroke-width="{width}" stroke-linejoin="round"/></g><path transform="{place}" d="{d}" fill="{body}"/></svg>"##
    )
}

/// Where the cursor points, in pixels of a cursor `size` pixels square.
fn hotspot(cursor: Cursor, size: u32) -> (u32, u32) {
    let look = look(cursor);
    let o = offset(&look);
    let k = size as f32 / 32.;
    let at = |v: f32| (((o + v * SCALE) * k).round().max(0.) as u32).min(size - 1);
    (at(look.hot.0), at(look.hot.1))
}

/// The cursor drawn `size` pixels square.
fn pixels(cursor: Cursor, ink: Ink, size: u32) -> Option<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(&svg(cursor, ink), &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let k = size as f32 / 32.;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(k, k),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

/// Windows' own cursor for the same job, for when Flumen keeps those.
fn system(cursor: Cursor) -> PCWSTR {
    match cursor {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Text => IDC_IBEAM,
        Cursor::Link | Cursor::Open | Cursor::Grab => IDC_HAND,
        Cursor::Cross | Cursor::Pen | Cursor::Highlighter => IDC_CROSS,
        Cursor::ResizeEw => IDC_SIZEWE,
        Cursor::ResizeNs => IDC_SIZENS,
        Cursor::ResizeNwse => IDC_SIZENWSE,
        Cursor::ResizeNesw => IDC_SIZENESW,
        Cursor::Move => IDC_SIZEALL,
    }
}

/// The standard cursors GPUI sets, and ours for each.
const STANDARD: [(PCWSTR, Cursor); 8] = [
    (IDC_ARROW, Cursor::Arrow),
    (IDC_IBEAM, Cursor::Text),
    (IDC_HAND, Cursor::Link),
    (IDC_CROSS, Cursor::Cross),
    (IDC_SIZEWE, Cursor::ResizeEw),
    (IDC_SIZENS, Cursor::ResizeNs),
    (IDC_SIZENWSE, Cursor::ResizeNwse),
    (IDC_SIZENESW, Cursor::ResizeNesw),
];

fn load(id: PCWSTR) -> Option<HCURSOR> {
    // SAFETY: loads a shared system cursor, which is never destroyed.
    unsafe { LoadCursorW(None, id) }.ok()
}

thread_local! {
    /// Windows' handles for the standard cursors, loaded once.
    static HANDLES: Vec<(isize, Cursor)> = STANDARD
        .iter()
        .filter_map(|&(id, cursor)| Some((load(id)?.0 as isize, cursor)))
        .collect();
}

/// Ours for a standard cursor, if it is one GPUI sets.
fn standard(cursor: HCURSOR) -> Option<Cursor> {
    if cursor.is_invalid() {
        return None;
    }
    HANDLES.with(|handles| {
        handles
            .iter()
            .find(|(raw, _)| *raw == cursor.0 as isize)
            .map(|&(_, ours)| ours)
    })
}

/// Whether `wanted` may stand in for the standard cursor GPUI set: the
/// hands and move only where GPUI shows the pointing hand, and the pens
/// only where it shows the crosshair. So a cursor asked for by a view that
/// went away without taking it back never shows over the rest of the app.
fn fits(wanted: Cursor, standard: Option<Cursor>) -> bool {
    match wanted {
        Cursor::Open | Cursor::Grab | Cursor::Move => standard == Some(Cursor::Link),
        Cursor::Pen | Cursor::Highlighter => standard == Some(Cursor::Cross),
        other => standard == Some(other),
    }
}

#[derive(Default)]
struct State {
    /// What the code asked for over the standard cursor, and who asked.
    wanted: Option<(u64, Cursor)>,
    /// The cursor GPUI last posted, `Some(0)` for none; `None` until it
    /// posts one, while it shows the arrow.
    gpui: Option<isize>,
    /// Whether Flumen draws its own cursors, and in which colour, read once
    /// per settings change.
    ours: Option<Option<Ink>>,
    /// The pointer size the user set in Windows, at 96 DPI.
    base: Option<u32>,
    /// The cursors made so far, by kind, colour, and size. They live as
    /// long as the app, so none is destroyed.
    made: HashMap<(Cursor, Ink, u32), isize>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The colour Flumen draws its cursors in: the pointer's, when it is
/// Windows' white or black; none with high contrast on, or an inverted or
/// custom pointer colour, or the setting that keeps Windows' own cursors.
fn read_ours() -> Option<Ink> {
    if crate::theme::system_cursors() {
        return None;
    }
    let key = windows_registry::CURRENT_USER;
    let high_contrast = key
        .open(r"Control Panel\Accessibility\HighContrast")
        .and_then(|k| k.get_string("Flags"))
        .ok()
        .and_then(|flags| flags.trim().parse::<u32>().ok())
        .is_some_and(|flags| flags & 1 != 0);
    if high_contrast {
        return None;
    }
    // 0 is the white pointer and 1 the black one; 2 is inverted and 6 a
    // custom colour.
    match key
        .open(r"Software\Microsoft\Accessibility")
        .and_then(|k| k.get_u32("CursorType"))
    {
        Err(_) | Ok(0) => Some(Ink::White),
        Ok(1) => Some(Ink::Black),
        Ok(_) => None,
    }
}

/// Whether Settings offers the system's cursors in place of Flumen's.
pub const OWN_CURSORS: bool = true;

/// The Cursors setting changed: every window reads it again as the pointer
/// next moves over it. For the windows' thread.
pub fn cursors_changed() {
    STATE.with(|state| state.borrow_mut().ours = None);
}

/// The pointer size set in Windows, in pixels at 96 DPI.
fn read_base() -> u32 {
    windows_registry::CURRENT_USER
        .open(r"Control Panel\Cursors")
        .and_then(|k| k.get_u32("CursorBaseSize"))
        .unwrap_or(32)
        .clamp(32, 256)
}

/// The cursor to show for `cursor` at `dpi`: ours, or Windows' own.
fn handle(cursor: Cursor, dpi: u32) -> Option<HCURSOR> {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let Some(ink) = *state.ours.get_or_insert_with(read_ours) else {
            return load(system(cursor));
        };
        let base = *state.base.get_or_insert_with(read_base);
        let size = (base * dpi.max(96) / 96).clamp(16, 256);
        if let Some(&raw) = state.made.get(&(cursor, ink, size)) {
            return Some(HCURSOR(raw as _));
        }
        match make(cursor, ink, size) {
            Some(made) => {
                state.made.insert((cursor, ink, size), made.0 as isize);
                Some(made)
            }
            None => load(system(cursor)),
        }
    })
}

fn show(cursor: Cursor, dpi: u32) {
    if let Some(cursor) = handle(cursor, dpi) {
        // SAFETY: the cursor is a live one; SetCursor only swaps the shape.
        unsafe { SetCursor(Some(cursor)) };
    }
}

/// Asks for `cursor` over whatever GPUI shows, or, with `None`, stops
/// asking. `owner` names who asks, such as an editor, so one that stops
/// asking never clears what another asked for. The cursor changes at once,
/// so it shows even while a button is down. `scale` is the window's scale
/// factor.
pub fn want_cursor(owner: u64, cursor: Option<Cursor>, scale: f32) {
    let dpi = (96. * scale.max(0.5)).round() as u32;
    let changed = STATE.with(|state| {
        let mut state = state.borrow_mut();
        match cursor {
            Some(cursor) if state.wanted != Some((owner, cursor)) => {
                state.wanted = Some((owner, cursor));
                Some(Some(cursor))
            }
            None if state.wanted.is_some_and(|(by, _)| by == owner) => {
                state.wanted = None;
                Some(None)
            }
            _ => None,
        }
    });
    match changed {
        Some(Some(cursor)) => show(cursor, dpi),
        // Back to what GPUI shows.
        Some(None) => {
            let next = target(dpi);
            // SAFETY: SetCursor only swaps the shape, to a live cursor.
            unsafe {
                if GetCursor().0 != next.map_or(std::ptr::null_mut(), |c| c.0) {
                    SetCursor(next);
                }
            }
        }
        None => {}
    }
}

/// The message GPUI posts to each of its windows with the cursor it
/// picked, `WM_GPUI_CURSOR_STYLE_CHANGED` in `gpui_windows`.
const GPUI_CURSOR: u32 = WM_USER + 1;

/// What the pointer shows over a Flumen window: what the code asked for
/// where it fits, else ours for GPUI's standard cursor, else GPUI's own.
/// `None` while GPUI hides it.
fn target(dpi: u32) -> Option<HCURSOR> {
    let (gpui, wanted) = STATE.with(|state| {
        let state = state.borrow();
        (state.gpui, state.wanted.map(|(_, cursor)| cursor))
    });
    let gpui = match gpui {
        Some(0) => return None,
        Some(raw) => HCURSOR(raw as _),
        None => load(IDC_ARROW)?,
    };
    let standard = standard(gpui);
    match wanted.filter(|&c| fits(c, standard)).or(standard) {
        Some(cursor) => handle(cursor, dpi),
        None => Some(gpui),
    }
}

/// Sets [`target`] over `hwnd`, unless it already shows.
///
/// # Safety
/// `hwnd` is a live window of this thread.
unsafe fn set_target(hwnd: HWND) {
    // SAFETY: the window is live; these only read its DPI and the cursor,
    // and swap the cursor's shape.
    unsafe {
        let next = target(GetDpiForWindow(hwnd));
        if GetCursor().0 != next.map_or(std::ptr::null_mut(), |c| c.0) {
            SetCursor(next);
        }
    }
}

/// Whether Windows' standard cursor shows while Flumen draws its own:
/// GPUI set it outside `WM_SETCURSOR`, as it does to show the cursor again
/// after hiding it while you type.
fn shows_standard() -> bool {
    // SAFETY: only reads the cursor's handle.
    let shown = unsafe { GetCursor() };
    standard(shown).is_some()
        && STATE.with(|state| {
            state
                .borrow_mut()
                .ours
                .get_or_insert_with(read_ours)
                .is_some()
        })
}

/// Whether a `WM_SETCURSOR` is over the window's edge, where Windows'
/// resize cursors show.
fn edge(lparam: LPARAM) -> bool {
    (HTLEFT..=HTBORDER).contains(&((lparam.0 & 0xFFFF) as u32))
}

/// Lets Flumen's cursors show in `hwnd`. A second call for the same window
/// changes nothing. Main thread only, like the window.
pub fn adopt_cursors(hwnd: Hwnd) {
    const ID: usize = 2;
    unsafe extern "system" fn swap(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        _: usize,
    ) -> LRESULT {
        // SAFETY: the window is live and this thread's. GPUI's window
        // procedure gets every message but `WM_SETCURSOR` over a shown
        // cursor, and the calls around it only read the cursor and swap
        // its shape.
        unsafe {
            match message {
                // Over the whole window, the tab strip that drags it
                // included; only its edges keep Windows' resize cursors,
                // and a disabled window its class cursor. With no cursor
                // shown, as while GPUI hides it as you type, GPUI decides.
                WM_SETCURSOR
                    if IsWindowEnabled(hwnd).as_bool()
                        && !edge(lparam)
                        && !GetCursor().is_invalid() =>
                {
                    set_target(hwnd);
                    return LRESULT(1);
                }
                GPUI_CURSOR => STATE.with(|state| state.borrow_mut().gpui = Some(lparam.0)),
                _ => {}
            }
            let hidden = GetCursor().is_invalid();
            let done = DefSubclassProc(hwnd, message, wparam, lparam);
            match message {
                // GPUI showed its standard cursor again after hiding it.
                WM_SETCURSOR if hidden && !edge(lparam) && shows_standard() => set_target(hwnd),
                WM_MOUSEMOVE | GPUI_CURSOR if hidden && shows_standard() => set_target(hwnd),
                // The pointer's colour, size, or high contrast may have
                // changed.
                WM_SETTINGCHANGE => STATE.with(|state| {
                    let mut state = state.borrow_mut();
                    state.ours = None;
                    state.base = None;
                }),
                WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(hwnd, Some(swap), id);
                }
                _ => {}
            }
            done
        }
    }
    if !hwnd.is_ours() {
        return;
    }
    // SAFETY: the window is this process's and lives on this thread; the
    // subclass holds no data and removes itself on WM_NCDESTROY.
    let _ = unsafe { SetWindowSubclass(hwnd.raw(), Some(swap), ID, 0) };
}

fn make(cursor: Cursor, ink: Ink, size: u32) -> Option<HCURSOR> {
    let pixmap = pixels(cursor, ink, size)?;
    let header = BITMAPV5HEADER {
        bV5Size: std::mem::size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: size as i32,
        // Negative: the rows run from the top, as the pixmap's do.
        bV5Height: -(size as i32),
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5RedMask: 0x00FF_0000,
        bV5GreenMask: 0x0000_FF00,
        bV5BlueMask: 0x0000_00FF,
        bV5AlphaMask: 0xFF00_0000,
        ..Default::default()
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: the header is a valid 32-bit top-down DIB header that lives
    // across the call; `bits` receives the section's pixels.
    let color = unsafe {
        CreateDIBSection(
            None,
            &header as *const BITMAPV5HEADER as *const BITMAPINFO,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
    }
    .ok()?;
    if bits.is_null() {
        // SAFETY: the bitmap was just made and nothing else holds it.
        let _ = unsafe { DeleteObject(color.into()) };
        return None;
    }
    // SAFETY: the section holds `size * size` 32-bit pixels, and only this
    // function writes them, before the cursor copies them.
    let out =
        unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize) };
    for (to, from) in out.chunks_exact_mut(4).zip(pixmap.pixels()) {
        let c = from.demultiply();
        to.copy_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    // The colour bitmap's alpha draws the cursor; the mask is all clear.
    let mask_bits = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
    // SAFETY: `mask_bits` holds a word-aligned 1-bit row for every line.
    let mask = unsafe {
        CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            Some(mask_bits.as_ptr().cast()),
        )
    };
    let (x, y) = hotspot(cursor, size);
    let info = ICONINFO {
        fIcon: false.into(),
        xHotspot: x,
        yHotspot: y,
        hbmMask: mask,
        hbmColor: color,
    };
    // SAFETY: both bitmaps are live; the cursor copies them, so they are
    // freed after.
    let made = unsafe { CreateIconIndirect(&info) };
    unsafe {
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
    }
    made.ok().map(|icon| HCURSOR(icon.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Cursor; 13] = [
        Cursor::Arrow,
        Cursor::Text,
        Cursor::Link,
        Cursor::Open,
        Cursor::Grab,
        Cursor::Cross,
        Cursor::ResizeEw,
        Cursor::ResizeNs,
        Cursor::ResizeNwse,
        Cursor::ResizeNesw,
        Cursor::Move,
        Cursor::Pen,
        Cursor::Highlighter,
    ];

    /// With Windows' cursors chosen, each of Flumen's gives way to one of
    /// those, and the change drops what was read before.
    #[test]
    fn every_cursor_has_one_of_windows_to_give_way_to() {
        STATE.with(|state| state.borrow_mut().ours = Some(None));
        for cursor in ALL {
            let shown = handle(cursor, 96).expect("a cursor");
            assert_eq!(Some(shown), load(system(cursor)), "{cursor:?}");
        }
        cursors_changed();
        assert!(STATE.with(|state| state.borrow().ours.is_none()));
    }

    #[test]
    fn every_cursor_draws_its_body_inside_an_edge_and_fits_its_box() {
        for (cursor, ink) in ALL
            .into_iter()
            .flat_map(|c| [(c, Ink::White), (c, Ink::Black)])
        {
            for size in [32, 48, 64] {
                let pixmap = pixels(cursor, ink, size).expect("the cursor draws");
                let px: Vec<_> = pixmap.pixels().iter().map(|p| p.demultiply()).collect();
                let white = px
                    .iter()
                    // A thin white edge, as the black crosshair's, is
                    // never a whole pixel wide at the smallest size.
                    .filter(|p| p.alpha() > 200 && p.red() > 180)
                    .count();
                let dark = px
                    .iter()
                    .filter(|p| p.alpha() > 200 && p.red() < 60)
                    .count();
                assert!(
                    white > 0 && dark > 0,
                    "{cursor:?} {ink:?} at {size} has a white part and a dark one"
                );
                // Nothing is cut off: the outermost ring of pixels holds at
                // most shadow.
                let s = size as usize;
                let rim = (0..s).flat_map(|i| [(i, 0), (i, s - 1), (0, i), (s - 1, i)]);
                assert!(
                    rim.map(|(x, y)| px[y * s + x].alpha()).all(|a| a < 128),
                    "{cursor:?} {ink:?} at {size} stays inside its box"
                );
            }
        }
    }

    #[test]
    fn the_body_takes_the_pointer_colour() {
        let middle = |ink| {
            let pixmap = pixels(Cursor::Grab, ink, 32).expect("the hand draws");
            pixmap.pixel(16, 17).expect("in the box").demultiply().red()
        };
        assert_eq!(
            middle(Ink::White),
            255,
            "a white hand for the white pointer"
        );
        assert!(middle(Ink::Black) < 40, "a dark hand for the black pointer");
    }

    #[test]
    fn a_cursor_points_where_its_tip_is() {
        // The arrow's and the pen's tips sit near the corners they point to.
        let (x, y) = hotspot(Cursor::Arrow, 32);
        assert!(x <= 6 && y <= 6, "the arrow points top-left, at ({x}, {y})");
        let (x, y) = hotspot(Cursor::Pen, 32);
        assert!(
            x <= 6 && y >= 14,
            "the pen points bottom-left, at ({x}, {y})"
        );
        assert_eq!(
            hotspot(Cursor::Grab, 32),
            (16, 16),
            "a hand holds at its middle"
        );
        assert_eq!(hotspot(Cursor::Grab, 48), (24, 24));
    }

    #[test]
    #[ignore = "writes PNGs for a look; set DUMP_CURSORS to a folder"]
    fn dump() {
        let dir = std::env::var("DUMP_CURSORS").expect("DUMP_CURSORS");
        for cursor in ALL {
            for ink in [Ink::White, Ink::Black] {
                for size in [32, 48] {
                    let path = format!("{dir}/{cursor:?}-{ink:?}-{size}.png");
                    pixels(cursor, ink, size).unwrap().save_png(path).unwrap();
                }
            }
        }
    }
}
