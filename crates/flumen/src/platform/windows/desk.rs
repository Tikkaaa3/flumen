//! Windows, monitors, the foreground, and one Flumen per data folder.
//!
//! The reads here send no message to any window, so they are safe anywhere.
//! Everything that sends a message into a window goes through [`apply`].

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use flumen_model::MonitorKey;
use gpui::{DisplayId, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT,
    WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRoundRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, HDC,
    HMONITOR, HRGN, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MONITORINFOEXW,
    MonitorFromPoint, MonitorFromRect, MonitorFromWindow, RGN_OR, ScreenToClient, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, INFINITE, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, GCLP_HICON, GCLP_HICONSM, GWL_EXSTYLE, GWL_STYLE,
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    HTCAPTION, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, IsWindow, IsWindowVisible, LR_SHARED,
    LoadImageW, MONITORINFOF_PRIMARY, PostMessageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    SPI_SETWORKAREA, SW_HIDE, SW_SHOWNA, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetClassLongPtrW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_ACTIVATE, WM_CLOSE, WM_EXITSIZEMOVE,
    WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_SETICON, WM_SETTINGCHANGE, WS_CAPTION, WS_EX_NOACTIVATE,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, HSTRING, PCWSTR};

use super::tray::{OsEvent, OsSender};

/// A top-level window. Opaque outside the platform module.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Hwnd(isize);

impl Hwnd {
    /// The window's handle. It stays valid until GPUI destroys the window.
    pub fn of(window: &Window) -> Hwnd {
        match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Hwnd(handle.hwnd.get()),
            other => unreachable!("GPUI's Windows backend gave {other:?}, not an HWND"),
        }
    }

    /// The window's handle, or `None` where [`Hwnd::of`] would panic, such
    /// as while GPUI tears the window down. For paths that run every frame.
    pub fn try_of(window: &Window) -> Option<Hwnd> {
        match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Some(Hwnd(handle.hwnd.get())),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn fake(n: isize) -> Hwnd {
        Hwnd(n)
    }

    pub(super) fn raw(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    /// Whether the handle still names a window of this process. A handle of
    /// a destroyed window can be reused by another app's window.
    pub(super) fn is_ours(self) -> bool {
        let mut pid = 0;
        // SAFETY: both calls only read the handle, and `pid` outlives the call.
        unsafe {
            IsWindow(Some(self.raw())).as_bool()
                && GetWindowThreadProcessId(self.raw(), Some(&mut pid)) != 0
                && pid == GetCurrentProcessId()
        }
    }

    /// Whether the handle names a window of any app, such as the one the
    /// foreground goes back to.
    fn is_window(self) -> bool {
        // SAFETY: only reads the handle.
        unsafe { IsWindow(Some(self.raw())) }.as_bool()
    }
}

/// Physical pixels in virtual-screen coordinates, as `GetWindowRect`,
/// `SetWindowPos`, and `MONITORINFO` use them. GPUI's logical origins from
/// displays of different scales are not one coordinate space, so every
/// position the companion computes is a `PhysRect`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PhysRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl PhysRect {
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests ask it"))]
    pub fn contains(&self, inner: PhysRect) -> bool {
        inner.x >= self.x
            && inner.y >= self.y
            && inner.x + inner.w <= self.x + self.w
            && inner.y + inner.h <= self.y + self.h
    }

    fn of(rect: RECT) -> PhysRect {
        PhysRect {
            x: rect.left,
            y: rect.top,
            w: rect.right - rect.left,
            h: rect.bottom - rect.top,
        }
    }
}

/// A connected monitor, read fresh on each call.
#[derive(Clone, PartialEq, Debug)]
pub struct Monitor {
    pub key: MonitorKey,
    pub bounds: PhysRect,
    /// The bounds without the taskbar.
    pub work: PhysRect,
    /// The effective DPI, 96 at 100%.
    pub dpi: u32,
    pub primary: bool,
    handle: isize,
}

impl Monitor {
    /// Physical pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    /// What `WindowOptions::display_id` takes to open a window on this
    /// monitor. On Windows GPUI's `DisplayId` is the `HMONITOR`, which lasts
    /// only while the monitor stays connected, so it is never stored.
    pub fn display_id(&self) -> DisplayId {
        DisplayId::new(self.handle as u64)
    }

    #[cfg(test)]
    pub fn fake(key: &str, bounds: PhysRect, work: PhysRect, dpi: u32, primary: bool) -> Monitor {
        Monitor {
            key: MonitorKey::new(key).unwrap(),
            bounds,
            work,
            dpi,
            primary,
            handle: 0,
        }
    }
}

/// Every connected monitor.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the `Vec` that `monitors` passes, alive and
        // borrowed by nothing else for the whole enumeration.
        unsafe { (*(found.0 as *mut Vec<HMONITOR>)).push(monitor) };
        BOOL(1)
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback runs synchronously, inside this call, while
    // `handles` is alive.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(each),
            LPARAM(&mut handles as *mut Vec<HMONITOR> as isize),
        );
    }
    handles.into_iter().filter_map(monitor).collect()
}

/// The monitor that holds most of `hwnd`, or the nearest one. `None` when the
/// window is gone or the monitor went away in between.
pub fn monitor_of(hwnd: Hwnd) -> Option<Monitor> {
    if !hwnd.is_ours() {
        return None;
    }
    // SAFETY: only reads the window's rectangle.
    monitor(unsafe { MonitorFromWindow(hwnd.raw(), MONITOR_DEFAULTTONEAREST) })
}

