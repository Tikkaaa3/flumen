//! The Mac side of the bridge: the way to a running Flumen over a Unix
//! socket, and starting one that shows no window.

use std::ffi::{CString, OsStr};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::pipe::refused;

/// Maximum IPC frame size (16 MiB, as on Windows).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// How long a call waits for Flumen's answer before it says Flumen seems
/// stuck, as on Windows.
pub const ANSWER_WAIT: Duration = Duration::from_secs(300);

/// The path of the socket a Flumen serves `data_dir` on:
/// `<the user's cache folder>/Flumen.Mcp/<32 hex digits>`, the digits from
/// the data folder's real path. It isn't in the data folder: a socket's path
/// may take 103 bytes and a data folder's can be longer, and a drive in
/// another system's format can't hold a socket at all.
pub fn mcp_pipe_name(data_dir: &Path) -> String {
    let digest = Sha256::digest(real_path(data_dir).as_os_str().as_bytes());
    let name: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    let socket = user_cache_dir().join("Flumen.Mcp").join(name);
    socket.to_string_lossy().into_owned()
}

/// The folder's path as the disk has it, so each way to write one folder
/// gives the same path. The part that doesn't exist yet stays as written.
fn real_path(dir: &Path) -> PathBuf {
    let full = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
    let real = full.ancestors().find_map(|above| {
        let real = std::fs::canonicalize(above).ok()?;
        let rest = full.strip_prefix(above).ok()?;
        // Through the components, or an empty rest leaves a `/` at the end.
        Some(real.join(rest).components().collect())
    });
    real.unwrap_or(full)
}

/// The cache folder macOS gives each account outside its home folder, which
/// no other account can open. The temporary folder beside it won't do: macOS
/// clears it of files nobody touched for three days. `TMPDIR` won't either,
/// since an AI app may set it for what it starts.
fn user_cache_dir() -> PathBuf {
    let mut buf = [0u8; libc::PATH_MAX as usize];
    // SAFETY: the call is told the buffer's own length.
    let len = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_CACHE_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    // The length counts the NUL at the end.
    match buf.get(..len.saturating_sub(1)) {
        Some(path) if !path.is_empty() => PathBuf::from(OsStr::from_bytes(path)),
        // Nothing can be made in `/var/empty`, so the server says it can't
        // start and a client finds none.
        _ => std::env::var_os("TMPDIR")
            .and_then(|temporary| cache_beside(Path::new(&temporary)))
            .unwrap_or_else(|| PathBuf::from("/var/empty")),
    }
}

/// The cache folder beside the temporary one, `C` beside `T`. An AI app's
/// sandbox can keep macOS from naming it, and a command there then finds the
/// socket, to say that the sandbox is in the way or to use it where the
/// sandbox allows that.
fn cache_beside(temporary: &Path) -> Option<PathBuf> {
    let cache = temporary.with_file_name("C");
    (temporary.file_name()? == "T" && cache.is_dir()).then_some(cache)
}

/// The account this process runs as.
pub fn current_user() -> u32 {
    // SAFETY: only reads, and can't fail.
    unsafe { libc::geteuid() }
}

/// The account the program at the other end runs as, or `None` when macOS
/// won't say.
fn peer_user(stream: &UnixStream) -> Option<u32> {
    let (mut user, mut group) = (0, 0);
    // SAFETY: an open socket, and two places the call fills in.
    let told = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut user, &mut group) };
    (told == 0).then_some(user)
}

