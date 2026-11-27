//! User-private local Windows Named Pipe server for the Local AI (MCP) bridge.
//!
//! Security properties:
//! - No network sockets, no TCP/UDP ports.
//! - `PIPE_REJECT_REMOTE_CLIENTS` blocks SMB / remote clients at the kernel level.
//! - Protected DACL (`D:P(A;;GA;;;{current_user_sid})`) grants access ONLY to the
//!   current Windows user SID; no other local user or anonymous session can open
//!   the pipe.
//! - Framed with a 4-byte little-endian length prefix capped at `MAX_FRAME_BYTES`.
//! - Overlapped I/O with a stop event guarantees immediate shutdown and zero
//!   background threads when MCP is disabled in Settings.

use std::ffi::c_void;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NO_DATA,
    ERROR_PIPE_CONNECTED, GetLastError, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, ResetEvent, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::desk::folder_identity;

/// Maximum single IPC frame size (16 MiB — plenty for a full canvas PNG).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Deterministic user-local Named Pipe path for `data_dir`:
/// `\\.\pipe\Flumen.Mcp.<16-hex-fnv1a>`.
pub fn mcp_pipe_name(data_dir: &Path) -> String {
    let hash = folder_identity(data_dir)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!(r"\\.\pipe\Flumen.Mcp.{hash:016x}")
}

/// An owned Win32 HANDLE closed on drop.
struct OwnedHandle(isize);

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.0 != 0 && self.raw() != INVALID_HANDLE_VALUE {
            // SAFETY: this wrapper is the handle's sole owner.
            let _ = unsafe { CloseHandle(self.raw()) };
        }
    }
}

/// Running user-private Named Pipe server. Dropping or calling `stop()` signals
/// the listener thread to exit immediately and joins it.
pub struct PipeServer {
    #[cfg(test)]
    pipe_name: String,
    stop_event: Arc<OwnedHandle>,
    alive: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PipeServer {
    /// Starts listening on the user-private pipe for `data_dir`. Every incoming
    /// framed request calls `handler(req_bytes)` synchronously on the pipe
    /// thread and writes back its framed response.
    pub fn start(
        data_dir: &Path,
        handler: impl Fn(Vec<u8>) -> Vec<u8> + Send + 'static,
    ) -> Result<PipeServer, String> {
        let pipe_name = mcp_pipe_name(data_dir);
        let sddl = current_user_pipe_sddl()?;
        // SAFETY: creating an unnamed manual-reset event in non-signaled state.
        let stop_raw = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_err(|e| format!("CreateEventW(stop) failed: {e}"))?;
        let stop_event = Arc::new(OwnedHandle(stop_raw.0 as isize));

        // Create the exclusive first pipe instance on the caller thread so
        // squatting or startup errors surface immediately.
        let pipe = create_pipe_instance(&pipe_name, &sddl)?;
        let alive = Arc::new(AtomicBool::new(true));
        let thread_stop = stop_event.clone();
        let thread_alive = alive.clone();

        let thread = std::thread::Builder::new()
            .name("flumen-mcp-pipe".into())
            .spawn(move || {
                serve_loop(pipe, thread_stop, handler);
                thread_alive.store(false, Ordering::Release);
            })
            .map_err(|e| format!("failed to spawn pipe thread: {e}"))?;

        Ok(PipeServer {
            #[cfg(test)]
            pipe_name,
            stop_event,
            alive,
            thread: Some(thread),
        })
    }

    #[cfg(test)]
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// True while the background pipe listener thread is still alive.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        // SAFETY: stop_event is a valid manual-reset event handle.
        let _ = unsafe { SetEvent(self.stop_event.raw()) };
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Builds a protected SDDL string granting GENERIC_ALL strictly to the current
/// process user's SID and nobody else.
fn current_user_pipe_sddl() -> Result<String, String> {
    let mut token = HANDLE::default();
    // SAFETY: OpenProcessToken queries the current process pseudo-handle.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|e| format!("OpenProcessToken failed: {e}"))?;
    let _token_guard = OwnedHandle(token.0 as isize);

    let mut needed: u32 = 0;
    // SAFETY: querying required buffer size for TokenUser.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return Err("GetTokenInformation returned size 0".into());
    }
    let mut buf = vec![0u8; needed as usize];
    // SAFETY: `buf` has exact size `needed` allocated for `TOKEN_USER`.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .map_err(|e| format!("GetTokenInformation(TokenUser) failed: {e}"))?;

    // SAFETY: `buf` holds a valid `TOKEN_USER` populated by Windows.
    let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    let mut sid_pwstr = PWSTR::null();
    // SAFETY: `user.User.Sid` is valid for the lifetime of `buf`.
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_pwstr) }
        .map_err(|e| format!("ConvertSidToStringSidW failed: {e}"))?;
    // SAFETY: `sid_pwstr` is a NUL-terminated UTF-16 string allocated by Windows.
    let sid_str = unsafe { sid_pwstr.to_string() }
        .map_err(|e| format!("invalid UTF-16 SID: {e}"))?;
    // SAFETY: Windows requires freeing ConvertSidToStringSidW output via LocalFree.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sid_pwstr.0.cast())));
    }
    Ok(format!("D:P(A;;GA;;;{sid_str})"))
}