fn monitor(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let (mut dpi, mut unused) = (96, 0);
    // SAFETY: `info` is a MONITORINFOEXW with its size set, which
    // GetMonitorInfoW accepts through a MONITORINFO pointer.
    unsafe {
        GetMonitorInfoW(handle, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO)
            .ok()
            .ok()?;
        if GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused).is_err() {
            dpi = 96;
        }
    }
    let device = &info.szDevice;
    let len = device.iter().position(|&c| c == 0).unwrap_or(device.len());
    Some(Monitor {
        key: monitor_key(&String::from_utf16_lossy(&device[..len]))?,
        bounds: PhysRect::of(info.monitorInfo.rcMonitor),
        work: PhysRect::of(info.monitorInfo.rcWork),
        dpi,
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        handle: handle.0 as isize,
    })
}

/// The one place a `MonitorKey` is made: the GDI device name, such as
/// `\\.\DISPLAY1`. It is what GPUI's `uuid()` hashes, and it stays the same
/// across runs while Windows keeps the numbering.
fn monitor_key(device: &str) -> Option<MonitorKey> {
    MonitorKey::new(device)
}

/// The window's outer rectangle. `None` when the window is gone.
pub fn window_rect(hwnd: Hwnd) -> Option<PhysRect> {
    let mut rect = RECT::default();
    // SAFETY: only reads the window's rectangle into `rect`.
    unsafe { GetWindowRect(hwnd.raw(), &mut rect) }.ok()?;
    Some(PhysRect::of(rect))
}

/// The DPI of the monitor the window is on. `None` when the window is gone.
pub fn dpi_of(hwnd: Hwnd) -> Option<u32> {
    // SAFETY: only reads; an invalid handle gives 0.
    Some(unsafe { GetDpiForWindow(hwnd.raw()) }).filter(|&dpi| dpi != 0)
}

/// Whether Windows hides the window. A minimized window is not hidden.
pub fn is_hidden(hwnd: Hwnd) -> bool {
    // SAFETY: only reads the window's style; false for a handle that is gone.
    !unsafe { IsWindowVisible(hwnd.raw()) }.as_bool()
}

/// Posts `WM_CLOSE`, as the title bar's Close button does, so the window's
/// own close handler decides. It returns before the window has heard it.
/// False when Windows refused the message, or when the handle no longer
/// names a window of this process: a stale handle Windows reused for
/// another app's window must never get our `WM_CLOSE`.
pub fn request_close(hwnd: Hwnd) -> bool {
    if !hwnd.is_ours() {
        return false;
    }
    // SAFETY: PostMessageW only queues the message, and fails for a handle
    // that is no longer a window.
    unsafe { PostMessageW(Some(hwnd.raw()), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
}

/// Tells a window of this process that it came to the front, or went behind
/// another one, as Windows does. Only the window's own state changes: the
/// foreground stays where it is. The replay uses it. False when Windows
/// refused the message.
pub fn tell_active(hwnd: Hwnd, active: bool) -> bool {
    if !hwnd.is_ours() {
        return false;
    }
    // SAFETY: PostMessageW only queues the message, and fails for a handle
    // that is no longer a window.
    let active = WPARAM(usize::from(active));
    unsafe { PostMessageW(Some(hwnd.raw()), WM_ACTIVATE, active, LPARAM(0)) }.is_ok()
}

/// Which window has the foreground.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Foreground {
    /// No window has it, such as during a switch.
    Nobody,
    /// A window of another app.
    Other(Hwnd),
    /// A window of this process, shown or not.
    Ours(Hwnd),
}

pub fn foreground() -> Foreground {
    // SAFETY: takes no argument and only reads.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return Foreground::Nobody;
    }
    let hwnd = Hwnd(hwnd.0 as isize);
    if hwnd.is_ours() {
        Foreground::Ours(hwnd)
    } else {
        Foreground::Other(hwnd)
    }
}

/// The monitor that holds most of `hwnd`, a window of any app.
pub fn monitor_holding(hwnd: Hwnd) -> Option<Monitor> {
    if !hwnd.is_window() {
        return None;
    }
    // SAFETY: only reads the window's rectangle.
    monitor(unsafe { MonitorFromWindow(hwnd.raw(), MONITOR_DEFAULTTONEAREST) })
}

/// Where the real mouse pointer is in `hwnd`'s client area, in physical
/// pixels. It reads only, and sends the window no message, so it is safe
/// while GPUI is borrowed.
pub fn pointer_in_client(hwnd: Hwnd) -> Option<(i32, i32)> {
    let mut at = POINT::default();
    // SAFETY: both calls only read, and `at` outlives them.
    unsafe {
        GetCursorPos(&mut at).ok()?;
        ScreenToClient(hwnd.raw(), &mut at).ok().ok()?;
    }
    Some((at.x, at.y))
}