/// Waits until one of `fds` is ready for its `poll` events, and says which
/// are. None is once `until` has passed.
pub fn ready<const N: usize>(
    fds: [(RawFd, libc::c_short); N],
    until: Option<Instant>,
) -> io::Result<[bool; N]> {
    let mut polled = fds.map(|(fd, events)| libc::pollfd {
        fd,
        events,
        revents: 0,
    });
    loop {
        // Rounded up, so the last wait doesn't become many of no time.
        let wait = until.map_or(-1, |until| {
            let left = until.saturating_duration_since(Instant::now());
            i32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(i32::MAX)
        });
        // SAFETY: `polled` holds `N` entries, and stays put during the call.
        let count = unsafe { libc::poll(polled.as_mut_ptr(), N as libc::nfds_t, wait) };
        if count >= 0 {
            return Ok(polled.map(|fd| fd.revents != 0));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// One end of a connection between two programs of the same account. What
/// goes over it is frames: a length in 4 bytes, little-endian, then as many
/// bytes.
pub struct Link<'a> {
    stream: UnixStream,
    /// Ends every wait once its other end is closed.
    stop: Option<&'a UnixStream>,
}

impl<'a> Link<'a> {
    /// Refuses a program at the other end that doesn't run as `user`, before
    /// anything is read or sent.
    pub fn new(
        stream: UnixStream,
        user: u32,
        stop: Option<&'a UnixStream>,
    ) -> io::Result<Link<'a>> {
        if peer_user(&stream) != Some(user) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the program at the other end isn't running as this Mac user, so nothing was sent",
            ));
        }
        stream.set_nonblocking(true)?;
        Ok(Link { stream, stop })
    }

    /// Sends one frame, whole by `until`.
    pub fn send(&mut self, frame: &[u8], until: Instant) -> io::Result<()> {
        let length = check_length(frame.len())?;
        for mut left in [&length.to_le_bytes(), frame] {
            while !left.is_empty() {
                let sent = self.once(libc::POLLOUT, until, |stream| stream.write(left))?;
                left = &left[sent..];
            }
        }
        Ok(())
    }

    /// Reads one frame, whole by `until`.
    pub fn receive(&mut self, until: Instant) -> io::Result<Vec<u8>> {
        let mut length = [0; 4];
        self.fill(&mut length, until)?;
        let length = u32::from_le_bytes(length) as usize;
        check_length(length)?;
        let mut frame = vec![0; length];
        self.fill(&mut frame, until)?;
        Ok(frame)
    }

    fn fill(&mut self, buf: &mut [u8], until: Instant) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            done += self.once(libc::POLLIN, until, |stream| stream.read(&mut buf[done..]))?;
        }
        Ok(())
    }

    /// One read or write of at least a byte, once the socket is ready for it.
    fn once(
        &mut self,
        events: libc::c_short,
        until: Instant,
        mut io: impl FnMut(&mut UnixStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            match io(&mut self.stream) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the connection closed mid-call",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // `poll` leaves out a descriptor of -1.
                    let stop = self.stop.map_or(-1, AsRawFd::as_raw_fd);
                    let fds = [(stop, libc::POLLIN), (self.stream.as_raw_fd(), events)];
                    match ready(fds, Some(until))? {
                        [true, _] => return Err(io::ErrorKind::ConnectionAborted.into()),
                        [_, true] => {}
                        [false, false] => return Err(io::ErrorKind::TimedOut.into()),
                    }
                }
                done => return done,
            }
        }
    }
}

/// `length` as a frame gives it, or an error for one no frame may have.
fn check_length(length: usize) -> io::Result<u32> {
    match length {
        1..=MAX_FRAME_BYTES => Ok(length as u32),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame can't be {length} bytes"),
        )),
    }
}

