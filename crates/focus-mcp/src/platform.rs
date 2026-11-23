//! Windows-only Named Pipe client and silent tray launcher for `focus-mcp`.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::core::HSTRING;

/// Maximum IPC frame size (16 MiB, matching Focus's `PipeServer`).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// Canonical folder identity matching `focus`'s `platform::desk::folder_identity`.
pub fn folder_identity(data_dir: &Path) -> String {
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

/// Deterministic local Named Pipe path matching `focus`'s `mcp_pipe_name`.
pub fn mcp_pipe_name(data_dir: &Path) -> String {
    let hash = folder_identity(data_dir)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!(r"\\.\pipe\Focus.Mcp.{hash:016x}")
}

/// Connected client end of Focus's user-private Named Pipe.
pub struct PipeClient {
    file: File,
}

impl PipeClient {
    /// Tries to open the pipe immediately (waiting briefly if the server is
    /// busy serving another client).
    pub fn try_connect(pipe_name: &str, busy_wait_ms: u32) -> io::Result<PipeClient> {
        let name_h = HSTRING::from(pipe_name);
        // SAFETY: `name_h` is a valid NUL-terminated UTF-16 string.
        let _ = unsafe { WaitNamedPipeW(&name_h, busy_wait_ms) };
        let file = OpenOptions::new().read(true).write(true).open(pipe_name)?;
        Ok(PipeClient { file })
    }

    /// Waits up to `timeout` for Focus's pipe to appear and connect.
    pub fn wait_and_connect(pipe_name: &str, timeout: Duration) -> io::Result<PipeClient> {
        let deadline = Instant::now() + timeout;
        loop {
            match Self::try_connect(pipe_name, 100) {
                Ok(client) => return Ok(client),
                Err(err) => {
                    if Instant::now() >= deadline {
                        return Err(err);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    /// Sends one length-prefixed JSON payload and reads back the framed reply.
    pub fn round_trip(&mut self, request: &[u8]) -> io::Result<Vec<u8>> {
        if request.is_empty() || request.len() > MAX_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "IPC request exceeds frame limit",
            ));
        }
        self.file.write_all(&(request.len() as u32).to_le_bytes())?;
        self.file.write_all(request)?;
        self.file.flush()?;

        let mut len_buf = [0u8; 4];
        self.file.read_exact(&mut len_buf)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len == 0 || len > MAX_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid IPC response frame length {len}"),
            ));
        }
        let mut resp = vec![0u8; len];
        self.file.read_exact(&mut resp)?;
        Ok(resp)
    }
}

/// Spawns `focus.exe --tray --data-dir <data_dir>` detached with null stdio so
/// Focus starts silently in the system tray without popping up a window or
/// stealing focus. The bridge's own stdin, stdout, and stderr are the AI
/// app's pipes, and a child inherits every inheritable handle whatever its
/// stdio, so they are made private first: otherwise the tray Focus would
/// hold the app's pipes open after the bridge exits.
pub fn spawn_focus_in_tray(focus_exe: &Path, data_dir: &Path) -> io::Result<()> {
    keep_std_handles_private();
    Command::new(focus_exe)
        .arg("--tray")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()?;
    Ok(())
}

/// Gives the bridge a hidden window that ends the process when Windows or
/// an installer asks it to close. Restart Manager, which Windows' installers
/// use to close a program that holds its files, can only close a program
/// with a window: without one the bridge stays, and an update stops with
/// "Setup was unable to automatically close all applications". The bridge
/// keeps nothing between requests, so ending it loses nothing, and the AI
/// app starts it again when it next calls a tool.
pub fn quit_when_asked() {
    let _ = std::thread::Builder::new()
        .name("close-requests".into())
        .spawn(|| {
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
                TranslateMessage, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPED,
            };
            use windows::core::w;
            // SAFETY: the class and window live as long as this thread, which
            // runs the window's messages until the process ends.
            unsafe {
                let Ok(module) = GetModuleHandleW(None) else {
                    return;
                };
                let class = WNDCLASSW {
                    lpfnWndProc: Some(close_requests),
                    hInstance: module.into(),
                    lpszClassName: w!("FocusMcpBridge"),
                    ..Default::default()
                };
                if RegisterClassW(&class) == 0 {
                    return;
                }
                // A top-level window that is never shown, so it gets the
                // session's and Restart Manager's close messages.
                let Ok(_window) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("FocusMcpBridge"),
                    w!("Focus MCP bridge"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(module.into()),
                    None,
                ) else {
                    return;
                };
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
}

/// Agrees to end the session and ends the process when it ends, or when
/// the window is asked to close.
unsafe extern "system" fn close_requests(
    window: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION,
    };
    match message {
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION if wparam.0 != 0 => std::process::exit(0),
        WM_CLOSE => std::process::exit(0),
        // SAFETY: the arguments are the ones Windows passed in.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Stops this process's standard handles from passing to children.
fn keep_std_handles_private() {
    use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
    use windows::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: both calls only read or flag this process's own handles; a
        // missing or invalid handle is skipped.
        unsafe {
            if let Ok(handle) = GetStdHandle(which)
                && !handle.is_invalid()
            {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_name_normalizes_case_slashes_and_trailing_separator() {
        let a = mcp_pipe_name(Path::new(r"C:\Temp\Focus-Test-A\"));
        let b = mcp_pipe_name(Path::new(r"c:/temp/focus-test-a"));
        assert_eq!(a, b);
        assert!(a.starts_with(r"\\.\pipe\Focus.Mcp."));
    }
}