/// Whether `at`, in screen pixels, is inside `window`'s rect and, when the
/// window has a shape of its own, inside that shape.
///
/// # Safety
///
/// Every call only reads; the region made here is deleted here.
unsafe fn holds_point(window: HWND, at: POINT) -> bool {
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, GetWindowRgn, PtInRegion, RGN_ERROR};
    let mut rect = RECT::default();
    // SAFETY: as the function's own.
    unsafe {
        if GetWindowRect(window, &mut rect).is_err()
            || !(at.x >= rect.left && at.x < rect.right && at.y >= rect.top && at.y < rect.bottom)
        {
            return false;
        }
        let region = CreateRectRgn(0, 0, 0, 0);
        if region.is_invalid() {
            return true;
        }
        let shaped = GetWindowRgn(window, region) != RGN_ERROR;
        let off = shaped && !PtInRegion(region, at.x - rect.left, at.y - rect.top).as_bool();
        let _ = DeleteObject(region.into());
        !off
    }
}

/// Whether the real mouse pointer is over `hwnd`'s own shape, whatever is
/// above it. Reads only, like [`pointer_over`]. A press the disc heard
/// came through any window above it, so whether the pointer has left the
/// disc is a question about the disc alone.
pub fn pointer_on_shape(hwnd: Hwnd) -> bool {
    let mut at = POINT::default();
    // SAFETY: every call only reads, and `at` outlives the one that fills it.
    unsafe {
        GetCursorPos(&mut at).is_ok()
            && IsWindowVisible(hwnd.raw()).as_bool()
            && holds_point(hwnd.raw(), at)
    }
}

/// Whether the real mouse pointer is over `hwnd`'s shape and no window
/// above it covers that point. It reads only and sends no window a
/// message, so it is safe while GPUI is borrowed: `WindowFromPoint` would
/// send our own window a hit test from inside its frame. False when
/// Windows can't report the pointer.
pub fn pointer_over(hwnd: Hwnd) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDPREV, GetWindow, WS_EX_TRANSPARENT};
    let mut at = POINT::default();
    // SAFETY: every call only reads, and `at` and `cloaked` outlive the
    // calls that fill them.
    unsafe {
        if GetCursorPos(&mut at).is_err()
            || !IsWindowVisible(hwnd.raw()).as_bool()
            || !holds_point(hwnd.raw(), at)
        {
            return false;
        }
        // A shown window above ours, of any app, whose shape holds the
        // point: a shaped window passes clicks through outside its shape.
        let mut above = GetWindow(hwnd.raw(), GW_HWNDPREV);
        while let Ok(window) = above {
            let mut cloaked = 0u32;
            let covers = IsWindowVisible(window).as_bool()
                && !IsIconic(window).as_bool()
                && GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_TRANSPARENT.0 as isize == 0
                && DwmGetWindowAttribute(
                    window,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    size_of::<u32>() as u32,
                )
                .map_or(true, |()| cloaked == 0)
                && holds_point(window, at);
            if covers {
                return false;
            }
            above = GetWindow(window, GW_HWNDPREV);
        }
        true
    }
}

/// Whether the primary mouse button is down now, swapped buttons counted.
pub fn primary_button_down() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // SAFETY: both calls take plain values and only read.
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(i32::from(button.0)) < 0
    }
}

/// The monitor under the mouse pointer.
pub fn pointer_monitor() -> Option<Monitor> {
    let mut at = POINT::default();
    // SAFETY: both calls only read, and `at` outlives the first.
    unsafe {
        GetCursorPos(&mut at).ok()?;
        monitor(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST))
    }
}

/// What the companion does to a window. [`apply`] is the only way to run
/// one, because each sends messages into GPUI's window procedure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Right after GPUI opens a companion window, before it is used:
    /// - replace GPUI's caption style with `WS_POPUP`, which removes the
    ///   1 px line at the top and the shadow;
    /// - add `WS_EX_NOACTIVATE` for the icon, so a click on it leaves the
    ///   foreground with the user's app;
    /// - set the position and the physical size exactly, which also
    ///   overwrites the size GPUI scales twice when it opens a window on a
    ///   display that is not at 100%.
    ///
    /// Never call GPUI's `Window::resize` on the window afterwards: GPUI
    /// keeps the frame size it measured before the restyle.
    Seat {
        hwnd: Hwnd,
        rect: PhysRect,
        kind: SeatKind,
    },
    /// Position and physical size. Onto a monitor of another scale too: GPUI
    /// then follows the new scale, and the logical size is `rect` over it.
    Move {
        hwnd: Hwnd,
        rect: PhysRect,
    },
    /// Shows the window as it was, without taking the foreground.
    Show(Hwnd),
    Hide(Hwnd),
    /// For the main window: shows it when hidden, restores it when
    /// minimized, and moves it onto the primary monitor's work area when no
    /// monitor holds it any more, all without taking the foreground.
    BringBack(Hwnd),
    /// `SetForegroundWindow`. Never GPUI's `activate_window`, which sends a
    /// synthetic Alt press to the app the user is in.
    Foreground(Hwnd),
    /// Gives the window the shape of `outline`: Windows shows, blurs
    /// behind, and hit-tests only inside it, so a click beside the shape
    /// goes to the window under it.
    Shape {
        hwnd: Hwnd,
        outline: Outline,
    },
}

/// A rectangle with round corners, in physical pixels from the window's
/// top-left corner.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RoundRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub radius: i32,
}

/// Up to three round rectangles that together are a window's shape.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Outline {
    parts: [RoundRect; 3],
    len: u8,
}