fn create_pipe_instance(pipe_name: &str, sddl: &str) -> Result<OwnedHandle, String> {
    let sddl_h = HSTRING::from(sddl);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: converts SDDL string to a security descriptor allocated by Windows.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl_h,
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .map_err(|e| format!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {e}"))?;

    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let name_h = HSTRING::from(pipe_name);
    // SAFETY: `sa` points to valid `sd` for the duration of `CreateNamedPipeW`.
    // `FILE_FLAG_FIRST_PIPE_INSTANCE` rejects pipe squatting and guarantees our
    // protected current-user DACL is enforced on the pipe object.
    let pipe = unsafe {
        CreateNamedPipeW(
            &name_h,
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            Some(&sa),
        )
    };
    // SAFETY: free the security descriptor allocated by Windows.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    if pipe == INVALID_HANDLE_VALUE {
        // SAFETY: read immediately after CreateNamedPipeW failure.
        let err = unsafe { GetLastError() };
        return Err(format!("CreateNamedPipeW({pipe_name}) failed: {err:?}"));
    }
    Ok(OwnedHandle(pipe.0 as isize))
}

fn is_stopped(stop_event: &OwnedHandle) -> bool {
    // SAFETY: non-blocking poll of our valid event handle.
    unsafe { WaitForSingleObject(stop_event.raw(), 0) == WAIT_OBJECT_0 }
}

fn serve_loop(
    pipe: OwnedHandle,
    stop_event: Arc<OwnedHandle>,
    handler: impl Fn(Vec<u8>) -> Vec<u8>,
) {
    // SAFETY: manual-reset overlapped I/O event.
    let Ok(io_raw) = (unsafe { CreateEventW(None, true, false, PCWSTR::null()) }) else {
        return;
    };
    let io_event = OwnedHandle(io_raw.0 as isize);

    // Reuse the single pipe handle across `DisconnectNamedPipe` so the named
    // pipe never briefly disappears between clients (no squat window and no
    // spurious ERROR_FILE_NOT_FOUND for concurrent MCP clients).
    while !is_stopped(&stop_event) {
        match wait_for_client(&pipe, &io_event, &stop_event) {
            ConnectResult::Connected => {}
            ConnectResult::Stopped => break,
            ConnectResult::TransientError => {
                // Interruptible brief pause before retrying accept.
                if unsafe { WaitForSingleObject(stop_event.raw(), 20) } == WAIT_OBJECT_0 {
                    break;
                }
                continue;
            }
        }

        // Serve framed requests on this connection until the client disconnects
        // or shutdown is requested.
        loop {
            match read_frame(&pipe, &io_event, &stop_event) {
                Ok(Some(req)) => {
                    let resp = handler(req);
                    if is_stopped(&stop_event) {
                        let _ = unsafe { DisconnectNamedPipe(pipe.raw()) };
                        return;
                    }
                    if !write_frame(&pipe, &resp, &io_event, &stop_event) {
                        break;
                    }
                }
                Ok(None) => break,
                Err(()) => {
                    let _ = unsafe { DisconnectNamedPipe(pipe.raw()) };
                    return;
                }
            }
        }

        // SAFETY: disconnect client and keep `pipe` open for the next client.
        let _ = unsafe { DisconnectNamedPipe(pipe.raw()) };
    }
}

