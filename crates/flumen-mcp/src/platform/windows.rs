//! Windows-only Named Pipe client and silent tray launcher for `flumen-mcp`.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::core::HSTRING;

use crate::detect::parent_chain;

/// Maximum IPC frame size (16 MiB, matching Flumen's `PipeServer`).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Canonical folder identity matching `flumen`'s `platform::windows::desk::folder_identity`.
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

/// Deterministic local Named Pipe path matching `flumen`'s `mcp_pipe_name`.
pub fn mcp_pipe_name(data_dir: &Path) -> String {
    let hash = folder_identity(data_dir)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!(r"\\.\pipe\Flumen.Mcp.{hash:016x}")
}

/// `SECURITY_IDENTIFICATION` (`SecurityIdentification << 16`); std adds
/// `SECURITY_SQOS_PRESENT` itself.
const SECURITY_IDENTIFICATION: u32 = 1 << 16;

/// The Windows account a process runs as: its token's `TOKEN_USER`, in a
/// buffer that holds the SID it points to.
struct Account(Vec<u64>);

impl Account {
    fn sid(&self) -> windows::Win32::Security::PSID {
        // SAFETY: only `token_user` and the tests make one, from a buffer
        // aligned for a `TOKEN_USER` that Windows filled.
        unsafe {
            &*self
                .0
                .as_ptr()
                .cast::<windows::Win32::Security::TOKEN_USER>()
        }
        .User
        .Sid
    }

    /// Whether both are the same account.
    fn is(&self, other: &Account) -> bool {
        // SAFETY: each SID lives in its own buffer, alive here.
        unsafe { windows::Win32::Security::EqualSid(self.sid(), other.sid()) }.is_ok()
    }
}

/// The account `process` runs as, or `None` when Windows won't say.
fn token_user(process: windows::Win32::Foundation::HANDLE) -> Option<Account> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TokenUser};
    use windows::Win32::System::Threading::OpenProcessToken;
    let mut token = HANDLE::default();
    // SAFETY: `process` is a live process handle; `token` receives a new one.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
    let mut needed = 0u32;
    // SAFETY: asks only for the size the buffer needs.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buf` holds `needed` bytes, the size Windows asked for.
    let filled = (needed > 0)
        .then(|| unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        })
        .is_some_and(|result| result.is_ok());
    // SAFETY: `token` was opened above and is closed once.
    unsafe {
        let _ = CloseHandle(token);
    }
    filled.then_some(Account(buf))
}

/// Whether the process serving `pipe` runs as the same Windows user as this
/// one. Anything it can't tell counts as no.
fn server_is_current_user(pipe: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut pid = 0u32;
    // SAFETY: `pipe` is an open pipe handle for the duration of the call.
    if unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }.is_err() {
        return false;
    }
    // SAFETY: opens the server process for querying only.
    let Ok(server) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let theirs = token_user(server);
    // SAFETY: `server` was opened above and is closed once.
    unsafe {
        let _ = CloseHandle(server);
    }
    // SAFETY: the pseudo-handle of this process needs no closing.
    let ours = token_user(unsafe { GetCurrentProcess() });
    matches!((theirs, ours), (Some(theirs), Some(ours)) if theirs.is(&ours))
}

/// Connected client end of Flumen's user-private Named Pipe.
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
        // Identification level: whoever holds the pipe's name may learn who
        // calls, but can't act as the caller.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(pipe_name)?;
        // On a shared PC another account could create the name first; it
        // gets no call and no note text.
        if !server_is_current_user(&file) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the pipe's server isn't running as this Windows user, so nothing was sent",
            ));
        }
        Ok(PipeClient { file })
    }

    /// Waits up to `timeout` for Flumen's pipe to appear and connect.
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

/// How long a call waits for Flumen's answer before it says Flumen seems
/// stuck: long, as laying out a big diagram or drawing a picture takes
/// seconds, never minutes.
pub const ANSWER_WAIT: Duration = Duration::from_secs(300);