impl Outline {
    /// The outline of these parts. Empty parts are left out, and a fourth
    /// part on is dropped.
    pub fn of(parts: &[RoundRect]) -> Outline {
        let mut outline = Outline::default();
        for part in parts.iter().filter(|p| p.w > 0 && p.h > 0).take(3) {
            outline.parts[usize::from(outline.len)] = *part;
            outline.len += 1;
        }
        outline
    }

    pub fn parts(&self) -> &[RoundRect] {
        &self.parts[..usize::from(self.len)]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SeatKind {
    Icon,
    Popup,
}

/// Effects to run in order once the GPUI `App` is no longer borrowed.
#[derive(Default, PartialEq, Debug)]
#[must_use = "run them with platform::apply once the App is no longer borrowed"]
pub struct Effects(Vec<Effect>);

impl Effects {
    pub fn push(&mut self, effect: Effect) {
        self.0.push(effect);
    }
}

/// What the effects achieved, for the report.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Applied {
    /// Whether the last `Foreground` effect got the foreground.
    pub foreground: Option<bool>,
}

/// Runs each effect in order. An effect on a window that is gone does
/// nothing.
///
/// Call it only while no GPUI `App` is borrowed: from an async task, between
/// two `update` calls, never inside `update`, a render, a GPUI callback, or
/// `cx.defer`. These calls send messages to GPUI's window procedure, which
/// then borrows the `App` itself. Under a borrow a move across monitors
/// panics, and on one monitor GPUI drops the bounds update. That is why
/// this function takes no `cx`.
pub fn apply(effects: Effects) -> Applied {
    let mut applied = Applied::default();
    for effect in effects.0 {
        match effect {
            Effect::Seat { hwnd, rect, kind } if hwnd.is_ours() => seat(hwnd, rect, kind),
            Effect::Move { hwnd, rect } if hwnd.is_ours() => place(hwnd, rect, false),
            Effect::Show(hwnd) if hwnd.is_ours() => show(hwnd, SW_SHOWNA),
            Effect::Hide(hwnd) if hwnd.is_ours() => show(hwnd, SW_HIDE),
            Effect::BringBack(hwnd) if hwnd.is_ours() => bring_back(hwnd),
            Effect::Shape { hwnd, outline } if hwnd.is_ours() => {
                shape(hwnd, &outline);
                super::backdrop::shape(hwnd, &outline);
            }
            Effect::Foreground(hwnd) => {
                // SAFETY: SetForegroundWindow only reads the handle.
                let ok = hwnd.is_window() && unsafe { SetForegroundWindow(hwnd.raw()) }.as_bool();
                applied.foreground = Some(ok);
            }
            _ => {}
        }
    }
    applied
}

fn seat(hwnd: Hwnd, rect: PhysRect, kind: SeatKind) {
    let caption = WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
    // SAFETY: the window is this process's; the style words are plain bits.
    unsafe {
        let style = GetWindowLongPtrW(hwnd.raw(), GWL_STYLE) as u32;
        SetWindowLongPtrW(
            hwnd.raw(),
            GWL_STYLE,
            ((style & !caption.0) | WS_POPUP.0) as isize,
        );
        if kind == SeatKind::Icon {
            let ex = GetWindowLongPtrW(hwnd.raw(), GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(hwnd.raw(), GWL_EXSTYLE, (ex | WS_EX_NOACTIVATE.0) as isize);
        }
    }
    place(hwnd, rect, true);
}

/// Sets the window's rect exactly. Onto a monitor of another DPI it first
/// moves without a size: the move crosses the DPI and Windows rescales the
/// window then, so the exact size set after it is not scaled a second time.
/// One call with the size would end `dpi ratio` times too large (measured).
fn place(hwnd: Hwnd, rect: PhysRect, frame_changed: bool) {
    let target = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    };
    // SAFETY: only reads the rectangle.
    let monitor = unsafe { MonitorFromRect(&target, MONITOR_DEFAULTTONEAREST) };
    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: the window is this process's.
    unsafe {
        if let Some(new) = self::monitor(monitor)
            && Some(new.dpi) != dpi_of(hwnd)
        {
            let _ = SetWindowPos(hwnd.raw(), None, rect.x, rect.y, 0, 0, flags | SWP_NOSIZE);
        }
        let flags = if frame_changed {
            flags | SWP_FRAMECHANGED
        } else {
            flags
        };
        let _ = SetWindowPos(hwnd.raw(), None, rect.x, rect.y, rect.w, rect.h, flags);
        // A rect across two monitors can land the first move's old size
        // mostly on the other one, so the window takes a DPI the rect
        // doesn't and Windows scales the size set after it once more. By
        // now the window is at the DPI it ends at, so setting the rect
        // again sticks.
        if window_rect(hwnd) != Some(rect) {
            let _ = SetWindowPos(hwnd.raw(), None, rect.x, rect.y, rect.w, rect.h, flags);
        }
    }
}

/// Sets the window's region to the union of the outline's parts. An
/// outline with no part, or a region Windows can't make, leaves the window
/// as it was.
fn shape(hwnd: Hwnd, outline: &Outline) {
    let mut total: Option<HRGN> = None;
    for part in outline.parts() {
        // A region has no soft edge, so it is one pixel larger all round
        // than the shape, whose smooth edge the view and the backdrop draw
        // inside it.
        let d = (part.radius.max(0) + 1) * 2;
        // The right and bottom edges of a round region are outside it, so
        // one more pixel each way covers exactly `w` by `h`.
        // SAFETY: plain values in, a region handle out, checked below.
        let region = unsafe {
            CreateRoundRectRgn(
                part.x - 1,
                part.y - 1,
                part.x + part.w + 2,
                part.y + part.h + 2,
                d,
                d,
            )
        };
        if region.is_invalid() {
            continue;
        }
        match total {
            None => total = Some(region),
            Some(into) => {
                // SAFETY: both regions are this function's own and valid;
                // `region` is deleted once it is merged into `into`.
                unsafe {
                    let _ = CombineRgn(Some(into), Some(into), Some(region), RGN_OR);
                    let _ = DeleteObject(region.into());
                }
            }
        }
    }
    let Some(region) = total else {
        return;
    };
    // SAFETY: the window is this process's. On success Windows owns the
    // region; on failure it is still ours to delete.
    unsafe {
        if SetWindowRgn(hwnd.raw(), Some(region), true) == 0 {
            let _ = DeleteObject(region.into());
        }
    }
}

fn show(hwnd: Hwnd, how: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD) {
    // SAFETY: the window is this process's.
    let _ = unsafe { ShowWindow(hwnd.raw(), how) };
}

fn bring_back(hwnd: Hwnd) {
    // SW_SHOWNOACTIVATE restores a minimized window, while SW_SHOWNA would
    // leave a maximized one maximized.
    // SAFETY: only reads the window's state.
    let minimized = unsafe { IsIconic(hwnd.raw()) }.as_bool();
    show(
        hwnd,
        if minimized {
            SW_SHOWNOACTIVATE
        } else {
            SW_SHOWNA
        },
    );
    // SAFETY: only reads the window's rectangle.
    let on_none = unsafe { MonitorFromWindow(hwnd.raw(), MONITOR_DEFAULTTONULL) }.is_invalid();
    let primary = monitors().into_iter().find(|monitor| monitor.primary);
    if let (true, Some(primary), Some(rect)) = (on_none, primary, window_rect(hwnd)) {
        place(hwnd, centred_in(rect, primary.work), false);
    }
}

/// `rect` moved to the middle of `work`, and shrunk to fit it.
fn centred_in(rect: PhysRect, work: PhysRect) -> PhysRect {
    let (w, h) = (rect.w.min(work.w), rect.h.min(work.h));
    PhysRect {
        x: work.x + (work.w - w) / 2,
        y: work.y + (work.h - h) / 2,
        w,
        h,
    }
}

/// The side of a small icon, as the taskbar's tray draws one, in pixels at
/// the main display's scale. 16 when Windows won't say.
pub fn small_icon_px() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics;
    // SAFETY: `GetSystemMetrics` takes no pointers and only reads a setting.
    let side = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(side)
        .ok()
        .filter(|side| *side > 0)
        .unwrap_or(16)
}