/// A connection to a running Flumen of this user's.
pub struct PipeClient(Link<'static>);

impl PipeClient {
    /// Connects to the Flumen that serves `pipe_name` now. One that is
    /// answering another app takes this call after that one, so there is no
    /// busy Flumen to wait for here.
    pub fn try_connect(pipe_name: &str, _busy_wait_ms: u32) -> io::Result<PipeClient> {
        PipeClient::connect(pipe_name, current_user())
    }

    /// `user` is the account Flumen must run as.
    fn connect(pipe_name: &str, user: u32) -> io::Result<PipeClient> {
        let stream = UnixStream::connect(pipe_name).map_err(in_sandbox)?;
        Link::new(stream, user, None).map(PipeClient)
    }

    /// Waits up to `timeout` for a Flumen to serve `pipe_name`. One that is
    /// there and can't be used won't change by waiting.
    pub fn wait_and_connect(pipe_name: &str, timeout: Duration) -> io::Result<PipeClient> {
        let deadline = Instant::now() + timeout;
        loop {
            match Self::try_connect(pipe_name, 0) {
                Ok(client) => return Ok(client),
                Err(error) if refused(&error) || Instant::now() >= deadline => return Err(error),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// Sends one request and reads its answer, giving up after `timeout`
    /// with `ErrorKind::TimedOut` when none comes.
    pub fn round_trip_within(mut self, request: Vec<u8>, timeout: Duration) -> io::Result<Vec<u8>> {
        let until = Instant::now() + timeout;
        let answer = self
            .0
            .send(&request, until)
            .and_then(|()| self.0.receive(until));
        answer.map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut => io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "Flumen took the call and didn't answer within {} seconds",
                    timeout.as_secs()
                ),
            ),
            _ => error,
        })
    }
}

/// macOS's "Operation not permitted" for a socket comes from a sandbox this
/// program runs in, which says nothing to a person or an AI app. Files that
/// belong to somebody else give "Permission denied", another error.
fn in_sandbox(error: io::Error) -> io::Error {
    match error.raw_os_error() {
        Some(libc::EPERM) => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "this runs in a sandbox that keeps it from Flumen. Allow it to run outside the sandbox, or connect this app over MCP in Flumen: Settings, AI apps",
        ),
        _ => error,
    }
}

/// Starts Flumen on `data_dir` with no window. It shows in the Dock, and the
/// app in front stays there.
pub fn spawn_flumen_in_tray(flumen: &Path, data_dir: &Path) -> io::Result<()> {
    // Flumen may start in another folder than this one.
    let data_dir = std::path::absolute(data_dir)?;
    let args = [
        OsStr::new("--tray"),
        OsStr::new("--data-dir"),
        data_dir.as_os_str(),
    ];
    match app_of(flumen) {
        Some(app) => open_app(&app, &args),
        None => spawn_detached(flumen, &args).map(|_| ()),
    }
}

/// The app `program` is in: `/Applications/Flumen.app` for
/// `/Applications/Flumen.app/Contents/MacOS/Flumen`. `None` for a program on
/// its own, as a build that isn't packed is.
fn app_of(program: &Path) -> Option<PathBuf> {
    let program = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_owned());
    let app = program.ancestors().nth(3)?;
    let inside = program.strip_prefix(app).ok()?;
    (app.extension()? == "app" && inside.starts_with("Contents/MacOS")).then(|| app.to_owned())
}

/// Has macOS open the app, as a double-click does. A program this one starts
/// itself counts as part of the AI app above it, which macOS would then name
/// when it asks the person to allow something.
fn open_app(app: &Path, args: &[&OsStr]) -> io::Result<()> {
    let opened = Command::new("/usr/bin/open")
        // In the background, and a new one even if the app runs already:
        // `open` would only wake that one, which shows its window, and it may
        // have another data folder. One on this folder makes the new one end.
        .args(["-g", "-n"])
        .arg(app)
        .arg("--args")
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if opened.status.success() {
        return Ok(());
    }
    // In an AI app's sandbox macOS only says that the app's program is
    // missing. What follows the error's own words is for its programmers.
    let said = String::from_utf8_lossy(&opened.stderr);
    let said = said.split(" UserInfo=").next().unwrap_or_default().trim();
    Err(io::Error::other(format!(
        "macOS didn't open it, and a sandbox this runs in may be why. Open Flumen, then try again. macOS said: {said}"
    )))
}