impl PipeClient {
    /// `round_trip`, giving up after `timeout` with `ErrorKind::TimedOut`
    /// when Flumen took the request and never answers. The read is
    /// cancelled, so nothing is left waiting on the pipe.
    pub fn round_trip_within(self, request: Vec<u8>, timeout: Duration) -> io::Result<Vec<u8>> {
        use std::os::windows::io::AsRawHandle;
        use std::sync::mpsc::{RecvTimeoutError, channel};
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::IO::CancelSynchronousIo;
        let (tx, rx) = channel();
        let worker = std::thread::spawn(move || {
            let mut client = self;
            let _ = tx.send(client.round_trip(&request));
        });
        match rx.recv_timeout(timeout) {
            Ok(reply) => {
                let _ = worker.join();
                reply
            }
            Err(RecvTimeoutError::Timeout) => {
                // SAFETY: the thread handle is valid while `worker` lives,
                // and cancelling a read it has pending only ends that read.
                unsafe {
                    let _ = CancelSynchronousIo(HANDLE(worker.as_raw_handle()));
                }
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "Flumen took the call and didn't answer within {} seconds",
                        timeout.as_secs()
                    ),
                ))
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(io::Error::other("the pipe to Flumen closed mid-call"))
            }
        }
    }
}

/// Spawns `flumen.exe --tray --data-dir <data_dir>` detached, so Flumen
/// starts silently in the system tray without popping up a window or
/// stealing focus.
pub fn spawn_flumen_in_tray(flumen_exe: &Path, data_dir: &Path) -> io::Result<()> {
    let args = [
        OsStr::new("--tray"),
        OsStr::new("--data-dir"),
        data_dir.as_os_str(),
    ];
    spawn_detached(flumen_exe, &args).map(|_| ())
}

/// Starts `exe` with `args`, with no console and no window, holding none
/// of this process's handles: the NUL device is its standard input,
/// output, and error, and the only handle it gets. A child started the
/// usual way inherits every inheritable handle, whatever its stdio. The
/// command's and the bridge's callers own those handles (an AI app's
/// pipes, or a second copy of the output pipe Windows PowerShell 5.1
/// hands down), and a tray Flumen that kept one would keep the caller
/// waiting for the end of the output until Flumen quits. Returns the
/// child's process id.
fn spawn_detached(exe: &Path, args: &[&OsStr]) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    };
    use windows::Win32::System::Threading::{
        CREATE_NO_WINDOW, CreateProcessW, DETACHED_PROCESS, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
    };
    use windows::core::{PCWSTR, PWSTR};

    let win = |e: windows::core::Error| io::Error::from_raw_os_error(e.code().0 & 0xFFFF);
    // Closed when it drops at the end, after the child has its own copy.
    let nul_file = OpenOptions::new().read(true).write(true).open("NUL")?;
    let nul = HANDLE(nul_file.as_raw_handle());
    // SAFETY: `nul` is this process's open handle, kept until the end.
    unsafe { SetHandleInformation(nul, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
        .map_err(win)?;

    // A list of the handles the child may inherit: only `nul`.
    let mut size = 0usize;
    // SAFETY: with no list, this only reports the size a list needs.
    let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut size) };
    let mut buffer = vec![0u64; size.div_ceil(8).max(1)];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
    // SAFETY: `buffer` is at least `size` bytes and outlives the list.
    unsafe { InitializeProcThreadAttributeList(Some(list), 1, None, &mut size) }.map_err(win)?;
    struct Delete(LPPROC_THREAD_ATTRIBUTE_LIST);
    impl Drop for Delete {
        fn drop(&mut self) {
            // SAFETY: the list was initialized and is deleted once.
            unsafe { DeleteProcThreadAttributeList(self.0) };
        }
    }
    let _delete = Delete(list);
    let handles = [nul];
    // SAFETY: `handles` outlives the list's use in CreateProcessW below.
    unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(handles.as_ptr().cast()),
            std::mem::size_of_val(&handles),
            None,
            None,
        )
    }
    .map_err(win)?;

    let mut info = STARTUPINFOEXW::default();
    info.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    info.StartupInfo.hStdInput = nul;
    info.StartupInfo.hStdOutput = nul;
    info.StartupInfo.hStdError = nul;
    info.lpAttributeList = list;
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut line = command_line(exe, args);
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: every pointer is to a live, NUL-terminated buffer or struct
    // above; `line` is writable, as CreateProcessW needs.
    unsafe {
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW | DETACHED_PROCESS | EXTENDED_STARTUPINFO_PRESENT,
            None,
            PCWSTR::null(),
            &info.StartupInfo,
            &mut process,
        )
    }
    .map_err(win)?;
    // SAFETY: both handles are the new process's, closed once.
    unsafe {
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
    }
    drop(nul_file);
    Ok(process.dwProcessId)
}