/// Switches `hwnd`'s taskbar, Alt+Tab, and window-class icons among the
/// four embedded icons (resource IDs `1` to `4`, `Theme::icon_index` plus one) so the
/// Windows app icon follows the selected Light/Dark theme and Accent.
pub fn set_window_icon(hwnd: Hwnd, index: u8) {
    if !hwnd.is_ours() {
        return;
    }
    let resource_id = usize::from(index) + 1;
    let dpi = dpi_of(hwnd).unwrap_or(96);
    // SAFETY: `GetModuleHandleW(None)` returns this executable's HMODULE,
    // `LR_SHARED` returns a process-owned icon handle that needs no destroy,
    // and `hwnd` belongs to this process.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let big_w = GetSystemMetricsForDpi(SM_CXICON, dpi);
        let big_h = GetSystemMetricsForDpi(SM_CYICON, dpi);
        let small_w = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
        let small_h = GetSystemMetricsForDpi(SM_CYSMICON, dpi);
        if let Ok(big) = LoadImageW(
            Some(module.into()),
            PCWSTR(resource_id as *const u16),
            IMAGE_ICON,
            big_w,
            big_h,
            LR_SHARED,
        ) {
            let _ = SetClassLongPtrW(hwnd.raw(), GCLP_HICON, big.0 as isize);
            let _ = SendMessageW(
                hwnd.raw(),
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big.0 as isize)),
            );
        }
        if let Ok(small) = LoadImageW(
            Some(module.into()),
            PCWSTR(resource_id as *const u16),
            IMAGE_ICON,
            small_w,
            small_h,
            LR_SHARED,
        ) {
            let _ = SetClassLongPtrW(hwnd.raw(), GCLP_HICONSM, small.0 as isize);
            let _ = SendMessageW(
                hwnd.raw(),
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small.0 as isize)),
            );
        }
    }
}

/// Starts the system's move loop for `hwnd`, as a press on a title bar
/// does. Call it from the mouse handler that saw the drag begin. It only
/// posts a message, so it is safe while the `App` is borrowed. GPUI gets no
/// mouse-up after the drag.
pub fn start_drag(hwnd: Hwnd) {
    // A stale handle reused by another app's window is not ours to drag.
    if !hwnd.is_ours() {
        return;
    }
    // SAFETY: ReleaseCapture takes no argument, and PostMessageW only queues
    // a message for the window.
    unsafe {
        let _ = ReleaseCapture();
        let _ = PostMessageW(
            Some(hwnd.raw()),
            WM_NCLBUTTONDOWN,
            WPARAM(HTCAPTION as usize),
            LPARAM(0),
        );
    }
}

