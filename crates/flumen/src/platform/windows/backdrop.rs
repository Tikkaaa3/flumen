//! Windows 11 Acrylic behind a companion window, cut to the window's shape.
//!
//! DWM's own Acrylic ignores a window region on GPUI's composited windows,
//! so it would blur the whole rectangle. Instead the window gets a second
//! composition target, under GPUI's own, holding the blurred desktop that
//! Windows gives an app for Acrylic, clipped to each round rectangle of
//! the window's outline, with smooth edges. GPUI then draws the tint, the
//! edge, and the content on top.
//!
//! Before Windows 11 there is no blurred desktop to hold, so nothing here
//! does anything and the tint is thicker (`float::Glass`).
//!
//! Nothing here sends the window a message.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{Compositor, ContainerVisual};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::core::{BOOL, Interface};
use windows_numerics::{Vector2, Vector3};

use super::desk::Hwnd;
use super::shared::Outline;
use super::version::{blurs_behind, windows_build};

struct Composition {
    /// Kept as long as the compositor, which needs a queue on its thread.
    _queue: DispatcherQueueController,
    compositor: Compositor,
}

struct Backdrop {
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    shape: Outline,
}

// Both live until the process ends and are never dropped: releasing the
// compositor or its dispatcher queue in a thread-local destructor, as the
// process exits, raises an exception that turns a clean exit into a crash
// code. Windows takes them back with the process.
thread_local! {
    /// Made on first use, on the UI thread. `Some(None)` once it failed,
    /// so it is not tried again.
    static COMPOSITION: &'static RefCell<Option<Option<Composition>>> =
        Box::leak(Box::new(RefCell::new(None)));
    static BACKDROPS: &'static RefCell<HashMap<Hwnd, Backdrop>> =
        Box::leak(Box::new(RefCell::new(HashMap::new())));
}

fn composition() -> windows::core::Result<Composition> {
    let options = DispatcherQueueOptions {
        dwSize: size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    };
    // SAFETY: the options are a plain struct with its size set; the
    // controller returned is kept beside the compositor.
    let queue = unsafe { CreateDispatcherQueueController(options)? };
    Ok(Composition {
        _queue: queue,
        compositor: Compositor::new()?,
    })
}

/// The compositor, made on first use. The cell is borrowed only to clone
/// it out, never while `f` runs, so a render that asks again from inside
/// cannot find it borrowed; one that does anyway sees no Acrylic.
fn with_compositor<T>(f: impl FnOnce(&Compositor) -> Option<T>) -> Option<T> {
    let compositor = COMPOSITION.with(|cell| {
        let mut cell = cell.try_borrow_mut().ok()?;
        let made = cell.get_or_insert_with(|| {
            composition()
                .inspect_err(|error| eprintln!("flumen: no Acrylic for the companion: {error}"))
                .ok()
        });
        made.as_ref().map(|made| made.compositor.clone())
    })?;
    f(&compositor)
}

fn backdrop(hwnd: Hwnd, compositor: &Compositor) -> windows::core::Result<Backdrop> {
    let on = BOOL(1);
    // SAFETY: the window is this process's, and the attribute reads one
    // BOOL from the pointer it is given.
    unsafe {
        DwmSetWindowAttribute(
            hwnd.raw(),
            DWMWA_USE_HOSTBACKDROPBRUSH,
            std::ptr::from_ref(&on).cast(),
            size_of::<BOOL>() as u32,
        )?;
    }
    let interop: ICompositorDesktopInterop = compositor.cast()?;
    // SAFETY: the window is this process's and lives on this thread. Not
    // topmost, so GPUI's own target draws over it.
    let target = unsafe { interop.CreateDesktopWindowTarget(hwnd.raw(), false)? };
    let root = compositor.CreateContainerVisual()?;
    target.SetRoot(&root)?;
    Ok(Backdrop {
        _target: target,
        root,
        shape: Outline::default(),
    })
}

fn draw(
    backdrop: &mut Backdrop,
    outline: &Outline,
    compositor: &Compositor,
) -> windows::core::Result<()> {
    if backdrop.shape == *outline {
        return Ok(());
    }
    backdrop.shape = *outline;
    let children = backdrop.root.Children()?;
    children.RemoveAll()?;
    for part in outline.parts() {
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
        let size = Vector2 {
            X: part.w as f32,
            Y: part.h as f32,
        };
        visual.SetOffset(Vector3 {
            X: part.x as f32,
            Y: part.y as f32,
            Z: 0.,
        })?;
        visual.SetSize(size)?;
        let geometry = compositor.CreateRoundedRectangleGeometry()?;
        geometry.SetSize(size)?;
        geometry.SetCornerRadius(Vector2 {
            X: part.radius as f32,
            Y: part.radius as f32,
        })?;
        visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;
        children.InsertAtTop(&visual)?;
    }
    Ok(())
}

/// Puts the blurred desktop behind `hwnd`, cut to `outline`, in physical
/// pixels from the window's corner. Forgets the backdrops of windows that
/// are gone. A failure leaves the window with the tint alone, and so does a
/// Windows that blurs nothing.
pub fn shape(hwnd: Hwnd, outline: &Outline) {
    if !blurs_behind(windows_build()) {
        return;
    }
    let _ = with_compositor(|compositor| {
        BACKDROPS.with(|backdrops| {
            let mut backdrops = backdrops.try_borrow_mut().ok()?;
            backdrops.retain(|hwnd, _| hwnd.is_ours());
            let backdrop = match backdrops.entry(hwnd) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    match backdrop(hwnd, compositor) {
                        Ok(made) => entry.insert(made),
                        Err(error) => {
                            eprintln!("flumen: no Acrylic behind a companion window: {error}");
                            return None;
                        }
                    }
                }
            };
            draw(backdrop, outline, compositor)
                .inspect_err(|error| {
                    eprintln!("flumen: the Acrylic did not take its shape: {error}")
                })
                .ok()
        })
    });
}

/// Whether the companion's windows have Acrylic behind them, so the tint
/// over it can be thinner. A compositor alone is not enough: Windows 10 has
/// one and blurs nothing.
pub fn acrylic() -> bool {
    acrylic_on(windows_build())
}

fn acrylic_on(build: u32) -> bool {
    blurs_behind(build) && with_compositor(|_| Some(())).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A render that asks whether there is Acrylic while the compositor is
    /// in use finds the cell free, rather than panicking on a borrow.
    #[test]
    fn asking_for_acrylic_from_inside_a_compositor_call_does_not_panic() {
        let inner = with_compositor(|_| Some(acrylic_on(22_000)));
        if let Some(inner) = inner {
            assert!(inner, "the compositor was made, so Acrylic is there");
        }
        assert_eq!(acrylic_on(22_000), inner.is_some());
    }

    /// The compositor is made on Windows 10 too, but blurs nothing there.
    #[test]
    fn there_is_no_acrylic_before_windows_11() {
        assert!(!acrylic_on(19_045));
    }
}
