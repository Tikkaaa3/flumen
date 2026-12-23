//! What a click on a notification reaches, on a Windows older than 11.
//!
//! There Windows keeps a desktop app's notification in Action Center only
//! when its app id names a COM class (`CustomActivator`) to call when it is
//! clicked, since that may be days later with the app closed. The class has
//! to be there: with an id nothing answers to, a click fails.
//!
//! The class is served by a process of its own. COM starts
//! `flumen.exe --notification-click`, which takes the one call, starts
//! Flumen as its shortcut does, and ends. That opens a closed Flumen and
//! brings an open one forward, so the running app needs no COM server.
//!
//! On Windows 11 none of this is registered.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject,
    CoRevokeClassObject, IClassFactory, IClassFactory_Impl, REGCLS_SINGLEUSE,
};
use windows::Win32::UI::Notifications::{
    INotificationActivationCallback, INotificationActivationCallback_Impl,
    NOTIFICATION_USER_INPUT_DATA,
};
use windows::core::{BOOL, GUID, IUnknown, Interface, PCWSTR, Ref, implement};

/// The argument COM starts `flumen.exe` with to take a click. It adds its
/// own `-Embedding` after it.
pub const CLICK_ARG: &str = "--notification-click";

/// The class a click calls. `installer/flumen.iss` names it too, to remove
/// its key on uninstall.
pub const CLICK_CLASS: GUID = GUID::from_u128(0x7e0b9f5c_3c1a_4d0e_9a56_52d1f8c4b7a3);

/// How long the process waits for the call COM started it for.
const CALL_WAIT: Duration = Duration::from_secs(30);
/// And then for Windows to let go of it, so its answer has gone out.
const RELEASE_WAIT: Duration = Duration::from_secs(5);

/// Whether this run may register the class, as `main` decides it.
static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets this run register the class: only the installer's build on the
/// person's own data folder, not under a replay, so a click never opens a
/// build of work in progress.
pub fn allow(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Relaxed);
}

/// Whether this run registers the class on Windows `build`.
pub(super) fn registers(build: u32) -> bool {
    super::version::wants_activator(build) && ALLOWED.load(Ordering::Relaxed)
}

/// `class` as the registry writes it, in braces.
pub(super) fn braced(class: &GUID) -> String {
    format!("{{{class:?}}}")
}

fn class_key(class: &GUID) -> String {
    format!(r"Software\Classes\CLSID\{}", braced(class))
}

/// The command line COM starts for a click: `exe`, quoted, and the argument.
pub(super) fn command_for(exe: &Path) -> String {
    format!("\"{}\" {CLICK_ARG}", exe.display())
}

/// Has COM start `command` for `class`, for the current user.
pub(super) fn register_class(class: &GUID, command: &str) -> windows::core::Result<()> {
    windows_registry::CURRENT_USER
        .create(format!(r"{}\LocalServer32", class_key(class)))?
        .set_string("", command)
}

enum Said {
    Clicked,
    Released,
}

type OnClick = Arc<dyn Fn() + Send + Sync>;

#[implement(INotificationActivationCallback)]
struct Click {
    on_click: OnClick,
    said: mpsc::Sender<Said>,
}

impl INotificationActivationCallback_Impl for Click_Impl {
    fn Activate(
        &self,
        _app_id: &PCWSTR,
        _args: &PCWSTR,
        _data: *const NOTIFICATION_USER_INPUT_DATA,
        _count: u32,
    ) -> windows::core::Result<()> {
        (self.on_click)();
        let _ = self.said.send(Said::Clicked);
        Ok(())
    }
}

impl Drop for Click {
    fn drop(&mut self) {
        let _ = self.said.send(Said::Released);
    }
}

#[implement(IClassFactory)]
struct Factory {
    on_click: OnClick,
    said: mpsc::Sender<Said>,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        if iid.is_null() || object.is_null() {
            return Err(E_POINTER.into());
        }
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let click: IUnknown = Click {
            on_click: self.on_click.clone(),
            said: self.said.clone(),
        }
        .into();
        // SAFETY: COM passes an interface id to read and a place for the
        // pointer, both checked above.
        unsafe { click.query(iid, object) }.ok()
    }

    fn LockServer(&self, _lock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Answers one click on `class` with `on_click`, and returns once Windows is
/// done with it, or when no click comes. Whether one came.
fn serve_one(class: &GUID, on_click: OnClick) -> windows::core::Result<bool> {
    let (said, hears) = mpsc::channel();
    let factory: IClassFactory = Factory { on_click, said }.into();
    // SAFETY: this process does nothing else with COM. The class id is read
    // during the call, and COM keeps its own reference to the factory. Calls
    // arrive on COM's threads, which the factory and what it makes allow.
    let registered = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        CoRegisterClassObject(class, &factory, CLSCTX_LOCAL_SERVER, REGCLS_SINGLEUSE)?
    };
    let clicked = matches!(hears.recv_timeout(CALL_WAIT), Ok(Said::Clicked));
    if clicked {
        let _ = hears.recv_timeout(RELEASE_WAIT);
    }
    // SAFETY: the registration made above, given back once.
    let _ = unsafe { CoRevokeClassObject(registered) };
    Ok(clicked)
}