/// Sends `OsEvent::DragEnded(hwnd)` each time the user's move loop on
/// `hwnd` ends. Only that loop sends `WM_EXITSIZEMOVE`; the app's own
/// `Move` and `Seat` never do, so a placement by the app is never taken
/// for the user's. Safe while the `App` is borrowed, because it sends no
/// message. A second call for the same window changes nothing. Main
/// thread only, like the window.
pub fn watch_drag_end(hwnd: Hwnd, events: &OsSender) {
    const ID: usize = 1;
    unsafe extern "system" fn watch(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        events: usize,
    ) -> LRESULT {
        // SAFETY: `events` is the boxed sender `watch_drag_end` leaked for
        // this window. It is freed once, on WM_NCDESTROY, the window's last
        // message, after the subclass is removed.
        unsafe {
            match message {
                WM_EXITSIZEMOVE => {
                    (*(events as *const OsSender)).send(OsEvent::DragEnded(Hwnd(hwnd.0 as isize)))
                }
                // The taskbar moved, grew, or hid: the work area the icon
                // rests in changed, which no display event says.
                WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
                    (*(events as *const OsSender)).send(OsEvent::WorkAreaChanged)
                }
                WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(hwnd, Some(watch), id);
                    drop(Box::from_raw(events as *mut OsSender));
                }
                _ => {}
            }
            DefSubclassProc(hwnd, message, wparam, lparam)
        }
    }
    if !hwnd.is_ours() {
        return;
    }
    // SAFETY: the window is this process's and lives on this thread. The
    // box is freed by `watch` on WM_NCDESTROY, or here when the subclass is
    // refused.
    unsafe {
        if GetWindowSubclass(hwnd.raw(), Some(watch), ID, None).as_bool() {
            return;
        }
        let events = Box::into_raw(Box::new(events.clone()));
        if !SetWindowSubclass(hwnd.raw(), Some(watch), ID, events as usize).as_bool() {
            drop(Box::from_raw(events));
        }
    }
}

/// A kernel handle closed on drop. Handles may be used from any thread.
#[derive(Debug)]
struct Owned(isize);

impl Owned {
    fn raw(&self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this struct is the handle's only owner.
        let _ = unsafe { CloseHandle(self.raw()) };
    }
}

/// Which Flumen this process is for its data folder.
#[derive(Debug)]
pub enum Instance {
    First(FirstInstance),
    /// Another Flumen already runs on the same data folder.
    Second(RunningInstance),
}

/// Holds the folder's named event. A wake that comes before `listen` stays
/// set in the event, so it is not lost.
#[derive(Debug)]
pub struct FirstInstance {
    /// `None` when Windows refused the event. Then no second launch can
    /// reach this process, and each launch runs on its own.
    event: Option<Owned>,
}

#[derive(Debug)]
pub struct RunningInstance {
    event: Owned,
}