enum ConnectResult {
    Connected,
    Stopped,
    TransientError,
}

/// Waits for a client to connect, returning `Stopped` if `stop_event` was signaled.
fn wait_for_client(
    pipe: &OwnedHandle,
    io_event: &OwnedHandle,
    stop_event: &OwnedHandle,
) -> ConnectResult {
    // SAFETY: resetting our private manual-reset overlapped event.
    let _ = unsafe { ResetEvent(io_event.raw()) };
    let mut ov = OVERLAPPED {
        hEvent: io_event.raw(),
        ..Default::default()
    };
    // SAFETY: `ov` lives through completion or `CancelIoEx`.
    let res = unsafe { ConnectNamedPipe(pipe.raw(), Some(&mut ov)) };
    match res {
        Ok(()) => ConnectResult::Connected,
        Err(_) => {
            // SAFETY: immediately inspect last error.
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED {
                return ConnectResult::Connected;
            }
            if err != ERROR_IO_PENDING {
                return ConnectResult::TransientError;
            }
            let handles = [io_event.raw(), stop_event.raw()];
            // SAFETY: both handles are valid events.
            let waited = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            if waited == WAIT_OBJECT_0 {
                let mut transferred = 0u32;
                // SAFETY: `ov` completed because `io_event` fired.
                if unsafe { GetOverlappedResult(pipe.raw(), &ov, &mut transferred, false) }.is_ok() {
                    ConnectResult::Connected
                } else {
                    ConnectResult::TransientError
                }
            } else {
                // Stop requested: cancel pending ConnectNamedPipe before `ov` drops!
                // SAFETY: `pipe` and `ov` are still alive while we wait for cancel.
                unsafe {
                    let _ = CancelIoEx(pipe.raw(), Some(&ov));
                    let mut transferred = 0u32;
                    let _ = GetOverlappedResult(pipe.raw(), &ov, &mut transferred, true);
                }
                ConnectResult::Stopped
            }
        }
    }
}

/// Reads exact `buf.len()` bytes with overlapped I/O, aborting cleanly on `stop_event`.
/// Returns `Ok(true)` on success, `Ok(false)` on clean disconnect/EOF, `Err(())` on shutdown.
fn read_exact_ov(
    pipe: &OwnedHandle,
    buf: &mut [u8],
    io_event: &OwnedHandle,
    stop_event: &OwnedHandle,
) -> Result<bool, ()> {
    let mut done = 0usize;
    while done < buf.len() {
        // SAFETY: reset overlapped event before starting I/O.
        let _ = unsafe { ResetEvent(io_event.raw()) };
        let mut ov = OVERLAPPED {
            hEvent: io_event.raw(),
            ..Default::default()
        };
        let slice = &mut buf[done..];
        let mut n = 0u32;
        // SAFETY: `slice` and `ov` stay valid until overlapped I/O finishes or cancels.
        let res = unsafe { ReadFile(pipe.raw(), Some(slice), Some(&mut n), Some(&mut ov)) };
        let read_bytes = match res {
            Ok(()) => n as usize,
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_BROKEN_PIPE || err == ERROR_NO_DATA {
                    return Ok(false);
                }
                if err == ERROR_MORE_DATA {
                    n as usize
                } else if err == ERROR_IO_PENDING {
                    let handles = [io_event.raw(), stop_event.raw()];
                    let waited = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                    if waited != WAIT_OBJECT_0 {
                        unsafe {
                            let _ = CancelIoEx(pipe.raw(), Some(&ov));
                            let mut transferred = 0u32;
                            let _ = GetOverlappedResult(pipe.raw(), &ov, &mut transferred, true);
                        }
                        return Err(());
                    }
                    let mut transferred = 0u32;
                    match unsafe { GetOverlappedResult(pipe.raw(), &ov, &mut transferred, false) } {
                        Ok(()) => transferred as usize,
                        Err(_) => {
                            let gerr = unsafe { GetLastError() };
                            if gerr == ERROR_MORE_DATA {
                                transferred as usize
                            } else {
                                return Ok(false);
                            }
                        }
                    }
                } else {
                    return Ok(false);
                }
            }
        };
        if read_bytes == 0 {
            return Ok(false);
        }
        done += read_bytes;
    }
    Ok(true)
}