/// Starts Flumen as its shortcut does: a closed one opens, and an open one
/// comes forward (`desk::claim_instance`).
fn open_flumen() {
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    let started = std::env::current_exe().and_then(|exe| {
        // SAFETY: the call takes a plain value. Windows let this process take
        // the foreground for the click, and this passes that on.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let mut flumen = std::process::Command::new(&exe);
        if let Some(folder) = exe.parent() {
            flumen.current_dir(folder);
        }
        flumen.spawn()
    });
    if let Err(error) = started {
        eprintln!("flumen: a click on a notification could not open Flumen: {error}");
    }
}

/// The whole run of `flumen.exe --notification-click`, and its exit code.
pub fn serve_toast_click() -> i32 {
    match serve_one(&CLICK_CLASS, Arc::new(open_flumen)) {
        Ok(_) => 0,
        Err(error) => {
            eprintln!("flumen: a click on a notification could not be answered: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoUninitialize};

    /// The class of these tests, never the app's own.
    const TEST_CLASS: GUID = GUID::from_u128(0x1d7a4c02_8b6e_4f39_b1c5_0e93a7d2f618);

    /// Takes the test's key away again, also when the test fails.
    struct Registered;
    impl Drop for Registered {
        fn drop(&mut self) {
            let _ = windows_registry::CURRENT_USER.remove_tree(class_key(&TEST_CLASS));
        }
    }

    #[test]
    fn only_an_installed_run_before_windows_11_registers_the_class() {
        assert!(!registers(19_045), "not before main allows it");
        assert!(!registers(26_100));
        assert_eq!(
            command_for(Path::new(r"C:\Some folder\flumen.exe")),
            r#""C:\Some folder\flumen.exe" --notification-click"#
        );
    }

    /// The installer removes the key of the class the app registers.
    #[test]
    fn the_installer_names_the_same_class() {
        let script = include_str!("../../../../../installer/flumen.iss");
        assert!(script.contains(&format!(
            "#define ToastClass \"{{{}\"",
            braced(&CLICK_CLASS)
        )));
    }

    /// The process COM starts in the test below: this test program again.
    /// Its last arguments are the file to write and COM's `-Embedding`.
    #[test]
    #[ignore = "started by COM, for the test below"]
    fn click_server() {
        let args: Vec<String> = std::env::args().collect();
        let Some(at) = args.iter().position(|arg| arg == "-Embedding") else {
            return;
        };
        let file = args[at - 1].clone();
        let clicked = serve_one(
            &TEST_CLASS,
            Arc::new(move || std::fs::write(&file, "clicked").unwrap()),
        );
        assert!(clicked.unwrap());
    }

    /// What Windows does for a click, without a notification: it asks COM
    /// for the class and calls it. Nothing is running, so COM starts the
    /// registered program, twice, one process for each click.
    #[test]
    fn a_click_starts_the_registered_program_which_answers_it() {
        let file =
            std::env::temp_dir().join(format!("flumen-toast-click-{}.txt", std::process::id()));
        let exe = std::env::current_exe().unwrap();
        // The file is a second name to run, which no test has.
        let command = format!(
            "\"{}\" --exact platform::windows::toast_click::tests::click_server --ignored -- \"{}\"",
            exe.display(),
            file.display()
        );
        let _registered = Registered;
        register_class(&TEST_CLASS, &command).unwrap();
        for _ in 0..2 {
            let _ = std::fs::remove_file(&file);
            // SAFETY: plain COM calls on this thread, given back below.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
                let callback: INotificationActivationCallback =
                    CoCreateInstance(&TEST_CLASS, None, CLSCTX_LOCAL_SERVER).unwrap();
                callback
                    .Activate(windows::core::w!("Flumen.Test"), windows::core::w!(""), &[])
                    .unwrap();
                drop(callback);
                CoUninitialize();
            }
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "clicked");
        }
        let _ = std::fs::remove_file(&file);
    }
}