/// A Windows command line for `exe` and `args`, NUL-terminated, quoted as
/// the C runtime and Rust read it back.
fn command_line(exe: &Path, args: &[&OsStr]) -> Vec<u16> {
    let mut line: Vec<u16> = Vec::new();
    // A program name can't hold a quote, so quoting it whole is enough.
    line.push(u16::from(b'"'));
    line.extend(exe.as_os_str().encode_wide());
    line.push(u16::from(b'"'));
    for arg in args {
        line.push(u16::from(b' '));
        push_quoted(&mut line, arg);
    }
    line.push(0);
    line
}

fn push_quoted(line: &mut Vec<u16>, arg: &OsStr) {
    let (quote, backslash) = (u16::from(b'"'), u16::from(b'\\'));
    let wide: Vec<u16> = arg.encode_wide().collect();
    let plain = !wide.is_empty()
        && !wide
            .iter()
            .any(|&c| c == quote || c == u16::from(b' ') || c == u16::from(b'\t'));
    if plain {
        line.extend(wide);
        return;
    }
    line.push(quote);
    let mut backslashes = 0;
    for c in wide {
        if c == backslash {
            backslashes += 1;
        } else {
            if c == quote {
                // Each backslash before a quote doubles, and the quote is escaped.
                line.extend(std::iter::repeat_n(backslash, backslashes + 1));
            }
            backslashes = 0;
        }
        line.push(c);
    }
    // Backslashes before the closing quote double too.
    line.extend(std::iter::repeat_n(backslash, backslashes));
    line.push(quote);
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
                    lpszClassName: w!("FlumenMcpBridge"),
                    ..Default::default()
                };
                if RegisterClassW(&class) == 0 {
                    return;
                }
                // A top-level window that is never shown, so it gets the
                // session's and Restart Manager's close messages.
                let Ok(_window) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("FlumenMcpBridge"),
                    w!("Flumen MCP bridge"),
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