/// Starts `program` in a session of its own, with nothing of this process's
/// but the environment: `/dev/null` is its input, output and errors, and it
/// gets no other open file. A Flumen that kept the output an AI app reads
/// from would keep the app waiting for the end of it until Flumen quits.
/// Returns the new process's id.
fn spawn_detached(program: &Path, args: &[&OsStr]) -> io::Result<libc::pid_t> {
    /// Not in `libc` for a Mac: `spawn.h`'s `POSIX_SPAWN_SETSID`.
    const SETSID: libc::c_int = 0x0400;
    let words = std::iter::once(program.as_os_str())
        .chain(args.iter().copied())
        .map(|word| CString::new(word.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut argv: Vec<*mut libc::c_char> =
        words.iter().map(|word| word.as_ptr().cast_mut()).collect();
    argv.push(std::ptr::null_mut());
    let flags = SETSID | libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
    let check = |code: libc::c_int| match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    };
    let mut pid = 0;
    // SAFETY: both are made before they are used and let go of once, whatever
    // failed between. The words and `argv`, which ends in a null, outlive the
    // call, and nothing here changes the environment.
    unsafe {
        let mut attributes = std::mem::zeroed();
        check(libc::posix_spawnattr_init(&mut attributes))?;
        let mut files = std::mem::zeroed();
        let mut done = check(libc::posix_spawn_file_actions_init(&mut files));
        if done.is_ok() {
            done = check(libc::posix_spawnattr_setflags(
                &mut attributes,
                flags as libc::c_short,
            ));
            for fd in 0..=2 {
                done = done.and(check(libc::posix_spawn_file_actions_addopen(
                    &mut files,
                    fd,
                    c"/dev/null".as_ptr(),
                    libc::O_RDWR,
                    0,
                )));
            }
            if done.is_ok() {
                done = check(libc::posix_spawn(
                    &mut pid,
                    argv[0],
                    &files,
                    &attributes,
                    argv.as_ptr(),
                    *libc::_NSGetEnviron(),
                ));
            }
            libc::posix_spawn_file_actions_destroy(&mut files);
        }
        libc::posix_spawnattr_destroy(&mut attributes);
        done?;
    }
    // Hears it end, or it would stay in the list of processes until this one
    // ends too.
    std::thread::spawn(move || {
        let mut status = 0;
        // SAFETY: this process's own child, waited for here alone.
        unsafe { libc::waitpid(pid, &mut status, 0) };
    });
    Ok(pid)
}

/// macOS ends a process without asking a window of it first.
pub fn quit_when_asked() {}

/// The names of this process's parents, nearest first, at most 32 of them:
/// each one's file name, then the app it is in.
pub fn parent_process_names() -> Vec<String> {
    let mut names = Vec::new();
    let mut process = parent_of(std::process::id());
    for _ in 0..32 {
        // 0 is the kernel, and 1 starts every app.
        let Some(id) = process.filter(|id| *id > 1) else {
            break;
        };
        if let Some(program) = program_of(id) {
            names.extend(names_of(&program));
        }
        process = parent_of(id);
    }
    names
}

/// The process that started `process`, or the one that took it over.
fn parent_of(process: u32) -> Option<u32> {
    // The short form, which macOS gives for another account's process too:
    // Terminal starts each shell through `login`, which runs as root.
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdshortinfo>::zeroed();
    let size = size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
    // SAFETY: the call is told the size of the place it fills in, and plain
    // numbers that are zero or filled in are a whole value.
    let (filled, info) = unsafe {
        let filled = libc::proc_pidinfo(
            process as libc::c_int,
            libc::PROC_PIDT_SHORTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        );
        (filled, info.assume_init())
    };
    (filled == size).then_some(info.pbsi_ppid)
}

/// The file `process` runs, as the disk has it, so never the link to it.
fn program_of(process: u32) -> Option<PathBuf> {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the call is told the buffer's own length.
    let length = unsafe {
        libc::proc_pidpath(
            process as libc::c_int,
            path.as_mut_ptr().cast(),
            path.len() as u32,
        )
    };
    let path = path.get(..usize::try_from(length).ok()?)?;
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path)))
}