fn write_all_ov(
    pipe: &OwnedHandle,
    buf: &[u8],
    io_event: &OwnedHandle,
    stop_event: &OwnedHandle,
) -> bool {
    let mut done = 0usize;
    while done < buf.len() {
        let _ = unsafe { ResetEvent(io_event.raw()) };
        let mut ov = OVERLAPPED {
            hEvent: io_event.raw(),
            ..Default::default()
        };
        let slice = &buf[done..];
        let mut n = 0u32;
        // SAFETY: `slice` and `ov` stay valid until overlapped I/O finishes or cancels.
        let res = unsafe { WriteFile(pipe.raw(), Some(slice), Some(&mut n), Some(&mut ov)) };
        let written = match res {
            Ok(()) => n as usize,
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return false;
                }
                let handles = [io_event.raw(), stop_event.raw()];
                let waited = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if waited != WAIT_OBJECT_0 {
                    unsafe {
                        let _ = CancelIoEx(pipe.raw(), Some(&ov));
                        let mut transferred = 0u32;
                        let _ = GetOverlappedResult(pipe.raw(), &ov, &mut transferred, true);
                    }
                    return false;
                }
                let mut transferred = 0u32;
                match unsafe { GetOverlappedResult(pipe.raw(), &ov, &mut transferred, false) } {
                    Ok(()) => transferred as usize,
                    Err(_) => return false,
                }
            }
        };
        if written == 0 {
            return false;
        }
        done += written;
    }
    true
}

fn read_frame(
    pipe: &OwnedHandle,
    io_event: &OwnedHandle,
    stop_event: &OwnedHandle,
) -> Result<Option<Vec<u8>>, ()> {
    let mut len_buf = [0u8; 4];
    if !read_exact_ov(pipe, &mut len_buf, io_event, stop_event)? {
        return Ok(None);
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Ok(None);
    }
    let mut payload = vec![0u8; len];
    if !read_exact_ov(pipe, &mut payload, io_event, stop_event)? {
        return Ok(None);
    }
    Ok(Some(payload))
}

fn write_frame(
    pipe: &OwnedHandle,
    payload: &[u8],
    io_event: &OwnedHandle,
    stop_event: &OwnedHandle,
) -> bool {
    if payload.len() > MAX_FRAME_BYTES {
        return false;
    }
    let header = (payload.len() as u32).to_le_bytes();
    write_all_ov(pipe, &header, io_event, stop_event)
        && write_all_ov(pipe, payload, io_event, stop_event)
}

#[cfg(test)]
mod tests {
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use std::path::PathBuf;

    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "flumen-pipe-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn user_private_named_pipe_round_trips_frames_and_stops_cleanly() {
        let dir = scratch_dir("echo");
        let server = PipeServer::start(&dir, |mut req| {
            req.extend_from_slice(b":ok");
            req
        })
        .expect("pipe server starts");

        let mut client = OpenOptions::new()
            .read(true)
            .write(true)
            .open(server.pipe_name())
            .expect("current user can connect to private pipe");

        for msg in [b"hello".as_slice(), b"second-request".as_slice()] {
            client
                .write_all(&(msg.len() as u32).to_le_bytes())
                .unwrap();
            client.write_all(msg).unwrap();
            client.flush().unwrap();

            let mut len_buf = [0u8; 4];
            client.read_exact(&mut len_buf).unwrap();
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut reply = vec![0u8; len];
            client.read_exact(&mut reply).unwrap();
            let mut expected = msg.to_vec();
            expected.extend_from_slice(b":ok");
            assert_eq!(reply, expected);
        }

        drop(client);
        server.stop();
        let _ = std::fs::remove_dir(&dir);
    }
}