/// The file names of this process's parents, nearest first, read from a
/// snapshot of the running processes.
pub fn parent_process_names() -> Vec<String> {
    use std::collections::HashMap;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let mut table: HashMap<u32, (u32, String)> = HashMap::new();
    // SAFETY: the snapshot handle is closed below; each entry is a plain
    // struct the calls fill in, with its size set as they require.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            table.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    parent_chain(std::process::id(), &table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_quote_as_windows_reads_them() {
        let line = |args: &[&str]| {
            let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            let mut wide = command_line(Path::new(r"C:\Program Files\Flumen\flumen.exe"), &args);
            assert_eq!(wide.pop(), Some(0), "NUL-terminated");
            String::from_utf16(&wide).unwrap()
        };
        let exe = r#""C:\Program Files\Flumen\flumen.exe""#;
        assert_eq!(
            line(&[
                "--tray",
                "--data-dir",
                r"C:\Users\me\AppData\Roaming\Flumen"
            ]),
            format!(r"{exe} --tray --data-dir C:\Users\me\AppData\Roaming\Flumen")
        );
        assert_eq!(line(&[r"C:\my data\"]), format!(r#"{exe} "C:\my data\\""#));
        assert_eq!(line(&[""]), format!(r#"{exe} """#));
        assert_eq!(
            line(&[r#"say "hi" \"there\""#]),
            format!(r#"{exe} "say \"hi\" \\\"there\\\"""#)
        );
        assert_eq!(line(&[r"a\b"]), format!(r"{exe} a\b"));
    }

    /// Set only for the helper processes of the test below.
    const ROLE: &str = "FLUMEN_MCP_TRAY_TEST_PID_FILE";

    /// The caller: starts a long-running "Flumen" the way the command and
    /// the bridge do, writes its id, and ends.
    #[test]
    #[ignore = "a helper process of a_tray_start_keeps_none_of_the_callers_handles"]
    fn tray_test_caller() {
        let Some(pid_file) = std::env::var_os(ROLE) else {
            return;
        };
        let exe = std::env::current_exe().unwrap();
        let args = [
            "--exact",
            "platform::windows::tests::tray_test_flumen",
            "--ignored",
            "--test-threads=1",
        ]
        .map(OsStr::new);
        let pid = spawn_detached(&exe, &args).unwrap();
        std::fs::write(pid_file, pid.to_string()).unwrap();
        println!("started the tray Flumen");
    }

    /// The "Flumen" in the tray: runs a minute, unless the test ends it.
    #[test]
    #[ignore = "a helper process of a_tray_start_keeps_none_of_the_callers_handles"]
    fn tray_test_flumen() {
        if std::env::var_os(ROLE).is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[test]
    fn a_tray_start_keeps_none_of_the_callers_handles() {
        use std::os::windows::io::AsRawHandle;
        use std::process::{Command, Stdio};
        use windows::Win32::Foundation::{
            CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, STILL_ACTIVE, SetHandleInformation,
        };
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            TerminateProcess,
        };

        let pid_file = std::env::temp_dir().join(format!(
            "flumen-mcp-tray-test-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (mut reader, writer) = std::io::pipe().unwrap();
        // A second copy of the output pipe that children inherit, as
        // Windows PowerShell 5.1 hands one down beside the standard handles.
        let extra = writer.try_clone().unwrap();
        // SAFETY: `extra` is an open handle this test owns.
        unsafe {
            SetHandleInformation(
                HANDLE(extra.as_raw_handle()),
                HANDLE_FLAG_INHERIT.0,
                HANDLE_FLAG_INHERIT,
            )
        }
        .unwrap();
        let mut caller = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::windows::tests::tray_test_caller",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ROLE, &pid_file)
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        drop(extra);
        assert!(caller.wait().unwrap().success());
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let _ = std::fs::remove_file(&pid_file);

        // The caller has ended, so its output must end too.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = reader.read_to_string(&mut text);
            let _ = tx.send(text);
        });
        let ended = rx.recv_timeout(Duration::from_secs(15));

        // SAFETY: the handle is this test's own, closed once; only the
        // helper this test started is ended.
        let running = unsafe {
            let process = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                false,
                pid,
            )
            .unwrap();
            let mut code = 0u32;
            GetExitCodeProcess(process, &mut code).unwrap();
            let running = code == STILL_ACTIVE.0 as u32;
            let _ = TerminateProcess(process, 1);
            let _ = CloseHandle(process);
            running
        };
        let text = ended.expect("the output never ended while the started Flumen ran");
        assert!(text.contains("started the tray Flumen"), "{text}");
        assert!(running, "the started Flumen kept running");
    }

    #[test]
    fn only_the_same_account_counts_as_this_user() {
        use windows::Win32::Security::{
            CreateWellKnownSid, PSID, SID_AND_ATTRIBUTES, TOKEN_USER, WinLocalSystemSid,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;
        // SAFETY: the pseudo-handle of this process needs no closing.
        let me = || token_user(unsafe { GetCurrentProcess() }).unwrap();
        assert!(me().is(&me()));

        // The system's account, laid out as Windows fills a `TOKEN_USER`.
        let mut buf = vec![0u64; 16];
        let sid = PSID(buf[2..].as_mut_ptr().cast());
        let mut size = 14 * 8;
        // SAFETY: `sid` has `size` bytes of `buf`, after the `TOKEN_USER`
        // that points at it, and `buf` isn't moved out of its heap place.
        unsafe {
            CreateWellKnownSid(WinLocalSystemSid, None, Some(sid), &mut size).unwrap();
            buf.as_mut_ptr().cast::<TOKEN_USER>().write(TOKEN_USER {
                User: SID_AND_ATTRIBUTES {
                    Sid: sid,
                    Attributes: 0,
                },
            });
        }
        let system = Account(buf);
        assert!(system.is(&system));
        assert!(!me().is(&system) && !system.is(&me()));
    }

    #[test]
    fn a_pipe_another_account_serves_is_refused() {
        // Windows' own services serve these, and every user may open them.
        let mut refused = 0;
        for name in ["wkssvc", "srvsvc", "lsass"] {
            let Err(err) = PipeClient::try_connect(&format!(r"\\.\pipe\{name}"), 100) else {
                panic!("{name} was taken for this user's");
            };
            refused += usize::from(
                err.to_string()
                    .contains("isn't running as this Windows user"),
            );
        }
        if refused == 0 {
            eprintln!("skipped: none of the system's pipes opens here");
        }
    }

    #[test]
    fn this_users_server_gets_the_call_but_cannot_act_as_the_caller() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            GetTokenInformation, RevertToSelf, SECURITY_IMPERSONATION_LEVEL,
            SecurityIdentification, TOKEN_QUERY, TokenImpersonationLevel,
        };
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{
            CreateNamedPipeW, ImpersonateNamedPipeClient, PIPE_TYPE_BYTE,
        };
        use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

        let name = format!(r"\\.\pipe\Flumen.Test.{}", std::process::id());
        // SAFETY: the name is NUL-terminated; the new handle is owned below.
        let mut server = unsafe {
            let pipe = CreateNamedPipeW(
                &HSTRING::from(&name),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE,
                1,
                1024,
                1024,
                0,
                None,
            );
            assert!(!pipe.is_invalid());
            File::from_raw_handle(pipe.0)
        };
        let client = PipeClient::try_connect(&name, 100).expect("this user's own server");
        let caller = std::thread::spawn(move || {
            client.round_trip_within(b"hey".to_vec(), Duration::from_secs(10))
        });
        let mut request = [0u8; 7];
        server.read_exact(&mut request).unwrap();
        assert_eq!(&request[4..], b"hey");

        let mut level = SECURITY_IMPERSONATION_LEVEL::default();
        // SAFETY: the pipe is open; this thread goes back to itself before
        // anything else runs on it, and the token is closed once.
        unsafe {
            ImpersonateNamedPipeClient(HANDLE(server.as_raw_handle())).unwrap();
            let mut token = HANDLE::default();
            let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
            RevertToSelf().unwrap();
            opened.unwrap();
            let mut size = size_of::<SECURITY_IMPERSONATION_LEVEL>() as u32;
            GetTokenInformation(
                token,
                TokenImpersonationLevel,
                Some((&raw mut level).cast()),
                size,
                &mut size,
            )
            .unwrap();
            let _ = CloseHandle(token);
        }
        assert_eq!(level, SecurityIdentification);

        server.write_all(&request).unwrap();
        assert_eq!(caller.join().unwrap().unwrap(), b"hey");
    }

    #[test]
    fn pipe_name_normalizes_case_slashes_and_trailing_separator() {
        let a = mcp_pipe_name(Path::new(r"C:\Temp\Flumen-Test-A\"));
        let b = mcp_pipe_name(Path::new(r"c:/temp/flumen-test-a"));
        assert_eq!(a, b);
        assert!(a.starts_with(r"\\.\pipe\Flumen.Mcp."));
    }
}