/// A program's file name, and the name of the outermost app it is in when
/// that is another: an app's own helpers and its main program often have
/// names that don't tell which app it is.
fn names_of(program: &Path) -> Vec<String> {
    let text = |name: Option<&OsStr>| name.map(|name| name.to_string_lossy().into_owned());
    let app = program
        .ancestors()
        .skip(1)
        .filter(|folder| folder.extension().is_some_and(|ending| ending == "app"))
        .last()
        .and_then(Path::file_stem);
    let mut names: Vec<String> = [text(program.file_name()), text(app)]
        .into_iter()
        .flatten()
        .collect();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("flumen-mcp-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    /// The longest path a socket may have, without the NUL.
    const SOCKET_PATH_MAX: usize = 103;

    #[test]
    fn a_data_folder_of_any_length_has_a_short_address_of_its_own() {
        let root = scratch("names");
        let long = root.join("a long folder name/".repeat(40));
        std::fs::create_dir_all(&long).unwrap();
        assert!(long.as_os_str().len() > 800);
        let folders = [root.clone(), root.join("not there yet"), long];
        let names = folders.clone().map(|folder| mcp_pipe_name(&folder));
        for name in &names {
            assert!(name.len() <= SOCKET_PATH_MAX, "{} bytes", name.len());
            assert!(Path::new(name).starts_with(user_cache_dir()), "{name}");
        }
        assert!(names[0] != names[1] && names[1] != names[2] && names[0] != names[2]);
        // The folder keeps its address once it is made.
        std::fs::create_dir(&folders[1]).unwrap();
        assert_eq!(mcp_pipe_name(&folders[1]), names[1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn each_way_to_write_a_folder_gives_one_address() {
        let root = scratch("ways");
        let notes = root.join("Notes");
        std::fs::create_dir(&notes).unwrap();
        std::os::unix::fs::symlink(&notes, root.join("link")).unwrap();
        let name = mcp_pipe_name(&notes);
        for other in ["Notes/", "./Notes", "Notes/../Notes", "link"] {
            assert_eq!(mcp_pipe_name(&root.join(other)), name, "{other}");
        }
        // A Mac's own disk usually takes either case for one folder.
        if root.join("notes").exists() {
            assert_eq!(mcp_pipe_name(&root.join("notes")), name);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_server_of_another_account_gets_nothing() {
        let root = scratch("account");
        let path = root.join("s");
        let server = UnixListener::bind(&path).unwrap();
        let path = path.to_str().unwrap();
        // This user's own, for a client that belongs to somebody else.
        let refused = PipeClient::connect(path, current_user() + 1);
        assert_eq!(
            refused.err().map(|error| error.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
        let mut heard = Vec::new();
        server.accept().unwrap().0.read_to_end(&mut heard).unwrap();
        assert_eq!(heard, b"");
        assert!(PipeClient::try_connect(path, 0).is_ok(), "this user's own");
        let _ = std::fs::remove_dir_all(&root);

        // And for real: the system's own services, which every user may ask.
        if current_user() == 0 {
            return;
        }
        let mut refused = 0;
        for name in ["mDNSResponder", "cupsd", "usbmuxd"] {
            let Err(error) = PipeClient::try_connect(&format!("/var/run/{name}"), 0) else {
                panic!("{name} was taken for this user's");
            };
            refused += usize::from(error.to_string().contains("isn't running as this Mac user"));
        }
        assert!(refused > 0, "none of the system's sockets opens here");
    }

    #[test]
    fn a_call_ends_when_no_answer_comes_or_flumen_goes() {
        let root = scratch("silent");
        let path = root.join("s");
        let server = UnixListener::bind(&path).unwrap();
        let connect = || PipeClient::try_connect(path.to_str().unwrap(), 0).unwrap();
        // More than the socket holds, so the client waits to send it too.
        let error = connect()
            .round_trip_within(vec![1; 1024 * 1024], Duration::from_millis(200))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("didn't answer within"));
        drop(server.accept());

        let client = connect();
        drop(server.accept());
        let error = client
            .round_trip_within(b"hey".to_vec(), Duration::from_secs(10))
            .unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::TimedOut, "{error}");

        for size in [0, MAX_FRAME_BYTES + 1] {
            let error = connect()
                .round_trip_within(vec![0; size], Duration::from_secs(10))
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{size}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_answer_sent_just_before_flumen_goes_still_arrives() {
        let root = scratch("last");
        let path = root.join("s");
        let server = UnixListener::bind(&path).unwrap();
        let client = PipeClient::try_connect(path.to_str().unwrap(), 0).unwrap();
        let flumen = std::thread::spawn(move || {
            let mut end = server.accept().unwrap().0;
            let mut request = [0; 7];
            end.read_exact(&mut request).unwrap();
            end.write_all(b"\x02\0\0\0ok").unwrap();
        });
        // The request goes out first, and the answer is read once the other
        // end is closed.
        let mut link = client.0;
        let until = Instant::now() + Duration::from_secs(10);
        link.send(b"hey", until).unwrap();
        flumen.join().unwrap();
        assert_eq!(link.receive(until).unwrap(), b"ok");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_app_is_found_around_its_program_and_not_around_a_lone_one() {
        let root = scratch("app");
        let app = root.join("My Flumen.app");
        let program = app.join("Contents/MacOS/Flumen");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, b"").unwrap();
        std::os::unix::fs::symlink(&program, root.join("link")).unwrap();
        assert_eq!(app_of(&program), Some(app.clone()));
        assert_eq!(app_of(&root.join("link")), Some(app));
        for alone in [
            "target/debug/flumen",
            "x.app/Contents/Resources/flumen",
            "f",
        ] {
            assert_eq!(app_of(&root.join(alone)), None, "{alone}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn each_parent_is_named_by_its_program_and_its_app() {
        let names = |path: &str| names_of(Path::new(path));
        for (program, expected) in [
            ("/bin/zsh", vec!["zsh"]),
            (
                "/Applications/Cursor.app/Contents/MacOS/Cursor",
                vec!["Cursor"],
            ),
            (
                "/Applications/Cursor.app/Contents/Frameworks/Cursor Helper (Plugin).app/Contents/MacOS/Cursor Helper (Plugin)",
                vec!["Cursor Helper (Plugin)", "Cursor"],
            ),
            (
                "/Applications/Some Chat.app/Contents/Resources/codex",
                vec!["codex", "Some Chat"],
            ),
        ] {
            assert_eq!(names(program), expected, "{program}");
        }
    }

    #[test]
    fn parents_are_found_whoever_they_run_as() {
        let own = std::process::id();
        let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let parent = parent_of(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(parent, Some(own));
        assert_eq!(
            program_of(own),
            std::env::current_exe().unwrap().canonicalize().ok()
        );
        // Root's, as the `login` between Terminal and its shell is.
        assert_eq!(parent_of(1), Some(0));
        assert_eq!(program_of(1), Some(PathBuf::from("/sbin/launchd")));

        let names = parent_process_names();
        assert!(!names.iter().any(|name| name == "launchd"), "{names:?}");
        if let Some(parent) = parent_of(own).filter(|id| *id > 1).and_then(program_of) {
            assert_eq!(names[..names_of(&parent).len()], names_of(&parent));
        }
    }

    #[test]
    fn the_cache_folder_is_found_beside_the_temporary_one_alone() {
        let root = scratch("beside");
        let temporary = root.join("T");
        assert_eq!(cache_beside(&temporary), None, "there is none");
        std::fs::create_dir(root.join("C")).unwrap();
        assert_eq!(cache_beside(&temporary), Some(root.join("C")));
        assert_eq!(cache_beside(&root.join("T/")), Some(root.join("C")));
        // A folder of an AI app's own says nothing.
        assert_eq!(cache_beside(&root.join("mine")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_app_macos_wont_open_says_what_to_do() {
        let missing = Path::new("/nowhere/Flumen.app");
        let error = open_app(missing, &[]).unwrap_err().to_string();
        assert!(error.contains("Open Flumen, then try again"), "{error}");
        assert!(error.contains("/nowhere/Flumen.app"), "{error}");
    }

    /// Set only for the helper process of the test below.
    const SANDBOXED: &str = "FLUMEN_MCP_SANDBOX_TEST_SOCKET";

    /// The command in an AI app's sandbox.
    #[test]
    #[ignore = "a helper process of a_sandbox_in_the_way_is_named_at_once"]
    fn sandbox_test_command() {
        let Some(socket) = std::env::var_os(SANDBOXED) else {
            return;
        };
        let before = Instant::now();
        let socket = socket.to_str().unwrap();
        let error = match PipeClient::wait_and_connect(socket, Duration::from_secs(20)) {
            Ok(_) => panic!("the sandbox let it through"),
            Err(error) => error,
        };
        assert!(before.elapsed() < Duration::from_secs(10));
        assert!(refused(&error));
        println!("it said: {error}");
    }

    #[test]
    fn a_sandbox_in_the_way_is_named_at_once() {
        let root = scratch("sandbox");
        let socket = root.join("s");
        let _server = UnixListener::bind(&socket).unwrap();
        let output = Command::new("/usr/bin/sandbox-exec")
            .args(["-p", "(version 1)(allow default)(deny network-outbound)"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::macos::tests::sandbox_test_command",
                "--ignored",
                "--nocapture",
            ])
            .env(SANDBOXED, &socket)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{output:?}");
        assert!(said.contains("it said: this runs in a sandbox"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Set only for the helper processes of the test below.
    const ROLE: &str = "FLUMEN_MCP_QUIET_TEST_PID_FILE";

    /// The caller: starts a long-running "Flumen" the way the command and
    /// the bridge do, writes its id, and ends.
    #[test]
    #[ignore = "a helper process of a_quiet_start_keeps_nothing_of_the_callers"]
    fn quiet_test_caller() {
        let Some(pid_file) = std::env::var_os(ROLE) else {
            return;
        };
        let args = [
            "--exact",
            "platform::macos::tests::quiet_test_flumen",
            "--ignored",
            "--test-threads=1",
        ]
        .map(OsStr::new);
        let pid = spawn_detached(&std::env::current_exe().unwrap(), &args).unwrap();
        std::fs::write(pid_file, pid.to_string()).unwrap();
        println!("started the quiet Flumen");
    }

    /// The "Flumen" that was started: runs a minute, unless the test ends it.
    #[test]
    #[ignore = "a helper process of a_quiet_start_keeps_nothing_of_the_callers"]
    fn quiet_test_flumen() {
        if std::env::var_os(ROLE).is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[test]
    fn a_quiet_start_keeps_nothing_of_the_callers() {
        let root = scratch("quiet");
        let pid_file = root.join("pid");
        let (mut reader, writer) = std::io::pipe().unwrap();
        // A second copy of the output that a child gets beside its own, as
        // some programs hand one down.
        let extra = writer.try_clone().unwrap();
        // SAFETY: an open descriptor this test owns.
        assert_eq!(
            unsafe { libc::fcntl(extra.as_raw_fd(), libc::F_SETFD, 0) },
            0
        );
        let mut caller = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::macos::tests::quiet_test_caller",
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
        let pid: libc::pid_t = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();

        // The caller has ended, so its output must end too.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = reader.read_to_string(&mut text);
            let _ = tx.send(text);
        });
        let ended = rx.recv_timeout(Duration::from_secs(15));
        // SAFETY: only asks about, then ends, the helper this test started.
        let (session, ended_it) = unsafe { (libc::getsid(pid), libc::kill(pid, libc::SIGKILL)) };
        let text = ended.expect("the output never ended while the started Flumen ran");
        assert!(text.contains("started the quiet Flumen"), "{text}");
        assert_eq!(ended_it, 0, "the started Flumen kept running");
        assert_eq!(session, pid, "it has a session of its own");
        let _ = std::fs::remove_dir_all(&root);
    }
}