/// Call it before GPUI starts. One named auto-reset event per data folder
/// decides: the process that creates it is first, and a process that finds
/// it already there is second. Exactly one creator exists, so two launches
/// at once cannot both be first. Two data folders are two instances.
pub fn claim_instance(data_dir: &Path) -> Instance {
    let name = HSTRING::from(instance_name(data_dir));
    // SAFETY: the name outlives the call. GetLastError is read right after,
    // before any other call can change it.
    let (event, existed) = unsafe {
        let event = CreateEventW(None, false, false, &name);
        (event, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    match event {
        Ok(event) if existed => Instance::Second(RunningInstance {
            event: Owned(event.0 as isize),
        }),
        Ok(event) => Instance::First(FirstInstance {
            event: Some(Owned(event.0 as isize)),
        }),
        Err(error) => {
            eprintln!("flumen: no single-instance event for this data folder: {error}");
            Instance::First(FirstInstance { event: None })
        }
    }
}

impl RunningInstance {
    /// Lets the running Flumen take the foreground, then wakes it. False when
    /// the wake could not be sent.
    pub fn wake(self) -> bool {
        // SAFETY: both calls take plain values; the event is open.
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(self.event.raw()).is_ok()
        }
    }
}

impl FirstInstance {
    /// Starts a thread that sends `OsEvent::SecondLaunch` each time a second
    /// launch wakes this one. It runs for the life of the process.
    /// For a window that has no OS events, as the error window: a channel
    /// that hears each second launch, for the life of the process.
    pub fn wakes(self) -> async_channel::Receiver<()> {
        let (tx, rx) = async_channel::unbounded();
        if let Some(event) = self.event {
            let spawned = std::thread::Builder::new()
                .name("flumen-instance".into())
                .spawn(move || {
                    // SAFETY: the thread owns the open event.
                    while unsafe { WaitForSingleObject(event.raw(), INFINITE) } == WAIT_OBJECT_0 {
                        if tx.send_blocking(()).is_err() {
                            break;
                        }
                    }
                });
            // Without the thread a second launch wakes nothing, as when
            // Windows refused the event.
            drop(spawned);
        }
        rx
    }

    pub(in crate::platform) fn listen(self, events: OsSender) {
        let Some(event) = self.event else { return };
        std::thread::Builder::new()
            .name("flumen-instance".into())
            .spawn(move || {
                // SAFETY: the thread owns the open event.
                while unsafe { WaitForSingleObject(event.raw(), INFINITE) } == WAIT_OBJECT_0 {
                    events.send(OsEvent::SecondLaunch);
                }
            })
            .expect("spawning the instance thread");
    }
}

/// `Local\Flumen.` and a 64-bit FNV-1a hash of the folder's identity.
fn instance_name(data_dir: &Path) -> String {
    let hash = folder_identity(data_dir)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!(r"Local\Flumen.{hash:016x}")
}

/// The folder's full path, the same text for every spelling of it: the
/// resolved path when the folder exists, the absolute path when it does not
/// yet, without the `\\?\` prefix, with backslashes, without a trailing
/// separator, in lower case.
pub(super) fn folder_identity(data_dir: &Path) -> String {
    let full = std::fs::canonicalize(data_dir)
        .or_else(|_| std::path::absolute(data_dir))
        .unwrap_or_else(|_| PathBuf::from(data_dir));
    let text = full.to_string_lossy().replace('/', "\\");
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
    };
    text.trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn scratch_folder(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("flumen-desk-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_second_claim_on_one_folder_wakes_the_first() {
        let folder = scratch_folder("one");
        let other = scratch_folder("two");
        let Instance::First(first) = claim_instance(&folder) else {
            panic!("the first claim was not first");
        };
        let Instance::Second(running) = claim_instance(&folder) else {
            panic!("the second claim on the same folder was not second");
        };
        let Instance::First(_other) = claim_instance(&other) else {
            panic!("a claim on another folder was not first");
        };
        let (tx, rx) = async_channel::unbounded::<OsEvent>();
        first.listen(OsSender::new(tx));
        assert!(running.wake());
        let started = Instant::now();
        let event = loop {
            match rx.try_recv() {
                Ok(event) => break Some(event),
                Err(_) if started.elapsed() > Duration::from_secs(2) => break None,
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        assert_eq!(event, Some(OsEvent::SecondLaunch));
        let _ = std::fs::remove_dir(&folder);
        let _ = std::fs::remove_dir(&other);
    }

    #[test]
    fn the_instance_name_ignores_case_slashes_and_a_trailing_separator() {
        let existing = scratch_folder("name");
        let spelled = existing.to_string_lossy().to_uppercase().replace('\\', "/") + "/";
        assert_eq!(instance_name(&existing), instance_name(Path::new(&spelled)));
        let missing = existing.join("Not Yet");
        assert_eq!(
            instance_name(&missing),
            instance_name(Path::new(
                &(missing.to_string_lossy().to_lowercase() + "\\")
            ))
        );
        assert_ne!(instance_name(&existing), instance_name(&missing));
        assert!(instance_name(&existing).starts_with(r"Local\Flumen."));
        let _ = std::fs::remove_dir(&existing);
    }

    #[test]
    fn monitors_have_one_primary_and_work_areas_inside_their_bounds() {
        let monitors = monitors();
        assert!(!monitors.is_empty());
        assert_eq!(monitors.iter().filter(|monitor| monitor.primary).count(), 1);
        for monitor in &monitors {
            assert!(monitor.bounds.contains(monitor.work), "{monitor:?}");
            assert!(monitor.dpi >= 96, "{monitor:?}");
        }
    }

    #[test]
    fn a_window_on_no_monitor_comes_back_centred_and_fitting() {
        let work = PhysRect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1032,
        };
        let lost = PhysRect {
            x: -3000,
            y: 200,
            w: 1200,
            h: 1400,
        };
        assert_eq!(
            centred_in(lost, work),
            PhysRect {
                x: 360,
                y: 0,
                w: 1200,
                h: 1032
            }
        );
    }

    /// Real windows on both displays of a PC with a second display at
    /// another scale. They are topmost for a few seconds, take no foreground,
    /// and send no input. With `A4_PROOF_HWNDS` set to a file path, the test
    /// writes the window handles there and waits 4 s so a script can capture
    /// them. Run it alone:
    /// `cargo test --release -p flumen companion_windows -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn companion_windows_seat_and_move_across_two_scales() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use gpui::{
            AppContext as _, AsyncApp, Bounds, Context, IntoElement, ParentElement, Render, Styled,
            WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div,
            point, px, rgb, size,
        };
        use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_ENTERSIZEMOVE};

        struct Fill;
        impl Render for Fill {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .p(px(24.0))
                    .bg(rgb(0xf4f4f5))
                    .child(div().text_color(rgb(0x18181b)).child("A4 proof"))
            }
        }

        fn open(cx: &AsyncApp, monitor: &Monitor, at: (i32, i32)) -> WindowHandle<Fill> {
            let scale = monitor.scale();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(at.0 as f32 / scale), px(at.1 as f32 / scale)),
                    size(px(320.0), px(168.0)),
                ))),
                titlebar: None,
                focus: false,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                display_id: Some(monitor.display_id()),
                ..Default::default()
            };
            cx.open_window(options, |_, cx| cx.new(|_| Fill)).unwrap()
        }

        /// The handle, a log text, the scale, and the logical width and height.
        fn read(cx: &mut AsyncApp, window: WindowHandle<Fill>) -> (Hwnd, String, f32, f32, f32) {
            window
                .update(cx, |_, window, cx| {
                    let bounds = window.bounds();
                    let display = window.display(cx).map(|display| u64::from(display.id()));
                    (
                        Hwnd::of(window),
                        format!("gpui-bounds={bounds:?} display={display:?}"),
                        window.scale_factor(),
                        f32::from(bounds.size.width),
                        f32::from(bounds.size.height),
                    )
                })
                .unwrap()
        }

        let all = monitors();
        let primary = all.iter().find(|m| m.primary).cloned().unwrap();
        let Some(other) = all.iter().find(|m| m.dpi != primary.dpi).cloned() else {
            panic!("needs a second display at another scale: {all:?}");
        };
        let failures = Rc::new(RefCell::new(Vec::<String>::new()));
        let failed = failures.clone();
        gpui_platform::application().run(move |cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            cx.spawn(async move |cx: &mut AsyncApp| {
                let check = |ok: bool, line: String| {
                    println!("a4-proof {} {line}", if ok { "pass" } else { "FAIL" });
                    if !ok {
                        failed.borrow_mut().push(line);
                    }
                };
                let executor = cx.background_executor().clone();
                let pause = |ms| executor.timer(Duration::from_millis(ms));
                let logical = |w: f32, h: f32| (w - 320.0).abs() < 0.5 && (h - 168.0).abs() < 0.5;
                let (pw, ow) = (primary.work, other.work);
                let s = other.scale();
                let big = |x: i32, y: i32| PhysRect {
                    x,
                    y,
                    w: (320.0 * s).round() as i32,
                    h: (168.0 * s).round() as i32,
                };
                let run = |effect: Effect| {
                    let mut effects = Effects::default();
                    effects.push(effect);
                    let _ = apply(effects);
                };

                let first_at = (pw.x + 200, pw.y + 200);
                let first = open(cx, &primary, first_at);
                let (h1, ..) = read(cx, first);
                let seat = PhysRect { x: first_at.0, y: first_at.1, w: 320, h: 168 };
                run(Effect::Seat { hwnd: h1, rect: seat, kind: SeatKind::Popup });
                pause(300).await;
                let (_, gpui, scale, w, h) = read(cx, first);
                check(
                    window_rect(h1) == Some(seat) && scale == 1.0 && logical(w, h),
                    format!("step=seat-primary want={seat:?} rect={:?} scale={scale} {gpui}", window_rect(h1)),
                );
                let moved = big(ow.x + 100, ow.y + 100);
                run(Effect::Move { hwnd: h1, rect: moved });
                pause(300).await;
                let (_, gpui, scale, w, h) = read(cx, first);
                let on_other = gpui.contains(&format!("display=Some({})", u64::from(other.display_id())));
                check(
                    window_rect(h1) == Some(moved) && scale == s && logical(w, h) && on_other,
                    format!("step=move-to-other want={moved:?} rect={:?} scale={scale} {gpui}", window_rect(h1)),
                );

                let second_at = (ow.x + 100, ow.y + 400);
                let second = open(cx, &other, second_at);
                let (h2, gpui, scale, ..) = read(cx, second);
                println!("a4-proof note step=open-other before-seat rect={:?} scale={scale} {gpui}", window_rect(h2));
                let seated = big(second_at.0, second_at.1);
                run(Effect::Seat { hwnd: h2, rect: seated, kind: SeatKind::Popup });
                pause(300).await;
                let (_, gpui, scale, w, h) = read(cx, second);
                // SAFETY: only reads the window's style.
                let style = unsafe { GetWindowLongPtrW(h2.raw(), GWL_STYLE) } as u32;
                check(
                    window_rect(h2) == Some(seated) && scale == s && logical(w, h),
                    format!("step=seat-other want={seated:?} rect={:?} scale={scale} {gpui}", window_rect(h2)),
                );
                check(
                    style & WS_CAPTION.0 == 0 && style & WS_POPUP.0 != 0,
                    format!("step=popup-style style={style:#x}"),
                );

                let (tx, rx) = async_channel::unbounded::<OsEvent>();
                let sender = OsSender::new(tx);
                watch_drag_end(h2, &sender);
                watch_drag_end(h2, &sender);
                let lower = PhysRect { y: seated.y + 40, ..seated };
                run(Effect::Move { hwnd: h2, rect: lower });
                pause(200).await;
                let after_move = rx.try_recv().ok();
                // SAFETY: sends the two messages the system move loop sends,
                // with no App borrowed.
                unsafe {
                    SendMessageW(h2.raw(), WM_ENTERSIZEMOVE, None, None);
                    SendMessageW(h2.raw(), WM_EXITSIZEMOVE, None, None);
                }
                let drag_ended: Vec<OsEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
                let (_, gpui, ..) = read(cx, second);
                let followed = gpui.contains(&format!("y: {}px", lower.y as f32 / s));
                check(
                    after_move.is_none() && drag_ended == [OsEvent::DragEnded(h2)] && followed,
                    format!("step=drag-watch after-move={after_move:?} after-exit-size-move={drag_ended:?} {gpui}"),
                );

                if let Ok(path) = std::env::var("A4_PROOF_HWNDS") {
                    std::fs::write(&path, format!("{} {}", h1.0, h2.0)).unwrap();
                    pause(4000).await;
                }
                let _ = first.update(cx, |_, window, _| window.remove_window());
                let _ = second.update(cx, |_, window, _| window.remove_window());
                pause(300).await;
                check(!h1.is_ours() && !h2.is_ours(), "step=closed both windows destroyed".into());
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        assert!(failures.borrow().is_empty(), "{:?}", failures.borrow());
    }
}
